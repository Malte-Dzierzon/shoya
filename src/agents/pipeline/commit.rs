//! Chapter commit: parallel pool workers, ordered commit and pool drain, plus
//! the serial approved-chunk commit (from pipeline.rs; unchanged).

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::time::Duration;

use super::attempt::fresh_translator_input;
use super::flow::gate;
use super::lookahead::{
    LookaheadOwner, LookaheadState, PreparedLookahead, discard_prepared_lookahead, spawn_lookahead,
};
use super::pool::{
    ParallelChunkResult, ParallelSnapshot, PressureKind, SharedChapterPool,
    should_skip_orchestrator_turn, translate_chunk_parallel_worker,
};
use super::presync::{run_orchestrator_metadata_turn, sync_lexicon_for_needs_review};
use super::review::{
    abort_on_rate_limit, anyhow_retry_after_secs, commit_chunk_needs_review, error_is_infra_hold,
    error_is_rate_limited, hold_for_network,
};
use super::snapshot::ChapterContextSnapshot;
use super::watchdog::Watchdog;
use super::{Acc, ChunkOutcome, PipelineCtx, emit_chunk_committed, emit_usage, note_served_tier};
use crate::agents::chunk::Chunk;
use crate::agents::{aimd::AimdLimiter, continuity};
use crate::model::{AppEvent, ChapterStatus, ChunkState, LogLevel, TranslatorOut};
use crate::workspace::translation;

/// Translator identity bound into resume hashes: provider + model id, so a
/// model switch invalidates previously committed chunks instead of
/// silently skipping them on resume.
pub(super) fn translator_model_id(model: &crate::model::AgentModel) -> String {
    format!("{}:{}", model.provider.label(), model.model)
}

/// STYLE stand bound into resume hashes: fingerprint of the current
/// STYLE.md contents at the project root (empty project = empty stand).
pub(super) fn resume_style_fingerprint(ws: &crate::workspace::Workspace) -> String {
    let text = std::fs::read_to_string(ws.root.join("STYLE.md")).unwrap_or_default();
    translation::style_fingerprint(&text)
}

/// Resume hash for one approved chunk slice under the run's current
/// translator model and style stand (see `ChunkResumeKey`).
pub(super) fn chunk_resume_hash(ctx: &PipelineCtx, chunk: &Chunk) -> String {
    let model = translator_model_id(&ctx.models.translator);
    let style_fp = resume_style_fingerprint(&ctx.ws);
    translation::source_chunk_hash(
        &chunk.text,
        &translation::ChunkResumeKey {
            chunk_index: chunk.index as u32,
            translator_model: &model,
            style_fingerprint: &style_fp,
            target_language: ctx.target_language,
        },
    )
}

