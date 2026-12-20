//! Parallel worker pool: snapshots, worker tasks and pool drain (from pipeline.rs; unchanged).

use std::time::Instant;

use super::PipelineCtx;
use super::attempt::{
    AttemptState, REPETITION_RETRY_FEEDBACK, build_scoped_reference_ctx, classify_translator_fail,
    run_translator_attempt, state_after_assessment, state_after_translator_fail, target_characters,
    target_glossary_terms, translator_input,
};
use super::lookahead::{TranslatorAttemptRun, TranslatorEventSink};
use super::presync::{MAX_CHARACTERS_IN_CTX, MAX_GLOSSARY_IN_CTX};
use super::repair::{
    dialogue_span_plan, guard_parallel_translation, guard_parallel_translation_with_speaker,
    span_repair_plan, splice_span_repair,
};
use super::snapshot::ChapterContextSnapshot;
use super::telemetry::{ChunkSpan, TelemetryHandle};
use super::watchdog::Watchdog;
use crate::agents::audit::{FindingKind, strip_copied_continuity_for_language};
use crate::agents::chunk::Chunk;
use crate::agents::continuity;
use crate::agents::translator::TranslatorStreamError;
use crate::llm::Usage;
use crate::model::{
    AgentModel, AppEvent, ChapterStatus, Character, ChunkState, LogLevel, TargetLanguage,
    ThoughtProcess, TranslatorOut, profile_for,
};

/// Volume-wide parallel-pool budget shared by concurrently running
/// chapters: ONE AIMD limiter + admission semaphore for the whole window,
/// so inter-chapter concurrency never multiplies translator streams (no
/// 429 storm) — a pressure event in any chapter halves admission for all,
/// and every clean chunk regrows the shared streak. Constructed once per
/// volume run by the chapter driver (serial and concurrent alike), so a
/// volume never resets its AIMD budget per chapter. The `None` fallback
/// in `commit.rs` keeps a per-chapter limiter for direct callers.
pub(super) struct SharedChapterPool {
    workers: usize,
    aimd: std::sync::Arc<crate::agents::aimd::AimdLimiter>,
    semaphore: std::sync::Arc<tokio::sync::Semaphore>,
}

impl SharedChapterPool {
    pub(super) fn new(workers: usize) -> Self {
        let aimd = std::sync::Arc::new(crate::agents::aimd::AimdLimiter::new(workers));
        let semaphore = std::sync::Arc::new(tokio::sync::Semaphore::new(aimd.slots().max(1)));
        Self {
            workers,
            aimd,
            semaphore,
        }
    }

    pub(super) fn workers(&self) -> usize {
        self.workers
    }

    pub(super) fn aimd(&self) -> &std::sync::Arc<crate::agents::aimd::AimdLimiter> {
        &self.aimd
    }

    pub(super) fn semaphore(&self) -> &std::sync::Arc<tokio::sync::Semaphore> {
        &self.semaphore
    }
}

/// Phase-stable inputs the parallel workers read through a shared lock.
/// Per-chapter domain data (glossary, characters, style, bible) arrives via
/// the immutable chapter snapshot passed alongside — never re-read here.
#[derive(Clone, Default)]
pub(super) struct ParallelSnapshot {
    pub(super) previous_translation: Vec<String>,
    /// M1 telemetry handle shared by the chapter's workers (`None` = off).
    pub(super) telemetry: Option<TelemetryHandle>,
}

/// Classify one translator failure for M1: always counts 429/5xx, and records
/// a retry cause only when the pipeline retries on it (`is_retry`).
pub(super) fn note_translator_error(
    span: &mut ChunkSpan,
    e: &TranslatorStreamError,
    is_retry: bool,
) {
    if e.is_rate_limited() {
        span.add_429();
        if is_retry {
            span.add_retry_cause("rate_limited");
        }
    } else if matches!(e.api_status(), Some(s) if (500..600).contains(&s)) {
        span.add_5xx();
        if is_retry {
            span.add_retry_cause("api_5xx");
        }
    } else if e.is_length_truncation() {
        if is_retry {
            span.add_retry_cause("length_truncation");
        }
    } else if e.is_content_policy_block() {
        if is_retry {
            span.add_retry_cause("content_policy");
        }
    } else if e.is_infra_hold() {
        if is_retry {
            span.add_retry_cause("infra_hold");
        }
    } else if is_retry {
        span.add_retry_cause("translator_error");
    }
}

