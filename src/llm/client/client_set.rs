//! Live clients keyed by provider (moved verbatim from `super`; behavior unchanged).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;

use super::{
    ChatRequest, ChatResponse, ClientConfig, GOOGLE_INTERACTIONS_BASE_URL, LlmClient,
    OPENCODEGO_BASE_URL, OpenRouterClient, Result, RetryPolicy, StreamDelta, TOKENROUTER_BASE_URL,
};
use crate::debug::calls::DebugClient;
use crate::llm::decisions::{
    DECISIONS_TIMEOUT, DecisionsBackend, DecisionsClient, OPENROUTER_DECISIONS_URL,
    SystemOneHandle, TYPESAFE_SYSTEMONE_URL,
};
use crate::llm::egress::{EgressPool, EndpointHealth, EndpointSlot, install_pool};
use crate::llm::google::GoogleInteractionsClient;
use crate::model::{AgentModel, AppConfig, DecisionsProvider, Provider};

/// One extra provider lane: a direct client for another base URL plus the
/// models it serves (empty = every model). Same transport as the default
/// client, but a new scheduler key — a 429 gate on one lane never blocks
/// another. The shared-URL egress pool stays on the default client only.
#[derive(Clone)]
pub struct LaneClient {
    /// Direct client for the lane's endpoint.
    pub client: Arc<dyn LlmClient>,
    /// Normalized base URL (trailing slashes trimmed).
    pub base_url: String,
    /// Models this lane serves; empty means every model.
    pub models: Vec<String>,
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
        crate::llm::debug_log::append(&format!(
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

/// Live clients keyed by [`Provider`], built once per run from the resolved keys.
/// Each agent routes to the client for its configured provider.
#[derive(Clone, Default)]
pub struct ClientSet {
    openrouter: Option<Arc<dyn LlmClient>>,
    tokenrouter: Option<Arc<dyn LlmClient>>,
    opencodego: Option<Arc<dyn LlmClient>>,
    google: Option<Arc<dyn LlmClient>>,
    cloudflare: Option<Arc<dyn LlmClient>>,
    /// System One decisions backend. Not an `LlmClient` — a decisions model
    /// answers typed questions and cannot serve an agent — so it sits beside the
    /// provider slots rather than in them.
    decisions: Option<Arc<dyn DecisionsBackend>>,
    /// Extra lanes from `AppConfig::extra_lanes`, in config order.
    lanes: Vec<LaneClient>,
    /// Fallback model ids, tried in order after an upstream failover.
    fallback_models: Vec<String>,
}

impl ClientSet {
    pub fn build(cfg: &AppConfig) -> Result<Self> {
        let openrouter = match crate::config::resolve_api_key(cfg) {
            Some(key) => Some(Self::openrouter_client(
                cfg,
                ClientConfig::from_app_config(cfg, key),
            )?),
            None => None,
        };
        let tokenrouter = match crate::config::resolve_tokenrouter_key(cfg) {
            Some(key) => Some(DebugClient::wrap(
                Arc::new(OpenRouterClient::new(ClientConfig::for_endpoint(
                    cfg,
                    TOKENROUTER_BASE_URL,
                    key,
                ))?) as Arc<dyn LlmClient>,
                "tokenrouter",
            )),
            None => None,
        };
        let opencodego = match crate::config::resolve_opencode_key(cfg) {
            Some(key) => Some(DebugClient::wrap(
                Arc::new(OpenRouterClient::new(ClientConfig::for_endpoint(
                    cfg,
                    OPENCODEGO_BASE_URL,
                    key,
                ))?) as Arc<dyn LlmClient>,
                "opencode-go",
            )),
            None => None,
        };
        let google = match crate::config::resolve_google_key(cfg) {
            Some(key) => Some(DebugClient::wrap(
                Arc::new(GoogleInteractionsClient::new(ClientConfig::for_endpoint(
                    cfg,
                    GOOGLE_INTERACTIONS_BASE_URL,
                    key,
                ))?) as Arc<dyn LlmClient>,
                "google",
            )),
            None => None,
        };
        let cloudflare = match crate::config::resolve_cloudflare_credentials(cfg) {
            Some((account_id, api_token)) => Some(DebugClient::wrap(
                Arc::new(OpenRouterClient::new(
                    ClientConfig::for_cloudflare_workers_ai(cfg, &account_id, api_token),
                )?) as Arc<dyn LlmClient>,
                "cloudflare",
            )),
            None => None,
        };
        let lanes = Self::extra_lanes(cfg)?;
        let fallback_models = cfg.fallback_models.clone();
        Ok(Self {
            openrouter: Self::with_failover(openrouter, &lanes, &fallback_models),
            tokenrouter: Self::with_failover(tokenrouter, &lanes, &fallback_models),
            google: Self::with_failover(google, &lanes, &fallback_models),
            cloudflare: Self::with_failover(cloudflare, &lanes, &fallback_models),
            opencodego: Self::with_failover(opencodego, &lanes, &fallback_models),
            decisions: build_decisions(cfg)?,
            lanes,
            fallback_models,
        })
    }

    /// Wrap a provider client in [`FailoverClient`] when lanes or fallback
    /// models are configured; otherwise return it untouched (byte-identical
    /// legacy behavior, no extra call layer).
    fn with_failover(
        primary: Option<Arc<dyn LlmClient>>,
        lanes: &[LaneClient],
        fallback_models: &[String],
    ) -> Option<Arc<dyn LlmClient>> {
        let primary = primary?;
        if lanes.is_empty() && fallback_models.is_empty() {
            return Some(primary);
        }
        Some(Arc::new(FailoverClient {
            primary,
            lanes: lanes.to_vec(),
            fallback_models: fallback_models.to_vec(),
        }) as Arc<dyn LlmClient>)
    }

    /// Default OpenRouter client, pooled when `cfg.egress` configures proxies
    /// (M3). An empty proxy list returns the direct client untouched
    /// (byte-identical wire behavior). A malformed proxy URL skips that slot
    /// with a debug-log line — startup never fails for a bad proxy entry.
    fn openrouter_client(cfg: &AppConfig, client_cfg: ClientConfig) -> Result<Arc<dyn LlmClient>> {
        if !cfg.egress.is_enabled() {
            return Ok(DebugClient::wrap(
                Arc::new(OpenRouterClient::new(client_cfg)?) as Arc<dyn LlmClient>,
                "openrouter",
            ));
        }
        let direct_health = Arc::new(EndpointHealth::new());
        let direct: Arc<dyn LlmClient> = DebugClient::wrap(
            Arc::new(
                OpenRouterClient::new(client_cfg.clone())?
                    .with_egress_health(Arc::clone(&direct_health)),
            ) as Arc<dyn LlmClient>,
            "openrouter",
        );
        let key = direct.scheduler_key();
        let direct_slot = Arc::new(EndpointSlot::new(
            key.clone(),
            None,
            key,
            Arc::clone(&direct),
            direct_health,
        ));
        let mut slots = Vec::new();
        for url in cfg.egress.proxy_urls() {
            let health = Arc::new(EndpointHealth::new());
            match OpenRouterClient::new_with_proxy(client_cfg.clone(), &url) {
                Ok(proxied) => {
                    let client: Arc<dyn LlmClient> = DebugClient::wrap(
                        Arc::new(proxied.with_egress_health(Arc::clone(&health)))
                            as Arc<dyn LlmClient>,
                        "openrouter",
                    );
                    slots.push(Arc::new(EndpointSlot::new(
                        client_cfg.base_url.clone(),
                        Some(url),
                        client.scheduler_key(),
                        client,
                        health,
                    )));
                }
                Err(e) => {
                    crate::llm::debug_log::append(&format!(
                        "◉ egress: skipping malformed proxy slot ({e})"
                    ));
                }
            }
        }
        install_pool(EgressPool::with_slots(&cfg.egress, direct_slot, slots));
        Ok(direct)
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
                    crate::llm::debug_log::append(&format!(
                        "◉ extra {} ready ({} models)",
                        super::wire_flags::lane_label(&base_url, index),
                        lane.models.len(),
                    ));
                    lanes.push(LaneClient {
                        client: DebugClient::wrap(
                            Arc::new(client) as Arc<dyn LlmClient>,
                            "openrouter",
                        ),
                        base_url,
                        models: lane.models.clone(),
                    });
                }
                Err(e) => {
                    crate::llm::debug_log::append(&format!(
                        "◉ extra lane skipped ({e}): {base_url}"
                    ));
                }
            }
        }
        Ok(lanes)
    }