// PARALLEL-5
/// Commit one pool result in index order: approved translations flow through
/// the same append + metadata turn as the serial path; anything uncertain
/// lands as needs-review (sidecar + log, never chapter text).
pub(super) async fn commit_parallel_chunk(
    ctx: &PipelineCtx,
    acc: &mut Acc,
    chapter: u32,
    res: &ParallelChunkResult,
    commit_wd: &Watchdog,
) -> anyhow::Result<ChunkOutcome> {
    let chunk = &res.chunk;
    // Nothing usable came back (stall or transport failure without partial
    // text): commit an empty review shell so the gap is visible and re-runnable.
    let Some(out) = res.out.as_ref() else {
        return commit_chunk_needs_review(
            ctx,
            chapter,
            chunk,
            "",
            1,
            if res.guard_errors.is_empty() {
                "no usable translation".to_string()
            } else {
                res.guard_errors.join("\n")
            },
        )
        .await;
    };
    if !res.guard_errors.is_empty() {
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Warn,
            msg: format!(
                "chapter {chapter}: chunk {} still failing the guard after repair, kept as needs-review",
                chunk.index
            ),
        });
        // Same lexicon safety as the serial path: a guard-failed chunk with
        // usable text still contributes its translator discoveries.
        sync_lexicon_for_needs_review(ctx, acc, chapter, out, &chunk.text, &out.translated_text)
            .await;
        return commit_chunk_needs_review(
            ctx,
            chapter,
            chunk,
            &out.translated_text,
            2,
            res.guard_errors.join("\n"),
        )
        .await;
    }
    ctx.tx.send(AppEvent::ChunkStateChanged {
        chapter,
        chunk: chunk.index,
        state: ChunkState::Approved,
    });
    let source_hash = chunk_resume_hash(ctx, chunk);
    let bytes = translation::append_chunk_with_hash(
        &ctx.ws,
        chapter,
        chunk.index as u32,
        &out.translated_text,
        &source_hash,
    )
    .await
    .map_err(|e| anyhow::anyhow!("append chunk {} failed: {e}", chunk.index))?;
    emit_chunk_committed(ctx, chapter, chunk.index, bytes);
    // Fast path + zero-call commit path (see should_skip_orchestrator_turn):
    // no discoveries, or ChapterPreSync already synced entities ahead of the
    // workers — skip the per-chunk orchestrator network roundtrip.
    if should_skip_orchestrator_turn(
        ctx.cfg.orchestrator_mode,
        !(out.new_characters.is_empty()
            && out.new_terms.is_empty()
            && out.continuity_notes.is_empty()),
    ) {
        return Ok(ChunkOutcome::Committed);
    }
    // Infrastructure faults hold (stop-aware) and retry the turn instead of
    // aborting: the endpoint is down, not the request. Other metadata
    // failures stay best-effort so an approved chunk is never rolled back.
    let mut hold_failures = 0u32;
    let orch = loop {
        let turn = run_orchestrator_metadata_turn(ctx, chapter, out, &chunk.text);
        tokio::pin!(turn);
        let one = loop {
            tokio::select! {
                biased;
                r = &mut turn => break r,
                _ = tokio::time::sleep(std::time::Duration::from_millis(120)) => {
                    commit_wd.ping();
                    if ctx.ctl.is_stopped() {
                        break Err(anyhow::anyhow!("orchestrator metadata turn stopped"));
                    }
                }
            }
        };
        match one {
            Err(e) if error_is_infra_hold(&e) => {
                hold_failures += 1;
                if !hold_for_network(
                    ctx,
                    commit_wd,
                    "orchestrator",
                    chapter,
                    chunk.index,
                    hold_failures,
                    anyhow_retry_after_secs(&e),
                    &e,
                )
                .await
                {
                    break Err(anyhow::anyhow!(
                        "orchestrator metadata turn stopped during network hold"
                    ));
                }
            }
            other => break other,
        }
    };
    match orch {
        Ok((usage, _tool_calls)) => {
            acc.fold(&usage);
            note_served_tier(ctx, acc, &ctx.models.orchestrator, &usage);
            emit_usage(ctx, acc);
            Ok(ChunkOutcome::Committed)
        }
        // Rate-limit exhaustion aborts the run; other metadata failures stay
        // best-effort so an approved chunk is never rolled back.
        Err(e) if error_is_rate_limited(&e) => {
            Ok(abort_on_rate_limit(ctx, chapter, chunk, "orchestrator", &e))
        }
        Err(e) => {
            ctx.tx.send(AppEvent::Error {
                context: format!("orchestrator ch{chapter} chunk{}", chunk.index),
                msg: e.to_string(),
            });
            Ok(ChunkOutcome::Committed)
        }
    }
}
// PARALLEL-6a
/// Pop ready entries in pending-position order from a buffered pool map.
///
/// `expected` is the pending chunk indices in commit order and `*next`
/// the cursor position within it, so clean-committed chunks skipped on
/// resume (holes in chunk-index space, leading or middle) never stall
/// the flush. Pure helper so the streaming flush order is unit-testable.
pub(super) fn pop_contiguous_ready<T>(
    buffered: &mut std::collections::BTreeMap<usize, T>,
    expected: &[usize],
    next: &mut usize,
) -> Vec<T> {
    let mut out = Vec::new();
    while let Some(&key) = expected.get(*next) {
        let Some(v) = buffered.remove(&key) else {
            break;
        };
        out.push(v);
        *next += 1;
    }
    out
}

/// P2 continuity chaining: tail sentences of a *finished, approved*
/// predecessor result. Guard-failed drafts land as needs-review (never
/// chapter text), so they must not seed the next chunk's continuity —
/// those yield `None` and the dispatcher keeps the snapshot fallback.
/// Pure helper so the chaining rules are unit-testable.
pub(super) fn approved_predecessor_tail(
    res: &ParallelChunkResult,
    continuity_sentences: usize,
) -> Option<Vec<String>> {
    if !res.guard_errors.is_empty() {
        return None;
    }
    let out = res.out.as_ref()?;
    let tail =
        continuity::last_translated_sentences_from_text(&out.translated_text, continuity_sentences);
    if tail.is_empty() { None } else { Some(tail) }
}

