//! OpenRouter-compatible chat transport (moved verbatim from `super`; behavior unchanged).

use std::sync::atomic::Ordering;

use async_trait::async_trait;
use futures::StreamExt;
use reqwest::StatusCode;

use super::{
    ClientConfig, GONE_410_HINT, IdleGate, LlmClient, LlmError, OPENCODE_SESSION_HEADER, RateRoute,
    Result, SseProgress, StreamDelta, StreamResponse, delta_sink, handle_sse_line,
    normalize_opencode_go_model, parse_429, parse_error_envelope, parse_retry_after_headers,
    reasoning_reject, tracking,
};
use crate::llm::{ChatRequest, ChatResponse, Role};
use crate::model::ServiceTier;

/// Wire payload for a chat request: the struct serialization plus the tier
/// stamp. Reasoning control is whatever the caller set — `Effort::Off` means
/// the `reasoning` param is simply absent, never a `"none"` placeholder, since
/// gateways like OpenCode Go reject unknown values.
fn payload_error(source: serde_json::Error) -> LlmError {
    LlmError::Parse {
        target: "ChatRequest",
        source,
        raw: String::new(),
    }
}

/// Serialize the request once; a failure surfaces instead of silently
/// sending a `null` body.
fn serialize_request(req: &ChatRequest) -> Result<serde_json::Value> {
    serde_json::to_value(req).map_err(payload_error)
}

/// Wire payload: the struct serialization plus the tier/stream stamps applied
/// to the resulting map, so no deep clone of the request is needed. Reasoning
/// control is whatever the caller set — `Effort::Off` means the `reasoning`
/// param is simply absent, never a `"none"` placeholder, since gateways like
/// OpenCode Go reject unknown values.
fn wire_payload(
    req: &ChatRequest,
    tier: Option<ServiceTier>,
    stream: bool,
) -> Result<serde_json::Value> {
    let mut value = serialize_request(req)?;
    if let serde_json::Value::Object(map) = &mut value {
        if tier.is_some() && req.service_tier.is_none() {
            let stamped = serde_json::to_value(tier).map_err(payload_error)?;
            map.insert("service_tier".to_string(), stamped);
        }
        if stream {
            map.insert("stream".to_string(), serde_json::Value::from(true));
        }
    }
    Ok(value)
}

/// Strict minimal payload for the single retry after an HTTP 400: only
/// `model`, `messages`, `stream` and `max_tokens` survive. Any extra field —
/// temperature, reasoning controls, tools, tiers — may be the rejected one, so
/// all of them go. Derived from the one serialization by retaining keys.
fn minimal_payload(req: &ChatRequest, stream: bool) -> Result<serde_json::Value> {
    let mut value = serialize_request(req)?;
    if let serde_json::Value::Object(map) = &mut value {
        map.retain(|key, _| matches!(key.as_str(), "model" | "messages" | "max_tokens"));
        if stream {
            map.insert("stream".to_string(), serde_json::Value::from(true));
        } else if let Some(stream) = req.stream {
            map.insert("stream".to_string(), serde_json::Value::from(stream));
        }
    }
    Ok(value)
}

fn api_message(status: u16, bytes: &[u8]) -> String {
    let raw = body_text(bytes);
    let detail = extract_error_message(&raw);
    if status == 410 {
        return match detail {
            Some(d) => format!("{GONE_410_HINT}: {d}"),
            None => GONE_410_HINT.to_string(),
        };
    }
    const CAP: usize = 2000;
    let msg = detail.unwrap_or(raw);
    if msg.len() > CAP {
        // `floor_char_boundary` is stable; fall back to the raw cut on the
        // (unreachable) non-boundary remainder.
        let mut end = CAP;
        while !msg.is_char_boundary(end) {
            end -= 1;
        }
        format!("{}…", &msg[..end])
    } else {
        msg
    }
}

