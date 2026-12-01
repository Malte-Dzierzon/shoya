//! Run the Translator agent (Thai, json_schema `translation_result`) for one chunk.

use crate::agents::continuity::{
    SourceWindow, build_translator_user_msg_for_source,
};
use crate::agents::prompts::{translator_system_for_source, with_style_bible_block};
use crate::agents::tokenize::estimate_tokens;
use crate::llm::client::{LlmClient, LlmError, translator_max_tokens};
use crate::llm::structured::{
    StructuredStreamDelta, chat_structured_stream_fields, translator_schema,
};
use crate::llm::{ChatRequest, Message, Usage};
use crate::model::{
    AgentModel, SourceLanguage, TargetLanguage, ThoughtProcessField, TranslatorOut,
};

/// Every value that can change a Translator request. Lookahead drafts are reusable
/// only when this complete value still matches after the preceding metadata turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranslatorInput {
    pub model: AgentModel,
    pub target_language: TargetLanguage,
    /// Detected language of `raw_chunk` (Auto behaves like Japanese).
    pub source_language: SourceLanguage,
    /// Complete project STYLE.md for the system prompt (KV-Ordnung).
    pub style_md: String,
    /// Volume bible text for the volume (`Vol_NN/volume_bible.md`, may be
    /// empty): static system-prefix block alongside `style_md`.
    pub bible_md: String,
    pub reference_ctx: String,
    pub previous_translation: Vec<String>,
    pub current_pov: Option<String>,
    /// Previous chunk's tail sentences (read-only pronoun/flow anchor).
    pub prev_source_tail: String,
    /// Next chunk's head sentence (read-only direction cue).
    pub next_source_head: String,
    pub raw_chunk: String,
    pub feedback: Option<String>,
    pub attempt: u32,
}

#[derive(Debug, thiserror::Error)]
#[error("{source}")]
pub struct TranslatorStreamError {
    #[source]
    source: LlmError,
    partial_translated_text: String,
}

impl TranslatorStreamError {
    pub fn partial_translated_text(&self) -> &str {
        &self.partial_translated_text
    }

    /// True when the underlying failure is a provider content-policy block (e.g.
    /// Gemini `PROHIBITED_CONTENT`), which a verbatim retry can't clear.
    pub fn is_content_policy_block(&self) -> bool {
        self.source.is_content_policy_block()
    }

    /// True for `finish_reason=length`, which needs a tighten-output retry.
    pub fn is_length_truncation(&self) -> bool {
        self.source.is_length_truncation()
    }

    /// True for an HTTP 429 / explicit rate-limit fault after transport retries.
    pub fn is_rate_limited(&self) -> bool {
        self.source.is_rate_limited()
    }

    pub fn is_provider_pressure(&self) -> bool {
        matches!(
            self.source,
            LlmError::RateLimited { .. } | LlmError::Transport(_)
        ) || self.source.is_retryable()
    }
}

pub async fn translate_chunk_streaming<F>(
    client: &dyn LlmClient,
    input: &TranslatorInput,
    on_delta: F,
    on_reasoning_delta: impl for<'a> FnMut(&'a str) + Send,
    on_thought_delta: impl for<'a> FnMut(ThoughtProcessField, &'a str) + Send,
) -> std::result::Result<(TranslatorOut, Usage, bool), TranslatorStreamError>
where
    F: for<'a> FnMut(&'a str) + Send,
{
    let req = translator_request_for_language(
        &input.model,
        input.target_language,
        input.source_language,
        &input.style_md,
        &input.bible_md,
        &input.reference_ctx,
        &input.previous_translation,
        input.current_pov.as_deref(),
        &SourceWindow::new(
            input.prev_source_tail.clone(),
            input.next_source_head.clone(),
        ),
        &input.raw_chunk,
        input.feedback.as_deref(),
        input.attempt,
    );
    let mut partial_translated_text = String::new();
    let mut on_delta = on_delta;
    let mut on_reasoning_delta = on_reasoning_delta;
    let mut on_thought_delta = on_thought_delta;
    let mut streamed_translated_text = false;
    let mut relay_delta = |stream_delta: StructuredStreamDelta<'_>| match stream_delta {
        StructuredStreamDelta::Reasoning(delta) => on_reasoning_delta(delta),
        StructuredStreamDelta::Field(field, delta) => match field {
            "scene_analysis" => on_thought_delta(ThoughtProcessField::SceneAnalysis, delta),
            "glossary_check" => on_thought_delta(ThoughtProcessField::GlossaryCheck, delta),
            "translated_text" => {
                streamed_translated_text = true;
                partial_translated_text.push_str(delta);
                on_delta(delta);
            }
            _ => {}
        },
    };

    // The pipeline owns Translator retries so it can react to partial streamed
    // `translated_text` instead of silently replaying the same prompt here.
    let res = chat_structured_stream_fields::<TranslatorOut, _>(
        client,
        req,
        "translation_result",
        translator_schema(),
        0,
        &["scene_analysis", "glossary_check", "translated_text"],
        &mut relay_delta,
    )
    .await;

    match res {
        Ok((out, usage, _)) => Ok((out, usage, streamed_translated_text)),
        Err(source) => Err(TranslatorStreamError {
            source,
            partial_translated_text,
        }),
    }
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn translator_request(
    model: &AgentModel,
    reference_ctx: &str,
    previous_translation: &[String],
    current_pov: Option<&str>,
    window: &SourceWindow,
    raw_chunk: &str,
    feedback: Option<&str>,
    attempt: u32,
) -> ChatRequest {
    translator_request_for_language(
        model,
        TargetLanguage::Thai,
        SourceLanguage::Auto,
        "",
        "",
        reference_ctx,
        previous_translation,
        current_pov,
        window,
        raw_chunk,
        feedback,
        attempt,
    )
}

