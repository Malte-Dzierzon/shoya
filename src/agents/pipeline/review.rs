//! Draft assessment, retry feedback and coherence sweep (from pipeline.rs; unchanged).

use std::time::Duration;

use super::attempt::{
    STALL_RETRY_FEEDBACK, build_scoped_reference_ctx,
    reviewer_rejected_without_actionable_feedback, target_glossary_terms,
};
use super::presync::MAX_GLOSSARY_IN_CTX;
use super::repair::german_missing_stem_errors;
use super::snapshot::ChapterContextSnapshot;
use super::telemetry::ChunkSpan;
use super::watchdog::Watchdog;
use super::{Acc, ChunkOutcome, PipelineCtx, ReviewerAttemptRun, emit_usage, note_served_tier};
use crate::agents::audit::audit_character_pronoun_rules;
use crate::agents::chunk::Chunk;
use crate::agents::reviewer::review_chunk;
use crate::agents::{audit, audit_judge, coherence};
use crate::llm::Usage;
use crate::model::{
    AppEvent, ChunkState, ContinuityNote, GlossaryTerm, LogLevel, ReviewerOut, TargetLanguage,
};
use crate::workspace::{Workspace, characters, glossary, translation, volume};

/// What the audit makes of one draft, before anyone acts on it.
///
/// Returned rather than emitted: the caller folds the usage and writes the log
/// line, so this can be asked "what do you make of this translation?" without a
/// run, an accumulator or an event channel behind it.
pub struct DraftAssessment {
    /// Findings that force a retry.
    pub(super) blocking: Vec<String>,
    /// Non-gating signals handed to the Reviewer to verify.
    pub(super) advisory: Vec<String>,
    /// What the judgement cost. Zero when none was asked.
    pub(super) usage: Usage,
    /// One-line summary for the activity log, when a judgement ran.
    pub(super) summary: Option<String>,
}

