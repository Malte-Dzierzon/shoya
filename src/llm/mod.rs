//! OpenRouter / OpenAI-compatible chat wire-format structs.
//!
//! Two serde subtleties are load-bearing: `Message.content` serializes as JSON
//! `null` (not skipped) on a tool-call turn per the OpenAI/OpenRouter contract;
//! `FunctionCall.arguments` is a JSON *string* decoded again by `parse_args`.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

pub mod client;
pub mod failover_state;
pub mod metering;
pub mod models;
pub mod providers;
pub mod structured;
pub mod tool_loop;
pub mod translation_memory;
pub use providers::google;
/// Test-only canned-response client for the offline e2e suite (not in the binary).
#[cfg(test)]
pub use providers::mock;

pub use client::{ClientSet, LlmError, StreamDelta};

/// Body of a POST to `{base_url}/chat/completions`.
#[derive(Debug, Clone, Default, Serialize)]
pub struct ChatRequest {
    pub model: String,
    pub messages: Vec<Message>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<Tool>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_choice: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub response_format: Option<ResponseFormat>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stream: Option<bool>,
    /// `flex`/`priority` request tier. Normally left `None` here and stamped from
    /// [`ClientConfig`](client::ClientConfig) at send time so it applies uniformly.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub service_tier: Option<crate::model::ServiceTier>,
    /// Debug attribution for the `sha debug` monitor (agent/chapter/chunk).
    /// Skipped in serialization: never reaches the provider wire format.
    ///
    /// Deprecated: the authoritative path is `debug::calls::CallMeta`, set
    /// through `with_scope`. This field is no longer read anywhere; it only
    /// stays until the remaining setters are swept out of the callers.
    #[serde(skip_serializing)]
    pub debug_scope: Option<crate::debug::bus::DebugScope>,
    /// OpenRouter `reasoning` control (e.g. `{"enabled": true}` to surface a
    /// reasoning model's thinking in the stream). Ignored by non-reasoning models.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<serde_json::Value>,
}

impl ChatRequest {
    pub fn new(model: impl Into<String>, messages: Vec<Message>) -> Self {
        Self {
            model: model.into(),
            messages,
            ..Default::default()
        }
    }
}

/// One chat message. Role-dependent fields are all optional on the wire.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    /// Serialized as `null` (not skipped) so a tool-call turn keeps the key.
    pub content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<ToolCall>>,
    /// Set on a `role: "tool"` message to bind the result to its call.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl Message {
    pub fn system(content: impl Into<String>) -> Self {
        Self {
            role: Role::System,
            content: Some(content.into()),
            tool_calls: None,
            tool_call_id: None,
            name: None,
        }
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: Role::User,
            content: Some(content.into()),
            tool_calls: None,
            tool_call_id: None,
            name: None,
        }
    }

    pub fn assistant(content: impl Into<String>) -> Self {
        Self {
            role: Role::Assistant,
            content: Some(content.into()),
            tool_calls: None,
            tool_call_id: None,
            name: None,
        }
    }

    /// A `tool` result message keyed back to its originating call.
    pub fn tool_result(tool_call_id: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: Role::Tool,
            content: Some(content.into()),
            tool_calls: None,
            tool_call_id: Some(tool_call_id.into()),
            name: None,
        }
    }
}

/// Chat roles. Serialized lowercase (`system`/`user`/`assistant`/`tool`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    System,
    User,
    Assistant,
    Tool,
}

/// A tool the model may call — currently only `type: "function"`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tool {
    #[serde(rename = "type")]
    pub kind: String,
    pub function: FunctionDef,
}

impl Tool {
    pub fn function(
        name: impl Into<String>,
        description: impl Into<String>,
        parameters: serde_json::Value,
    ) -> Self {
        Self {
            kind: "function".to_string(),
            function: FunctionDef {
                name: name.into(),
                description: Some(description.into()),
                parameters,
            },
        }
    }
}

/// The schema half of a function tool.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FunctionDef {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// JSON Schema for the function arguments.
    pub parameters: serde_json::Value,
}

