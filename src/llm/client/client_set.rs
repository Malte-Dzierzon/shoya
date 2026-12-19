//! Live clients keyed by provider (moved verbatim from `super`; behavior unchanged).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;

use super::wire_flags::{ProviderSpec, REGISTRY, Wire};
use super::{
    ChatRequest, ChatResponse, ClientConfig, LlmClient, OpenRouterClient, Result, StreamDelta,
};
use crate::debug::calls::DebugClient;
use crate::llm::google::GoogleInteractionsClient;
use crate::model::{AgentModel, AppConfig, Provider};

/// One extra provider lane: a direct client for another base URL plus the
/// models it serves (empty = every model). Same transport as the default
/// client, but a new scheduler key — a 429 gate on one lane never blocks
/// another.
#[derive(Clone)]
pub struct LaneClient {
    /// Direct client for the lane's endpoint.
    pub client: Arc<dyn LlmClient>,
    /// Models this lane serves; empty means every model.
    pub models: Vec<String>,
}
/// Hard total deadline around one provider client for **non-streaming**
/// calls: every wait inside the call (connect, body waits, retry holds)
/// counts against the one configured `request_timeout_secs` budget.
/// Wired *inside* [`DebugClient`] (`ClientSet::provider_client`), so a
/// deadline expiry finishes the debug record as a normal `ok=false` error
/// instead of an abandoned drop, and below [`FailoverClient`], so each
/// lane/fallback attempt gets its own budget. A zero timeout disables the
/// deadline (test helpers only).
///
/// Streaming calls are deliberately exempt (see `chat_stream`): an actively
/// producing stream is progress, not a stall, and chapter-scale output
/// legitimately runs for minutes past any sane total budget. The transports'
/// per-chunk idle watchdog owns the "silent stream" case instead.
pub struct DeadlineClient {
    inner: Arc<dyn LlmClient>,
    timeout: Duration,
}

impl DeadlineClient {
    pub fn wrap(inner: Arc<dyn LlmClient>, timeout: Duration) -> Arc<dyn LlmClient> {
        Arc::new(Self { inner, timeout }) as Arc<dyn LlmClient>
    }

    async fn within<T: Send>(&self, fut: impl Future<Output = Result<T>> + Send) -> Result<T> {
        if self.timeout.is_zero() {
            return fut.await;
        }
        match tokio::time::timeout(self.timeout, fut).await {
            Ok(resp) => resp,
            Err(_) => Err(super::LlmError::DeadlineExceeded {
                timeout: self.timeout,
            }),
        }
    }
}

#[async_trait]
impl LlmClient for DeadlineClient {
    async fn chat(&self, req: &ChatRequest) -> Result<ChatResponse> {
        self.within(self.inner.chat(req)).await
    }

    fn scheduler_key(&self) -> String {
        self.inner.scheduler_key()
    }

    async fn chat_stream(
        &self,
        req: &ChatRequest,
        on_delta: &mut (dyn for<'a> FnMut(StreamDelta<'a>) + Send),
    ) -> Result<ChatResponse> {
        // No total deadline here — differentiated on purpose: a stream that
        // keeps producing chunks is making progress, and total wall time is
        // not a stall signal for long translations (live bench: steady
        // translator streams died at the 120s cap while actively feeding
        // the chapter watchdog). Hanging streams are bounded by the
        // transports' chunk-gap idle watchdog (`stream_idle` /
        // `first_token`), not by a total-time cap reintroduced here.
        self.inner.chat_stream(req, on_delta).await
    }
}
/// Failover wrapper around a primary provider client: when a call surfaces
/// an upstream-shared-pool 429 (`is_failover_route`, no hold taken at the
/// transport), retry the same request once per configured lane on a
/// different endpoint, then once per configured fallback model on the
/// primary endpoint. Each target is tried at most once — no switch loop.
/// Free-tier 429s never reach here as failover (they hold at the scheduler
/// gate), so account-limit pacing is untouched. Streams only fail over
/// before the first delta, so a replay can never double-feed the caller.
struct FailoverClient {
    primary: Arc<dyn LlmClient>,
    lanes: Vec<LaneClient>,
    fallback_models: Vec<String>,
}

