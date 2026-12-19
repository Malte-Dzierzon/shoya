//! Load/save AppConfig from disk + OpenRouter API-key discovery.
//! Tolerant: missing fields migrate via serde defaults; a file with one bad
//! field is salvaged per-field instead of resetting to `AppConfig::default()`.

use std::path::PathBuf;

use crate::llm::client::wire_flags::{KeySpec, OPENCODE_KEY_FILE, provider_spec};
use crate::model::{AppConfig, Provider};

/// Resolve shoya's config directory.
///
/// Under `cargo test`, a test that has not redirected `XDG_CONFIG_HOME` gets a
/// scratch directory rather than the developer's own. Two tests already
/// redirected because they knew they persisted; the ones that did not —
/// sign-in events write the config outright (`app/mod.rs`) — were
/// overwriting a real `config.json` with fixture credentials and dropping the
/// API key with it.
/// The one config-dir recipe, mirrored by `web_ui/components/fs.py`
/// (`shoya_config_dir`) — keep both identical: 1. `$SHOYA_CONFIG_DIR`
/// (non-empty, as given;
/// `$HONYA_CONFIG_DIR` is the deprecated fallback);
/// 2. `$XDG_CONFIG_HOME/honya` (absolute only, per the XDG spec);
/// 3. Windows only: `%APPDATA%/honya`; 4. `$HOME/.config/honya`;
/// 5. `./.config/honya`. The leaf directory stays `honya`: runtime data that
/// is never migrated by a rename.
fn config_dir_from(
    shoya_dir: Option<PathBuf>,
    xdg: Option<PathBuf>,
    appdata: Option<PathBuf>,
    home: Option<PathBuf>,
) -> PathBuf {
    if let Some(dir) = shoya_dir.filter(|p| !p.as_os_str().is_empty()) {
        return dir;
    }
    if let Some(xdg) = xdg.filter(|p| p.is_absolute()) {
        return xdg.join("honya");
    }
    #[cfg(windows)]
    if let Some(appdata) = appdata.filter(|p| !p.as_os_str().is_empty()) {
        return appdata.join("honya");
    }
    #[cfg(not(windows))]
    let _ = &appdata;
    if let Some(home) = home.filter(|p| !p.as_os_str().is_empty()) {
        return home.join(".config").join("honya");
    }
    PathBuf::from(".config").join("honya")
}

/// Read an env var with the deprecated `HONYA_*` fallback: `SHOYA_*` wins
/// whenever it is present (even empty — callers decide what absence means),
/// otherwise the `HONYA_*` value applies, if present.
fn env_raw(name: &str) -> Option<std::ffi::OsString> {
    if let Some(rest) = name.strip_prefix("HONYA_") {
        let primary = format!("SHOYA_{rest}");
        if let Some(v) = std::env::var_os(&primary) {
            return Some(v);
        }
    }
    std::env::var_os(name)
}

/// String variant of the raw env lookup; non-Unicode values count as absent.
pub fn env_var(name: &str) -> Option<String> {
    env_raw(name).and_then(|v| v.into_string().ok())
}

fn env_path(name: &str) -> Option<PathBuf> {
    env_raw(name).map(PathBuf::from)
}

pub fn config_dir() -> PathBuf {
    // A test that redirected XDG_CONFIG_HOME still wins; other tests get a
    // scratch dir rather than the developer's own (see the module note).
    // SHOYA_CONFIG_DIR (and its HONYA_CONFIG_DIR fallback) is deliberately
    // ignored under `cfg(test)` so a developer's exported override cannot
    // leak into the suite.
    if let Some(xdg) = env_path("XDG_CONFIG_HOME").filter(|p| p.is_absolute()) {
        #[cfg(not(test))]
        if let Some(dir) = env_path("HONYA_CONFIG_DIR").filter(|p| !p.as_os_str().is_empty()) {
            return dir;
        }
        return xdg.join("honya");
    }
    #[cfg(test)]
    return std::env::temp_dir().join(format!("shoya-test-config-{}", std::process::id()));
    #[cfg(not(test))]
    config_dir_from(
        env_path("HONYA_CONFIG_DIR"),
        env_path("XDG_CONFIG_HOME"),
        env_path("APPDATA"),
        env_path("HOME"),
    )
}

#[cfg(test)]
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

/// Whether the most recent [`load`] had to degrade: the file existed but
/// did not strictly parse, so some fields were salvaged/defaulted. Automatic
/// saves (onboarding) must not cement a degraded stand over the file.
static LOAD_DEGRADED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn load_was_degraded() -> bool {
    LOAD_DEGRADED.load(std::sync::atomic::Ordering::Relaxed)
}