/// `response_format` discriminated on `type`.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ResponseFormat {
    /// `{"type":"json_object"}` — free-form JSON.
    JsonObject,
    /// `{"type":"json_schema","json_schema":{...}}` — strict schema.
    JsonSchema { json_schema: JsonSchemaSpec },
}

/// The `json_schema` payload of a strict structured-output request.
#[derive(Debug, Clone, Serialize)]
pub struct JsonSchemaSpec {
    pub name: String,
    pub strict: bool,
    pub schema: serde_json::Value,
}

/// The tier that actually served a request, echoed back by OpenRouter as a
/// top-level `service_tier` response field. A `flex`/`priority` ask silently
/// falls back to `default` (standard billing) on providers without tier
/// support, so this echo is the only signal that the requested discount or
/// speed-up really applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServedTier {
    Default,
    Flex,
    Priority,
}

impl ServedTier {
    /// Whether this served tier is the one the request asked for.
    pub fn satisfies(self, requested: crate::model::ServiceTier) -> bool {
        use crate::model::ServiceTier;
        matches!(
            (self, requested),
            (ServedTier::Flex, ServiceTier::Flex) | (ServedTier::Priority, ServiceTier::Priority)
        )
    }
}

/// Deserialize the `service_tier` echo leniently: `null`, a missing field, or an
/// unknown tier name all become `None` rather than failing the response parse.
fn de_served_tier<'de, D>(deserializer: D) -> std::result::Result<Option<ServedTier>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = Option::<String>::deserialize(deserializer)?;
    Ok(raw.as_deref().and_then(|s| match s {
        "default" => Some(ServedTier::Default),
        "flex" => Some(ServedTier::Flex),
        "priority" => Some(ServedTier::Priority),
        _ => None,
    }))
}

/// Body of a `/chat/completions` response.
#[derive(Debug, Clone, Deserialize)]
pub struct ChatResponse {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    pub choices: Vec<Choice>,
    #[serde(default)]
    pub usage: Option<Usage>,
    /// Tier that actually served the request; `None` when the provider doesn't
    /// support (or doesn't report) service tiers.
    #[serde(default, deserialize_with = "de_served_tier")]
    pub service_tier: Option<ServedTier>,
}

/// One completion choice.
#[derive(Debug, Clone, Deserialize)]
pub struct Choice {
    #[serde(default)]
    pub index: u32,
    pub message: ResponseMessage,
    #[serde(default)]
    pub finish_reason: Option<String>,
}

/// The assistant message inside a choice.
#[derive(Debug, Clone, Deserialize)]
pub struct ResponseMessage {
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub tool_calls: Option<Vec<ToolCall>>,
}

/// A single tool call requested by the assistant.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    #[serde(rename = "type", default = "default_tool_call_type")]
    pub kind: String,
    pub function: FunctionCall,
}

fn default_tool_call_type() -> String {
    "function".to_string()
}

/// The function-call payload of a [`ToolCall`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FunctionCall {
    pub name: String,
    /// The arguments encoded as a JSON **string** (decode with [`Self::parse_args`]).
    pub arguments: String,
}

impl FunctionCall {
    /// Decode `arguments` without using the crate's `Result<T>` alias.
    pub fn parse_args<T: DeserializeOwned>(&self) -> std::result::Result<T, serde_json::Error> {
        serde_json::from_str(&self.arguments)
    }
}

