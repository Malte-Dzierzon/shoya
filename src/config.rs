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
/// A file that exists but no longer parses is backed up to `config.json.bak`
/// (overwriting any previous backup) before defaulting, so the next save
/// cannot silently cement the data loss.
pub fn load() -> AppConfig {
    load_from_path(&config_path())
}

fn load_from_path(path: &std::path::Path) -> AppConfig {
    match std::fs::read(path) {
        Ok(bytes) => match serde_json::from_slice::<AppConfig>(&bytes) {
            Ok(mut cfg) => {
                backfill_opencode_key_from_sibling_file(&mut cfg, path);
                cfg
            }
            Err(_) => {
                let _ = std::fs::write(path.with_extension("json.bak"), &bytes);
                AppConfig::default()
            }
        },
        Err(_) => AppConfig::default(),
    }
}

/// Persist config as pretty JSON, creating the parent directory if needed.
/// The file may hold the API key, so it is tightened to 0600 on Unix.
pub fn save(cfg: &AppConfig) -> std::io::Result<()> {
    save_to(cfg, &config_path())
}

fn save_to(cfg: &AppConfig, path: &std::path::Path) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(cfg)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    std::fs::write(path, json)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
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

/// OpenCodeGo key: the environment (HONYA_OPENCODE_API_KEY, then
/// OPENCODE_API_KEY) wins, then the key saved in `config.json`, then the
/// `opencode.key` fallback file. Empty/whitespace values count as absent at
/// every step, so persisting an emptied provider field never shadows a
/// fallback with a blank.
pub fn resolve_opencode_key(cfg: &AppConfig) -> Option<String> {
    resolve_opencode_key_from(
        opencode_key_from_env(),
        cfg.opencode_api_key.clone(),
        read_opencode_key_file(),
    )
}

fn resolve_opencode_key_from(
    env: Option<String>,
    saved: Option<String>,
    file: Option<String>,
) -> Option<String> {
    for cand in [env, saved, file] {
        if let Some(key) = cand
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
        {
            return Some(key);
        }
    }
    None
}

/// Sibling fallback file `<config dir>/opencode.key`: one line holding the raw
/// key. It survives a `config.json` that is ever re-created or migrated from a
/// schema that did not know the field, and honya never writes it — create it
/// once (e.g. `install -m 600 <(printf 'sk-...') ~/.config/honya/opencode.key`)
/// outside the git repo.
pub fn opencode_key_file() -> PathBuf {
    config_dir().join("opencode.key")
}

/// The fallback file next to the *real* user config, even under `cfg(test)`
/// (where [`config_dir`] points at a sandbox). Only `#[ignore]`d live tests
/// may reach past the sandbox through this.
#[cfg(test)]
fn real_opencode_key_file() -> PathBuf {
    real_config_dir().join("opencode.key")
}

fn read_key_file(path: &std::path::Path) -> Option<String> {
    std::fs::read_to_string(path).ok().and_then(|raw| {
        raw.lines()
            .next()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
    })
}

/// The key held by the `opencode.key` fallback file, if any.
pub fn read_opencode_key_file() -> Option<String> {
    read_key_file(&opencode_key_file())
}

/// Fill a key-less loaded config from the `opencode.key` file sitting next to
/// the file it was loaded from, so the next save cements the key into
/// `config.json` instead of cementing its absence (config migrations must
/// never wipe a stored key).
fn backfill_opencode_key_from_sibling_file(cfg: &mut AppConfig, path: &std::path::Path) {
    let missing = cfg
        .opencode_api_key
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .is_none();
    if !missing {
        return;
    }
    if let Some(dir) = path.parent()
        && let Some(key) = read_key_file(&dir.join("opencode.key"))
    {
        cfg.opencode_api_key = Some(key);
    }
}

/// Read the first non-empty env var without the `cfg(test)` sandbox gate: the
/// regular suite must stay offline, but `#[ignore]`d live tests opt in.
#[cfg(test)]
fn first_env_live(vars: &[&str]) -> Option<String> {
    vars.iter()
        .filter_map(|var| std::env::var(var).ok())
        .map(|v| v.trim().to_string())
        .find(|v| !v.is_empty())
}

/// Key lookup for `#[ignore]`d live tests (`cargo test -- --ignored`): the
/// real environment, then the real `~/.config/honya/config.json`, then the
/// real `~/.config/honya/opencode.key`. The returned key is real and must
/// never be written into a tracked file.
#[cfg(test)]
pub fn live_opencode_key() -> Option<String> {
    if let Some(key) = first_env_live(&["HONYA_OPENCODE_API_KEY", "OPENCODE_API_KEY"]) {
        return Some(key);
    }
    if let Ok(bytes) = std::fs::read(real_config_dir().join("config.json"))
        && let Ok(cfg) = serde_json::from_slice::<AppConfig>(&bytes)
        && let Some(key) = cfg
            .opencode_api_key
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
    {
        return Some(key.to_string());
    }
    read_key_file(&real_opencode_key_file())
}

