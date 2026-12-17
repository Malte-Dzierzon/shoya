//! Chapter flow: volume loop, chapter runner and gate (from pipeline.rs; unchanged).

use std::collections::{BTreeMap, BTreeSet, HashSet};

use std::time::Duration;

use super::commit::{
    PoolOutcome, pop_contiguous_ready, process_chapter_parallel, resume_style_fingerprint,
    translator_model_id,
};
use super::curator::{CuratorHandle, join_and_apply_curator, spawn_curator, volume_end_condense};
use super::lookahead::{
    LookaheadOwner, LookaheadState, PreparedLookahead, abort_owned_lookahead,
    discard_prepared_lookahead,
};
use super::pool::SharedChapterPool;
use super::presync::{
    PresyncOutcome, chunk_proper_nouns_covered, fold_presync_outcome, run_chapter_presync,
    spawn_next_chapter_presync,
};
use super::review::run_coherence_sweep;
use super::snapshot::ChapterContextSnapshot;
use super::style_refine::maybe_refine_style;
use super::telemetry::TelemetryHandle;
use super::watchdog::{LoopReason, Watchdog};
use super::worker::process_chunk_with_lookahead;
use super::{
    Acc, ChunkOutcome, Halt, Outcome, PipelineCtx, Totals, emit_usage, note_served_tier,
    stats_from_usage,
};
use crate::agents::chunk::chunk_chapter;
use crate::agents::prepass;
use crate::cleanse;
use crate::model::{AppEvent, ChapterStatus, LogLevel, TargetLanguage, UsageStats};
use crate::workspace::{translation, volume, volume_bible};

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
pub(super) async fn ensure_bible_before_volume(ctx: &PipelineCtx) {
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
    match volume_bible::ensure_volume_bible(&ctx.ws, vol, &ctx.models, client).await {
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

/// Run the per-volume pre-extraction pass once, seeding CHARACTERS.md / GLOSSARY.md
/// and a few style exemplars before chunk 1 so early chapters get the same context
/// depth as late ones. Idempotent via `VolumeData.prepass_done`; best-effort (a
/// failure logs and the run proceeds). Its spend folds into the run total only — it
/// is not a chapter's cost.
pub(super) async fn maybe_run_prepass(ctx: &PipelineCtx, acc: &mut Acc) {
    if !ctx.cfg.prepass_extract || ctx.ctl.is_stopped() {
        return;
    }
    if volume::load(&ctx.ws).prepass_done {
        return;
    }
    let vol = ctx.vol_number();
    ctx.tx.send(AppEvent::PrepassStarted { vol });
    ctx.tx.send(AppEvent::Log {
        level: LogLevel::Info,
        msg: "pre-scan: extracting characters & terms before translating".to_string(),
    });
    let prepass_client = match ctx.client_for(&ctx.models.translator) {
        Ok(c) => c,
        Err(e) => {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!("prepass skipped: {e}"),
            });
            return;
        }
    };
    match prepass::run_prepass(
        prepass_client.as_ref(),
        &ctx.models.translator,
        &ctx.ws,
        ctx.target_language,
    )
    .await
    {
        Ok(Some(seeded)) => {
            acc.run.add(&stats_from_usage(&seeded.usage));
            note_served_tier(ctx, acc, &ctx.models.translator, &seeded.usage);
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
pub(super) async fn run_volume_chapters(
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
        if let Some(handle) = next_presync.take() {
            match handle.await {
                Ok(outcome) => {
                    if outcome.chapter != chapter {
                        ctx.tx.send(AppEvent::Log {
                            level: LogLevel::Warn,
                            msg: format!(
                                "chapter {chapter}: background pre-sync warmed chapter {}, folding its spend here",
                                outcome.chapter
                            ),
                        });
                    }
                    fold_presync_outcome(ctx, acc, outcome);
                }
                Err(e) => {
                    ctx.tx.send(AppEvent::Log {
                        level: LogLevel::Warn,
                        msg: format!(
                            "chapter {chapter}: background pre-sync lost ({e}); foreground pre-sync covers it"
                        ),
                    });
                }
            }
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
fn window_allows_refill(inflight: usize, buffered: usize, window: usize) -> bool {
    inflight + buffered < window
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
    let mut exhausted = false;
    loop {
        if ctx.ctl.is_stopped() && inflight.is_empty() {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: "run stopped before chapter".to_string(),
            });
            discard_uncommitted_chapters(ctx, acc, totals, &mut buffered, Vec::new()).await;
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

/// Clean-committed set after a pool pass that did NOT drain (stall abort,
/// gate stop): chunks the pool already flushed to disk carry source hashes,
/// so re-derive the hash-verified clean set from the on-disk text exactly
/// like chapter resume does. Without this the pool retry re-translates
/// (and re-spends on) chunks the pool committed before aborting.
pub(super) fn clean_committed_after_pool_abort(
    on_disk: &str,
    sources: &[(u32, &str)],
    translator_model: &str,
    style_fp: &str,
    lang: TargetLanguage,
) -> BTreeSet<u32> {
    translation::hash_verified_clean_indices(on_disk, sources, translator_model, style_fp, lang)
}

/// What `process_chapter` does after a pool pass returns `Partial`
/// (GuardFallback only): rerun the remainder through the pool, stop, or
/// abort the chapter. Pure helper so the decision is unit-testable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PartialNext {
    /// The pass committed new chunks: retry the remainder via the pool.
    RetryPool,
    /// The run was stopped: end the chapter as stopped, nothing else runs.
    Stopped,
    /// Nothing gained and not stopped (e.g. dispatcher stall): explicit,
    /// logged chapter abort instead of a silent path switch.
    AbortChapter,
}

/// Pool-partial decision (Q1 = R4 Stufe A): a `Partial` pool pass in
/// GuardFallback mode never falls through to the serial reviewer loop.
/// Termination: `RetryPool` requires the on-disk committed count to have
/// grown during the pass; the count is bounded by the chapter's chunk
/// total, so retries cannot loop forever. Stopped wins over progress
/// (a stop pressed during the pass ends the chapter immediately).
pub(super) fn partial_next_action(
    stopped: bool,
    committed_before: usize,
    committed_after: usize,
) -> PartialNext {
    if stopped {
        PartialNext::Stopped
    } else if committed_after > committed_before {
        PartialNext::RetryPool
    } else {
        PartialNext::AbortChapter
    }
}

/// Chapter status a stopped/aborted chapter rests at, from what is
/// actually on disk: untouched chapters stay `Pending`, everything else
/// is `Partial`. Mirrors the serial loop's gate-failure resting state.
fn resting_chapter_state(on_disk: &str) -> ChapterStatus {
    if translation::committed_chunk_indices_in(on_disk).is_empty() {
        ChapterStatus::Pending
    } else {
        ChapterStatus::Partial
    }
}

/// Process a chapter under the outer stall watchdog. Active model-call stalls are
/// retried inside the current chunk; if the chapter stalls outside that tracked
/// chunk work, the in-flight chapter is cancelled and re-translated whole — up to
/// `cfg.max_chapter_retranslates` times, after which the run halts.
#[allow(clippy::too_many_arguments)]
pub(super) async fn process_chapter_watched(
    ctx: &PipelineCtx,
    chapter: u32,
    acc: &mut Acc,
    wd: &Watchdog,
    lookahead: &mut LookaheadState,
    next_presync: &mut Option<tokio::task::JoinHandle<PresyncOutcome>>,
    next_curator: &mut Option<CuratorHandle>,
    shared_pool: Option<std::sync::Arc<SharedChapterPool>>,
    budget: &SharedBudgetManager,
    overlap: bool,
) -> anyhow::Result<Outcome> {
    let max_retranslates = ctx.cfg.max_chapter_retranslates;
    let mut retranslates = 0u32;
    loop {
        wd.reset_chapter();
        let owner = LookaheadOwner::default();
        let run = tokio::select! {
            biased;
            res = process_chapter(ctx, chapter, acc, wd, lookahead, &owner, next_presync, next_curator, shared_pool.clone(), budget, overlap) => ChapterRun::Finished(res),
            reason = wd.watch(&ctx.ctl) => ChapterRun::Looped(reason),
        };

        let cleanup_reason = match &run {
            ChapterRun::Finished(_) => "the chapter attempt ended",
            ChapterRun::Looped(_) => "the chapter watchdog reset the attempt",
        };
        abort_owned_lookahead(ctx, &owner, acc, lookahead, cleanup_reason).await;

        match run {
            ChapterRun::Finished(res) => return res,
            ChapterRun::Looped(reason) => {
                if retranslates >= max_retranslates {
                    let msg = format!(
                        "chapter {chapter} stalled ({}) after {retranslates} re-translation(s) — aborting run",
                        reason.describe()
                    );
                    ctx.tx.send(AppEvent::Log {
                        level: LogLevel::Error,
                        msg: msg.clone(),
                    });
                    return Ok(Outcome::Aborted { reason: msg });
                }
                retranslates += 1;
                ctx.tx.send(AppEvent::ChapterLooping {
                    chapter,
                    reason: reason.describe().to_string(),
                    attempt: retranslates,
                    max: max_retranslates,
                });
                ctx.tx.send(AppEvent::Log {
                    level: LogLevel::Warn,
                    msg: format!(
                        "chapter {chapter} {} — re-queueing unfinished chunks ({retranslates}/{max_retranslates})",
                        reason.describe()
                    ),
                });
                // Chunk-isolated stall recovery: keep already-committed chunks on
                // disk (process_chapter resumes via clean_committed) and only
                // re-queue the unfinished chunk indices instead of wiping the
                // whole chapter.
                ctx.tx.send(AppEvent::ChapterStateChanged {
                    chapter,
                    state: ChapterStatus::Chunking,
                });
            }
        }
    }
}

/// Result of one watchdog-guarded chapter attempt.
enum ChapterRun {
    /// `process_chapter` ran to its own conclusion (the watchdog never tripped).
    Finished(anyhow::Result<Outcome>),
    /// The watchdog tripped; the attempt was cancelled.
    Looped(LoopReason),
}

/// Process one chapter end to end. Image-only chapters short-circuit (the image
/// markdown is copied straight to `translated/`); prose chapters are chunked and
/// each chunk is translated + reviewed + committed.
/// 45 lines — no rewrite when nothing changed.
#[allow(clippy::too_many_arguments)]
pub(super) async fn process_chapter(
    ctx: &PipelineCtx,
    chapter: u32,
    acc: &mut Acc,
    wd: &Watchdog,
    lookahead: &mut LookaheadState,
    owner: &LookaheadOwner,
    next_presync: &mut Option<tokio::task::JoinHandle<PresyncOutcome>>,
    next_curator: &mut Option<CuratorHandle>,
    shared_pool: Option<std::sync::Arc<SharedChapterPool>>,
    budget: &SharedBudgetManager,
    overlap: bool,
) -> anyhow::Result<Outcome> {
    let raw_path = ctx.ws.raw(chapter);
    let raw = tokio::fs::read_to_string(&raw_path)
        .await
        .map_err(|e| anyhow::anyhow!("read {}: {e}", raw_path.display()))?;
    if raw.trim().is_empty() {
        anyhow::bail!("chapter {chapter} has no raw source");
    }

    // Image-only chapters skip the agents entirely.
    if cleanse::is_image_only(&raw) {
        translation::write_image_only(&ctx.ws, chapter, &raw)?;
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Info,
            msg: format!("chapter {chapter}: image-only, copied straight to translated/"),
        });
        return Ok(Outcome::Completed);
    }

    let chunks = {
        // M8: the chunk target flows through the token-budget manager. With no
        // learned history it returns the configured target unchanged; once the
        // volume telemetry holds per-model means it only shrinks toward the
        // context budget (growth past the target needs an explicit opt-in, and
        // the hard cap is never exceeded). Snapshot prompt overhead is not
        // known yet here — it is accounted at output-cap time from the
        // measured prompt instead. R9.1: the manager is hoisted to the volume
        // driver and observed incrementally, so mid-run lines still feed later
        // chapters' means without a full file replay per chapter.
        let mut budget = budget.lock().await;
        budget
            .observe_volume_history_incremental(&ctx.ws.vol_dir.join("telemetry.jsonl"), 500)
            .await;
        let model_id = ctx.models.translator.model.as_str();
        if let (Some(prompt), Some(completion)) = (
            budget.predicted_prompt(model_id),
            budget.predicted_completion(model_id),
        ) {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Info,
                msg: format!(
                    "chapter {chapter}: token budget learned for {model_id}: prompt ~{prompt}, completion ~{completion}"
                ),
            });
        }
        let target = budget.propose_chunk_target(
            model_id,
            ctx.cfg.chunk_target_tokens,
            ctx.cfg.chunk_hard_cap_tokens,
            0,
            false,
        );
        drop(budget);
        chunk_chapter(&raw, target, ctx.cfg.chunk_hard_cap_tokens)
    };
    if chunks.is_empty() {
        // No translatable prose after chunking — treat as image-only passthrough.
        translation::write_image_only(&ctx.ws, chapter, &raw)?;
        return Ok(Outcome::Completed);
    }

    let est_total: usize = chunks.iter().map(|c| c.est_tokens).sum();
    ctx.tx.send(AppEvent::ChapterChunked {
        chapter,
        total_chunks: chunks.len(),
        est_tokens_total: est_total,
    });

    let total = chunks.len();

    // Record the expected total up front so a stop/crash mid-chapter leaves a
    // file `scan::derive_status` can recognize as Partial instead of Done.
    if let Err(e) = translation::record_total_chunks(&ctx.ws, chapter, total as u32).await {
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Warn,
            msg: format!("chapter {chapter}: could not record chunk total: {e}"),
        });
    }

    // Resume support: translated files are append-only, chunk-marked logs. If a
    // previous run failed after committing chunk N, a re-run should start at the
    // next missing marker instead of re-spending tokens on chunks already on disk.
    // A chunk is only skipped when its stored resume hash still matches the
    // current slice, translator model, style stand and target language:
    // edited sources, shifted boundaries or a model/style switch
    // retranslate exactly the affected chunks. Entries without a stored
    // hash (pre-hash files) are never silently trusted.
    let existing_translation = translation::read_translated(&ctx.ws, chapter).await;
    let mut committed = translation::committed_chunk_indices_in(&existing_translation);
    let needs_review = translation::review_needed_chunk_indices_in(&existing_translation);
    let sources: Vec<(u32, &str)> = chunks
        .iter()
        .map(|chunk| (chunk.index as u32, chunk.text.as_str()))
        .collect();
    let translator_model_id = translator_model_id(&ctx.models.translator);
    let style_fp = resume_style_fingerprint(&ctx.ws);
    let mut clean_committed: BTreeSet<u32> = translation::hash_verified_clean_indices(
        &existing_translation,
        &sources,
        &translator_model_id,
        &style_fp,
        ctx.target_language,
    );
    let stale = committed
        .difference(&needs_review)
        .count()
        .saturating_sub(clean_committed.len());
    let skipped = chunks
        .iter()
        .filter(|chunk| clean_committed.contains(&(chunk.index as u32)))
        .count();
    if skipped > 0 {
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Info,
            msg: format!(
                "chapter {chapter}: resuming from translated file · skipping {skipped}/{total} committed chunk(s)"
            ),
        });
    }
    if stale > 0 {
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Info,
            msg: format!(
                "chapter {chapter}: retranslating {stale} stale chunk(s) with changed source or settings"
            ),
        });
    }

    if !needs_review.is_empty() {
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Info,
            msg: format!(
                "chapter {chapter}: rechecking {} review-needed chunk(s)",
                needs_review.len()
            ),
        });
    }

    // Chapter pre-sync (parallel phase 1): seed the chapter's names/terms into
    // GLOSSARY/CHARACTERS before the chunk phase, so workers translate against
    // warm files. Skipped on full resume hits.
    if ctx.cfg.orchestrator_mode == crate::model::OrchestratorMode::ChapterPreSync
        && skipped < total
    {
        run_chapter_presync(ctx, acc, chapter, &raw).await;
    }

    // Parallel phases 2-4: the worker pool translates every pending chunk and
    // commits in index order, so each chunk is translated exactly once.
    // `Always` and `Selective` keep the serial reviewer path —
    // `Selective` risk-gates the reviewer call per chunk instead of skipping it.
    // M4: the chapter snapshot is built once here, after the pre-sync sealed
    // the chapter-start glossary/characters. Both the pool and the serial
    // loop below filter this in-memory copy — no per-chunk file reads.
    let snapshot = std::sync::Arc::new(ChapterContextSnapshot::load(
        &ctx.ws,
        ctx.target_language,
        ctx.vol_number(),
    ));
    // OVERLAP (serial driver only): fire chapter N+1's pre-sync once, now
    // that N's own seed is in and the long pool drain starts. The concurrent
    // driver (`overlap == false`) disables this chaining — each chapter
    // foreground-pre-syncs itself and builds its own frozen snapshot, so no
    // chapter's discoveries can leak into a neighbour already in flight.
    if overlap && next_presync.is_none() {
        *next_presync = spawn_next_chapter_presync(ctx, chapter);
    }
    // GuardFallback (default): the pool is the only engine. A `Partial`
    // pass (dispatcher stall / gate stop with chunks uncommitted) retries
    // the remainder through the pool itself — Q1 = R4 Stufe A decouples
    // the partial fallback from the serial reviewer loop, which stays
    // reachable only via the explicit `always`/`selective` modes below.
    let pool_mode = ctx.cfg.review_mode == crate::model::ReviewMode::GuardFallback;
    if pool_mode {
        if ctx.ctl.is_stopped() {
            ctx.tx.send(AppEvent::ChapterStateChanged {
                chapter,
                state: resting_chapter_state(&existing_translation),
            });
            return Ok(Outcome::Stopped);
        }
        let mut pool_existing = existing_translation;
        let mut committed_before = committed.len();
        loop {
            match process_chapter_parallel(
                ctx,
                chapter,
                &chunks,
                acc,
                wd,
                &pool_existing,
                &clean_committed,
                total,
                snapshot.clone(),
                shared_pool.clone(),
            )
            .await?
            {
                PoolOutcome::Drained => {
                    let on_disk = translation::read_translated(&ctx.ws, chapter).await;
                    committed = translation::committed_chunk_indices_in(&on_disk);
                    clean_committed = committed.clone();
                    break;
                }
                PoolOutcome::Partial => {
                    // Pool pass aborted/stopped partway: chunks it already flushed
                    // are on disk with source hashes — adopt the hash-verified
                    // clean set so the retry does not re-translate
                    // (double-spend on) them; only genuinely pending chunks rerun.
                    let on_disk = translation::read_translated(&ctx.ws, chapter).await;
                    clean_committed = clean_committed_after_pool_abort(
                        &on_disk,
                        &sources,
                        &translator_model_id,
                        &style_fp,
                        ctx.target_language,
                    );
                    let committed_after = translation::committed_chunk_indices_in(&on_disk);
                    let remaining = total.saturating_sub(committed_after.len());
                    match partial_next_action(
                        ctx.ctl.is_stopped(),
                        committed_before,
                        committed_after.len(),
                    ) {
                        PartialNext::Stopped => {
                            ctx.tx.send(AppEvent::Log {
                                level: LogLevel::Warn,
                                msg: format!(
                                    "chapter {chapter}: pool pass stopped partway; {remaining} chunk(s) stay pending for resume (no serial fallback)"
                                ),
                            });
                            ctx.tx.send(AppEvent::ChapterStateChanged {
                                chapter,
                                state: resting_chapter_state(&on_disk),
                            });
                            return Ok(Outcome::Stopped);
                        }
                        PartialNext::AbortChapter => {
                            let reason = format!(
                                "chapter {chapter}: pool pass ended partial without progress (dispatcher stall or gate stop); aborting chapter — committed chunks stay on disk, remainder stays pending for resume"
                            );
                            ctx.tx.send(AppEvent::Log {
                                level: LogLevel::Warn,
                                msg: reason.clone(),
                            });
                            ctx.tx.send(AppEvent::ChapterStateChanged {
                                chapter,
                                state: resting_chapter_state(&on_disk),
                            });
                            return Ok(Outcome::Aborted { reason });
                        }
                        PartialNext::RetryPool => {
                            ctx.tx.send(AppEvent::Log {
                                level: LogLevel::Info,
                                msg: format!(
                                    "chapter {chapter}: pool pass partial after {} committed chunk(s); retrying {remaining} remaining chunk(s) via the pool (no reviewer)",
                                    committed_after.len()
                                ),
                            });
                            committed_before = committed_after.len();
                            pool_existing = on_disk;
                        }
                    }
                }
                PoolOutcome::Aborted { reason } => {
                    // Controlled chapter abort: finished siblings and shells
                    // are already on disk; the run halts here instead of
                    // erroring through to the next chapter.
                    return Ok(Outcome::Aborted { reason });
                }
            }
        }
    }
    // First-person narrator carried chunk-to-chunk within this chapter so a POV
    // section that spans a chunk boundary keeps the right "I". Reset per chapter.
    let mut pov_carry: Option<String> = None;
    // The previous chunk's source, in reading order, so a character referred to only
    // by pronoun in this chunk stays in the injected roster (see build_reference_ctx).
    let mut prev_chunk_text: Option<&str> = None;
    let mut prepared: Option<PreparedLookahead> = None;
    for (position, chunk) in chunks.iter().enumerate() {
        // GuardFallback: the pool above is the only engine (partial passes
        // retry through the pool — Q1 = R4 Stufe A). This loop is the
        // explicit serial mode (`always`/`selective`) only.
        if pool_mode {
            break;
        }
        if clean_committed.contains(&(chunk.index as u32)) {
            if let Some(draft) = prepared.take() {
                discard_prepared_lookahead(
                    ctx,
                    draft,
                    acc,
                    lookahead,
                    "the target chunk was already committed",
                )
                .await;
            }
            prev_chunk_text = Some(chunk.text.as_str());
            continue;
        }

        // Honor pause/stop between chunks ("current chunk finishes, then halts").
        if (ctx.ctl.is_paused() || ctx.ctl.is_stopped())
            && let Some(draft) = prepared.take()
        {
            let reason = if ctx.ctl.is_stopped() {
                "the run stopped"
            } else {
                "the run paused"
            };
            discard_prepared_lookahead(ctx, draft, acc, lookahead, reason).await;
        }
        if !gate(ctx, chapter).await {
            // Leave the interrupted chapter showing its true resting state — a
            // stop mid-chapter must not linger as Translating/Paused (or read
            // back as Done on the next scan).
            let on_disk = translation::read_translated(&ctx.ws, chapter).await;
            let state = resting_chapter_state(&on_disk);
            ctx.tx
                .send(AppEvent::ChapterStateChanged { chapter, state });
            return Ok(Outcome::Stopped);
        }
        ctx.tx.send(AppEvent::ChunkStarted {
            chapter,
            chunk: chunk.index,
            total,
            est_tokens: chunk.est_tokens,
        });
        // Fresh repetition state per chunk so one chunk's tail can't trip on the
        // next chunk's start.
        wd.reset_chunk();
        let next_chunk = chunks
            .get(position + 1)
            .filter(|next| !clean_committed.contains(&(next.index as u32)));
        let next_next_text = chunks.get(position + 2).map(|c| c.text.as_str());
        match process_chunk_with_lookahead(
            ctx,
            &snapshot,
            chapter,
            chunk,
            acc,
            wd,
            &mut pov_carry,
            prev_chunk_text,
            prepared.take(),
            next_chunk,
            next_next_text,
            lookahead,
            &mut prepared,
            owner,
        )
        .await?
        {
            ChunkOutcome::Committed | ChunkOutcome::NeedsReview => {}
            ChunkOutcome::Aborted { reason } => {
                let on_disk = translation::read_translated(&ctx.ws, chapter).await;
                let state = resting_chapter_state(&on_disk);
                ctx.tx
                    .send(AppEvent::ChapterStateChanged { chapter, state });
                return Ok(Outcome::Aborted { reason });
            }
        }
        prev_chunk_text = Some(chunk.text.as_str());
    }

    if let Some(draft) = prepared.take() {
        discard_prepared_lookahead(ctx, draft, acc, lookahead, "the chapter scope ended").await;
    }

    // The previous chapter's lore curator ran beside this chapter's chunks;
    // join it now so its delta lands before this chapter returns.
    if let Some(handle) = next_curator.take() {
        join_and_apply_curator(ctx, acc, handle).await;
    }

    // Whole-chapter coherence sweep: catch cross-chunk drift the per-chunk reviewer
    // can't see. Findings land as continuity notes (surfaced in the QA inbox), never
    // auto-applied. Best-effort — never fails the chapter.
    if ctx.cfg.coherence_check {
        run_coherence_sweep(ctx, &snapshot, chapter, &raw, acc, wd).await;
    }

    // Style refinement (parallel phase 5): every 6th chapter, at most 3 rules,
    // STYLE.md capped at 45 lines, never rewritten without a change.
    maybe_refine_style(ctx, acc, chapter).await;
    // Spawn this chapter's lore curator beside the next chapter's chunks;
    // it is joined at the end of N+1 before that chapter returns.
    // R8 prefilter (single-chunk chapters only): when every proper noun in
    // the chapter is already indexed, spawning the curator would only
    // restate the roster, so skip the call. Multi-chunk chapters keep the
    // curator unconditionally: beyond seeding names it also files implicit
    // register/relationship updates for already-known characters, which
    // the name prefilter cannot see.
    if total == 1 && chunk_proper_nouns_covered(&ctx.ws, &raw) {
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Info,
            msg: format!(
                "chapter {chapter}: lore curator skipped: all names already indexed - 0 calls"
            ),
        });
    } else {
        *next_curator = spawn_curator(ctx, chapter, &snapshot, &raw);
    }

    let any_needs_review = translation::read_translated(&ctx.ws, chapter)
        .await
        .contains(translation::REVIEW_NEEDED_MARKER);

    // All chunks are written either way; the run loop maps the outcome to the
    // chapter's final status (Done vs NeedsReview).
    ctx.tx.send(AppEvent::ChapterStateChanged {
        chapter,
        state: ChapterStatus::Appended,
    });
    if any_needs_review {
        Ok(Outcome::NeedsReview)
    } else {
        Ok(Outcome::Completed)
    }
}

