//! Run the Reviewer agent (English, json_schema `review_result`) for one chunk:
//! diff Japanese source against target-language output for a verdict and feedback.

use crate::agents::prompts::with_style_bible_block;
use crate::agents::prompts::{build_reviewer_user_for_source, reviewer_system_for_source};
use crate::llm::client::{LlmClient, Result};
use crate::llm::structured::{chat_structured, reviewer_schema};
use crate::llm::{ChatRequest, Message, Usage};
use crate::model::{AgentModel, ReviewerOut, SourceLanguage, TargetLanguage};

/// Review one translated chunk against its source. `reference_ctx` matches the
/// Translator context so glossary/pronoun/style checks are enforceable.
#[allow(clippy::too_many_arguments)]
pub async fn review_chunk(
    client: &dyn LlmClient,
    model: &AgentModel,
    target_language: TargetLanguage,
    source_language: SourceLanguage,
    style_md: &str,
    bible_md: &str,
    source_jp: &str,
    translated: &str,
    reference_ctx: &str,
    audit_findings: &[String],
    advisory_findings: &[String],
    previous_translation: &[String],
    attempt: u32,
    scope: Option<crate::debug_bus::DebugScope>,
) -> Result<(ReviewerOut, Usage)> {
    let user = build_reviewer_user_for_source(
        target_language,
        source_language,
        source_jp,
        translated,
        reference_ctx,
        audit_findings,
        advisory_findings,
        previous_translation,
    );

    let mut messages = vec![
        Message::system(with_style_bible_block(
            &reviewer_system_for_source(target_language, source_language),
            style_md,
            bible_md,
        )),
        Message::user(user),
    ];
    if attempt > 1 {
        messages.push(Message::user(
            "Your previous reply was not an actionable review_result: it either missed required \
             fields or set status=\"reject\" without any correction in feedback. Respond with \
             ONLY a JSON object of the exact form \
             {\"status\":\"approve\"|\"reject\",\"feedback\":[...]} and nothing else. \
             feedback MUST be exactly [\"PASS\"] when status is \"approve\", and at \
             most two short bullets naming the blocking defects when \"reject\".",
        ));
    }

    let req = ChatRequest {
        model: model.model.clone(),
        temperature: Some(if attempt > 1 { 0.4 } else { 0.0 }),
        messages,
        reasoning: model.reasoning_param(),
        debug_scope: scope,
        ..ChatRequest::default()
    };
    let (mut out, usage) =
        chat_structured::<ReviewerOut>(client, req, "review_result", reviewer_schema(), 0).await?;
    // Slim verdict: approve means exactly PASS, a rejection carries at most
    // two short bullets. Normalize here so pipeline parsing (Vec<String>)
    // never breaks on a chatty model.
    if out.approved() {
        out.feedback = vec!["PASS".to_string()];
    } else {
        out.feedback.truncate(2);
    }
    Ok((out, usage))
}