/// Pull the human-readable `"message"` out of an error JSON body.
fn extract_error_message(raw: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(raw).ok()?;
    let msg = v
        .get("error")
        .and_then(|e| e.get("message").or(Some(e)))
        .or_else(|| v.get("message"))?;
    match msg {
        serde_json::Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        _ => None,
    }
}

/// Optional duration in wire-log shorthand (`1.2s`, `none` when absent).
fn fmt_secs(d: Option<std::time::Duration>) -> String {
    match d {
        Some(d) => format!("{:.1}s", d.as_secs_f64()),
        None => "none".to_string(),
    }
}

/// Live OpenRouter chat client over reqwest + rustls.
pub struct OpenRouterClient {
    pub(super) http: reqwest::Client,
    /// Stream transport without a total timeout: chapter-scale output takes
    /// minutes, so streams are governed by the per-chunk idle watchdog
    /// (`stream_idle`) instead of the wall-clock `timeout`. The connect and
    /// header phases are still bounded: `connect_timeout` on the builder
    /// and a `min(first_token, timeout)` wrap around send + classification
    /// in `send_stream_once` (a server that accepts but never answers used
    /// to park the attempt before `IdleGate` existed).
    http_stream: reqwest::Client,
    pub(super) cfg: ClientConfig,
}

impl OpenRouterClient {
    pub fn new(cfg: ClientConfig) -> Result<Self> {
        let http = reqwest::Client::builder().timeout(cfg.timeout).build()?;
        let http_stream = reqwest::Client::builder()
            .connect_timeout(cfg.first_token.min(cfg.timeout))
            .build()?;
        Ok(Self {
            http,
            http_stream,
            cfg,
        })
    }

    /// Classify one 429 and build its error: the `limit_source` marker in the
    /// body decides the route. FreeTier/`Unknown` feed the central gate; an
    /// upstream-shared-pool 429 skips the gate on purpose so the failover
    /// attempt on this same endpoint is not blocked by the 429 it is
    /// escaping. The retry driver surfaces failover 429s at once — they
    /// never hold or burn budget on this lane.
    fn note_429(
        &self,
        headers: &reqwest::header::HeaderMap,
        raw: &str,
        message: String,
        retry_after: u64,
        url: &str,
        provider: &'static str,
    ) -> LlmError {
        let (source, reset) = parse_429(headers, raw);
        let route = super::rate_limit::scheduler_for(&self.cfg.base_url)
            .note_rate_limited_with_source(source, reset, retry_after);
        let wait_secs = match route {
            RateRoute::Hold { wait_secs } => wait_secs,
            RateRoute::Failover => retry_after,
        };
        crate::debug::wire::append(&format!(
            "◉ {provider} {url} 429 (retry_after={retry_after}s, source={}, applied_wait={wait_secs}s)",
            source.as_str(),
        ));
        LlmError::rate_limited_with_source(retry_after, message, source, reset)
    }

    fn transport_error(&self, ctx: &WireCtx, source: reqwest::Error) -> LlmError {
        crate::debug::wire::append(&format!(
            "✕ {} {} send failed: {source}",
            ctx.provider, ctx.url
        ));
        LlmError::Transport(source)
    }

