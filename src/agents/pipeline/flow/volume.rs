//! Volume driver: bible/prepass hooks and the serial/concurrent chapter queues.

use std::collections::{BTreeMap, HashSet};

use std::time::Duration;

use super::super::commit::pop_contiguous_ready;
use super::super::curator::{CuratorHandle, join_and_apply_curator, volume_end_condense};
use super::super::lookahead::LookaheadState;
use super::super::pool::SharedChapterPool;
use super::super::presync::{PresyncOutcome, fold_presync_outcome, spawn_chapter_presync};
use super::super::presync_structured::join_presync_outcome;
use super::super::telemetry::TelemetryHandle;
use super::super::watchdog::Watchdog;
use super::super::{
    Acc, Halt, Outcome, PipelineCtx, Totals, emit_usage, note_served_tier, stats_from_usage,
};
use crate::agents::prepass;
use crate::model::{AppEvent, ChapterStatus, LogLevel, UsageStats};
use crate::workspace::{volume, volume_bible};

use super::chapter::process_chapter_watched;

/// Volume-hoisted token-budget manager (R9.1): one per volume, observed
/// incrementally per chapter instead of a fresh full telemetry replay
/// per chapter.
pub(super) type SharedBudgetManager =
    std::sync::Arc<tokio::sync::Mutex<crate::agents::context::budget::TokenBudgetManager>>;

fn new_shared_budget_manager() -> SharedBudgetManager {
    std::sync::Arc::new(tokio::sync::Mutex::new(
        crate::agents::context::budget::TokenBudgetManager::new(),
    ))
}

/// TEIL 1 hook: build `Vol_NN/volume_bible.md` once per volume before its
/// chapters run (LLM-written, orchestrator-driven). Best-effort — on any
/// failure translation proceeds with an empty bible and behaves exactly as
/// before; volumes with <2 chapters or a pre-existing bible are no-ops
/// inside `ensure_volume_bible`.
pub(in crate::agents::pipeline) async fn ensure_bible_before_volume(ctx: &PipelineCtx) {
    // Generic profile (U13): the volume bible is a literary-profile
    // feature — generic volumes run without bible generation.
    if !ctx.domain_profile().is_literary() {
        return;
    }
    let vol = ctx.vol_number();
    let client = match ctx.client_for(&ctx.models.orchestrator) {
        Ok(client) => client,
        Err(e) => {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!("volume {vol}: bible check skipped: {e}"),
            });
            return;
        }
    };
    match volume_bible::ensure_volume_bible(&ctx.ws, vol, &ctx.models, client, ctx.cfg.timeout())
        .await
    {
        Ok(true) => {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Info,
                msg: format!("volume {vol}: volume bible created"),
            });
            invalidate_stale_memory(ctx, vol);
        }
        Ok(false) => invalidate_stale_memory(ctx, vol),
        Err(e) => ctx.tx.send(AppEvent::Log {
            level: LogLevel::Warn,
            msg: format!("volume {vol}: bible build failed, continuing without: {e:#}"),
        }),
    }
}

/// Digest/bible changes invalidate speculatively derived memory entries
/// (Roadmap 5.1). Best-effort, atomic through the existing CHAR/GLOSSARY
/// stores, and a no-op when the version is unchanged.
fn invalidate_stale_memory(ctx: &PipelineCtx, vol: u32) {
    match crate::agents::lexicon::memory_model::invalidate_stale(&ctx.ws) {
        Ok(outcome) if outcome.total() > 0 => ctx.tx.send(AppEvent::Log {
            level: LogLevel::Info,
            msg: format!(
                "volume {vol}: digest/bible change invalidated {} character(s), {} term(s)",
                outcome.characters, outcome.terms
            ),
        }),
        Ok(_) => {}
        Err(e) => ctx.tx.send(AppEvent::Log {
            level: LogLevel::Warn,
            msg: format!("volume {vol}: memory invalidation failed: {e}"),
        }),
    }
}