/// Continuity for the chunk at `pos` in `chunks`: the recorded tail of its
/// direct predecessor (`chunks[pos - 1]`) when that predecessor already
/// finished, else `None` (snapshot fallback). Never skips a chunk — an
/// unfinished or ineligible predecessor does not chain its own tail
/// forward. Pure helper so the spawn-time lookup is unit-testable.
pub(super) fn predecessor_continuity(
    chunks: &[Chunk],
    pos: usize,
    finished_tails: &BTreeMap<usize, Vec<String>>,
) -> Option<Vec<String>> {
    let prev_index = chunks.get(pos.checked_sub(1)?)?.index;
    finished_tails.get(&prev_index).cloned()
}

/// Streaming-flush outcome: still open, gate closed (caller marks the
/// chapter Partial and stops), or a worker/commit abort was folded into
/// the batch (finished siblings still committed in order; the caller
/// turns this into a controlled chapter abort).
enum FlushOutcome {
    Open,
    GateClosed,
    Aborted { reason: String },
}

/// How a pool pass over one chapter ended.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum PoolOutcome {
    /// Every pending chunk committed; the serial loop skips all.
    Drained,
    /// Gate/stop/stall stopped the pass short; committed chunks stay on
    /// disk and the serial loop re-runs only the pending remainder.
    Partial,
    /// A worker or commit aborted (rate limit): finished siblings are
    /// preserved on disk (shells for the gaps), the chapter aborts in a
    /// controlled way and the run halts.
    Aborted { reason: String },
}

/// Streaming flush: commit every ready pending position in order.
/// An aborted chunk never discards its finished siblings: the popped
/// batch always commits in full (aborted items land as needs-review
/// shells), and the first abort reason is reported afterwards.
/// `GateClosed` puts every unprocessed remainder back into `done`.
#[allow(clippy::too_many_arguments)]
async fn flush_ready(
    ctx: &PipelineCtx,
    acc: &mut Acc,
    chapter: u32,
    done: &mut BTreeMap<usize, ParallelChunkResult>,
    expected: &[usize],
    next: &mut usize,
    committed: &mut usize,
    commit_wd: &Watchdog,
) -> anyhow::Result<FlushOutcome> {
    let mut abort_reason: Option<String> = None;
    let mut batch = pop_contiguous_ready(done, expected, next).into_iter();
    while let Some(res) = batch.next() {
        if !gate(ctx, chapter).await {
            done.insert(res.chunk.index, res);
            done.extend(batch.map(|r| (r.chunk.index, r)));
            return Ok(FlushOutcome::GateClosed);
        }
        acc.fold(&res.usage);
        note_served_tier(ctx, acc, &res.translator_model, &res.usage);
        emit_usage(ctx, acc);
        if let Some(reason) = &res.aborted {
            // Worker-aborted chunk: land a visible needs-review shell in
            // index order (salvaged partial text when present) so the
            // finished siblings behind it can still commit after it.
            abort_reason.get_or_insert_with(|| reason.clone());
            let text = res
                .out
                .as_ref()
                .map(|out| out.translated_text.as_str())
                .unwrap_or("");
            commit_chunk_needs_review(ctx, chapter, &res.chunk, text, 1, reason.clone()).await?;
        } else {
            match commit_parallel_chunk(ctx, acc, chapter, &res, commit_wd).await? {
                ChunkOutcome::Committed | ChunkOutcome::NeedsReview => {}
                ChunkOutcome::Aborted { reason } => {
                    ctx.tx.send(AppEvent::ChapterStateChanged {
                        chapter,
                        state: ChapterStatus::Partial,
                    });
                    abort_reason.get_or_insert(reason);
                }
            }
        }
        *committed += 1;
    }
    Ok(match abort_reason {
        Some(reason) => FlushOutcome::Aborted { reason },
        None => FlushOutcome::Open,
    })
}

