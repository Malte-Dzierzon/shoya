//! One-off Translator calls for synopsis and title fields.
//!
//! Optional hierarchy context (project/volume/chapter) rides in the same
//! synopsis call; rerolls raise temperature for variety.

use crate::agents::context::budget::{HierarchyBudget, render_budgeted};
use crate::agents::context::tokenize::estimate_tokens;
use crate::agents::pipeline::snapshot::HierarchyLevel;
use crate::agents::prompts::translator_system_for_source;
use crate::llm::client::{LlmClient, LlmError, Result};
use crate::llm::structured::{chat_structured, translator_schema};
use crate::llm::{ChatRequest, Message, Usage};
use crate::model::SourceLanguage;
use crate::model::{TargetLanguage, TranslatorOut};

/// Map a reroll attempt to a capped sampling temperature.
pub fn reroll_temperature(attempt: u32) -> f32 {
    match attempt {
        0 => 0.3,
        1 => 0.5,
        2 => 0.7,
        _ => 0.9,
    }
}

/// One hierarchy-tagged context layer for a synopsis/title call (roadmap 5.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SynopsisLayer {
    pub level: HierarchyLevel,
    pub text: String,
}

/// Optional project → volume → chapter context accompanying the existing
/// single synopsis call. Empty context keeps the legacy prompt byte-identical;
/// non-empty context rides in the same user message and never adds an LLM
/// round-trip or a separate store.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SynopsisContext {
    layers: Vec<SynopsisLayer>,
}

impl SynopsisContext {
    pub fn new() -> Self {
        Self::default()
    }

    /// Push one non-empty layer; blank text is ignored.
    pub fn push(&mut self, level: HierarchyLevel, text: impl AsRef<str>) {
        let text = text.as_ref().trim();
        if !text.is_empty() {
            self.layers.push(SynopsisLayer {
                level,
                text: text.to_string(),
            });
        }
    }

    /// Builder form of [`Self::push`].
    pub fn with(mut self, level: HierarchyLevel, text: impl AsRef<str>) -> Self {
        self.push(level, text);
        self
    }

    pub fn is_empty(&self) -> bool {
        self.layers.is_empty()
    }

    pub fn layers(&self) -> &[SynopsisLayer] {
        &self.layers
    }

    /// Render layers coarse→fine within `budget`'s per-level token caps.
    pub fn render(&self, budget: &HierarchyBudget) -> String {
        let ordered = HierarchyLevel::ALL.into_iter().flat_map(|level| {
            self.layers
                .iter()
                .filter(move |layer| layer.level == level)
                .map(move |layer| (level, layer.text.as_str()))
        });
        render_budgeted(ordered, budget)
    }
}

/// Translate source synopsis text into the selected target language.
pub async fn translate_synopsis(
    client: &dyn LlmClient,
    model: &str,
    target_language: TargetLanguage,
    raw: &str,
    temperature: f32,
) -> Result<(String, Usage)> {
    translate_synopsis_with_context(
        client,
        model,
        target_language,
        raw,
        temperature,
        &SynopsisContext::default(),
    )
    .await
}

