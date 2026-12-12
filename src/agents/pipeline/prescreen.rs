//! System One gate verdict and M5 selective-review bypass for one draft.

use super::PipelineCtx;
use super::attempt::target_glossary_terms;
use super::presync::MAX_GLOSSARY_IN_CTX;
use super::risk::assess_review_risk;
use super::snapshot::ChapterContextSnapshot;
use super::telemetry::ChunkSpan;
use super::watchdog::Watchdog;
use crate::agents::chunk::Chunk;
use crate::agents::review_gate;
use crate::llm::Usage;
use crate::model::{AppEvent, LogLevel, ReviewVerdict, ReviewerOut};
/// System One gate verdict and M5 selective-review bypass for one draft.
/// Returns the prescreened verdict when one exists, plus the gate's usage
/// (the caller folds both). `None` means the reviewer loop runs.
#[allow(clippy::too_many_arguments)]
pub(super) async fn prescreen_review(
    ctx: &PipelineCtx,
    snapshot: &ChapterContextSnapshot,
    span: &mut ChunkSpan,
    wd: &Watchdog,
    chapter: u32,
    chunk: &Chunk,
    attempt: u32,
    translated: &str,
    reference_ctx: &str,
    previous_translation: &[String],
    audit_findings: &[String],
    advisory: &[String],
    saw_repetition_or_stall: bool,
) -> (Option<ReviewerOut>, Usage) {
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
                translated,
                reference_ctx,
                previous_translation,
                audit_findings,
            )
            .await
        }
        None => None,
    };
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
    // M5 selective review: a clean low-risk draft skips the LLM reviewer
    // call entirely. Every other case — audit findings, a gate verdict,
    // an uncertain risk signal — fails open to the reviewer loop.
    let bypass = if ctx.cfg.review_mode == crate::model::ReviewMode::Selective
        && gate_review.is_none()
        && audit_findings.is_empty()
    {
        let risk_terms = target_glossary_terms(
            snapshot.glossary_terms_for_chunk(&chunk.text, MAX_GLOSSARY_IN_CTX),
            ctx.target_language,
        );
        let decision = assess_review_risk(
            ctx.target_language,
            &chunk.text,
            translated,
            &risk_terms,
            audit_findings,
            advisory,
            saw_repetition_or_stall,
        );
        span.set_risk(decision.score, &decision.factors);
        if decision.needs_review {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Info,
                msg: format!(
                    "ch{chapter} chunk{} selective review: routing to reviewer (risk score {}): {}",
                    chunk.index,
                    decision.score,
                    decision.factors.join("; "),
                ),
            });
            None
        } else {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Info,
                msg: format!(
                    "ch{chapter} chunk{} selective review: bypassed reviewer (risk score {})",
                    chunk.index, decision.score,
                ),
            });
            span.set_review(Some("bypassed".to_string()));
            Some(ReviewerOut {
                status: ReviewVerdict::Approve,
                feedback: Vec::new(),
            })
        }
    } else {
        None
    };
    (bypass.or(gate_review), gate_usage)
}