    /// Send one POST (stream or not) with the single 400-minimal-payload
    /// retry. A 400 means the endpoint rejected *something* in the payload —
    /// but the body rarely says which field, so instead of guessing, retry
    /// once with the strict minimal payload (model/messages/stream/
    /// max_tokens only), then proceed with that answer.
    async fn send_preflight(
        &self,
        http: &reqwest::Client,
        req: &ChatRequest,
        stream: bool,
        ctx: &WireCtx,
    ) -> Result<reqwest::Response> {
        let mut resp = self
            .request_builder_with(http, req, false, stream)?
            .send()
            .await
            .map_err(|source| self.transport_error(ctx, source))?;
        if resp.status() == StatusCode::BAD_REQUEST {
            let body = Self::recv_body(resp, ctx).await;
            let message = match body {
                Ok((s, _, bytes)) => api_message(s.as_u16(), &bytes),
                Err(fault) => fault.describe(),
            };
            // Learn the rejection at this same detection moment (the 400
            // status, exactly as today for the minimal retry): the error
            // text is not parsed for the verdict, so a gateway that only
            // names `unsupported_parameter` without the field still teaches
            // the route. Only a request that actually carried `reasoning`
            // can teach it — a 400 without the field says nothing about it.
            if req.reasoning.is_some() {
                reasoning_reject::note_reasoning_rejected(&self.cfg.base_url, &req.model);
            }
            crate::debug::wire::append(&format!(
                "↩ {} {} HTTP 400 ({message}), retrying once with a minimal payload",
                ctx.provider, ctx.url
            ));
            resp = self
                .request_builder_with(http, req, true, stream)?
                .send()
                .await
                .map_err(|source| self.transport_error(ctx, source))?;
        }
        Ok(resp)
    }

    /// Classify an error status shared by both transports: 429 extracts the
    /// `Retry-After` seconds and feeds the scheduler/failover routing, other
    /// non-success statuses become [`LlmError::Api`]. Success passes through.
    async fn classify_error_status(
        &self,
        resp: reqwest::Response,
        ctx: &WireCtx,
    ) -> Result<reqwest::Response> {
        let status = resp.status();
        if status == StatusCode::TOO_MANY_REQUESTS {
            let headers = resp.headers().clone();
            let retry_after = parse_retry_after_headers(&headers);
            // Read the body first: the limit_source marker inside decides
            // whether this 429 waits (free-tier) or fails over (upstream).
            let (raw, message) = match Self::recv_body(resp, ctx).await {
                Ok((_, _, bytes)) => (body_text(&bytes), api_message(429, &bytes)),
                Err(fault) => (String::new(), fault.describe()),
            };
            return Err(self.note_429(
                &headers,
                &raw,
                message,
                retry_after,
                &ctx.url,
                ctx.provider,
            ));
        }
        if !status.is_success() {
            let body = Self::recv_body(resp, ctx).await;
            let (status_code, message) = match body {
                Ok((status, _, bytes)) => (status.as_u16(), api_message(status.as_u16(), &bytes)),
                Err(fault) => (fault.status.as_u16(), fault.describe()),
            };
            return Err(LlmError::Api {
                status: status_code,
                message,
            });
        }
        Ok(resp)
    }

    /// Issue one POST and classify the response; 429 extracts the `Retry-After` seconds.
    ///
    /// Status line and response headers hit the wire-debug log before any
    /// decoder runs, and a body that dies mid-transfer surfaces as
    /// [`LlmError::BodyDecode`] with status, headers and the raw bytes that
    /// did arrive — never a bare `error decoding response body`.
    pub(super) async fn send_once(&self, req: &ChatRequest) -> Result<ChatResponse> {
        // M6: honor the central per-provider Retry-After gate before every
        // attempt so concurrent workers back off together (no retry storm).
        super::rate_limit::scheduler_for(&self.cfg.base_url)
            .wait_retry_gate()
            .await;
        let url = self.cfg.endpoint();
        let ctx = WireCtx::of(&url, req);
        ctx.log_request(&self.cfg);
        let sent_at = std::time::Instant::now();

        let resp = self.send_preflight(&self.http, req, false, &ctx).await?;
        let resp = self.classify_error_status(resp, &ctx).await?;

        let (_, _, bytes) = Self::recv_body(resp, &ctx)
            .await
            .map_err(|fault| fault.into_decode_error())?;
        let raw = body_text(&bytes);

        // OpenRouter can answer HTTP 200 with an error envelope ({"error": {…}})
        // rather than a completion — typically an upstream provider failure. Detect
        // that shape so it surfaces as a real `Api` error (and is classified for the
        // content-policy / transient retry paths) instead of an opaque "missing
        // field `choices`" parse failure. Mirrors the SSE path's `chunk.error`.
        if let Some(err) = parse_error_envelope(&raw) {
            return Err(err);
        }

        let mut parsed: ChatResponse =
            serde_json::from_str(&raw).map_err(|source| LlmError::Parse {
                target: "ChatResponse",
                source,
                raw: raw.clone(),
            })?;

        if parsed.choices.is_empty() {
            return Err(LlmError::EmptyChoices);
        }

        // Carry the top-level service-tier echo on the usage record, which is the
        // only part of the response the agents pass back up to the pipeline.
        if let Some(usage) = parsed.usage.as_mut()
            && usage.served_tier.is_none()
        {
            usage.served_tier = parsed.service_tier;
        }

        // Total latency plus whether the response carried reasoning fields
        // (bool only — never body bytes beyond the existing 2KB error cap).
        crate::debug::wire::append(&format!(
            "✓ {} {url} model={} latency={:.1}s reasoning_fields={}",
            ctx.provider,
            ctx.model,
            sent_at.elapsed().as_secs_f64(),
            raw.contains("\"reasoning\""),
        ));

        crate::llm::metering::record_response(req, parsed.usage.as_ref());

        Ok(parsed)
    }