/// Run the deterministic audit over `translated`, with System One deciding the
/// judgement-shaped checks where it is on.
///
/// The three tiers are all here — mechanical checks, the character pronoun
/// rules, and the semantic candidates that `audit_judge` decides or the
/// hand-tuned predicates settle — because they answer one question together and
/// separating them would only mean a caller reassembling the answer.
#[allow(clippy::too_many_arguments)]
pub(super) async fn assess_draft(
    ctx: &PipelineCtx,
    snapshot: &ChapterContextSnapshot,
    chunk: &Chunk,
    translated: &str,
    previous_translation: &[String],
    audit_characters: &[crate::model::Character],
    pov: Option<&str>,
    wd: &Watchdog,
) -> DraftAssessment {
    let audit_terms = target_glossary_terms(
        snapshot.glossary_terms_for_chunk(&chunk.text, MAX_GLOSSARY_IN_CTX),
        ctx.target_language,
    );
    let mut blocking = audit::audit_translation_mechanical(
        ctx.target_language,
        &chunk.text,
        translated,
        &audit_terms,
    );
    blocking.extend(audit_character_pronoun_rules(
        &chunk.text,
        translated,
        pov,
        audit_characters,
    ));
    // Canonical character surfaces are a hard tier like HardLocked: the
    // roster pins the exact jp_name to one rendering, so a miss blocks and
    // reaches the translator through the existing feedback history
    // (`effective_feedback_text` → `combine_review_feedback`, worker retry).
    blocking.extend(audit::hard_character_name_findings(
        &chunk.text,
        translated,
        audit_characters,
    ));
    // DE stem parity with the parallel guard: the pool path has no
    // Reviewer, yet a missing DE stem already hard-fails there — the
    // same deterministic fact (morphology-aware stem absence) must not
    // pass serially on advisory judgement alone. The stem verdict also
    // supersedes the audit's exact-substring HardLocked/CD-branch
    // complaints, so correctly inflected renderings never false-block.
    // Non-DE Preferred/CD terms stay advisory (below): variation there
    // has no morphology-certain absence signal to reject on.
    if ctx.target_language == TargetLanguage::German {
        blocking.retain(|e| {
            !e.starts_with("hard-locked glossary term")
                && !e.starts_with("context-dependent glossary term")
        });
        blocking.extend(german_missing_stem_errors(
            &chunk.text,
            translated,
            &audit_terms,
        ));
    }

    // The judgement-shaped checks are decided separately: System One when it
    // is on, otherwise the same hand-tuned predicates as before.
    let candidates =
        audit::semantic_candidates(ctx.target_language, translated, previous_translation);
    let judged = match ctx.system_one() {
        Some(s1) => {
            let _wait = wd.external_wait();
            audit_judge::judge(Some(&s1), &chunk.text, translated, &candidates).await
        }
        None => None,
    };
    let (semantic, usage, summary) = match judged {
        Some(out) => {
            wd.ping();
            (out.findings, out.usage, out.summary)
        }
        None => (
            audit::semantic_findings(&candidates, |_, c| c.heuristic),
            Usage::default(),
            None,
        ),
    };
    blocking.extend(
        semantic
            .iter()
            .filter(|f| !f.advisory)
            .map(|f| f.message.clone()),
    );

    // Non-gating signals for the Reviewer to verify. Preferred/
    // ContextDependent term misses join here (never `blocking` outside
    // the DE stem parity above): both policies allow context-sensitive
    // variation, so the deterministic absence is flagged for the
    // Reviewer's judgement instead of forcing a retry — if it rejects,
    // that verdict enters the same feedback history. For German the
    // stem guard above is the hard superset, so the advisory copy would
    // only duplicate it (same suppression as the parallel guard).
    let advisory = audit::advisory_findings_with_references_mechanical(
        ctx.target_language,
        &chunk.text,
        translated,
        audit_characters,
        {
            let mut base =
                audit::advisory_findings_mechanical(ctx.target_language, &chunk.text, translated);
            if ctx.target_language != TargetLanguage::German {
                base.extend(audit::preferred_term_findings(
                    ctx.target_language,
                    &chunk.text,
                    translated,
                    &audit_terms,
                ));
            }
            base.extend(
                semantic
                    .iter()
                    .filter(|f| f.advisory)
                    .map(|f| f.message.clone()),
            );
            base
        },
    );

    DraftAssessment {
        blocking,
        advisory,
        usage,
        summary,
    }
}

const REVIEW_FEEDBACK_HISTORY_LIMIT: usize = 3;

/// Package reviewer rejections as a retry contract. The latest verdict comes
/// first; recent history is capped so long retry loops do not drown the fix.
pub(super) fn combine_review_feedback(past: &[String], latest: &str) -> String {
    let retry_no = past.len() + 2;
    let mut s = format!(
        "รอบถัดไปคือ retry #{retry_no}: คำแปลก่อนหน้าถูก Reviewer ตีกลับ ต้องแก้ทุกข้อด้านล่างก่อนส่ง JSON ใหม่\n\
         ห้ามแก้แบบเดาสุ่มหรือ rewrite จนเกิดข้อผิดพลาดใหม่ ให้แก้จุดที่ถูกตีกลับและรักษาส่วนที่ถูกต้องไว้\n\
         ตรวจ feedback กับ SOURCE_JP/REFERENCE ก่อนแก้: ถ้า feedback ระบุว่าจุดหนึ่งไม่ผิด ถูกแล้ว ใช้ได้ ไม่มีปัญหา หรือพอรับได้ ให้ถือจุดนั้นเป็น non-issue และแก้เฉพาะข้อ actionable ที่เหลือ\n\n\
         [ข้อที่ต้องแก้ล่าสุด]\n{}\n",
        latest.trim()
    );

    if retry_no >= 4 {
        s.push_str(
            "\nคำเตือน: ชังก์นี้ถูกตีกลับหลายรอบแล้ว ก่อนตอบให้ทำ self-check กับ SOURCE_JP ทีละบรรทัด โดยเฉพาะชื่อ สรรพนาม POV ผู้พูด คำศัพท์ และประโยคท้ายชังก์\n",
        );
    }

    if !past.is_empty() {
        s.push_str("\n[ประวัติ feedback ล่าสุด ห้ามทำผิดซ้ำ]\n");
        let start = past.len().saturating_sub(REVIEW_FEEDBACK_HISTORY_LIMIT);
        for (idx, fb) in past.iter().enumerate().skip(start) {
            s.push_str(&format!("[รอบที่ {}]\n{}\n\n", idx + 1, fb.trim()));
        }
    }
    s
}

