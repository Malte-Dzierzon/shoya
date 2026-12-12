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

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::client::{
    CLOUDFLARE_WORKERS_AI_BASE_URL_PREFIX, GOOGLE_INTERACTIONS_BASE_URL, OPENCODE_SESSION_HEADER,
    OPENCODEGO_BASE_URL, OPENROUTER_BASE_URL, TOKENROUTER_BASE_URL, opencode_session_for_url,
};
use crate::model::{AgentModel, AppConfig, ModelSet, Provider};

/// How long a cached model list stays fresh before `refresh` refetches.
pub const CACHE_TTL_SECS: u64 = 24 * 3600;
/// Per-request HTTP timeout for a list fetch (lists are small; a slow
/// gateway should fail over to the stale cache, not stall a picker).
const FETCH_TIMEOUT: Duration = Duration::from_secs(10);
/// Body cap for one list response (M8): several hundred KB is normal for a
/// full catalogue; past 2 MB the payload is not a model list we can use.
const MAX_BODY_BYTES: usize = 2_000_000;
/// Hard page cap for the paginated Google / Cloudflare lists.
const MAX_PAGES: usize = 20;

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

/// On-disk cache envelope (`models-<provider>.json`).
#[derive(Serialize, Deserialize)]
struct CacheFile {
    provider: Provider,
    fetched_at_unix_secs: u64,
    models: Vec<ModelInfo>,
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

/// Serde (kebab-case) name of a provider — also its cache-file slug.
pub fn provider_slug(provider: Provider) -> &'static str {
    match provider {
        Provider::OpenRouter => "open-router",
        Provider::Tokenrouter => "tokenrouter",
        Provider::Google => "google",
        Provider::Cloudflare => "cloudflare",
        Provider::OpenCodeGo => "opencode-go",
    }
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Cache directory: `$XDG_CACHE_HOME/honya`, else `~/.cache/honya`
/// (Windows: `%LOCALAPPDATA%/honya/cache`). Under `cargo test` a test that
/// did not redirect `XDG_CACHE_HOME` gets a scratch directory, mirroring
/// `crate::config::config_dir`.
pub fn cache_dir() -> PathBuf {
    if let Some(xdg) = std::env::var_os("XDG_CACHE_HOME") {
        let xdg = PathBuf::from(xdg);
        if xdg.is_absolute() {
            return xdg.join("honya");
        }
    }
    #[cfg(test)]
    return std::env::temp_dir().join(format!("honya-test-cache-{}", std::process::id()));
    #[cfg(not(test))]
    real_cache_dir()
}

#[cfg(not(test))]
fn real_cache_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            return PathBuf::from(local).join("honya").join("cache");
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join(".cache").join("honya");
    }
    PathBuf::from(".cache").join("honya")
}

/// Cache path for a provider under an explicit directory.
pub fn cache_path_in(provider: Provider, dir: &Path) -> PathBuf {
    dir.join(format!("models-{}.json", provider_slug(provider)))
}

fn is_fresh(fetched_at_unix_secs: u64, now_unix_secs: u64) -> bool {
    now_unix_secs.saturating_sub(fetched_at_unix_secs) < CACHE_TTL_SECS
}

/// Read the cache file under `dir`, if present and for this provider.
/// Freshness is evaluated against the current wall clock.
pub fn read_cache_in(provider: Provider, dir: &Path) -> Option<CachedModels> {
    read_cache_at(provider, dir, now_unix_secs())
}

fn read_cache_at(provider: Provider, dir: &Path, now: u64) -> Option<CachedModels> {
    let raw = std::fs::read_to_string(cache_path_in(provider, dir)).ok()?;
    let file: CacheFile = serde_json::from_str(&raw).ok()?;
    if file.provider != provider || file.models.is_empty() {
        return None;
    }
    let fresh = is_fresh(file.fetched_at_unix_secs, now);
    Some(CachedModels {
        provider,
        models: file.models,
        fetched_at_unix_secs: file.fetched_at_unix_secs,
        fresh,
    })
}

/// Synchronous cached list for a picker: never touches the network.
/// Returns the cached models even when stale (offline-first display);
/// empty when nothing was ever fetched for this provider.
pub fn list_cached(provider: Provider) -> Vec<ModelInfo> {
    list_cached_in(provider, &cache_dir())
}

