//! Parallel chapter commit: pool workers, ordered commit and pool drain (from pipeline.rs; unchanged).

use std::collections::BTreeMap;
use std::collections::BTreeSet;

use super::{Acc, ChunkOutcome, PipelineCtx, note_served_tier};
use super::pool::{
    ParallelChunkResult, ParallelSnapshot, aimd_pressure_kind,
    should_skip_orchestrator_turn, translate_chunk_parallel_worker,
};
use super::flow::gate;
use super::presync::{run_orchestrator_metadata_turn, sync_lexicon_for_needs_review};
use super::review::{
    abort_on_rate_limit, commit_chunk_needs_review, error_is_infra_hold, error_is_rate_limited,
    hold_for_network,
};
use super::watchdog::Watchdog;
use crate::agents::chunk::Chunk;
use crate::agents::{aimd::AimdLimiter, continuity};
use crate::model::{AppEvent, ChapterStatus, ChunkState, LogLevel};
use crate::workspace::translation;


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
    let bytes = translation::append_chunk(&ctx.ws, chapter, chunk.index as u32, &out.translated_text)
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
            ctx.tx.send(AppEvent::UsageUpdate {
                run: acc.run,
                chapter: acc.chapter,
            });
            Ok(ChunkOutcome::Committed)
        }
        // Rate-limit exhaustion aborts the run; other metadata failures stay
        // best-effort so an approved chunk is never rolled back.
        Err(e) if error_is_rate_limited(&e) => Ok(abort_on_rate_limit(
            ctx,
            chapter,
            chunk,
            "orchestrator",
            &e,
        )),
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
/// Pop contiguous ready entries starting at `*next` from a buffered pool map.
/// Pure helper so the streaming flush order is unit-testable.
pub(super) fn pop_contiguous_ready<T>(buffered: &mut std::collections::BTreeMap<usize, T>, next: &mut usize) -> Vec<T> {
    let mut out = Vec::new();
    while let Some(v) = buffered.remove(next) {
        out.push(v);
        *next += 1;
    }
    out
}

// PARALLEL-6a
/// Join the pool with streaming ordered commit: as workers finish via
/// `join_next`, buffer in `BTreeMap` and immediately flush contiguous ready
/// indices (`next_commit_idx`) to disk instead of waiting for the tail.
/// Returns the number of chunks committed.
pub(super) struct PoolDrain<'a> {
    ctx: &'a PipelineCtx,
    chapter: u32,
    set: &'a mut tokio::task::JoinSet<ParallelChunkResult>,
    workers: usize,
    total_pending: usize,
    pending_indices: &'a [usize],
    acc: &'a mut Acc,
    commit_wd: &'a Watchdog,
}

