//! SSE stream parsing and delta delivery (from `client.rs`; unchanged).

use std::sync::atomic::Ordering;

use serde::Deserialize;

use super::{GONE_410_HINT, LlmError, Result};
use crate::llm::{
    ChatResponse, Choice, FunctionCall, ResponseMessage, ServedTier, ToolCall, Usage,
};

/// The caller's stream callback, reachable from a shared capture.
///
/// [`RetryPolicy::drive_while`] builds a fresh future per attempt, so the
/// callback cannot live in the factory closure as a `&mut` — the future would
/// borrow the closure's own captures. Parking it behind a lock lets each
/// attempt make its own callback from a shared reference instead.
pub type DeltaSink<'a> = std::sync::Mutex<&'a mut (dyn for<'d> FnMut(StreamDelta<'d>) + Send)>;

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

/// What one handled SSE line contributed to stream progress.
///
/// Only [`SseProgress::Content`] (and the one-time
/// [`SseProgress::Start`]) may reset the transports' idle watchdog:
/// SSE comments (`:` keep-alives), empty deltas, role-only repeats,
/// usage-only and ping-shaped events prove the connection is alive but
/// not that the model is producing — a provider trickling only those
/// must trip the idle watchdog instead of holding the stream open
/// forever (the keep-alive-only stall that used to surface as a silent
/// chapter-watchdog death long past the idle window).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SseProgress {
    /// No payload: comment, empty/`[DONE]` data, empty delta, or a
    /// metadata-only event (usage, finish reason, ping).
    None,
    /// Stream-start signal without content (role announcement, a bare
    /// `step.start`): the upstream has begun generating. Counted once
    /// per stream by [`IdleGate`]; repeats reset nothing.
    Start,
    /// Real payload: a non-empty content or reasoning delta, or a
    /// tool-call fragment carrying an id, name or arguments.
    Content,
}

/// Content-gated idle watchdog shared by both stream transports.
///
/// Before the first content the tighter first-token budget applies;
/// a single [`SseProgress::Start`] signal (the usual role-only first
/// chunk) is accepted once as proof generation began and switches the
/// budget to `stream_idle`, but only content resets the clock from
/// then on (`on_start` after content, or a second start, is a no-op).
pub struct IdleGate {
    first_token: std::time::Duration,
    stream_idle: std::time::Duration,
    last_progress: std::time::Instant,
    started: bool,
    saw_content: bool,
}

impl IdleGate {
    pub fn new(first_token: std::time::Duration, stream_idle: std::time::Duration) -> Self {
        Self {
            first_token,
            stream_idle,
            last_progress: std::time::Instant::now(),
            started: false,
            saw_content: false,
        }
    }

    fn budget(&self) -> std::time::Duration {
        if self.started || self.saw_content {
            self.stream_idle
        } else {
            self.first_token.min(self.stream_idle)
        }
    }

    /// Silence still tolerated before the watchdog trips.
    pub fn remaining(&self) -> Option<std::time::Duration> {
        self.budget().checked_sub(self.last_progress.elapsed())
    }

    /// The budget a trip reports as `idle_secs`.
    pub fn idle_secs(&self) -> u64 {
        self.budget().as_secs()
    }

    /// Record a stream-start signal; only the first one counts.
    pub fn on_start(&mut self) {
        if !self.started && !self.saw_content {
            self.started = true;
            self.last_progress = std::time::Instant::now();
        }
    }