/// Token + cost accounting reported by the API.
///
/// OpenRouter now returns cost inline on every response (the old
/// `usage:{include:true}` toggle is implied), so we always decode it. The mock
/// client and plain OpenAI-compatible endpoints omit the cost fields, which then
/// default to 0.
#[derive(Debug, Clone, Copy, Default, Deserialize)]
pub struct Usage {
    #[serde(default)]
    pub prompt_tokens: u32,
    #[serde(default)]
    pub completion_tokens: u32,
    #[serde(default)]
    pub total_tokens: u32,
    /// USD deducted from the OpenRouter account for this request. On a **BYOK**
    /// request this is only OpenRouter's surcharge — the provider's own charge
    /// (billed to your provider key) lands in `cost_details.upstream_inference_cost`.
    #[serde(default, deserialize_with = "de_f64_lenient")]
    pub cost: f64,
    #[serde(default)]
    pub cost_details: Option<CostDetails>,
    /// The tier that actually served the call. The client copies the response's
    /// top-level `service_tier` echo in here so it travels with the usage record
    /// every agent already returns (the Messages API also nests it here directly).
    #[serde(default, rename = "service_tier", deserialize_with = "de_served_tier")]
    pub served_tier: Option<ServedTier>,
    /// OpenAI/OpenRouter nested breakdown (`prompt_tokens_details`); `cached_tokens`
    /// inside it is the share of `prompt_tokens` served from the provider's
    /// prompt cache (the static system prefix hit). `None` when the endpoint
    /// reports no breakdown.
    #[serde(default)]
    pub prompt_tokens_details: Option<PromptTokensDetails>,
    /// Anthropic-shaped top-level cache-read count (`cache_read_input_tokens`),
    /// for endpoints that report it outside `prompt_tokens_details`.
    #[serde(default)]
    pub cache_read_input_tokens: u32,
}

/// The `usage.cost_details` breakdown OpenRouter returns alongside `cost`.
#[derive(Debug, Clone, Copy, Default, Deserialize)]
pub struct CostDetails {
    /// USD billed directly by the upstream provider — present (non-null) only on
    /// BYOK requests; OpenRouter sends `null` here for its own-key requests.
    #[serde(default, deserialize_with = "de_f64_lenient")]
    pub upstream_inference_cost: f64,
}

/// The `usage.prompt_tokens_details` breakdown OpenAI-compatible endpoints
/// (OpenRouter included) may return alongside the token totals.
#[derive(Debug, Clone, Copy, Default, Deserialize)]
pub struct PromptTokensDetails {
    /// Prompt tokens served from the provider's prompt cache instead of being
    /// processed fresh. This is a subset of `prompt_tokens`, never an addition.
    #[serde(default)]
    pub cached_tokens: u32,
}

impl Usage {
    /// Total USD this request actually costs the user: the OpenRouter charge plus,
    /// for BYOK requests, the upstream provider's own charge. With your own Google
    /// key, `cost` is just OpenRouter's fee and the real spend is the upstream
    /// cost, so both must be summed — using `cost` alone would undercount badly.
    pub fn cost_usd(&self) -> f64 {
        let upstream = self
            .cost_details
            .map(|d| d.upstream_inference_cost)
            .unwrap_or(0.0);
        self.cost + upstream
    }

    /// Prompt tokens served from cache: the nested OpenAI/OpenRouter
    /// `prompt_tokens_details.cached_tokens`, or the Anthropic-shaped
    /// top-level `cache_read_input_tokens` when an endpoint reports only that.
    /// `max` (not sum) so an endpoint reporting both spellings of the same
    /// cache read is not double-counted.
    pub fn cached_tokens(&self) -> u32 {
        self.prompt_tokens_details
            .map_or(0, |d| d.cached_tokens)
            .max(self.cache_read_input_tokens)
    }

    /// Fold another usage record into this running total (saturating token adds,
    /// summed USD). Keeps `cost_usd()` correct across the multiple API calls a
    /// single logical step can make (e.g. the Orchestrator's multi-round tool loop).
    pub fn add(&mut self, other: &Usage) {
        self.cache_read_input_tokens = self
            .cache_read_input_tokens
            .saturating_add(other.cache_read_input_tokens);
        self.prompt_tokens_details = match (self.prompt_tokens_details, other.prompt_tokens_details)
        {
            (Some(a), Some(b)) => Some(PromptTokensDetails {
                cached_tokens: a.cached_tokens.saturating_add(b.cached_tokens),
            }),
            (a, None) => a,
            (None, b) => b,
        };
        self.prompt_tokens = self.prompt_tokens.saturating_add(other.prompt_tokens);
        self.completion_tokens = self
            .completion_tokens
            .saturating_add(other.completion_tokens);
        self.total_tokens = self.total_tokens.saturating_add(other.total_tokens);
        self.cost += other.cost;
        let upstream = self.cost_details.map_or(0.0, |d| d.upstream_inference_cost)
            + other
                .cost_details
                .map_or(0.0, |d| d.upstream_inference_cost);
        if upstream != 0.0 {
            self.cost_details = Some(CostDetails {
                upstream_inference_cost: upstream,
            });
        }
        self.served_tier = self.served_tier.or(other.served_tier);
    }
}