impl FailoverClient {
    fn lane_targets(&self, model: &str) -> Vec<Arc<dyn LlmClient>> {
        let failed = self.primary.scheduler_key();
        self.lanes
            .iter()
            .filter(|lane| {
                lane.client.scheduler_key() != failed
                    && (lane.models.is_empty() || lane.models.iter().any(|m| m == model))
            })
            .map(|lane| Arc::clone(&lane.client))
            .collect()
    }

    fn log_switch(&self, what: &str) {
        crate::debug::wire::append(&format!(
            "◉ failover: upstream pool dry, switching to {what}"
        ));
    }
}

#[async_trait]
impl LlmClient for FailoverClient {
    async fn chat(&self, req: &ChatRequest) -> Result<ChatResponse> {
        match self.primary.chat(req).await {
            Ok(resp) => Ok(resp),
            Err(e) if e.is_failover_route() => {
                for lane in self.lane_targets(&req.model) {
                    self.log_switch("next lane");
                    match lane.chat(req).await {
                        Ok(resp) => return Ok(resp),
                        Err(le) if le.is_failover_route() => continue,
                        Err(le) => return Err(le),
                    }
                }
                for fallback in &self.fallback_models {
                    if fallback == &req.model {
                        continue;
                    }
                    self.log_switch("fallback model");
                    let mut alt = req.clone();
                    alt.model = fallback.clone();
                    match self.primary.chat(&alt).await {
                        Ok(resp) => return Ok(resp),
                        Err(le) if le.is_failover_route() => continue,
                        Err(le) => return Err(le),
                    }
                }
                Err(e)
            }
            Err(e) => Err(e),
        }
    }

    fn scheduler_key(&self) -> String {
        self.primary.scheduler_key()
    }

    async fn chat_stream(
        &self,
        req: &ChatRequest,
        on_delta: &mut (dyn for<'a> FnMut(StreamDelta<'a>) + Send),
    ) -> Result<ChatResponse> {
        let emitted = AtomicBool::new(false);
        let mut track = |delta: StreamDelta<'_>| {
            emitted.store(true, Ordering::SeqCst);
            on_delta(delta);
        };
        match self.primary.chat_stream(req, &mut track).await {
            Ok(resp) => Ok(resp),
            Err(e) if e.is_failover_route() && !emitted.load(Ordering::SeqCst) => {
                for lane in self.lane_targets(&req.model) {
                    self.log_switch("next lane (stream)");
                    match lane.chat_stream(req, &mut track).await {
                        Ok(resp) => return Ok(resp),
                        Err(le) if le.is_failover_route() && !emitted.load(Ordering::SeqCst) => {
                            continue;
                        }
                        Err(le) => return Err(le),
                    }
                }
                Err(e)
            }
            Err(e) => Err(e),
        }
    }
}

/// Live clients keyed by [`Provider`], built once per run from the resolved
/// keys. Each agent routes to the client for its configured provider.
#[derive(Clone, Default)]
pub struct ClientSet {
    clients: BTreeMap<Provider, Arc<dyn LlmClient>>,
}

impl ClientSet {
    /// Build every provider client that has usable credentials, following
    /// the registry's identity rows.
    pub fn build(cfg: &AppConfig) -> Result<Self> {
        let lanes = Self::extra_lanes(cfg)?;
        let fallback_models = cfg.fallback_models.clone();
        let mut clients = BTreeMap::new();
        for spec in REGISTRY {
            let Some(client) = Self::provider_client(cfg, spec)? else {
                continue;
            };
            clients.insert(
                spec.provider,
                Self::with_failover(client, &lanes, &fallback_models),
            );
        }
        Ok(Self { clients })
    }