/// [`list_cached`] under an explicit cache directory.
pub fn list_cached_in(provider: Provider, dir: &Path) -> Vec<ModelInfo> {
    read_cache_in(provider, dir).map_or_else(Vec::new, |c| c.models)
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

/// Synchronous cached ids for a picker: never touches the network.
/// Stale entries are included (offline-first display); empty when nothing
/// was ever fetched for this provider.
pub fn list_cached_ids(provider: Provider) -> Vec<String> {
    list_cached_ids_in(provider, &cache_dir())
}

/// [`list_cached_ids`] under an explicit cache directory.
pub fn list_cached_ids_in(provider: Provider, dir: &Path) -> Vec<String> {
    list_cached_in(provider, dir)
        .into_iter()
        .map(|m| m.id)
        .collect()
}

/// True while the cache entry for `provider` is younger than the TTL.
/// A missing entry is never fresh, so the picker knows a refresh is due.
pub fn cache_fresh(provider: Provider) -> bool {
    cache_fresh_in(provider, &cache_dir())
}

/// [`cache_fresh`] under an explicit cache directory.
pub fn cache_fresh_in(provider: Provider, dir: &Path) -> bool {
    read_cache_in(provider, dir).is_some_and(|c| c.fresh)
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

/// In-flight refresh guard: one network fetch per provider at a time. True
/// when this call owns the flight; false when one is already running, in
/// which case the caller falls back to the cache it already shows.
static INFLIGHT: LazyLock<Mutex<BTreeSet<Provider>>> =
    LazyLock::new(|| Mutex::new(BTreeSet::new()));

/// True when this call owns the flight; false when one is already running.
pub(crate) fn begin_refresh(provider: Provider) -> bool {
    INFLIGHT
        .lock()
        .map(|mut set| set.insert(provider))
        .unwrap_or(false)
}

/// Release a flight claimed by [`begin_refresh`].
pub(crate) fn end_refresh(provider: Provider) {
    if let Ok(mut set) = INFLIGHT.lock() {
        set.remove(&provider);
    }
}

/// Write a fetched list atomically (temp -> flush -> rename).
fn write_cache(
    provider: Provider,
    dir: &Path,
    models: &[ModelInfo],
    fetched_at_unix_secs: u64,
) -> Result<(), ModelsError> {
    std::fs::create_dir_all(dir)?;
    let file = CacheFile {
        provider,
        fetched_at_unix_secs,
        models: models.to_vec(),
    };
    let body = serde_json::to_string_pretty(&file)?;
    let path = cache_path_in(provider, dir);
    let tmp = path.with_extension(format!("json.tmp-{}", std::process::id()));
    let write = (|| -> std::io::Result<()> {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp)?;
        use std::io::Write;
        f.write_all(body.as_bytes())?;
        f.sync_all()
    })();
    if let Err(e) = write {
        let _ = std::fs::remove_file(&tmp);
        return Err(ModelsError::Io(e));
    }
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

/// Fetch the provider's list unless the cache is still fresh; on any fetch
/// failure return the stale cache when one exists, else the error.
pub async fn refresh(provider: Provider, cfg: &AppConfig) -> Result<Vec<ModelInfo>, ModelsError> {
    refresh_in(provider, cfg, &cache_dir()).await
}

/// [`refresh`] under an explicit cache directory.
pub async fn refresh_in(
    provider: Provider,
    cfg: &AppConfig,
    dir: &Path,
) -> Result<Vec<ModelInfo>, ModelsError> {
    refresh_with(
        provider,
        dir,
        false,
        now_unix_secs(),
        fetch_models(provider, cfg),
    )
    .await
}

/// Like [`refresh`] but ignores the TTL and always fetches; still falls
/// back to the cached list when the fetch fails.
pub async fn refresh_forced(
    provider: Provider,
    cfg: &AppConfig,
) -> Result<Vec<ModelInfo>, ModelsError> {
    refresh_forced_in(provider, cfg, &cache_dir()).await
}

/// [`refresh_forced`] under an explicit cache directory.
pub async fn refresh_forced_in(
    provider: Provider,
    cfg: &AppConfig,
    dir: &Path,
) -> Result<Vec<ModelInfo>, ModelsError> {
    refresh_with(
        provider,
        dir,
        true,
        now_unix_secs(),
        fetch_models(provider, cfg),
    )
    .await
}

/// Shared refresh core. `fetch` is only polled when a fetch is actually
/// needed (missing/stale cache, or `force`), so a fresh cache hit is
/// network-free by construction.
async fn refresh_with<Fut>(
    provider: Provider,
    dir: &Path,
    force: bool,
    now: u64,
    fetch: Fut,
) -> Result<Vec<ModelInfo>, ModelsError>
where
    Fut: Future<Output = Result<Vec<ModelInfo>, ModelsError>>,
{
    let cached = read_cache_at(provider, dir, now);
    if !force
        && let Some(c) = &cached
        && c.fresh
    {
        return Ok(c.models.clone());
    }
    match fetch.await {
        Ok(models) if !models.is_empty() => {
            // A cache-write failure must not lose a list we already hold;
            // surface it in the debug log and return the fresh models.
            if let Err(e) = write_cache(provider, dir, &models, now) {
                crate::llm::debug_log::append(&format!(
                    "model cache write failed for {:?}: {e}",
                    provider
                ));
            }
            Ok(models)
        }
        Ok(_) => match cached {
            Some(c) => Ok(c.models),
            None => Err(ModelsError::Empty { provider }),
        },
        Err(e) => match cached {
            Some(c) => Ok(c.models),
            None => Err(e),
        },
    }
}

/// Real network fetch for a provider, using the stored/env keys from `cfg`.
/// OpenRouter needs no key (its list is public); a key is sent when one is
/// configured so account-scoped catalogues still resolve.
pub async fn fetch_models(
    provider: Provider,
    cfg: &AppConfig,
) -> Result<Vec<ModelInfo>, ModelsError> {
    match provider {
        Provider::Google => fetch_google(cfg).await,
        Provider::Cloudflare => fetch_cloudflare(cfg).await,
        Provider::OpenRouter | Provider::Tokenrouter | Provider::OpenCodeGo => {
            fetch_openai_compatible(provider, cfg).await
        }
    }
}

fn http_client(provider: Provider) -> Result<reqwest::Client, ModelsError> {
    reqwest::Client::builder()
        .timeout(FETCH_TIMEOUT)
        .build()
        .map_err(|source| ModelsError::Transport { provider, source })
}

async fn get_json(provider: Provider, req: reqwest::RequestBuilder) -> Result<Value, ModelsError> {
    let resp = req
        .send()
        .await
        .map_err(|source| ModelsError::Transport { provider, source })?;
    let status = resp.status();
    let bytes = resp.bytes().await.unwrap_or_default();
    if bytes.len() > MAX_BODY_BYTES {
        return Err(ModelsError::Parse {
            provider,
            message: format!(
                "response body of {} bytes exceeds the {MAX_BODY_BYTES}-byte cap",
                bytes.len()
            ),
        });
    }
    let body = String::from_utf8_lossy(&bytes);
    if !status.is_success() {
        let message: String = body.chars().take(500).collect();
        return Err(ModelsError::Http {
            provider,
            status: status.as_u16(),
            message,
        });
    }
    serde_json::from_slice::<Value>(&bytes).map_err(|e| ModelsError::Parse {
        provider,
        message: e.to_string(),
    })
}

/// Percent-encode one query value (reqwest here is built without the
/// `query` feature, and page tokens are opaque): unreserved bytes pass
/// through, everything else becomes `%XX`.
fn url_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

async fn fetch_openai_compatible(
    provider: Provider,
    cfg: &AppConfig,
) -> Result<Vec<ModelInfo>, ModelsError> {
    let base = match provider {
        Provider::OpenRouter => OPENROUTER_BASE_URL,
        Provider::Tokenrouter => TOKENROUTER_BASE_URL,
        Provider::OpenCodeGo => OPENCODEGO_BASE_URL,
        Provider::Google | Provider::Cloudflare => {
            return Err(ModelsError::Parse {
                provider,
                message: "not an OpenAI-compatible provider".into(),
            });
        }
    };
    let key = match provider {
        Provider::OpenRouter => crate::config::resolve_api_key(cfg),
        Provider::Tokenrouter => Some(
            crate::config::resolve_tokenrouter_key(cfg)
                .ok_or(ModelsError::MissingKey { provider })?,
        ),
        Provider::OpenCodeGo => Some(
            crate::config::resolve_opencode_key(cfg).ok_or(ModelsError::MissingKey { provider })?,
        ),
        Provider::Google | Provider::Cloudflare => None,
    };
    let mut url = format!("{}/models", base.trim_end_matches('/'));
    if provider == Provider::OpenRouter {
        url.push_str("?output_modalities=text&limit=1000");
    }
    let mut req = http_client(provider)?.get(url);
    if let Some(k) = key {
        req = req.bearer_auth(k);
    }
    if provider == Provider::OpenCodeGo
        && let Some(session) = opencode_session_for_url(base)
    {
        req = req.header(OPENCODE_SESSION_HEADER, session);
    }
    let value = get_json(provider, req).await?;
    parse_models_response(provider, &value)
}

async fn fetch_google(cfg: &AppConfig) -> Result<Vec<ModelInfo>, ModelsError> {
    let provider = Provider::Google;
    let key = crate::config::resolve_google_key(cfg).ok_or(ModelsError::MissingKey { provider })?;
    let client = http_client(provider)?;
    let mut all = Vec::new();
    let mut page_token: Option<String> = None;
    for _ in 0..MAX_PAGES {
        let mut url = format!("{}/models?pageSize=1000", GOOGLE_INTERACTIONS_BASE_URL);
        if let Some(t) = &page_token {
            url.push_str(&format!("&pageToken={}", url_encode(t)));
        }
        let req = client.get(url).header("x-goog-api-key", &key);
        let value = get_json(provider, req).await?;
        all.extend(parse_models_response(provider, &value)?);
        page_token = value
            .get("nextPageToken")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if page_token.is_none() {
            break;
        }
    }
    Ok(dedup_sort(all))
}

async fn fetch_cloudflare(cfg: &AppConfig) -> Result<Vec<ModelInfo>, ModelsError> {
    let provider = Provider::Cloudflare;
    let (account_id, token) = crate::config::resolve_cloudflare_credentials(cfg)
        .ok_or(ModelsError::MissingCloudflareCredentials)?;
    let client = http_client(provider)?;
    let base = format!(
        "{}/{}/ai/models/search",
        CLOUDFLARE_WORKERS_AI_BASE_URL_PREFIX, account_id
    );
    let mut all = Vec::new();
    for page in 1..=MAX_PAGES {
        let url = format!("{base}?task=Text%20Generation&per_page=100&page={page}");
        let req = client.get(&url).bearer_auth(&token);
        let value = get_json(provider, req).await?;
        let batch = parse_models_response(provider, &value)?;
        let got = batch.len();
        all.extend(batch);
        let total_pages = value
            .pointer("/result_info/total_pages")
            .and_then(Value::as_u64);
        match total_pages {
            Some(tp) if (page as u64) < tp => continue,
            Some(_) => break,
            None if got < 100 => break,
            None => continue,
        }
    }
    Ok(dedup_sort(all))
}

/// Parse one provider list response body. Public so pickers/tests can
/// validate a recorded payload without a second network-shaped code path.
pub fn parse_models_response(
    provider: Provider,
    value: &Value,
) -> Result<Vec<ModelInfo>, ModelsError> {
    let models = match provider {
        Provider::Google => parse_google(value),
        Provider::Cloudflare => parse_cloudflare(value),
        _ => parse_openai_compatible(value),
    };
    let models = dedup_sort(models);
    if models.is_empty() {
        return Err(ModelsError::Empty { provider });
    }
    Ok(models)
}

fn dedup_sort(models: Vec<ModelInfo>) -> Vec<ModelInfo> {
    let mut by_id: BTreeMap<String, ModelInfo> = BTreeMap::new();
    for m in models {
        if !m.id.is_empty() {
            by_id.entry(m.id.clone()).or_insert(m);
        }
    }
    by_id.into_values().collect()
}

fn str_field<'a>(obj: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|k| obj.get(*k).and_then(Value::as_str))
        .filter(|s| !s.is_empty())
}

fn context_field(obj: &Value, keys: &[&str]) -> Option<u64> {
    keys.iter()
        .find_map(|k| obj.get(*k).and_then(Value::as_u64).filter(|n| *n > 0))
}

/// OpenAI-compatible shape: `{"data":[{"id","name","context_length"}]}` —
/// shared by OpenRouter, Tokenrouter and OpenCodeGo.
fn parse_openai_compatible(value: &Value) -> Vec<ModelInfo> {
    let Some(items) = value.get("data").and_then(Value::as_array) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let id = str_field(item, &["id"])?;
            Some(ModelInfo {
                label: str_field(item, &["name"]).unwrap_or(id).to_string(),
                id: id.to_string(),
                context: context_field(item, &["context_length", "max_context_length"]),
            })
        })
        .collect()
}

