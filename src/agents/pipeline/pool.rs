//! Parallel worker pool: snapshots, worker tasks and pool drain (from pipeline.rs; unchanged).

use super::{PipelineCtx};
use super::attempt::{build_scoped_reference_ctx, run_translator_attempt, translator_input, LENGTH_RETRY_FEEDBACK, REFUSAL_RETRY_FEEDBACK};
use super::lookahead::{TranslatorAttemptRun, TranslatorEventSink};
use super::watchdog::Watchdog;
use crate::agents::audit::strip_copied_continuity_for_language;
use super::repair::{DialogueSpanPlan, dialogue_span_plan, guard_parallel_translation, paragraph_blocks, span_repair_target, splice_span_repair};
use crate::agents::chunk::Chunk;
use crate::agents::{audit, continuity};
use crate::llm::Usage;
use crate::model::{
    AgentModel, AppEvent, ChapterStatus, ChunkState, TargetLanguage,
    ThoughtProcess, TranslatorOut,
};
use crate::workspace::characters;

/// Phase-stable inputs the parallel workers read through a shared lock. The
/// glossary and character files are warm (pre-sync ran) and untouched while
/// workers translate, so workers can read the rest straight from disk.
#[derive(Clone, Default)]
pub(super) struct ParallelSnapshot {
    pub(super) previous_translation: Vec<String>,
}

/// One worker's verdict for exactly one chunk.
pub(super) struct ParallelChunkResult {
    pub(super) chunk: Chunk,
    /// Approved translation (`None` when nothing usable came back).
    pub(super) out: Option<TranslatorOut>,
    pub(super) usage: Usage,
    pub(super) translator_model: AgentModel,
    pub(super) guard_errors: Vec<String>,
    /// Fatal worker-side failure (missing key, transport): aborts the chapter.
    pub(super) aborted: Option<String>,
}