fn set_load_degraded(degraded: bool) {
    LOAD_DEGRADED.store(degraded, std::sync::atomic::Ordering::Relaxed);
}

/// Serialized config as last loaded/saved per path — the baseline a save
/// diffs against, so only fields this process changed are patched over the
/// fresh on-disk file (unknown/interleaved edits by the WebUI survive).
static SAVE_BASELINES: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<PathBuf, serde_json::Value>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

fn remember_baseline(path: &std::path::Path, cfg: &AppConfig) {
    let Ok(value) = serde_json::to_value(cfg) else {
        return;
    };
    remember_baseline_value(path, value);
}

fn remember_baseline_value(path: &std::path::Path, value: serde_json::Value) {
    let baselines = &*SAVE_BASELINES;
    match baselines.lock() {
        Ok(mut map) => {
            map.insert(path.to_path_buf(), value);
        }
        Err(poisoned) => {
            poisoned.into_inner().insert(path.to_path_buf(), value);
        }
    }
}

/// Project a raw on-disk object onto the loaded config's shape: known keys
/// keep their *raw* on-disk values (so legacy spellings like `openrouter`
/// differ from the canonical in-memory config and the first save rewrites
/// them canonically), missing keys take the loaded defaults, unknown keys
/// are pruned (the diff must never delete fields this build doesn't know).
fn project_onto(raw: &serde_json::Value, shape: &serde_json::Value) -> serde_json::Value {
    use serde_json::Value;
    match (raw, shape) {
        (Value::Object(raw_obj), Value::Object(shape_obj)) => {
            let mut out = serde_json::Map::new();
            for (key, shape_value) in shape_obj {
                let value = match raw_obj.get(key) {
                    // Legacy provider aliases can hide in `provider_models`
                    // keys; keep that map raw so the diff rewrites its keys
                    // to the canonical wire names on the first save.
                    Some(raw_value) if key == "provider_models" => raw_value.clone(),
                    Some(raw_value) => project_onto(raw_value, shape_value),
                    None => shape_value.clone(),
                };
                out.insert(key.clone(), value);
            }
            Value::Object(out)
        }
        _ => raw.clone(),
    }
}

fn baseline_for(path: &std::path::Path) -> Option<serde_json::Value> {
    match SAVE_BASELINES.lock() {
        Ok(map) => map.get(path).cloned(),
        Err(poisoned) => poisoned.into_inner().get(path).cloned(),
    }
}

/// Load config from disk, migrating older files to the current schema.
/// A missing file yields defaults. A present file that does not strictly
/// parse is salvaged field by field (bad fields fall back to their
/// defaults, the rest survives); only a file that is not a JSON object at
/// all falls back to full defaults. Unparseable originals are backed up to
/// `config.json.bak` the first time they are seen — an existing backup is
/// never overwritten.
pub fn load() -> AppConfig {
    load_from_path(&config_path())
}

/// Load config from an explicit config directory (web server: the dir is
/// part of `WebState`, never ambient env). Same tolerant load + baseline
/// bookkeeping as [`load`], keyed by that directory's `config.json`.
pub fn load_at(dir: &std::path::Path) -> AppConfig {
    load_from_path(&dir.join("config.json"))
}

/// Save config into an explicit config directory; see [`load_at`] and
/// [`save`] (atomic, 0600, baseline-diff merge over the fresh disk file).
pub fn save_at(cfg: &AppConfig, dir: &std::path::Path) -> std::io::Result<()> {
    save_to(cfg, &dir.join("config.json"))
}

fn finish_load(
    path: &std::path::Path,
    mut cfg: AppConfig,
    disk: Option<&serde_json::Value>,
) -> AppConfig {
    backfill_opencode_key_from_sibling_file(&mut cfg, path);
    // Baseline = raw on-disk values projected onto the loaded shape, with
    // the version as read (0 when the file predates the field): the first
    // save therefore stamps the migrated version and canonicalizes legacy
    // spellings even when nothing else changed.
    let disk_version = disk.map(disk_schema_version).unwrap_or(0);
    match serde_json::to_value(&cfg) {
        Ok(shape) => {
            let mut baseline = disk.map(|raw| project_onto(raw, &shape)).unwrap_or(shape);
            if let serde_json::Value::Object(obj) = &mut baseline {
                obj.insert(
                    "schema_version".into(),
                    serde_json::Value::from(disk_version),
                );
            }
            remember_baseline_value(path, baseline);
        }
        Err(_) => {
            let mut baseline = cfg.clone();
            baseline.schema_version = disk_version;
            remember_baseline(path, &baseline);
        }
    }
    cfg.schema_version = cfg.schema_version.max(crate::model::CURRENT_SCHEMA_VERSION);
    cfg
}