    /// Extra lanes from the config, in config order (empty when none are
    /// configured).
    pub fn lanes(&self) -> &[LaneClient] {
        &self.lanes
    }

    /// Fallback model ids, tried in order after an upstream failover.
    pub fn fallback_models(&self) -> &[String] {
        &self.fallback_models
    }

    /// First lane on a different endpoint than `failed_key` — the failover
    /// target after an upstream-shared-pool 429 surfaces at once instead of
    /// waiting. `None` when no lane is configured or every lane shares the
    /// failed endpoint.
    pub fn try_next_lane(&self, failed_key: &str) -> Option<Arc<dyn LlmClient>> {
        self.lanes
            .iter()
            .find(|lane| lane.client.scheduler_key() != failed_key)
            .map(|lane| Arc::clone(&lane.client))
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
        }
    }

    /// The client for an agent's configured provider.
    pub fn for_agent(&self, agent: &AgentModel) -> Option<Arc<dyn LlmClient>> {
        self.for_provider(agent.provider)
    }

    /// The System One review-gate backend, when the gate is on and its
    /// transport has a key.
    pub fn decisions(&self) -> Option<Arc<dyn DecisionsBackend>> {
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
    }

    /// A set with a single client serving the default (OpenRouter) provider.
    /// Test-only: production builds wire the full set from the config.
    #[cfg(test)]
    pub fn single(client: Arc<dyn LlmClient>) -> Self {
        Self {
            openrouter: Some(client),
            tokenrouter: None,
            opencodego: None,
            google: None,
            cloudflare: None,
            decisions: None,
            lanes: Vec::new(),
            fallback_models: Vec::new(),
        }
    }

    /// Inject a review-gate backend (used by tests, and by the settings save
    /// path when only the gate configuration changed).
    #[cfg(test)]
    pub fn with_decisions(mut self, backend: Arc<dyn DecisionsBackend>) -> Self {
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
        }
        self
    }
}