pub fn opencode_key_from_env() -> Option<String> {
    first_env(&["HONYA_OPENCODE_API_KEY", "OPENCODE_API_KEY"])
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
        || resolve_opencode_key(cfg).is_some()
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
    use super::{
        any_provider_key, api_key_from_env, env_truthy, first_env, read_key_file,
        resolve_opencode_key, resolve_opencode_key_from,
    };
    use crate::model::AppConfig;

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

    #[test]
    fn opencode_key_reads_the_saved_config_key() {
        let cfg = AppConfig {
            opencode_api_key: Some("  zen-key  ".into()),
            ..AppConfig::default()
        };
        assert_eq!(resolve_opencode_key(&cfg).as_deref(), Some("zen-key"));
        assert!(any_provider_key(&cfg));
    }

    #[test]
    fn opencode_key_absent_without_a_saved_key() {
        // Hermetic: the pure order fn with no source anywhere resolves to
        // nothing. (`resolve_opencode_key` itself also consults
        // `~/.config/honya/opencode.key`, which exists on machines whose
        // owner stored a real key, so it cannot be asserted empty here.)
        assert_eq!(resolve_opencode_key_from(None, None, None), None);
        // No `!any_provider_key` assert here: it also consults the real
        // `~/.config/honya/opencode.key`, which exists on machines whose
        // owner stored a key (see the true-path assert above).
    }

    /// Fallback order (env, then `config.json`, then `opencode.key`): a blank
    /// at any step falls through instead of shadowing a later source.
    #[test]
    fn opencode_key_resolution_order_is_env_then_saved_then_file() {
        let order = resolve_opencode_key_from;
        assert_eq!(
            order(Some("env".into()), Some("saved".into()), Some("file".into())).as_deref(),
            Some("env")
        );
        assert_eq!(
            order(None, Some("saved".into()), Some("file".into())).as_deref(),
            Some("saved")
        );
        assert_eq!(
            order(None, None, Some("  file-key  ".into())).as_deref(),
            Some("file-key")
        );
        // Blanks fall through at every step.
        assert_eq!(
            order(Some("   ".into()), Some("".into()), Some("file".into())).as_deref(),
            Some("file")
        );
        assert_eq!(order(None, None, None), None);
        assert_eq!(order(Some(" ".into()), Some("\t".into()), Some("\n".into())), None);
    }

    /// The fallback file holds one line; blanks and missing files are absent.
    #[test]
    fn opencode_key_file_read_takes_first_line_and_rejects_blanks() {
        let dir = std::env::temp_dir().join(format!("honya-keyfile-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("opencode.key");
        assert_eq!(read_key_file(&path), None);
        std::fs::write(&path, "  zen-file-key  \nsecond-line-ignored\n").unwrap();
        assert_eq!(read_key_file(&path).as_deref(), Some("zen-file-key"));
        std::fs::write(&path, "   \n").unwrap();
        assert_eq!(read_key_file(&path), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    mod load_tests {
        use super::super::{config_path, load_from_path, save_to};
        use crate::model::{AgentModel, AppConfig, TargetLanguage};
        use std::path::PathBuf;

        fn scratch(name: &str) -> PathBuf {
            let dir = std::env::temp_dir().join(format!(
                "honya-load-test-{}-{}",
                std::process::id(),
                name
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            dir.join("config.json")
        }

        fn bak_of(path: &std::path::Path) -> PathBuf {
            path.with_extension("json.bak")
        }

        #[test]
        fn legacy_file_loads_without_backup() {
            let path = scratch("legacy");
            std::fs::write(
                &path,
                r#"{"models":{"orchestrator":"a/o","translator":"a/t","reviewer":"a/r"},
                    "max_attempts":5,"chunk_target_tokens":1000,"chunk_hard_cap_tokens":1200,
                    "continuity_sentences":10,"target_language":"thai",
                    "referer":null,"title":null,"api_key":"sk-test"}"#,
            )
            .unwrap();
            // Sanity: the suite-global path helper still points at config.json.
            assert_eq!(config_path().file_name().unwrap(), "config.json");
            let cfg = load_from_path(&path);
            assert_eq!(cfg.models.translator, AgentModel::openrouter("a/t"));
            assert_eq!(cfg.max_attempts, 5);
            assert_eq!(cfg.preferred_language, TargetLanguage::Thai);
            assert_eq!(cfg.api_key.as_deref(), Some("sk-test"));
            assert!(!bak_of(&path).exists(), "a loadable file leaves no backup");
            let _ = std::fs::remove_dir_all(path.parent().unwrap());
        }

        #[test]
        fn sparse_file_keeps_values_and_defaults_the_rest() {
            // Once-required core fields were missing here entirely; they now
            // fall back to fresh-install values instead of resetting the file.
            let path = scratch("sparse");
            std::fs::write(
                &path,
                r#"{"models":{"translator":{"provider":"opencode-go","model":"beam-free"}},
                    "preferred_language":"german","theme":"terminal"}"#,
            )
            .unwrap();
            let cfg = load_from_path(&path);
            assert_eq!(cfg.models.translator.model, "beam-free");
            assert_eq!(cfg.max_attempts, 2);
            assert_eq!(cfg.chunk_target_tokens, 1400);
            assert_eq!(cfg.chunk_hard_cap_tokens, 1900);
            assert_eq!(cfg.continuity_sentences, 3);
            assert_eq!(cfg.models.orchestrator.model, "google/gemini-3.5-flash");
            assert!(!bak_of(&path).exists(), "a loadable file leaves no backup");
            let _ = std::fs::remove_dir_all(path.parent().unwrap());
        }

        #[test]
        fn corrupt_file_defaults_and_keeps_original_bytes() {
            let path = scratch("corrupt");
            std::fs::write(bak_of(&path), b"stale backup").unwrap();
            let raw = b"{this is not json,,,";
            std::fs::write(&path, raw).unwrap();
            let cfg = load_from_path(&path);
            assert_eq!(
                serde_json::to_value(&cfg).unwrap(),
                serde_json::to_value(AppConfig::default()).unwrap()
            );
            assert_eq!(std::fs::read(bak_of(&path)).unwrap(), raw);
            let _ = std::fs::remove_dir_all(path.parent().unwrap());
        }

        #[test]
        fn missing_file_defaults_without_backup() {
            let path = scratch("missing");
            assert!(!path.exists());
            let cfg = load_from_path(&path);
            assert_eq!(
                serde_json::to_value(&cfg).unwrap(),
                serde_json::to_value(AppConfig::default()).unwrap()
            );
            assert!(!bak_of(&path).exists());
            let _ = std::fs::remove_dir_all(path.parent().unwrap());
        }

        #[test]
        fn valid_new_file_keeps_values_without_backup() {
            let path = scratch("valid");
            let want = AppConfig {
                max_attempts: 7,
                onboarded: true,
                ..AppConfig::default()
            };
            std::fs::write(&path, serde_json::to_string_pretty(&want).unwrap()).unwrap();
            let cfg = load_from_path(&path);
            assert_eq!(cfg.max_attempts, 7);
            assert!(cfg.onboarded);
            assert!(!bak_of(&path).exists(), "a valid file leaves no backup");
            let _ = std::fs::remove_dir_all(path.parent().unwrap());
        }

        /// A saved OpenCodeGo key survives a save/load round-trip with 0600
        /// permissions; a sibling `opencode.key` backfills a key-less file
        /// (migration safety) but never overrides a saved key.
        #[test]
        fn opencode_key_persists_and_backfills_from_sibling_file() {
            let path = scratch("opencode-persist");
            let dir = path.parent().unwrap();

            // 1. Saved key round-trips through save_to/load_from_path.
            let want = AppConfig {
                opencode_api_key: Some("sk-opencode-saved".into()),
                ..AppConfig::default()
            };
            save_to(&want, &path).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
                assert_eq!(mode, 0o600, "config.json must stay 0600, got {mode:o}");
            }
            let loaded = load_from_path(&path);
            assert_eq!(
                loaded.opencode_api_key.as_deref(),
                Some("sk-opencode-saved")
            );

            // 2. A key-less file backfills from the sibling opencode.key.
            let bare = scratch("opencode-backfill");
            let bare_dir = bare.parent().unwrap();
            std::fs::write(
                &bare,
                serde_json::to_string_pretty(&AppConfig::default()).unwrap(),
            )
            .unwrap();
            std::fs::write(bare_dir.join("opencode.key"), "sk-opencode-file\n").unwrap();
            let backfilled = load_from_path(&bare);
            assert_eq!(
                backfilled.opencode_api_key.as_deref(),
                Some("sk-opencode-file"),
                "a key-less config must pick up the sibling fallback file"
            );

            // 3. A saved key wins over the sibling file (file is a fallback).
            let both = scratch("opencode-both");
            let both_dir = both.parent().unwrap();
            let want = AppConfig {
                opencode_api_key: Some("sk-opencode-saved".into()),
                ..AppConfig::default()
            };
            std::fs::write(&both, serde_json::to_string_pretty(&want).unwrap()).unwrap();
            std::fs::write(both_dir.join("opencode.key"), "sk-opencode-file\n").unwrap();
            let loaded = load_from_path(&both);
            assert_eq!(
                loaded.opencode_api_key.as_deref(),
                Some("sk-opencode-saved")
            );

            let _ = std::fs::remove_dir_all(dir);
            let _ = std::fs::remove_dir_all(bare_dir);
            let _ = std::fs::remove_dir_all(both_dir);
        }
    }
}
