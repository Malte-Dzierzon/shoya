//! In-process egress/relay pool (M3): endpoint picking with cooldown-skip
//! and automatic direct fallback. `reqwest`/`tokio`/`serde` only.
//!
//! The pool never adds a second sleep path: gating stays with the single
//! central [`crate::llm::client::scheduler_for`] + `acquire(Lane)` gate the
//! transports already consult per attempt. What the pool adds is *which*
//! client serves an attempt — a healthy proxy slot or, when every proxy is
//! cooling down (or no proxy is configured), the direct client. An empty
//! [`EgressConfig`] means the pool is never installed and the wire behavior
//! stays byte-identical.
//!
//! Health flows transport → pool: each [`crate::llm::client::OpenRouterClient`] built for the pool
//! carries the same [`EndpointHealth`] handle its slot holds, so 429/5xx/
//! stall observations land on the slot the request actually used. There is no
//! back-edge (the health handle is a leaf of atomics), hence no `Arc` cycle.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use crate::llm::client::{LlmClient, LlmError};
use crate::llm::egress::config::{EgressConfig, EgressStrategy};
use crate::llm::egress::health::EndpointHealth;

/// One routable endpoint: the client serving attempts plus the health handle
/// its transport reports into.
pub struct EndpointSlot {
    /// Provider base URL (identical for direct + proxy slots: the proxy is a
    /// transport-level HTTP proxy, not a relay base URL).
    pub base_url: String,
    /// Proxy this slot routes through (`None` = direct connection).
    pub proxy_url: Option<String>,
    /// Client serving this slot's attempts (proxied `reqwest` client inside).
    pub client: Arc<dyn LlmClient>,
    /// Central-scheduler key (the provider base URL, shared by all slots so
    /// the single `Retry-After` gate keeps applying).
    pub scheduler_key: String,
    /// Health/counters the slot's transport reports into (leaf: no back-edge).
    pub health: Arc<EndpointHealth>,
}

impl EndpointSlot {
    pub fn new(
        base_url: String,
        proxy_url: Option<String>,
        scheduler_key: String,
        client: Arc<dyn LlmClient>,
        health: Arc<EndpointHealth>,
    ) -> Self {
        Self {
            base_url,
            proxy_url,
            client,
            scheduler_key,
            health,
        }
    }
}

/// In-process pool: one direct slot plus zero or more proxy slots.
/// Immutable after construction; reloads build a new pool and swap the
/// registry, so in-flight attempts keep serving on the old one.
pub struct EgressPool {
    direct: Arc<EndpointSlot>,
    proxies: Vec<Arc<EndpointSlot>>,
    strategy: EgressStrategy,
    cooldown: Duration,
    cursor: AtomicUsize,
}

impl EgressPool {
    /// Build a pool around `direct` with prebuilt proxy slots. Callers build
    /// the proxy clients (same `ClientConfig`, `reqwest` proxy transport) and
    /// hand over the health handle each transport reports into.
    pub fn with_slots(
        cfg: &EgressConfig,
        direct: Arc<EndpointSlot>,
        proxies: Vec<Arc<EndpointSlot>>,
    ) -> Self {
        Self {
            direct,
            proxies,
            strategy: cfg.strategy,
            cooldown: cfg.cooldown(),
            cursor: AtomicUsize::new(0),
        }
    }

    pub fn has_proxies(&self) -> bool {
        !self.proxies.is_empty()
    }

    pub fn direct(&self) -> Arc<EndpointSlot> {
        Arc::clone(&self.direct)
    }

    pub fn cooldown(&self) -> Duration {
        self.cooldown
    }

    /// Pick the slot for one attempt: first healthy proxy in strategy order,
    /// the direct slot when every proxy is cooling down. Never blocks.
    pub fn route(&self) -> Arc<EndpointSlot> {
        if self.proxies.is_empty() {
            return Arc::clone(&self.direct);
        }
        match self.strategy {
            EgressStrategy::Sticky => {
                for slot in &self.proxies {
                    if !slot.health.is_cooling_down() {
                        return Arc::clone(slot);
                    }
                }
                Arc::clone(&self.direct)
            }
            EgressStrategy::Spread => {
                let start = self.cursor.fetch_add(1, Ordering::Relaxed);
                let n = self.proxies.len();
                for i in 0..n {
                    let slot = &self.proxies[(start + i) % n];
                    if !slot.health.is_cooling_down() {
                        return Arc::clone(slot);
                    }
                }
                Arc::clone(&self.direct)
            }
        }
    }