fn disk_schema_version(value: &serde_json::Value) -> u32 {
    value
        .get("schema_version")
        .and_then(serde_json::Value::as_u64)
        .map(|n| u32::try_from(n).unwrap_or(u32::MAX))
        .unwrap_or(0)
}

fn load_from_path(path: &std::path::Path) -> AppConfig {
    match std::fs::read(path) {
        Ok(bytes) => match serde_json::from_slice::<AppConfig>(&bytes) {
            Ok(cfg) => {
                set_load_degraded(false);
                let disk = serde_json::from_slice::<serde_json::Value>(&bytes).ok();
                finish_load(path, cfg, disk.as_ref())
            }
            Err(_) => {
                set_load_degraded(true);
                backup_if_absent(path, &bytes);
                let disk = match serde_json::from_slice::<serde_json::Value>(&bytes) {
                    Ok(value @ serde_json::Value::Object(_)) => Some(value),
                    _ => None,
                };
                let cfg = match &disk {
                    Some(serde_json::Value::Object(map)) => salvage_config(map),
                    _ => AppConfig::default(),
                };
                finish_load(path, cfg, disk.as_ref())
            }
        },
        Err(_) => {
            set_load_degraded(false);
            let cfg = AppConfig::default();
            remember_baseline(path, &cfg);
            cfg
        }
    }
}

/// Copy `bytes` to `<path>.bak` unless a backup already exists: the first
/// corrupt sighting is the valuable one, later degraded loads must not
/// replace it with an equally-bad (or post-reset) file.
fn backup_if_absent(path: &std::path::Path, bytes: &[u8]) {
    let bak = path.with_extension("json.bak");
    if bak.exists() {
        return;
    }
    if std::fs::write(&bak, bytes).is_ok() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&bak, std::fs::Permissions::from_mode(0o600));
        }
    }
}

/// Rebuild a config from a JSON object that failed the strict parse by
/// adopting each top-level field only if it deserializes cleanly on its
/// own; fields that fail keep their default. One bad enum/type value can
/// no longer reset the whole file.
fn salvage_config(map: &serde_json::Map<String, serde_json::Value>) -> AppConfig {
    use serde_json::Value;
    let base = AppConfig::default();
    let Ok(base_value) = serde_json::to_value(&base) else {
        return base;
    };
    let Some(mut salvaged) = base_value.as_object().cloned() else {
        return base;
    };
    for (key, value) in map {
        if key == "models" {
            salvage_models_field(&mut salvaged, value);
            continue;
        }
        let mut trial = salvaged.clone();
        trial.insert(key.clone(), value.clone());
        if serde_json::from_value::<AppConfig>(Value::Object(trial)).is_ok() {
            salvaged.insert(key.clone(), value.clone());
        }
    }
    serde_json::from_value(Value::Object(salvaged)).unwrap_or(base)
}

/// `models` salvage: whole-field first, then per agent role, so one bad
/// role (e.g. a removed provider) keeps the other roles' models.
fn salvage_models_field(
    salvaged: &mut serde_json::Map<String, serde_json::Value>,
    value: &serde_json::Value,
) {
    use serde_json::Value;
    let mut trial = salvaged.clone();
    trial.insert("models".into(), value.clone());
    if serde_json::from_value::<AppConfig>(Value::Object(trial)).is_ok() {
        salvaged.insert("models".into(), value.clone());
        return;
    }
    let Some(roles) = value.as_object() else {
        return;
    };
    let mut models = salvaged
        .get("models")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for (role, role_value) in roles {
        let mut trial_models = models.clone();
        trial_models.insert(role.clone(), role_value.clone());
        let mut trial = salvaged.clone();
        trial.insert("models".into(), Value::Object(trial_models.clone()));
        if serde_json::from_value::<AppConfig>(Value::Object(trial)).is_ok() {
            models = trial_models;
        }
    }
    salvaged.insert("models".into(), Value::Object(models));
}

/// Persist config as pretty JSON, creating the parent directory if needed.
/// The write is atomic (temp -> sync -> rename, 0600) and merge-safe: when
/// this process loaded (or last saved) the file, only the fields changed
/// since that baseline are patched over the fresh on-disk content, so
/// concurrent WebUI edits and unknown fields survive. Without a baseline —
/// or over a missing/corrupt on-disk file — the whole config is written.
pub fn save(cfg: &AppConfig) -> std::io::Result<()> {
    save_to(cfg, &config_path())
}

