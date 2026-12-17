//! Provider model-list backend: per-provider `/models` fetch, file cache,
//! and the public API a model picker consumes (`list_cached` for a
//! synchronous, offline display; `refresh`/`refresh_forced` async). No UI
//! lives here — picker workers map [`ModelInfo`] onto their widgets.
//!
//! Transports follow the existing split: OpenRouter / Tokenrouter /
//! OpenCodeGo / Cloudflare speak OpenAI-compatible wire shapes (Cloudflare
//! with its own account-scoped envelope), Google uses the Gemini models
//! list. Keys come from the same resolvers the chat clients use
//! (`crate::config::resolve_*`), so env > saved config > key file exactly
//! as elsewhere. OpenRouter's list endpoint needs no key; every other
//! provider degrades to a [`ModelsError::MissingKey`] (and then, when a
//! cache file exists, to that stale cache) instead of a fabricated list.
//!
//! Cache file: `~/.cache/honya/models-<provider>.json` (XDG-aware, see
//! [`cache_dir`]), TTL [`CACHE_TTL_SECS`] (24h). Writes are atomic
//! (temp -> flush -> rename, 0600 on Unix). A failed or empty fetch never
//! overwrites a usable cache; with no cache at all the error propagates.

mod cache;
mod catalog;
mod fetch;
mod parse;

pub use cache::{
    cache_dir, cache_fresh, cache_fresh_in, cache_path_in, list_cached, list_cached_ids,
    list_cached_ids_in, list_cached_in, read_cache_in,
};
pub use catalog::{
    CACHE_TTL_SECS, CachedModels, ModelInfo, ModelsError, provider_slug, remember_models,
    remember_models_in, seeds_for, with_seeds,
};
pub(crate) use fetch::{begin_refresh, end_refresh};
pub use fetch::{fetch_models, refresh, refresh_forced, refresh_forced_in, refresh_in};
pub use parse::parse_models_response;

#[cfg(test)]
pub(super) mod test_support {
    use std::path::PathBuf;

    use super::ModelInfo;

    pub(super) fn test_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("shoya-models-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create test cache dir");
        dir
    }

    pub(super) fn sample(id: &str) -> ModelInfo {
        ModelInfo {
            id: id.to_string(),
            label: id.to_string(),
            context: Some(128_000),
        }
    }
}
