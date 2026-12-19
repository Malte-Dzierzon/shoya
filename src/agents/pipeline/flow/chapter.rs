//! Chapter runner: watchdog wrapper, phase decomposition and the pause gate.

use std::collections::BTreeSet;

use std::time::Duration;

use super::super::commit::{PoolOutcome, ResumeBinding, process_chapter_parallel};
use super::super::curator::{CuratorHandle, join_and_apply_curator, spawn_curator};
use super::super::lookahead::{
    LookaheadOwner, LookaheadState, PreparedLookahead, abort_owned_lookahead,
    discard_prepared_lookahead,
};
use super::super::pool::SharedChapterPool;
use super::super::presync::{
    PresyncOutcome, chunk_proper_nouns_covered_for_source, run_chapter_presync,
    spawn_next_chapter_presync,
};
use super::super::review::run_coherence_sweep;
use super::super::snapshot::ChapterContextSnapshot;
use super::super::style_refine::maybe_refine_style;
use super::super::watchdog::{LoopReason, Watchdog};
use super::super::worker::process_chunk_with_lookahead;
use super::super::{Acc, ChunkOutcome, Outcome, PipelineCtx};
use crate::agents::chunk::{Chunk, chunk_chapter_with_profile};
use crate::cleanse;
use crate::model::{AppEvent, ChapterStatus, LanguageCode, LogLevel, TargetLanguage, profile_for};
use crate::workspace::translation;

use super::volume::SharedBudgetManager;

/// Clean-committed set after a pool pass that did NOT drain (stall abort,
/// gate stop): chunks the pool already flushed to disk carry source hashes,
/// so re-derive the hash-verified clean set from the on-disk text exactly
/// like chapter resume does. Without this the pool retry re-translates
/// (and re-spends on) chunks the pool committed before aborting.
pub(in crate::agents::pipeline) fn clean_committed_after_pool_abort(
    on_disk: &str,
    sources: &[(u32, &str)],
    binding: &ResumeBinding,
    lang: TargetLanguage,
) -> BTreeSet<u32> {
    translation::hash_verified_clean_indices(
        on_disk,
        sources,
        &binding.translator_model,
        &binding.style_fingerprint,
        lang,
        &binding.source_code,
        binding.effort,
        &binding.prompt_version,
    )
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

/// What `run_pool_phase` does after a no-progress `Partial` pool pass
/// (dispatcher stall): spend one chapter re-translate from the same
/// budget `process_chapter_watched` applies to watchdog stalls, or abort.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::agents::pipeline) enum StallRetryNext {
    /// Budget remains: re-queue the unfinished chunks through the pool.
    RetryPool,
    /// Budget spent (or run stopped): abort the chapter as before.
    AbortRun,
}