// S4 volume-first scan hook lives in the scanner module
// (`presync_structured::scanner::maybe_run_volume_scan`, LOC seam);
// `maybe_run_prepass` invokes it at its top — see there.
/// P2: failed prepass attempts tolerated per volume before the prepass is
/// skipped for good (non-empty roster only — see the gate in
/// [`maybe_run_prepass`]). Two attempts bound the re-pay of a persistently
/// failing prepass call (~75s each measured) to one retry.
pub(in crate::agents::pipeline) const PREPASS_MAX_ATTEMPTS: u32 = 2;

/// Run the per-volume pre-extraction pass once, seeding CHARACTERS.md / GLOSSARY.md
/// and a few style exemplars before chunk 1 so early chapters get the same context
/// depth as late ones. Idempotent via `VolumeData.prepass_done`; best-effort (a
/// failure logs and the run proceeds). Its spend folds into the run total only — it
/// is not a chapter's cost.
pub(in crate::agents::pipeline) async fn maybe_run_prepass(ctx: &PipelineCtx, acc: &mut Acc) {
    // S4: the volume scan anchors here (before every prepass gate):
    // `prepass_done=true` must not block it, and the volume scan must
    // not set `prepass_done` either — both paths stay independent.
    let _ = super::super::presync_structured::scanner::maybe_run_volume_scan(
        ctx,
        acc,
        super::super::presync_structured::structured_presync_enabled(),
    )
    .await;
    if !ctx.cfg.prepass_extract || !ctx.domain_profile().is_literary() || ctx.ctl.is_stopped() {
        return;
    }
    let volume_data = volume::load(&ctx.ws);
    if volume_data.prepass_done {
        return;
    }
    // P2 attempted-marker gate: a persistently failing prepass must not
    // re-bill every follow-up run. Past the attempt ceiling, skip when
    // the roster is already non-empty (scan/chapter presync seed it);
    // an empty roster stays exempt so the new-project seed path keeps
    // its only chance to fill it. `prepass_done` is not reused here — a
    // failure must not read as done to that seed path.
    if volume_data.prepass_attempts >= PREPASS_MAX_ATTEMPTS && !prepass::roster_is_empty(&ctx.ws) {
        return;
    }
    // S2: the volume scan above already seeded the roster; when style
    // exemplars are present too, the prepass would only re-extract what
    // exists. The style guard is mandatory — the scan never seeds
    // exemplars, the prepass does.
    if !prepass::roster_is_empty(&ctx.ws) && !volume_data.style_examples.is_empty() {
        return;
    }
    let vol = ctx.vol_number();
    ctx.tx.send(AppEvent::PrepassStarted { vol });
    ctx.tx.send(AppEvent::Log {
        level: LogLevel::Info,
        msg: "pre-scan: extracting characters & terms before translating".to_string(),
    });
    // Prepass extraction runs on the orchestrator lane (owner decision):
    // the translator lane timed out on it live at the 120s deadline.
    let prepass_client = match ctx.client_for(&ctx.models.orchestrator) {
        Ok(c) => c,
        Err(e) => {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!("prepass skipped: {e}"),
            });
            return;
        }
    };
    // P2: count the attempt before the call, so a failure (or crash)
    // still consumes budget toward the ceiling above.
    let _ = volume::set_prepass_attempts(&ctx.ws, volume_data.prepass_attempts.saturating_add(1));
    match prepass::run_prepass(
        prepass_client.as_ref(),
        &ctx.models.orchestrator,
        &ctx.ws,
        ctx.target_language,
    )
    .await
    {
        Ok(Some(seeded)) => {
            acc.run.add(&stats_from_usage(&seeded.usage));
            note_served_tier(ctx, acc, &ctx.models.orchestrator, &seeded.usage);
            emit_usage(ctx, acc);
            let _ = volume::set_prepass_done(&ctx.ws, true);
            ctx.tx.send(AppEvent::PrepassFinished {
                vol,
                characters: seeded.characters,
                terms: seeded.terms,
                examples: seeded.examples,
            });
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Info,
                msg: format!(
                    "pre-scan: seeded {} character(s), {} term(s), {} style example(s)",
                    seeded.characters, seeded.terms, seeded.examples
                ),
            });
        }
        // No raw to sample (empty volume): leave prepass_done false, nothing to do.
        Ok(None) => {
            ctx.tx.send(AppEvent::PrepassFinished {
                vol,
                characters: 0,
                terms: 0,
                examples: 0,
            });
        }
        Err(e) => {
            ctx.tx.send(AppEvent::PrepassFailed {
                vol,
                reason: e.to_string(),
            });
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!("pre-scan skipped: {e}"),
            });
        }
    }
}