#[allow(clippy::too_many_arguments)]
fn translator_request_for_language(
    model: &AgentModel,
    target_language: TargetLanguage,
    source_language: SourceLanguage,
    style_md: &str,
    bible_md: &str,
    reference_ctx: &str,
    previous_translation: &[String],
    current_pov: Option<&str>,
    window: &SourceWindow,
    raw_chunk: &str,
    feedback: Option<&str>,
    attempt: u32,
) -> ChatRequest {
    let mut user = String::new();
    let retry_feedback = feedback.map(str::trim).filter(|fb| !fb.is_empty());

    let rctx = reference_ctx.trim();
    if !rctx.is_empty() {
        user.push_str(rctx);
        user.push_str("\n\n");
    }

    user.push_str(&build_translator_user_msg_for_source(
        target_language,
        source_language,
        previous_translation,
        current_pov,
        window,
        raw_chunk,
        retry_feedback,
        attempt,
    ));

    let mut messages = vec![
        Message::system(with_style_bible_block(
            &translator_system_for_source(target_language, source_language),
            style_md,
            bible_md,
        )),
        Message::user(user),
    ];
    if retry_feedback.is_some() {
        messages.push(Message::user(format_retry_feedback_reminder(
            target_language,
            attempt,
        )));
    }

    ChatRequest {
        model: model.model.clone(),
        messages,
        temperature: Some(translator_temperature(feedback)),
        reasoning: model.reasoning_param(),
        // Proportional output cap so hidden-thinking models can't burn 10k+
        // tokens on a short paragraph; explicit overrides only raise it.
        max_tokens: Some(translator_max_tokens(estimate_tokens(raw_chunk), None)),
        ..ChatRequest::default()
    }
}

fn translator_temperature(feedback: Option<&str>) -> f32 {
    if feedback.is_some_and(|fb| !fb.trim().is_empty()) {
        0.15
    } else {
        0.3
    }
}

