use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::cache::{cache_dir, read_cache_in, write_cache};
use crate::llm::client::wire_flags::provider_spec;
use crate::model::{AgentModel, ModelSet, Provider};

/// How long a cached model list stays fresh before `refresh` refetches.
pub const CACHE_TTL_SECS: u64 = 24 * 3600;
/// Per-request HTTP timeout for a list fetch (lists are small; a slow
/// gateway should fail over to the stale cache, not stall a picker).
pub(super) const FETCH_TIMEOUT: Duration = Duration::from_secs(10);
/// Body cap for one list response (M8): several hundred KB is normal for a
/// full catalogue; past 2 MB the payload is not a model list we can use.
pub(super) const MAX_BODY_BYTES: usize = 2_000_000;
/// Hard page cap for the paginated Google / Cloudflare lists.
pub(super) const MAX_PAGES: usize = 20;
/// One model as offered by a provider's list endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelInfo {
    /// Provider model id, exactly what a chat request should send.
    pub id: String,
    /// Human-facing label (the provider's display name, else the id).
    pub label: String,
    /// Context window in tokens, when the provider reports one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<u64>,
}
/// A cached model list with its fetch time and freshness at read time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedModels {
    pub provider: Provider,
    pub models: Vec<ModelInfo>,
    /// Unix seconds when this list was fetched from the provider.
    pub fetched_at_unix_secs: u64,
    /// `true` while younger than [`CACHE_TTL_SECS`].
    pub fresh: bool,
}
/// Model-list failures. Fetch failures fall back to a stale cache inside
/// `refresh*` when one exists; they only surface with no cache at all.
#[derive(Debug, thiserror::Error)]
pub enum ModelsError {
    #[error("no API key configured for provider {provider:?}")]
    MissingKey { provider: Provider },
    #[error("no Cloudflare account id / API token configured")]
    MissingCloudflareCredentials,
    #[error("model list request to {provider:?} failed with HTTP {status}: {message}")]
    Http {
        provider: Provider,
        status: u16,
        message: String,
    },
    #[error("model list transport error for {provider:?}: {source}")]
    Transport {
        provider: Provider,
        source: reqwest::Error,
    },
    #[error("could not parse model list from {provider:?}: {message}")]
    Parse { provider: Provider, message: String },
    #[error("provider {provider:?} returned an empty model list")]
    Empty { provider: Provider },
    #[error("model cache I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("model cache JSON error: {0}")]
    Json(#[from] serde_json::Error),
}
/// Serde (kebab-case) name of a provider — also its cache-file slug. The
/// registry row is the source; a serde rename must move with it.
pub fn provider_slug(provider: Provider) -> &'static str {
    provider_spec(provider).slug
}
/// Offline-fallback seed merge (research M4): models first, with any seed
/// id not already listed prepended in seed order as a bare [`ModelInfo`]
/// (label = id, no known context). A picker passes, highest priority
/// first: the agent's configured id, remembered `provider_models`, and
/// `Provider::default_model()`. Pure list surgery, no I/O.
pub fn with_seeds(models: Vec<ModelInfo>, seeds: &[&str]) -> Vec<ModelInfo> {
    let mut out: Vec<ModelInfo> = Vec::new();
    for seed in seeds {
        let seed = seed.trim();
        if seed.is_empty() || out.iter().any(|m| m.id == seed) {
            continue;
        }
        if models.iter().any(|m| m.id == seed) {
            continue;
        }
        out.push(ModelInfo {
            id: seed.to_string(),
            label: seed.to_string(),
            context: None,
        });
    }
    out.extend(models);
    out
}
/// Seeds every agent's ids for `provider`: the live models, the remembered
/// per-provider models, and the provider default. A picker merges these over
/// the cache via [`with_seeds`], so a refresh keeps what is configured even
/// when the fetch fails or omits it.
pub fn seeds_for(set: &ModelSet, provider: Provider) -> Vec<String> {
    let mut seeds = vec![provider.default_model().to_string()];
    let mut agents: Vec<&AgentModel> = Vec::with_capacity(6);
    agents.extend([
        &set.orchestrator,
        &set.translator,
        &set.reviewer,
        &set.refine,
    ]);
    agents.extend(set.repair.as_ref());
    agents.extend(set.curator.as_ref());
    for agent in agents {
        if agent.provider == provider && !agent.model.trim().is_empty() {
            seeds.push(agent.model.clone());
        }
        if let Some(remembered) = agent.provider_models.get(&provider) {
            seeds.push(remembered.clone());
        }
    }
    seeds
}
/// Remember every agent's model under its provider (best effort, sync).
/// Called after the config is saved, so a picker choice lands in the cache
/// files the GUI reads alongside the config. Never touches `fetched_at`,
/// so a remembered id cannot mask a stale list.
pub fn remember_models(set: &ModelSet) {
    remember_models_in(&cache_dir(), set);
}
/// [`remember_models`] under an explicit cache directory.
pub fn remember_models_in(dir: &Path, set: &ModelSet) {
    let mut agents: Vec<&AgentModel> = Vec::with_capacity(6);
    agents.extend([
        &set.orchestrator,
        &set.translator,
        &set.reviewer,
        &set.refine,
    ]);
    agents.extend(set.repair.as_ref());
    agents.extend(set.curator.as_ref());
    let mut by_provider: BTreeMap<Provider, Vec<String>> = BTreeMap::new();
    for agent in agents {
        let model = agent.model.trim();
        if !model.is_empty() {
            by_provider
                .entry(agent.provider)
                .or_default()
                .push(model.to_string());
        }
    }
    for (provider, ids) in by_provider {
        let cached = read_cache_in(provider, dir);
        let mut models = cached
            .as_ref()
            .map(|c| c.models.clone())
            .unwrap_or_default();
        if ids.iter().all(|id| models.iter().any(|m| m.id == *id)) {
            continue;
        }
        for id in ids {
            if !models.iter().any(|m| m.id == id) {
                models.push(ModelInfo {
                    id: id.clone(),
                    label: id,
                    context: None,
                });
            }
        }
        let fetched_at = cached.map(|c| c.fetched_at_unix_secs).unwrap_or(0);
        let _ = write_cache(provider, dir, &models, fetched_at);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::models::cache::cache_path_in;
    use crate::llm::models::test_support::sample;

    #[test]
    fn slug_matches_serde_name_for_every_provider() {
        for p in Provider::ALL {
            let serde_name = serde_json::to_string(&p).expect("provider serializes");
            assert_eq!(serde_name, format!("\"{}\"", provider_slug(p)));
            let path = cache_path_in(p, Path::new("/tmp/x"));
            assert_eq!(
                path.file_name().expect("file name").to_string_lossy(),
                format!("models-{}.json", provider_slug(p))
            );
        }
    }
    #[test]
    fn with_seeds_prepends_missing_ids_in_priority_order() {
        let got = with_seeds(
            vec![sample("catalog")],
            &[
                "configured-id",
                "catalog",
                "",
                "remembered",
                "configured-id",
            ],
        );
        let ids: Vec<&str> = got.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["configured-id", "remembered", "catalog"]);
        assert_eq!(got[0].label, "configured-id");
        assert_eq!(got[0].context, None);
    }
}