/// AIMD pressure signal, set at the error source (never re-parsed from the
/// human-readable abort text).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PressureKind {
    RateLimited429,
    Stall,
}

impl PressureKind {
    pub(super) fn label(self) -> &'static str {
        match self {
            PressureKind::RateLimited429 => "429",
            PressureKind::Stall => "stall",
        }
    }
}

fn pressure_of(e: &TranslatorStreamError) -> PressureKind {
    if e.is_rate_limited() {
        PressureKind::RateLimited429
    } else {
        PressureKind::Stall
    }
}

/// One worker's verdict for exactly one chunk.
pub(super) struct ParallelChunkResult {
    pub(super) chunk: std::sync::Arc<Chunk>,
    /// Approved translation (`None` when nothing usable came back).
    pub(super) out: Option<TranslatorOut>,
    pub(super) usage: Usage,
    pub(super) translator_model: AgentModel,
    pub(super) guard_errors: Vec<String>,
    /// Fatal worker-side failure (missing key, transport): aborts the chapter.
    pub(super) aborted: Option<String>,
    /// Typed AIMD pressure, set where `aborted` is produced from a 429/infra fault.
    pub(super) pressure: Option<PressureKind>,
}

impl ParallelChunkResult {
    /// A genuinely clean chunk: approved output, no guard findings, no
    /// typed provider pressure and no fatal abort. Repetition/stall
    /// guard trips, guard failures (incl. failed repairs) and empty
    /// needs-review shells all carry `guard_errors` or no `out`, so they
    /// never count toward AIMD regrowth.
    pub(super) fn is_clean(&self) -> bool {
        self.pressure.is_none()
            && self.aborted.is_none()
            && self.guard_errors.is_empty()
            && self.out.is_some()
    }
}

/// RAII count of translator attempts currently inside
/// `run_translator_attempt` (streaming or waiting on the transport). The
/// dispatcher stall guard defers while any attempt is active: the stream
/// feed pings the per-attempt watchdog, whose active-call stall arm is
/// authoritative for a quiet stream — the dispatcher only trips when no
/// attempt is active and nothing completed for the whole guard window.
pub(super) struct ActiveAttemptGuard(std::sync::Arc<std::sync::atomic::AtomicUsize>);

impl ActiveAttemptGuard {
    pub(super) fn new(counter: &std::sync::Arc<std::sync::atomic::AtomicUsize>) -> Self {
        counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Self(counter.clone())
    }
}

impl Drop for ActiveAttemptGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Resolve the pool dialogue speaker from the translator POV tag.
/// Register-driven like the audit side (`audit_dialogue_register`
/// reads `profile.register`): only targets whose profile carries
/// register terms resolve a speaker; profile-less targets stay
/// `None`. `lookup` is the snapshot roster lookup (`Some(name)`).
pub(super) fn resolve_pool_speaker(
    target: TargetLanguage,
    pov: &str,
    lookup: impl FnOnce(&str) -> Vec<Character>,
) -> Option<Character> {
    profile_for(target.code()).register?;
    let speaker_name = pov.trim();
    if speaker_name.is_empty() {
        return None;
    }
    lookup(speaker_name).into_iter().next()
}