/// Deserialize an `f64` that may arrive as JSON `null` (→ 0.0). OpenRouter sends
/// `upstream_inference_cost: null` on non-BYOK requests, which a plain `f64` would
/// reject and so fail the entire response parse.
fn de_f64_lenient<'de, D>(deserializer: D) -> std::result::Result<f64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Option::<f64>::deserialize(deserializer)?.unwrap_or(0.0))
}

#[cfg(test)]
mod usage_tests {
    use super::*;

    fn approx(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn byok_cost_sums_openrouter_fee_and_upstream() {
        // BYOK response shape: `cost` is OpenRouter's surcharge, the real provider
        // charge is in cost_details.upstream_inference_cost — both must be summed.
        let json = r#"{
            "prompt_tokens": 194,
            "completion_tokens": 2,
            "total_tokens": 196,
            "cost": 0.95,
            "cost_details": { "upstream_inference_cost": 19 }
        }"#;
        let u: Usage = serde_json::from_str(json).unwrap();
        assert_eq!(u.total_tokens, 196);
        assert!(approx(u.cost, 0.95));
        assert!(approx(u.cost_usd(), 19.95));
    }

    #[test]
    fn null_upstream_cost_is_tolerated() {
        // Non-BYOK responses send upstream_inference_cost: null.
        let json = r#"{
            "prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15,
            "cost": 0.0001,
            "cost_details": { "upstream_inference_cost": null }
        }"#;
        let u: Usage = serde_json::from_str(json).unwrap();
        assert!(approx(u.cost_usd(), 0.0001));
    }

    #[test]
    fn absent_cost_defaults_to_zero() {
        // Mock / OpenAI-compatible endpoints omit cost entirely.
        let json = r#"{ "prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2 }"#;
        let u: Usage = serde_json::from_str(json).unwrap();
        assert!(approx(u.cost_usd(), 0.0));
    }

    #[test]
    fn cached_tokens_parse_from_nested_details_and_top_level() {
        let nested: Usage = serde_json::from_str(
            r#"{"prompt_tokens":100,"completion_tokens":5,"total_tokens":105,"prompt_tokens_details":{"cached_tokens":80}}"#,
        )
        .unwrap();
        assert_eq!(nested.cached_tokens(), 80);

        let anthropic: Usage = serde_json::from_str(
            r#"{"prompt_tokens":100,"completion_tokens":5,"total_tokens":105,"cache_read_input_tokens":42}"#,
        )
        .unwrap();
        assert_eq!(anthropic.cached_tokens(), 42);

        // Both spellings of one cache read must not double-count.
        let both: Usage = serde_json::from_str(
            r#"{"prompt_tokens":100,"cache_read_input_tokens":30,"prompt_tokens_details":{"cached_tokens":30}}"#,
        )
        .unwrap();
        assert_eq!(both.cached_tokens(), 30);

        let absent: Usage =
            serde_json::from_str(r#"{"prompt_tokens":1,"total_tokens":1}"#).unwrap();
        assert_eq!(absent.cached_tokens(), 0);
    }

    #[test]
    fn add_sums_cached_tokens_both_spellings() {
        let mut acc = Usage {
            prompt_tokens_details: Some(PromptTokensDetails { cached_tokens: 10 }),
            cache_read_input_tokens: 1,
            ..Usage::default()
        };
        acc.add(&Usage {
            prompt_tokens_details: Some(PromptTokensDetails { cached_tokens: 5 }),
            cache_read_input_tokens: 2,
            ..Usage::default()
        });
        assert_eq!(acc.prompt_tokens_details.unwrap().cached_tokens, 15);
        assert_eq!(acc.cache_read_input_tokens, 3);
        assert_eq!(acc.cached_tokens(), 15);
    }

    #[test]
    fn add_accumulates_tokens_and_cost() {
        let mut acc = Usage::default();
        acc.add(&Usage {
            prompt_tokens: 10,
            completion_tokens: 5,
            total_tokens: 15,
            cost: 0.5,
            cost_details: Some(CostDetails {
                upstream_inference_cost: 2.0,
            }),
            ..Usage::default()
        });
        acc.add(&Usage {
            prompt_tokens: 4,
            completion_tokens: 6,
            total_tokens: 10,
            cost: 0.25,
            cost_details: Some(CostDetails {
                upstream_inference_cost: 3.0,
            }),
            ..Usage::default()
        });
        assert_eq!(acc.total_tokens, 25);
        assert!(approx(acc.cost, 0.75));
        // 0.75 OpenRouter fees + 5.0 upstream.
        assert!(approx(acc.cost_usd(), 5.75));
    }
}

