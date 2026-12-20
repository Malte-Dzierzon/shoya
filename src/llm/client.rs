//! LLM clients facade: shared types plus the client submodules.
//!
//! The `Result<T>` alias here shadows `std::result::Result` within `crate::llm::*`.

use std::time::Duration;

use async_trait::async_trait;

use crate::model::{AppConfig, ServiceTier};

mod rate_limit;
mod rate_source;
mod retry;
mod sse;
pub(crate) mod wire_flags;

pub use self::rate_limit::{
    Lane, background_guard_timeout, pressure_delay_ms_capped, scheduler_for, translation_guard,
};

#[allow(unused_imports)]
pub use self::rate_limit::{ProviderGuard, ProviderScheduler};
pub use self::rate_source::{
    LimitSource, RateRoute, capped_wait, parse_429, parse_limit_source, parse_reset, route_for,
};

pub use self::retry::RetryPolicy;
#[cfg(test)]
pub use self::wire_flags::opencode_session_id;
pub use self::wire_flags::{
    CLOUDFLARE_WORKERS_AI_BASE_URL_PREFIX, GOOGLE_INTERACTIONS_BASE_URL, OPENCODE_SESSION_HEADER,
    OPENCODEGO_BASE_URL, OPENROUTER_BASE_URL, TOKENROUTER_BASE_URL, lane_label, normalize_endpoint,
};

pub use self::sse::StreamDelta;

/// Shared network-hold backoff for the pipeline layer: pure infrastructure
/// faults wait 5s→60s (+jitter) instead of failing a chapter.
pub use self::retry::network_hold_backoff;
#[cfg(test)]
pub use self::retry::{FLEX_EXTRA_ATTEMPTS, retry_jitter};
/// The one 60 s hold ceiling every gate shares (see `retry::HOLD_MAX_SECS`),
/// plus the per-chunk quota-park bound for windows past that ceiling.
pub use self::retry::{HOLD_MAX_SECS, MAX_QUOTA_PARKS, NETWORK_HOLD_MAX};
pub(super) use self::sse::{
    IdleGate, SseProgress, StreamResponse, delta_sink, handle_sse_line, parse_error_envelope,
    parse_retry_after, parse_retry_after_headers, tracking,
};
pub(crate) use self::wire_flags::{normalize_opencode_go_model, opencode_session_for_url};

use super::{ChatRequest, ChatResponse};