pub(super) fn retry_feedback_preserving_reviews(
    past_reviews: &[String],
    retry_reason: &str,
) -> String {
    let reason = retry_reason.trim();
    if past_reviews.is_empty() {
        return reason.to_string();
    }

    let mut s = format!(
        "รอบถัดไปต้องแก้ปัญหารอบล่าสุดและยังต้องทำตาม Reviewer feedback ที่ค้างอยู่ก่อนส่ง JSON ใหม่\n\n\
         [ปัญหารอบล่าสุด]\n{reason}\n\n\
         [Reviewer feedback ที่ยังต้องแก้ ห้ามทำผิดซ้ำ]\n\
         ตรวจ feedback กับ SOURCE_JP/REFERENCE ก่อนแก้: ส่วนที่บอกว่าไม่ผิด ถูกแล้ว ใช้ได้ ไม่มีปัญหา หรือพอรับได้ เป็น non-issue ไม่ต้องเปลี่ยนตามจุดนั้น\n"
    );
    let start = past_reviews
        .len()
        .saturating_sub(REVIEW_FEEDBACK_HISTORY_LIMIT);
    for (idx, fb) in past_reviews.iter().enumerate().skip(start) {
        s.push_str(&format!("[รอบที่ {}]\n{}\n\n", idx + 1, fb.trim()));
    }
    s
}

/// Emit the per-attempt "rejected, will retry" event pair the UI renders when an
/// attempt fails — either a reviewer rejection or a transient hard error — and at
/// least one more attempt remains.
pub(super) fn emit_attempt_failed_retry(
    ctx: &PipelineCtx,
    chapter: u32,
    chunk: &Chunk,
    attempt: u32,
    max: u32,
    feedback: &str,
) {
    ctx.tx.send(AppEvent::ChunkStateChanged {
        chapter,
        chunk: chunk.index,
        state: ChunkState::Rejected,
    });
    ctx.tx.send(AppEvent::ChunkRetry {
        chapter,
        chunk: chunk.index,
        attempt,
        max,
        feedback: feedback.to_string(),
    });
}

/// Abort the run when an agent exhausted its rate-limit retry budget. Translator
/// and Reviewer paths call this *before* writing; Orchestrator may have already
/// committed the approved chunk and only stops further work.
pub(super) fn abort_on_rate_limit(
    ctx: &PipelineCtx,
    chapter: u32,
    chunk: &Chunk,
    agent: &str,
    err: &impl std::fmt::Display,
) -> ChunkOutcome {
    let reason = format!(
        "{agent} rate limited on chapter {chapter} chunk {} after retries — aborting run: {err}",
        chunk.index + 1
    );
    ctx.tx.send(AppEvent::Log {
        level: LogLevel::Error,
        msg: reason.clone(),
    });
    ChunkOutcome::Aborted { reason }
}

pub(super) fn error_is_rate_limited(err: &anyhow::Error) -> bool {
    err.chain().any(|cause| {
        cause
            .downcast_ref::<crate::llm::client::LlmError>()
            .is_some_and(crate::llm::client::LlmError::is_rate_limited)
            || cause.to_string().contains("rate limited")
    })
}

/// True when any error in the chain is a pure infrastructure/network fault
/// (DNS, timeout, reset/refused, HTTP 408/429/502/503/504/529): the endpoint
/// is down, not the request. Callers hold instead of failing or aborting.
/// Matches on [`LlmError`](crate::llm::client::LlmError) only — string
/// matching would misclassify provider prose that merely mentions a reset.
pub(super) fn error_is_infra_hold(err: &anyhow::Error) -> bool {
    err.chain().any(|cause| {
        cause
            .downcast_ref::<crate::llm::client::LlmError>()
            .is_some_and(crate::llm::client::LlmError::is_infra_hold)
    })
}

