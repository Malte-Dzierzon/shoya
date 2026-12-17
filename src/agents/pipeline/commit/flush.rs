//! Streaming flush and abort drain for the parallel pool (extracted from
//! `commit.rs`): commits pool results in index order and preserves every
//! finished sibling across a worker/commit abort.

use std::collections::BTreeMap;

use super::super::flow::gate;
use super::super::pool::ParallelChunkResult;
use super::super::review::commit_chunk_needs_review;
use super::super::watchdog::Watchdog;
use super::super::{Acc, ChunkOutcome, PipelineCtx, emit_usage, note_served_tier};
use super::commit_parallel_chunk;
use super::pop_contiguous_ready;
use crate::agents::chunk::Chunk;
use crate::model::{AppEvent, ChapterStatus, LogLevel};

/// Streaming-flush outcome: still open, gate closed (caller marks the
/// chapter Partial and stops), or a worker/commit abort was folded into
/// the batch (finished siblings still committed in order; the caller
/// turns this into a controlled chapter abort).
pub(super) enum FlushOutcome {
    Open,
    GateClosed,
    Aborted { reason: String },
}

/// How a pool pass over one chapter ended.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PoolOutcome {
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

/// Fold one finished result's usage into the run totals (shared by the
/// streaming flush and the abort drain).
fn fold_result_usage(ctx: &PipelineCtx, acc: &mut Acc, res: &ParallelChunkResult) {
    acc.fold(&res.usage);
    note_served_tier(ctx, acc, &res.translator_model, &res.usage);
    emit_usage(ctx, acc);
}

/// Land a worker-aborted result as a visible needs-review shell in index
/// order (salvaged partial text when present) so the finished siblings
/// behind it can still commit after it.
async fn commit_aborted_shell(
    ctx: &PipelineCtx,
    chapter: u32,
    res: &ParallelChunkResult,
    reason: &str,
) -> anyhow::Result<()> {
    let text = res
        .out
        .as_ref()
        .map(|out| out.translated_text.as_str())
        .unwrap_or("");
    commit_chunk_needs_review(ctx, chapter, &res.chunk, text, 1, reason.to_string()).await?;
    Ok(())
}

/// Streaming flush: commit every ready pending position in order.
/// An aborted chunk never discards its finished siblings: the popped
/// batch always commits in full (aborted items land as needs-review
/// shells), and the first abort reason is reported afterwards.
/// `GateClosed` puts every unprocessed remainder back into `done`.
#[allow(clippy::too_many_arguments)]
pub(super) async fn flush_ready(
    ctx: &PipelineCtx,
    binding: &super::ResumeBinding,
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
        fold_result_usage(ctx, acc, &res);
        if let Some(reason) = &res.aborted {
            abort_reason.get_or_insert_with(|| reason.clone());
            commit_aborted_shell(ctx, chapter, &res, reason).await?;
        } else {
            match commit_parallel_chunk(ctx, binding, acc, chapter, &res, commit_wd).await? {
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
pub(super) async fn flush_abort_remainder(
    ctx: &PipelineCtx,
    binding: &super::ResumeBinding,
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
                fold_result_usage(ctx, acc, &res);
                if let Some(aborted) = &res.aborted {
                    commit_aborted_shell(ctx, chapter, &res, aborted).await?;
                } else {
                    commit_parallel_chunk(ctx, binding, acc, chapter, &res, commit_wd).await?;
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
