//! Load/save AppConfig from disk + OpenRouter API-key discovery.
//! Tolerant: a missing/corrupt config falls back to AppConfig::default().

use std::path::PathBuf;

use crate::model::AppConfig;

/// Resolve honya's config directory.
///
/// Under `cargo test`, a test that has not redirected `XDG_CONFIG_HOME` gets a
/// scratch directory rather than the developer's own. Two tests already
/// redirected because they knew they persisted; the ones that did not — the
/// Codex sign-in event writes the config outright (`app/mod.rs`) — were
/// overwriting a real `config.json` with fixture credentials and dropping the
/// API key with it.
pub fn config_dir() -> PathBuf {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        let xdg = PathBuf::from(xdg);
        if xdg.is_absolute() {
            return xdg.join("honya");
        }
    }
    // A test that did not redirect still must not reach the real config.
    #[cfg(test)]
    return std::env::temp_dir().join(format!("honya-test-config-{}", std::process::id()));
    #[cfg(not(test))]
    real_config_dir()
}

#[cfg(not(test))]
fn real_config_dir() -> PathBuf {
    // Prefer roaming app data on Windows, where HOME is often unset.
    #[cfg(windows)]
    {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            return PathBuf::from(appdata).join("honya");
        }
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            return PathBuf::from(profile).join(".config").join("honya");
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            return PathBuf::from(local).join("honya");
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join(".config").join("honya");
    }
    // Last resort: a local ./.config/honya.
    PathBuf::from(".config").join("honya")
}

/// Where the persisted config lives: `<config dir>/config.json`.
pub fn config_path() -> PathBuf {
    config_dir().join("config.json")
}

/// Load config from disk, falling back to defaults on any error.
pub fn load() -> AppConfig {
    let path = config_path();
    match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text).unwrap_or_default(),
        Err(_) => AppConfig::default(),
    }
}