    /// Route only when `key` is this pool's direct endpoint key; anything
    /// else (other providers, mocks) passes through untouched.
    pub fn route_for_key(&self, key: &str) -> Option<Arc<EndpointSlot>> {
        if self.proxies.is_empty() || key != self.direct.scheduler_key {
            return None;
        }
        Some(self.route())
    }

    /// Rebuild against a new config, reusing the health handle of every slot
    /// whose proxy URL survives (cooldown/counters persist across reloads)
    /// and minting fresh handles only for new URLs. Slot *clients* always
    /// come from the caller, so only changed endpoints get new `reqwest`
    /// clients while survivors keep serving on theirs until the swap.
    pub fn refresh(
        &self,
        cfg: &EgressConfig,
        direct: (Arc<dyn LlmClient>, Arc<EndpointHealth>),
        proxies: Vec<(String, Arc<dyn LlmClient>, Arc<EndpointHealth>)>,
    ) -> Self {
        let (direct_client, fresh_direct_health) = direct;
        let key = direct_client.scheduler_key();
        let direct_health = if key == self.direct.scheduler_key {
            Arc::clone(&self.direct.health)
        } else {
            fresh_direct_health
        };
        let direct_slot = Arc::new(EndpointSlot::new(
            key.clone(),
            None,
            key,
            direct_client,
            direct_health,
        ));
        let wanted = cfg.proxy_urls();
        let mut slots = Vec::with_capacity(wanted.len());
        for (url, client, fresh_health) in proxies {
            if !wanted.iter().any(|w| w == &url) {
                continue;
            }
            let health = self
                .proxies
                .iter()
                .find(|s| s.proxy_url.as_deref() == Some(url.as_str()))
                .map(|s| Arc::clone(&s.health))
                .unwrap_or(fresh_health);
            slots.push(Arc::new(EndpointSlot::new(
                direct_slot.base_url.clone(),
                Some(url),
                direct_slot.scheduler_key.clone(),
                client,
                health,
            )));
        }
        Self {
            direct: direct_slot,
            proxies: slots,
            strategy: cfg.strategy,
            cooldown: cfg.cooldown(),
            cursor: AtomicUsize::new(0),
        }
    }

    /// Feed a terminal attempt outcome back into the slot's cooldown.
    pub fn mark_failure(&self, slot: &EndpointSlot, kind: FailureKind) -> Duration {
        match kind {
            FailureKind::RateLimited { retry_after } => {
                slot.health.note_rate_limited(retry_after, self.cooldown)
            }
            FailureKind::Server5xx => slot.health.note_5xx(self.cooldown),
            FailureKind::Stall => slot.health.note_stall(self.cooldown),
            FailureKind::Transport => slot.health.note_transport_error(self.cooldown),
        }
    }

    /// A clean attempt resets the slot's failure streak.
    pub fn note_success(&self, slot: &EndpointSlot) {
        slot.health.note_success();
    }
}

/// Why an attempt failed, as far as egress routing cares.
#[derive(Debug, Clone, Copy)]
pub enum FailureKind {
    RateLimited { retry_after: u64 },
    Server5xx,
    Stall,
    Transport,
}

impl FailureKind {
    /// Classify a terminal [`LlmError`]; `None` means the failure carries no
    /// egress signal (content blocks, 4xx, parse faults, …).
    pub fn from_llm_error(e: &LlmError) -> Option<FailureKind> {
        match e {
            LlmError::RateLimited { retry_after, .. } => Some(FailureKind::RateLimited {
                retry_after: *retry_after,
            }),
            LlmError::StreamStall { .. } => Some(FailureKind::Stall),
            LlmError::Transport(_) | LlmError::BodyDecode { .. } => Some(FailureKind::Transport),
            LlmError::Api { status, .. } if (500..600).contains(status) => {
                Some(FailureKind::Server5xx)
            }
            _ => None,
        }
    }
}

