//! Drives the per-chapter / per-chunk pipeline and emits the UI `AppEvent` stream.
//! Image-only chapters skip agents; prose runs translate → audit → review. Approved
//! Target-language text is appended app-side; exhausted retries are committed
//! with a review-needed marker so the chapter can finish.

use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, Ordering};
#[cfg(test)]
use std::sync::atomic::{AtomicBool, AtomicU32};
use std::time::Duration;
#[cfg(test)]
use std::time::Instant;

#[cfg(test)]
use crate::agents::audit;
use crate::agents::audit::{
    normalize_japanese_punctuation_residue,
    strip_copied_continuity_for_language,
};
#[cfg(test)]
use std::collections::BTreeSet;
use crate::agents::chunk::Chunk;
#[cfg(test)]
#[cfg(test)]
use crate::agents::chunk::chunk_chapter;
use crate::agents::continuity;
use crate::agents::review_gate;
use crate::agents::reviewer::review_chunk;
use crate::llm::client::{ClientSet, LlmClient};
#[cfg(test)]
use crate::llm::tool_loop::run_tool_loop;
#[cfg(test)]
use crate::llm::ChatRequest;
use crate::llm::Usage;
use crate::model::{
    AgentModel, AppConfig, AppEvent, ChapterStatus, ChunkState, EventTx,
    LogLevel, ModelSet, ReviewVerdict, ReviewerOut, ServiceTier, SourceLanguage,
    TargetLanguage, TranslatorOut, UsageStats,
};
use crate::workspace::{Workspace, translation, volume_bible};
#[cfg(test)]
use crate::workspace::characters;
#[cfg(test)]
use crate::model::ThoughtProcess;
#[cfg(test)]
use crate::workspace::volume;
#[cfg(test)]
use crate::agents::coherence;
#[cfg(test)]
use crate::workspace::glossary;

/// Shared, cheap-to-clone run control toggled by the UI (p pause / s stop) and
/// polled by the pipeline between chunks. 0 = running, 1 = paused, 2 = stopped.
#[derive(Clone)]
pub struct RunControl(Arc<AtomicU8>);

impl RunControl {
    pub fn new() -> Self {
        Self(Arc::new(AtomicU8::new(0)))
    }
    pub fn stop(&self) {
        self.0.store(2, Ordering::Relaxed);
    }
    /// Pause↔resume toggle (no effect once stopped).
    pub fn toggle_pause(&self) {
        let _ = self
            .0
            .compare_exchange(0, 1, Ordering::Relaxed, Ordering::Relaxed)
            .or_else(|_| {
                self.0
                    .compare_exchange(1, 0, Ordering::Relaxed, Ordering::Relaxed)
            });
    }
    pub fn is_paused(&self) -> bool {
        self.0.load(Ordering::Relaxed) == 1
    }
    pub fn is_stopped(&self) -> bool {
        self.0.load(Ordering::Relaxed) == 2
    }
}

impl Default for RunControl {
    fn default() -> Self {
        Self::new()
    }
}

/// Queue shared by the UI and pipeline. Items are `(vol, chapter)` because chapter
/// numbers repeat across volumes.
///
/// `running` is kept out of `pending`; UI mutations only touch `pending`, so the
/// active chapter cannot be reordered or removed.
#[derive(Clone, Default)]
pub struct ChapterQueue(Arc<Mutex<QueueInner>>);

#[derive(Default)]
struct QueueInner {
    pending: VecDeque<(u32, u32)>,
    running: Option<(u32, u32)>,
}

impl ChapterQueue {
    pub fn new(items: Vec<(u32, u32)>) -> Self {
        Self(Arc::new(Mutex::new(QueueInner {
            pending: items.into_iter().collect(),
            running: None,
        })))
    }

    pub fn seed(&self, items: Vec<(u32, u32)>) {
        let mut g = self.0.lock().unwrap();
        for it in items {
            if g.running == Some(it) || g.pending.contains(&it) {
                continue;
            }
            g.pending.push_back(it);
        }
    }

    pub fn next(&self) -> Option<(u32, u32)> {
        let mut g = self.0.lock().unwrap();
        g.running = g.pending.pop_front();
        g.running
    }

    /// Pop the next item for `vol`, leaving other volumes queued.
    pub fn next_for(&self, vol: u32) -> Option<(u32, u32)> {
        let mut g = self.0.lock().unwrap();
        match g.pending.iter().position(|(v, _)| *v == vol) {
            Some(pos) => {
                let it = g.pending.remove(pos);
                g.running = it;
                it
            }
            None => {
                g.running = None;
                None
            }
        }
    }

    pub fn push_back(&self, vol: u32, ch: u32) -> bool {
        let mut g = self.0.lock().unwrap();
        let it = (vol, ch);
        if g.running == Some(it) || g.pending.contains(&it) {
            return false;
        }
        g.pending.push_back(it);
        true
    }

    /// Move a pending item by identity, never by UI position.
    pub fn move_item_up(&self, vol: u32, ch: u32) {
        let mut g = self.0.lock().unwrap();
        if let Some(pos) = g.pending.iter().position(|&it| it == (vol, ch))
            && pos > 0
        {
            g.pending.swap(pos, pos - 1);
        }
    }

    pub fn move_item_down(&self, vol: u32, ch: u32) {
        let mut g = self.0.lock().unwrap();
        if let Some(pos) = g.pending.iter().position(|&it| it == (vol, ch))
            && pos + 1 < g.pending.len()
        {
            g.pending.swap(pos, pos + 1);
        }
    }

    pub fn sort_by_number(&self) {
        let mut g = self.0.lock().unwrap();
        g.pending.make_contiguous().sort_unstable();
    }