/// M1 wrapper: creates the per-chunk telemetry span, derives the outcome
/// from the inner result and emits exactly one JSONL record on drop —
/// including early-return paths. `predecessor_translation` is the P2
/// continuity override (`None` = frozen chapter-start snapshot).
#[allow(clippy::too_many_arguments)]
pub(super) async fn translate_chunk_parallel_worker(
    ctx: PipelineCtx,
    chapter: u32,
    chunk: std::sync::Arc<Chunk>,
    prev_text: Option<std::sync::Arc<str>>,
    next_text: Option<std::sync::Arc<str>>,
    predecessor_translation: Option<Vec<String>>,
    snapshot: std::sync::Arc<tokio::sync::RwLock<ParallelSnapshot>>,
    stagger_ms: u64,
    semaphore: std::sync::Arc<tokio::sync::Semaphore>,
    context: std::sync::Arc<ChapterContextSnapshot>,
    active_attempts: std::sync::Arc<std::sync::atomic::AtomicUsize>,
) -> ParallelChunkResult {
    let chunk_index = chunk.index;
    let handle = snapshot.read().await.telemetry.clone();
    let mut span = ChunkSpan::new(chapter, chunk_index, handle);
    // M8: attribute M1 usage to the translator model (guard repairs fold into
    // the same record, so the means include repair overhead — conservative).
    span.set_model(ctx.models.translator.model.as_str());
    span.set_scene_start(chunk.start);
    // Admission-slot sample (semaphore permits mirror the AIMD limiter: the
    // commit wrapper forgets/adds permits in lockstep with on_pressure/on_clean).
    span.set_aimd_slots(semaphore.available_permits());
    let result = translate_chunk_parallel_worker_inner(
        ctx,
        chapter,
        chunk,
        prev_text,
        next_text,
        predecessor_translation,
        snapshot,
        stagger_ms,
        semaphore,
        context,
        active_attempts,
        &mut span,
    )
    .await;
    span.set_usage(&result.usage);
    span.set_outcome(if result.aborted.is_some() {
        "aborted"
    } else if result.out.is_none() || !result.guard_errors.is_empty() {
        "needs_review"
    } else {
        "committed"
    });
    result
}