/// Abort drain: after a worker/commit abort, commit every remaining
/// expected position in index order — finished siblings as-is, aborted
/// or never-finished chunks as needs-review shells — so no finished
/// work is discarded and every gap stays visible and re-runnable.
#[allow(clippy::too_many_arguments)]
async fn flush_abort_remainder(
    ctx: &PipelineCtx,
    acc: &mut Acc,
    chapter: u32,
    done: &mut BTreeMap<usize, ParallelChunkResult>,
    expected: &[usize],
    next: &mut usize,
    committed: &mut usize,
    commit_wd: &Watchdog,
    chunks_by_index: &BTreeMap<usize, &Chunk>,
    reason: &str,
) -> anyhow::Result<()> {
    while let Some(&idx) = expected.get(*next) {
        if !gate(ctx, chapter).await {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!(
                    "chapter {chapter}: abort drain stopped at chunk {idx}; remainder stays uncommitted for resume"
                ),
            });
            return Ok(());
        }
        match done.remove(&idx) {
            Some(res) => {
                acc.fold(&res.usage);
                note_served_tier(ctx, acc, &res.translator_model, &res.usage);
                emit_usage(ctx, acc);
                if let Some(aborted) = &res.aborted {
                    let text = res
                        .out
                        .as_ref()
                        .map(|out| out.translated_text.as_str())
                        .unwrap_or("");
                    commit_chunk_needs_review(ctx, chapter, &res.chunk, text, 1, aborted.clone())
                        .await?;
                } else {
                    commit_parallel_chunk(ctx, acc, chapter, &res, commit_wd).await?;
                }
            }
            None => {
                if let Some(chunk) = chunks_by_index.get(&idx) {
                    commit_chunk_needs_review(ctx, chapter, chunk, "", 1, reason.to_string())
                        .await?;
                }
            }
        }
        *committed += 1;
        *next += 1;
    }
    Ok(())
}

// M2 bounded dispatcher: never hold N pending JoinSet tasks. In-flight
// tasks stay <= `dispatch_bound(workers)` (workers + small lookahead);
// the semaphore still caps running workers via AIMD.
const DISPATCH_LOOKAHEAD: usize = 2;

/// In-flight JoinSet cap for `process_chapter_parallel`.
pub(super) fn dispatch_bound(workers: usize) -> usize {
    workers.saturating_add(DISPATCH_LOOKAHEAD)
}

/// Dispatcher stall decision. `None` guard (`loop_stall_secs == 0`, the
/// global watchdog off-switch) never trips. While any translator attempt
/// is active the guard defers: streamed deltas ping the per-attempt
/// watchdog, whose active-call stall arm owns quiet-stream detection, so a
/// long but alive stream must not read as a dispatcher stall. The guard
/// only trips when workers made no progress for the whole window with no
/// attempt in flight (stuck outside a call: admission, prep, dead task).
/// Pure helper so the coupling is unit-testable.
pub(super) fn dispatcher_stall_tripped(
    guard: Option<Duration>,
    idle: Duration,
    active_attempts: usize,
) -> bool {
    match guard {
        None => false,
        Some(window) => active_attempts == 0 && idle >= window,
    }
}

/// Parse a `retry after {n}s` hint from an aborted worker message
/// (`LlmError::RateLimited` displays as `rate limited (retry after Ns)`).
/// Pure helper so the stagger mapping is unit-testable.
pub(super) fn parse_retry_after_secs(haystack: &str) -> Option<u64> {
    let lower = haystack.to_ascii_lowercase();
    let needle = "retry after";
    let pos = lower.find(needle)?;
    let mut rest = &lower[pos + needle.len()..];
    // Skip to the first digit run (`after 2s`, `after: 2s`, `(retry after 2s)`).
    let mut start = None;
    for (idx, ch) in rest.char_indices() {
        if ch.is_ascii_digit() {
            start = Some(idx);
            break;
        }
    }
    rest = &rest[start?..];
    let mut end = 0;
    for ch in rest.chars() {
        if ch.is_ascii_digit() {
            end += ch.len_utf8();
        } else {
            break;
        }
    }
    if end == 0 {
        return None;
    }
    rest[..end].parse().ok()
}

/// Dynamic dispatch stagger (ms) for the next spawn at `position_in_window`.
/// Healthy (slots at max): small step `ceiling / workers` per position.
/// Under pressure: full `ceiling` step plus the last Retry-After share.
/// Always capped at `ceiling` (`worker_stagger_ms` stays ceiling/fallback).
pub(super) fn dynamic_dispatch_stagger_ms(
    ceiling_ms: u64,
    slots: usize,
    max_workers: usize,
    last_retry_after_ms: u64,
    position_in_window: usize,
) -> u64 {
    if ceiling_ms == 0 {
        return 0;
    }
    let max_w = max_workers.max(1) as u64;
    let step = if slots >= max_workers {
        ceiling_ms / max_w
    } else {
        ceiling_ms
    };
    let base = (position_in_window as u64).saturating_mul(step);
    let extra = last_retry_after_ms / max_w;
    base.saturating_add(extra).min(ceiling_ms)
}