// PARALLEL-3
/// Translate exactly one chunk inside the pool: build the request from the
/// shared snapshot, run a single translator pass, then the deterministic
/// guard. GuardFallback repairs once with the error list; GuardOnly and a
/// still-failing repair land as review-needed (uncertain verdicts never touch
/// the chapter text beyond the needs-review banner).
#[allow(clippy::too_many_arguments)]
pub(super) async fn translate_chunk_parallel_worker(
    ctx: PipelineCtx,
    chapter: u32,
    chunk: Chunk,
    prev_text: Option<String>,
    next_text: Option<String>,
    snapshot: std::sync::Arc<tokio::sync::RwLock<ParallelSnapshot>>,
    stagger_ms: u64,
    semaphore: std::sync::Arc<tokio::sync::Semaphore>,
) -> ParallelChunkResult {
    let model = ctx.models.translator.clone();
    let mut result = ParallelChunkResult {
        chunk: chunk.clone(),
        out: None,
        usage: Usage::default(),
        translator_model: model.clone(),
        guard_errors: Vec::new(),
        aborted: None,
    };
    if !cfg!(test) && stagger_ms > 0 {
        tokio::time::sleep(std::time::Duration::from_millis(stagger_ms)).await;
    }
    let _permit = match semaphore.acquire_owned().await {
        Ok(permit) => permit,
        Err(_) => {
            result.aborted = Some("worker semaphore closed".to_string());
            return result;
        }
    };
    ctx.tx.send(AppEvent::ChunkStateChanged {
        chapter,
        chunk: chunk.index,
        state: ChunkState::Translating,
    });
    ctx.tx.send(AppEvent::ChapterStateChanged {
        chapter,
        state: ChapterStatus::Translating,
    });
    let system_one = ctx.system_one();
    let (reference_ctx, scope_usage) = build_scoped_reference_ctx(
        &ctx.ws,
        &chunk.text,
        prev_text.as_deref(),
        ctx.target_language,
        system_one.as_ref(),
        Some(&ctx.tx),
    )
    .await;
    result.usage.add(&scope_usage);
    let window = continuity::source_window(prev_text.as_deref(), next_text.as_deref());
    let previous_translation = snapshot.read().await.previous_translation.clone();
    // Transport-level failures (length cutoffs, refusals, provider 5xx)
    // retry here like the serial path does — the guard/repair flow below
    // only sees a completed draft.
    let max = ctx.cfg.max_attempts.max(1);
    let mut feedback: Option<String> = None;
    let mut attempt_no: u32 = 0;
    let client = match ctx.client_for(&model) {
        Ok(client) => client,
        Err(e) => {
            result.aborted = Some(format!("no client for translator: {e}"));
            return result;
        }
    };
    let wd = Watchdog::new(&ctx.cfg);
    let sink = TranslatorEventSink::Buffered(std::sync::Arc::new(std::sync::Mutex::new(
        Vec::new(),
    )));
    loop {
        attempt_no += 1;
        ctx.tx.send(AppEvent::TranslatorRequested {
            chapter,
            chunk: chunk.index,
            attempt: attempt_no,
        });
        let input = translator_input(
            &ctx,
            &reference_ctx,
            &previous_translation,
            None,
            &window,
            &chunk.text,
            feedback.as_deref(),
            attempt_no,
        );
        let run = run_translator_attempt(client.as_ref(), &input, &wd, &ctx.ctl, sink.clone()).await;
// PARALLEL-4
    match run {
        TranslatorAttemptRun::Finished(boxed) => match *boxed {
            Ok((out, translator_usage, _streamed)) => {
            result.usage.add(&translator_usage);
            ctx.tx.send(AppEvent::TranslatorReturned {
                chapter,
                chunk: chunk.index,
                attempt: attempt_no,
                thought_process: out.thought_process.clone(),
                translated_preview: out.translated_text.chars().take(200).collect(),
                tokens: crate::model::TokenUsage {
                    prompt: translator_usage.prompt_tokens,
                    completion: translator_usage.completion_tokens,
                    total: translator_usage.total_tokens,
                },
            });
            let mut errors = guard_parallel_translation(
                &ctx.ws,
                ctx.target_language,
                &chunk.text,
                &out.translated_text,
            );
            // TEIL 3: dialogue-register audit for German. The pipeline only
            // resolves a speaker (translator POV tag → CHARACTERS.md); the
            // addressee is untracked, so it stays `None`. Violations join the
            // GuardFallback error list; a single implicated paragraph routes
            // to the narrowed span repair below.
            let mut dialogue_span: Option<DialogueSpanPlan> = None;
            if ctx.target_language == TargetLanguage::German {
                let speaker_name = out.pov.trim();
                let speaker = if speaker_name.is_empty() {
                    None
                } else {
                    characters::get(&ctx.ws, Some(speaker_name), None)
                        .into_iter()
                        .next()
                };
                let violations = audit::audit_dialogue_register(
                    ctx.target_language,
                    &out.translated_text,
                    speaker.as_ref(),
                    None,
                );
                if !violations.is_empty() {
                    for v in &violations {
                        errors.push(format!(
                            "dialogue register (para {}): {}",
                            v.p_idx + 1,
                            v.message
                        ));
                    }
                    dialogue_span =
                        dialogue_span_plan(&chunk.text, &out.translated_text, &violations);
                }
            }
            if errors.is_empty() {
                result.out = Some(out);
                return result;
            }
            ctx.tx.send(AppEvent::ChunkRetry {
                chapter,
                chunk: chunk.index,
                attempt: attempt_no,
                max: max + 1,
                feedback: errors.join("\n"),
            });
            let draft = out.translated_text.clone();
            let findings = errors.join("\n");
            // shortcut: a single-paragraph defect repairs via a marked span
            // (failing para flagged, rest read-only context) instead of
            // resending the full draft for open repair. Dialogue-register
            // violations ship ONLY the source neighbours + the failing draft
            // paragraph (source p_idx-1 when present, source p_idx, draft
            // p_idx); anything else keeps the existing full-draft fallback.
            let (repair_user_msg, span_splice) = match dialogue_span {
                Some(plan) => {
                    let refs: Vec<&str> = plan.paras.iter().map(String::as_str).collect();
                    let msg = crate::agents::prompts::build_span_repair_user_for_draft(
                        &refs,
                        plan.failing,
                        &plan.finding,
                    );
                    (msg, Some((plan.p_idx, plan.paras.len())))
                }
                None => match span_repair_target(&chunk.text, &draft, &errors) {
                    Some(failing) => {
                        let paras = paragraph_blocks(&draft);
                        (
                            crate::agents::prompts::build_span_repair_user_for_draft(
                                &paras, failing, &findings,
                            ),
                            None,
                        )
                    }
                    None => (
                        crate::agents::prompts::build_repair_user_for_draft(&draft, &findings),
                        None,
                    ),
                },
            };
            let mut repair = translator_input(
                &ctx,
                &reference_ctx,
                &previous_translation,
                None,
                &window,
                &chunk.text,
                Some(&repair_user_msg),
                attempt_no + 1,
            );
            repair.model = ctx.models.repair_model();
            ctx.tx.send(AppEvent::TranslatorRequested {
                chapter,
                chunk: chunk.index,
                attempt: attempt_no + 1,
            });
            let repair_sink = TranslatorEventSink::Buffered(std::sync::Arc::new(
                std::sync::Mutex::new(Vec::new()),
            ));
            match run_translator_attempt(client.as_ref(), &repair, &wd, &ctx.ctl, repair_sink)
                .await
            {
                TranslatorAttemptRun::Finished(repair_boxed) => match *repair_boxed {
                    Ok((repaired, repair_usage, _)) => {
                    result.usage.add(&repair_usage);
                    // TEIL 3: a dialogue span repair splices ONLY paragraph
                    // p_idx back — neighbours stay byte-identical — then
                    // re-audits the spliced draft. Anything unparseable keeps
                    // the original draft with its errors (never chapter text).
                    if let Some((p_idx, expected)) = span_splice {
                        match splice_span_repair(&draft, &repaired.translated_text, p_idx, expected) {
                            Some(spliced) => {
                                let repair_errors = guard_parallel_translation(
                                    &ctx.ws,
                                    ctx.target_language,
                                    &chunk.text,
                                    &spliced,
                                );
                                let mut fixed = repaired;
                                fixed.translated_text = spliced;
                                result.guard_errors = repair_errors;
                                result.out = Some(fixed);
                            }
                            None => {
                                result.guard_errors = errors;
                                result.out = Some(out);
                            }
                        }
                    } else {
                    let repair_errors = guard_parallel_translation(
                        &ctx.ws,
                        ctx.target_language,
                        &chunk.text,
                        &repaired.translated_text,
                    );
                    result.guard_errors = repair_errors;
                    result.out = Some(repaired);
                    }
                    }
                    Err(e) => {
                        result.guard_errors = errors;
                        let partial = e.partial_translated_text().trim().to_string();
                        if !partial.is_empty() {
                            let salvaged = strip_copied_continuity_for_language(
                                ctx.target_language,
                                &previous_translation,
                                &partial,
                            );
                            let mut fixed = out;
                            fixed.translated_text = if salvaged.trim().is_empty() {
                                partial
                            } else {
                                salvaged
                            };
                            result.out = Some(fixed);
                        } else {
                            result.out = Some(out);
                        }
                    }
                }
                TranslatorAttemptRun::Repeated(found) => {
                    result.guard_errors = errors;
                    result.out = found.map(|boxed| boxed.0);
                    return result;
                }
                TranslatorAttemptRun::Stalled(reason) => {
                    result.guard_errors =
                        vec![format!("repair stalled: {}", reason.describe())];
                    result.out = Some(out);
                    return result;
                }
            }
            return result;
        }
        Err(e) => {
            // Rate limits and pure infrastructure faults retire the lookahead:
            // the serial path holds (network hold) until the endpoint answers,
            // so speculation just stands down instead of burning budget.
            if e.is_rate_limited() || e.is_infra_hold() {
                result.aborted = Some(format!("translator rate-limited: {e}"));
                return result;
            }
            // Mirror the serial path: length cutoffs and refusals retry
            // with pointed feedback while attempts remain.
            if attempt_no < max {
                let fb: String = if e.is_content_policy_block() {
                    REFUSAL_RETRY_FEEDBACK.to_string()
                } else if e.is_length_truncation() {
                    LENGTH_RETRY_FEEDBACK.to_string()
                } else {
                    format!("translator error, retrying: {e}")
                };
                ctx.tx.send(AppEvent::ChunkRetry {
                    chapter,
                    chunk: chunk.index,
                    attempt: attempt_no,
                    max,
                    feedback: fb.clone(),
                });
                feedback = Some(fb);
                continue;
            }
            if e.is_provider_pressure() {
                result.aborted = Some(format!("translator rate-limited: {e}"));
            } else {
                result.guard_errors = vec![format!("translator failed: {e}")];
                let partial = e.partial_translated_text().trim();
                result.out = if partial.is_empty() {
                    None
                } else {
                    Some(TranslatorOut {
                        thought_process: ThoughtProcess::default(),
                        translated_text: partial.to_string(),
                        pov: String::new(),
                        new_characters: Vec::new(),
                        new_terms: Vec::new(),
                        continuity_notes: Vec::new(),
                    })
                };
            }
            return result;
        }
    }
        TranslatorAttemptRun::Repeated(found) => {
            result.guard_errors = vec!["repetition guard tripped".to_string()];
            result.out = found.map(|boxed| boxed.0);
            return result;
        }
        TranslatorAttemptRun::Stalled(reason) => {
            result.guard_errors = vec![format!("stall watchdog tripped: {}", reason.describe())];
            return result;
        }
    }
    }
}

/// Zero-call commit path: skip the orchestrator metadata turn when the chapter
/// was already pre-synced (or the chunk carries no discoveries).
pub(super) fn should_skip_orchestrator_turn(
    mode: crate::model::OrchestratorMode,
    has_discoveries: bool,
) -> bool {
    !has_discoveries || mode == crate::model::OrchestratorMode::ChapterPreSync
}
// PARALLEL-6a
/// AIMD slot controller for the parallel pool: start small (min(2, max)),
/// grow +1 every 3 consecutive error-free chunk completions up to `max`,
/// halve (min 1) on provider pressure (HTTP 429 / stream stall). The clean
/// streak resets on pressure, so regrowth waits out the backoff.
/// Classify an aborted worker result for AIMD: provider pressure carries the
/// `translator rate-limited` marker; the wrapped error text names HTTP 429
/// (`rate limited`) vs anything else (stall/transport backoff).
pub(super) fn aimd_pressure_kind(aborted: &str) -> Option<&'static str> {
    if !aborted.contains("rate-limited") {
        return None;
    }
    Some(if aborted.contains("rate limited") {
        "429"
    } else {
        "stall"
    })
}