/// Stall-path re-translate decision (U16 gap 3): the pool's dispatcher
/// stall guard returns `Partial` from inside the chapter watchdog's
/// external-wait window, so `process_chapter_watched` never sees a
/// `Looped` trip and its re-translate budget was bypassed entirely
/// (0 retries, immediate run abort). The same
/// `max_chapter_retranslates` budget therefore applies here: retry the
/// pool pass — committed chunks stay on disk via `clean_committed`, so
/// only unfinished chunks rerun — while budget remains, and abort only
/// after it is spent. Stopped wins over retry.
pub(in crate::agents::pipeline) fn stall_retranslate_next(
    stopped: bool,
    stall_retries: u32,
    max_retranslates: u32,
) -> StallRetryNext {
    if stopped || stall_retries >= max_retranslates {
        StallRetryNext::AbortRun
    } else {
        StallRetryNext::RetryPool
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
    bg_presync_covered: bool,
) -> anyhow::Result<Outcome> {
    let max_retranslates = ctx.cfg.max_chapter_retranslates;
    let mut retranslates = 0u32;
    loop {
        wd.reset_chapter();
        let owner = LookaheadOwner::default();
        let run = tokio::select! {
            biased;
            res = process_chapter(ctx, chapter, acc, wd, lookahead, &owner, next_presync, next_curator, shared_pool.clone(), budget, overlap, bg_presync_covered) => ChapterRun::Finished(res),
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

/// Resume analysis for one chapter: what is already on disk and which chunks
/// this run may skip.
struct ChapterResume {
    existing: String,
    committed: BTreeSet<u32>,
    clean_committed: BTreeSet<u32>,
    binding: ResumeBinding,
    source_code: LanguageCode,
    skipped: usize,
}

/// Read and chunk the raw chapter, then analyse the translated file for
/// resume. `None` means the chapter is already complete (image-only, or no
/// translatable prose).
async fn prepare_chapter(
    ctx: &PipelineCtx,
    chapter: u32,
    budget: &SharedBudgetManager,
) -> anyhow::Result<Option<(String, Vec<Chunk>, usize, ChapterResume)>> {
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
        return Ok(None);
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
        let source_code = ctx.source_language.resolve_for_text(&raw);
        let profile = profile_for(&source_code);
        chunk_chapter_with_profile(&raw, target, ctx.cfg.chunk_hard_cap_tokens, &profile)
    };
    if chunks.is_empty() {
        // No translatable prose after chunking — treat as image-only passthrough.
        translation::write_image_only(&ctx.ws, chapter, &raw)?;
        return Ok(None);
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
    // current slice, translator model, transformed style stand,
    // languages, effort and prompt version: edited sources, shifted
    // boundaries or a model/style/language/effort/prompt switch
    // retranslate exactly the affected chunks. Entries without a stored
    // hash (pre-hash files) are never silently trusted.
    let existing = translation::read_translated(&ctx.ws, chapter).await;
    let committed = translation::committed_chunk_indices_in(&existing);
    let needs_review = translation::review_needed_chunk_indices_in(&existing);
    let sources: Vec<(u32, &str)> = chunks
        .iter()
        .map(|chunk| (chunk.index as u32, chunk.text.as_str()))
        .collect();
    // Resolve the effective source language ONCE per chapter from
    // the raw chapter text and thread it into this binding and the
    // snapshot below — verify and every commit share this one value.
    let chapter_source_code = ctx.source_language.resolve_for_text(&raw);
    // Binding once per chapter (transformed style stand reads the
    // snapshot/TM Fassung); the pool-abort re-derivation below reuses
    // this same binding instead of re-reading anything. This is the
    // prepare-time stand (disk read before the pre-sync);
    // `process_chapter` refreshes it from the snapshot's frozen style
    // block once the snapshot loads (U18), superseding this value if
    // STYLE.md changed during preparation.
    let binding = ResumeBinding::from_ctx_with_source_code(ctx, chapter_source_code);
    let clean_committed: BTreeSet<u32> = translation::hash_verified_clean_indices(
        &existing,
        &sources,
        &binding.translator_model,
        &binding.style_fingerprint,
        ctx.target_language,
        &binding.source_code,
        binding.effort,
        &binding.prompt_version,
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

    Ok(Some((
        raw,
        chunks,
        total,
        ChapterResume {
            existing,
            committed,
            clean_committed,
            binding,
            source_code: chapter_source_code,
            skipped,
        },
    )))
}

/// GuardFallback pool engine for one chapter. Returns `Some(outcome)` when the
/// chapter ends early (stopped or aborted), `None` once the pool drained.
#[allow(clippy::too_many_arguments)]
async fn run_pool_phase(
    ctx: &PipelineCtx,
    chapter: u32,
    chunks: &[Chunk],
    acc: &mut Acc,
    wd: &Watchdog,
    resume: &mut ChapterResume,
    snapshot: std::sync::Arc<ChapterContextSnapshot>,
    shared_pool: Option<std::sync::Arc<SharedChapterPool>>,
) -> anyhow::Result<Option<Outcome>> {
    if ctx.ctl.is_stopped() {
        ctx.tx.send(AppEvent::ChapterStateChanged {
            chapter,
            state: resting_chapter_state(&resume.existing),
        });
        return Ok(Some(Outcome::Stopped));
    }
    let sources: Vec<(u32, &str)> = chunks
        .iter()
        .map(|chunk| (chunk.index as u32, chunk.text.as_str()))
        .collect();
    let mut pool_existing = std::mem::take(&mut resume.existing);
    let mut committed_before = resume.committed.len();
    // Stall-path re-translates spent by this pool phase (U16 gap 3);
    // cumulative for the chapter pass — progress retries do not refund it.
    let mut stall_retries = 0u32;
    loop {
        match process_chapter_parallel(
            ctx,
            chapter,
            chunks,
            acc,
            wd,
            &pool_existing,
            &resume.clean_committed,
            chunks.len(),
            snapshot.clone(),
            shared_pool.clone(),
        )
        .await?
        {
            PoolOutcome::Drained => {
                let on_disk = translation::read_translated(&ctx.ws, chapter).await;
                resume.committed = translation::committed_chunk_indices_in(&on_disk);
                resume.clean_committed = resume.committed.clone();
                break;
            }
            PoolOutcome::Partial => {
                // Pool pass aborted/stopped partway: chunks it already flushed
                // are on disk with source hashes — adopt the hash-verified
                // clean set so the retry does not re-translate
                // (double-spend on) them; only genuinely pending chunks rerun.
                let on_disk = translation::read_translated(&ctx.ws, chapter).await;
                resume.clean_committed = clean_committed_after_pool_abort(
                    &on_disk,
                    &sources,
                    &resume.binding,
                    ctx.target_language,
                );
                let committed_after = translation::committed_chunk_indices_in(&on_disk);
                let remaining = chunks.len().saturating_sub(committed_after.len());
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
                        return Ok(Some(Outcome::Stopped));
                    }
                    PartialNext::AbortChapter => {
                        // U16 gap 3: a dispatcher stall must not bypass the
                        // chapter re-translate budget. While budget remains,
                        // re-queue the unfinished chunks through the pool
                        // (committed chunks stay on disk); abort only after.
                        match stall_retranslate_next(
                            ctx.ctl.is_stopped(),
                            stall_retries,
                            ctx.cfg.max_chapter_retranslates,
                        ) {
                            StallRetryNext::RetryPool => {
                                stall_retries += 1;
                                let max_retranslates = ctx.cfg.max_chapter_retranslates;
                                ctx.tx.send(AppEvent::ChapterLooping {
                                    chapter,
                                    reason: "pool dispatcher stall (no progress)".to_string(),
                                    attempt: stall_retries,
                                    max: max_retranslates,
                                });
                                ctx.tx.send(AppEvent::Log {
                                    level: LogLevel::Warn,
                                    msg: format!(
                                        "chapter {chapter}: pool pass stalled without progress — re-queueing unfinished chunks ({stall_retries}/{max_retranslates})"
                                    ),
                                });
                                ctx.tx.send(AppEvent::ChapterStateChanged {
                                    chapter,
                                    state: ChapterStatus::Chunking,
                                });
                                committed_before = committed_after.len();
                                pool_existing = on_disk;
                            }
                            StallRetryNext::AbortRun => {
                                let reason = format!(
                                    "chapter {chapter}: pool pass ended partial without progress after {stall_retries} stall re-translation(s) (dispatcher stall or gate stop); aborting chapter — committed chunks stay on disk, remainder stays pending for resume"
                                );
                                ctx.tx.send(AppEvent::Log {
                                    level: LogLevel::Warn,
                                    msg: reason.clone(),
                                });
                                ctx.tx.send(AppEvent::ChapterStateChanged {
                                    chapter,
                                    state: resting_chapter_state(&on_disk),
                                });
                                return Ok(Some(Outcome::Aborted { reason }));
                            }
                        }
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
                return Ok(Some(Outcome::Aborted { reason }));
            }
        }
    }
    Ok(None)
}

/// Explicit serial reviewer loop (`always`/`selective` review modes).
/// Returns `Some(outcome)` on an early stop/abort, `None` after the last chunk.
#[allow(clippy::too_many_arguments)]
async fn run_serial_phase(
    ctx: &PipelineCtx,
    chapter: u32,
    chunks: &[Chunk],
    total: usize,
    clean_committed: &BTreeSet<u32>,
    acc: &mut Acc,
    wd: &Watchdog,
    lookahead: &mut LookaheadState,
    owner: &LookaheadOwner,
    snapshot: &ChapterContextSnapshot,
    prepared: &mut Option<PreparedLookahead>,
) -> anyhow::Result<Option<Outcome>> {
    // First-person narrator carried chunk-to-chunk within this chapter so a POV
    // section that spans a chunk boundary keeps the right "I". Reset per chapter.
    let mut pov_carry: Option<String> = None;
    // The previous chunk's source, in reading order, so a character referred to only
    // by pronoun in this chunk stays in the injected roster (see build_reference_ctx).
    let mut prev_chunk_text: Option<&str> = None;
    for (position, chunk) in chunks.iter().enumerate() {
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
            return Ok(Some(Outcome::Stopped));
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
            snapshot,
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
            prepared,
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
                return Ok(Some(Outcome::Aborted { reason }));
            }
        }
        prev_chunk_text = Some(chunk.text.as_str());
    }
    Ok(None)
}

/// Post-chunk chapter work: join the previous curator, coherence sweep, style
/// refinement, spawn this chapter's curator and map the final outcome.
#[allow(clippy::too_many_arguments)]
async fn finish_chapter(
    ctx: &PipelineCtx,
    chapter: u32,
    raw: &str,
    total: usize,
    snapshot: &ChapterContextSnapshot,
    acc: &mut Acc,
    wd: &Watchdog,
    next_curator: &mut Option<CuratorHandle>,
) -> Outcome {
    // The previous chapter's lore curator ran beside this chapter's chunks;
    // join it now so its delta lands before this chapter returns.
    if let Some(handle) = next_curator.take() {
        join_and_apply_curator(ctx, acc, handle).await;
    }

    // Whole-chapter coherence sweep: catch cross-chunk drift the per-chunk reviewer
    // can't see. Findings land as continuity notes (surfaced in the QA inbox), never
    // auto-applied. Best-effort — never fails the chapter.
    if ctx.cfg.coherence_check && ctx.domain_profile().is_literary() {
        run_coherence_sweep(ctx, snapshot, chapter, raw, acc, wd).await;
    }

    // Style refinement (parallel phase 5): every 6th chapter, at most 3 rules,
    // STYLE.md capped at 45 lines, never rewritten without a change.
    // Generic profile (U13): style-refine is part of the literary bundle.
    if ctx.domain_profile().is_literary() {
        maybe_refine_style(ctx, acc, chapter).await;
    }
    // Spawn this chapter's lore curator beside the next chapter's chunks;
    // it is joined at the end of N+1 before that chapter returns.
    // R8 prefilter (single-chunk chapters only): when every proper noun in
    // the chapter is already indexed, spawning the curator would only
    // restate the roster, so skip the call. Multi-chunk chapters keep the
    // curator unconditionally: beyond seeding names it also files implicit
    // register/relationship updates for already-known characters, which
    // the name prefilter cannot see.
    if total == 1 && chunk_proper_nouns_covered_for_source(&ctx.ws, raw, ctx.source_language) {
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Info,
            msg: format!(
                "chapter {chapter}: lore curator skipped: all names already indexed - 0 calls"
            ),
        });
    } else if ctx.domain_profile().is_literary() {
        *next_curator = spawn_curator(ctx, chapter, snapshot, raw);
    }
    // Generic profile (U13): the curator is a literary roster feature —
    // never spawned, so no roster file is created or required.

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
        Outcome::NeedsReview
    } else {
        Outcome::Completed
    }
}

