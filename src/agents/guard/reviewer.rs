//! Run the Reviewer agent (English, json_schema `review_result`) for one chunk:
//! diff Japanese source against target-language output for a verdict and feedback.

use crate::agents::prompts::with_style_bible_block;
use crate::agents::prompts::{build_reviewer_user_for_source, reviewer_system_for_source_domain};
use crate::llm::client::{LlmClient, Result};
use crate::llm::structured::{chat_structured, reviewer_schema};
use crate::llm::{ChatRequest, Message, Usage};
use crate::model::{AgentModel, DomainProfile, ReviewerOut, SourceLanguage, TargetLanguage};

/// Review one translated chunk against its source. `reference_ctx` matches the
/// Translator context so glossary/pronoun/style checks are enforceable.
#[allow(clippy::too_many_arguments)]
pub async fn review_chunk(
    client: &dyn LlmClient,
    model: &AgentModel,
    target_language: TargetLanguage,
    source_language: SourceLanguage,
    domain_profile: DomainProfile,
    style_md: &str,
    bible_md: &str,
    source_jp: &str,
    translated: &str,
    reference_ctx: &str,
    audit_findings: &[String],
    advisory_findings: &[String],
    previous_translation: &[String],
    attempt: u32,
    scope: Option<crate::debug::bus::DebugScope>,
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
            &reviewer_system_for_source_domain(target_language, source_language, domain_profile),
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
        ..ChatRequest::default()
    };
    let (mut out, usage) = crate::debug::calls::with_scope(
        scope,
        chat_structured::<ReviewerOut>(client, req, "review_result", reviewer_schema(), 0),
    )
    .await?;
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

/// A rejecting reviewer's feedback items as typed LLM-semantic findings
/// (U15). An approval produces no findings — `PASS` is a verdict, not a
/// finding. Empty items are dropped, matching the pipeline's actionable-
/// feedback contract (whitespace-only feedback counts as none).
pub fn reviewer_findings(out: &ReviewerOut) -> Vec<super::audit::SemanticFinding> {
    if out.approved() {
        return Vec::new();
    }
    out.feedback
        .iter()
        .map(|item| item.trim())
        .filter(|item| !item.is_empty())
        .map(|item| super::audit::SemanticFinding {
            advisory: false,
            message: item.to_string(),
            kind: super::audit::FindingKind::LlmSemantic,
        })
        .collect()
}

#[cfg(test)]
mod tranche_one_tests {
    use super::*;
    use crate::llm::providers::mock::MockClient;
    use crate::llm::{ChatResponse, Choice, ResponseMessage};
    use crate::model::{ReviewVerdict, SourceLanguage};

    struct RejectClient;

    #[async_trait::async_trait]
    impl LlmClient for RejectClient {
        async fn chat(&self, _req: &ChatRequest) -> Result<ChatResponse> {
            Ok(ChatResponse {
                id: None,
                model: None,
                choices: vec![Choice {
                    index: 0,
                    message: ResponseMessage {
                        role: Some("assistant".to_string()),
                        content: Some(
                            serde_json::json!({
                                "status": "reject",
                                "feedback": ["one", "two", "three", "four"]
                            })
                            .to_string(),
                        ),
                        tool_calls: None,
                    },
                    finish_reason: Some("stop".to_string()),
                }],
                usage: None,
                service_tier: None,
            })
        }
    }

    fn args() -> (AgentModel, TargetLanguage, SourceLanguage) {
        (
            AgentModel::openrouter("test-model"),
            TargetLanguage::German,
            SourceLanguage::Japanese,
        )
    }

    #[tokio::test]
    async fn approve_collapses_feedback_to_pass() {
        let client = MockClient::new("egal");
        let (model, target, source) = args();
        let (out, _usage) = review_chunk(
            &client,
            &model,
            target,
            source,
            DomainProfile::Literary,
            "style",
            "bible",
            "源",
            "Text",
            "ctx",
            &[],
            &[],
            &[],
            1,
            None,
        )
        .await
        .unwrap();
        assert!(out.approved());
        assert_eq!(out.feedback, vec!["PASS".to_string()]);
    }

    /// U15: rejecting feedback items become LLM-semantic findings; an
    /// approval yields none (PASS is a verdict, not a finding).
    #[test]
    fn reviewer_feedback_items_are_llm_semantic_findings() {
        let rejected = ReviewerOut {
            status: ReviewVerdict::Reject,
            feedback: vec![" meaning drift ".to_string(), "  ".to_string()],
        };
        let findings = reviewer_findings(&rejected);
        assert_eq!(findings.len(), 1, "blank items drop: {findings:?}");
        assert_eq!(
            findings[0].kind,
            super::super::audit::FindingKind::LlmSemantic
        );
        assert_eq!(findings[0].message, "meaning drift");
        assert!(!findings[0].advisory);

        let approved = ReviewerOut {
            status: ReviewVerdict::Approve,
            feedback: vec!["PASS".to_string()],
        };
        assert!(reviewer_findings(&approved).is_empty());
    }

    #[tokio::test]
    async fn reject_truncates_feedback_to_two_bullets() {
        let client = RejectClient;
        let (model, target, source) = args();
        let (out, _usage) = review_chunk(
            &client,
            &model,
            target,
            source,
            DomainProfile::Literary,
            "style",
            "bible",
            "源",
            "Text",
            "ctx",
            &["a".to_string()],
            &["b".to_string()],
            &["c".to_string()],
            2,
            None,
        )
        .await
        .unwrap();
        assert!(!out.approved());
        assert!(matches!(out.status, ReviewVerdict::Reject));
        assert_eq!(out.feedback, vec!["one".to_string(), "two".to_string()]);
    }
}