    /// Read a full response body through the byte stream (rather than
    /// `resp.bytes()`/`resp.text()`) so a transfer that dies mid-body still
    /// yields the status, headers and partial bytes for the debug log and the
    /// error. The response head is logged before the first byte is read.
    async fn recv_body(
        resp: reqwest::Response,
        ctx: &WireCtx,
    ) -> std::result::Result<(StatusCode, reqwest::header::HeaderMap, Vec<u8>), Box<BodyFault>>
    {
        let status = resp.status();
        let headers = resp.headers().clone();
        crate::debug::wire::log_head(ctx.provider, &ctx.url, status, &headers);
        let mut buf = Vec::new();
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            match chunk {
                Ok(bytes) => buf.extend_from_slice(&bytes),
                Err(source) => {
                    let total = buf.len();
                    let fault = Box::new(BodyFault {
                        status,
                        headers,
                        partial: buf,
                        total,
                        source,
                    });
                    fault.log(ctx);
                    return Err(fault);
                }
            }
        }
        Ok((status, headers, buf))
    }

    async fn send_stream_once(
        &self,
        req: &ChatRequest,
        on_delta: &mut (dyn for<'a> FnMut(StreamDelta<'a>) + Send),
    ) -> Result<ChatResponse> {
        // M6: same central gate for streaming attempts.
        super::rate_limit::scheduler_for(&self.cfg.base_url)
            .wait_retry_gate()
            .await;
        let url = self.cfg.endpoint();
        let ctx = WireCtx::of(&url, req);
        ctx.log_request(&self.cfg);
        let sent_at = std::time::Instant::now();

        // Header phase bound: connect is capped on the builder, and
        // send + error classification (including reading an error body)
        // run under `min(first_token, timeout)` — an endpoint that accepts
        // but never sends headers previously parked here forever, before
        // the body `IdleGate` could exist. A lapse is the existing
        // retryable `StreamStall` shape (status 0 = no headers seen).
        let header_budget = self.cfg.first_token.min(self.cfg.timeout);
        let resp = match tokio::time::timeout(header_budget, async {
            let resp = self
                .send_preflight(&self.http_stream, req, true, &ctx)
                .await?;
            self.classify_error_status(resp, &ctx).await
        })
        .await
        {
            Ok(resp) => resp?,
            Err(_) => {
                crate::debug::wire::append(&format!(
                    "✕ {} {} stream header phase timed out after {}s (status 0)",
                    ctx.provider,
                    ctx.url,
                    header_budget.as_secs()
                ));
                return Err(LlmError::StreamStall {
                    status: 0,
                    headers: String::new(),
                    total_bytes: 0,
                    idle_secs: header_budget.as_secs(),
                });
            }
        };
        let status = resp.status();

        let headers = resp.headers().clone();
        crate::debug::wire::log_head(ctx.provider, &ctx.url, status, &headers);
        let mut bytes = resp.bytes_stream();
        let mut line_buf: Vec<u8> = Vec::new();
        let mut total = 0usize;
        let mut stream_resp = StreamResponse::default();
        // Split TTFT (send → first real content) from reasoning time (only
        // thinking deltas so far): a gateway default could silently think even
        // at zero effort, and the two numbers tell that apart.
        let mut first_content_at: Option<std::time::Instant> = None;
        let mut first_think_at: Option<std::time::Instant> = None;
        let mut timed = |delta: StreamDelta<'_>| {
            match delta {
                StreamDelta::Content(t) if !t.is_empty() && first_content_at.is_none() => {
                    first_content_at = Some(std::time::Instant::now());
                }
                StreamDelta::Reasoning(t)
                    if !t.is_empty() && first_content_at.is_none() && first_think_at.is_none() =>
                {
                    first_think_at = Some(std::time::Instant::now());
                }
                _ => {}
            }
            on_delta(delta);
        };
        // Content-gated idle watchdog, not the wall-clock `timeout`: a
        // stream producing content may run for minutes, but keep-alive
        // bytes alone (SSE comments, empty deltas) do not reset it — a
        // provider trickling only those trips here as a retryable stall
        // instead of holding the chapter watchdog hostage. Before the
        // first content the tighter first-token budget applies (35 s
        // default); a role-only first chunk counts once as the start
        // signal and switches the budget to the 90 s stream-idle window.
        let mut idle = IdleGate::new(self.cfg.first_token, self.cfg.stream_idle);
        loop {
            let wait = idle.remaining().unwrap_or(std::time::Duration::ZERO);
            let chunk = match tokio::time::timeout(wait, bytes.next()).await {
                Err(_) => {
                    crate::debug::wire::log_stream_stall(
                        ctx.provider,
                        &ctx.url,
                        status,
                        &headers,
                        total,
                        idle.idle_secs(),
                    );
                    return Err(LlmError::StreamStall {
                        status: status.as_u16(),
                        headers: crate::debug::wire::headers_summary(&headers),
                        total_bytes: total,
                        idle_secs: idle.idle_secs(),
                    });
                }
                Ok(chunk) => chunk,
            };
            let Some(chunk) = chunk else { break };
            match chunk {
                Ok(c) => {
                    total += c.len();
                    line_buf.extend_from_slice(&c);
                }
                Err(source) => {
                    let fault = BodyFault {
                        status,
                        headers,
                        partial: line_buf,
                        total,
                        source,
                    };
                    fault.log(&ctx);
                    return Err(fault.into_decode_error());
                }
            }
            let mut start = 0;
            while let Some(rel) = line_buf[start..].iter().position(|b| *b == b'\n') {
                let end = start + rel + 1;
                match handle_sse_line(&line_buf[start..end], &mut timed, &mut stream_resp)? {
                    SseProgress::Content => idle.on_content(),
                    SseProgress::Start => idle.on_start(),
                    SseProgress::None => {}
                }
                start = end;
            }
            line_buf.drain(..start);
        }

        if !line_buf.is_empty() {
            handle_sse_line(&line_buf, &mut timed, &mut stream_resp)?;
        }

        // First-content-token time vs reasoning-only time (bool/timings only —
        // never deltas or bodies).
        let think = match (first_think_at, first_content_at) {
            (Some(r), Some(c)) => c.duration_since(r),
            (Some(r), None) => r.elapsed(),
            (None, _) => std::time::Duration::ZERO,
        };
        crate::debug::wire::append(&format!(
            "✓ {} {url} model={} ttft={} think={:.1}s",
            ctx.provider,
            ctx.model,
            fmt_secs(first_content_at.map(|t| t.duration_since(sent_at))),
            think.as_secs_f64(),
        ));

        let resp = stream_resp.into_response();
        crate::llm::metering::record_response(req, resp.usage.as_ref());
        Ok(resp)
    }

    pub(super) fn request_builder_with(
        &self,
        http: &reqwest::Client,
        req: &ChatRequest,
        minimal: bool,
        stream: bool,
    ) -> Result<reqwest::RequestBuilder> {
        let post = http
            .post(self.cfg.endpoint())
            .bearer_auth(&self.cfg.api_key);

        // Stamp the configured service tier unless the caller already set one.
        // The minimal retry drops it along with every other extra field.
        let tier = match (self.cfg.service_tier, req.service_tier) {
            (Some(tier), None) => Some(tier),
            _ => None,
        };
        let mut payload = if minimal {
            minimal_payload(req, stream)?
        } else {
            wire_payload(req, tier, stream)?
        };
        // Route already known to reject `reasoning`: omit the field up
        // front instead of paying a discarded 400 roundtrip per call. Only
        // `reasoning` goes — the rest of the full payload (tier, tools,
        // temperature) stays, unlike the minimal retry's scorched earth.
        if !minimal
            && req.reasoning.is_some()
            && reasoning_reject::reasoning_rejected(&self.cfg.base_url, &req.model)
            && let serde_json::Value::Object(map) = &mut payload
        {
            map.remove("reasoning");
        }
        // Zen Go exact-matches bare ids; drop an `opencode-go/` picker
        // prefix before it can draw the "isn't included" 400 (also on the
        // minimal retry, which re-derives the payload from `req`).
        if let serde_json::Value::Object(map) = &mut payload
            && let Some(serde_json::Value::String(model)) = map.get_mut("model")
        {
            *model = normalize_opencode_go_model(&self.cfg.base_url, model).to_string();
        }
        let mut builder = post.json(&payload);

        if let Some(referer) = &self.cfg.referer {
            builder = builder.header("HTTP-Referer", referer);
        }
        if let Some(title) = &self.cfg.title {
            builder = builder.header("X-Title", title);
        }
        // Zen Go routes on this header; only set for opencode.ai endpoints.
        if let Some(session) = &self.cfg.opencode_session {
            builder = builder.header(OPENCODE_SESSION_HEADER, session);
        }

        Ok(builder)
    }
}