/// A routed attempt: the client to use plus the pool/slot to report back to.
pub struct Routed {
    pub pool: Arc<EgressPool>,
    pub slot: Arc<EndpointSlot>,
}

/// Route `client` through the installed pool when it serves this pool's
/// direct endpoint; otherwise return it unchanged with no slot. Empty config
/// (no installed pool) always passes through: byte-identical wire behavior.
pub fn route_client(client: &Arc<dyn LlmClient>) -> (Arc<dyn LlmClient>, Option<Routed>) {
    let Some(pool) = pool_registry().get() else {
        return (Arc::clone(client), None);
    };
    let Some(slot) = pool.route_for_key(&client.scheduler_key()) else {
        return (Arc::clone(client), None);
    };
    (
        Arc::clone(&slot.client),
        Some(Routed { pool, slot }),
    )
}

pub struct PoolRegistry {
    inner: std::sync::RwLock<Option<Arc<EgressPool>>>,
}

impl PoolRegistry {
    fn new() -> Self {
        Self {
            inner: std::sync::RwLock::new(None),
        }
    }

    fn get(&self) -> Option<Arc<EgressPool>> {
        self.inner.read().ok().and_then(|g| g.clone())
    }

    fn set(&self, pool: Arc<EgressPool>) {
        if let Ok(mut g) = self.inner.write() {
            *g = Some(pool);
        }
    }
}

/// Global pool home. The `RwLock` is only ever held for a pointer clone/swap
/// (never across `.await`).
pub fn pool_registry() -> &'static PoolRegistry {
    static REG: std::sync::LazyLock<PoolRegistry> = std::sync::LazyLock::new(PoolRegistry::new);
    &REG
}

