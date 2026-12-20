//! Chunk worker: translate+review attempt loop for one chunk (from pipeline.rs; unchanged).

use std::time::Instant;

use super::attempt::{
    AttemptState, REPETITION_RETRY_FEEDBACK, STALL_RETRY_FEEDBACK, TranslatorFail,
    build_scoped_reference_ctx, classify_translator_fail, effective_feedback_text, length_reason,
    refusal_retry_feedback, run_translator_attempt, state_after_assessment,
    state_after_translator_fail, target_characters, to_tokens, translator_input,
};
use super::commit::{ApprovedCommitOutcome, commit_approved_chunk};
use super::lookahead::{
    LookaheadOwner, LookaheadState, PreparedLookahead, TranslatorAttemptRun, TranslatorEventSink,
    resolve_prepared_lookahead,
};
use super::pool::note_translator_error;
use super::prescreen::prescreen_review;
use super::presync::{MAX_CHARACTERS_IN_CTX, sync_lexicon_for_needs_review};
use super::review::{
    ReviewerLoopOutcome, abort_on_rate_limit, assess_draft, combine_review_feedback,
    commit_chunk_needs_review, commit_chunk_needs_review_with_kind, emit_attempt_failed_retry,
    hold_for_network, retry_feedback_preserving_reviews, run_reviewer_attempts,
};
use super::snapshot::ChapterContextSnapshot;
use super::telemetry::ChunkSpan;
use super::watchdog::Watchdog;
use super::{Acc, ChunkOutcome, PipelineCtx, note_served_tier};
use crate::agents::audit::{
    FindingKind, normalize_japanese_punctuation_residue, strip_copied_continuity_for_language,
};
use crate::agents::chunk::Chunk;
use crate::agents::continuity;
use crate::llm::Usage;
use crate::model::{
    AppEvent, ChapterStatus, ChunkState, LogLevel, ReviewVerdict, TranslatorOut, profile_for,
};

/// Translate and review one chunk. Approved output is appended deterministically;
/// exhausted attempts commit the best/empty NeedsReview block. Only a Translator
/// that never yields anything can fail the chapter.
///
/// M1 wrapper: same signature as before (callers + tests untouched). The span
/// emits exactly one JSONL record on drop, so every return path is covered.
#[allow(clippy::too_many_arguments)]
pub(super) async fn process_chunk_with_lookahead(
    ctx: &PipelineCtx,
    snapshot: &ChapterContextSnapshot,
    chapter: u32,
    chunk: &Chunk,
    acc: &mut Acc,
    wd: &Watchdog,
    pov: &mut Option<String>,
    prev_chunk_text: Option<&str>,
    prepared: Option<PreparedLookahead>,
    next_chunk: Option<&Chunk>,
    // Text of the chunk after `next_chunk` (serial loop only), so the
    // lookahead draft for `next_chunk` carries the exact same
    // next-head window it will see when it becomes current.
    next_next_text: Option<&str>,
    lookahead: &mut LookaheadState,
    next_prepared: &mut Option<PreparedLookahead>,
    owner: &LookaheadOwner,
) -> anyhow::Result<ChunkOutcome> {
    let mut span = ChunkSpan::new(chapter, chunk.index, wd.telemetry());
    // M8: attribute M1 usage to the translator model (see pool.rs note).
    span.set_model(ctx.models.translator.model.as_str());
    span.set_scene_start(chunk.start);
    let out = process_chunk_with_lookahead_inner(
        ctx,
        snapshot,
        chapter,
        chunk,
        acc,
        wd,
        pov,
        prev_chunk_text,
        prepared,
        next_chunk,
        next_next_text,
        lookahead,
        next_prepared,
        owner,
        &mut span,
    )
    .await;
    span.set_outcome(match &out {
        Ok(ChunkOutcome::Committed) => "committed",
        Ok(ChunkOutcome::NeedsReview) => "needs_review",
        Ok(ChunkOutcome::Aborted { .. }) => "aborted",
        Err(_) => "error",
    });
    out
}