#[async_trait]
impl LlmClient for OpenRouterClient {
    fn scheduler_key(&self) -> String {
        self.cfg.base_url.clone()
    }

    async fn chat(&self, req: &ChatRequest) -> Result<ChatResponse> {
        self.cfg
            .send_policy()
            .drive(|| Box::pin(self.send_once(req)))
            .await
    }

    async fn chat_stream(
        &self,
        req: &ChatRequest,
        on_delta: &mut (dyn for<'a> FnMut(StreamDelta<'a>) + Send),
    ) -> Result<ChatResponse> {
        // Track whether any delta reached the caller: a stream error after partial
        // output can't be replayed here without double-feeding the field-stream
        // parser, so that case is left to the pipeline (the partial-stream path).
        let emitted = std::sync::atomic::AtomicBool::new(false);
        let sink = delta_sink(on_delta);
        self.cfg
            .send_policy()
            .drive_while(
                || {
                    Box::pin(async {
                        let mut tracked = tracking(&sink, &emitted);
                        self.send_stream_once(req, &mut tracked).await
                    })
                },
                || !emitted.load(Ordering::Relaxed),
            )
            .await
    }
}

/// Provider label inferred from the endpoint URL for wire-debug logging.
fn provider_label(url: &str) -> &'static str {
    if url.contains("opencode.ai") {
        "opencode-go"
    } else if url.contains("openrouter.ai") {
        "openrouter"
    } else if url.contains("tokenrouter") {
        "tokenrouter"
    } else if url.contains("googleapis.com") {
        "google"
    } else if url.contains("api.cloudflare.com") {
        "cloudflare"
    } else {
        "custom"
    }
}

