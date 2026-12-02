//! OpenRouter client, `LlmClient`, and `LlmError`.
//!
//! The `Result<T>` alias here shadows `std::result::Result` within `crate::llm::*`.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use futures::future::BoxFuture;
use reqwest::StatusCode;
use serde::Deserialize;

use crate::model::{AgentModel, AppConfig, DecisionsProvider, Provider, ServiceTier};

pub const OPENROUTER_BASE_URL: &str = "https://openrouter.ai/api/v1";
pub const TOKENROUTER_BASE_URL: &str = "https://api.tokenrouter.com/v1";
/// OpenCodeGo (opencode.ai Zen Go) serves OpenAI-compatible chat completions.
pub const OPENCODEGO_BASE_URL: &str = "https://opencode.ai/zen/go/v1";
/// Routing header the Zen Go gateway requires on every request. Only ever sent
/// to opencode.ai endpoints — never to OpenRouter, Gemini, Cloudflare, etc.
pub const OPENCODE_SESSION_HEADER: &str = "x-opencode-session";
pub const GOOGLE_INTERACTIONS_BASE_URL: &str = "https://generativelanguage.googleapis.com/v1beta";
pub const CLOUDFLARE_WORKERS_AI_BASE_URL_PREFIX: &str =
    "https://api.cloudflare.com/client/v4/accounts";

use super::{ChatRequest, ChatResponse, Choice, FunctionCall, ResponseMessage, ToolCall, Usage};

/// All failure modes of the LLM layer.
#[derive(thiserror::Error, Debug)]
pub enum LlmError {
    /// Underlying HTTP/transport failure (connection, TLS, decode, timeout).
    #[error("HTTP transport error: {0}")]
    Transport(#[from] reqwest::Error),

    /// HTTP 429 — rate limited; `retry_after` is the seconds hint if present.
    #[error("rate limited (retry after {retry_after}s): {message}")]
    RateLimited { retry_after: u64, message: String },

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
    #[error("HTTP {status} body decode failed ({source}) after {total} bytes; headers: {headers} — raw tail: {raw}")]
    BodyDecode {
        status: u16,
        headers: String,
        raw: String,
        raw_len: usize,
        total: usize,
        #[source]
        source: reqwest::Error,
    },

    /// A stream went silent past `stream_idle`: no chunk arrived in time.
    /// Retryable while nothing escaped; otherwise the pipeline resumes from
    /// its partial-stream path. The idle watchdog (not the wall-clock
    /// `timeout`) governs streams, because chapter-scale output legitimately
    /// takes minutes.
    #[error("stream stalled: no chunk for {idle_secs}s after {total_bytes} bytes (status {status}); headers: {headers}")]
    StreamStall {
        status: u16,
        headers: String,
        total_bytes: usize,
        idle_secs: u64,
    },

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
            | LlmError::StreamStall { .. } => true,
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

/// How hard to try again after a transient HTTP fault, and how long to wait
/// between tries.
///
/// One policy for every transport — chat, streaming chat, Codex's Responses
/// API and the decisions endpoint — so a run behaves the same whichever agent
/// hit the fault. Both numbers come from [`AppConfig`], so a flaky provider is
/// something the user can dial for rather than a constant per client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryPolicy {
    /// Send attempts per call, initial included. 1 disables retrying.
    pub max_attempts: u32,
    /// The longest any single backoff waits, `Retry-After` included.
    pub cooldown_cap: Duration,
}

/// A rate limit is the one fault where waiting *is* the remedy, so it gets a
/// deeper budget than a general transient fault — unless the user has already
/// asked for more than this.
const RATE_LIMIT_MIN_ATTEMPTS: u32 = 10;

/// Flex runs on spare, deprioritised capacity and faults far more often, so it
/// gets a couple of extra tries before a chunk is given up on.
const FLEX_EXTRA_ATTEMPTS: u32 = 2;

/// Sub-second jitter for transport backoffs, so parallel workers that hit the
/// same rate limit do not retry in lockstep. No rand crate: wall-clock
/// sub-second nanos are entropy enough for desynchronisation.
fn retry_jitter() -> Duration {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    Duration::from_millis(u64::from(nanos % 250))
}

impl RetryPolicy {
    pub fn from_app_config(cfg: &AppConfig) -> Self {
        Self {
            max_attempts: cfg.retry_attempts.max(1),
            cooldown_cap: Duration::from_secs(cfg.retry_cooldown_secs),
        }
    }