pub(super) async fn join_parallel_pool(drain: PoolDrain<'_>) -> anyhow::Result<usize> {
    let PoolDrain {
        ctx,
        chapter,
        set,
        workers,
        total_pending,
        pending_indices,
        acc,
        commit_wd,
    } = drain;
    let mut done: BTreeMap<usize, ParallelChunkResult> = BTreeMap::new();
    let mut next_commit_idx = pending_indices.iter().copied().min().unwrap_or(0);
    let mut committed = 0usize;
    let stall_guard = std::time::Duration::from_secs(ctx.cfg.loop_stall_secs.max(30));
    loop {
        if set.is_empty() {
            break;
        }
        if ctx.ctl.is_stopped() {
            set.abort_all();
            break;
        }
        let joined = tokio::time::timeout(stall_guard, set.join_next()).await;
        let res = match joined {
            Err(_) => {
                ctx.tx.send(AppEvent::Log {
                    level: LogLevel::Warn,
                    msg: format!("chapter {chapter}: pool stall guard tripped, aborting leftovers"),
                });
                set.abort_all();
                break;
            }
            Ok(None) => break,
            Ok(Some(r)) => r,
        };
        match res {
            Ok(r) => {
                if let Some(reason) = r.aborted {
                    return Err(anyhow::anyhow!("{reason}"));
                }
                done.insert(r.chunk.index, r);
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
        // Streaming flush: commit every contiguous ready index starting at
        // `next_commit_idx` so early chunks reach disk while the tail runs.
        for res in pop_contiguous_ready(&mut done, &mut next_commit_idx) {
            if !gate(ctx, chapter).await {
                ctx.tx.send(AppEvent::ChapterStateChanged {
                    chapter,
                    state: ChapterStatus::Partial,
                });
                return Ok(committed);
            }
            acc.fold(&res.usage);
            note_served_tier(ctx, acc, &res.translator_model, &res.usage);
            ctx.tx.send(AppEvent::UsageUpdate {
                run: acc.run,
                chapter: acc.chapter,
            });
            match commit_parallel_chunk(ctx, acc, chapter, &res, commit_wd).await? {
                ChunkOutcome::Committed | ChunkOutcome::NeedsReview => {}
                ChunkOutcome::Aborted { reason } => {
                    ctx.tx.send(AppEvent::ChapterStateChanged {
                        chapter,
                        state: ChapterStatus::Partial,
                    });
                    anyhow::bail!("{reason}");
                }
            }
            committed += 1;
        }
    }
    // Flush any remaining contiguous tail after the pool drained (normally
    // empty — the loop above already committed in order).
    for res in pop_contiguous_ready(&mut done, &mut next_commit_idx) {
        if !gate(ctx, chapter).await {
            ctx.tx.send(AppEvent::ChapterStateChanged {
                chapter,
                state: ChapterStatus::Partial,
            });
            return Ok(committed);
        }
        acc.fold(&res.usage);
        note_served_tier(ctx, acc, &res.translator_model, &res.usage);
        ctx.tx.send(AppEvent::UsageUpdate {
            run: acc.run,
            chapter: acc.chapter,
        });
        match commit_parallel_chunk(ctx, acc, chapter, &res, commit_wd).await? {
            ChunkOutcome::Committed | ChunkOutcome::NeedsReview => {}
            ChunkOutcome::Aborted { reason } => {
                ctx.tx.send(AppEvent::ChapterStateChanged {
                    chapter,
                    state: ChapterStatus::Partial,
                });
                anyhow::bail!("{reason}");
            }
        }
        committed += 1;
    }
    Ok(committed)
}

// PARALLEL-6b
/// Run one chapter through the pool and commit in index order. Returns true
/// when every pending chunk was committed (the serial loop then skips all).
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
) -> anyhow::Result<bool> {
    let workers = ctx.cfg.parallel_workers_clamped();
    let pending: Vec<(usize, &Chunk)> = chunks
        .iter()
        .enumerate()
        .filter(|(_, c)| !clean_committed.contains(&(c.index as u32)))
        .collect();
    if pending.is_empty() {
        return Ok(true);
    }
    let snapshot = std::sync::Arc::new(tokio::sync::RwLock::new(ParallelSnapshot {
        previous_translation: continuity::last_translated_sentences_from_text(
            existing_translation,
            ctx.cfg.continuity_sentences,
        ),
    }));
    let semaphore = std::sync::Arc::new(tokio::sync::Semaphore::new(
        AimdLimiter::new(workers).slots(),
    ));
    // AIMD admission: start at the configured worker ceiling, halve on
    // provider pressure, regrow +1 every 4th clean chunk. Commit order stays
    // index-ordered (`join_parallel_pool`). Atomics — no lock needed.
    let aimd = std::sync::Arc::new(AimdLimiter::new(workers));
    ctx.tx.send(AppEvent::Log {
        level: LogLevel::Info,
        msg: format!(
            "chapter {chapter}: aimd slots start {}/{}",
            aimd.slots(),
            workers
        ),
    });
    let mut set = tokio::task::JoinSet::new();
    for (slot, (pos, chunk)) in pending.iter().enumerate() {
        let prev = if *pos > 0 {
            Some(chunks[*pos - 1].text.clone())
        } else {
            None
        };
        let next = chunks.get(pos + 1).map(|c| c.text.clone());
        let fut = translate_chunk_parallel_worker(
            ctx.clone(),
            chapter,
            (*chunk).clone(),
            prev,
            next,
            snapshot.clone(),
            (slot as u64) * ctx.cfg.worker_stagger_ms,
            semaphore.clone(),
        );
        let aimd_w = aimd.clone();
        let sem_w = semaphore.clone();
        let tx = ctx.tx.clone();
        set.spawn(async move {
            let r = fut.await;
            if let Some(kind) = r.aborted.as_deref().and_then(aimd_pressure_kind) {
                if let Some((old, new)) = aimd_w.on_pressure() {
                    // Best-effort shrink: forget free permits down to the new
                    // slot count. Permits held by running workers release
                    // naturally, so any overshoot is transient and bounded.
                    for _ in new..old {
                        match sem_w.clone().try_acquire_owned() {
                            Ok(permit) => permit.forget(),
                            Err(_) => break,
                        }
                    }
                    tx.send(AppEvent::Log {
                        level: LogLevel::Warn,
                        msg: format!(
                            "chapter {chapter}: aimd backoff: {kind}, slots {old}->{new}"
                        ),
                    });
                }
            } else if let Some((old, new)) = aimd_w.on_clean_chunk() {
                sem_w.add_permits(1);
                tx.send(AppEvent::Log {
                    level: LogLevel::Info,
                    msg: format!("chapter {chapter}: aimd slots {old}->{new}"),
                });
            }
            r
        });
    }
    let total_pending = pending.len();
    let pending_indices: Vec<usize> = pending.iter().map(|(_, c)| c.index).collect();
    let commit_wd = Watchdog::new(&ctx.cfg);
    let committed = join_parallel_pool(PoolDrain {
        ctx,
        chapter,
        set: &mut set,
        workers,
        total_pending,
        pending_indices: &pending_indices,
        acc,
        commit_wd: &commit_wd,
    })
    .await?;
    if committed < total_pending || ctx.ctl.is_stopped() {
        return Ok(false);
    }
    let _ = wd;
    let _ = total;
    Ok(true)
}
