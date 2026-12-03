//! Chunk worker: translate+review attempt loop for one chunk (from pipeline.rs; unchanged).

use std::time::Duration;

use super::{Acc, ChunkOutcome, PipelineCtx, ReviewerAttemptRun, bible_for, note_served_tier};
use super::attempt::{build_scoped_reference_ctx, effective_feedback_text, fresh_translator_input, length_reason, refusal_retry_feedback, reviewer_rejected_without_actionable_feedback, run_translator_attempt, target_characters, to_tokens, translator_input, LENGTH_RETRY_FEEDBACK, PARTIAL_STREAM_RETRY_FEEDBACK, REFUSAL_RETRY_FEEDBACK, REPETITION_RETRY_FEEDBACK, STALL_RETRY_FEEDBACK};
use super::lookahead::{LookaheadOwner, LookaheadState, PreparedLookahead, TranslatorAttemptRun, TranslatorEventSink, discard_prepared_lookahead, resolve_prepared_lookahead, spawn_lookahead};
use super::presync::{MAX_CHARACTERS_IN_CTX, characters_for_chunk, run_orchestrator_metadata_turn, sync_lexicon_for_needs_review};
use super::review::{abort_on_rate_limit, assess_draft, combine_review_feedback, commit_chunk_needs_review, emit_attempt_failed_retry, error_is_infra_hold, error_is_rate_limited, hold_for_network, retry_feedback_preserving_reviews};
use super::watchdog::Watchdog;
use crate::agents::audit::{normalize_japanese_punctuation_residue, strip_copied_continuity_for_language};
use crate::agents::chunk::Chunk;
use crate::agents::{continuity, review_gate};
use crate::agents::reviewer::review_chunk;
use crate::workspace::translation;
use crate::llm::Usage;
use crate::model::{AppEvent, ChapterStatus, ChunkState, LogLevel, ReviewVerdict, TranslatorOut};


/// Translate and review one chunk. Approved output is appended deterministically;
/// exhausted attempts commit the best/empty NeedsReview block. Only a Translator
/// that never yields anything can fail the chapter.
#[allow(clippy::too_many_arguments)]
pub(super) async fn process_chunk_with_lookahead(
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
    // Network-hold probes so far this chunk (translator + reviewer + metadata
    // turns share it): the 5s→60s backoff escalates across attempts instead of
    // restarting while the endpoint stays down.
    let mut hold_failures = 0u32;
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
                    // Pure infrastructure faults hold first instead: a stream
                    // that broke after deltas went out cannot replay inside
                    // the transport, so wait here (stop-aware) and retry.
                    if e.is_infra_hold() {
                        hold_failures += 1;
                        if !hold_for_network(
                            ctx,
                            wd,
                            "translator",
                            chapter,
                            chunk.index,
                            hold_failures,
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
                    } else if e.is_rate_limited() {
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
                            // Pure infrastructure faults hold (stop-aware) and
                            // retry the reviewer instead of aborting the run.
                            if e.is_infra_hold() {
                                hold_failures += 1;
                                if !hold_for_network(
                                    ctx,
                                    wd,
                                    "reviewer",
                                    chapter,
                                    chunk.index,
                                    hold_failures,
                                    &e,
                                )
                                .await
                                {
                                    return Ok(ChunkOutcome::Aborted {
                                        reason: format!(
                                            "reviewer ch{chapter} chunk{}: run stopped during network hold",
                                            chunk.index
                                        ),
                                    });
                                }
                            } else if e.is_rate_limited() {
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
                // Infrastructure faults hold (stop-aware) rather than abort;
                // other metadata failures stay best-effort so an approved
                // chunk is never rolled back.
                Err(e) if error_is_infra_hold(&e) => {
                    hold_failures += 1;
                    if !hold_for_network(
                        ctx,
                        wd,
                        "orchestrator",
                        chapter,
                        chunk.index,
                        hold_failures,
                        &e,
                    )
                    .await
                    {
                        return Ok(ChunkOutcome::Aborted {
                            reason: format!(
                                "orchestrator ch{chapter} chunk{}: run stopped during network hold",
                                chunk.index
                            ),
                        });
                    }
                    continue;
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
pub async fn process_chunk(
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