    /// The same policy with the extra headroom a deprioritised tier needs.
    fn for_tier(mut self, tier: Option<ServiceTier>) -> Self {
        if matches!(tier, Some(ServiceTier::Flex)) {
            self.max_attempts = self.max_attempts.saturating_add(FLEX_EXTRA_ATTEMPTS);
        }
        self
    }

    /// Send-attempt budget for one error.
    pub fn attempts_for(&self, err: &LlmError) -> u32 {
        if err.is_rate_limited() {
            self.max_attempts.max(RATE_LIMIT_MIN_ATTEMPTS)
        } else {
            self.max_attempts
        }
    }

    /// Wait before the `retry`-th retry (1-based): exponential from 1s, capped.
    /// A `Retry-After` hint wins but is capped too, so one call cannot stall a
    /// run for minutes on a single rate-limit reset.
    pub fn backoff(&self, retry: u32, retry_after: Option<u64>) -> Duration {
        let cap = self.cooldown_cap.as_secs().max(1);
        let secs = match retry_after {
            Some(hint) => hint.min(cap),
            // Doubling until the cap binds, rather than stopping at a fixed
            // rung: the cap is configurable, so a ceiling of its own here would
            // silently ignore anything set above it.
            None => 1u64
                .checked_shl(retry.saturating_sub(1))
                .unwrap_or(u64::MAX)
                .min(cap),
        };
        Duration::from_secs(secs)
    }

    /// Whether `err` should be tried again, given how many sends have gone out.
    /// `sent` counts the attempt that just failed.
    pub fn should_retry(&self, err: &LlmError, sent: u32) -> bool {
        err.is_retryable() && sent < self.attempts_for(err)
    }

    /// Send under this policy until it succeeds or the budget runs out.
    ///
    /// The transport supplies only the one-shot send; attempt counting, the
    /// `Retry-After` hint and the backoff stay here. Every transport drove this
    /// loop itself before, and two of the copies had already drifted apart.
    ///
    /// The send is a boxed future rather than an `AsyncFnMut` because these are
    /// called from `#[async_trait]` methods, whose boxed future must be `Send`:
    /// an async closure's future cannot be proven `Send` across the elided
    /// lifetimes there, and `BoxFuture` states it.
    pub async fn drive<'a, T>(
        &self,
        send_once: impl FnMut() -> BoxFuture<'a, Result<T>>,
    ) -> Result<T> {
        self.drive_while(send_once, || true).await
    }

    /// As [`drive`](Self::drive), but stop retrying once `may_replay` says the
    /// call can no longer be replayed.
    ///
    /// A stream that has already handed deltas to its caller is the case: a
    /// replay would double-feed the field-stream parser, so the decision
    /// belongs to the transport rather than to the policy.
    pub async fn drive_while<'a, T>(
        &self,
        mut send_once: impl FnMut() -> BoxFuture<'a, Result<T>>,
        may_replay: impl Fn() -> bool,
    ) -> Result<T> {
        let mut sent = 0u32;
        loop {
            sent += 1;
            match send_once().await {
                Err(e) if self.should_retry(&e, sent) && may_replay() => {
                    let base = self.backoff(sent, retry_after_hint(&e));
                    // A zero backoff (tests, `retry_after: 0`) stays instant.
                    let wait = if base.is_zero() {
                        base
                    } else {
                        base + retry_jitter()
                    };
                    tokio::time::sleep(wait).await;
                }
                other => return other,
            }
        }
    }
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 3,
            cooldown_cap: Duration::from_secs(20),
        }
    }
}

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
    /// but it must never go silent longer than this: silence trips a
    /// retryable stall instead of hanging on a dead connection. Fixed 90 s —
    /// the pipeline loop watchdog stays on `AppConfig::loop_stall_secs`.
    pub stream_idle: Duration,
    /// First-token watchdog: a stream that yields no bytes within this window
    /// after the request is sent trips a retryable stall. Configurable via
    /// `AppConfig::first_token_timeout_secs` (35 s default).
    pub first_token: Duration,
    /// Zen Go routing session (`ses_` + 32 hex). `Some` only for opencode.ai
    /// endpoints — [`OpenRouterClient::request_builder`] stamps the header from
    /// this, so other providers never see it.
    pub opencode_session: Option<String>,
    /// How this endpoint retries a transient fault.
    pub retry: RetryPolicy,
}