/// All failure modes of the LLM layer.
#[derive(thiserror::Error, Debug)]
pub enum LlmError {
    /// Underlying HTTP/transport failure (connection, TLS, decode, timeout).
    #[error("HTTP transport error: {0}")]
    Transport(#[from] reqwest::Error),

    /// HTTP 429 — rate limited; `retry_after` is the seconds hint present.
    /// `limit_source` classifies *whose* quota ran out (free-tier vs upstream
    /// shared pool) and `reset_after_secs` is the parsed reset hint, when the
    /// 429 carried one. Both are `None` for 429s built without body/header
    /// inspection (older call sites), which route as `Unknown`/header-default.
    #[error("rate limited (retry after {retry_after}s): {message}")]
    RateLimited {
        retry_after: u64,
        message: String,
        limit_source: Option<LimitSource>,
        reset_after_secs: Option<u64>,
    },

    /// Any non-success HTTP status other than 429.
    #[error("API error (status {status}): {message}")]
    Api { status: u16, message: String },

    /// The response carried zero choices.
    #[error("the model returned no choices")]
    EmptyChoices,

    /// Body/stream bytes arrived but could not be decoded (truncated chunked
    /// transfer, dropped connection mid-body, …). Carries the HTTP status, the
    /// response headers and the raw bytes received before the failure so the
    /// true cause survives instead of collapsing into reqwest's bare
    /// `error decoding response body`.
    #[error(
        "HTTP {status} body decode failed ({source}) after {total} bytes; headers: {headers} — raw tail: {raw}"
    )]
    BodyDecode {
        status: u16,
        headers: String,
        raw: String,
        raw_len: usize,
        total: usize,
        #[source]
        source: reqwest::Error,
    },

    /// A stream produced no content past `stream_idle`: keep-alive bytes
    /// alone do not count as progress (see `IdleGate`). Retryable while
    /// nothing escaped; otherwise the pipeline resumes from its
    /// partial-stream path. The content-gated idle watchdog (not the
    /// wall-clock `timeout`) governs streams, because chapter-scale
    /// output legitimately takes minutes.
    #[error(
        "stream stalled: no content for {idle_secs}s after {total_bytes} bytes (status {status}); headers: {headers}"
    )]
    StreamStall {
        status: u16,
        headers: String,
        total_bytes: usize,
        idle_secs: u64,
    },
    /// The non-streaming call exceeded its hard total deadline
    /// (`ClientConfig::timeout`, i.e. `request_timeout_secs`): every wait
    /// inside the call — body waits, holds and retries — counts against
    /// this one budget, so a per-attempt timeout multiplied through the
    /// infra-hold loop fails at the deadline instead of running on.
    /// Streaming calls carry no total deadline (an actively producing
    /// stream is progress, not a stall); the transports' chunk-gap idle
    /// watchdog bounds those instead (`StreamStall`).
    /// Retryable on a verbatim replay, but deliberately not an infra hold:
    /// the endpoint answered, the model was too slow for the budget.
    #[error("request deadline exceeded after {timeout:?}")]
    DeadlineExceeded { timeout: Duration },

    /// A choice came back with empty/`null` content — usually a reasoning model
    /// hitting `finish_reason=length` (its whole token budget went to hidden
    /// reasoning before any answer). Distinct from [`Self::Parse`] so the message
    /// reads as "empty content", not a bogus JSON error on an empty string.
    #[error("the model returned empty content for {target} (finish_reason={finish_reason})")]
    EmptyContent {
        target: &'static str,
        finish_reason: String,
    },

    /// The caller asked this call to stop. Distinct from a failure so a
    /// cancelled sub-agent is reported as cancelled, not as broken.
    #[error("cancelled")]
    Canceled,

    /// A structured response failed to deserialize into the target type.
    #[error("failed to parse {target}: {source} — raw: {raw}")]
    Parse {
        target: &'static str,
        #[source]
        source: serde_json::Error,
        raw: String,
    },
}

impl LlmError {
    /// True when this is a provider **content-policy block** rather than a real
    /// transport/HTTP fault — e.g. Gemini's `PROHIBITED_CONTENT`/`SAFETY`/`RECITATION`
    /// finish reasons, which OpenRouter surfaces as an `Api`/stream error (often
    /// `status 0`). These won't clear on a verbatim replay, so the pipeline retries
    /// them with a de-escalation prompt instead of the generic "retrying" feedback.
    pub fn is_content_policy_block(&self) -> bool {
        let LlmError::Api { message, .. } = self else {
            return false;
        };
        let m = message.to_ascii_uppercase();
        [
            "PROHIBITED_CONTENT",
            "SAFETY",
            "RECITATION",
            "BLOCKLIST",
            "CONTENT_POLICY",
            "CONTENT POLICY",
            "CONTENT_FILTER",
            "CONTENT FILTER",
        ]
        .iter()
        .any(|needle| m.contains(needle))
    }

    /// True for a **transient** error injected into the SSE stream — e.g.
    /// OpenRouter's "JSON error injected into SSE stream", a truncated line the
    /// SSE parser rejects, or a mid-stream `finish_reason=error` from a flaky
    /// upstream provider. These carry the
    /// synthetic `status 0` (a real HTTP fault has a non-zero status) and clear on
    /// a verbatim replay, so [`OpenRouterClient::chat_stream`] retries them once
    /// before the failure reaches the pipeline. A content-policy block also has
    /// `status 0` but is explicitly excluded — it needs the pipeline's
    /// de-escalation retry, not a verbatim replay.
    pub fn is_transient_stream_error(&self) -> bool {
        matches!(self, LlmError::Api { status: 0, .. }) && !self.is_content_policy_block()
    }

    /// The raw body behind a [`LlmError::Parse`] failure, if any.
    pub fn parse_raw(&self) -> Option<&str> {
        match self {
            LlmError::Parse { raw, .. } => Some(raw),
            _ => None,
        }
    }