/// Install `pool` as the routing table consulted by [`route_client`].
/// Called from `ClientSet::build` (fresh process, settings save, provider
/// re-key): no background thread, no file watch — the settings-save hook is
/// the reload path.
pub fn install_pool(pool: EgressPool) -> Arc<EgressPool> {
    let pool = Arc::new(pool);
    pool_registry().set(Arc::clone(&pool));
    pool
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::mock::MockClient;

    fn slot_for(client: Arc<dyn LlmClient>) -> Arc<EndpointSlot> {
        let key = client.scheduler_key();
        Arc::new(EndpointSlot::new(
            key.clone(),
            None,
            key,
            client,
            Arc::new(EndpointHealth::new()),
        ))
    }

    fn proxy_slot(url: &str) -> Arc<EndpointSlot> {
        let client: Arc<dyn LlmClient> = Arc::new(MockClient::new(""));
        let key = client.scheduler_key();
        Arc::new(EndpointSlot::new(
            format!("https://proxy-base.example/{url}"),
            Some(url.to_string()),
            key,
            client,
            Arc::new(EndpointHealth::new()),
        ))
    }

    fn direct() -> Arc<dyn LlmClient> {
        Arc::new(MockClient::new(""))
    }

    fn pool_with(proxies: usize, strategy: EgressStrategy) -> (EgressPool, Arc<dyn LlmClient>) {
        let d = direct();
        let urls: Vec<String> = (0..proxies).map(|i| format!("http://127.0.0.1:900{i}")).collect();
        let proxy_slots: Vec<Arc<EndpointSlot>> =
            urls.iter().map(|u| proxy_slot(u)).collect();
        let direct_slot = slot_for(Arc::clone(&d));
        let cfg = EgressConfig {
            proxies: urls,
            strategy,
            ..Default::default()
        };
        (
            EgressPool::with_slots(&cfg, direct_slot, proxy_slots),
            d,
        )
    }

    #[test]
    fn empty_config_pool_routes_direct_only() {
        let cfg = EgressConfig::default();
        let d = direct();
        let pool = EgressPool::with_slots(&cfg, slot_for(Arc::clone(&d)), vec![]);
        assert!(!pool.has_proxies());
        let slot = pool.route();
        assert!(Arc::ptr_eq(&slot.client, &d));
    }

    #[test]
    fn cooldown_skips_proxy_falls_back_to_direct() {
        let (pool, d) = pool_with(1, EgressStrategy::Sticky);
        let slot = Arc::clone(&pool.proxies[0]);
        pool.mark_failure(&slot, FailureKind::Transport);
        assert!(slot.health.is_cooling_down());
        let chosen = pool.route();
        assert!(Arc::ptr_eq(&chosen.client, &d));
    }

    #[test]
    fn refresh_reuses_health_for_surviving_urls() {
        let (pool, _) = pool_with(1, EgressStrategy::Sticky);
        let old_health = Arc::clone(&pool.proxies[0].health);
        pool.mark_failure(&pool.proxies[0], FailureKind::Transport);
        assert!(old_health.is_cooling_down());
        let cfg = EgressConfig {
            proxies: vec!["http://127.0.0.1:9000".to_string()],
            ..Default::default()
        };
        let d2 = direct();
        let refreshed = pool.refresh(
            &cfg,
            (Arc::clone(&d2), Arc::new(EndpointHealth::new())),
            vec![(
                "http://127.0.0.1:9000".to_string(),
                direct(),
                Arc::new(EndpointHealth::new()),
            )],
        );
        assert!(refreshed.has_proxies());
        // Cooldown survived the reload: same health handle, still cooling.
        assert!(Arc::ptr_eq(&refreshed.proxies[0].health, &old_health));
        assert!(refreshed.proxies[0].health.is_cooling_down());
    }

    #[test]
    fn refresh_drops_removed_urls() {
        let (pool, _) = pool_with(1, EgressStrategy::Sticky);
        let cfg = EgressConfig::default();
        let d2 = direct();
        let refreshed = pool.refresh(
            &cfg,
            (Arc::clone(&d2), Arc::new(EndpointHealth::new())),
            vec![],
        );
        assert!(!refreshed.has_proxies());
        assert!(Arc::ptr_eq(&refreshed.direct.client, &d2));
    }

    #[test]
    fn route_for_key_rejects_foreign_keys() {
        let (pool, _) = pool_with(1, EgressStrategy::Sticky);
        assert!(pool.route_for_key("nope").is_none());
        let key = pool.direct.scheduler_key.clone();
        assert!(pool.route_for_key(&key).is_some());
        let empty = EgressPool::with_slots(&EgressConfig::default(), slot_for(direct()), vec![]);
        assert!(empty.route_for_key(&key).is_none());
    }

    #[test]
    fn spread_avoids_cooling_slot() {
        let (pool, _) = pool_with(2, EgressStrategy::Spread);
        pool.mark_failure(&pool.proxies[0], FailureKind::Transport);
        // First proxy cooling: every route must avoid it.
        for _ in 0..8 {
            let chosen = pool.route();
            assert!(!Arc::ptr_eq(&chosen.client, &pool.proxies[0].client));
        }
    }

    #[test]
    fn failure_kind_mapping() {
        let rl = LlmError::RateLimited {
            retry_after: 7,
            message: "slow".into(),
            limit_source: None,
            reset_after_secs: None,
        };
        assert!(matches!(
            FailureKind::from_llm_error(&rl),
            Some(FailureKind::RateLimited { retry_after: 7 })
        ));
        let api = LlmError::Api {
            status: 503,
            message: "x".into(),
        };
        assert!(matches!(
            FailureKind::from_llm_error(&api),
            Some(FailureKind::Server5xx)
        ));
        let ok4 = LlmError::Api {
            status: 400,
            message: "x".into(),
        };
        assert!(FailureKind::from_llm_error(&ok4).is_none());
        let stall = LlmError::StreamStall {
            status: 200,
            headers: String::new(),
            total_bytes: 0,
            idle_secs: 90,
        };
        assert!(matches!(
            FailureKind::from_llm_error(&stall),
            Some(FailureKind::Stall)
        ));
    }
}