    /// Record a content payload: resets the idle clock.
    pub fn on_content(&mut self) {
        self.saw_content = true;
        self.last_progress = std::time::Instant::now();
    }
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
) -> Result<SseProgress> {
    let line = String::from_utf8_lossy(line);
    let line = line.trim_end_matches(['\r', '\n']);
    let Some(payload) = line.strip_prefix("data:") else {
        return Ok(SseProgress::None);
    };
    let payload = payload.trim_start();
    if payload.is_empty() || payload == "[DONE]" {
        return Ok(SseProgress::None);
    }

    let chunk: ChatStreamChunk = serde_json::from_str(payload).map_err(|source| LlmError::Api {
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

    let mut progress = SseProgress::None;
    for choice in chunk.choices {
        let _ = choice.index;
        if let Some(next_role) = choice.delta.role {
            stream_resp.role = Some(next_role);
            if progress == SseProgress::None {
                progress = SseProgress::Start;
            }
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
            progress = SseProgress::Content;
            on_delta(StreamDelta::Reasoning(&reasoning));
        }
        if let Some(delta) = choice.delta.content
            && !delta.is_empty()
        {
            progress = SseProgress::Content;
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
                    progress = SseProgress::Content;
                    acc.id = id;
                }
                if let Some(f) = tc.function {
                    if let Some(name) = f.name.filter(|s| !s.is_empty()) {
                        progress = SseProgress::Content;
                        acc.name = name;
                    }
                    if let Some(args) = f.arguments {
                        if !args.is_empty() {
                            progress = SseProgress::Content;
                        }
                        acc.arguments.push_str(&args);
                    }
                }
            }
        }
    }

    Ok(progress)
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

#[cfg(test)]
mod tranche_one_tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    fn drive(lines: &[&str]) -> (StreamResponse, Vec<String>, Vec<String>) {
        let mut resp = StreamResponse::default();
        let mut content = Vec::new();
        let mut reasoning = Vec::new();
        {
            let mut on_delta = |d: StreamDelta<'_>| match d {
                StreamDelta::Content(c) => content.push(c.to_string()),
                StreamDelta::Reasoning(r) => reasoning.push(r.to_string()),
            };
            for line in lines {
                handle_sse_line(line.as_bytes(), &mut on_delta, &mut resp).unwrap();
            }
        }
        (resp, content, reasoning)
    }

    #[test]
    fn content_and_role_accumulate_across_lines() {
        let (resp, content, reasoning) = drive(&[
            ": keep-alive",
            "data: {\"id\":\"c1\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"Hallo\"}}]}",
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\" Welt\",\"reasoning\":\"leise\"}}]}",
            "data: [DONE]",
        ]);
        assert_eq!(resp.content, "Hallo Welt");
        assert_eq!(resp.id.as_deref(), Some("c1"));
        assert_eq!(resp.model.as_deref(), Some("m"));
        assert_eq!(content, vec!["Hallo".to_string(), " Welt".to_string()]);
        assert_eq!(reasoning, vec!["leise".to_string()]);
    }

    #[test]
    fn stream_errors_and_bad_lines_surface_as_api_zero() {
        let mut resp = StreamResponse::default();
        let mut noop = |_d: StreamDelta<'_>| {};
        let err = handle_sse_line(
            b"data: {\"error\":{\"message\":\"boom\"}}",
            &mut noop,
            &mut resp,
        )
        .unwrap_err();
        assert!(matches!(err, LlmError::Api { status: 0, .. }));
        let err = handle_sse_line(
            b"data: {\"choices\":[{\"finish_reason\":\"error\"}]}",
            &mut noop,
            &mut resp,
        )
        .unwrap_err();
        assert!(matches!(err, LlmError::Api { status: 0, .. }));
        let err = handle_sse_line(b"data: {broken json", &mut noop, &mut resp).unwrap_err();
        assert!(matches!(err, LlmError::Api { status: 0, .. }));
        // Non-data lines and DONE are no-ops.
        assert!(handle_sse_line(b"", &mut noop, &mut resp).is_ok());
        assert!(handle_sse_line(b"data: [DONE]", &mut noop, &mut resp).is_ok());
    }

    #[test]
    fn tool_call_fragments_reassemble_into_whole_calls() {
        let (resp, _, _) = drive(&[
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"t1\",\"function\":{\"name\":\"lookup\"}}]}}]}",
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"q\\\":1}\"}}]}}]}",
        ]);
        let out = resp.into_response();
        let calls = out.choices[0].message.tool_calls.clone().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].id, "t1");
        assert_eq!(calls[0].function.name, "lookup");
        assert_eq!(calls[0].function.arguments, "{\"q\":1}");
        assert_eq!(out.choices[0].message.content, None);
    }

    #[test]
    fn usage_line_lands_on_response() {
        let (resp, _, _) = drive(&[
            "data: {\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":5,\"total_tokens\":15}}",
        ]);
        let usage = resp.usage.unwrap();
        assert_eq!(
            (
                usage.prompt_tokens,
                usage.completion_tokens,
                usage.total_tokens
            ),
            (10, 5, 15)
        );
    }

    #[test]
    fn error_envelope_maps_codes_and_hints() {
        let err = parse_error_envelope("{\"error\":{\"message\":\"slow\",\"code\":429}}").unwrap();
        assert!(matches!(err, LlmError::Api { status: 429, .. }));
        let err =
            parse_error_envelope("{\"error\":{\"message\":\"gone\",\"code\":\"410\"}}").unwrap();
        match err {
            LlmError::Api {
                status: 410,
                message,
            } => assert!(message.contains("410"), "{message}"),
            other => panic!("{other:?}"),
        }
        let err = parse_error_envelope("{\"error\":{\"message\":\"x\",\"code\":9999}}").unwrap();
        assert!(matches!(err, LlmError::Api { status: 0, .. }));
        assert!(parse_error_envelope("{\"choices\":[]}").is_none());
    }

    #[test]
    fn retry_after_header_parses_or_defaults() {
        use reqwest::header::{HeaderMap, HeaderValue};
        let mut headers = HeaderMap::new();
        assert_eq!(parse_retry_after_headers(&headers), 1);
        headers.insert(reqwest::header::RETRY_AFTER, HeaderValue::from_static("7"));
        assert_eq!(parse_retry_after_headers(&headers), 7);
        headers.insert(
            reqwest::header::RETRY_AFTER,
            HeaderValue::from_static("soon"),
        );
        assert_eq!(parse_retry_after_headers(&headers), 1);
    }

    #[test]
    fn delta_sink_helpers_forward_and_mark() {
        let seen = AtomicBool::new(false);
        let mut count = 0usize;
        {
            let mut cb = |_d: StreamDelta<'_>| {
                count += 1;
            };
            let sink = delta_sink(&mut cb);
            let mut fwd = tracking(&sink, &seen);
            fwd(StreamDelta::Content("x"));
        }
        assert_eq!(count, 1);
        assert!(seen.load(Ordering::Relaxed));
    }
}