/// Drive one volume's chapter queue, folding tallies into `totals` and cost into
/// `acc`. Returns [`Halt::Stopped`] if the user stopped the run or a chapter
/// looped past its re-translate limit (both halt the whole run); otherwise
/// [`Halt::Completed`]. Does NOT emit `PipelineFinished` — the caller owns that so
/// a project run emits exactly one across all volumes.
pub(in crate::agents::pipeline) async fn run_volume_chapters(
    ctx: &PipelineCtx,
    vol_scope: Option<u32>,
    wd: &Watchdog,
    acc: &mut Acc,
    totals: &mut Totals,
    lookahead: &mut LookaheadState,
) -> Halt {
    // Bounded inter-chapter concurrency (`parallel_chapters`, default 2):
    // chapters compute in a small window, but every commit below — usage
    // persistence, totals, chapter events, curator apply — still lands
    // strictly in queue order. `1` keeps the historical serial loop.
    if ctx.cfg.parallel_chapters_clamped() > 1 {
        return run_volume_chapters_parallel(ctx, vol_scope, wd, acc, totals).await;
    }
    // M1: one append-only JSONL sidecar per volume (`telemetry.jsonl`). Workers
    // read the handle from the chapter watchdog / shared snapshot; a full
    // channel drops + counts instead of ever blocking the pipeline. Skipped in
    // tests so existing fixtures never touch the real filesystem layout.
    if !cfg!(test) {
        wd.set_telemetry(TelemetryHandle::start(
            ctx.ws.vol_dir.join("telemetry.jsonl"),
        ));
    }
    // Chapter-overlapping pre-sync: chapter N warms N+1 while it drains; the
    // handle parks here and folds into the run total when N+1 starts.
    let mut next_presync: Option<tokio::task::JoinHandle<PresyncOutcome>> = None;
    // Lore curator for the chapter that just finished: spawned at its end,
    // runs beside the next chapter, joined before that chapter returns.
    let mut next_curator: Option<CuratorHandle> = None;
    // One volume-wide AIMD budget for the whole serial run (same sharing
    // as the concurrent driver): pressure in one chapter keeps admission
    // shrunk for the next instead of resetting to max per chapter.
    let shared_pool =
        std::sync::Arc::new(SharedChapterPool::new(ctx.cfg.parallel_workers_clamped()));
    // One token-budget manager for the whole volume (R9.1), observed
    // incrementally at each chapter's chunking step.
    let budget = new_shared_budget_manager();
    loop {
        if ctx.ctl.is_stopped() {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: "run stopped before chapter".to_string(),
            });
            if let Some(handle) = next_presync.take() {
                handle.abort();
            }
            if let Some(handle) = next_curator.take() {
                handle.abort();
            }
            return Halt::Stopped;
        }
        let chapter = match vol_scope {
            Some(vol) => match ctx.queue.next_for(vol) {
                Some((_, c)) => c,
                None => {
                    // Nobody left to warm: fold a finished warm-up if the
                    // queue moved under us, else drop a still-running one.
                    if let Some(handle) = next_presync.take() {
                        if handle.is_finished() {
                            if let Ok(outcome) = handle.await {
                                fold_presync_outcome(ctx, acc, outcome);
                            }
                        } else {
                            handle.abort();
                        }
                    }
                    if let Some(handle) = next_curator.take() {
                        join_and_apply_curator(ctx, acc, handle).await;
                    }
                    volume_end_condense(ctx);
                    return Halt::Completed;
                }
            },
            None => match ctx.queue.next() {
                Some((_, c)) => c,
                None => {
                    if let Some(handle) = next_presync.take() {
                        if handle.is_finished() {
                            if let Ok(outcome) = handle.await {
                                fold_presync_outcome(ctx, acc, outcome);
                            }
                        } else {
                            handle.abort();
                        }
                    }
                    if let Some(handle) = next_curator.take() {
                        join_and_apply_curator(ctx, acc, handle).await;
                    }
                    volume_end_condense(ctx);
                    return Halt::Completed;
                }
            },
        };
        // The previous chapter warmed this one in the background while it
        // drained — fold that spend now, before this chapter spends anything.
        // Block only when the warm-up is still in flight (slower than a whole
        // chapter drain); a queue move under us still folds, it just notes it.
        let mut bg_presync_covered = false;
        if let Some(handle) = next_presync.take() {
            bg_presync_covered = join_presync_outcome(ctx, acc, handle, chapter).await;
        }
        ctx.tx.send(AppEvent::ChapterStarted { chapter });
        ctx.tx.send(AppEvent::ChapterStateChanged {
            chapter,
            state: ChapterStatus::Chunking,
        });

        let outcome = process_chapter_watched(
            ctx,
            chapter,
            acc,
            wd,
            lookahead,
            &mut next_presync,
            &mut next_curator,
            Some(shared_pool.clone()),
            &budget,
            true,
            bg_presync_covered,
        )
        .await;

        // Persist this chapter's spend to VOLUME.md (cumulative lifetime accounting)
        // however it ended, then reset the per-chapter sub-total for the next one.
        // A loop-retranslate's wasted spend stays folded in: it was really spent.
        if !acc.chapter.is_zero() {
            if let Err(e) = volume::add_chapter_usage(&ctx.ws, chapter, &acc.chapter) {
                ctx.tx.send(AppEvent::Log {
                    level: LogLevel::Warn,
                    msg: format!("could not persist usage for chapter {chapter}: {e}"),
                });
            }
            ctx.tx.send(AppEvent::ChapterUsage {
                chapter,
                delta: acc.chapter,
            });
        }
        acc.chapter = UsageStats::default();

        match outcome {
            Ok(Outcome::Completed) => {
                totals.done += 1;
                ctx.tx.send(AppEvent::ChapterStateChanged {
                    chapter,
                    state: ChapterStatus::Done,
                });
                ctx.tx.send(AppEvent::ChapterCompleted { chapter });
            }
            Ok(Outcome::NeedsReview) => {
                // The chapter is fully written, but ≥1 chunk was committed without
                // passing review. It "completed" (counts toward `done`) yet stays
                // flagged `NeedsReview` instead of `Done` so a human can fix it.
                totals.done += 1;
                totals.need_review += 1;
                ctx.tx.send(AppEvent::ChapterStateChanged {
                    chapter,
                    state: ChapterStatus::NeedsReview,
                });
                ctx.tx.send(AppEvent::Log {
                    level: LogLevel::Warn,
                    msg: format!("chapter {chapter} completed with chunk(s) needing manual review"),
                });
            }
            Ok(Outcome::Stopped) => {
                ctx.tx.send(AppEvent::Log {
                    level: LogLevel::Warn,
                    msg: format!("run stopped during chapter {chapter}"),
                });
                if let Some(handle) = next_presync.take() {
                    handle.abort();
                }
                return Halt::Stopped;
            }
            Ok(Outcome::Aborted { reason }) => {
                // A chapter looped past its re-translate limit. Mark it Failed and
                // halt the entire run (the user chose abort-on-loop semantics).
                totals.failed += 1;
                ctx.tx.send(AppEvent::ChapterStateChanged {
                    chapter,
                    state: ChapterStatus::Failed,
                });
                ctx.tx.send(AppEvent::ChapterFailed {
                    chapter,
                    reason: reason.clone(),
                });
                // Durable Vol backlog (best-effort): toasts and logs are
                // ephemeral, the failure reason must survive them.
                if let Err(e) = crate::workspace::backlog::append(&ctx.ws, chapter, &reason) {
                    ctx.tx.send(AppEvent::Log {
                        level: LogLevel::Warn,
                        msg: format!("backlog write failed: {e}"),
                    });
                }
                ctx.tx.send(AppEvent::Error {
                    context: format!("chapter {chapter}"),
                    msg: reason,
                });
                // Stop so a project run does not advance to the next volume.
                ctx.ctl.stop();
                if let Some(handle) = next_presync.take() {
                    handle.abort();
                }
                return Halt::Stopped;
            }
            Err(e) => {
                totals.failed += 1;
                let reason = e.to_string();
                ctx.tx.send(AppEvent::ChapterStateChanged {
                    chapter,
                    state: ChapterStatus::Failed,
                });
                ctx.tx.send(AppEvent::ChapterFailed {
                    chapter,
                    reason: reason.clone(),
                });
                // Durable Vol backlog (best-effort): toasts and logs are
                // ephemeral, the failure reason must survive them.
                if let Err(e) = crate::workspace::backlog::append(&ctx.ws, chapter, &reason) {
                    ctx.tx.send(AppEvent::Log {
                        level: LogLevel::Warn,
                        msg: format!("backlog write failed: {e}"),
                    });
                }
                ctx.tx.send(AppEvent::Error {
                    context: format!("chapter {chapter}"),
                    msg: reason,
                });
            }
        }
    }
}