#[cfg(test)]
mod wire_shape_tests {
    use super::*;

    /// KV-cache guarantee: debug attribution now travels beside the request
    /// (a task-local `CallMeta`), so nothing debug-related may serialize.
    #[test]
    fn chat_request_serializes_without_debug_fields() {
        let req = ChatRequest::new("m", vec![Message::user("hi")]);
        let json = serde_json::to_value(&req).unwrap();
        let mut keys: Vec<&str> = json
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(keys, ["messages", "model"], "{json}");
    }
}

#[cfg(test)]
mod service_tier_tests {
    use super::*;
    use crate::model::ServiceTier;

    #[test]
    fn service_tier_omitted_when_unset() {
        let json = serde_json::to_value(ChatRequest::new("m", vec![])).unwrap();
        assert!(json.get("service_tier").is_none());
    }

    #[test]
    fn service_tier_serializes_as_lowercase_string() {
        let req = ChatRequest {
            service_tier: Some(ServiceTier::Priority),
            ..ChatRequest::new("m", vec![])
        };
        let json = serde_json::to_value(req).unwrap();
        assert_eq!(json["service_tier"], "priority");
    }

    fn response_with_tier(tier: &str) -> String {
        format!(
            r#"{{"choices":[{{"index":0,"message":{{"role":"assistant","content":"ok"}},"finish_reason":"stop"}}],"service_tier":{tier}}}"#
        )
    }

    #[test]
    fn served_tier_parses_from_response_echo() {
        let resp: ChatResponse = serde_json::from_str(&response_with_tier(r#""flex""#)).unwrap();
        assert_eq!(resp.service_tier, Some(ServedTier::Flex));
        let resp: ChatResponse = serde_json::from_str(&response_with_tier(r#""default""#)).unwrap();
        assert_eq!(resp.service_tier, Some(ServedTier::Default));
    }

    #[test]
    fn served_tier_tolerates_null_and_unknown_values() {
        let resp: ChatResponse = serde_json::from_str(&response_with_tier("null")).unwrap();
        assert_eq!(resp.service_tier, None);
        let resp: ChatResponse = serde_json::from_str(&response_with_tier(r#""scale""#)).unwrap();
        assert_eq!(resp.service_tier, None);
    }

    #[test]
    fn served_tier_satisfies_only_the_matching_request() {
        assert!(ServedTier::Flex.satisfies(ServiceTier::Flex));
        assert!(ServedTier::Priority.satisfies(ServiceTier::Priority));
        assert!(!ServedTier::Default.satisfies(ServiceTier::Flex));
        assert!(!ServedTier::Flex.satisfies(ServiceTier::Priority));
    }

    #[test]
    fn add_keeps_first_served_tier() {
        let mut acc = Usage::default();
        acc.add(&Usage {
            served_tier: Some(ServedTier::Flex),
            ..Usage::default()
        });
        acc.add(&Usage {
            served_tier: Some(ServedTier::Default),
            ..Usage::default()
        });
        assert_eq!(acc.served_tier, Some(ServedTier::Flex));
    }
}