// PARALLEL-6b (M2 bounded dispatcher)
// Run one chapter through the pool and commit in index order. `Drained`
// when every pending chunk was committed (the serial loop then skips
// all); a worker/commit abort preserves finished siblings (shells for
// the gaps) and reports `Aborted` for a controlled chapter abort.
// Bound: at most `dispatch_bound(workers)` JoinSet tasks exist at once;
// the rest wait in `pending[next_spawn..]`. Commit order stays
// index-ordered via `BTreeMap` + `pop_contiguous_ready`.
#[allow(clippy::too_many_arguments)]
pub(super) async fn process_chapter_parallel(
    ctx: &PipelineCtx,
    chapter: u32,
    chunks: &[Chunk],
    acc: &mut Acc,
    wd: &Watchdog,
    existing_translation: &str,
    clean_committed: &BTreeSet<u32>,
    total: usize,
    context: std::sync::Arc<ChapterContextSnapshot>,
    shared_pool: Option<std::sync::Arc<SharedChapterPool>>,
) -> anyhow::Result<PoolOutcome> {
    // One volume-wide AIMD budget (`shared_pool`, built by both the
    // serial and the concurrent chapter driver) caps translator streams
    // across the whole volume; the `None` fallback (direct callers only)
    // keeps a per-chapter limiter.
    let (workers, semaphore, aimd) = match &shared_pool {
        Some(shared) => (
            shared.workers(),
            shared.semaphore().clone(),
            shared.aimd().clone(),
        ),
        None => {
            let workers = ctx.cfg.parallel_workers_clamped();
            let aimd = std::sync::Arc::new(AimdLimiter::new(workers));
            let semaphore = std::sync::Arc::new(tokio::sync::Semaphore::new(aimd.slots().max(1)));
            (workers, semaphore, aimd)
        }
    };
    let pending: Vec<(usize, &Chunk)> = chunks
        .iter()
        .enumerate()
        .filter(|(_, c)| !clean_committed.contains(&(c.index as u32)))
        .collect();
    if pending.is_empty() {
        return Ok(PoolOutcome::Drained);
    }
    // Chapter-watchdog wiring: pool workers stream into their own
    // per-attempt watchdogs, so nothing pings the chapter watchdog while
    // the pool runs. Holding an external-wait token for the whole pool
    // pass marks chapter time as tracked chunk work (the chapter arm only
    // trips outside tracked work); the per-attempt stall arms and the
    // dispatcher guard below own stall detection inside the pool. The
    // dispatcher additionally pings `wd` on every completion/activity
    // tick so a later serial phase starts from fresh progress.
    let _pool_chapter_wait = wd.external_wait();
    let snapshot = std::sync::Arc::new(tokio::sync::RwLock::new(ParallelSnapshot {
        previous_translation: continuity::last_translated_sentences_from_text(
            existing_translation,
            ctx.cfg.continuity_sentences,
        ),
        // M1: workers read the run's telemetry handle from the shared snapshot
        // (no signature churn; the chapter watchdog owns the handle).
        telemetry: wd.telemetry(),
    }));
    // AIMD admission (see above): start at the configured worker ceiling,
    // halve on provider pressure, regrow +1 every 4th clean chunk. Chunk
    // commit order stays index-ordered (`BTreeMap`). Atomics — no lock.
    ctx.tx.send(AppEvent::Log {
        level: LogLevel::Info,
        msg: format!(
            "chapter {chapter}: aimd slots start {}/{}",
            aimd.slots(),
            workers
        ),
    });
    let bound = dispatch_bound(workers);
    let mut set = tokio::task::JoinSet::new();
    let mut done: BTreeMap<usize, ParallelChunkResult> = BTreeMap::new();
    // P2: continuity tails of finished, approved predecessors, keyed by
    // chunk index. Survives `done` draining into the commit flush, so a
    // chunk spawned after its predecessor committed still chains.
    let mut finished_tails: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    let pending_indices: Vec<usize> = pending.iter().map(|(_, c)| c.index).collect();
    let mut next_commit_pos = 0usize;
    let mut committed = 0usize;
    let total_pending = pending.len();
    let mut next_spawn = 0usize;
    let commit_wd = Watchdog::new(&ctx.cfg);
    // M2 dynamic stagger: last Retry-After share (ms, capped at ceiling).
    // Updated by finishing tasks, read when spawning the next ones.
    let pressure_delay_ms = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let stall_guard: Option<Duration> =
        (ctx.cfg.loop_stall_secs > 0).then(|| Duration::from_secs(ctx.cfg.loop_stall_secs));
    let active_attempts = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut last_progress = std::time::Instant::now();
    let texts: Vec<std::sync::Arc<str>> = chunks
        .iter()
        .map(|c| std::sync::Arc::from(c.text.as_str()))
        .collect();
    let shared_chunks: Vec<std::sync::Arc<Chunk>> = chunks
        .iter()
        .map(|c| std::sync::Arc::new(c.clone()))
        .collect();
    let chunks_by_index: BTreeMap<usize, &Chunk> = chunks.iter().map(|c| (c.index, c)).collect();
    let mut abort_reason: Option<String> = None;
    loop {
        // Admit up to the bound; the rest stay queued in `pending`.
        while next_spawn < pending.len() && set.len() < bound && abort_reason.is_none() {
            let (pos, _chunk) = pending[next_spawn];
            let prev = if pos > 0 {
                Some(texts[pos - 1].clone())
            } else {
                None
            };
            let next = texts.get(pos + 1).cloned();
            // P2: only a finished predecessor chains; in-flight or
            // ineligible predecessors keep the snapshot fallback.
            let predecessor = predecessor_continuity(chunks, pos, &finished_tails);
            let stagger = dynamic_dispatch_stagger_ms(
                ctx.cfg.worker_stagger_ms,
                aimd.slots(),
                workers,
                pressure_delay_ms.load(std::sync::atomic::Ordering::Relaxed),
                set.len(),
            );
            let fut = translate_chunk_parallel_worker(
                ctx.clone(),
                chapter,
                shared_chunks[pos].clone(),
                prev,
                next,
                predecessor,
                snapshot.clone(),
                stagger,
                semaphore.clone(),
                context.clone(),
                active_attempts.clone(),
            );
            let aimd_w = aimd.clone();
            let sem_w = semaphore.clone();
            let tx = ctx.tx.clone();
            let delay_w = pressure_delay_ms.clone();
            let ceiling = ctx.cfg.worker_stagger_ms;
            set.spawn(async move {
                let r = fut.await;
                if let Some(kind) = r.pressure {
                    if let Some((old, new)) = aimd_w.on_pressure_sync(&sem_w) {
                        tx.send(AppEvent::Log {
                            level: LogLevel::Warn,
                            msg: format!(
                                "chapter {chapter}: aimd backoff: {}, slots {old}->{new}",
                                kind.label()
                            ),
                        });
                    }
                    // Feed the next stagger from the Retry-After hint when the
                    // message carries one; stalls without a hint use half the
                    // ceiling so dispatches spread without freezing.
                    let aborted = r.aborted.as_deref().unwrap_or("");
                    // M6: central scheduler feeds the stagger too, so a hint
                    // observed inside the transport (not just the abort string)
                    // still spreads the next spawns.
                    delay_w.fetch_max(
                        crate::llm::client::pressure_delay_ms_capped(ceiling),
                        std::sync::atomic::Ordering::Relaxed,
                    );
                    if let Some(secs) = parse_retry_after_secs(aborted) {
                        let ms = secs.saturating_mul(1000).min(ceiling);
                        delay_w.fetch_max(ms, std::sync::atomic::Ordering::Relaxed);
                    } else if kind == PressureKind::Stall {
                        delay_w.fetch_max(ceiling / 2, std::sync::atomic::Ordering::Relaxed);
                    }
                } else if r.is_clean() {
                    if let Some((old, new)) = aimd_w.on_clean_chunk_sync(&sem_w) {
                        tx.send(AppEvent::Log {
                            level: LogLevel::Info,
                            msg: format!("chapter {chapter}: aimd slots {old}->{new}"),
                        });
                        // Recovery: clear the extra stagger once slots grow again.
                        delay_w.store(0, std::sync::atomic::Ordering::Relaxed);
                    }
                } else {
                    // Repetition / stall-guard / guard-failure (incl. failed
                    // repair) without typed pressure: never counts as clean
                    // and never grows slots. Still reconcile so a pending
                    // shrink can forget surplus permits now that this
                    // worker's own permit is free again.
                    aimd_w.sync_semaphore(&sem_w);
                }
                r
            });
            next_spawn += 1;
        }
        if set.is_empty() {
            break;
        }
        if ctx.ctl.is_stopped() {
            set.abort_all();
            break;
        }
        // Tick-poll the JoinSet instead of one long timeout: a worker
        // inside a streaming attempt keeps the guard deferred (its own
        // watchdog owns quiet-stream stalls), and every tick/completion
        // pings the chapter watchdog with pool progress.
        let joined = tokio::time::timeout(Duration::from_millis(100), set.join_next()).await;
        let res = match joined {
            Err(_) => {
                let active = active_attempts.load(std::sync::atomic::Ordering::Relaxed);
                if active > 0 {
                    last_progress = std::time::Instant::now();
                    wd.ping();
                    continue;
                }
                if dispatcher_stall_tripped(stall_guard, last_progress.elapsed(), active) {
                    ctx.tx.send(AppEvent::Log {
                        level: LogLevel::Warn,
                        msg: format!(
                            "chapter {chapter}: pool stall guard tripped, aborting leftovers"
                        ),
                    });
                    set.abort_all();
                    break;
                }
                continue;
            }
            Ok(None) => break,
            Ok(Some(r)) => {
                last_progress = std::time::Instant::now();
                wd.ping();
                r
            }
        };
        match res {
            Ok(r) => {
                // Worker abort (rate limit / fatal transport): never drop
                // the done buffer. Record the first reason, keep the
                // result for the ordered flush (it lands as a shell),
                // stop spawning, and let the abort drain preserve every
                // finished sibling before the controlled chapter abort.
                let aborted = r.aborted.is_some();
                if let Some(reason) = &r.aborted {
                    abort_reason.get_or_insert_with(|| reason.clone());
                }
                let tail = if aborted {
                    None
                } else {
                    approved_predecessor_tail(&r, ctx.cfg.continuity_sentences)
                };
                let idx = r.chunk.index;
                done.insert(idx, r);
                if let Some(tail) = tail {
                    finished_tails.insert(idx, tail);
                }
            }
            Err(e) if e.is_cancelled() => {}
            Err(e) => return Err(anyhow::anyhow!("pool worker panicked: {e}")),
        }
        let active = set.len().min(workers);
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Info,
            msg: format!(
                "chapter {chapter}: pool workers {active}/{workers} active, chunks {}/{total_pending} done",
                done.len(),
            ),
        });
        // Streaming flush: commit every ready pending position starting at
        // `next_commit_pos` so early chunks reach disk while the tail runs.
        match flush_ready(
            ctx,
            acc,
            chapter,
            &mut done,
            &pending_indices,
            &mut next_commit_pos,
            &mut committed,
            &commit_wd,
        )
        .await?
        {
            FlushOutcome::Open => {}
            FlushOutcome::GateClosed => {
                ctx.tx.send(AppEvent::ChapterStateChanged {
                    chapter,
                    state: ChapterStatus::Partial,
                });
                return Ok(PoolOutcome::Partial);
            }
            FlushOutcome::Aborted { reason } => {
                abort_reason.get_or_insert(reason);
            }
        }
        // On abort: no new spawns (guard above), but keep harvesting
        // in-flight siblings so finished work is preserved; the stall
        // guard still bounds a wedged remainder.
    }
    // Flush any remaining ready tail after the pool drained (normally
    // empty — the loop above already committed in order).
    let final_abort = match flush_ready(
        ctx,
        acc,
        chapter,
        &mut done,
        &pending_indices,
        &mut next_commit_pos,
        &mut committed,
        &commit_wd,
    )
    .await?
    {
        FlushOutcome::Open => None,
        FlushOutcome::GateClosed => {
            ctx.tx.send(AppEvent::ChapterStateChanged {
                chapter,
                state: ChapterStatus::Partial,
            });
            return Ok(PoolOutcome::Partial);
        }
        FlushOutcome::Aborted { reason } => Some(reason),
    };
    if let Some(reason) = abort_reason.or(final_abort) {
        // Controlled chapter abort: stop in-flight workers, harvest any
        // already-finished siblings, then commit the whole remainder in
        // order (shells for aborted/never-finished chunks).
        set.abort_all();
        while let Some(joined) = set.join_next().await {
            if let Ok(r) = joined {
                done.insert(r.chunk.index, r);
            }
        }
        ctx.tx.send(AppEvent::ChapterStateChanged {
            chapter,
            state: ChapterStatus::Partial,
        });
        flush_abort_remainder(
            ctx,
            acc,
            chapter,
            &mut done,
            &pending_indices,
            &mut next_commit_pos,
            &mut committed,
            &commit_wd,
            &chunks_by_index,
            &reason,
        )
        .await?;
        return Ok(PoolOutcome::Aborted { reason });
    }
    if committed < total_pending || ctx.ctl.is_stopped() {
        return Ok(PoolOutcome::Partial);
    }
    let _ = total;
    Ok(PoolOutcome::Drained)
}
/// How the approved-commit path exits.
pub(super) enum ApprovedCommitOutcome {
    Committed,
    /// Orchestrator infra fault after a successful hold: retry the attempt.
    RetryAttempt,
    Aborted(ChunkOutcome),
}