    /// True for a no-content `finish_reason=length`; replaying usually fails the same way.
    pub fn is_length_truncation(&self) -> bool {
        matches!(
            self,
            LlmError::EmptyContent { finish_reason, .. } if finish_reason == "length"
        )
    }

    /// True for an HTTP 429 / explicit rate-limit fault.
    pub fn is_rate_limited(&self) -> bool {
        matches!(self, LlmError::RateLimited { .. })
    }

    /// Server's `Retry-After` hint in seconds, when the fault carries one.
    /// Feeds the pipeline network-hold so a 429 waits the requested window
    /// (capped by the hold ceiling) instead of the blind 5s floor.
    pub fn retry_after_secs(&self) -> Option<u64> {
        match self {
            LlmError::RateLimited { retry_after, .. } => Some(*retry_after),
            _ => None,
        }
    }

    /// Plain 429 without provider limit-source detail: classifies as
    /// `Unknown` with no reset hint. Keeps call sites that never saw the
    /// 429 body compiling; prefer [`Self::rate_limited_with_source`] where
    /// the body and headers are at hand.
    pub fn rate_limited(retry_after: u64, message: impl Into<String>) -> Self {
        LlmError::RateLimited {
            retry_after,
            message: message.into(),
            limit_source: None,
            reset_after_secs: None,
        }
    }

    /// 429 with a classified limit source and the observed reset hint.
    /// `UpstreamSharedPool` routes to failover (never wait);
    /// `FreeTierPerMinute`/`Unknown` ride the scheduler backoff.
    pub fn rate_limited_with_source(
        retry_after: u64,
        message: impl Into<String>,
        limit_source: LimitSource,
        reset_after_secs: Option<u64>,
    ) -> Self {
        LlmError::RateLimited {
            retry_after,
            message: message.into(),
            limit_source: Some(limit_source),
            reset_after_secs,
        }
    }

    /// Classified 429 source, when the fault carries one.
    pub fn limit_source(&self) -> Option<LimitSource> {
        match self {
            LlmError::RateLimited { limit_source, .. } => *limit_source,
            _ => None,
        }
    }

    /// Parsed reset hint in seconds, when the 429 carried one.
    pub fn reset_after_secs(&self) -> Option<u64> {
        match self {
            LlmError::RateLimited {
                reset_after_secs, ..
            } => *reset_after_secs,
            _ => None,
        }
    }

    /// Long quota window behind this fault, in seconds, when the provider
    /// stated a reset longer than one bounded hold step can honour
    /// ([`retry::HOLD_MAX_SECS`]): the effective hint is the parsed reset
    /// (`reset_after_secs`), falling back to the `Retry-After` header value
    /// — the same precedence `route_for` applies. Past the hold ceiling a
    /// 60 s poll inside the caller's permit repeats the 429 for the whole
    /// window, so the transport surfaces the fault at once and the caller
    /// parks without holding a permit (see `RetryPolicy::drive_inner`).
    /// `None` for short hints (the bounded hold loop stays the remedy),
    /// for upstream-shared-pool 429s (failover, never wait), and for every
    /// non-429 fault.
    pub fn quota_wait_secs(&self) -> Option<u64> {
        let LlmError::RateLimited {
            retry_after,
            reset_after_secs,
            limit_source,
            ..
        } = self
        else {
            return None;
        };
        if matches!(limit_source, Some(LimitSource::UpstreamSharedPool)) {
            return None;
        }
        let effective = reset_after_secs.unwrap_or(*retry_after);
        (effective > retry::HOLD_MAX_SECS).then_some(effective)
    }

    /// True for an upstream-shared-pool 429: the caller must fail over to
    /// the next lane / fallback model at once instead of holding or
    /// retrying this lane. Everything else backs off.
    pub fn is_failover_route(&self) -> bool {
        matches!(
            self,
            LlmError::RateLimited {
                limit_source: Some(LimitSource::UpstreamSharedPool),
                ..
            }
        )
    }

    /// HTTP status behind this fault, when it carries one (M1 5xx accounting).
    pub fn api_status(&self) -> Option<u16> {
        match self {
            LlmError::Api { status, .. }
            | LlmError::BodyDecode { status, .. }
            | LlmError::StreamStall { status, .. } => Some(*status),
            _ => None,
        }
    }