fn save_to(cfg: &AppConfig, path: &std::path::Path) -> std::io::Result<()> {
    crate::fs::ensure_parent_dir(path)?;
    let new_value = serde_json::to_value(cfg)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let merged = merge_over_disk(&new_value, path);
    let json = serde_json::to_string_pretty(&merged)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    #[cfg(unix)]
    let mode = 0o600;
    #[cfg(not(unix))]
    let mode = 0;
    crate::fs::atomic_write(path, json.as_bytes(), mode)?;
    remember_baseline(path, cfg);
    Ok(())
}

fn merge_over_disk(new_value: &serde_json::Value, path: &std::path::Path) -> serde_json::Value {
    use serde_json::Value;
    let disk_bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(_) => return new_value.clone(),
    };
    let disk_value: Value = match serde_json::from_slice(&disk_bytes) {
        Ok(value) => value,
        Err(_) => {
            backup_if_absent(path, &disk_bytes);
            return new_value.clone();
        }
    };
    if !disk_value.is_object() {
        backup_if_absent(path, &disk_bytes);
        return new_value.clone();
    }
    let Some(base) = baseline_for(path) else {
        return new_value.clone();
    };
    let mut merged = disk_value;
    apply_diff(&mut merged, &diff_values(&base, new_value));
    merged
}

enum Diff {
    Same,
    Set(serde_json::Value),
    Remove,
    Obj(Vec<(String, Diff)>),
}

/// Recursive field diff: objects recurse so a change to one nested leaf
/// (e.g. one agent's model) does not replace sibling leaves a concurrent
/// writer may have just changed; everything else replaces whole.
fn diff_values(base: &serde_json::Value, new: &serde_json::Value) -> Diff {
    use serde_json::Value;
    if base == new {
        return Diff::Same;
    }
    match (base, new) {
        (Value::Object(base_obj), Value::Object(new_obj)) => {
            let mut entries = Vec::new();
            for (key, base_value) in base_obj {
                match new_obj.get(key) {
                    None => entries.push((key.clone(), Diff::Remove)),
                    Some(new_value) => {
                        let diff = diff_values(base_value, new_value);
                        if !matches!(diff, Diff::Same) {
                            entries.push((key.clone(), diff));
                        }
                    }
                }
            }
            for (key, new_value) in new_obj {
                if !base_obj.contains_key(key) {
                    entries.push((key.clone(), Diff::Set(new_value.clone())));
                }
            }
            if entries.is_empty() {
                Diff::Same
            } else {
                Diff::Obj(entries)
            }
        }
        _ => Diff::Set(new.clone()),
    }
}

fn apply_diff(target: &mut serde_json::Value, diff: &Diff) {
    use serde_json::Value;
    match diff {
        Diff::Same | Diff::Remove => {}
        Diff::Set(value) => *target = value.clone(),
        Diff::Obj(entries) => {
            if !target.is_object() {
                *target = Value::Object(serde_json::Map::new());
            }
            let Value::Object(obj) = target else {
                return;
            };
            for (key, entry_diff) in entries {
                match entry_diff {
                    Diff::Remove => {
                        obj.remove(key);
                    }
                    _ => {
                        let entry = obj.entry(key.clone()).or_insert(Value::Null);
                        apply_diff(entry, entry_diff);
                    }
                }
            }
        }
    }
}

const TYPESAFE_VARS: &[&str] = &[
    "SHOYA_TYPESAFE_API_KEY",
    "HONYA_TYPESAFE_API_KEY",
    "TYPESAFE_API_KEY",
];

fn non_empty(v: &str) -> Option<String> {
    let v = v.trim();
    (!v.is_empty()).then(|| v.to_string())
}

/// Env wins over the persisted value; empty/whitespace counts as absent.
fn resolve_key(vars: &[&str], saved: Option<&str>) -> Option<String> {
    first_env(vars).or_else(|| saved.and_then(non_empty))
}

/// Resolve one provider's credential from its registry row: env vars, then
/// the saved config field, then the row's fallback key file (if any).
/// Empty/whitespace values count as absent at every step, so persisting an
/// emptied provider field never shadows a fallback with a blank.
pub fn resolve_provider_key(provider: Provider, cfg: &AppConfig) -> Option<String> {
    let key = provider_spec(provider).key;
    resolve_key_from_sources(
        first_env(key.env()),
        key.saved().get(cfg).map(str::to_string),
        key.file()
            .and_then(|name| read_key_file(&config_dir().join(name))),
    )
}