/// Google shape: `{"models":[{"name":"models/<id>","displayName",
/// "inputTokenLimit"}], "nextPageToken"}` (pagination handled by caller).
fn parse_google(value: &Value) -> Vec<ModelInfo> {
    let Some(items) = value.get("models").and_then(Value::as_array) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let id_owned: String;
            let id: &str = match str_field(item, &["baseModelId"]) {
                Some(b) => b,
                None => {
                    let raw = str_field(item, &["name"])?;
                    id_owned = raw.strip_prefix("models/").unwrap_or(raw).to_string();
                    &id_owned
                }
            };
            if id.is_empty() {
                return None;
            }
            Some(ModelInfo {
                label: str_field(item, &["displayName"]).unwrap_or(id).to_string(),
                id: id.to_string(),
                context: context_field(item, &["inputTokenLimit"]),
            })
        })
        .collect()
}

/// Cloudflare Workers AI shape: `{"success":true,"result":[{...}],
/// "result_info":{...}}`. Result rows carry the `@cf/...` id in `name`
/// (and a UUID in `id`), so prefer `name`; fall back to `id`.
fn parse_cloudflare(value: &Value) -> Vec<ModelInfo> {
    let Some(items) = value.get("result").and_then(Value::as_array) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let id = str_field(item, &["name", "id"])?;
            Some(ModelInfo {
                label: str_field(item, &["name", "id"]).unwrap_or(id).to_string(),
                id: id.to_string(),
                context: context_field(
                    item,
                    &["context_length", "context_window", "max_context_length"],
                ),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn test_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("honya-models-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create test cache dir");
        dir
    }

    fn sample(id: &str) -> ModelInfo {
        ModelInfo {
            id: id.to_string(),
            label: id.to_string(),
            context: Some(128_000),
        }
    }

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
    fn parses_openai_compatible_sample() {
        let v: Value = serde_json::json!({
            "object": "list",
            "data": [
                {"id": "google/gemini-3.5-flash", "name": "Gemini 3.5 Flash", "context_length": 1048576},
                {"id": "deepseek-v3.2"},
                {"id": "google/gemini-3.5-flash", "name": "dup"},
                {"name": "no id"}
            ]
        });
        let got = parse_models_response(Provider::OpenRouter, &v).expect("parses");
        assert_eq!(
            got,
            vec![
                ModelInfo {
                    id: "deepseek-v3.2".into(),
                    label: "deepseek-v3.2".into(),
                    context: None,
                },
                ModelInfo {
                    id: "google/gemini-3.5-flash".into(),
                    label: "Gemini 3.5 Flash".into(),
                    context: Some(1_048_576),
                },
            ]
        );
    }

    #[test]
    fn parses_google_sample_stripping_models_prefix() {
        let v: Value = serde_json::json!({
            "models": [
                {"name": "models/gemini-3.5-flash", "baseModelId": "gemini-3.5-flash", "displayName": "Gemini 3.5 Flash", "inputTokenLimit": 1048576},
                {"name": "models/gemini-3.5-flash-preview-0514", "baseModelId": "gemini-3.5-flash", "displayName": "dup by baseModelId"},
                {"name": "models/text-embedding-004", "baseModelId": "text-embedding-004", "inputTokenLimit": 2048},
                {"displayName": "unnamed"}
            ],
            "nextPageToken": "tok2"
        });
        let got = parse_models_response(Provider::Google, &v).expect("parses");
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].id, "gemini-3.5-flash");
        assert_eq!(got[0].label, "Gemini 3.5 Flash");
        assert_eq!(got[0].context, Some(1_048_576));
        assert_eq!(got[1].label, "text-embedding-004");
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

    #[test]
    fn parses_cloudflare_sample_preferring_name_over_uuid() {
        let v: Value = serde_json::json!({
            "success": true,
            "result": [
                {"id": "9d1c0f00-uuid", "name": "@cf/meta/llama-3.1-8b-instruct"},
                {"id": "@cf/mistral/mistral-7b-instruct-v0.1"}
            ],
            "result_info": {"page": 1, "per_page": 100, "total_pages": 1}
        });
        let got = parse_models_response(Provider::Cloudflare, &v).expect("parses");
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].id, "@cf/meta/llama-3.1-8b-instruct");
        assert_eq!(got[0].label, "@cf/meta/llama-3.1-8b-instruct");
        assert_eq!(got[0].context, None);
        assert_eq!(got[1].id, "@cf/mistral/mistral-7b-instruct-v0.1");
    }

    #[test]
    fn empty_payload_is_an_error_not_an_empty_list() {
        let v: Value = serde_json::json!({"data": []});
        assert!(matches!(
            parse_models_response(Provider::OpenCodeGo, &v),
            Err(ModelsError::Empty {
                provider: Provider::OpenCodeGo
            })
        ));
    }

    #[test]
    fn cache_roundtrip_and_list_cached_in() {
        let dir = test_dir("roundtrip");
        write_cache(
            Provider::Google,
            &dir,
            &[sample("gemini-3.5-flash")],
            now_unix_secs(),
        )
        .expect("write cache");
        let cached = read_cache_in(Provider::Google, &dir).expect("reads back");
        assert!(cached.fresh);
        assert_eq!(
            list_cached_in(Provider::Google, &dir),
            vec![sample("gemini-3.5-flash")]
        );
        assert!(list_cached_in(Provider::Tokenrouter, &dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn fresh_cache_hit_never_calls_the_network_fetch() {
        let dir = test_dir("fresh-hit");
        let now = 1_700_000_000;
        write_cache(Provider::OpenRouter, &dir, &[sample("cached")], now).expect("seed");
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        let got = refresh_with(Provider::OpenRouter, &dir, false, now + 60, async move {
            counter.fetch_add(1, Ordering::SeqCst);
            Ok(vec![sample("fresh-from-net")])
        })
        .await
        .expect("cache hit");
        assert_eq!(got, vec![sample("cached")]);
        assert_eq!(calls.load(Ordering::SeqCst), 0, "fetch must not be polled");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn expired_cache_triggers_refresh_and_rewrites_cache() {
        let dir = test_dir("ttl-refresh");
        let now = 1_700_000_000;
        write_cache(Provider::OpenRouter, &dir, &[sample("stale")], now).expect("seed");
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        let later = now + CACHE_TTL_SECS + 10;
        let got = refresh_with(Provider::OpenRouter, &dir, false, later, async move {
            counter.fetch_add(1, Ordering::SeqCst);
            Ok(vec![sample("refetched")])
        })
        .await
        .expect("refresh succeeds");
        assert_eq!(got, vec![sample("refetched")]);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let cached = read_cache_at(Provider::OpenRouter, &dir, later).expect("rewritten");
        assert_eq!(cached.models, vec![sample("refetched")]);
        assert_eq!(cached.fetched_at_unix_secs, later);
        assert!(cached.fresh);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn failed_refresh_falls_back_to_stale_cache() {
        let dir = test_dir("offline-fallback");
        let now = 1_700_000_000;
        write_cache(Provider::Google, &dir, &[sample("stale")], now).expect("seed");
        let got = refresh_with(
            Provider::Google,
            &dir,
            false,
            now + CACHE_TTL_SECS + 10,
            async {
                Err(ModelsError::Http {
                    provider: Provider::Google,
                    status: 503,
                    message: "down".into(),
                })
            },
        )
        .await
        .expect("stale cache rescues the fetch failure");
        assert_eq!(got, vec![sample("stale")]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn forced_refresh_bypasses_fresh_cache_and_empty_fetch_keeps_cache() {
        let dir = test_dir("forced");
        let now = 1_700_000_000;
        write_cache(Provider::Cloudflare, &dir, &[sample("cached")], now).expect("seed");
        let got = refresh_with(Provider::Cloudflare, &dir, true, now + 60, async {
            Ok(vec![sample("forced")])
        })
        .await
        .expect("forced fetch");
        assert_eq!(got, vec![sample("forced")]);
        // An empty fetch result must not overwrite the good cache.
        let got = refresh_with(Provider::Cloudflare, &dir, true, now + 120, async {
            Ok(Vec::new())
        })
        .await
        .expect("empty fetch falls back");
        assert_eq!(got, vec![sample("forced")]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn fetch_failure_without_cache_surfaces_the_error() {
        let dir = test_dir("no-cache-err");
        let err = refresh_with(Provider::Tokenrouter, &dir, false, 1_700_000_000, async {
            Err(ModelsError::MissingKey {
                provider: Provider::Tokenrouter,
            })
        })
        .await;
        assert!(matches!(
            err,
            Err(ModelsError::MissingKey {
                provider: Provider::Tokenrouter
            })
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