/// Request context attached to every wire-debug log line.
struct WireCtx {
    provider: &'static str,
    url: String,
    model: String,
    roles: String,
}

impl WireCtx {
    fn of(url: &str, req: &ChatRequest) -> Self {
        let mut roles = String::new();
        for m in &req.messages {
            if !roles.is_empty() {
                roles.push('>');
            }
            roles.push_str(match m.role {
                Role::System => "sys",
                Role::User => "usr",
                Role::Assistant => "asst",
                Role::Tool => "tool",
            });
        }
        Self {
            provider: provider_label(url),
            url: url.to_string(),
            model: req.model.clone(),
            roles,
        }
    }

    fn log_request(&self, cfg: &ClientConfig) {
        if !crate::debug::enabled() {
            return;
        }
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(
            reqwest::header::CONTENT_TYPE,
            reqwest::header::HeaderValue::from_static("application/json"),
        );
        if let Some(referer) = &cfg.referer
            && let Ok(v) = reqwest::header::HeaderValue::from_str(referer)
        {
            headers.insert(reqwest::header::REFERER, v);
        }
        if let Some(title) = &cfg.title
            && let Ok(v) = reqwest::header::HeaderValue::from_str(title)
        {
            headers.insert("x-title", v);
        }
        if let Some(session) = &cfg.opencode_session
            && let Ok(v) = reqwest::header::HeaderValue::from_str(session)
        {
            headers.insert(OPENCODE_SESSION_HEADER, v);
        }
        // Only the last 4 chars ever reach the log (mask_authorization), so
        // build the header from the tail instead of materialising the secret.
        let tail: String = cfg
            .api_key
            .chars()
            .rev()
            .take(4)
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        if let Ok(v) = reqwest::header::HeaderValue::from_str(&format!("Bearer {tail}")) {
            headers.insert(reqwest::header::AUTHORIZATION, v);
        }
        crate::debug::wire::log_request(
            self.provider,
            &self.url,
            &self.model,
            &self.roles,
            &headers,
        );
    }
}