/// First non-empty of env, saved config, fallback file.
fn resolve_key_from_sources(
    env: Option<String>,
    saved: Option<String>,
    file: Option<String>,
) -> Option<String> {
    [env, saved, file]
        .iter()
        .find_map(|c| c.as_deref().and_then(non_empty))
}

/// Resolve the OpenRouter API key. The environment wins (SHOYA_API_KEY, then
/// the deprecated HONYA_API_KEY, then OPENROUTER_API_KEY); otherwise the key
/// persisted in the config is used.
/// Empty/whitespace values are treated as absent.
pub fn resolve_api_key(cfg: &AppConfig) -> Option<String> {
    resolve_provider_key(Provider::OpenRouter, cfg)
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
        .find_map(|var| std::env::var(var).ok().as_deref().and_then(non_empty))
}

/// The API key supplied via the environment (SHOYA_API_KEY, then HONYA_API_KEY,
/// then OPENROUTER_API_KEY), if any. When this is set it overrides the saved config
/// key, so the in-app Settings editor surfaces it as read-only.
pub fn api_key_from_env() -> Option<String> {
    first_env(provider_spec(Provider::OpenRouter).key.env())
}

pub fn resolve_tokenrouter_key(cfg: &AppConfig) -> Option<String> {
    resolve_provider_key(Provider::Tokenrouter, cfg)
}

pub fn tokenrouter_key_from_env() -> Option<String> {
    first_env(provider_spec(Provider::Tokenrouter).key.env())
}

/// OpenCodeGo key: the environment (SHOYA_OPENCODE_API_KEY, then the
/// deprecated HONYA_OPENCODE_API_KEY, then OPENCODE_API_KEY) wins, then the
/// key saved in `config.json`, then the `opencode.key` fallback file.
/// Empty/whitespace values count as absent at every step, so persisting an
/// emptied provider field never shadows a fallback with a blank.
pub fn resolve_opencode_key(cfg: &AppConfig) -> Option<String> {
    resolve_provider_key(Provider::OpenCodeGo, cfg)
}

/// Sibling fallback file `<config dir>/opencode.key`: one line holding the raw
/// key. It survives a `config.json` that is ever re-created or migrated from a
/// schema that did not know the field, and shoya never writes it — create it
/// once (e.g. `install -m 600 <(printf 'sk-...') ~/.config/honya/opencode.key`)
/// outside the git repo.
pub fn opencode_key_file() -> PathBuf {
    config_dir().join(OPENCODE_KEY_FILE)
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
        && let Some(key) = read_key_file(&dir.join(OPENCODE_KEY_FILE))
    {
        cfg.opencode_api_key = Some(key);
    }
}

/// Read the first non-empty env var without the `cfg(test)` sandbox gate: the
/// regular suite must stay offline, but `#[ignore]`d live tests opt in.
#[cfg(test)]
fn first_env_live(vars: &[&str]) -> Option<String> {
    vars.iter()
        .find_map(|var| std::env::var(var).ok().as_deref().and_then(non_empty))
}