// PARALLEL-3
/// Translate exactly one chunk inside the pool: build the request from the
/// shared snapshot, run a single translator pass, then the deterministic
/// guard. GuardFallback repairs once with the error list; GuardOnly and a
/// still-failing repair land as review-needed (uncertain verdicts never touch
/// the chapter text beyond the needs-review banner).
#[allow(clippy::too_many_arguments)]
async fn translate_chunk_parallel_worker_inner(
    ctx: PipelineCtx,
    chapter: u32,
    chunk: std::sync::Arc<Chunk>,
    prev_text: Option<std::sync::Arc<str>>,
    next_text: Option<std::sync::Arc<str>>,
    predecessor_translation: Option<Vec<String>>,
    snapshot: std::sync::Arc<tokio::sync::RwLock<ParallelSnapshot>>,
    stagger_ms: u64,
    semaphore: std::sync::Arc<tokio::sync::Semaphore>,
    context: std::sync::Arc<ChapterContextSnapshot>,
    active_attempts: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    span: &mut ChunkSpan,
) -> ParallelChunkResult {
    let model = ctx.models.translator.clone();
    let mut result = ParallelChunkResult {
        chunk: chunk.clone(),
        out: None,
        usage: Usage::default(),
        translator_model: model.clone(),
        guard_errors: Vec::new(),
        aborted: None,
        pressure: None,
    };
    let enqueue_at = Instant::now();
    // The cfg(test) guard zeroes the stagger for tests (no real sleeps in
    // unit tests); the helper itself is guard-free and tested directly.
    let stagger_ms = if cfg!(test) { 0 } else { stagger_ms };
    let _permit = match acquire_after_stagger(semaphore, stagger_ms).await {
        Ok(permit) => permit,
        Err(_) => {
            result.aborted = Some("worker semaphore closed".to_string());
            return result;
        }
    };
    span.set_queue_wait(enqueue_at.elapsed().as_millis() as u64);
    ctx.tx.send(AppEvent::ChunkStateChanged {
        chapter,
        chunk: chunk.index,
        state: ChunkState::Translating,
    });
    ctx.tx.send(AppEvent::ChapterStateChanged {
        chapter,
        state: ChapterStatus::Translating,
    });
    let reference_ctx = build_scoped_reference_ctx(
        &context,
        &chunk.text,
        prev_text.as_deref(),
        ctx.target_language,
        Some(&ctx.tx),
    );
    let profile = profile_for(&ctx.source_language.resolve_for_text(&chunk.text));
    let window = continuity::source_window_at_with_profile(
        prev_text.as_deref(),
        next_text.as_deref(),
        chunk.start.is_break(),
        &profile,
    );
    // P2 continuity chaining: a finished predecessor's tail (computed by the
    // dispatcher at spawn) wins over the frozen chapter-start snapshot;
    // `None` keeps today's snapshot fallback.
    let previous_translation = match predecessor_translation {
        Some(tail) => tail,
        None => snapshot.read().await.previous_translation.clone(),
    };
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
    // M6: translation lane — holds a central per-provider slot for the whole
    // chunk (attempts + guard repair) so background work yields to translation.
    let _lane_guard = crate::llm::client::translation_guard(client.as_ref()).await;
    let wd = Watchdog::new(&ctx.cfg);
    let sink =
        TranslatorEventSink::Buffered(std::sync::Arc::new(std::sync::Mutex::new(Vec::new())));
    loop {
        attempt_no += 1;
        ctx.tx.send(AppEvent::TranslatorRequested {
            chapter,
            chunk: chunk.index,
            attempt: attempt_no,
        });
        let input = translator_input(
            &ctx,
            &context,
            &reference_ctx,
            &previous_translation,
            None,
            &window,
            &chunk.text,
            feedback.as_deref(),
            attempt_no,
        );
        span.set_cache_tags(&input);
        let t0 = Instant::now();
        let tm = ctx.translation_memory();
        let run = {
            let _active = ActiveAttemptGuard::new(&active_attempts);
            run_translator_attempt(
                client.as_ref(),
                &input,
                tm.as_deref(),
                &wd,
                &ctx.ctl,
                sink.clone(),
                Some(
                    crate::debug::bus::DebugScope::new("translator")
                        .with_chapter(chapter)
                        .with_chunk(chunk.index, attempt_no),
                ),
            )
            .await
        };
        let gen_ms = t0.elapsed().as_millis() as u64;
        let ttft_ms = wd
            .first_feed()
            .map(|t| t.saturating_duration_since(t0).as_millis() as u64);
        span.add_attempt(gen_ms, ttft_ms);
        // PARALLEL-4
        match run {
            TranslatorAttemptRun::Finished(boxed) => match *boxed {
                Ok((mut out, translator_usage, _streamed)) => {
                    result.usage.add(&translator_usage);
                    ctx.tx.send(AppEvent::TranslatorReturned {
                        chapter,
                        chunk: chunk.index,
                        attempt: attempt_no,
                        thought_process: std::mem::take(&mut out.thought_process),
                        translated_preview: out.translated_text.chars().take(200).collect(),
                        tokens: crate::model::TokenUsage {
                            prompt: translator_usage.prompt_tokens,
                            completion: translator_usage.completion_tokens,
                            total: translator_usage.total_tokens,
                        },
                    });
                    let g0 = Instant::now();
                    let guard_terms = target_glossary_terms(
                        context.glossary_terms_for_chunk(&chunk.text, MAX_GLOSSARY_IN_CTX),
                        ctx.target_language,
                    );
                    let guard_characters = target_characters(
                        context.characters_for_chunk(
                            &chunk.text,
                            prev_text.as_deref(),
                            MAX_CHARACTERS_IN_CTX,
                        ),
                        ctx.target_language,
                    );
                    // TEIL 3: dialogue register rides the shared `assess`
                    // core (pool flags), driven by the target profile's
                    // register terms. The pipeline only resolves a speaker
                    // (translator POV tag → snapshot roster) for register
                    // profiles; the addressee is untracked, so it stays
                    // `None` inside the guard. Violations already sit in
                    // `verdict.errors`; a single implicated paragraph routes
                    // to the narrowed span repair below.
                    let speaker = resolve_pool_speaker(ctx.target_language, &out.pov, |name| {
                        context.character_lookup(Some(name), None)
                    });
                    let verdict = guard_parallel_translation_with_speaker(
                        &guard_terms,
                        &guard_characters,
                        ctx.target_language,
                        &chunk.text,
                        &out.translated_text,
                        speaker.as_ref(),
                    );
                    let errors = verdict.errors;
                    let advisory = verdict.advisory;
                    crate::debug::bus::global().record_guard(
                        chapter,
                        chunk.index,
                        attempt_no,
                        &errors,
                        &advisory,
                    );
                    span.add_guard_ms(g0.elapsed().as_millis() as u64);
                    span.add_findings(
                        FindingKind::Mechanical,
                        (errors.len() + advisory.len()) as u32,
                    );
                    let dialogue_span = if verdict.dialogue_violations.is_empty() {
                        None
                    } else {
                        dialogue_span_plan(
                            &chunk.text,
                            &out.translated_text,
                            &verdict.dialogue_violations,
                        )
                    };
                    if let AttemptState::Draft = state_after_assessment(errors.is_empty(), true) {
                        if !advisory.is_empty() {
                            ctx.tx.send(AppEvent::Log {
                                level: LogLevel::Warn,
                                msg: format!(
                                    "ch{chapter} chunk{} parallel guard advisory ({}): {}",
                                    chunk.index,
                                    advisory.len(),
                                    advisory.join("; ")
                                ),
                            });
                        }
                        result.out = Some(out);
                        return result;
                    }
                    let mut findings = errors.join("\n");
                    if !advisory.is_empty() {
                        findings.push_str(
                            "\n\nAdvisory findings (not hard failures; apply only where source/context requires):\n",
                        );
                        findings.push_str(&advisory.join("\n"));
                    }
                    ctx.tx.send(AppEvent::ChunkRetry {
                        chapter,
                        chunk: chunk.index,
                        attempt: attempt_no,
                        max: max + 1,
                        feedback: findings.clone(),
                    });
                    let draft: &str = &out.translated_text;
                    // shortcut: a single-paragraph defect repairs via a narrowed
                    // span window (failing para flagged, minimal context only:
                    // draft predecessor + failing source para + failing draft
                    // para) instead of resending the full draft for open
                    // repair. Dialogue-register violations ship ONLY the source
                    // neighbours + the failing draft paragraph (source p_idx-1
                    // when present, source p_idx, draft p_idx); generic guard
                    // errors ship the `span_repair_plan` window. No unique span
                    // keeps the existing full-draft fallback.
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
                        None => match span_repair_plan(&chunk.text, draft, &errors) {
                            Some(plan) => {
                                let refs: Vec<&str> =
                                    plan.paras.iter().map(String::as_str).collect();
                                let msg = crate::agents::prompts::build_span_repair_user_for_draft(
                                    &refs,
                                    plan.failing,
                                    &plan.finding,
                                );
                                (msg, Some((plan.p_idx, plan.paras.len())))
                            }
                            None => (
                                crate::agents::prompts::build_repair_user_for_draft(
                                    draft, &findings,
                                ),
                                None,
                            ),
                        },
                    };
                    let mut repair = translator_input(
                        &ctx,
                        &context,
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
                    let r0 = Instant::now();
                    let repair_run = {
                        let _active = ActiveAttemptGuard::new(&active_attempts);
                        run_translator_attempt(
                            client.as_ref(),
                            &repair,
                            tm.as_deref(),
                            &wd,
                            &ctx.ctl,
                            repair_sink,
                            Some(
                                crate::debug::bus::DebugScope::new("translator")
                                    .with_chapter(chapter)
                                    .with_chunk(chunk.index, attempt_no + 1),
                            ),
                        )
                        .await
                    };
                    // M1: the guard repair is one more translator call.
                    let repair_ms = r0.elapsed().as_millis() as u64;
                    span.add_repair_ms(repair_ms);
                    span.add_attempt(
                        repair_ms,
                        wd.first_feed()
                            .map(|t| t.saturating_duration_since(r0).as_millis() as u64),
                    );
                    span.add_retry_cause("guard_repair");
                    match repair_run {
                        TranslatorAttemptRun::Finished(repair_boxed) => match *repair_boxed {
                            Ok((repaired, repair_usage, _)) => {
                                result.usage.add(&repair_usage);
                                // A span repair (dialogue or generic window) splices ONLY
                                // paragraph p_idx back — neighbours stay byte-identical —
                                // then re-audits the spliced draft. Anything
                                // unparseable keeps the original draft with its errors
                                // (never chapter text).
                                if let Some((p_idx, expected)) = span_splice {
                                    match splice_span_repair(
                                        draft,
                                        &repaired.translated_text,
                                        p_idx,
                                        expected,
                                    ) {
                                        Some(spliced) => {
                                            // Re-Guard: only the hard tier decides
                                            // the verdict; advisory was already in
                                            // the repair findings above.
                                            let repair_errors = guard_parallel_translation(
                                                &guard_terms,
                                                &guard_characters,
                                                ctx.target_language,
                                                &chunk.text,
                                                &spliced,
                                            )
                                            .errors;
                                            crate::debug::bus::global().record_guard(
                                                chapter,
                                                chunk.index,
                                                attempt_no,
                                                &repair_errors,
                                                &[],
                                            );
                                            let mut fixed = repaired;
                                            fixed.translated_text = spliced;
                                            result.guard_errors = match state_after_assessment(
                                                repair_errors.is_empty(),
                                                false,
                                            ) {
                                                AttemptState::Draft => Vec::new(),
                                                _ => repair_errors,
                                            };
                                            result.out = Some(fixed);
                                        }
                                        None => {
                                            result.guard_errors = errors;
                                            result.out = Some(out);
                                        }
                                    }
                                } else {
                                    let repair_errors = guard_parallel_translation(
                                        &guard_terms,
                                        &guard_characters,
                                        ctx.target_language,
                                        &chunk.text,
                                        &repaired.translated_text,
                                    )
                                    .errors;
                                    crate::debug::bus::global().record_guard(
                                        chapter,
                                        chunk.index,
                                        attempt_no,
                                        &repair_errors,
                                        &[],
                                    );
                                    result.guard_errors = match state_after_assessment(
                                        repair_errors.is_empty(),
                                        false,
                                    ) {
                                        AttemptState::Draft => Vec::new(),
                                        _ => repair_errors,
                                    };
                                    result.out = Some(repaired);
                                }
                            }
                            Err(e) => {
                                note_translator_error(span, &e, false);
                                if e.is_provider_pressure() {
                                    result.pressure = Some(pressure_of(&e));
                                }
                                result.guard_errors = errors;
                                // M10 partial-stream policy (repair path): same
                                // salvage-or-flagged rule as the serial worker —
                                // a mid-stream failure keeps its Thai
                                // (echo stripped) for a flagged commit, never dropped.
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
                        },
                        TranslatorAttemptRun::Repeated(found) => {
                            span.add_stall();
                            result.guard_errors = errors;
                            result.out = found.map(|boxed| boxed.0);
                            return result;
                        }
                        TranslatorAttemptRun::Stalled(reason) => {
                            span.add_stall();
                            result.pressure = Some(PressureKind::Stall);
                            result.guard_errors =
                                vec![format!("repair stalled: {}", reason.describe())];
                            result.out = Some(out);
                            return result;
                        }
                    }
                    return result;
                }
                Err(e) => {
                    // Same classification as the serial worker; control flow
                    // differs deliberately: rate limits and pure infrastructure
                    // faults retire the lookahead here (the serial path holds
                    // until the endpoint answers), so speculation stands down
                    // instead of burning budget.
                    let has_partial = !e.partial_translated_text().trim().is_empty();
                    match state_after_translator_fail(&classify_translator_fail(
                        &e,
                        has_partial,
                        attempt_no,
                        max,
                    )) {
                        AttemptState::Aborted | AttemptState::Draft => {
                            note_translator_error(span, &e, false);
                            result.pressure = Some(pressure_of(&e));
                            result.aborted = Some(format!("translator rate-limited: {e}"));
                            return result;
                        }
                        AttemptState::Retry { feedback: fb, .. } => {
                            note_translator_error(span, &e, true);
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
                        AttemptState::NeedsReview { .. } => {
                            if e.is_provider_pressure() {
                                note_translator_error(span, &e, false);
                                result.pressure = Some(pressure_of(&e));
                                result.aborted = Some(format!("translator rate-limited: {e}"));
                            } else {
                                result.guard_errors = vec![format!("translator failed: {e}")];
                                // M10: `None` (no usable Thai) still commits — the
                                // ordered commit turns it into an empty flagged shell,
                                // so the gap stays visible and re-runnable, never lost.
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
                        }
                    }
                    return result;
                }
            },
            TranslatorAttemptRun::Repeated(found) => {
                span.add_stall();
                span.add_retry_cause("repetition");
                // A3: serial parity — retry with repetition feedback while
                // attempts remain instead of returning needs-review at once.
                // The last attempt keeps today's behavior.
                if attempt_no < max {
                    ctx.tx.send(AppEvent::ChunkRetry {
                        chapter,
                        chunk: chunk.index,
                        attempt: attempt_no,
                        max,
                        feedback: REPETITION_RETRY_FEEDBACK.to_string(),
                    });
                    feedback = Some(REPETITION_RETRY_FEEDBACK.to_string());
                    continue;
                }
                result.guard_errors = vec!["repetition guard tripped".to_string()];
                result.out = found.map(|boxed| boxed.0);
                return result;
            }
            TranslatorAttemptRun::Stalled(reason) => {
                span.add_stall();
                span.add_retry_cause("stall");
                result.pressure = Some(PressureKind::Stall);
                result.guard_errors =
                    vec![format!("stall watchdog tripped: {}", reason.describe())];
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
// AIMD slot controller for the parallel pool: start small (min(2, max)),
// grow +1 every 3 consecutive error-free chunk completions up to `max`,
// halve (min 1) on provider pressure (HTTP 429 / stream stall). The clean
// streak resets on pressure, so regrowth waits out the backoff.
// AIMD pressure arrives typed on `ParallelChunkResult.pressure`, set at the
// error source via `pressure_of`.

/// Wait for the admission permit while the dispatch stagger elapses
/// concurrently: the worker proceeds at max(stagger, queue wait)
/// instead of paying both serially. With a free permit the stagger
/// still fully elapses before the caller continues (behavior unchanged);
/// under contention the queue wait overlaps the stagger instead of
/// adding to it. `join!` keeps the acquire queued the whole time, so
/// no fair-queue place is lost.
async fn acquire_after_stagger(
    semaphore: std::sync::Arc<tokio::sync::Semaphore>,
    stagger_ms: u64,
) -> Result<tokio::sync::OwnedSemaphorePermit, tokio::sync::AcquireError> {
    let (_staggered, permit) = tokio::join!(
        tokio::time::sleep(std::time::Duration::from_millis(stagger_ms)),
        semaphore.acquire_owned()
    );
    permit
}

#[cfg(test)]
mod stagger_tests {
    use super::acquire_after_stagger;
    use std::time::Duration;

    #[tokio::test]
    async fn free_permit_still_elapses_the_stagger() {
        let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(1));
        let start = std::time::Instant::now();
        let _permit = acquire_after_stagger(sem, 60).await.expect("permit");
        let elapsed = start.elapsed();
        assert!(
            elapsed >= Duration::from_millis(50),
            "stagger must elapse even with a free permit: {elapsed:?}"
        );
    }

    #[tokio::test]
    async fn contended_permit_overlaps_the_stagger() {
        let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(0));
        let releaser = sem.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(150)).await;
            releaser.add_permits(1);
        });
        let start = std::time::Instant::now();
        let _permit = acquire_after_stagger(sem, 150).await.expect("permit");
        let elapsed = start.elapsed();
        // max(150, 150) ≈ 150 ms; the old serial stagger-then-acquire
        // would take >= 300 ms.
        assert!(
            elapsed >= Duration::from_millis(130),
            "permit arrives only at ~150 ms: {elapsed:?}"
        );
        assert!(
            elapsed < Duration::from_millis(260),
            "stagger and queue wait must overlap, not sum: {elapsed:?}"
        );
    }

    #[tokio::test]
    async fn zero_stagger_acquires_without_delay() {
        let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(1));
        let start = std::time::Instant::now();
        let _permit = acquire_after_stagger(sem, 0).await.expect("permit");
        assert!(
            start.elapsed() < Duration::from_millis(100),
            "zero stagger must not delay a free permit"
        );
    }
}
