//! M5 selective-review bypass for one draft.

use super::PipelineCtx;
use super::attempt::target_glossary_terms;
use super::presync::MAX_GLOSSARY_IN_CTX;
use super::risk::assess_review_risk;
use super::snapshot::ChapterContextSnapshot;
use super::telemetry::ChunkSpan;
use crate::agents::chunk::Chunk;
use crate::model::{AppEvent, LogLevel, ReviewVerdict, ReviewerOut};

/// M5 selective review: a clean low-risk draft skips the LLM reviewer
/// call entirely. Every other case — audit findings or an uncertain
/// risk signal — fails open to the reviewer loop (`None`).
#[allow(clippy::too_many_arguments)]
pub(super) fn prescreen_review(
    ctx: &PipelineCtx,
    snapshot: &ChapterContextSnapshot,
    span: &mut ChunkSpan,
    chapter: u32,
    chunk: &Chunk,
    translated: &str,
    audit_findings: &[String],
    advisory: &[String],
    saw_repetition_or_stall: bool,
) -> Option<ReviewerOut> {
    if ctx.cfg.review_mode != crate::model::ReviewMode::Selective || !audit_findings.is_empty() {
        return None;
    }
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
}