/// Server's `Retry-After` hint (seconds) behind an `anyhow` error chain, if any
/// link is a rate-limit fault that carries one. Lets the network-hold honor
/// the requested window instead of the blind backoff floor.
pub(super) fn anyhow_retry_after_secs(err: &anyhow::Error) -> Option<u64> {
    err.chain().find_map(|cause| {
        cause
            .downcast_ref::<crate::llm::client::LlmError>()
            .and_then(crate::llm::client::LlmError::retry_after_secs)
    })
}

/// One network-hold step for a pure infrastructure fault: log a warning and
/// wait with the shared 5s→60s backoff (raised by the server's `Retry-After`
/// hint when the caller extracted one) instead of burning a chunk attempt or
/// aborting the run. The wait is sliced so a stop request lands promptly and
/// the stall watchdog sees progress. Returns `false` when the run was stopped
/// while waiting — the caller must stop the chunk/run then, not retry.
///
/// Stop-awareness is the cancellation contract: holds never outlive a Stop,
/// and committed chunks are append-only so a stop mid-hold loses nothing.
#[allow(clippy::too_many_arguments)]
pub(super) async fn hold_for_network(
    ctx: &PipelineCtx,
    wd: &Watchdog,
    agent: &str,
    chapter: u32,
    chunk_idx: usize,
    failures: u32,
    retry_after: Option<u64>,
    err: &impl std::fmt::Display,
) -> bool {
    // Already stopped: skip the wait entirely so shutdown stays prompt.
    if ctx.ctl.is_stopped() {
        return false;
    }
    let wait = crate::llm::client::network_hold_backoff(failures, retry_after);
    ctx.tx.send(AppEvent::Log {
        level: LogLevel::Warn,
        msg: format!(
            "{agent} ch{chapter} chunk{chunk_idx}: endpoint unreachable ({err}) — network hold, probing again in {}s",
            wait.as_secs()
        ),
    });
    let mut waited = Duration::ZERO;
    while waited < wait {
        let step = (wait - waited).min(Duration::from_secs(1));
        tokio::time::sleep(step).await;
        waited += step;
        wd.ping();
        if ctx.ctl.is_stopped() {
            return false;
        }
    }
    !ctx.ctl.is_stopped()
}

/// Commit a chunk's best-available translation flagged for manual review, emitting
/// the same event sequence whether we got here by exhausting review rejections or
/// by hitting a transient Translator/Reviewer error we couldn't recover from. The
/// `[REVIEW NEEDED]` banner lets a human find and fix this one spot later; the
/// Orchestrator metadata turn is deliberately SKIPPED so an unreviewed translation
/// can't pollute the glossary/character roster.
///
/// M10 partial-stream policy: callers pass the best text they have — salvaged
/// partial output when the stream died mid-chunk, `""` when nothing usable
/// arrived. Either way the chunk is flagged (`ChunkNeedsReview.salvaged` tells
/// which), never silently dropped, and the commit itself is append-only so a
/// stop/kill loses no previously committed chunk.
pub(super) async fn commit_chunk_needs_review(
    ctx: &PipelineCtx,
    chapter: u32,
    chunk: &Chunk,
    translated: &str,
    attempts: u32,
    reason: String,
) -> anyhow::Result<ChunkOutcome> {
    let bytes = translation::append_chunk_needs_review(
        &ctx.ws,
        chapter,
        chunk.index as u32,
        translated,
        attempts,
        ctx.target_language,
    )
    .await
    .map_err(|e| anyhow::anyhow!("append needs-review chunk {} failed: {e}", chunk.index))?;

    // The banner in the chapter file stays reason-free; the detail goes to the
    // sidecar (QA/Reader) and the Activity Log (ChunkNeedsReview below).
    if let Err(e) = translation::write_review_reason(&ctx.ws, chapter, chunk.index as u32, &reason)
    {
        ctx.tx.send(crate::model::AppEvent::Log {
            level: crate::model::LogLevel::Warn,
            msg: format!("review-reason sidecar write failed: {e}"),
        });
    }

    ctx.tx.send(AppEvent::ChunkStateChanged {
        chapter,
        chunk: chunk.index,
        state: ChunkState::NeedsReview,
    });
    // Count it as committed (it IS on disk) so the chapter's chunk progress reads
    // as fully written.
    ctx.tx.send(AppEvent::ChunkCommitted {
        chapter,
        chunk: chunk.index,
        bytes_written: bytes,
    });
    ctx.tx.send(AppEvent::ChunkNeedsReview {
        chapter,
        chunk: chunk.index,
        attempts,
        reason,
        salvaged: !translated.trim().is_empty(),
    });

    Ok(ChunkOutcome::NeedsReview)
}

