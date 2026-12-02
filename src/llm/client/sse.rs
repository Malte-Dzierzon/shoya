//! SSE stream parsing and delta delivery (from `client.rs`; unchanged).

use std::sync::atomic::Ordering;

use serde::Deserialize;

use crate::llm::{ChatResponse, Choice, FunctionCall, ResponseMessage, ServedTier, ToolCall, Usage};
use super::{GONE_410_HINT, LlmError, Result};

/// The caller's stream callback, reachable from a shared capture.
///
/// [`RetryPolicy::drive_while`] builds a fresh future per attempt, so the
/// callback cannot live in the factory closure as a `&mut` — the future would
/// borrow the closure's own captures. Parking it behind a lock lets each
/// attempt make its own callback from a shared reference instead.
pub type DeltaSink<'a> =
    std::sync::Mutex<&'a mut (dyn for<'d> FnMut(StreamDelta<'d>) + Send)>;

pub fn delta_sink<'a>(
    on_delta: &'a mut (dyn for<'d> FnMut(StreamDelta<'d>) + Send),
) -> DeltaSink<'a> {
    std::sync::Mutex::new(on_delta)
}

/// One attempt's callback: records that output escaped, then forwards it.
///
/// The lock is taken per delta and never held across an await, so this stays a
/// plain hand-off rather than a synchronisation point.
pub fn tracking<'a>(
    sink: &'a DeltaSink<'_>,
    emitted: &'a std::sync::atomic::AtomicBool,
) -> impl for<'d> FnMut(StreamDelta<'d>) + Send + 'a {
    move |delta| {
        emitted.store(true, Ordering::Relaxed);
        // Poisoning only means an earlier delta panicked on its way out; the
        // sink itself is still usable, and dropping the rest of the stream
        // would turn one bad delta into a failed chunk.
        let mut sink = sink.lock().unwrap_or_else(|e| e.into_inner());
        (**sink)(delta);
    }
}