/// Translate source synopsis text with optional hierarchy context layered into
/// the same single call (project → volume → chapter; no extra LLM call).
pub async fn translate_synopsis_with_context(
    client: &dyn LlmClient,
    model: &str,
    target_language: TargetLanguage,
    raw: &str,
    temperature: f32,
    context: &SynopsisContext,
) -> Result<(String, Usage)> {
    let instruction = match target_language {
        TargetLanguage::Thai => {
            "นี่คือเรื่องย่อของทั้งเล่ม แปลเป็นภาษาไทยที่สละสลวยและเป็นธรรมชาติ คงสาระให้ครบถ้วน"
        }
        TargetLanguage::English | TargetLanguage::German => {
            "Translate this volume synopsis into concise, polished, natural English for light-novel readers while preserving every material plot point"
        }
    };
    let mut user = format!(
        "<<VOLUME_SYNOPSIS_JP: {instruction}>>\n\
         {raw}\n\
         <<END_VOLUME_SYNOPSIS_JP>>",
        raw = raw.trim(),
    );
    if !context.is_empty() {
        let budget = HierarchyBudget::for_model(model, estimate_tokens(raw));
        let rendered = context.render(&budget);
        if !rendered.is_empty() {
            user.push_str("\n<<SYNOPSIS_CONTEXT: project → volume → chapter background>>\n");
            user.push_str(&rendered);
            user.push_str("\n<<END_SYNOPSIS_CONTEXT>>");
        }
    }

    let req = ChatRequest {
        model: model.to_string(),
        messages: vec![
            Message::system(translator_system_for_source(
                target_language,
                SourceLanguage::detect(raw),
            )),
            Message::user(user),
        ],
        temperature: Some(temperature),
        debug_scope: Some(crate::debug::bus::DebugScope::new("synopsis")),
        ..ChatRequest::default()
    };

    let (out, usage) =
        chat_structured::<TranslatorOut>(client, req, "translation_result", translator_schema(), 2)
            .await?;
    // Treat cut-off or empty completions as failures.
    let translated = out.translated_text.trim().to_string();
    if translated.is_empty() {
        return Err(LlmError::Api {
            status: 0,
            message: "translator returned an empty synopsis".to_string(),
        });
    }
    Ok((translated, usage))
}