/// Block while paused; return `false` if the run is (or becomes) stopped so the
/// caller aborts. Emits `PipelinePaused`/`PipelineResumed` and flips the active
/// chapter to `Paused` so the UI reflects the held state.
pub(super) async fn gate(ctx: &PipelineCtx, chapter: u32) -> bool {
    if ctx.ctl.is_stopped() {
        return false;
    }
    if ctx.ctl.is_paused() {
        ctx.tx.send(AppEvent::PipelinePaused);
        ctx.tx.send(AppEvent::ChapterStateChanged {
            chapter,
            state: ChapterStatus::Paused,
        });
        while ctx.ctl.is_paused() {
            tokio::time::sleep(Duration::from_millis(120)).await;
        }
        if ctx.ctl.is_stopped() {
            return false;
        }
        ctx.tx.send(AppEvent::PipelineResumed);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::{PartialNext, partial_next_action, window_allows_refill};

    #[test]
    fn b7_refill_counts_buffered_chapters_against_window() {
        // Empty pipeline: refill allowed up to the window.
        assert!(window_allows_refill(0, 0, 3));
        assert!(window_allows_refill(2, 0, 3));
        // Full window: inflight alone blocks.
        assert!(!window_allows_refill(3, 0, 3));
        // The B7 bug: finished chapters moved to the reorder buffer must
        // NOT free slots — with 1 inflight + 2 buffered and window 3, no
        // refill may spawn a fourth chapter ahead of the commit.
        assert!(!window_allows_refill(1, 2, 3));
        assert!(!window_allows_refill(0, 3, 3));
        // One committed chapter frees exactly one slot again.
        assert!(window_allows_refill(1, 1, 3));
        assert!(window_allows_refill(0, 0, 1));
        assert!(!window_allows_refill(0, 1, 1));
    }

    #[test]
    fn q1_pool_partial_retries_only_on_progress_and_never_when_stopped() {
        // Progress, not stopped: retry the remainder through the pool.
        assert_eq!(partial_next_action(false, 0, 1), PartialNext::RetryPool);
        assert_eq!(partial_next_action(false, 2, 5), PartialNext::RetryPool);
        // No progress, not stopped (dispatcher stall): explicit chapter
        // abort — never a silent fall-through to the serial reviewer loop.
        assert_eq!(partial_next_action(false, 0, 0), PartialNext::AbortChapter);
        assert_eq!(partial_next_action(false, 3, 3), PartialNext::AbortChapter);
        // Stopped wins over both progress and no-progress.
        assert_eq!(partial_next_action(true, 0, 2), PartialNext::Stopped);
        assert_eq!(partial_next_action(true, 2, 2), PartialNext::Stopped);
    }
}