/// Inner serial worker: the attempt loop. Phase timings and usage flow into
/// `span`; the wrapper above derives the outcome from the returned verdict.
#[allow(clippy::too_many_arguments)]
async fn process_chunk_with_lookahead_inner(
    ctx: &PipelineCtx,
    snapshot: &ChapterContextSnapshot,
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
    span: &mut ChunkSpan,
) -> anyhow::Result<ChunkOutcome> {
    // Each step below counts as progress for the stall arm of the watchdog.
    wd.ping();
    ctx.tx.send(AppEvent::ChunkStateChanged {
        chapter,
        chunk: chunk.index,
        state: ChunkState::Queued,
    });

    // Context and continuity are stable across this chunk's attempts.
    let reference_ctx = build_scoped_reference_ctx(
        snapshot,
        &chunk.text,
        prev_chunk_text,
        ctx.target_language,
        Some(&ctx.tx),
    );
    let audit_characters = target_characters(
        snapshot.characters_for_chunk(&chunk.text, prev_chunk_text, MAX_CHARACTERS_IN_CTX),
        ctx.target_language,
    );
    let previous_translation =
        continuity::last_translated_sentences(&ctx.ws, chapter, ctx.cfg.continuity_sentences).await;

    let max = ctx.cfg.max_attempts.max(1);
    let mut feedback: Option<String> = None;
    // Network-hold probes so far this chunk (translator + reviewer + metadata
    // turns share it): the 5s→60s backoff escalates across attempts instead of
    // restarting while the endpoint stays down.
    let mut hold_failures = 0u32;
    // Keep the best non-refusal Thai so later hard errors can still yield NeedsReview.
    let mut candidate: Option<String> = None;
    // Every reviewer rejection so far, so retry 2+ sees the whole critique history
    // and stops repeating mistakes it was already told to fix.
    let mut past_reviews: Vec<String> = Vec::new();
    // M5 selective review: translator repetition/stall signals force a full
    // LLM review even when the final draft looks clean.
    let mut saw_repetition_or_stall = false;

    'attempts: for attempt in 1..=max {
        // Cooperative stop between attempts: an in-flight stream runs to
        // completion (so partial output is salvaged-or-flagged below, never
        // dropped), and the next attempt bails here without touching chunks
        // already committed to disk.
        if ctx.ctl.is_stopped() {
            return Ok(ChunkOutcome::Aborted {
                reason: format!(
                    "translator ch{chapter} chunk{}: run stopped before attempt {attempt}",
                    chunk.index
                ),
            });
        }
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

        let profile = profile_for(&ctx.source_language.resolve_for_text(&chunk.text));
        let window = crate::agents::continuity::source_window_at_with_profile(
            prev_chunk_text,
            next_chunk.map(|next| next.text.as_str()),
            chunk.start.is_break(),
            &profile,
        );
        let canonical = translator_input(
            ctx,
            snapshot,
            &reference_ctx,
            &previous_translation,
            pov.as_deref(),
            &window,
            &chunk.text,
            feedback.as_deref(),
            attempt,
        );
        span.set_cache_tags(&canonical);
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
                // M1: live translator call wall + time-to-first-delta.
                let t0 = Instant::now();
                let tm = ctx.translation_memory();
                let res = run_translator_attempt(
                    translator_client.as_ref(),
                    &canonical,
                    tm.as_deref(),
                    wd,
                    &ctx.ctl,
                    TranslatorEventSink::Live {
                        tx: ctx.tx.clone(),
                        chapter,
                        chunk: chunk.index,
                        attempt,
                    },
                    Some(
                        crate::debug::bus::DebugScope::new("translator")
                            .with_chapter(chapter)
                            .with_chunk(chunk.index, attempt),
                    ),
                )
                .await;
                span.add_attempt(
                    t0.elapsed().as_millis() as u64,
                    wd.first_feed()
                        .map(|t| t.saturating_duration_since(t0).as_millis() as u64),
                );
                res
            }
        };

        let (mut out, t_usage, streamed_preview): (TranslatorOut, Usage, bool) = match translate_res
        {
            TranslatorAttemptRun::Finished(res) => match *res {
                Ok(o) => o,
                Err(e) => {
                    // M1: counts always; causes only on paths that retry below.
                    // M10 partial-stream policy: a stream that died mid-chunk is
                    // never silently dropped. Retries get pointed feedback to
                    // retranslate from scratch; the final attempt salvages the
                    // partial text (continuity-echo stripped) and commits it
                    // flagged for human review — empty when nothing arrived.
                    note_translator_error(span, &e, false);
                    let partial = e.partial_translated_text().trim().to_string();
                    let length_trunc = e.is_length_truncation();
                    let policy_block = e.is_content_policy_block();
                    ctx.tx.send(AppEvent::Error {
                        context: format!("translator ch{chapter} chunk{}", chunk.index),
                        msg: e.to_string(),
                    });
                    // Transport already retried rate limits up to its budget; do not
                    // salvage or burn review attempts — abort without writing.
                    // Pure infrastructure faults hold first instead: a stream
                    // that broke after deltas went out cannot replay inside
                    // the transport, so wait here (stop-aware) and retry the
                    // classified decision after the hold.
                    let fail = classify_translator_fail(&e, !partial.is_empty(), attempt, max);
                    let fail = match fail {
                        TranslatorFail::RateLimited => {
                            return Ok(abort_on_rate_limit(ctx, chapter, chunk, "translator", &e));
                        }
                        TranslatorFail::InfraHold { then } => {
                            hold_failures += 1;
                            if !hold_for_network(
                                ctx,
                                wd,
                                "translator",
                                chapter,
                                chunk.index,
                                hold_failures,
                                e.retry_after_secs(),
                                &e,
                            )
                            .await
                            {
                                return Ok(ChunkOutcome::Aborted {
                                    reason: format!(
                                        "translator ch{chapter} chunk{}: run stopped during network hold",
                                        chunk.index
                                    ),
                                });
                            }
                            *then
                        }
                        other => other,
                    };
                    match state_after_translator_fail(&fail) {
                        AttemptState::Retry {
                            feedback: fb,
                            cause,
                            store_feedback,
                        } => {
                            emit_attempt_failed_retry(ctx, chapter, chunk, attempt, max, &fb);
                            if store_feedback {
                                feedback = Some(retry_feedback_preserving_reviews(
                                    &past_reviews,
                                    &fb,
                                    ctx.target_language,
                                ));
                            }
                            span.add_retry_cause(cause);
                            continue;
                        }
                        AttemptState::NeedsReview { salvaged: true } => {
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
                        AttemptState::NeedsReview { salvaged: false } => match candidate {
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
                                    format!(
                                        "translator produced no output after {max} attempts: {e}"
                                    )
                                };
                                return commit_chunk_needs_review(
                                    ctx, chapter, chunk, "", attempt, reason,
                                )
                                .await;
                            }
                        },
                        AttemptState::Aborted | AttemptState::Draft => {
                            return Ok(ChunkOutcome::Aborted {
                                reason: format!(
                                    "translator ch{chapter} chunk{}: unhandled translator failure",
                                    chunk.index
                                ),
                            });
                        }
                    }
                }
            },
            TranslatorAttemptRun::Repeated(completed) => {
                saw_repetition_or_stall = true;
                span.add_stall();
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
                        ctx.target_language,
                    ));
                    span.add_retry_cause("repetition");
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
                saw_repetition_or_stall = true;
                span.add_stall();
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
                        ctx.target_language,
                    ));
                    span.add_retry_cause("stall");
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
        span.add_usage(&t_usage);
        note_served_tier(ctx, acc, &ctx.models.translator, &t_usage);
        ctx.tx.send(AppEvent::TranslatorReturned {
            chapter,
            chunk: chunk.index,
            attempt,
            thought_process: std::mem::take(&mut out.thought_process),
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
                feedback = Some(retry_feedback_preserving_reviews(
                    &past_reviews,
                    fb,
                    ctx.target_language,
                ));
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

        // M1: guard phase wall (mechanical audit).
        let g0 = Instant::now();
        let assessment = assess_draft(
            ctx,
            snapshot,
            chunk,
            &translated,
            &previous_translation,
            &audit_characters,
            pov.as_deref(),
        );
        span.add_guard_ms(g0.elapsed().as_millis() as u64);
        span.add_finding_counts(assessment.finding_counts);
        crate::debug::bus::global().record_guard(
            chapter,
            chunk.index,
            attempt,
            &assessment.blocking,
            &assessment.advisory,
        );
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
        let prescreened = prescreen_review(
            ctx,
            snapshot,
            span,
            chapter,
            chunk,
            &translated,
            &audit_findings,
            &advisory,
            saw_repetition_or_stall,
        );

        let (review, r_usage) = match prescreened {
            Some(review) => (review, Usage::default()),
            None => match run_reviewer_attempts(
                ctx,
                snapshot,
                span,
                wd,
                chapter,
                chunk,
                attempt,
                max,
                &translated,
                &audit_findings,
                &advisory,
                &reference_ctx,
                &previous_translation,
                &canonical.style_md,
                &mut hold_failures,
            )
            .await?
            {
                ReviewerLoopOutcome::Verdict(review, usage) => (review, usage),
                ReviewerLoopOutcome::RetryChunk {
                    feedback: fb,
                    cause,
                } => {
                    emit_attempt_failed_retry(ctx, chapter, chunk, attempt, max, fb);
                    feedback = Some(retry_feedback_preserving_reviews(
                        &past_reviews,
                        fb,
                        ctx.target_language,
                    ));
                    span.add_retry_cause(cause);
                    continue 'attempts;
                }
                ReviewerLoopOutcome::Done(outcome) => return Ok(outcome),
            },
        };
        wd.ping();
        acc.fold(&r_usage);
        span.add_usage(&r_usage);
        note_served_tier(ctx, acc, &ctx.models.reviewer, &r_usage);
        ctx.tx.send(AppEvent::UsageUpdate {
            run: acc.run,
            chapter: acc.chapter,
        });

        let approved = review.approved() && audit_findings.is_empty();
        // M1: the serial path is where an LLM verdict exists.
        span.set_review(Some(
            if approved { "approve" } else { "reject" }.to_string(),
        ));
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

        // Assessment transition (shared AttemptState machine): approved is
        // Draft, a rejection retries with reviewer feedback while attempts
        // remain and lands as NeedsReview when the budget is spent.
        match state_after_assessment(approved, attempt < max) {
            AttemptState::Draft => {
                match commit_approved_chunk(
                    ctx,
                    acc,
                    snapshot,
                    wd,
                    chapter,
                    chunk,
                    &translated,
                    &out,
                    pov.as_deref(),
                    next_chunk,
                    next_next_text,
                    lookahead,
                    next_prepared,
                    owner,
                    &mut hold_failures,
                )
                .await?
                {
                    ApprovedCommitOutcome::Committed => return Ok(ChunkOutcome::Committed),
                    ApprovedCommitOutcome::RetryAttempt => continue 'attempts,
                    ApprovedCommitOutcome::Aborted(outcome) => return Ok(outcome),
                }
            }
            AttemptState::Retry { .. } => {
                emit_attempt_failed_retry(ctx, chapter, chunk, attempt, max, &fb_text);
                feedback = Some(combine_review_feedback(
                    &past_reviews,
                    &fb_text,
                    ctx.target_language,
                ));
                past_reviews.push(fb_text);
            }
            AttemptState::NeedsReview { .. } => {
                let reason = if fb_text.is_empty() {
                    "reviewer rejected after max attempts".to_string()
                } else {
                    fb_text
                };
                // Register-hint rejections still carry translator discoveries:
                // persist them instead of dropping the chunk's new names.
                sync_lexicon_for_needs_review(ctx, acc, chapter, &out, &chunk.text, &translated)
                    .await;
                let kind = if review.approved() {
                    FindingKind::Mechanical
                } else {
                    FindingKind::LlmSemantic
                };
                return commit_chunk_needs_review_with_kind(
                    ctx,
                    chapter,
                    chunk,
                    &translated,
                    max,
                    reason,
                    kind,
                )
                .await;
            }
            AttemptState::Aborted => {
                anyhow::bail!(
                    "chunk {} reached an unhandled assessment state",
                    chunk.index
                );
            }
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
pub async fn process_chunk(
    ctx: &PipelineCtx,
    snapshot: &ChapterContextSnapshot,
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
        snapshot,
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