    pub fn remove_item(&self, vol: u32, ch: u32) -> bool {
        let mut g = self.0.lock().unwrap();
        if let Some(pos) = g.pending.iter().position(|&it| it == (vol, ch)) {
            g.pending.remove(pos);
            true
        } else {
            false
        }
    }

    pub fn snapshot(&self) -> QueueSnapshot {
        let g = self.0.lock().unwrap();
        (g.running, g.pending.iter().copied().collect())
    }
}

pub type QueueSnapshot = (Option<(u32, u32)>, Vec<(u32, u32)>);

/// One volume's slice of an auto project-translate run: the volume number, its
/// optional label (for the `VolumeStarted` UI event), and the chapter queue.
#[derive(Clone, Debug)]
pub struct VolumePlan {
    pub vol: u32,
    pub label: Option<String>,
    pub chapters: Vec<u32>,
}

/// Running per-run chapter tallies, summed across every volume of a project run.
#[derive(Default)]
struct Totals {
    done: u32,
    failed: u32,
    need_review: u32,
}

/// How a volume's chapter loop ended.
enum Halt {
    /// All chapters processed; the run may continue to the next volume.
    Completed,
    /// The user stopped the run, or a chapter looped past its re-translate limit.
    /// Either way the whole run halts.
    Stopped,
}

/// How a chapter finished: ran to completion, completed with ≥1 chunk committed
/// unreviewed (flagged for a human), the user stopped the run, or it looped past
/// its re-translate limit (which aborts the whole run).
enum Outcome {
    Completed,
    NeedsReview,
    Stopped,
    Aborted { reason: String },
}

/// How a single chunk resolved: committed after approval, committed unreviewed
/// after exhausting its review attempts (the resilient path), or aborted without
/// writing when rate limits exhausted their retry budget.
enum ChunkOutcome {
    Committed,
    NeedsReview,
    Aborted { reason: String },
}

enum ReviewerAttemptRun {
    Finished(crate::llm::client::Result<(ReviewerOut, Usage)>),
    Stalled(LoopReason),
}

/// Everything one pipeline run needs: the per-provider clients, the project
/// workspace, the model set, the runtime config, the UI event channel, and the
/// shared pause/stop control. Each agent routes to the client for its configured
/// provider via [`ClientSet::for_agent`].
#[derive(Clone)]
pub struct PipelineCtx {
    pub clients: ClientSet,
    pub ws: Workspace,
    pub models: ModelSet,
    pub cfg: AppConfig,
    pub target_language: TargetLanguage,
    /// Detected language of the raw chapters (PROJECT.md, Auto when unknown).
    pub source_language: SourceLanguage,
    pub tx: EventTx,
    pub ctl: RunControl,
    /// The live chapter queue this run drains. Shared with the UI so chapters can be
    /// enqueued / reordered while the run is in flight (see [`ChapterQueue`]).
    pub queue: ChapterQueue,
}

impl PipelineCtx {
    /// The System One handle for this run: the decisions backend paired with the
    /// settings governing it, or `None` when no judgement is available.
    fn system_one(&self) -> Option<crate::llm::decisions::SystemOneHandle> {
        crate::llm::decisions::SystemOneHandle::new(self.clients.decisions(), &self.cfg.system_one)
    }

    /// Resolve the live client for an agent's configured provider, or an error
    /// naming the missing provider (the run preflight normally catches this).
    fn client_for(&self, agent: &AgentModel) -> anyhow::Result<Arc<dyn LlmClient>> {
        self.clients.for_agent(agent).ok_or_else(|| {
            anyhow::anyhow!(
                "no API key configured for {} (model {})",
                agent.provider.label(),
                agent.model
            )
        })
    }

    /// Derive the 1-based volume number from the workspace's `Vol_NN` directory
    /// name so the Orchestrator tool executor can rebuild a fresh `Workspace`.
    fn vol_number(&self) -> u32 {
        self.ws
            .vol_dir
            .file_name()
            .and_then(|s| s.to_str())
            .and_then(|name| name.strip_prefix("Vol_"))
            .and_then(|digits| digits.trim_start_matches('0').parse::<u32>().ok())
            .unwrap_or(1)
    }

    /// A clone of this context re-pointed at volume `vol` (same project root,
    /// shared client / config / event channel / run control). Used by the auto
    /// project-translate run to step through volumes with one set of controls.
    fn with_volume(&self, vol: u32) -> PipelineCtx {
        PipelineCtx {
            clients: self.clients.clone(),
            ws: Workspace::new(self.ws.root.clone(), vol),
            models: self.models.clone(),
            cfg: self.cfg.clone(),
            target_language: self.target_language,
            source_language: self.source_language,
            tx: self.tx.clone(),
            ctl: self.ctl.clone(),
            queue: self.queue.clone(),
        }
    }
}

/// Current volume bible text for system prompts (`""` when no bible exists
/// yet). Static for the whole volume, so every call in it shares the same
/// KV-cache-stable prefix.
fn bible_for(ctx: &PipelineCtx) -> String {
    volume_bible::volume_bible_text(&ctx.ws, ctx.vol_number())
}

/// Run the pipeline across `chapters` of one volume (in the given order),
/// emitting the full `AppEvent` sequence. A per-chapter failure is reported as
/// `ChapterFailed` but does NOT abort the run; `PipelineFinished` always fires at
/// the end.
pub async fn run_pipeline(ctx: PipelineCtx, chapters: Vec<u32>) -> anyhow::Result<()> {
    let wd = Watchdog::new(&ctx.cfg);
    let mut acc = Acc::default();
    let mut totals = Totals::default();
    let mut lookahead = LookaheadState::new(&ctx.cfg);
    let vol = ctx.vol_number();
    ctx.queue
        .seed(chapters.into_iter().map(|c| (vol, c)).collect());
    ensure_bible_before_volume(&ctx).await;
    maybe_run_prepass(&ctx, &mut acc).await;
    let halt = run_volume_chapters(&ctx, None, &wd, &mut acc, &mut totals, &mut lookahead).await;
    ctx.tx.send(AppEvent::PipelineFinished {
        chapters_done: totals.done,
        chapters_failed: totals.failed,
        chapters_need_review: totals.need_review,
        stopped: matches!(halt, Halt::Stopped),
        run: acc.run,
    });
    Ok(())
}

