use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::catalog::{CACHE_TTL_SECS, CachedModels, ModelInfo, ModelsError, provider_slug};
use crate::model::Provider;

/// On-disk cache envelope (`models-<provider>.json`).
#[derive(Serialize, Deserialize)]
struct CacheFile {
    provider: Provider,
    fetched_at_unix_secs: u64,
    models: Vec<ModelInfo>,
}
pub(super) fn now_unix_secs() -> u64 {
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
    return std::env::temp_dir().join(format!("shoya-test-cache-{}", std::process::id()));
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
pub(super) fn read_cache_at(provider: Provider, dir: &Path, now: u64) -> Option<CachedModels> {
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
/// Write a fetched list atomically (temp -> flush -> rename).
pub(super) fn write_cache(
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
#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::models::test_support::{sample, test_dir};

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
}