/// One finished chapter task in the concurrent driver: its outcome plus the
/// usage tallies and curator handle the ordered commit stage applies.
struct ChapterTaskResult {
    chapter: u32,
    outcome: anyhow::Result<Outcome>,
    acc_run: UsageStats,
    acc_chapter: UsageStats,
    tier_noted: HashSet<String>,
    curator: Option<CuratorHandle>,
}

/// Window refill decision: spawn only while fewer than `window` chapters
/// are ahead of the ordered commit — in-flight plus finished-but-buffered
/// alike. Counting only in-flight tasks would let finished chapters free
/// slots and precompute the whole volume behind one slow chapter, work
/// that is then silently dropped on halt.
pub(super) fn window_allows_refill(inflight: usize, buffered: usize, window: usize) -> bool {
    inflight + buffered < window
}

/// First pending chapter for this volume scope: the single ahead-of-window
/// scanner target once the chapter before it has been spawned.
pub(super) fn ahead_presync_target(pending: &[(u32, u32)], vol_scope: Option<u32>) -> Option<u32> {
    pending
        .iter()
        .find(|(v, _)| vol_scope.is_none_or(|vol| *v == vol))
        .map(|&(_, c)| c)
}

/// Discard accounting for chapters that will never commit (halt path):
/// buffered results fold their usage into the run totals, persist the
/// chapter spend and join their curator exactly like a committed chapter
/// — only the done tally is skipped — and every discarded chapter is
/// logged instead of vanishing silently. In-flight chapters aborted by
/// the halt have no recoverable usage; they are logged and tallied.
async fn discard_uncommitted_chapters(
    ctx: &PipelineCtx,
    acc: &mut Acc,
    totals: &mut Totals,
    buffered: &mut BTreeMap<usize, ChapterTaskResult>,
    inflight_chapters: Vec<u32>,
) {
    while let Some((_, res)) = buffered.pop_first() {
        let chapter = res.chapter;
        acc.run.add(&res.acc_run);
        acc.tier_noted.extend(res.tier_noted);
        acc.chapter = res.acc_chapter;
        if !acc.chapter.is_zero() {
            if let Err(e) = volume::add_chapter_usage(&ctx.ws, chapter, &acc.chapter) {
                ctx.tx.send(AppEvent::Log {
                    level: LogLevel::Warn,
                    msg: format!("could not persist usage for chapter {chapter}: {e}"),
                });
            }
            ctx.tx.send(AppEvent::ChapterUsage {
                chapter,
                delta: acc.chapter,
            });
        }
        let tokens = acc.chapter.tokens.total;
        acc.chapter = UsageStats::default();
        emit_usage(ctx, acc);
        if let Some(handle) = res.curator {
            join_and_apply_curator(ctx, acc, handle).await;
        }
        totals.failed += 1;
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Warn,
            msg: format!(
                "chapter {chapter} discarded uncommitted on halt · buffered result dropped, usage folded into run totals ({tokens} tokens); files stay on disk for resume"
            ),
        });
    }
    for chapter in inflight_chapters {
        totals.failed += 1;
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Warn,
            msg: format!(
                "chapter {chapter} discarded in-flight on halt · spend not recoverable, partial files stay on disk for resume"
            ),
        });
    }
}