/// Persist config as pretty JSON, creating the parent directory if needed.
/// The file may hold the API key, so it is tightened to 0600 on Unix.
pub fn save(cfg: &AppConfig) -> std::io::Result<()> {
    let path = config_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(cfg)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    std::fs::write(&path, json)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

/// Resolve the OpenRouter API key. The environment wins (HONYA_API_KEY, then
/// OPENROUTER_API_KEY); otherwise the key persisted in the config is used.
/// Empty/whitespace values are treated as absent.
pub fn resolve_api_key(cfg: &AppConfig) -> Option<String> {
    api_key_from_env().or_else(|| {
        cfg.api_key
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
    })
}

/// First non-empty value among `vars`.
///
/// Returns `None` under `cfg(test)` whatever the environment holds. The suite is
/// promised to run offline, but an exported `OPENROUTER_API_KEY` used to reach
/// two tests through this function: the Settings key field went read-only, and
/// `begin_translation` got as far as spawning a real pipeline off the runtime.
fn first_env(vars: &[&str]) -> Option<String> {
    if cfg!(test) {
        return None;
    }
    vars.iter()
        .filter_map(|var| std::env::var(var).ok())
        .map(|v| v.trim().to_string())
        .find(|v| !v.is_empty())
}

/// The API key supplied via the environment (HONYA_API_KEY, then
/// OPENROUTER_API_KEY), if any. When this is set it overrides the saved config
/// key, so the in-app Settings editor surfaces it as read-only.
pub fn api_key_from_env() -> Option<String> {
    first_env(&["HONYA_API_KEY", "OPENROUTER_API_KEY"])
}

pub fn resolve_tokenrouter_key(cfg: &AppConfig) -> Option<String> {
    tokenrouter_key_from_env().or_else(|| {
        cfg.tokenrouter_api_key
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
    })
}

pub fn tokenrouter_key_from_env() -> Option<String> {
    first_env(&["HONYA_TOKENROUTER_API_KEY", "TOKENROUTER_API_KEY"])
}

/// TypeSafe key for the System One review gate. Only the TypeSafe transport
/// needs it; the OpenRouter transport reuses the OpenRouter key.
pub fn resolve_typesafe_key(cfg: &AppConfig) -> Option<String> {
    typesafe_key_from_env().or_else(|| {
        cfg.typesafe_api_key
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
    })
}

pub fn typesafe_key_from_env() -> Option<String> {
    first_env(&["HONYA_TYPESAFE_API_KEY", "TYPESAFE_API_KEY"])
}

pub fn resolve_google_key(cfg: &AppConfig) -> Option<String> {
    google_key_from_env().or_else(|| {
        cfg.google_api_key
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
    })
}

pub fn google_key_from_env() -> Option<String> {
    first_env(&["HONYA_GOOGLE_API_KEY", "GEMINI_API_KEY", "GOOGLE_API_KEY"])
}

pub fn resolve_cloudflare_account_id(cfg: &AppConfig) -> Option<String> {
    cloudflare_account_id_from_env().or_else(|| {
        cfg.cloudflare_account_id
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
    })
}

pub fn cloudflare_account_id_from_env() -> Option<String> {
    first_env(&[
        "HONYA_CLOUDFLARE_ACCOUNT_ID",
        "CLOUDFLARE_ACCOUNT_ID",
        "CF_ACCOUNT_ID",
    ])
}

pub fn resolve_cloudflare_api_token(cfg: &AppConfig) -> Option<String> {
    cloudflare_api_token_from_env().or_else(|| {
        cfg.cloudflare_api_token
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
    })
}

pub fn cloudflare_api_token_from_env() -> Option<String> {
    first_env(&[
        "HONYA_CLOUDFLARE_API_TOKEN",
        "CLOUDFLARE_API_TOKEN",
        "CLOUDFLARE_API_KEY",
        "CF_API_TOKEN",
    ])
}

pub fn resolve_cloudflare_credentials(cfg: &AppConfig) -> Option<(String, String)> {
    let account_id = resolve_cloudflare_account_id(cfg)?;
    let api_token = resolve_cloudflare_api_token(cfg)?;
    Some((account_id, api_token))
}

/// Whether any provider has a usable key configured.
/// Used to gate "no API key" prompts now that agents can route per-provider.
/// The TypeSafe key is deliberately excluded: a System One model cannot
/// translate, so it alone does not make the app usable.
pub fn any_provider_key(cfg: &AppConfig) -> bool {
    resolve_api_key(cfg).is_some()
        || resolve_tokenrouter_key(cfg).is_some()
        || resolve_google_key(cfg).is_some()
        || resolve_cloudflare_credentials(cfg).is_some()
        || cfg.codex_auth.is_some()
}

/// Truthiness helper for opt-in env flags.
pub fn env_truthy(name: &str) -> bool {
    std::env::var(name)
        .map(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::{api_key_from_env, env_truthy, first_env};

    #[test]
    fn env_truthy_reads_common_forms() {
        // SAFETY: single-threaded test; restore by removing the var afterward.
        for (val, want) in [("1", true), ("TRUE", true), ("yes", true), ("On", true)] {
            unsafe { std::env::set_var("HONYA_TEST_TRUTHY", val) };
            assert_eq!(env_truthy("HONYA_TEST_TRUTHY"), want, "value={val}");
        }
        for val in ["0", "false", "", "nope"] {
            unsafe { std::env::set_var("HONYA_TEST_TRUTHY", val) };
            assert!(!env_truthy("HONYA_TEST_TRUTHY"), "value={val}");
        }
        unsafe { std::env::remove_var("HONYA_TEST_TRUTHY") };
        assert!(!env_truthy("HONYA_TEST_TRUTHY"));
    }

    /// CLAUDE.md promises the suite runs offline. A developer with a real key
    /// exported would otherwise see the Settings field go read-only and
    /// `begin_translation` reach its `tokio::spawn`, off the runtime.
    ///
    /// `PATH` stands in for a provider variable because it is always set and
    /// never empty: in the shipped binary this would be `Some`, so `None` here
    /// is the gate and not an absent environment.
    #[test]
    fn the_environment_is_invisible_to_the_suite() {
        assert!(std::env::var_os("PATH").is_some(), "PATH is the premise");
        assert_eq!(first_env(&["PATH"]), None);
        assert_eq!(api_key_from_env(), None);
    }
}