/// A System One handle built straight from config, for paths that run before a
/// `ClientSet` exists — EPUB import happens before a project is open.
pub fn system_one_from_config(cfg: &AppConfig) -> Option<SystemOneHandle> {
    SystemOneHandle::new(build_decisions(cfg).ok().flatten(), &cfg.system_one)
}

/// Build the System One backend for the configured transport, or `None` when
/// every judgement is off or the transport has no key. A missing key is not an
/// error: System One is optional and each caller falls back to its
/// deterministic path.
fn build_decisions(cfg: &AppConfig) -> Result<Option<Arc<dyn DecisionsBackend>>> {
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
    Ok(Some(Arc::new(client) as Arc<dyn DecisionsBackend>))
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
    fn extra_lanes_provide_fallback_targets_with_distinct_keys() {
        let set = ClientSet::build(&cfg_with_lanes()).expect("lanes build");
        assert_eq!(set.lanes().len(), 2);
        // New lanes are new scheduler keys: a 429 gate on one never blocks
        // the other. The trailing slash normalizes away.
        let first = set.lanes()[0].client.scheduler_key();
        let second = set.lanes()[1].client.scheduler_key();
        assert_ne!(first, second);
        assert_eq!(first, "https://lane-one.example/v1");
        assert_eq!(second, "https://lane-two.example/v1");
        assert_eq!(set.lanes()[1].models, vec!["special".to_string()]);
        // Failover skips the failed endpoint and keeps the rest.
        let next = set.try_next_lane(&first).expect("another lane");
        assert_eq!(next.scheduler_key(), second);
        let next = set.try_next_lane("unknown-endpoint").expect("first lane");
        assert_eq!(next.scheduler_key(), first);
        // Fallback models ride along for the model-level failover.
        assert_eq!(set.fallback_models(), ["fallback-a", "fallback-b"]);
    }

    #[test]
    fn no_lanes_means_no_failover_target() {
        let set = ClientSet::build(&AppConfig::default()).expect("builds without keys");
        assert!(set.lanes().is_empty());
        assert!(set.fallback_models().is_empty());
        assert!(set.try_next_lane("https://x.example/v1").is_none());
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
                base_url: "https://lane.example/v1".to_string(),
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
                base_url: "https://lane.example/v1".to_string(),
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
        let base_url = client.key.clone();
        LaneClient {
            client: client as Arc<dyn LlmClient>,
            base_url,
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
}