/// Concurrent-chapter driver (`parallel_chapters > 1`): up to `window`
/// chapter tasks compute at once, each with its own accumulator, watchdog,
/// lookahead state and chapter-start-frozen snapshot (built inside
/// `process_chapter` after its foreground pre-sync — a neighbour's
/// mid-chapter discoveries never enter an in-flight snapshot). Translator
/// concurrency stays bounded by ONE volume-wide AIMD budget
/// ([`SharedChapterPool`]), so the window cannot raise provider load.
/// Finished results buffer in a `BTreeMap` and commit strictly in queue
/// order via the same `pop_contiguous_ready` discipline as the chunk pool:
/// usage persistence, totals, chapter events and the curator apply all
/// land in chapter order even when a later chapter finishes first.
/// (Files a finished-but-uncommitted chapter already wrote — its own
/// `translated/ch_NN.md` — are per-chapter and stay; resume skips their
/// clean chunks exactly as after a serial stop.)
async fn run_volume_chapters_parallel(
    ctx: &PipelineCtx,
    vol_scope: Option<u32>,
    wd: &Watchdog,
    acc: &mut Acc,
    totals: &mut Totals,
) -> Halt {
    if !cfg!(test) {
        wd.set_telemetry(TelemetryHandle::start(
            ctx.ws.vol_dir.join("telemetry.jsonl"),
        ));
    }
    let window = ctx.cfg.parallel_chapters_clamped();
    let shared_pool =
        std::sync::Arc::new(SharedChapterPool::new(ctx.cfg.parallel_workers_clamped()));
    // One token-budget manager for the whole volume (R9.1), shared by the
    // concurrent chapter tasks and observed incrementally at chunking.
    let budget = new_shared_budget_manager();
    let mut inflight: BTreeMap<usize, (u32, tokio::task::JoinHandle<ChapterTaskResult>)> =
        BTreeMap::new();
    let mut buffered: BTreeMap<usize, ChapterTaskResult> = BTreeMap::new();
    let mut expected: Vec<usize> = Vec::new();
    let mut next_commit = 0usize;
    // Scanner C: the single ahead-of-window pre-sync (+scanner) handle.
    // Spawned for the first pending chapter behind the window, joined
    // before that chapter enters the window; never one per in-flight
    // chapter (the chapter tasks keep `overlap == false`).
    let mut ahead_presync: Option<(u32, tokio::task::JoinHandle<PresyncOutcome>)> = None;
    let mut exhausted = false;
    loop {
        if ctx.ctl.is_stopped() && inflight.is_empty() {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: "run stopped before chapter".to_string(),
            });
            discard_uncommitted_chapters(ctx, acc, totals, &mut buffered, Vec::new()).await;
            if let Some((_, handle)) = ahead_presync.take() {
                handle.abort();
            }
            return Halt::Stopped;
        }
        // Refill the window one chapter at a time (staggered, never a
        // burst): each spawn foreground-pre-syncs, so spacing the spawns by
        // the worker stagger keeps simultaneous provider calls bounded.
        // Refill is coupled to the ordered commit: finished-but-buffered
        // chapters still count against the window, so at most `window`
        // chapters are ever computed ahead of the last commit.
        while !exhausted
            && window_allows_refill(inflight.len(), buffered.len(), window)
            && !ctx.ctl.is_stopped()
        {
            let chapter = match vol_scope {
                Some(vol) => ctx.queue.next_for(vol).map(|(_, c)| c),
                None => ctx.queue.next().map(|(_, c)| c),
            };
            let Some(chapter) = chapter else {
                exhausted = true;
                break;
            };
            if !expected.is_empty() && ctx.cfg.worker_stagger_ms > 0 {
                tokio::time::sleep(Duration::from_millis(ctx.cfg.worker_stagger_ms)).await;
            }
            if ctx.ctl.is_stopped() {
                break;
            }
            let mut bg_presync_covered = false;
            if ahead_presync.as_ref().is_some_and(|(c, _)| *c == chapter)
                && let Some((_, handle)) = ahead_presync.take()
            {
                bg_presync_covered = join_presync_outcome(ctx, acc, handle, chapter).await;
            }
            ctx.tx.send(AppEvent::ChapterStarted { chapter });
            ctx.tx.send(AppEvent::ChapterStateChanged {
                chapter,
                state: ChapterStatus::Chunking,
            });
            let position = expected.len();
            expected.push(position);
            let task_ctx = ctx.clone();
            let task_wd = wd.new_like();
            let task_pool = shared_pool.clone();
            let task_budget = budget.clone();
            let handle = tokio::spawn(async move {
                let mut task_acc = Acc::default();
                let mut task_presync: Option<tokio::task::JoinHandle<PresyncOutcome>> = None;
                let mut task_curator: Option<CuratorHandle> = None;
                let mut task_lookahead = LookaheadState::new(&task_ctx.cfg);
                let outcome = process_chapter_watched(
                    &task_ctx,
                    chapter,
                    &mut task_acc,
                    &task_wd,
                    &mut task_lookahead,
                    &mut task_presync,
                    &mut task_curator,
                    Some(task_pool),
                    &task_budget,
                    false,
                    bg_presync_covered,
                )
                .await;
                ChapterTaskResult {
                    chapter,
                    outcome,
                    acc_run: task_acc.run,
                    acc_chapter: task_acc.chapter,
                    tier_noted: std::mem::take(&mut task_acc.tier_noted),
                    curator: task_curator,
                }
            });
            inflight.insert(position, (chapter, handle));
            // Scanner C: keep exactly one background pre-sync (+scanner)
            // running for the next chapter behind the window. It is joined
            // below before that chapter's task spawns, so scanner lexicon
            // writes stay serialized behind the commit window instead of
            // racing per-in-flight-chapter foreground presyncs.
            if ahead_presync.is_none() {
                let (_, pending) = ctx.queue.snapshot();
                if let Some(next) = ahead_presync_target(&pending, vol_scope)
                    && let Some(handle) = spawn_chapter_presync(
                        ctx,
                        next,
                        super::super::presync_structured::structured_presync_enabled(),
                    )
                {
                    ahead_presync = Some((next, handle));
                }
            }
        }
        // Harvest finished tasks into the reorder buffer.
        let finished: Vec<usize> = inflight
            .iter()
            .filter(|(_, (_, h))| h.is_finished())
            .map(|(&pos, _)| pos)
            .collect();
        for pos in finished {
            let (chapter, handle) = inflight.remove(&pos).expect("harvested position");
            let res = match handle.await {
                Ok(res) => res,
                Err(e) => ChapterTaskResult {
                    chapter,
                    outcome: Err(anyhow::anyhow!("chapter task panicked: {e}")),
                    acc_run: UsageStats::default(),
                    acc_chapter: UsageStats::default(),
                    tier_noted: HashSet::new(),
                    curator: None,
                },
            };
            buffered.insert(pos, res);
        }
        // Ordered commit: only the queue-contiguous prefix lands.
        for res in pop_contiguous_ready(&mut buffered, &expected, &mut next_commit) {
            if commit_chapter_result(ctx, acc, totals, res).await {
                let aborted_chapters: Vec<u32> = inflight.values().map(|(c, _)| *c).collect();
                for (_, handle) in inflight.values() {
                    handle.abort();
                }
                if let Some((_, handle)) = ahead_presync.take() {
                    handle.abort();
                }
                discard_uncommitted_chapters(ctx, acc, totals, &mut buffered, aborted_chapters)
                    .await;
                return Halt::Stopped;
            }
        }
        if inflight.is_empty() && exhausted {
            break;
        }
        if inflight.is_empty() && ctx.ctl.is_stopped() {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: "run stopped before chapter".to_string(),
            });
            discard_uncommitted_chapters(ctx, acc, totals, &mut buffered, Vec::new()).await;
            return Halt::Stopped;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    if let Some((_, handle)) = ahead_presync.take() {
        handle.abort();
    }
    discard_uncommitted_chapters(ctx, acc, totals, &mut buffered, Vec::new()).await;
    volume_end_condense(ctx);
    Halt::Completed
}

