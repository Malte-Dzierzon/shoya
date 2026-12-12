//! Optional egress/relay pool configuration (M3.1).
//!
//! Empty (the default) means direct connections with byte-identical wire
//! behavior: transports only consult the pool when
//! [`EgressConfig::is_enabled`]. Every field carries a `serde` default so
//! older `config.json` files load unchanged.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::llm::client::HOLD_MAX_SECS as SCHEDULER_HOLD_MAX_SECS;

/// How the pool picks a healthy endpoint for one attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EgressStrategy {
    /// First healthy endpoint wins (direct is slot 0, so it stays preferred
    /// while it answers). Simplest; keeps sessions sticky.
    #[default]
    Sticky,
    /// Round-robin over healthy endpoints. Spreads load across the pool.
    Spread,
}

/// Optional in-process egress pool. Absent/empty in `AppConfig` keeps the
/// current direct path; a non-empty `proxies` list adds relay endpoints with
/// cooldown-skip and automatic direct fallback. No secrets live here: entries
/// are endpoint URLs only, proxy credentials come from the environment.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EgressConfig {
    /// Relay/proxy server URLs, one per endpoint (`http://127.0.0.1:8080`).
    /// Empty = direct only. Order is the sticky preference order.
    #[serde(default)]
    pub proxies: Vec<String>,
    /// Endpoint picking among the healthy slots.
    #[serde(default)]
    pub strategy: EgressStrategy,
    /// Per-endpoint cooldown after a failure, in seconds (clamped to 1..=60).
    #[serde(default = "default_cooldown_secs")]
    pub cooldown_secs: u64,
    /// Advisory in-flight cap the pool reports. Queue-drain itself stays with
    /// the existing Semaphore+AIMD; the pool never adds a second sleep path.
    #[serde(default = "default_max_inflight")]
    pub max_inflight: usize,
}

fn default_cooldown_secs() -> u64 {
    30
}

fn default_max_inflight() -> usize {
    4
}

impl Default for EgressConfig {
    fn default() -> Self {
        Self {
            proxies: Vec::new(),
            strategy: EgressStrategy::default(),
            cooldown_secs: default_cooldown_secs(),
            max_inflight: default_max_inflight(),
        }
    }
}

impl EgressConfig {
    /// True once at least one non-blank proxy URL is configured. `false`
    /// keeps the byte-identical direct wire path.
    pub fn is_enabled(&self) -> bool {
        self.proxies.iter().any(|p| !p.trim().is_empty())
    }

    /// Configured proxy URLs (trimmed, empties dropped), in preference order.
    pub fn proxy_urls(&self) -> Vec<String> {
        self.proxies
            .iter()
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty())
            .collect()
    }

    /// Effective per-endpoint cooldown. Bounded by the central scheduler hold
    /// ceiling so one hold step never stalls dispatch past 60 s (R1).
    pub fn cooldown(&self) -> Duration {
        Duration::from_secs(self.cooldown_secs.clamp(1, SCHEDULER_HOLD_MAX_SECS))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_direct_only() {
        let cfg = EgressConfig::default();
        assert!(!cfg.is_enabled());
        assert!(cfg.proxy_urls().is_empty());
        assert_eq!(cfg.strategy, EgressStrategy::Sticky);
    }

    #[test]
    fn legacy_json_without_egress_loads_disabled() {
        let cfg: EgressConfig = serde_json::from_str("{}").expect("empty loads");
        assert!(!cfg.is_enabled());
        assert_eq!(cfg.cooldown_secs, 30);
        assert_eq!(cfg.max_inflight, 4);
    }

    #[test]
    fn blank_entries_do_not_enable() {
        let cfg: EgressConfig =
            serde_json::from_str(r#"{"proxies":["  ",""]}"#).expect("blanks parse");
        assert!(!cfg.is_enabled());
        assert!(cfg.proxy_urls().is_empty());
    }

    #[test]
    fn cooldown_is_capped_at_scheduler_ceiling() {
        let cfg: EgressConfig =
            serde_json::from_str(r#"{"cooldown_secs":3600}"#).expect("large cooldown parses");
        assert_eq!(cfg.cooldown(), Duration::from_secs(60));
        let cfg: EgressConfig =
            serde_json::from_str(r#"{"cooldown_secs":0}"#).expect("zero cooldown parses");
        assert_eq!(cfg.cooldown(), Duration::from_secs(1));
    }

    #[test]
    fn strategy_parses_lowercase() {
        let cfg: EgressConfig =
            serde_json::from_str(r#"{"strategy":"spread"}"#).expect("spread parses");
        assert_eq!(cfg.strategy, EgressStrategy::Spread);
    }
}