/// Translate a novel title into one Thai line.
pub async fn translate_title(
    client: &dyn LlmClient,
    model: &str,
    target_language: TargetLanguage,
    raw: &str,
    temperature: f32,
) -> Result<(String, Usage)> {
    let instruction = match target_language {
        TargetLanguage::Thai => {
            "นี่คือชื่อเรื่องของไลท์โนเวล แปลเป็นชื่อภาษาไทยที่เป็นธรรมชาติและน่าสนใจ คงความหมายและอารมณ์ของต้นฉบับ ตอบเป็นชื่อเรื่องบรรทัดเดียว ไม่ต้องอธิบาย"
        }
        TargetLanguage::English | TargetLanguage::German => {
            "Translate this light-novel title into one natural, appealing English title that preserves the meaning, hook, and tone; return the title only"
        }
    };
    let user = format!(
        "<<NOVEL_TITLE_JP: {instruction}>>\n\
         {raw}\n\
         <<END_NOVEL_TITLE_JP>>",
        raw = raw.trim(),
    );

    let req = ChatRequest {
        model: model.to_string(),
        messages: vec![
            Message::system(translator_system_for_source(
                target_language,
                SourceLanguage::detect(raw),
            )),
            Message::user(user),
        ],
        temperature: Some(temperature),
        debug_scope: Some(crate::debug::bus::DebugScope::new("synopsis")),
        ..ChatRequest::default()
    };

    let (out, usage) =
        chat_structured::<TranslatorOut>(client, req, "translation_result", translator_schema(), 2)
            .await?;
    let translated = out
        .translated_text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if translated.is_empty() {
        return Err(LlmError::Api {
            status: 0,
            message: "translator returned an empty title".to_string(),
        });
    }
    Ok((translated, usage))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::mock::MockClient;

    #[test]
    fn reroll_temperature_rises_then_caps() {
        assert!(reroll_temperature(0) < reroll_temperature(1));
        assert!(reroll_temperature(1) < reroll_temperature(2));
        assert_eq!(reroll_temperature(3), reroll_temperature(9));
        assert!(reroll_temperature(9) <= 0.9);
    }

    #[tokio::test]
    async fn translate_title_returns_single_line_thai() {
        let client = MockClient::new("เงาแห่ง\nราตรี");
        let (translated, usage) =
            translate_title(&client, "shoya/mock", TargetLanguage::Thai, "夜の影", 0.3)
                .await
                .unwrap();
        assert_eq!(translated, "เงาแห่ง ราตรี");
        assert!(usage.total_tokens > 0);
    }

    #[tokio::test]
    async fn translate_synopsis_returns_thai() {
        let client = MockClient::new("เรื่องย่อภาษาไทย");
        let (translated, usage) = translate_synopsis(
            &client,
            "shoya/mock",
            TargetLanguage::Thai,
            "原文のあらすじ",
            0.3,
        )
        .await
        .unwrap();
        assert_eq!(translated, "เรื่องย่อภาษาไทย");
        assert!(usage.total_tokens > 0);
    }

    struct RecordingClient {
        requests: std::sync::Mutex<Vec<ChatRequest>>,
    }

    impl RecordingClient {
        fn new() -> Self {
            Self {
                requests: std::sync::Mutex::new(Vec::new()),
            }
        }

        fn take_requests(&self) -> Vec<ChatRequest> {
            std::mem::take(&mut *self.requests.lock().expect("recording lock"))
        }
    }

    #[async_trait::async_trait]
    impl LlmClient for RecordingClient {
        async fn chat(&self, req: &ChatRequest) -> Result<crate::llm::ChatResponse> {
            self.requests
                .lock()
                .expect("recording lock")
                .push(req.clone());
            let content = serde_json::json!({
                "thought_process": {"scene_analysis": "", "glossary_check": ""},
                "translated_text": "เรื่องย่อ",
                "pov": "",
                "new_characters": [],
                "new_terms": [],
                "continuity_notes": []
            })
            .to_string();
            Ok(crate::llm::ChatResponse {
                id: None,
                model: None,
                usage: Some(crate::llm::Usage {
                    prompt_tokens: 5,
                    completion_tokens: 5,
                    total_tokens: 10,
                    ..crate::llm::Usage::default()
                }),
                service_tier: None,
                choices: vec![crate::llm::Choice {
                    index: 0,
                    message: crate::llm::ResponseMessage {
                        role: Some("assistant".into()),
                        content: Some(content),
                        tool_calls: None,
                    },
                    finish_reason: Some("stop".into()),
                }],
            })
        }
    }

    #[tokio::test]
    async fn empty_context_keeps_the_legacy_synopsis_prompt_byte_identical() {
        let legacy = RecordingClient::new();
        translate_synopsis(
            &legacy,
            "shoya/mock",
            TargetLanguage::Thai,
            "原文のあらすじ",
            0.3,
        )
        .await
        .unwrap();
        let scoped = RecordingClient::new();
        translate_synopsis_with_context(
            &scoped,
            "shoya/mock",
            TargetLanguage::Thai,
            "原文のあらすじ",
            0.3,
            &SynopsisContext::new(),
        )
        .await
        .unwrap();
        let legacy_user = legacy.take_requests()[0].messages[1]
            .content
            .clone()
            .unwrap_or_default();
        let scoped_user = scoped.take_requests()[0].messages[1]
            .content
            .clone()
            .unwrap_or_default();
        assert_eq!(legacy_user, scoped_user);
        assert!(!legacy_user.contains("SYNOPSIS_CONTEXT"));
    }

    #[tokio::test]
    async fn hierarchy_context_rides_in_one_call_and_orders_coarse_to_fine() {
        let client = RecordingClient::new();
        let context = SynopsisContext::new()
            .with(HierarchyLevel::Chapter, "chapter summary")
            .with(HierarchyLevel::Project, "project rules")
            .with(HierarchyLevel::Volume, "volume synopsis");
        let (translated, _) = translate_synopsis_with_context(
            &client,
            "shoya/mock",
            TargetLanguage::Thai,
            "原文のあらすじ",
            0.3,
            &context,
        )
        .await
        .unwrap();
        assert_eq!(translated, "เรื่องย่อ");
        let requests = client.take_requests();
        assert_eq!(requests.len(), 1, "hierarchy adds no LLM call");
        let user = requests[0].messages[1].content.clone().unwrap_or_default();
        assert!(user.contains("<<SYNOPSIS_CONTEXT"));
        assert!(user.contains("<<END_SYNOPSIS_CONTEXT>>"));
        let p = user.find("project rules").unwrap();
        let v = user.find("volume synopsis").unwrap();
        let c = user.find("chapter summary").unwrap();
        assert!(p < v && v < c, "coarse→fine order: {user}");
    }

    #[test]
    fn synopsis_context_render_respects_hierarchy_budget() {
        let context = SynopsisContext::new()
            .with(HierarchyLevel::Project, "世界のルール".repeat(30))
            .with(HierarchyLevel::Volume, "λεπτομέρειες".repeat(30));
        let budget = HierarchyBudget::for_available(80);
        let rendered = context.render(&budget);
        assert!(!rendered.is_empty());
        assert!(estimate_tokens(&rendered) <= budget.total());
    }
}