/// Run the whole-chapter coherence sweep over the assembled Thai and persist any
/// warning/conflict findings as continuity notes (surfaced in the QA inbox).
/// Best-effort: a failed sweep logs and returns without affecting the outcome. A
/// keep-alive pings the watchdog so this non-streaming call can't read as a stall.
pub(super) async fn run_coherence_sweep(
    ctx: &PipelineCtx,
    snapshot: &ChapterContextSnapshot,
    chapter: u32,
    raw: &str,
    acc: &mut Acc,
    wd: &Watchdog,
) {
    let assembled = translation::read_translated(&ctx.ws, chapter).await;
    let translated = strip_translation_markers(&assembled);
    if translated.trim().is_empty() {
        return;
    }
    // Scope the reference bundle to the whole chapter source so every character and
    // term the chapter uses is available to the auditor.
    let (reference_ctx, scope_usage) = build_scoped_reference_ctx(
        snapshot,
        raw,
        None,
        ctx.target_language,
        ctx.system_one().as_ref(),
        Some(&ctx.tx),
    )
    .await;
    acc.fold(&scope_usage);

    let coherence_client = match ctx.client_for(&ctx.models.reviewer) {
        Ok(c) => c,
        Err(e) => {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!("coherence sweep skipped: {e}"),
            });
            return;
        }
    };
    wd.ping();
    let result = {
        let fut = coherence::coherence_sweep(
            coherence_client.as_ref(),
            &ctx.models.reviewer,
            &translated,
            &reference_ctx,
            ctx.target_language,
        );
        tokio::pin!(fut);
        loop {
            tokio::select! {
                biased;
                r = &mut fut => break r,
                _ = tokio::time::sleep(Duration::from_millis(500)) => wd.ping(),
            }
        }
    };
    wd.ping();

    let (out, usage, truncated) = match result {
        Ok(v) => v,
        Err(e) => {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!("coherence sweep failed for chapter {chapter}: {e}"),
            });
            return;
        }
    };
    acc.fold(&usage);
    note_served_tier(ctx, acc, &ctx.models.reviewer, &usage);
    emit_usage(ctx, acc);
    if truncated {
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Info,
            msg: format!(
                "coherence sweep for chapter {chapter} examined the first {} chars (chapter exceeds the cap)",
                coherence::MAX_CHAPTER_CHARS
            ),
        });
    }

    let mut recorded = 0usize;
    for issue in &out.issues {
        // info-level notes are intentionally not persisted (the QA inbox skips them);
        // surface only actionable drift.
        let severity = issue.severity.trim().to_lowercase();
        if severity != "warning" && severity != "conflict" {
            continue;
        }
        let note_text = issue.note.trim();
        if note_text.is_empty() {
            continue;
        }
        let _ = volume::add_note(
            &ctx.ws,
            ContinuityNote {
                chapter: Some(chapter),
                severity: severity.clone(),
                kind: Some("coherence".to_string()),
                note: note_text.to_string(),
            },
        );
        ctx.tx.send(AppEvent::ContinuityFlag {
            chapter,
            severity: severity.clone(),
            kind: "coherence".to_string(),
            note: note_text.to_string(),
        });
        recorded += 1;

        // Pin a named drift only when one correct form is clear.
        if let Some(msg) = reconcile_coherence_issue(&ctx.ws, issue) {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Info,
                msg: format!("coherence sweep: chapter {chapter} {msg}"),
            });
        }
    }
    if recorded > 0 {
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Warn,
            msg: format!(
                "coherence sweep: chapter {chapter} flagged {recorded} cross-chunk issue(s) for review"
            ),
        });
    }
}