    /// One provider client from its registry row: the wire decides transport
    /// and endpoint, the credential shape decides what counts as configured.
    fn provider_client(cfg: &AppConfig, spec: ProviderSpec) -> Result<Option<Arc<dyn LlmClient>>> {
        let provider = spec.provider;
        let client: Arc<dyn LlmClient> = match spec.wire {
            Wire::OpenAiCompatible(base) => {
                let Some(key) = crate::config::resolve_provider_key(provider, cfg) else {
                    return Ok(None);
                };
                Arc::new(OpenRouterClient::new(ClientConfig::for_endpoint(
                    cfg, base, key,
                ))?)
            }
            Wire::GoogleInteractions(base) => {
                let Some(key) = crate::config::resolve_provider_key(provider, cfg) else {
                    return Ok(None);
                };
                Arc::new(GoogleInteractionsClient::new(ClientConfig::for_endpoint(
                    cfg, base, key,
                ))?)
            }
            Wire::CloudflareWorkersAi { .. } => {
                let Some((account_id, api_token)) =
                    crate::config::resolve_cloudflare_credentials(cfg)
                else {
                    return Ok(None);
                };
                Arc::new(OpenRouterClient::new(
                    ClientConfig::for_cloudflare_workers_ai(cfg, &account_id, api_token),
                )?)
            }
        };
        Ok(Some(DebugClient::wrap(
            DeadlineClient::wrap(client, cfg.timeout()),
            spec.debug_label,
        )))
    }

    /// Wrap a provider client in [`FailoverClient`] when lanes or fallback
    /// models are configured; otherwise return it untouched (byte-identical
    /// legacy behavior, no extra call layer).
    fn with_failover(
        primary: Arc<dyn LlmClient>,
        lanes: &[LaneClient],
        fallback_models: &[String],
    ) -> Arc<dyn LlmClient> {
        if lanes.is_empty() && fallback_models.is_empty() {
            return primary;
        }
        Arc::new(FailoverClient {
            primary,
            lanes: lanes.to_vec(),
            fallback_models: fallback_models.to_vec(),
        })
    }

    /// Extra lanes from `AppConfig::extra_lanes`: the same
    /// OpenRouter-compatible transport pointed at more base URLs. Timeouts
    /// are reused from the config (`request_timeout_secs`) — no new timeout
    /// fields. Lanes share the resolved OpenRouter key; entries with an
    /// empty URL are skipped, a failing lane is logged and skipped (startup
    /// never fails for a bad lane entry), and no key means no lanes.
    fn extra_lanes(cfg: &AppConfig) -> Result<Vec<LaneClient>> {
        let mut lanes = Vec::new();
        if cfg.extra_lanes.is_empty() {
            return Ok(lanes);
        }
        let Some(key) = crate::config::resolve_api_key(cfg) else {
            return Ok(lanes);
        };
        for (index, lane) in cfg.extra_lanes.iter().enumerate() {
            let base_url = super::wire_flags::normalize_endpoint(lane.base_url.trim());
            if base_url.is_empty() {
                continue;
            }
            match OpenRouterClient::new(ClientConfig::for_endpoint(
                cfg,
                base_url.clone(),
                key.clone(),
            )) {
                Ok(client) => {
                    crate::debug::wire::append(&format!(
                        "◉ extra {} ready ({} models)",
                        super::wire_flags::lane_label(&base_url, index),
                        lane.models.len(),
                    ));
                    lanes.push(LaneClient {
                        client: DebugClient::wrap(
                            DeadlineClient::wrap(
                                Arc::new(client) as Arc<dyn LlmClient>,
                                cfg.timeout(),
                            ),
                            "openrouter",
                        ),
                        models: lane.models.clone(),
                    });
                }
                Err(e) => {
                    crate::debug::wire::append(&format!("◉ extra lane skipped ({e}): {base_url}"));
                }
            }
        }
        Ok(lanes)
    }

    /// The client for a provider, or `None` when that provider has no usable key
    /// or auth configured.
    pub fn for_provider(&self, provider: Provider) -> Option<Arc<dyn LlmClient>> {
        self.clients.get(&provider).cloned()
    }