/// Run the auto project-translate: every volume's queued chapters in `plan` order,
/// under one shared run control / watchdog / cost accumulator, emitting a single
/// `PipelineFinished` at the very end. A `VolumeStarted` precedes each volume so
/// the UI re-points its running volume (chapter numbers repeat across volumes).
/// Stop and a loop-abort halt the whole project, not just the current volume.
pub async fn run_project_pipeline(ctx: PipelineCtx, plan: Vec<VolumePlan>) -> anyhow::Result<()> {
    let wd = Watchdog::new(&ctx.cfg);
    let mut acc = Acc::default();
    let mut totals = Totals::default();
    let mut stopped = false;
    let mut lookahead = LookaheadState::new(&ctx.cfg);

    for vp in &plan {
        if ctx.ctl.is_stopped() {
            stopped = true;
            break;
        }
        let vctx = ctx.with_volume(vp.vol);
        vctx.queue
            .seed(vp.chapters.iter().map(|&c| (vp.vol, c)).collect());
        vctx.tx.send(AppEvent::VolumeStarted {
            vol: vp.vol,
            label: vp.label.clone(),
        });
        vctx.tx.send(AppEvent::Log {
            level: LogLevel::Info,
            msg: format!(
                "translating Vol.{:02} · {} chapter(s)",
                vp.vol,
                vp.chapters.len()
            ),
        });
        ensure_bible_before_volume(&vctx).await;
        maybe_run_prepass(&vctx, &mut acc).await;
        let halt = run_volume_chapters(
            &vctx,
            Some(vp.vol),
            &wd,
            &mut acc,
            &mut totals,
            &mut lookahead,
        )
        .await;
        if matches!(halt, Halt::Stopped) {
            stopped = true;
            break;
        }
    }

    // Catch live-added chapters in volumes the plan already passed or never listed.
    while !stopped && !ctx.ctl.is_stopped() {
        let (_, pending) = ctx.queue.snapshot();
        let Some(&(vol, _)) = pending.first() else {
            break;
        };
        let vctx = ctx.with_volume(vol);
        vctx.tx.send(AppEvent::VolumeStarted { vol, label: None });
        ensure_bible_before_volume(&vctx).await;
        maybe_run_prepass(&vctx, &mut acc).await;
        let halt =
            run_volume_chapters(&vctx, Some(vol), &wd, &mut acc, &mut totals, &mut lookahead).await;
        if matches!(halt, Halt::Stopped) {
            stopped = true;
            break;
        }
    }

    ctx.tx.send(AppEvent::PipelineFinished {
        chapters_done: totals.done,
        chapters_failed: totals.failed,
        chapters_need_review: totals.need_review,
        stopped,
        run: acc.run,
    });
    Ok(())
}

/// Build a `UsageStats` from one API call's token + BYOK-aware cost usage.
fn stats_from_usage(u: &Usage) -> UsageStats {
    UsageStats {
        tokens: to_tokens(u),
        cost_usd: u.cost_usd(),
        tool_calls: 0,
    }
}

/// The two running totals one pipeline run maintains in parallel: `run` spans the
/// whole run (drives the run meter), `chapter` resets at each chapter boundary
/// (drives the chapter meter and the persisted per-chapter total).
#[derive(Default)]
struct Acc {
    run: UsageStats,
    chapter: UsageStats,
    /// Models whose served service tier has already been reported this run.
    tier_noted: HashSet<String>,
}

impl Acc {
    /// Fold one API call's token + cost usage into both totals.
    fn fold(&mut self, u: &Usage) {
        let s = stats_from_usage(u);
        self.run.add(&s);
        self.chapter.add(&s);
    }

    /// Fold `n` Orchestrator tool calls into both totals.
    fn add_tool_calls(&mut self, n: u32) {
        self.run.tool_calls = self.run.tool_calls.saturating_add(n);
        self.chapter.tool_calls = self.chapter.tool_calls.saturating_add(n);
    }
}

/// Report, once per model per run, whether the configured `service_tier` was
/// actually honored. OpenRouter bills whichever tier really served the request,
/// and a flex/priority ask silently falls back to the standard tier on models
/// without tier support — without this echo check the user believes the flex
/// discount (or priority speed-up) is in effect when it isn't.
fn note_served_tier(ctx: &PipelineCtx, acc: &mut Acc, agent: &AgentModel, usage: &Usage) {
    let Some(requested) = ctx.cfg.service_tier else {
        return;
    };
    let model = &agent.model;
    if !acc.tier_noted.insert(model.clone()) {
        return;
    }
    let tier = match requested {
        ServiceTier::Flex => "flex",
        ServiceTier::Priority => "priority",
    };
    let (level, msg) = match usage.served_tier {
        Some(served) if served.satisfies(requested) => (
            LogLevel::Info,
            format!("service tier {tier} active on {model}"),
        ),
        _ => (
            LogLevel::Warn,
            format!("service tier {tier} not applied on {model} — billed at the standard rate"),
        ),
    };
    ctx.tx.send(AppEvent::Log { level, msg });
}