/// Key lookup for `#[ignore]`d live tests (`cargo test -- --ignored`): the
/// real environment, then the real `~/.config/honya/config.json`, then the
/// real `~/.config/honya/opencode.key`. The returned key is real and must
/// never be written into a tracked file.
#[cfg(test)]
pub fn live_opencode_key() -> Option<String> {
    if let Some(key) = first_env_live(provider_spec(Provider::OpenCodeGo).key.env()) {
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
    first_env(provider_spec(Provider::OpenCodeGo).key.env())
}

/// TypeSafe key for the System One review gate. Only the TypeSafe transport
/// needs it; the OpenRouter transport reuses the OpenRouter key.
pub fn resolve_typesafe_key(cfg: &AppConfig) -> Option<String> {
    resolve_key(TYPESAFE_VARS, cfg.typesafe_api_key.as_deref())
}

pub fn typesafe_key_from_env() -> Option<String> {
    first_env(TYPESAFE_VARS)
}

pub fn resolve_google_key(cfg: &AppConfig) -> Option<String> {
    resolve_provider_key(Provider::Google, cfg)
}

pub fn google_key_from_env() -> Option<String> {
    first_env(provider_spec(Provider::Google).key.env())
}

pub fn resolve_cloudflare_account_id(cfg: &AppConfig) -> Option<String> {
    let key = provider_spec(Provider::Cloudflare).key;
    resolve_key(
        key.account_env(),
        key.account_saved().and_then(|field| field.get(cfg)),
    )
}

pub fn cloudflare_account_id_from_env() -> Option<String> {
    first_env(provider_spec(Provider::Cloudflare).key.account_env())
}

pub fn resolve_cloudflare_api_token(cfg: &AppConfig) -> Option<String> {
    resolve_provider_key(Provider::Cloudflare, cfg)
}

pub fn cloudflare_api_token_from_env() -> Option<String> {
    first_env(provider_spec(Provider::Cloudflare).key.env())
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
    Provider::ALL
        .iter()
        .any(|provider| match provider_spec(*provider).key {
            KeySpec::Single { .. } => resolve_provider_key(*provider, cfg).is_some(),
            KeySpec::Cloudflare { .. } => resolve_cloudflare_credentials(cfg).is_some(),
        })
}

/// Truthiness helper for opt-in env flags. `SHOYA_*` wins when present;
/// `HONYA_*` is the deprecated fallback (same presence rule as [`env_var`]).
pub fn env_truthy(name: &str) -> bool {
    if let Some(rest) = name.strip_prefix("HONYA_") {
        let primary = format!("SHOYA_{rest}");
        if let Ok(v) = std::env::var(&primary) {
            return is_truthy(&v);
        }
    }
    std::env::var(name).map(|v| is_truthy(&v)).unwrap_or(false)
}

fn is_truthy(v: &str) -> bool {
    matches!(
        v.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

#[cfg(test)]
mod tests {
    use super::{
        any_provider_key, api_key_from_env, env_truthy, env_var, first_env, read_key_file,
        resolve_key_from_sources, resolve_opencode_key,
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

    #[test]
    fn env_fallback_prefers_primary_over_legacy() {
        // SAFETY: single-threaded test; unique names restored afterward.
        unsafe { std::env::set_var("HONYA_TEST_FALLBACK", "yes") };
        assert_eq!(
            env_var("HONYA_TEST_FALLBACK").as_deref(),
            Some("yes"),
            "HONYA_* alone still resolves"
        );
        assert!(
            env_truthy("HONYA_TEST_FALLBACK"),
            "HONYA_* alone still counts"
        );
        unsafe { std::env::set_var("SHOYA_TEST_FALLBACK", "primary") };
        assert_eq!(
            env_var("HONYA_TEST_FALLBACK").as_deref(),
            Some("primary"),
            "SHOYA_* wins when both are set"
        );
        unsafe { std::env::set_var("SHOYA_TEST_FALLBACK", "0") };
        assert!(
            !env_truthy("HONYA_TEST_FALLBACK"),
            "a present SHOYA_* shadows even a truthy HONYA_*"
        );
        unsafe { std::env::remove_var("SHOYA_TEST_FALLBACK") };
        unsafe { std::env::remove_var("HONYA_TEST_FALLBACK") };
        assert!(env_var("HONYA_TEST_FALLBACK").is_none());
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
        assert_eq!(resolve_key_from_sources(None, None, None), None);
        // No `!any_provider_key` assert here: it also consults the real
        // `~/.config/honya/opencode.key`, which exists on machines whose
        // owner stored a key (see the true-path assert above).
    }

    /// Fallback order (env, then `config.json`, then `opencode.key`): a blank
    /// at any step falls through instead of shadowing a later source.
    #[test]
    fn opencode_key_resolution_order_is_env_then_saved_then_file() {
        let order = resolve_key_from_sources;
        assert_eq!(
            order(
                Some("env".into()),
                Some("saved".into()),
                Some("file".into())
            )
            .as_deref(),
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
        assert_eq!(
            order(Some(" ".into()), Some("\t".into()), Some("\n".into())),
            None
        );
    }

    /// The fallback file holds one line; blanks and missing files are absent.
    #[test]
    fn opencode_key_file_read_takes_first_line_and_rejects_blanks() {
        let dir = std::env::temp_dir().join(format!("shoya-keyfile-{}", std::process::id()));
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
        use super::super::{config_dir_from, config_path, load_from_path, save_to};
        use crate::model::{
            AgentModel, AppConfig, CURRENT_SCHEMA_VERSION, Provider, TargetLanguage, ThemeId,
        };
        use std::path::PathBuf;

        fn scratch(name: &str) -> PathBuf {
            let dir = std::env::temp_dir().join(format!(
                "shoya-load-test-{}-{}",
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
            assert_eq!(cfg.chunk_target_tokens, 2500);
            assert_eq!(cfg.chunk_hard_cap_tokens, 3400);
            assert_eq!(cfg.continuity_sentences, 3);
            assert_eq!(cfg.models.orchestrator.model, "google/gemini-3.5-flash");
            assert!(!bak_of(&path).exists(), "a loadable file leaves no backup");
            let _ = std::fs::remove_dir_all(path.parent().unwrap());
        }

        #[test]
        fn corrupt_file_defaults_and_never_overwrites_existing_backup() {
            let path = scratch("corrupt");
            std::fs::write(bak_of(&path), b"stale backup").unwrap();
            std::fs::write(&path, b"{this is not json,,,").unwrap();
            let cfg = load_from_path(&path);
            assert_eq!(
                serde_json::to_value(&cfg).unwrap(),
                serde_json::to_value(AppConfig::default()).unwrap()
            );
            // The first backup wins: a later degraded load must not replace
            // it with the equally-corrupt bytes it just failed to parse.
            assert_eq!(std::fs::read(bak_of(&path)).unwrap(), b"stale backup");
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

        /// Restart simulation: a pre-schema-version file (no `schema_version`,
        /// no Cloudflare fields, no referer/title) keeps every stored value,
        /// gains the current version and header defaults, and an unknown
        /// future field survives the load -> save round-trip.
        #[test]
        fn restart_old_config_without_new_fields_keeps_values() {
            let path = scratch("restart-legacy");
            std::fs::write(
                &path,
                r#"{"models":{"translator":{"provider":"opencode-go","model":"beam-free"},
                        "orchestrator":"a/o"},
                    "max_attempts":6,"api_key":"sk-keep","theme":"terminal",
                    "future_field":{"nested":true}}"#,
            )
            .unwrap();
            let cfg = load_from_path(&path);
            assert_eq!(cfg.schema_version, CURRENT_SCHEMA_VERSION);
            assert_eq!(cfg.max_attempts, 6);
            assert_eq!(cfg.api_key.as_deref(), Some("sk-keep"));
            assert_eq!(cfg.models.translator.model, "beam-free");
            assert_eq!(cfg.models.orchestrator, AgentModel::openrouter("a/o"));
            assert!(cfg.cloudflare_account_id.is_none());
            assert!(cfg.cloudflare_api_token.is_none());
            assert_eq!(
                cfg.referer.as_deref(),
                AppConfig::default().referer.as_deref()
            );
            save_to(&cfg, &path).unwrap();
            let saved: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            assert_eq!(saved["schema_version"], CURRENT_SCHEMA_VERSION);
            assert_eq!(saved["api_key"], "sk-keep");
            assert_eq!(saved["models"]["translator"]["provider"], "opencode-go");
            assert_eq!(saved["future_field"]["nested"], true);
            // And the migrated file loads cleanly on the next restart.
            let again = load_from_path(&path);
            assert_eq!(again.max_attempts, 6);
            assert!(!bak_of(&path).exists(), "migrated file needs no backup");
            let _ = std::fs::remove_dir_all(path.parent().unwrap());
        }

        /// One bad field (unknown enum variant) must degrade only itself:
        /// keys, models and the Cloudflare pair all survive, and the
        /// original bytes land in `.bak`.
        #[test]
        fn single_bad_field_salvages_the_rest() {
            let path = scratch("bad-field");
            let raw = r#"{"theme":"no-such-theme","max_attempts":9,
                "api_key":"sk-keep",
                "cloudflare_account_id":"cf-acct","cloudflare_api_token":"cf-tok",
                "models":{"translator":{"provider":"opencode-go","model":"beam-free"},
                          "reviewer":"a/r"}}"#;
            std::fs::write(&path, raw).unwrap();
            let cfg = load_from_path(&path);
            assert_eq!(cfg.theme, ThemeId::default());
            assert_eq!(cfg.max_attempts, 9);
            assert_eq!(cfg.api_key.as_deref(), Some("sk-keep"));
            assert_eq!(cfg.cloudflare_account_id.as_deref(), Some("cf-acct"));
            assert_eq!(cfg.cloudflare_api_token.as_deref(), Some("cf-tok"));
            assert_eq!(cfg.models.translator.model, "beam-free");
            assert_eq!(cfg.models.reviewer, AgentModel::openrouter("a/r"));
            assert_eq!(std::fs::read(bak_of(&path)).unwrap(), raw.as_bytes());
            let _ = std::fs::remove_dir_all(path.parent().unwrap());
        }

        /// Legacy `openrouter` and the removed `codex` provider (de61d23)
        /// both load as canonical `open-router`; a resave writes only the
        /// canonical wire name.
        #[test]
        fn legacy_and_removed_providers_migrate_on_load() {
            let path = scratch("legacy-provider");
            std::fs::write(
                &path,
                r#"{"api_key":"sk-keep","models":{
                    "translator":{"provider":"openrouter","model":"a/t",
                                  "provider_models":{"openrouter":"a/t"}},
                    "reviewer":{"provider":"codex","model":"gpt-5-codex"},
                    "orchestrator":{"provider":"open-router","model":"a/o"}}}"#,
            )
            .unwrap();
            let cfg = load_from_path(&path);
            assert_eq!(cfg.api_key.as_deref(), Some("sk-keep"));
            assert_eq!(cfg.models.translator.provider, Provider::OpenRouter);
            assert_eq!(
                cfg.models
                    .translator
                    .provider_models
                    .get(&Provider::OpenRouter)
                    .map(String::as_str),
                Some("a/t")
            );
            assert_eq!(cfg.models.reviewer.provider, Provider::OpenRouter);
            assert_eq!(cfg.models.reviewer.model, "gpt-5-codex");
            save_to(&cfg, &path).unwrap();
            let saved: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            assert_eq!(saved["models"]["translator"]["provider"], "open-router");
            assert_eq!(saved["models"]["reviewer"]["provider"], "open-router");
            let translator_models = saved["models"]["translator"]["provider_models"]
                .as_object()
                .unwrap();
            assert!(translator_models.contains_key("open-router"));
            assert!(!translator_models.contains_key("openrouter"));
            let _ = std::fs::remove_dir_all(path.parent().unwrap());
        }

        /// Merge-safe save: the TUI loaded at startup, the WebUI then edited
        /// the file, and the TUI's later save (one field changed) must not
        /// revert the WebUI's model/key/unknown-field edits.
        #[test]
        fn merge_safe_save_preserves_concurrent_webui_edit() {
            let path = scratch("merge-safe");
            std::fs::write(
                &path,
                r#"{"theme":"terminal","max_attempts":4,"api_key":"sk",
                    "models":{"translator":{"provider":"opencode-go","model":"old-t"}}}"#,
            )
            .unwrap();
            let mut cfg = load_from_path(&path);
            // WebUI lands after the TUI's load.
            let mut disk: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            disk["models"]["translator"]["model"] = "webui-t".into();
            disk["cloudflare_api_token"] = "cf-web".into();
            disk["webui_note"] = "hi".into();
            std::fs::write(&path, serde_json::to_string_pretty(&disk).unwrap()).unwrap();
            // TUI changes exactly one field, then saves its snapshot.
            cfg.max_attempts = 8;
            save_to(&cfg, &path).unwrap();
            let saved: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            assert_eq!(saved["max_attempts"], 8, "the TUI change lands");
            assert_eq!(saved["models"]["translator"]["model"], "webui-t");
            assert_eq!(saved["cloudflare_api_token"], "cf-web");
            assert_eq!(saved["webui_note"], "hi");
            assert_eq!(saved["api_key"], "sk");
            let _ = std::fs::remove_dir_all(path.parent().unwrap());
        }

        /// The unified config-dir recipe: SHOYA_CONFIG_DIR wins (with the
        /// HONYA_CONFIG_DIR fallback), absolute XDG next, relative XDG
        /// ignored, HOME fallback last.
        #[test]
        fn config_dir_recipe_override_then_absolute_xdg_then_home() {
            let pb = PathBuf::from;
            // Absolute samples that are absolute on this platform: "/xdg" is
            // not absolute on Windows (drive-relative), so build the XDG and
            // HOME samples per platform. HOME itself needs no absoluteness
            // check in `config_dir_from`, but keep it absolute for realism.
            #[cfg(windows)]
            let (h, xdg, xdg_runtime, home, home_runtime) = (
                pb("C:\\h"),
                pb("C:\\xdg"),
                pb("C:\\xdg\\honya"),
                pb("C:\\home\\u"),
                pb("C:\\home\\u\\.config\\honya"),
            );
            #[cfg(not(windows))]
            let (h, xdg, xdg_runtime, home, home_runtime) = (
                pb("/h"),
                pb("/xdg"),
                pb("/xdg/honya"),
                pb("/home/u"),
                pb("/home/u/.config/honya"),
            );
            assert_eq!(
                config_dir_from(Some(h.clone()), Some(xdg.clone()), None, Some(home.clone())),
                h
            );
            assert_eq!(
                config_dir_from(None, Some(xdg.clone()), None, Some(home.clone())),
                xdg_runtime
            );
            assert_eq!(
                config_dir_from(None, Some(pb("relative-xdg")), None, Some(home.clone())),
                home_runtime
            );
            assert_eq!(
                config_dir_from(Some(pb("")), None, None, Some(home.clone())),
                home_runtime
            );
            assert_eq!(config_dir_from(None, None, None, None), pb(".config/honya"));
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