/// Pin a named drift without creating characters or overwriting protected terms.
/// Returns a short log message when a roster entry changed.
pub fn reconcile_coherence_issue(
    ws: &Workspace,
    issue: &coherence::CoherenceIssue,
) -> Option<String> {
    let sev = issue.severity.trim().to_lowercase();
    if sev != "warning" && sev != "conflict" {
        return None;
    }
    let jp = issue.resolve_jp.trim();
    let translated = issue.resolve_canonical_translation.trim();
    if jp.is_empty() || translated.is_empty() {
        return None;
    }
    match issue.resolve_kind.trim() {
        "term" => {
            let term = GlossaryTerm {
                jp_term: jp.to_string(),
                translated_term: translated.to_string(),
                romaji: None,
                category: None,
                gloss: Some("canonical rendering pinned by the coherence sweep".to_string()),
                policy: Some(crate::model::TermPolicy::Preferred),
                forbidden_translations: Vec::new(),
                context_rule: None,
                protected: None,
                do_not_translate: None,
                first_seen_chapter: None,
                ..Default::default()
            };
            match glossary::upsert_from_orchestrator(ws, term) {
                Ok(glossary::GlossaryUpsertOutcome::Protected { .. }) | Err(_) => None,
                Ok(_) => Some(format!("pinned term {jp} → {translated} (preferred)")),
            }
        }
        "character" => {
            let existing = characters::get(ws, Some(jp), None)
                .into_iter()
                .find(|c| character_matches_surface(c, jp))?;
            if existing.translated_name.trim() == translated {
                return None;
            }
            Some(format!(
                "kept character {jp} → {} unchanged; suggested {translated} left as a note",
                existing.translated_name.trim()
            ))
        }
        _ => None,
    }
}

/// JP name or alias match.
pub(super) fn character_matches_surface(c: &crate::model::Character, jp: &str) -> bool {
    let jp = jp.trim();
    c.jp_name.trim() == jp || c.aliases.iter().any(|a| a.trim() == jp)
}

/// Strip shoya bookkeeping (chunk-index comments, the review-needed marker/banner)
/// from an assembled translated file so the coherence auditor sees only prose.
pub fn strip_translation_markers(text: &str) -> String {
    translation::export_prose(text)
}

/// How the reviewer loop exits: a verdict, a full-chunk retry (reviewer
/// stall), or a finished outcome the caller returns as-is.
pub(super) enum ReviewerLoopOutcome {
    Verdict(ReviewerOut, Usage),
    RetryChunk {
        feedback: &'static str,
        cause: &'static str,
    },
    Done(ChunkOutcome),
}