/// Translate and review one chunk. Approved output is appended deterministically;
/// exhausted attempts commit the best/empty NeedsReview block. Only a Translator
/// that never yields anything can fail the chapter.
#[allow(clippy::too_many_arguments)]
async fn process_chunk_with_lookahead(
    ctx: &PipelineCtx,
    chapter: u32,
    chunk: &Chunk,
    acc: &mut Acc,
    wd: &Watchdog,
    pov: &mut Option<String>,
    prev_chunk_text: Option<&str>,
    mut prepared: Option<PreparedLookahead>,
    next_chunk: Option<&Chunk>,
    // Text of the chunk after `next_chunk` (serial loop only), so the
    // lookahead draft for `next_chunk` carries the exact same
    // next-head window it will see when it becomes current.
    next_next_text: Option<&str>,
    lookahead: &mut LookaheadState,
    next_prepared: &mut Option<PreparedLookahead>,
    owner: &LookaheadOwner,
) -> anyhow::Result<ChunkOutcome> {
    // Each step below counts as progress for the stall arm of the watchdog.
    wd.ping();
    ctx.tx.send(AppEvent::ChunkStateChanged {
        chapter,
        chunk: chunk.index,
        state: ChunkState::Queued,
    });

    // Context and continuity are stable across this chunk's attempts.
    let (reference_ctx, scope_usage) = build_scoped_reference_ctx(
        &ctx.ws,
        &chunk.text,
        prev_chunk_text,
        ctx.target_language,
        ctx.system_one().as_ref(),
        Some(&ctx.tx),
    )
    .await;
    acc.fold(&scope_usage);
    let audit_characters = target_characters(
        characters_for_chunk(&ctx.ws, &chunk.text, prev_chunk_text, MAX_CHARACTERS_IN_CTX),
        ctx.target_language,
    );
    let previous_translation =
        continuity::last_translated_sentences(&ctx.ws, chapter, ctx.cfg.continuity_sentences).await;

    let max = ctx.cfg.max_attempts.max(1);
    let mut feedback: Option<String> = None;
    // Keep the best non-refusal Thai so later hard errors can still yield NeedsReview.
    let mut candidate: Option<String> = None;
    // Every reviewer rejection so far, so retry 2+ sees the whole critique history
    // and stops repeating mistakes it was already told to fix.
    let mut past_reviews: Vec<String> = Vec::new();

    'attempts: for attempt in 1..=max {
        ctx.tx.send(AppEvent::ChunkStateChanged {
            chapter,
            chunk: chunk.index,
            state: ChunkState::Translating,
        });
        ctx.tx.send(AppEvent::ChapterStateChanged {
            chapter,
            state: ChapterStatus::Translating,
        });
        ctx.tx.send(AppEvent::TranslatorRequested {
            chapter,
            chunk: chunk.index,
            attempt,
        });

        let window = crate::agents::continuity::source_window(
            prev_chunk_text,
            next_chunk.map(|next| next.text.as_str()),
        );
        let canonical = translator_input(
            ctx,
            &reference_ctx,
            &previous_translation,
            pov.as_deref(),
            &window,
            &chunk.text,
            feedback.as_deref(),
            attempt,
        );
        let prepared_run = if attempt == 1 {
            match prepared.take() {
                Some(draft) => {
                    resolve_prepared_lookahead(ctx, draft, &canonical, acc, wd, lookahead).await
                }
                None => None,
            }
        } else {
            None
        };
        let translate_res = match prepared_run {
            Some(run) => run,
            None => {
                let translator_client = ctx.client_for(&canonical.model)?;
                run_translator_attempt(
                    translator_client.as_ref(),
                    &canonical,
                    wd,
                    &ctx.ctl,
                    TranslatorEventSink::Live {
                        tx: ctx.tx.clone(),
                        chapter,
                        chunk: chunk.index,
                        attempt,
                    },
                )
                .await
            }
        };

        let (out, t_usage, streamed_preview): (TranslatorOut, Usage, bool) = match translate_res {
            TranslatorAttemptRun::Finished(res) => match *res {
                Ok(o) => o,
                Err(e) => {
                    let partial = e.partial_translated_text().trim().to_string();
                    // Token-budget cutoffs need a tighter retry, not a verbatim replay.
                    let length_trunc = e.is_length_truncation();
                    // Retry while attempts remain; otherwise keep any usable Thai.
                    ctx.tx.send(AppEvent::Error {
                        context: format!("translator ch{chapter} chunk{}", chunk.index),
                        msg: e.to_string(),
                    });
                    // Transport already retried rate limits up to its budget; do not
                    // salvage or burn review attempts — abort without writing.
                    if e.is_rate_limited() {
                        return Ok(abort_on_rate_limit(ctx, chapter, chunk, "translator", &e));
                    }
                    if !partial.is_empty() {
                        if attempt < max {
                            let fb = if length_trunc {
                                LENGTH_RETRY_FEEDBACK
                            } else {
                                PARTIAL_STREAM_RETRY_FEEDBACK
                            };
                            emit_attempt_failed_retry(ctx, chapter, chunk, attempt, max, fb);
                            feedback = Some(retry_feedback_preserving_reviews(&past_reviews, fb));
                            continue;
                        }
                        // Prefer an earlier complete translation; otherwise salvage
                        // the partial stream and flag the chunk for human review.
                        let (translated, reason) = match candidate {
                            Some(translated) => (
                                translated,
                                length_reason(
                                    length_trunc,
                                    "translator stream stopped after partial output on the final attempt",
                                ),
                            ),
                            None => {
                                let salvaged = strip_copied_continuity_for_language(
                                    ctx.target_language,
                                    &previous_translation,
                                    &partial,
                                );
                                let translated = if salvaged.trim().is_empty() {
                                    partial.clone()
                                } else {
                                    salvaged
                                };
                                (
                                    translated,
                                    length_reason(
                                        length_trunc,
                                        "translator stream cut off mid-output; salvaged the partial translation for review",
                                    ),
                                )
                            }
                        };
                        return commit_chunk_needs_review(
                            ctx,
                            chapter,
                            chunk,
                            &translated,
                            attempt,
                            reason,
                        )
                        .await;
                    }
                    // Content-policy blocks need the de-escalation prompt, not replay.
                    let policy_block = e.is_content_policy_block();
                    if attempt < max {
                        if policy_block {
                            emit_attempt_failed_retry(
                                ctx,
                                chapter,
                                chunk,
                                attempt,
                                max,
                                REFUSAL_RETRY_FEEDBACK,
                            );
                            feedback = Some(retry_feedback_preserving_reviews(
                                &past_reviews,
                                REFUSAL_RETRY_FEEDBACK,
                            ));
                        } else if length_trunc {
                            emit_attempt_failed_retry(
                                ctx,
                                chapter,
                                chunk,
                                attempt,
                                max,
                                LENGTH_RETRY_FEEDBACK,
                            );
                            feedback = Some(retry_feedback_preserving_reviews(
                                &past_reviews,
                                LENGTH_RETRY_FEEDBACK,
                            ));
                        } else {
                            emit_attempt_failed_retry(
                                ctx,
                                chapter,
                                chunk,
                                attempt,
                                max,
                                &format!("translator error, retrying: {e}"),
                            );
                        }
                        continue;
                    }
                    match candidate {
                        Some(translated) => {
                            return commit_chunk_needs_review(
                                ctx,
                                chapter,
                                chunk,
                                &translated,
                                attempt,
                                format!("translator failed on the final attempt: {e}"),
                            )
                            .await;
                        }
                        // Nothing to keep; an empty NeedsReview chunk is retryable later.
                        None => {
                            let reason = if policy_block {
                                format!(
                                    "translator blocked by the model's content policy after {max} attempts ({e}) — try a different translator model for this chunk"
                                )
                            } else if length_trunc {
                                format!(
                                    "translator ran out of output tokens after {max} attempts — lower chunk_target_tokens in Settings, then re-run this chapter"
                                )
                            } else {
                                format!("translator produced no output after {max} attempts: {e}")
                            };
                            return commit_chunk_needs_review(
                                ctx, chapter, chunk, "", attempt, reason,
                            )
                            .await;
                        }
                    }
                }
            },
            TranslatorAttemptRun::Repeated(completed) => {
                if let Some(completed) = completed {
                    let usage = completed.1;
                    acc.fold(&usage);
                    note_served_tier(ctx, acc, &ctx.models.translator, &usage);
                    ctx.tx.send(AppEvent::UsageUpdate {
                        run: acc.run,
                        chapter: acc.chapter,
                    });
                }
                ctx.tx.send(AppEvent::Log {
                    level: LogLevel::Warn,
                    msg: format!(
                        "chapter {chapter} chunk {} output repeated — retrying chunk only ({attempt}/{max})",
                        chunk.index + 1
                    ),
                });
                if attempt < max {
                    emit_attempt_failed_retry(
                        ctx,
                        chapter,
                        chunk,
                        attempt,
                        max,
                        REPETITION_RETRY_FEEDBACK,
                    );
                    feedback = Some(retry_feedback_preserving_reviews(
                        &past_reviews,
                        REPETITION_RETRY_FEEDBACK,
                    ));
                    continue;
                }

                match candidate {
                    Some(translated) => {
                        let reason = format!(
                            "translator output kept repeating on chunk {} after {max} attempts; committed the best available result for review",
                            chunk.index + 1
                        );
                        return commit_chunk_needs_review(
                            ctx,
                            chapter,
                            chunk,
                            &translated,
                            attempt,
                            reason,
                        )
                        .await;
                    }
                    None => {
                        let reason = format!(
                            "translator output kept repeating on chunk {} after {max} attempts; no usable translation was produced",
                            chunk.index + 1
                        );
                        return commit_chunk_needs_review(ctx, chapter, chunk, "", attempt, reason)
                            .await;
                    }
                }
            }
            TranslatorAttemptRun::Stalled(reason) => {
                ctx.tx.send(AppEvent::Log {
                    level: LogLevel::Warn,
                    msg: format!(
                        "chapter {chapter} chunk {} translator stalled ({}) — retrying chunk only ({attempt}/{max})",
                        chunk.index + 1,
                        reason.describe()
                    ),
                });
                if attempt < max {
                    emit_attempt_failed_retry(
                        ctx,
                        chapter,
                        chunk,
                        attempt,
                        max,
                        STALL_RETRY_FEEDBACK,
                    );
                    feedback = Some(retry_feedback_preserving_reviews(
                        &past_reviews,
                        STALL_RETRY_FEEDBACK,
                    ));
                    continue;
                }

                match candidate {
                    Some(translated) => {
                        let reason = format!(
                            "translator stalled on chunk {} after {max} attempts; committed the best available result for review",
                            chunk.index + 1
                        );
                        return commit_chunk_needs_review(
                            ctx,
                            chapter,
                            chunk,
                            &translated,
                            attempt,
                            reason,
                        )
                        .await;
                    }
                    None => {
                        let reason = format!(
                            "translator stalled on chunk {} after {max} attempts; no usable translation was produced",
                            chunk.index + 1
                        );
                        return commit_chunk_needs_review(ctx, chapter, chunk, "", attempt, reason)
                            .await;
                    }
                }
            }
        };

        // Drop echoed continuity and normalize mechanical punctuation residue
        // before audit/review/append; neither needs another model turn.
        let translated = strip_copied_continuity_for_language(
            ctx.target_language,
            &previous_translation,
            &out.translated_text,
        );
        let translated = normalize_japanese_punctuation_residue(&translated);
        let refusal_feedback = refusal_retry_feedback(&translated);
        if refusal_feedback.is_none() && !translated.trim().is_empty() {
            candidate = Some(translated.clone());
        }
        // Carry the ending narrator forward even when this chunk becomes NeedsReview.
        // Otherwise the next chunk can inherit a stale pre-switch POV.
        if !out.pov.trim().is_empty() {
            *pov = Some(out.pov.trim().to_string());
        }
        let tok = to_tokens(&t_usage);
        acc.fold(&t_usage);
        note_served_tier(ctx, acc, &ctx.models.translator, &t_usage);
        ctx.tx.send(AppEvent::TranslatorReturned {
            chapter,
            chunk: chunk.index,
            attempt,
            thought_process: out.thought_process.clone(),
            // If the streaming path emitted translated_text deltas, avoid
            // appending the same chunk again when the final schema lands.
            translated_preview: if streamed_preview {
                String::new()
            } else {
                translated.clone()
            },
            tokens: tok,
        });
        ctx.tx.send(AppEvent::UsageUpdate {
            run: acc.run,
            chapter: acc.chapter,
        });

        if let Some(fb) = refusal_feedback {
            if attempt < max {
                emit_attempt_failed_retry(ctx, chapter, chunk, attempt, max, fb);
                feedback = Some(retry_feedback_preserving_reviews(&past_reviews, fb));
                continue;
            }

            match candidate {
                Some(best) => {
                    return commit_chunk_needs_review(
                        ctx,
                        chapter,
                        chunk,
                        &best,
                        attempt,
                        "translator returned a refusal or policy notice on the final attempt"
                            .to_string(),
                    )
                    .await;
                }
                // Keep refusal text out of the next chunk's continuity tail.
                None => {
                    return commit_chunk_needs_review(
                        ctx,
                        chapter,
                        chunk,
                        "",
                        attempt,
                        format!("translator returned only refusals after {max} attempts"),
                    )
                    .await;
                }
            }
        }

        let assessment = assess_draft(
            ctx,
            chunk,
            &translated,
            &previous_translation,
            &audit_characters,
            pov.as_deref(),
            wd,
        )
        .await;
        acc.fold(&assessment.usage);
        if let Some(summary) = &assessment.summary {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Info,
                msg: format!("ch{chapter} chunk{} {summary}", chunk.index),
            });
        }
        let audit_findings = assessment.blocking;
        let advisory = assessment.advisory;
        ctx.tx.send(AppEvent::ChunkStateChanged {
            chapter,
            chunk: chunk.index,
            state: ChunkState::Reviewing,
        });
        ctx.tx.send(AppEvent::ChapterStateChanged {
            chapter,
            state: ChapterStatus::Reviewing,
        });
        // The System One gate screens the chunk first when it is on. `None`
        // means defer, which is also where every gate failure lands — so the
        // gate can only save a reviewer call, never block or fail the chunk.
        let gate_outcome = match ctx.system_one() {
            Some(s1) => {
                wd.ping();
                ctx.tx.send(AppEvent::ReviewerRequested {
                    chapter,
                    chunk: chunk.index,
                    attempt,
                });
                let _wait = wd.external_wait();
                review_gate::try_review(
                    Some(&s1),
                    ctx.target_language,
                    &chunk.text,
                    &translated,
                    &reference_ctx,
                    &previous_translation,
                    &audit_findings,
                )
                .await
            }
            None => None,
        };

        // Missing Reviewer verdicts retry in place; the Thai already passed audit.
        // The gate's spend counts whether or not it reached a verdict: a call
        // that went out and deferred is still a call that was billed.
        let (gate_review, gate_usage) = match gate_outcome {
            Some(out) => {
                wd.ping();
                ctx.tx.send(AppEvent::Log {
                    level: LogLevel::Info,
                    msg: format!("ch{chapter} chunk{} {}", chunk.index, out.summary),
                });
                (out.review, out.usage)
            }
            None => (None, Usage::default()),
        };
        acc.fold(&gate_usage);

        let (review, r_usage) = match gate_review {
            Some(review) => (review, Usage::default()),
            None => {
                let mut review_attempt = 1u32;
                loop {
                    wd.ping();
                    ctx.tx.send(AppEvent::ReviewerRequested {
                        chapter,
                        chunk: chunk.index,
                        attempt,
                    });
                    let reviewer_client = ctx.client_for(&ctx.models.reviewer)?;
                    let result = {
                        let _wait = wd.external_wait();
                        let bible_md = bible_for(ctx);
                        let review = review_chunk(
                            reviewer_client.as_ref(),
                            &ctx.models.reviewer,
                            ctx.target_language,
                            ctx.source_language,
                            &canonical.style_md,
                            &bible_md,
                            &chunk.text,
                            &translated,
                            &reference_ctx,
                            &audit_findings,
                            &advisory,
                            &previous_translation,
                            review_attempt,
                        );
                        tokio::pin!(review);
                        let stalled = wd.watch_active_call_stall(&ctx.ctl);
                        tokio::pin!(stalled);
                        tokio::select! {
                            biased;
                            reason = &mut stalled => ReviewerAttemptRun::Stalled(reason),
                            r = &mut review => ReviewerAttemptRun::Finished(r),
                        }
                    };
                    match result {
                        ReviewerAttemptRun::Finished(Ok(r)) => {
                            if reviewer_rejected_without_actionable_feedback(&r.0, &audit_findings)
                            {
                                if review_attempt < max {
                                    ctx.tx.send(AppEvent::ChunkRetry {
                                    chapter,
                                    chunk: chunk.index,
                                    attempt: review_attempt,
                                    max,
                                    feedback:
                                        "reviewer rejected without feedback, retrying reviewer for an actionable correction list"
                                            .to_string(),
                                });
                                    review_attempt += 1;
                                    continue;
                                }
                                return commit_chunk_needs_review(
                                ctx,
                                chapter,
                                chunk,
                                &translated,
                                attempt,
                                format!(
                                    "reviewer rejected without feedback after {review_attempt} attempts; committed without review"
                                ),
                            )
                            .await;
                            }
                            break r;
                        }
                        ReviewerAttemptRun::Stalled(reason) => {
                            ctx.tx.send(AppEvent::Log {
                            level: LogLevel::Warn,
                            msg: format!(
                                "chapter {chapter} chunk {} reviewer stalled ({}) — retrying chunk only ({attempt}/{max})",
                                chunk.index + 1,
                                reason.describe()
                            ),
                        });
                            if attempt < max {
                                emit_attempt_failed_retry(
                                    ctx,
                                    chapter,
                                    chunk,
                                    attempt,
                                    max,
                                    STALL_RETRY_FEEDBACK,
                                );
                                feedback = Some(retry_feedback_preserving_reviews(
                                    &past_reviews,
                                    STALL_RETRY_FEEDBACK,
                                ));
                                continue 'attempts;
                            }
                            return commit_chunk_needs_review(
                            ctx,
                            chapter,
                            chunk,
                            &translated,
                            attempt,
                            format!(
                                "reviewer stalled on chunk {} after {max} attempts; committed without review",
                                chunk.index + 1
                            ),
                        )
                        .await;
                        }
                        ReviewerAttemptRun::Finished(Err(e)) => {
                            ctx.tx.send(AppEvent::Error {
                                context: format!("reviewer ch{chapter} chunk{}", chunk.index),
                                msg: e.to_string(),
                            });
                            if e.is_rate_limited() {
                                return Ok(abort_on_rate_limit(
                                    ctx, chapter, chunk, "reviewer", &e,
                                ));
                            }
                            if review_attempt < max {
                                ctx.tx.send(AppEvent::ChunkRetry {
                                    chapter,
                                    chunk: chunk.index,
                                    attempt: review_attempt,
                                    max,
                                    feedback: format!(
                                        "reviewer returned no verdict, retrying reviewer: {e}"
                                    ),
                                });
                                review_attempt += 1;
                                continue;
                            }
                            return commit_chunk_needs_review(
                            ctx,
                            chapter,
                            chunk,
                            &translated,
                            attempt,
                            format!(
                                "reviewer returned no verdict after {review_attempt} attempts; committed without review: {e}"
                            ),
                        )
                        .await;
                        }
                    }
                }
            }
        };
        wd.ping();
        acc.fold(&r_usage);
        note_served_tier(ctx, acc, &ctx.models.reviewer, &r_usage);
        ctx.tx.send(AppEvent::UsageUpdate {
            run: acc.run,
            chapter: acc.chapter,
        });

        let approved = review.approved() && audit_findings.is_empty();
        let fb_text = effective_feedback_text(&audit_findings, &review);
        ctx.tx.send(AppEvent::ReviewerReturned {
            chapter,
            chunk: chunk.index,
            attempt,
            verdict: if approved {
                ReviewVerdict::Approve
            } else {
                ReviewVerdict::Reject
            },
            feedback: if fb_text.is_empty() {
                None
            } else {
                Some(fb_text.clone())
            },
        });

        if approved {
            ctx.tx.send(AppEvent::ChunkStateChanged {
                chapter,
                chunk: chunk.index,
                state: ChunkState::Approved,
            });

            let bytes =
                translation::append_chunk(&ctx.ws, chapter, chunk.index as u32, &translated)
                    .await
                    .map_err(|e| anyhow::anyhow!("append chunk {} failed: {e}", chunk.index))?;

            ctx.tx.send(AppEvent::ChunkCommitted {
                chapter,
                chunk: chunk.index,
                bytes_written: bytes,
            });
            ctx.tx.send(AppEvent::ChunkStateChanged {
                chapter,
                chunk: chunk.index,
                state: ChunkState::Committed,
            });

            let mut spawned_lookahead = None;
            if lookahead.enabled
                && let Some(next) = next_chunk
            {
                let (input, scope_usage) = fresh_translator_input(
                    ctx,
                    chapter,
                    next,
                    Some(&chunk.text),
                    next_next_text,
                    pov.as_deref(),
                )
                .await;
                acc.fold(&scope_usage);
                match spawn_lookahead(ctx, chapter, next, input, owner) {
                    Ok(draft) => spawned_lookahead = Some(draft),
                    Err(error) => ctx.tx.send(AppEvent::Log {
                        level: LogLevel::Warn,
                        msg: format!(
                            "lookahead skipped · chapter {chapter} chunk {} · {error}",
                            next.index + 1
                        ),
                    }),
                }
            }

            // Metadata turns can exceed the stall window without streaming; ping
            // while they run so the watchdog only trips on a wedged turn.
            let orch = {
                let turn = run_orchestrator_metadata_turn(ctx, chapter, &out, &chunk.text);
                tokio::pin!(turn);
                loop {
                    tokio::select! {
                        biased;
                        r = &mut turn => break r,
                        _ = tokio::time::sleep(Duration::from_millis(120)) => {
                            wd.ping();
                            if (ctx.ctl.is_paused() || ctx.ctl.is_stopped())
                                && let Some(draft) = spawned_lookahead.take()
                            {
                                let reason = if ctx.ctl.is_stopped() {
                                    "the run stopped"
                                } else {
                                    "the run paused"
                                };
                                discard_prepared_lookahead(
                                    ctx,
                                    draft,
                                    acc,
                                    lookahead,
                                    reason,
                                )
                                .await;
                            }
                        },
                    }
                }
            };
            match orch {
                Ok((o_usage, n_tool_calls)) => {
                    acc.fold(&o_usage);
                    // A prefilter-skipped turn bills nothing: no tier note.
                    if o_usage.total_tokens > 0 {
                        note_served_tier(ctx, acc, &ctx.models.orchestrator, &o_usage);
                    }
                    acc.add_tool_calls(n_tool_calls as u32);
                    ctx.tx.send(AppEvent::UsageUpdate {
                        run: acc.run,
                        chapter: acc.chapter,
                    });
                }
                // Rate-limit exhaustion aborts the run; other metadata failures
                // stay best-effort so an approved chunk is never rolled back.
                Err(e) if error_is_rate_limited(&e) => {
                    return Ok(abort_on_rate_limit(ctx, chapter, chunk, "orchestrator", &e));
                }
                Err(e) => {
                    ctx.tx.send(AppEvent::Error {
                        context: format!("orchestrator ch{chapter} chunk{}", chunk.index),
                        msg: e.to_string(),
                    });
                }
            }

            *next_prepared = spawned_lookahead;

            return Ok(ChunkOutcome::Committed);
        }

        if attempt < max {
            emit_attempt_failed_retry(ctx, chapter, chunk, attempt, max, &fb_text);
            feedback = Some(combine_review_feedback(&past_reviews, &fb_text));
            past_reviews.push(fb_text);
        } else {
            let reason = if fb_text.is_empty() {
                "reviewer rejected after max attempts".to_string()
            } else {
                fb_text
            };
            // Register-hint rejections still carry translator discoveries:
            // persist them instead of dropping the chunk's new names.
            sync_lexicon_for_needs_review(ctx, acc, chapter, &out, &chunk.text, &translated).await;
            return commit_chunk_needs_review(ctx, chapter, chunk, &translated, max, reason).await;
        }
    }

    // Unreachable: the loop returns on approve, on the final rejection, and on a
    // terminal Translator/Reviewer error.
    anyhow::bail!(
        "chunk {} exhausted attempts without resolution",
        chunk.index
    )
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
async fn process_chunk(
    ctx: &PipelineCtx,
    chapter: u32,
    chunk: &Chunk,
    acc: &mut Acc,
    wd: &Watchdog,
    pov: &mut Option<String>,
    prev_chunk_text: Option<&str>,
) -> anyhow::Result<ChunkOutcome> {
    let mut lookahead = LookaheadState {
        enabled: false,
        pressure_failures: 0,
    };
    let mut next_prepared = None;
    let owner = LookaheadOwner::default();
    process_chunk_with_lookahead(
        ctx,
        chapter,
        chunk,
        acc,
        wd,
        pov,
        prev_chunk_text,
        None,
        None,
        None,
        &mut lookahead,
        &mut next_prepared,
        &owner,
    )
    .await
}
// ---------------------------------------------------------------------------
// Parallel chapter translation (spec S4): worker pool with ordered commit.
// The legacy serial loop above stays for `ReviewMode::Always`; the pool below
// serves `GuardFallback` (default) and `GuardOnly`.
// PARALLEL-6