/// A streamed fragment: visible answer text or provider-surfaced reasoning.
#[derive(Debug, Clone, Copy)]
pub enum StreamDelta<'a> {
    Content(&'a str),
    Reasoning(&'a str),
}


#[derive(Debug, Deserialize)]
struct ChatStreamChunk {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    choices: Vec<StreamChoice>,
    #[serde(default)]
    usage: Option<Usage>,
    #[serde(default, deserialize_with = "super::super::de_served_tier")]
    service_tier: Option<ServedTier>,
    #[serde(default)]
    error: Option<StreamError>,
}

#[derive(Debug, Deserialize)]
struct StreamChoice {
    #[serde(default)]
    index: u32,
    #[serde(default)]
    delta: StreamDeltaMessage,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct StreamDeltaMessage {
    #[serde(default)]
    role: Option<String>,
    #[serde(default)]
    content: Option<String>,
    /// Provider reasoning; OpenRouter uses `reasoning`, some upstreams use the alias.
    #[serde(default, alias = "reasoning_content")]
    reasoning: Option<String>,
    /// Tool calls arrive as indexed deltas: the first fragment for an index carries
    /// `id` + `function.name`, later fragments append `function.arguments` text.
    #[serde(default)]
    tool_calls: Option<Vec<StreamToolCallDelta>>,
}

#[derive(Debug, Deserialize)]
struct StreamToolCallDelta {
    #[serde(default)]
    index: usize,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    function: Option<StreamFnDelta>,
}

#[derive(Debug, Deserialize)]
struct StreamFnDelta {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    arguments: Option<String>,
}

#[derive(Debug, Deserialize)]
struct StreamError {
    message: String,
}

/// One streamed tool call being accumulated across delta fragments.
#[derive(Debug, Default, Clone)]
struct StreamToolAcc {
    id: String,
    name: String,
    arguments: String,
}

#[derive(Debug, Default)]
pub struct StreamResponse {
    pub(super) content: String,
    tool_calls: Vec<StreamToolAcc>,
    pub(super) usage: Option<Usage>,
    pub(super) id: Option<String>,
    pub(super) model: Option<String>,
    pub(super) role: Option<String>,
    finish_reason: Option<String>,
    service_tier: Option<ServedTier>,
}

impl StreamResponse {
    pub(super) fn into_response(self) -> ChatResponse {
        let mut usage = self.usage;
        if let Some(u) = usage.as_mut()
            && u.served_tier.is_none()
        {
            u.served_tier = self.service_tier;
        }
        // Reassemble accumulated tool-call fragments into whole calls.
        let calls: Vec<ToolCall> = self
            .tool_calls
            .into_iter()
            .enumerate()
            .filter(|(_, a)| !a.name.is_empty() || !a.id.is_empty())
            .map(|(i, a)| ToolCall {
                id: if a.id.is_empty() {
                    format!("call_{i}")
                } else {
                    a.id
                },
                kind: "function".to_string(),
                function: FunctionCall {
                    name: a.name,
                    arguments: if a.arguments.is_empty() {
                        "{}".to_string()
                    } else {
                        a.arguments
                    },
                },
            })
            .collect();
        let tool_calls = (!calls.is_empty()).then_some(calls);
        // Keep `content` null when empty (the wire contract for a tool-call turn).
        let content = (!self.content.is_empty()).then_some(self.content);
        ChatResponse {
            id: self.id,
            model: self.model,
            choices: vec![Choice {
                index: 0,
                message: ResponseMessage {
                    role: self.role,
                    content,
                    tool_calls,
                },
                finish_reason: self.finish_reason,
            }],
            usage,
            service_tier: self.service_tier,
        }
    }
}

pub fn handle_sse_line(
    line: &[u8],
    on_delta: &mut (dyn for<'a> FnMut(StreamDelta<'a>) + Send),
    stream_resp: &mut StreamResponse,
) -> Result<()> {
    let line = String::from_utf8_lossy(line);
    let line = line.trim_end_matches(['\r', '\n']);
    let Some(payload) = line.strip_prefix("data:") else {
        return Ok(());
    };
    let payload = payload.trim_start();
    if payload.is_empty() || payload == "[DONE]" {
        return Ok(());
    }

    let chunk: ChatStreamChunk =
        serde_json::from_str(payload).map_err(|source| LlmError::Api {
            // A line the SSE parser rejects is a truncated delivery from a
            // flaky upstream, not a deterministic schema fault: give it the
            // synthetic status 0 so it retries like any other stream fault.
            status: 0,
            message: format!("SSE stream decode error: {source}"),
        })?;

    if let Some(err) = chunk.error {
        return Err(LlmError::Api {
            status: 0,
            message: err.message,
        });
    }

    if chunk.id.is_some() {
        stream_resp.id = chunk.id;
    }
    if chunk.model.is_some() {
        stream_resp.model = chunk.model;
    }
    if chunk.usage.is_some() {
        stream_resp.usage = chunk.usage;
    }
    if chunk.service_tier.is_some() {
        stream_resp.service_tier = chunk.service_tier;
    }

    for choice in chunk.choices {
        let _ = choice.index;
        if let Some(next_role) = choice.delta.role {
            stream_resp.role = Some(next_role);
        }
        if let Some(next_finish_reason) = choice.finish_reason {
            if next_finish_reason == "error" {
                return Err(LlmError::Api {
                    status: 0,
                    message: "stream ended with finish_reason=error".to_string(),
                });
            }
            stream_resp.finish_reason = Some(next_finish_reason);
        }
        if let Some(reasoning) = choice.delta.reasoning
            && !reasoning.is_empty()
        {
            on_delta(StreamDelta::Reasoning(&reasoning));
        }
        if let Some(delta) = choice.delta.content
            && !delta.is_empty()
        {
            stream_resp.content.push_str(&delta);
            on_delta(StreamDelta::Content(&delta));
        }
        if let Some(deltas) = choice.delta.tool_calls {
            for tc in deltas {
                if stream_resp.tool_calls.len() <= tc.index {
                    stream_resp
                        .tool_calls
                        .resize(tc.index + 1, StreamToolAcc::default());
                }
                let acc = &mut stream_resp.tool_calls[tc.index];
                if let Some(id) = tc.id.filter(|s| !s.is_empty()) {
                    acc.id = id;
                }
                if let Some(f) = tc.function {
                    if let Some(name) = f.name.filter(|s| !s.is_empty()) {
                        acc.name = name;
                    }
                    if let Some(args) = f.arguments {
                        acc.arguments.push_str(&args);
                    }
                }
            }
        }
    }

    Ok(())
}

/// Detect an OpenRouter error envelope (`{"error": {"message", "code", …}}`)
/// returned with an HTTP-success status. Returns `None` for a normal completion
/// (no top-level `error`), so a valid response never false-positives. The `code`
/// becomes the `Api` status when it's a plausible HTTP code, else `0` (treated as
/// a transient stream-style fault, matching the SSE path).
pub fn parse_error_envelope(raw: &str) -> Option<LlmError> {
    #[derive(Deserialize)]
    struct Envelope {
        error: ErrBody,
    }
    #[derive(Deserialize)]
    struct ErrBody {
        #[serde(default)]
        message: Option<String>,
        #[serde(default)]
        code: Option<serde_json::Value>,
    }

    let env: Envelope = serde_json::from_str(raw).ok()?;
    let status = env
        .error
        .code
        .as_ref()
        .and_then(|c| match c {
            serde_json::Value::Number(n) => n.as_u64().and_then(|v| u16::try_from(v).ok()),
            serde_json::Value::String(s) => s.trim().parse::<u16>().ok(),
            _ => None,
        })
        .filter(|s| (100..=599).contains(s))
        .unwrap_or(0);
    let message = env
        .error
        .message
        .filter(|m| !m.trim().is_empty())
        .unwrap_or_else(|| raw.trim().to_string());
    let message = if status == 410 {
        format!("{GONE_410_HINT}: {message}")
    } else {
        message
    };
    Some(LlmError::Api { status, message })
}

/// Read the `Retry-After` header as whole seconds, defaulting to 1.
pub fn parse_retry_after(resp: &reqwest::Response) -> u64 {
    parse_retry_after_headers(resp.headers())
}

pub fn parse_retry_after_headers(headers: &reqwest::header::HeaderMap) -> u64 {
    headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(1)
}