/// U18 STYLE policy (OQ5: chapter-sharp with hint): the style stand a
/// chapter runs under is the one frozen into its snapshot at chapter
/// start. Workers translate from `snapshot.style_block()` and every
/// chunk commit hashes that same stand, so a mid-chapter `STYLE.md`
/// edit can never split the chapter into two spellings — it takes
/// effect from the next chapter's snapshot. Rebuild the resume
/// binding from the snapshot block here (the prepare-time binding
/// re-read the file before the pre-sync, so an edit during chapter
/// preparation would otherwise leave verification and commits hashing
/// different stands); on a fingerprint change, re-derive the
/// hash-verified clean set under the snapshot stand. The freeze is
/// recorded on the debug bus every chapter (`record_log`, the
/// established hint channel — no dialog) plus a run-log line when the
/// stand actually changed during preparation.
fn refresh_resume_binding_from_snapshot(
    ctx: &PipelineCtx,
    chapter: u32,
    chunks: &[Chunk],
    snapshot: &ChapterContextSnapshot,
    resume: &mut ChapterResume,
) {
    let binding = ResumeBinding::from_ctx_with_style_block(
        ctx,
        snapshot.style_block(),
        snapshot.source_code(),
    );
    let short = &binding.style_fingerprint[..binding.style_fingerprint.len().min(12)];
    crate::debug::bus::global().record_log(
        "info",
        &format!(
            "chapter {chapter}: style snapshot frozen fp={short} — STYLE.md edits apply from the next chapter"
        ),
    );
    if binding.style_fingerprint == resume.binding.style_fingerprint {
        resume.binding = binding;
        return;
    }
    let sources: Vec<(u32, &str)> = chunks
        .iter()
        .map(|chunk| (chunk.index as u32, chunk.text.as_str()))
        .collect();
    let clean_committed = translation::hash_verified_clean_indices(
        &resume.existing,
        &sources,
        &binding.translator_model,
        &binding.style_fingerprint,
        ctx.target_language,
        &binding.source_code,
        binding.effort,
        &binding.prompt_version,
    );
    resume.skipped = chunks
        .iter()
        .filter(|chunk| clean_committed.contains(&(chunk.index as u32)))
        .count();
    resume.clean_committed = clean_committed;
    resume.binding = binding;
    ctx.tx.send(AppEvent::Log {
        level: LogLevel::Info,
        msg: format!(
            "chapter {chapter}: STYLE.md changed during chapter preparation — the chapter-start snapshot stand applies to the whole chapter (no mid-chapter switch); resume hashes re-derived from it"
        ),
    });
}