    /// True for a pure infrastructure/network fault — DNS failure, timeout,
    /// connection reset/refused, or HTTP `408`/`429`/`502`/`503`/`504`/`529`.
    /// The request is fine; the endpoint (or the path to it) is down. These
    /// must hold (wait with backoff) rather than fail a chapter, so the
    /// transport retry loop treats them as an unbounded wait, and the
    /// pipeline treats them as a reason to pause rather than abort.
    pub fn is_infra_hold(&self) -> bool {
        match self {
            LlmError::Transport(_) | LlmError::RateLimited { .. } => true,
            LlmError::Api { status, .. } => {
                matches!(status, 408 | 429 | 502 | 503 | 504 | 529)
            }
            _ => false,
        }
    }

    /// True for a fault a verbatim replay might clear — the classifier the
    /// transport-level retry loop uses. Excludes deterministic failures (other
    /// `4xx`, content-policy blocks, empty/parse results). Absorbing these here
    /// keeps the flex tier's frequent transient faults from each burning a
    /// per-chunk pipeline attempt.
    pub fn is_retryable(&self) -> bool {
        match self {
            LlmError::RateLimited { .. }
            | LlmError::Transport(_)
            | LlmError::BodyDecode { .. }
            | LlmError::StreamStall { .. }
            | LlmError::DeadlineExceeded { .. } => true,
            LlmError::Api { status: 0, .. } => self.is_transient_stream_error(),
            LlmError::Api { status, .. } => {
                matches!(
                    status,
                    408 | 425 | 429 | 500 | 502 | 503 | 504 | 520..=524 | 529
                )
            }
            LlmError::EmptyChoices
            | LlmError::EmptyContent { .. }
            | LlmError::Parse { .. }
            | LlmError::Canceled => false,
        }
    }
}

/// LLM-layer result alias. Shadows `std::result::Result` within `crate::llm::*`.
pub type Result<T> = std::result::Result<T, LlmError>;

/// Shared HTTP client settings for provider transports.
#[derive(Debug, Clone)]
pub struct ClientConfig {
    /// Provider base URL (no trailing slash needed).
    pub base_url: String,
    /// Provider API key or bearer token.
    pub api_key: String,
    /// `HTTP-Referer` ranking header (optional).
    pub referer: Option<String>,
    /// `X-Title` ranking header (optional).
    pub title: Option<String>,
    /// Provider request tier stamped onto every request when set (`flex`/`priority`).
    pub service_tier: Option<ServiceTier>,
    /// Per-request timeout.
    pub timeout: Duration,
    /// A stream may run past `timeout` (chapter-scale output takes minutes),
    /// but it must never go without content longer than this: keep-alive
    /// bytes alone do not reset the window (see `IdleGate`), and content-free
    /// silence trips a retryable stall instead of hanging on a dead
    /// connection. Fixed 90 s — the pipeline loop watchdog stays on
    /// `AppConfig::loop_stall_secs`.
    pub stream_idle: Duration,
    /// First-token watchdog: a stream that yields no content within this
    /// window after the request is sent trips a retryable stall.
    /// Configurable via `AppConfig::first_token_timeout_secs` (35 s default).
    pub first_token: Duration,
    /// Zen Go routing session (`ses_` + 32 hex). `Some` only for opencode.ai
    /// endpoints — `OpenRouterClient::request_builder_with` stamps the header from
    /// this, so other providers never see it.
    pub opencode_session: Option<String>,
    /// How this endpoint retries a transient fault.
    pub retry: RetryPolicy,
}

impl ClientConfig {
    /// Build a config for an explicit endpoint + key, inheriting request settings
    /// from an [`AppConfig`].
    pub fn for_endpoint(cfg: &AppConfig, base_url: impl Into<String>, api_key: String) -> Self {
        let base_url = normalize_endpoint(&base_url.into());
        Self {
            opencode_session: opencode_session_for_url(&base_url),
            base_url,
            api_key,
            referer: cfg.referer.clone(),
            title: cfg.title.clone(),
            service_tier: cfg.service_tier,
            timeout: cfg.timeout(),
            stream_idle: Duration::from_secs(90),
            first_token: Duration::from_secs(cfg.first_token_timeout_secs.max(1)),
            retry: RetryPolicy::from_app_config(cfg),
        }
    }