impl ClientConfig {
    /// Build a config for an explicit endpoint + key, inheriting request settings
    /// from an [`AppConfig`].
    pub fn for_endpoint(cfg: &AppConfig, base_url: impl Into<String>, api_key: String) -> Self {
        let base_url = base_url.into();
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

    fn endpoint(&self) -> String {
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

/// Deterministic Zen Go session id (`ses_` + 32 lowercase hex) for `seed`.
/// Same seed → same id, so every chunk of one book project reuses one warm
/// session (KV/prompt caching) while different projects get different ids.
pub fn opencode_session_id(seed: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(seed.as_bytes());
    let hex: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("ses_{}", &hex[..32])
}

/// The session id for an endpoint: `Some` only for opencode.ai URLs, derived
/// from the working directory so it is stable per project. Falls back to a
/// once-per-process id when the directory is unavailable — never a fresh
/// random id per request, never one global hardcode shared by all projects.
fn opencode_session_for_url(base_url: &str) -> Option<String> {
    if !base_url.contains("opencode.ai") {
        return None;
    }
    Some(match std::env::current_dir() {
        Ok(dir) => opencode_session_id(&dir.to_string_lossy()),
        Err(_) => process_fallback_session_id().clone(),
    })
}

fn process_fallback_session_id() -> &'static String {
    static FALLBACK: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    FALLBACK.get_or_init(|| {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        opencode_session_id(&format!("honya-fallback-{}-{nanos}", std::process::id()))
    })
}

/// The caller's stream callback, reachable from a shared capture.
///
/// [`RetryPolicy::drive_while`] builds a fresh future per attempt, so the
/// callback cannot live in the factory closure as a `&mut` — the future would
/// borrow the closure's own captures. Parking it behind a lock lets each
/// attempt make its own callback from a shared reference instead.
pub(super) type DeltaSink<'a> =
    std::sync::Mutex<&'a mut (dyn for<'d> FnMut(StreamDelta<'d>) + Send)>;

pub(super) fn delta_sink<'a>(
    on_delta: &'a mut (dyn for<'d> FnMut(StreamDelta<'d>) + Send),
) -> DeltaSink<'a> {
    std::sync::Mutex::new(on_delta)
}

/// One attempt's callback: records that output escaped, then forwards it.
///
/// The lock is taken per delta and never held across an await, so this stays a
/// plain hand-off rather than a synchronisation point.
pub(super) fn tracking<'a>(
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

fn retry_after_hint(err: &LlmError) -> Option<u64> {
    match err {
        LlmError::RateLimited { retry_after, .. } => Some(*retry_after),
        _ => None,
    }
}

/// Live clients keyed by [`Provider`], built once per run from the resolved keys.
/// Each agent routes to the client for its configured provider.
#[derive(Clone, Default)]
pub struct ClientSet {
    openrouter: Option<Arc<dyn LlmClient>>,
    tokenrouter: Option<Arc<dyn LlmClient>>,
    opencodego: Option<Arc<dyn LlmClient>>,
    google: Option<Arc<dyn LlmClient>>,
    cloudflare: Option<Arc<dyn LlmClient>>,
    codex: Option<Arc<dyn LlmClient>>,
    /// System One decisions backend. Not an `LlmClient` — a decisions model
    /// answers typed questions and cannot serve an agent — so it sits beside the
    /// provider slots rather than in them.
    decisions: Option<Arc<dyn super::decisions::DecisionsBackend>>,
}

impl ClientSet {
    pub fn build(cfg: &AppConfig) -> Result<Self> {
        let openrouter = match crate::config::resolve_api_key(cfg) {
            Some(key) => Some(
                Arc::new(OpenRouterClient::new(ClientConfig::from_app_config(
                    cfg, key,
                ))?) as Arc<dyn LlmClient>,
            ),
            None => None,
        };
        let tokenrouter = match crate::config::resolve_tokenrouter_key(cfg) {
            Some(key) => Some(Arc::new(OpenRouterClient::new(ClientConfig::for_endpoint(
                cfg,
                TOKENROUTER_BASE_URL,
                key,
            ))?) as Arc<dyn LlmClient>),
            None => None,
        };
        let opencodego = match crate::config::resolve_opencode_key(cfg) {
            Some(key) => Some(Arc::new(OpenRouterClient::new(ClientConfig::for_endpoint(
                cfg,
                OPENCODEGO_BASE_URL,
                key,
            ))?) as Arc<dyn LlmClient>),
            None => None,
        };
        let google = match crate::config::resolve_google_key(cfg) {
            Some(key) => Some(Arc::new(super::google::GoogleInteractionsClient::new(
                ClientConfig::for_endpoint(cfg, GOOGLE_INTERACTIONS_BASE_URL, key),
            )?) as Arc<dyn LlmClient>),
            None => None,
        };
        let cloudflare = match crate::config::resolve_cloudflare_credentials(cfg) {
            Some((account_id, api_token)) => Some(Arc::new(OpenRouterClient::new(
                ClientConfig::for_cloudflare_workers_ai(cfg, &account_id, api_token),
            )?) as Arc<dyn LlmClient>),
            None => None,
        };
        let codex = match &cfg.codex_auth {
            Some(auth) => Some(Arc::new(super::codex::CodexClient::new(
                auth.clone(),
                RetryPolicy::from_app_config(cfg),
            )?) as Arc<dyn LlmClient>),
            None => None,
        };
        Ok(Self {
            openrouter,
            tokenrouter,
            google,
            cloudflare,
            codex,
            opencodego,
            decisions: build_decisions(cfg)?,
        })
    }

    /// The client for a provider, or `None` when that provider has no usable key
    /// or auth configured.
    pub fn for_provider(&self, provider: Provider) -> Option<Arc<dyn LlmClient>> {
        match provider {
            Provider::OpenRouter => self.openrouter.clone(),
            Provider::Tokenrouter => self.tokenrouter.clone(),
            Provider::OpenCodeGo => self.opencodego.clone(),
            Provider::Google => self.google.clone(),
            Provider::Cloudflare => self.cloudflare.clone(),
            Provider::Codex => self.codex.clone(),
        }
    }

    /// The client for an agent's configured provider.
    pub fn for_agent(&self, agent: &AgentModel) -> Option<Arc<dyn LlmClient>> {
        self.for_provider(agent.provider)
    }

    /// The System One review-gate backend, when the gate is on and its
    /// transport has a key.
    pub fn decisions(&self) -> Option<Arc<dyn super::decisions::DecisionsBackend>> {
        self.decisions.clone()
    }

    /// True when no provider has a key configured (fully unconfigured).
    /// The gate backend is excluded on purpose: it cannot translate, so a set
    /// holding only it is still unusable.
    pub fn is_empty(&self) -> bool {
        self.openrouter.is_none()
            && self.tokenrouter.is_none()
            && self.opencodego.is_none()
            && self.google.is_none()
            && self.cloudflare.is_none()
            && self.codex.is_none()
    }

    /// A set with a single client serving the default (OpenRouter) provider.
    /// Convenient for tests and one-client setups.
    pub fn single(client: Arc<dyn LlmClient>) -> Self {
        Self {
            openrouter: Some(client),
            tokenrouter: None,
            opencodego: None,
            google: None,
            cloudflare: None,
            codex: None,
            decisions: None,
        }
    }

    /// Inject a review-gate backend (used by tests, and by the settings save
    /// path when only the gate configuration changed).
    #[cfg(test)]
    pub fn with_decisions(mut self, backend: Arc<dyn super::decisions::DecisionsBackend>) -> Self {
        self.decisions = Some(backend);
        self
    }

    /// Override a single provider's client (used by tests to inject a mock).
    #[cfg(test)]
    pub fn with_provider(mut self, provider: Provider, client: Arc<dyn LlmClient>) -> Self {
        match provider {
            Provider::OpenRouter => self.openrouter = Some(client),
            Provider::Tokenrouter => self.tokenrouter = Some(client),
            Provider::OpenCodeGo => self.opencodego = Some(client),
            Provider::Google => self.google = Some(client),
            Provider::Cloudflare => self.cloudflare = Some(client),
            Provider::Codex => self.codex = Some(client),
        }
        self
    }
}

/// A System One handle built straight from config, for paths that run before a
/// `ClientSet` exists — EPUB import happens before a project is open.
pub fn system_one_from_config(cfg: &AppConfig) -> Option<super::decisions::SystemOneHandle> {
    super::decisions::SystemOneHandle::new(build_decisions(cfg).ok().flatten(), &cfg.system_one)
}

/// Build the System One backend for the configured transport, or `None` when
/// every judgement is off or the transport has no key. A missing key is not an
/// error: System One is optional and each caller falls back to its
/// deterministic path.
fn build_decisions(cfg: &AppConfig) -> Result<Option<Arc<dyn super::decisions::DecisionsBackend>>> {
    use super::decisions::{
        DECISIONS_TIMEOUT, DecisionsClient, OPENROUTER_DECISIONS_URL, TYPESAFE_SYSTEMONE_URL,
    };

    if !cfg.system_one.any_feature_on() {
        return Ok(None);
    }
    let (url, key) = match cfg.system_one.provider {
        DecisionsProvider::OpenRouter => (
            OPENROUTER_DECISIONS_URL,
            crate::config::resolve_api_key(cfg),
        ),
        DecisionsProvider::TypeSafe => (
            TYPESAFE_SYSTEMONE_URL,
            crate::config::resolve_typesafe_key(cfg),
        ),
    };
    let Some(key) = key else {
        return Ok(None);
    };
    let client = DecisionsClient::new(
        url,
        key,
        DECISIONS_TIMEOUT,
        RetryPolicy::from_app_config(cfg),
    )?;
    Ok(Some(
        Arc::new(client) as Arc<dyn super::decisions::DecisionsBackend>
    ))
}

/// A streamed fragment: visible answer text or provider-surfaced reasoning.
#[derive(Debug, Clone, Copy)]
pub enum StreamDelta<'a> {
    Content(&'a str),
    Reasoning(&'a str),
}

/// The single capability every backend (live or mock) exposes: one chat call.
#[async_trait]
pub trait LlmClient: Send + Sync {
    async fn chat(&self, req: &ChatRequest) -> Result<ChatResponse>;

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
/// content: `source_tokens * 4`, clamped to `[4096, 16384]`. Live-measured:
/// a ~1500-token chunk needed ~4600 thinking + ~1800 content tokens.
pub fn translator_max_tokens(source_tokens: usize, explicit: Option<u32>) -> u32 {
    let scaled = source_tokens.saturating_mul(4).clamp(4096, 16384) as u32;
    explicit.map(|cap| cap.max(scaled)).unwrap_or(scaled)
}

/// Wire payload for a chat request: the struct serialization plus the tier
/// stamp. Reasoning control is whatever the caller set — `Effort::Off` means
/// the `reasoning` param is simply absent, never a `"none"` placeholder, since
/// gateways like OpenCode Go reject unknown values.
fn wire_payload(req: &ChatRequest, tier: Option<ServiceTier>) -> serde_json::Value {
    let mut req = req.clone();
    if tier.is_some() && req.service_tier.is_none() {
        req.service_tier = tier;
    }
    serde_json::to_value(&req).unwrap_or(serde_json::Value::Null)
}

/// Strict minimal payload for the single retry after an HTTP 400: only
/// `model`, `messages`, `stream` and `max_tokens` survive. Any extra field —
/// temperature, reasoning controls, tools, tiers — may be the rejected one, so
/// all of them go.
fn minimal_payload(req: &ChatRequest) -> serde_json::Value {
    let mut map = serde_json::Map::with_capacity(4);
    map.insert(
        "model".to_string(),
        serde_json::Value::from(req.model.clone()),
    );
    map.insert(
        "messages".to_string(),
        serde_json::to_value(&req.messages).unwrap_or(serde_json::Value::Null),
    );
    if let Some(stream) = req.stream {
        map.insert("stream".to_string(), serde_json::Value::from(stream));
    }
    if let Some(max_tokens) = req.max_tokens {
        map.insert(
            "max_tokens".to_string(),
            serde_json::Value::from(max_tokens),
        );
    }
    serde_json::Value::Object(map)
}

/// Error text for a failed HTTP status: the endpoint's `"message"` extracted
/// from OpenAI-/Anthropic-shaped JSON (`{"error":{"message":…}}` or
/// `{"message":…}`), kept whole up to a generous cap so the Activity Log shows
/// the reason instead of a truncated JSON fragment. A 410 means the model is
/// retired on the gateway and tells the user where to switch it.
const GONE_410_HINT: &str =
    "Model retired/gone (410) — bitte Modell-ID in Settings -> Agents wechseln";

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
    http: reqwest::Client,
    /// Stream transport without a total timeout: chapter-scale output takes
    /// minutes, so streams are governed by the per-chunk idle watchdog
    /// (`stream_idle`) instead of the wall-clock `timeout`.
    http_stream: reqwest::Client,
    cfg: ClientConfig,
}

impl OpenRouterClient {
    pub fn new(cfg: ClientConfig) -> Result<Self> {
        let http = reqwest::Client::builder().timeout(cfg.timeout).build()?;
        let http_stream = reqwest::Client::builder().build()?;
        Ok(Self { http, http_stream, cfg })
    }

    /// Issue one POST and classify the response; 429 extracts the `Retry-After` seconds.
    ///
    /// Status line and response headers hit the wire-debug log before any
    /// decoder runs, and a body that dies mid-transfer surfaces as
    /// [`LlmError::BodyDecode`] with status, headers and the raw bytes that
    /// did arrive — never a bare `error decoding response body`.
    async fn send_once(&self, req: &ChatRequest) -> Result<ChatResponse> {
        let url = self.cfg.endpoint();
        let ctx = WireCtx::of(&url, req);
        let builder = self.request_builder(&self.http, req);
        ctx.log_request(&self.cfg);
        let sent_at = std::time::Instant::now();

        let mut resp = builder.send().await.map_err(|source| {
            super::debug_log::append(&format!("✕ {} {url} send failed: {source}", ctx.provider));
            LlmError::Transport(source)
        })?;
        // A 400 means the endpoint rejected *something* in the payload — but
        // the body rarely says which field, so instead of guessing, retry once
        // with the strict minimal payload (model/messages/stream/max_tokens
        // only), then proceed with that answer.
        if resp.status() == StatusCode::BAD_REQUEST {
            let body = Self::recv_body(resp, &ctx).await;
            let (status_code, message) = match body {
                Ok((s, _, bytes)) => (s.as_u16(), api_message(s.as_u16(), &bytes)),
                Err(fault) => (fault.status.as_u16(), fault.describe()),
            };
            let _ = (status_code,);
            super::debug_log::append(&format!(
                "↩ {} {url} HTTP 400 ({message}), retrying once with a minimal payload",
                ctx.provider
            ));
            super::debug_log::append(&format!(
                "↩ {} {url} HTTP 400, retrying once with a minimal payload",
                ctx.provider
            ));
            resp = self
                .request_builder_minimal(&self.http, req)
                .send()
                .await
                .map_err(|source| {
                    super::debug_log::append(&format!(
                        "✕ {} {url} send failed: {source}",
                        ctx.provider
                    ));
                    LlmError::Transport(source)
                })?;
        }
        let status = resp.status();

        if status == StatusCode::TOO_MANY_REQUESTS {
            let headers = resp.headers().clone();
            let retry_after = parse_retry_after_headers(&headers);
            let body = Self::recv_body(resp, &ctx).await;
            let message = body
                .map(|(_, _, bytes)| api_message(429, &bytes))
                .unwrap_or_else(|fault| fault.describe());
            return Err(LlmError::RateLimited {
                retry_after,
                message,
            });
        }

        if !status.is_success() {
            let body = Self::recv_body(resp, &ctx).await;
            let (status_code, message) = match body {
                Ok((status, _, bytes)) => (status.as_u16(), api_message(status.as_u16(), &bytes)),
                Err(fault) => (fault.status.as_u16(), fault.describe()),
            };
            return Err(LlmError::Api {
                status: status_code,
                message,
            });
        }

        let (_, _, bytes) = Self::recv_body(resp, &ctx).await.map_err(|fault| fault.into_decode_error())?;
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
        super::debug_log::append(&format!(
            "✓ {} {url} model={} latency={:.1}s reasoning_fields={}",
            ctx.provider,
            ctx.model,
            sent_at.elapsed().as_secs_f64(),
            raw.contains("\"reasoning\""),
        ));

        Ok(parsed)
    }

    /// Read a full response body through the byte stream (rather than
    /// `resp.bytes()`/`resp.text()`) so a transfer that dies mid-body still
    /// yields the status, headers and partial bytes for the debug log and the
    /// error. The response head is logged before the first byte is read.
    async fn recv_body(
        resp: reqwest::Response,
        ctx: &WireCtx,
    ) -> std::result::Result<(StatusCode, reqwest::header::HeaderMap, Vec<u8>), Box<BodyFault>> {
        let status = resp.status();
        let headers = resp.headers().clone();
        super::debug_log::log_head(ctx.provider, &ctx.url, status, &headers);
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
        let mut stream_req = req.clone();
        stream_req.stream = Some(true);
        let url = self.cfg.endpoint();
        let ctx = WireCtx::of(&url, &stream_req);
        ctx.log_request(&self.cfg);
        let sent_at = std::time::Instant::now();

        let mut resp = self
            .request_builder(&self.http_stream, &stream_req)
            .send()
            .await
            .map_err(|source| {
                super::debug_log::append(&format!("✕ {} {url} send failed: {source}", ctx.provider));
                LlmError::Transport(source)
            })?;
        // As in [`send_once`](Self::send_once): any 400 retries once with the
        // minimal payload, before any delta.
        if resp.status() == StatusCode::BAD_REQUEST {
            let body = Self::recv_body(resp, &ctx).await;
            let (status_code, message) = match body {
                Ok((s, _, bytes)) => (s.as_u16(), api_message(s.as_u16(), &bytes)),
                Err(fault) => (fault.status.as_u16(), fault.describe()),
            };
            let _ = (status_code,);
            super::debug_log::append(&format!(
                "↩ {} {url} HTTP 400 ({message}), retrying once with a minimal payload",
                ctx.provider
            ));
            resp = self
                .request_builder_minimal(&self.http_stream, &stream_req)
                .send()
                .await
                .map_err(|source| {
                    super::debug_log::append(&format!(
                        "✕ {} {url} send failed: {source}",
                        ctx.provider
                    ));
                    LlmError::Transport(source)
                })?;
        }
        let status = resp.status();

        if status == StatusCode::TOO_MANY_REQUESTS {
            let headers = resp.headers().clone();
            let retry_after = parse_retry_after_headers(&headers);
            let body = Self::recv_body(resp, &ctx).await;
            let message = body
                .map(|(_, _, bytes)| api_message(429, &bytes))
                .unwrap_or_else(|fault| fault.describe());
            return Err(LlmError::RateLimited {
                retry_after,
                message,
            });
        }

        if !status.is_success() {
            let body = Self::recv_body(resp, &ctx).await;
            let (status_code, message) = match body {
                Ok((status, _, bytes)) => (status.as_u16(), api_message(status.as_u16(), &bytes)),
                Err(fault) => (fault.status.as_u16(), fault.describe()),
            };
            return Err(LlmError::Api {
                status: status_code,
                message,
            });
        }

        let headers = resp.headers().clone();
        super::debug_log::log_head(ctx.provider, &ctx.url, status, &headers);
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
                    if !t.is_empty()
                        && first_content_at.is_none()
                        && first_think_at.is_none() =>
                {
                    first_think_at = Some(std::time::Instant::now());
                }
                _ => {}
            }
            on_delta(delta);
        };

        loop {
            // Idle watchdog, not the wall-clock `timeout`: a silent stream is
            // dead, a slow one is fine. Before the first bytes the tighter
            // first-token budget applies (35 s default); afterwards the 90 s
            // stream-idle window does. Silence past either surfaces as a
            // retryable stall (or the pipeline's partial-stream path).
            // shortcut: trips on first bytes, not first content token — a
            // keep-alive-only stream disarms it; track content deltas if that bites.
            let wait = if total == 0 {
                self.cfg.first_token.min(self.cfg.stream_idle)
            } else {
                self.cfg.stream_idle
            };
            let chunk = match tokio::time::timeout(wait, bytes.next()).await {
                Err(_) => {
                    super::debug_log::log_stream_stall(
                        ctx.provider,
                        &ctx.url,
                        status,
                        &headers,
                        total,
                        wait.as_secs(),
                    );
                    return Err(LlmError::StreamStall {
                        status: status.as_u16(),
                        headers: super::debug_log::headers_summary(&headers),
                        total_bytes: total,
                        idle_secs: wait.as_secs(),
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
            while let Some(pos) = line_buf.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = line_buf.drain(..=pos).collect();
                handle_sse_line(&line, &mut timed, &mut stream_resp)?;
            }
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
        super::debug_log::append(&format!(
            "✓ {} {url} model={} ttft={} think={:.1}s",
            ctx.provider,
            ctx.model,
            fmt_secs(first_content_at.map(|t| t.duration_since(sent_at))),
            think.as_secs_f64(),
        ));

        Ok(stream_resp.into_response())
    }

    fn request_builder(
        &self,
        http: &reqwest::Client,
        req: &ChatRequest,
    ) -> reqwest::RequestBuilder {
        self.request_builder_with(http, req, false)
    }

    /// Same POST with the strict minimal payload: the single retry after an
    /// HTTP 400, whatever field the endpoint rejected.
    fn request_builder_minimal(
        &self,
        http: &reqwest::Client,
        req: &ChatRequest,
    ) -> reqwest::RequestBuilder {
        self.request_builder_with(http, req, true)
    }

    fn request_builder_with(
        &self,
        http: &reqwest::Client,
        req: &ChatRequest,
        minimal: bool,
    ) -> reqwest::RequestBuilder {
        let post = http
            .post(self.cfg.endpoint())
            .bearer_auth(&self.cfg.api_key);

        // Stamp the configured service tier unless the caller already set one.
        // The minimal retry drops it along with every other extra field.
        let tier = match (self.cfg.service_tier, req.service_tier) {
            (Some(tier), None) => Some(tier),
            _ => None,
        };
        let payload = if minimal {
            minimal_payload(req)
        } else {
            wire_payload(req, tier)
        };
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

        builder
    }
}

#[async_trait]
impl LlmClient for OpenRouterClient {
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
    #[serde(default, deserialize_with = "super::de_served_tier")]
    service_tier: Option<super::ServedTier>,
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
struct StreamResponse {
    content: String,
    tool_calls: Vec<StreamToolAcc>,
    usage: Option<Usage>,
    id: Option<String>,
    model: Option<String>,
    role: Option<String>,
    finish_reason: Option<String>,
    service_tier: Option<super::ServedTier>,
}

impl StreamResponse {
    fn into_response(self) -> ChatResponse {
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

fn handle_sse_line(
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
pub(super) fn parse_error_envelope(raw: &str) -> Option<LlmError> {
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
pub(super) fn parse_retry_after(resp: &reqwest::Response) -> u64 {
    parse_retry_after_headers(resp.headers())
}

pub(super) fn parse_retry_after_headers(headers: &reqwest::header::HeaderMap) -> u64 {
    headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(1)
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
                super::Role::System => "sys",
                super::Role::User => "usr",
                super::Role::Assistant => "asst",
                super::Role::Tool => "tool",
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
        if let Ok(v) = reqwest::header::HeaderValue::from_str(&format!("Bearer {}", cfg.api_key)) {
            headers.insert(reqwest::header::AUTHORIZATION, v);
        }
        super::debug_log::log_request(self.provider, &self.url, &self.model, &self.roles, &headers);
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
        super::debug_log::log_body_fault(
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
            super::debug_log::headers_summary(&self.headers),
            super::debug_log::snippet(&self.partial),
        )
    }

    fn into_decode_error(self) -> LlmError {
        LlmError::BodyDecode {
            status: self.status.as_u16(),
            headers: super::debug_log::headers_summary(&self.headers),
            raw: super::debug_log::snippet(&self.partial),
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

#[cfg(test)]
mod tests;