/// Process one chapter end to end. Image-only chapters short-circuit (the image
/// markdown is copied straight to `translated/`); prose chapters are chunked and
/// each chunk is translated + reviewed + committed.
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
    bg_presync_covered: bool,
) -> anyhow::Result<Outcome> {
    let Some((raw, chunks, total, mut resume)) = prepare_chapter(ctx, chapter, budget).await?
    else {
        return Ok(Outcome::Completed);
    };

    // Chapter pre-sync (parallel phase 1): seed the chapter's names/terms into
    // GLOSSARY/CHARACTERS before the chunk phase, so workers translate against
    // warm files. Skipped on full resume hits.
    // E2: the scanner part (algorithmic + window) runs in every mode and
    // profile, gated only by the kill switch + stop state inside
    // `run_chapter_presync_inner`; the structured seed and G8 fallback
    // keep their ChapterPreSync + literary gate there.
    if resume.skipped < total && !bg_presync_covered {
        run_chapter_presync(ctx, acc, chapter, &raw, Some(wd)).await;
    } else if bg_presync_covered && resume.skipped < total {
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Info,
            msg: format!(
                "chapter {chapter}: background pre-sync already covered this chapter — foreground pre-sync skipped (0 calls)"
            ),
        });
    }

    // M4: the chapter snapshot is built once here, after the pre-sync sealed
    // the chapter-start glossary/characters. Both the pool and the serial
    // loop below filter this in-memory copy — no per-chunk file reads.
    let snapshot = std::sync::Arc::new(ChapterContextSnapshot::load_with_source_code(
        &ctx.ws,
        ctx.target_language,
        ctx.vol_number(),
        resume.source_code,
    ));
    refresh_resume_binding_from_snapshot(ctx, chapter, &chunks, &snapshot, &mut resume);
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
    if pool_mode
        && let Some(outcome) = run_pool_phase(
            ctx,
            chapter,
            &chunks,
            acc,
            wd,
            &mut resume,
            snapshot.clone(),
            shared_pool,
        )
        .await?
    {
        return Ok(outcome);
    }

    let mut prepared: Option<PreparedLookahead> = None;
    if !pool_mode
        && let Some(outcome) = run_serial_phase(
            ctx,
            chapter,
            &chunks,
            total,
            &resume.clean_committed,
            acc,
            wd,
            lookahead,
            owner,
            &snapshot,
            &mut prepared,
        )
        .await?
    {
        return Ok(outcome);
    }

    if let Some(draft) = prepared.take() {
        discard_prepared_lookahead(ctx, draft, acc, lookahead, "the chapter scope ended").await;
    }

    Ok(finish_chapter(ctx, chapter, &raw, total, &snapshot, acc, wd, next_curator).await)
}

/// Block while paused; return `false` if the run is (or becomes) stopped so the
/// caller aborts. Emits `PipelinePaused`/`PipelineResumed` and flips the active
/// chapter to `Paused` so the UI reflects the held state.
pub(in crate::agents::pipeline) async fn gate(ctx: &PipelineCtx, chapter: u32) -> bool {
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