    /// The client for an agent's configured provider.
    pub fn for_agent(&self, agent: &AgentModel) -> Option<Arc<dyn LlmClient>> {
        self.for_provider(agent.provider)
    }

    /// True when no provider has a key configured (fully unconfigured).
    pub fn is_empty(&self) -> bool {
        self.clients.is_empty()
    }

    /// A set with a single client serving the default (OpenRouter) provider.
    /// Test-only: production builds wire the full set from the config.
    #[cfg(test)]
    pub fn single(client: Arc<dyn LlmClient>) -> Self {
        Self {
            clients: BTreeMap::from([(Provider::OpenRouter, client)]),
        }
    }

    /// Override a single provider's client (used by tests to inject a mock).
    #[cfg(test)]
    pub fn with_provider(mut self, provider: Provider, client: Arc<dyn LlmClient>) -> Self {
        self.clients.insert(provider, client);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AppConfig, ExtraLane};

    fn cfg_with_lanes() -> AppConfig {
        AppConfig {
            api_key: Some("test-key".into()),
            fallback_models: vec!["fallback-a".into(), "fallback-b".into()],
            extra_lanes: vec![
                ExtraLane {
                    base_url: "https://lane-one.example/v1".into(),
                    models: vec![],
                },
                ExtraLane {
                    base_url: "https://lane-two.example/v1/".into(),
                    models: vec!["special".into()],
                },
            ],
            ..AppConfig::default()
        }
    }

    #[test]
    fn extra_lanes_build_with_distinct_keys() {
        let lanes = ClientSet::extra_lanes(&cfg_with_lanes()).expect("lanes build");
        assert_eq!(lanes.len(), 2);
        // New lanes are new scheduler keys: a 429 gate on one never blocks
        // the other. The trailing slash normalizes away.
        let first = lanes[0].client.scheduler_key();
        let second = lanes[1].client.scheduler_key();
        assert_ne!(first, second);
        assert_eq!(first, "https://lane-one.example/v1");
        assert_eq!(second, "https://lane-two.example/v1");
        assert_eq!(lanes[1].models, vec!["special".to_string()]);
    }

    #[test]
    fn no_extra_lanes_in_default_config() {
        let lanes = ClientSet::extra_lanes(&AppConfig::default()).expect("builds without keys");
        assert!(lanes.is_empty());
    }
    struct StubClient {
        key: String,
        fail_source: Option<super::super::LimitSource>,
        fail_only_model: Option<String>,
        calls: std::sync::atomic::AtomicU32,
        models: std::sync::Mutex<Vec<String>>,
    }

    impl StubClient {
        fn new(key: &str, fail_source: Option<super::super::LimitSource>) -> Self {
            Self {
                key: key.to_string(),
                fail_source,
                fail_only_model: None,
                calls: std::sync::atomic::AtomicU32::new(0),
                models: std::sync::Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait]
    impl LlmClient for StubClient {
        async fn chat(
            &self,
            req: &super::super::ChatRequest,
        ) -> super::super::Result<super::super::ChatResponse> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if let Ok(mut seen) = self.models.lock() {
                seen.push(req.model.clone());
            }
            let model_fails = self
                .fail_only_model
                .as_ref()
                .is_none_or(|m| m == &req.model);
            if model_fails && let Some(source) = self.fail_source {
                return Err(super::super::LlmError::rate_limited_with_source(
                    0, "stub 429", source, None,
                ));
            }
            Ok(super::super::ChatResponse {
                id: Some("stub".to_string()),
                model: Some(req.model.clone()),
                choices: vec![crate::llm::Choice {
                    index: 0,
                    message: crate::llm::ResponseMessage {
                        role: Some("assistant".to_string()),
                        content: Some(format!("ok:{}", req.model)),
                        tool_calls: None,
                    },
                    finish_reason: Some("stop".to_string()),
                }],
                usage: None,
                service_tier: None,
            })
        }

        fn scheduler_key(&self) -> String {
            self.key.clone()
        }
    }