/// The serial reviewer attempt loop: missing verdicts retry in place; a
/// stall retries the whole chunk; terminal faults commit needs-review.
#[allow(clippy::too_many_arguments)]
pub(super) async fn run_reviewer_attempts(
    ctx: &PipelineCtx,
    snapshot: &ChapterContextSnapshot,
    span: &mut ChunkSpan,
    wd: &Watchdog,
    chapter: u32,
    chunk: &Chunk,
    attempt: u32,
    max: u32,
    translated: &str,
    audit_findings: &[String],
    advisory: &[String],
    reference_ctx: &str,
    previous_translation: &[String],
    style_md: &str,
    hold_failures: &mut u32,
) -> anyhow::Result<ReviewerLoopOutcome> {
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
            let bible_md = snapshot.volume_bible().to_string();
            let review = review_chunk(
                reviewer_client.as_ref(),
                &ctx.models.reviewer,
                ctx.target_language,
                ctx.source_language,
                style_md,
                &bible_md,
                &chunk.text,
                translated,
                reference_ctx,
                audit_findings,
                advisory,
                previous_translation,
                review_attempt,
                Some(
                    crate::debug::bus::DebugScope::new("reviewer")
                        .with_chapter(chapter)
                        .with_chunk(chunk.index, attempt),
                ),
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
                if reviewer_rejected_without_actionable_feedback(&r.0, audit_findings) {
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
                    return Ok(ReviewerLoopOutcome::Done(
                        commit_chunk_needs_review(
                            ctx,
                            chapter,
                            chunk,
                            translated,
                            attempt,
                            format!(
                                "reviewer rejected without feedback after {review_attempt} attempts; committed without review"
                            ),
                        )
                        .await?,
                    ));
                }
                return Ok(ReviewerLoopOutcome::Verdict(r.0, r.1));
            }
            ReviewerAttemptRun::Stalled(reason) => {
                span.add_stall();
                ctx.tx.send(AppEvent::Log {
                    level: LogLevel::Warn,
                    msg: format!(
                        "chapter {chapter} chunk {} reviewer stalled ({}) — retrying chunk only ({attempt}/{max})",
                        chunk.index + 1,
                        reason.describe()
                    ),
                });
                if attempt < max {
                    return Ok(ReviewerLoopOutcome::RetryChunk {
                        feedback: STALL_RETRY_FEEDBACK,
                        cause: "reviewer_stall",
                    });
                }
                return Ok(ReviewerLoopOutcome::Done(
                    commit_chunk_needs_review(
                        ctx,
                        chapter,
                        chunk,
                        translated,
                        attempt,
                        format!(
                            "reviewer stalled on chunk {} after {max} attempts; committed without review",
                            chunk.index + 1
                        ),
                    )
                    .await?,
                ));
            }
            ReviewerAttemptRun::Finished(Err(e)) => {
                // M1: reviewer-side pressure counts (no retry cause:
                // the reviewer loop records its own below).
                if e.is_rate_limited() {
                    span.add_429();
                } else if matches!(e.api_status(), Some(s) if (500..600).contains(&s)) {
                    span.add_5xx();
                }
                ctx.tx.send(AppEvent::Error {
                    context: format!("reviewer ch{chapter} chunk{}", chunk.index),
                    msg: e.to_string(),
                });
                // Pure infrastructure faults hold (stop-aware) and
                // retry the reviewer instead of aborting the run.
                if e.is_infra_hold() {
                    *hold_failures += 1;
                    if !hold_for_network(
                        ctx,
                        wd,
                        "reviewer",
                        chapter,
                        chunk.index,
                        *hold_failures,
                        e.retry_after_secs(),
                        &e,
                    )
                    .await
                    {
                        return Ok(ReviewerLoopOutcome::Done(ChunkOutcome::Aborted {
                            reason: format!(
                                "reviewer ch{chapter} chunk{}: run stopped during network hold",
                                chunk.index
                            ),
                        }));
                    }
                } else if e.is_rate_limited() {
                    return Ok(ReviewerLoopOutcome::Done(abort_on_rate_limit(
                        ctx, chapter, chunk, "reviewer", &e,
                    )));
                }
                if review_attempt < max {
                    ctx.tx.send(AppEvent::ChunkRetry {
                        chapter,
                        chunk: chunk.index,
                        attempt: review_attempt,
                        max,
                        feedback: format!("reviewer returned no verdict, retrying reviewer: {e}"),
                    });
                    review_attempt += 1;
                    span.add_retry_cause("reviewer_retry");
                    continue;
                }
                return Ok(ReviewerLoopOutcome::Done(
                    commit_chunk_needs_review(
                        ctx,
                        chapter,
                        chunk,
                        translated,
                        attempt,
                        format!(
                            "reviewer returned no verdict after {review_attempt} attempts; committed without review: {e}"
                        ),
                    )
                    .await?,
                ));
            }
        }
    }
}