/// A body transfer that died mid-flight: status + headers survived, `partial`
/// holds the still-undrained tail while `total` counts every byte that arrived
/// (stream parsers drain as they go, so the tail alone understates progress).
struct BodyFault {
    status: StatusCode,
    headers: reqwest::header::HeaderMap,
    partial: Vec<u8>,
    total: usize,
    source: reqwest::Error,
}

impl BodyFault {
    fn log(&self, ctx: &WireCtx) {
        crate::debug::wire::log_body_fault(
            ctx.provider,
            &ctx.url,
            self.status,
            &self.headers,
            &self.partial,
            self.total,
            &self.source,
        );
    }

    /// One-line summary for error payloads: status, headers and the raw
    /// bytes that did arrive (snipped), so the Activity log shows the true
    /// cause instead of swallowing it.
    fn describe(&self) -> String {
        format!(
            "HTTP {} body unreadable ({}) after {} bytes — headers: {} — raw tail: {}",
            self.status.as_u16(),
            self.source,
            self.total,
            crate::debug::wire::headers_summary(&self.headers),
            crate::debug::wire::snippet(&self.partial),
        )
    }

    fn into_decode_error(self) -> LlmError {
        LlmError::BodyDecode {
            status: self.status.as_u16(),
            headers: crate::debug::wire::headers_summary(&self.headers),
            raw: crate::debug::wire::snippet(&self.partial),
            raw_len: self.partial.len(),
            total: self.total,
            source: self.source,
        }
    }
}

/// Best-effort body text: UTF-8 lossy rather than failing the whole call on
/// one stray byte (the strict JSON parse afterwards still rejects garbage).
fn body_text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}