    /// Build a config from an [`AppConfig`] + the key resolved once at startup,
    /// pointed at the fixed OpenRouter endpoint.
    pub fn from_app_config(cfg: &AppConfig, api_key: String) -> Self {
        Self::for_endpoint(cfg, OPENROUTER_BASE_URL, api_key)
    }

    pub fn for_cloudflare_workers_ai(cfg: &AppConfig, account_id: &str, api_token: String) -> Self {
        let account_id = account_id.trim().trim_matches('/');
        let mut cfg = Self::for_endpoint(
            cfg,
            format!("{CLOUDFLARE_WORKERS_AI_BASE_URL_PREFIX}/{account_id}/ai/v1"),
            api_token,
        );
        cfg.service_tier = None;
        cfg
    }

    pub(super) fn endpoint(&self) -> String {
        let base = self.base_url.trim_end_matches('/');
        format!("{base}/chat/completions")
    }

    /// The configured policy with this endpoint's tier folded in. Read at use
    /// time rather than baked into the field, because
    /// [`Self::for_cloudflare_workers_ai`] clears the tier after construction.
    pub(super) fn send_policy(&self) -> RetryPolicy {
        self.retry.for_tier(self.service_tier)
    }
}

mod client_set;
mod openrouter;
mod reasoning_reject;

pub use client_set::{ClientSet, DeadlineClient};
pub use openrouter::OpenRouterClient;

/// Error text for a failed HTTP status: the endpoint's `"message"` extracted
/// from OpenAI-/Anthropic-shaped JSON (`{"error":{"message":…}}` or
/// `{"message":…}`), kept whole up to a generous cap so the Activity Log shows
/// the reason instead of a truncated JSON fragment. A 410 means the model is
/// retired on the gateway and tells the user where to switch it.
const GONE_410_HINT: &str =
    "Model retired/gone (410) — bitte Modell-ID in Settings -> Agents wechseln";

/// The single capability every backend (live or mock) exposes: one chat call.
#[async_trait]
pub trait LlmClient: Send + Sync {
    async fn chat(&self, req: &ChatRequest) -> Result<ChatResponse>;

    /// Central-scheduler key for M6: per-endpoint coordination lives behind
    /// [`scheduler_for`]. Defaults to a per-instance bucket (address-keyed),
    /// so test helpers without an endpoint never share a gate across tests;
    /// transports override with their `base_url` so each provider (and each
    /// production client set) gates independently.
    fn scheduler_key(&self) -> String {
        format!("anon:{:p}", self as *const Self)
    }

    async fn chat_stream(
        &self,
        req: &ChatRequest,
        on_delta: &mut (dyn for<'a> FnMut(StreamDelta<'a>) + Send),
    ) -> Result<ChatResponse> {
        let resp = self.chat(req).await?;
        let content = resp
            .choices
            .first()
            .and_then(|choice| choice.message.content.clone())
            .unwrap_or_default();
        if !content.is_empty() {
            on_delta(StreamDelta::Content(&content));
        }
        Ok(resp)
    }
}

/// Translator output budget. Reasoning models draft large parts of the
/// translation in hidden thinking, so the cap must cover thinking *and*
/// content: `source_tokens * 5`, clamped to `[4096, 16384]`. Live-measured:
/// a ~1500-token chunk needed ~4600 thinking + ~1800 content tokens.
/// Night-perf re-measure (bus n=206 chunk groups): attempt-1 completions
/// ≥7000 tok were followed by a length retry in 94% of cases (51/54) vs
/// 74% below that — the ×4 budget (8k at a 1000-token chunk, attempt-1
/// scaling ×2 in the translator request) sat inside the thinking tail.
/// ×5 lifts that first-attempt budget to 10k; the token cost only binds
/// on calls that would otherwise truncate and pay a full second attempt.
pub fn translator_max_tokens(source_tokens: usize, explicit: Option<u32>) -> u32 {
    let scaled = source_tokens.saturating_mul(5).clamp(4096, 16384) as u32;
    explicit.map(|cap| cap.max(scaled)).unwrap_or(scaled)
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_wire;
