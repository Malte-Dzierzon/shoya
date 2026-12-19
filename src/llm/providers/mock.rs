//! Test-only canned-response `LlmClient` (cfg(test)) so the e2e suite runs without network or key.
//!
//! Keys off the request's `json_schema.name`: `translation_result` and
//! `review_result` return matching shapes; anything else returns a tool-call-free
//! `stop` so the tool loop ends.

use async_trait::async_trait;

use crate::llm::client::{LlmClient, Result};
use crate::llm::{
    ChatRequest, ChatResponse, Choice, CostDetails, ResponseFormat, ResponseMessage, Usage,
};

/// Offline canned-response client.
pub struct MockClient {
    /// The target-language text returned for every translation turn.
    pub canned_translation: String,
    /// U13 generic shape: omit `pov`/`new_characters` from the
    /// `translation_result` payload (generic-mode schema relaxation).
    pub omit_literary_fields: bool,
    /// Scheduler key, derived once from this instance's address so parallel
    /// tests stay isolated without reformatting on every call.
    scheduler_key: std::sync::OnceLock<String>,
    chat_calls: std::sync::atomic::AtomicUsize,
    /// P3.3: joined message contents of every `chat` call, for tests
    /// that assert prompt composition reached the wire. Grab a handle
    /// via [`Self::recorded_requests_handle`] before moving the client.
    recorded_requests: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
}

impl Default for MockClient {
    fn default() -> Self {
        Self {
            canned_translation: "(ข้อความแปลจำลอง — ไม่มีคีย์ API จึงใช้ไคลเอนต์จำลอง)".to_string(),
            omit_literary_fields: false,
            scheduler_key: std::sync::OnceLock::new(),
            chat_calls: std::sync::atomic::AtomicUsize::new(0),
            recorded_requests: std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
        }
    }
}

impl MockClient {
    pub fn new(canned_translation: impl Into<String>) -> Self {
        Self {
            canned_translation: canned_translation.into(),
            scheduler_key: std::sync::OnceLock::new(),
            omit_literary_fields: false,
            chat_calls: std::sync::atomic::AtomicUsize::new(0),
            recorded_requests: std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
        }
    }

    /// Number of `chat` calls served (cache tests assert a TM hit keeps this flat).
    pub fn chat_calls(&self) -> usize {
        self.chat_calls.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Shared handle to every joined request transcript recorded so
    /// far (one entry per `chat` call, messages joined with `\n`).
    pub fn recorded_requests_handle(&self) -> std::sync::Arc<std::sync::Mutex<Vec<String>>> {
        self.recorded_requests.clone()
    }

    fn stop_with(content: String) -> ChatResponse {
        ChatResponse {
            id: Some("mock-completion".to_string()),
            model: Some("shoya/mock".to_string()),
            choices: vec![Choice {
                index: 0,
                message: ResponseMessage {
                    role: Some("assistant".to_string()),
                    content: Some(content),
                    tool_calls: None,
                },
                finish_reason: Some("stop".to_string()),
            }],
            // Nonzero, BYOK-shaped usage so the cost-accounting chain is exercised
            // end-to-end (OpenRouter fee in `cost`, provider charge in upstream).
            usage: Some(Usage {
                prompt_tokens: 10,
                completion_tokens: 5,
                total_tokens: 15,
                cost: 0.001,
                cost_details: Some(CostDetails {
                    upstream_inference_cost: 0.01,
                }),
                ..Usage::default()
            }),
            service_tier: None,
        }
    }
}

#[async_trait]
impl LlmClient for MockClient {
    fn scheduler_key(&self) -> String {
        // Per-instance bucket: pipeline tests share one client per test, so
        // translation/background lanes coordinate within the test while
        // parallel tests stay isolated on the global registry.
        let addr = self as *const Self as usize;
        self.scheduler_key
            .get_or_init(|| format!("mock:{addr:x}"))
            .clone()
    }

    async fn chat(&self, req: &ChatRequest) -> Result<ChatResponse> {
        self.chat_calls
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        {
            let joined = req
                .messages
                .iter()
                .filter_map(|m| m.content.as_deref())
                .collect::<Vec<_>>()
                .join("\n");
            self.recorded_requests
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push(joined);
        }
        let schema_name = match &req.response_format {
            Some(ResponseFormat::JsonSchema { json_schema }) => Some(json_schema.name.as_str()),
            _ => None,
        };

        let content = match schema_name {
            Some("translation_result") => {
                // Shape must match model::TranslatorOut.
                let payload = if self.omit_literary_fields {
                    serde_json::json!({
                        "thought_process": {
                            "scene_analysis": "(mock)",
                            "glossary_check": "(mock)"
                        },
                        "translated_text": self.canned_translation,
                        "new_terms": [],
                        "continuity_notes": []
                    })
                } else {
                    serde_json::json!({
                        "thought_process": {
                            "scene_analysis": "(mock)",
                            "glossary_check": "(mock)"
                        },
                        "translated_text": self.canned_translation,
                        "new_characters": [],
                        "new_terms": [],
                        "continuity_notes": []
                    })
                };
                payload.to_string()
            }
            Some("review_result") => {
                // Shape must match model::ReviewerOut; always approves.
                let payload = serde_json::json!({
                    "status": "approve",
                    "feedback": []
                });
                payload.to_string()
            }
            Some("prepass_result") => {
                // Shape must match agents::prepass::PrepassOut; seeds nothing.
                let payload = serde_json::json!({
                    "characters": [],
                    "terms": [],
                    "style_examples": []
                });
                payload.to_string()
            }
            Some("coherence_result") => {
                // Shape must match agents::coherence::CoherenceOut; finds nothing.
                let payload = serde_json::json!({ "issues": [] });
                payload.to_string()
            }
            // Any other call: no tool calls, so the tool loop terminates after one round.
            _ => "(mock orchestrator: nothing to record)".to_string(),
        };

        Ok(Self::stop_with(content))
    }
}