    fn stub_req(model: &str) -> super::super::ChatRequest {
        super::super::ChatRequest {
            model: model.to_string(),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn failover_switches_to_lane_on_upstream_pool() {
        use super::super::LimitSource;
        let primary = Arc::new(StubClient::new(
            "https://primary.example/v1",
            Some(LimitSource::UpstreamSharedPool),
        ));
        let lane = Arc::new(StubClient::new("https://lane.example/v1", None));
        let wrapped = FailoverClient {
            primary: primary.clone() as Arc<dyn LlmClient>,
            lanes: vec![LaneClient {
                client: lane.clone() as Arc<dyn LlmClient>,
                models: vec![],
            }],
            fallback_models: vec![],
        };
        let resp = wrapped
            .chat(&stub_req("m1"))
            .await
            .expect("lane serves the retry");
        let content = resp.choices[0].message.content.clone().unwrap_or_default();
        assert_eq!(content, "ok:m1");
        assert_eq!(primary.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(lane.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn failover_switches_model_when_no_lane() {
        use super::super::LimitSource;
        let mut primary = StubClient::new(
            "https://primary.example/v1",
            Some(LimitSource::UpstreamSharedPool),
        );
        primary.fail_only_model = Some("m1".to_string());
        let primary = Arc::new(primary);
        let wrapped = FailoverClient {
            primary: primary.clone() as Arc<dyn LlmClient>,
            lanes: vec![],
            fallback_models: vec!["fallback-a".to_string()],
        };
        let resp = wrapped
            .chat(&stub_req("m1"))
            .await
            .expect("fallback model serves the retry");
        let content = resp.choices[0].message.content.clone().unwrap_or_default();
        assert_eq!(content, "ok:fallback-a");
        let seen = primary.models.lock().expect("models lock");
        assert_eq!(seen.as_slice(), ["m1", "fallback-a"]);
    }

    #[tokio::test]
    async fn free_tier_429_never_fails_over() {
        use super::super::LimitSource;
        let primary = Arc::new(StubClient::new(
            "https://primary.example/v1",
            Some(LimitSource::FreeTierPerMinute),
        ));
        let lane = Arc::new(StubClient::new("https://lane.example/v1", None));
        let wrapped = FailoverClient {
            primary: primary.clone() as Arc<dyn LlmClient>,
            lanes: vec![LaneClient {
                client: lane.clone() as Arc<dyn LlmClient>,
                models: vec![],
            }],
            fallback_models: vec!["fallback-a".to_string()],
        };
        let err = wrapped
            .chat(&stub_req("m1"))
            .await
            .expect_err("free-tier holds");
        assert!(err.is_rate_limited());
        assert_eq!(lane.calls.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    /// Stream stub: optionally emits one content delta, then either fails
    /// with the configured source or answers OK.
    struct StreamStubClient {
        key: String,
        emit: Option<String>,
        fail_source: Option<super::super::LimitSource>,
        calls: std::sync::atomic::AtomicU32,
    }

    impl StreamStubClient {
        fn new(
            key: &str,
            emit: Option<&str>,
            fail_source: Option<super::super::LimitSource>,
        ) -> Self {
            Self {
                key: key.to_string(),
                emit: emit.map(str::to_string),
                fail_source,
                calls: std::sync::atomic::AtomicU32::new(0),
            }
        }
        fn calls(&self) -> u32 {
            self.calls.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    #[async_trait]
    impl LlmClient for StreamStubClient {
        async fn chat(
            &self,
            req: &super::super::ChatRequest,
        ) -> super::super::Result<super::super::ChatResponse> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if let Some(source) = self.fail_source {
                return Err(super::super::LlmError::rate_limited_with_source(
                    0, "stub 429", source, None,
                ));
            }
            Ok(super::super::ChatResponse {
                id: Some("stub".to_string()),
                model: Some(req.model.clone()),
                choices: vec![crate::llm::Choice {
                    index: 0,
                    message: crate::llm::ResponseMessage {
                        role: Some("assistant".to_string()),
                        content: self.emit.clone(),
                        tool_calls: None,
                    },
                    finish_reason: Some("stop".to_string()),
                }],
                usage: None,
                service_tier: None,
            })
        }

        async fn chat_stream(
            &self,
            req: &super::super::ChatRequest,
            on_delta: &mut (dyn for<'a> FnMut(super::super::StreamDelta<'a>) + Send),
        ) -> super::super::Result<super::super::ChatResponse> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if let Some(text) = &self.emit {
                on_delta(super::super::StreamDelta::Content(text));
            }
            if let Some(source) = self.fail_source {
                return Err(super::super::LlmError::rate_limited_with_source(
                    0, "stub 429", source, None,
                ));
            }
            Ok(super::super::ChatResponse {
                id: Some("stub".to_string()),
                model: Some(req.model.clone()),
                choices: vec![crate::llm::Choice {
                    index: 0,
                    message: crate::llm::ResponseMessage {
                        role: Some("assistant".to_string()),
                        content: self.emit.clone(),
                        tool_calls: None,
                    },
                    finish_reason: Some("stop".to_string()),
                }],
                usage: None,
                service_tier: None,
            })
        }

        fn scheduler_key(&self) -> String {
            self.key.clone()
        }
    }

    fn stream_lane(client: Arc<StreamStubClient>) -> LaneClient {
        LaneClient {
            client: client as Arc<dyn LlmClient>,
            models: vec![],
        }
    }

    #[tokio::test]
    async fn stream_failover_never_replays_after_lane_emitted() {
        use super::super::{LimitSource, StreamDelta};
        let primary = Arc::new(StreamStubClient::new(
            "https://primary.example/v1",
            None,
            Some(LimitSource::UpstreamSharedPool),
        ));
        let lane1 = Arc::new(StreamStubClient::new(
            "https://lane1.example/v1",
            Some("partial-"),
            Some(LimitSource::UpstreamSharedPool),
        ));
        let lane2 = Arc::new(StreamStubClient::new(
            "https://lane2.example/v1",
            Some("full"),
            None,
        ));
        let wrapped = FailoverClient {
            primary: primary.clone() as Arc<dyn LlmClient>,
            lanes: vec![stream_lane(lane1.clone()), stream_lane(lane2.clone())],
            fallback_models: vec![],
        };
        let mut seen: Vec<String> = Vec::new();
        let mut sink = |d: StreamDelta<'_>| {
            if let StreamDelta::Content(t) = d {
                seen.push(t.to_string());
            }
        };
        let err = wrapped
            .chat_stream(&stub_req("m1"), &mut sink)
            .await
            .expect_err("lane emitted, so no replay onto lane2");
        assert!(
            err.is_failover_route(),
            "lane1 upstream error surfaces: {err:?}"
        );
        assert_eq!(
            seen,
            ["partial-"],
            "caller sees the emitted prefix exactly once"
        );
        assert_eq!(lane2.calls(), 0, "no second lane after emission");
    }

    #[tokio::test]
    async fn stream_failover_to_lane_before_first_delta() {
        use super::super::{LimitSource, StreamDelta};
        let primary = Arc::new(StreamStubClient::new(
            "https://primary.example/v1",
            None,
            Some(LimitSource::UpstreamSharedPool),
        ));
        let lane = Arc::new(StreamStubClient::new(
            "https://lane.example/v1",
            Some("ok-text"),
            None,
        ));
        let wrapped = FailoverClient {
            primary: primary.clone() as Arc<dyn LlmClient>,
            lanes: vec![stream_lane(lane.clone())],
            fallback_models: vec![],
        };
        let mut seen: Vec<String> = Vec::new();
        let mut sink = |d: StreamDelta<'_>| {
            if let StreamDelta::Content(t) = d {
                seen.push(t.to_string());
            }
        };
        wrapped
            .chat_stream(&stub_req("m1"), &mut sink)
            .await
            .expect("lane serves the stream");
        assert_eq!(seen, ["ok-text"]);
        assert_eq!(lane.calls(), 1);
    }
    /// Slow stub for the zero-timeout deadline test: every call parks for
    /// `delay` before answering, so a zero budget applied as a real
    /// deadline would kill it at once.
    struct SlowStubClient {
        key: String,
        delay: Duration,
    }

    #[async_trait]
    impl LlmClient for SlowStubClient {
        async fn chat(
            &self,
            req: &super::super::ChatRequest,
        ) -> super::super::Result<super::super::ChatResponse> {
            tokio::time::sleep(self.delay).await;
            Ok(super::super::ChatResponse {
                id: Some("slow-stub".to_string()),
                model: Some(req.model.clone()),
                choices: vec![crate::llm::Choice {
                    index: 0,
                    message: crate::llm::ResponseMessage {
                        role: Some("assistant".to_string()),
                        content: Some(format!("ok:{}", req.model)),
                        tool_calls: None,
                    },
                    finish_reason: Some("stop".to_string()),
                }],
                usage: None,
                service_tier: None,
            })
        }

        async fn chat_stream(
            &self,
            req: &super::super::ChatRequest,
            on_delta: &mut (dyn for<'a> FnMut(super::super::StreamDelta<'a>) + Send),
        ) -> super::super::Result<super::super::ChatResponse> {
            tokio::time::sleep(self.delay).await;
            on_delta(super::super::StreamDelta::Content("slow-ok"));
            Ok(super::super::ChatResponse {
                id: Some("slow-stub".to_string()),
                model: Some(req.model.clone()),
                choices: vec![crate::llm::Choice {
                    index: 0,
                    message: crate::llm::ResponseMessage {
                        role: Some("assistant".to_string()),
                        content: Some("slow-ok".to_string()),
                        tool_calls: None,
                    },
                    finish_reason: Some("stop".to_string()),
                }],
                usage: None,
                service_tier: None,
            })
        }

        fn scheduler_key(&self) -> String {
            self.key.clone()
        }
    }

    #[tokio::test]
    async fn deadline_client_zero_timeout_never_kills_chat_nor_stream() {
        use super::super::{LlmError, StreamDelta};
        let delay = Duration::from_millis(200);
        let slow = Arc::new(SlowStubClient {
            key: "https://slow.example/v1".to_string(),
            delay,
        });
        // Zero timeout is the passthrough arm of `DeadlineClient::within`:
        // the 200ms inner calls must complete, never die DeadlineExceeded.
        let passthrough = DeadlineClient::wrap(slow.clone() as Arc<dyn LlmClient>, Duration::ZERO);
        let started = std::time::Instant::now();
        let resp = tokio::time::timeout(Duration::from_secs(5), passthrough.chat(&stub_req("m1")))
            .await
            .expect("zero-timeout chat must not hang")
            .expect("zero timeout must never kill chat");
        assert!(
            started.elapsed() >= Duration::from_millis(150),
            "chat returned before the slow inner call finished"
        );
        let content = resp.choices[0].message.content.clone().unwrap_or_default();
        assert_eq!(content, "ok:m1");
        let mut seen: Vec<String> = Vec::new();
        let mut sink = |d: StreamDelta<'_>| {
            if let StreamDelta::Content(t) = d {
                seen.push(t.to_string());
            }
        };
        passthrough
            .chat_stream(&stub_req("m1"), &mut sink)
            .await
            .expect("zero timeout must never kill the stream");
        assert_eq!(seen, ["slow-ok"]);
        // Control: the same slow inner under a tiny nonzero deadline DOES
        // die — proves the stub is slow enough that zero-as-deadline would
        // have killed the calls above, so the passthrough arm saved them.
        let capped = DeadlineClient::wrap(slow as Arc<dyn LlmClient>, Duration::from_millis(30));
        let err = capped
            .chat(&stub_req("m1"))
            .await
            .expect_err("30ms deadline must kill the 200ms chat");
        assert!(
            matches!(err, LlmError::DeadlineExceeded { .. }),
            "expected DeadlineExceeded, got: {err}"
        );
    }
}
