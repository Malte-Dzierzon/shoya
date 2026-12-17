use std::collections::BTreeSet;
use std::path::Path;
use std::sync::{LazyLock, Mutex};

use serde_json::Value;

use super::cache::{cache_dir, now_unix_secs, read_cache_at, write_cache};
use super::catalog::{FETCH_TIMEOUT, MAX_BODY_BYTES, MAX_PAGES, ModelInfo, ModelsError};
use super::parse::{dedup_sort, parse_models_response};
use crate::llm::client::wire_flags::{
    OPENCODE_SESSION_HEADER, Wire, opencode_session_for_url, provider_spec,
};
use crate::model::{AppConfig, Provider};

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
                crate::debug::wire::append(&format!(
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
    match provider_spec(provider).wire {
        Wire::OpenAiCompatible(base) => fetch_openai_compatible(provider, base, cfg).await,
        Wire::GoogleInteractions(base) => fetch_google(base, cfg).await,
        Wire::CloudflareWorkersAi { prefix } => fetch_cloudflare(prefix, cfg).await,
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
    base: &str,
    cfg: &AppConfig,
) -> Result<Vec<ModelInfo>, ModelsError> {
    let key = match provider {
        Provider::OpenRouter => crate::config::resolve_api_key(cfg),
        _ => Some(
            crate::config::resolve_provider_key(provider, cfg)
                .ok_or(ModelsError::MissingKey { provider })?,
        ),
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
async fn fetch_google(base: &str, cfg: &AppConfig) -> Result<Vec<ModelInfo>, ModelsError> {
    let provider = Provider::Google;
    let key = crate::config::resolve_google_key(cfg).ok_or(ModelsError::MissingKey { provider })?;
    let client = http_client(provider)?;
    let mut all = Vec::new();
    let mut page_token: Option<String> = None;
    for _ in 0..MAX_PAGES {
        let mut url = format!("{base}/models?pageSize=1000");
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
async fn fetch_cloudflare(prefix: &str, cfg: &AppConfig) -> Result<Vec<ModelInfo>, ModelsError> {
    let provider = Provider::Cloudflare;
    let (account_id, token) = crate::config::resolve_cloudflare_credentials(cfg)
        .ok_or(ModelsError::MissingCloudflareCredentials)?;
    let client = http_client(provider)?;
    let base = format!("{prefix}/{account_id}/ai/models/search");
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
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use crate::llm::models::cache::{read_cache_at, write_cache};
    use crate::llm::models::catalog::CACHE_TTL_SECS;
    use crate::llm::models::test_support::{sample, test_dir};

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