mod presync;
mod repair;
mod review;
mod style_refine;
mod flow;
mod commit;
mod watchdog;
mod lookahead;
mod pool;
mod attempt;

use self::attempt::{
    build_scoped_reference_ctx, effective_feedback_text, fresh_translator_input,
    length_reason, refusal_retry_feedback,
    reviewer_rejected_without_actionable_feedback, run_translator_attempt,
    target_characters, to_tokens, translator_input, LENGTH_RETRY_FEEDBACK,
    PARTIAL_STREAM_RETRY_FEEDBACK, REFUSAL_RETRY_FEEDBACK, REPETITION_RETRY_FEEDBACK,
    STALL_RETRY_FEEDBACK,
};
#[cfg(test)]
use self::attempt::{build_reference_ctx, build_reference_ctx_for_language, contains_thai_script, target_glossary_terms};
#[cfg(test)]
use self::lookahead::abort_owned_lookahead;
use self::flow::{
    ensure_bible_before_volume, maybe_run_prepass, run_volume_chapters,
};
#[cfg(test)]
use self::pool::{
    ParallelChunkResult, ParallelSnapshot, aimd_pressure_kind, should_skip_orchestrator_turn,
    translate_chunk_parallel_worker,
};
#[cfg(test)]
use self::commit::{
    commit_parallel_chunk, pop_contiguous_ready, process_chapter_parallel,
};
use self::lookahead::{
    LookaheadOwner, LookaheadState, PreparedLookahead,
    TranslatorAttemptRun, TranslatorEventSink, discard_prepared_lookahead,
    resolve_prepared_lookahead, spawn_lookahead,
};
use self::watchdog::{LoopReason, Watchdog};
#[cfg(test)]
use self::watchdog::{looks_like_degenerate_repetition, source_repetition_budget};