fn format_retry_feedback_reminder(target: TargetLanguage, attempt: u32) -> String {
    match target {
        TargetLanguage::Thai => format!(
            "<<RETRY_CONFIRMATION: RETRY {attempt}>>\n\
             ก่อนตอบ JSON ให้ตรวจ translated_text กับ REVIEWER_FEEDBACK ในข้อความก่อนหน้าอีกครั้ง: \
             ทุกข้อที่ถูกตีกลับต้องถูกแก้จริง ห้ามปล่อยความผิดเดิมค้าง และห้ามเขียนคำอธิบายการแก้\n\
             <<END_RETRY_CONFIRMATION>>"
        ),
        TargetLanguage::English | TargetLanguage::German => format!(
            "<<RETRY_CONFIRMATION: RETRY {attempt}>>\nBefore returning JSON, verify that translated_text actually fixes every item in REVIEWER_FEEDBACK. Leave no rejected error in place and add no explanation of your edits.\n<<END_RETRY_CONFIRMATION>>"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::AgentModel;

    #[test]
    fn retry_feedback_is_in_primary_payload_and_reminder_is_last() {
        let req = translator_request(
            &AgentModel::openrouter("test/model"),
            "",
            &[],
            None,
            &SourceWindow::empty(),
            "俺は笑った。",
            Some("POV pronoun wrong"),
            3,
        );

        assert_eq!(req.messages.len(), 3);
        let payload = req.messages[1].content.as_deref().expect("user payload");
        assert!(payload.contains("<<SOURCE_JP>>"));
        assert!(payload.contains("<<REVIEWER_FEEDBACK: RETRY 3"));
        assert!(payload.contains("POV pronoun wrong"));
        assert!(
            payload
                .find("<<REVIEWER_FEEDBACK")
                .expect("feedback marker")
                < payload.find("<<SOURCE_JP>>").expect("source marker")
        );

        let reminder = req.messages[2].content.as_deref().expect("retry reminder");
        assert!(reminder.contains("RETRY_CONFIRMATION"));
        assert!(reminder.contains("RETRY 3"));
        assert!(!reminder.contains("POV pronoun wrong"));
        assert_eq!(req.temperature, Some(0.15));
    }

    #[test]
    fn translator_request_sets_proportional_max_tokens() {
        let raw = "彼女は笑った。".repeat(50);
        let req = translator_request(
            &AgentModel::openrouter("test/model"),
            "",
            &[],
            None,
            &SourceWindow::empty(),
            &raw,
            None,
            1,
        );
        let expected = translator_max_tokens(estimate_tokens(&raw), None);
        assert_eq!(req.max_tokens, Some(expected));
        assert!((2048..=8192).contains(&expected));
    }

    #[test]
    fn first_attempt_has_no_retry_feedback_message() {        let req = translator_request(
            &AgentModel::openrouter("test/model"),
            "",
            &[],
            None,
            &SourceWindow::empty(),
            "彼女は笑った。",
            None,
            1,
        );

        assert_eq!(req.messages.len(), 2);
        assert_eq!(req.temperature, Some(0.3));
    }

    #[test]
    fn english_request_uses_english_system_and_retry_reminder() {
        let req = translator_request_for_language(
            &AgentModel::openrouter("test/model"),
            TargetLanguage::English,
            SourceLanguage::Japanese,
            "",
            "",
            "",
            &[],
            None,
            &SourceWindow::empty(),
            "彼女は笑った。",
            Some("Use idiomatic dialogue."),
            2,
        );
        let system = req.messages[0].content.as_deref().unwrap();
        let payload = req.messages[1].content.as_deref().unwrap();
        let reminder = req.messages[2].content.as_deref().unwrap();

        assert!(system.contains("publication-ready English"));
        assert!(payload.contains("final English Markdown"));
        assert!(reminder.contains("fixes every item"));
        assert!(!reminder.contains("ก่อนตอบ"));
    }

    #[test]
    fn volume_bible_text_lands_in_the_system_prompt() {
        let req = translator_request_for_language(
            &AgentModel::openrouter("test/model"),
            TargetLanguage::German,
            SourceLanguage::Japanese,
            "STYLE-MARKER",
            "BIBLE-MARKER",
            "",
            &[],
            None,
            &SourceWindow::empty(),
            "彼女は笑った。",
            None,
            1,
        );
        let system = req.messages[0].content.as_deref().unwrap();
        assert!(system.contains("<<STYLE>>"));
        assert!(system.contains("STYLE-MARKER"));
        assert!(system.contains("<<VOLUME_BIBLE>>"));
        assert!(system.contains("BIBLE-MARKER"));
        assert!(system.find("BIBLE-MARKER") > system.find("STYLE-MARKER"));
    }

    fn canonical_input() -> TranslatorInput {
        TranslatorInput {
            model: AgentModel::openrouter("test/model"),
            target_language: TargetLanguage::Thai,
            source_language: SourceLanguage::Auto,
            style_md: String::new(),
            bible_md: String::new(),
            reference_ctx: "reference".into(),
            previous_translation: vec!["continuity".into()],
            current_pov: Some("POV".into()),
            prev_source_tail: String::new(),
            next_source_head: String::new(),
            raw_chunk: "source".into(),
            feedback: None,
            attempt: 1,
        }
    }

    #[test]
    fn canonical_input_compares_every_translator_request_value() {
        let base = canonical_input();
        assert_eq!(base, canonical_input());

        let variants = [
            TranslatorInput {
                model: AgentModel::openrouter("other/model"),
                ..base.clone()
            },
            TranslatorInput {
                target_language: TargetLanguage::English,
                ..base.clone()
            },
            TranslatorInput {
                reference_ctx: "changed reference".into(),
                ..base.clone()
            },
            TranslatorInput {
                previous_translation: vec!["changed continuity".into()],
                ..base.clone()
            },
            TranslatorInput {
                current_pov: Some("changed POV".into()),
                ..base.clone()
            },
            TranslatorInput {
                prev_source_tail: "前の文。".into(),
                ..base.clone()
            },
            TranslatorInput {
                next_source_head: "次の文。".into(),
                ..base.clone()
            },
            TranslatorInput {
                raw_chunk: "changed source".into(),
                ..base.clone()
            },
            TranslatorInput {
                feedback: Some("review feedback".into()),
                ..base.clone()
            },
            TranslatorInput {
                attempt: 2,
                ..base.clone()
            },
            TranslatorInput {
                source_language: SourceLanguage::Japanese,
                ..base.clone()
            },
            TranslatorInput {
                bible_md: "bible".into(),
                ..base.clone()
            },
        ];

        for variant in variants {
            assert_ne!(base, variant);
        }
    }

    #[test]
    fn provider_pressure_classifier_covers_rate_limits_and_transient_servers() {
        let rate_limited = TranslatorStreamError {
            source: LlmError::RateLimited {
                retry_after: 1,
                message: "busy".into(),
            },
            partial_translated_text: String::new(),
        };
        assert!(rate_limited.is_provider_pressure());

        let unavailable = TranslatorStreamError {
            source: LlmError::Api {
                status: 503,
                message: "unavailable".into(),
            },
            partial_translated_text: String::new(),
        };
        assert!(unavailable.is_provider_pressure());

        let bad_request = TranslatorStreamError {
            source: LlmError::Api {
                status: 400,
                message: "bad request".into(),
            },
            partial_translated_text: String::new(),
        };
        assert!(!bad_request.is_provider_pressure());
    }
}