/// Append an approved chunk, spawn the lookahead draft, and run the
/// orchestrator metadata turn (watchdog-pinged while it runs).
#[allow(clippy::too_many_arguments)]
pub(super) async fn commit_approved_chunk(
    ctx: &PipelineCtx,
    acc: &mut Acc,
    snapshot: &ChapterContextSnapshot,
    wd: &Watchdog,
    chapter: u32,
    chunk: &Chunk,
    translated: &str,
    out: &TranslatorOut,
    pov: Option<&str>,
    next_chunk: Option<&Chunk>,
    next_next_text: Option<&str>,
    lookahead: &mut LookaheadState,
    next_prepared: &mut Option<PreparedLookahead>,
    owner: &LookaheadOwner,
    hold_failures: &mut u32,
) -> anyhow::Result<ApprovedCommitOutcome> {
    ctx.tx.send(AppEvent::ChunkStateChanged {
        chapter,
        chunk: chunk.index,
        state: ChunkState::Approved,
    });
    let source_hash = chunk_resume_hash(ctx, chunk);
    let bytes = translation::append_chunk_with_hash(
        &ctx.ws,
        chapter,
        chunk.index as u32,
        translated,
        &source_hash,
    )
    .await
    .map_err(|e| anyhow::anyhow!("append chunk {} failed: {e}", chunk.index))?;
    emit_chunk_committed(ctx, chapter, chunk.index, bytes);
    let mut spawned_lookahead = None;
    if lookahead.enabled
        && let Some(next) = next_chunk
    {
        let (input, scope_usage) = fresh_translator_input(
            ctx,
            snapshot,
            chapter,
            next,
            Some(&chunk.text),
            next_next_text,
            pov,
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
        let turn = run_orchestrator_metadata_turn(ctx, chapter, out, &chunk.text);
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
                        discard_prepared_lookahead(ctx, draft, acc, lookahead, reason).await;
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
        // Infrastructure faults hold (stop-aware) rather than abort;
        // other metadata failures stay best-effort so an approved
        // chunk is never rolled back.
        Err(e) if error_is_infra_hold(&e) => {
            *hold_failures += 1;
            if !hold_for_network(
                ctx,
                wd,
                "orchestrator",
                chapter,
                chunk.index,
                *hold_failures,
                anyhow_retry_after_secs(&e),
                &e,
            )
            .await
            {
                return Ok(ApprovedCommitOutcome::Aborted(ChunkOutcome::Aborted {
                    reason: format!(
                        "orchestrator ch{chapter} chunk{}: run stopped during network hold",
                        chunk.index
                    ),
                }));
            }
            return Ok(ApprovedCommitOutcome::RetryAttempt);
        }
        // Rate-limit exhaustion aborts the run; other metadata failures
        // stay best-effort so an approved chunk is never rolled back.
        Err(e) if error_is_rate_limited(&e) => {
            return Ok(ApprovedCommitOutcome::Aborted(abort_on_rate_limit(
                ctx,
                chapter,
                chunk,
                "orchestrator",
                &e,
            )));
        }
        Err(e) => {
            ctx.tx.send(AppEvent::Error {
                context: format!("orchestrator ch{chapter} chunk{}", chunk.index),
                msg: e.to_string(),
            });
        }
    }
    *next_prepared = spawned_lookahead;
    Ok(ApprovedCommitOutcome::Committed)
}