use self::presync::{
    characters_for_chunk, glossary_terms_for_chunk,
    run_orchestrator_metadata_turn, sync_lexicon_for_needs_review,
};
#[cfg(test)]
use self::presync::{fold_presync_outcome, run_chapter_presync, spawn_next_chapter_presync};
use self::presync::{MAX_CHARACTERS_IN_CTX, MAX_GLOSSARY_IN_CTX};
#[cfg(test)]
use self::presync::{
    chunk_proper_nouns_covered, metadata_tool_rounds, presync_tool_rounds, proper_noun_candidates,
    term_in_chunk, ORCHESTRATOR_MAX_TOOL_ROUNDS, PRESYNC_TIMEOUT_SECS,
};
#[cfg(test)]
use self::repair::{dialogue_span_plan, guard_parallel_translation, paragraph_blocks, splice_span_repair, span_repair_target};
use self::review::{
    abort_on_rate_limit, assess_draft, combine_review_feedback,
    commit_chunk_needs_review, emit_attempt_failed_retry, error_is_rate_limited,
    retry_feedback_preserving_reviews,
};
#[cfg(test)]
use self::review::{reconcile_coherence_issue, strip_translation_markers};
#[cfg(test)]
use self::repair::{missing_glossary_stems, paragraph_block_ranges, splice_paragraph};
#[cfg(test)]
use self::style_refine::target_style_context;

#[cfg(test)]
mod tests;