/// Ordered-commit stage for one finished chapter (concurrent driver):
/// folds its usage into the run totals, persists the chapter spend, joins
/// its curator, then applies the same outcome mapping as the serial loop.
/// Returns `true` when the run must halt (stopped, or loop-aborted).
async fn commit_chapter_result(
    ctx: &PipelineCtx,
    acc: &mut Acc,
    totals: &mut Totals,
    res: ChapterTaskResult,
) -> bool {
    let chapter = res.chapter;
    acc.run.add(&res.acc_run);
    acc.tier_noted.extend(res.tier_noted);
    acc.chapter = res.acc_chapter;
    if !acc.chapter.is_zero() {
        if let Err(e) = volume::add_chapter_usage(&ctx.ws, chapter, &acc.chapter) {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!("could not persist usage for chapter {chapter}: {e}"),
            });
        }
        ctx.tx.send(AppEvent::ChapterUsage {
            chapter,
            delta: acc.chapter,
        });
    }
    acc.chapter = UsageStats::default();
    emit_usage(ctx, acc);
    if let Some(handle) = res.curator {
        join_and_apply_curator(ctx, acc, handle).await;
    }
    match res.outcome {
        Ok(Outcome::Completed) => {
            totals.done += 1;
            ctx.tx.send(AppEvent::ChapterStateChanged {
                chapter,
                state: ChapterStatus::Done,
            });
            ctx.tx.send(AppEvent::ChapterCompleted { chapter });
            false
        }
        Ok(Outcome::NeedsReview) => {
            totals.done += 1;
            totals.need_review += 1;
            ctx.tx.send(AppEvent::ChapterStateChanged {
                chapter,
                state: ChapterStatus::NeedsReview,
            });
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!("chapter {chapter} completed with chunk(s) needing manual review"),
            });
            false
        }
        Ok(Outcome::Stopped) => {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!("run stopped during chapter {chapter}"),
            });
            true
        }
        Ok(Outcome::Aborted { reason }) => {
            totals.failed += 1;
            ctx.tx.send(AppEvent::ChapterStateChanged {
                chapter,
                state: ChapterStatus::Failed,
            });
            ctx.tx.send(AppEvent::ChapterFailed {
                chapter,
                reason: reason.clone(),
            });
            if let Err(e) = crate::workspace::backlog::append(&ctx.ws, chapter, &reason) {
                ctx.tx.send(AppEvent::Log {
                    level: LogLevel::Warn,
                    msg: format!("backlog write failed: {e}"),
                });
            }
            ctx.tx.send(AppEvent::Error {
                context: format!("chapter {chapter}"),
                msg: reason,
            });
            ctx.ctl.stop();
            true
        }
        Err(e) => {
            totals.failed += 1;
            let reason = e.to_string();
            ctx.tx.send(AppEvent::ChapterStateChanged {
                chapter,
                state: ChapterStatus::Failed,
            });
            ctx.tx.send(AppEvent::ChapterFailed {
                chapter,
                reason: reason.clone(),
            });
            if let Err(e) = crate::workspace::backlog::append(&ctx.ws, chapter, &reason) {
                ctx.tx.send(AppEvent::Log {
                    level: LogLevel::Warn,
                    msg: format!("backlog write failed: {e}"),
                });
            }
            ctx.tx.send(AppEvent::Error {
                context: format!("chapter {chapter}"),
                msg: reason,
            });
            false
        }
    }
}
