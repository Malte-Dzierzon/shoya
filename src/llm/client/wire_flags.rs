//! Provider identity registry (base URLs, credential sources, serde slug) plus
//! session header and Zen Go session ids (from `client.rs`; behavior unchanged).

use crate::model::{AppConfig, Provider};

pub const OPENROUTER_BASE_URL: &str = "https://openrouter.ai/api/v1";
pub const TOKENROUTER_BASE_URL: &str = "https://api.tokenrouter.com/v1";
/// OpenCodeGo (opencode.ai Zen Go) serves OpenAI-compatible chat completions.
pub const OPENCODEGO_BASE_URL: &str = "https://opencode.ai/zen/go/v1";
/// Routing header the Zen Go gateway requires on every request. Only ever sent
/// to opencode.ai endpoints — never to OpenRouter, Gemini, Cloudflare, etc.
pub const OPENCODE_SESSION_HEADER: &str = "x-opencode-session";
pub const GOOGLE_INTERACTIONS_BASE_URL: &str = "https://generativelanguage.googleapis.com/v1beta";
pub const CLOUDFLARE_WORKERS_AI_BASE_URL_PREFIX: &str =
    "https://api.cloudflare.com/client/v4/accounts";

// --- Credential identity -------------------------------------------------

/// Env var names for the OpenRouter key, in precedence order.
pub const OPENROUTER_VARS: &[&str] = &["SHOYA_API_KEY", "HONYA_API_KEY", "OPENROUTER_API_KEY"];
pub const TOKENROUTER_VARS: &[&str] = &[
    "SHOYA_TOKENROUTER_API_KEY",
    "HONYA_TOKENROUTER_API_KEY",
    "TOKENROUTER_API_KEY",
];
pub const OPENCODE_VARS: &[&str] = &[
    "SHOYA_OPENCODE_API_KEY",
    "HONYA_OPENCODE_API_KEY",
    "OPENCODE_API_KEY",
];
pub const GOOGLE_VARS: &[&str] = &[
    "SHOYA_GOOGLE_API_KEY",
    "HONYA_GOOGLE_API_KEY",
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
];
pub const CLOUDFLARE_ACCOUNT_VARS: &[&str] = &[
    "SHOYA_CLOUDFLARE_ACCOUNT_ID",
    "HONYA_CLOUDFLARE_ACCOUNT_ID",
    "CLOUDFLARE_ACCOUNT_ID",
    "CF_ACCOUNT_ID",
];
pub const CLOUDFLARE_TOKEN_VARS: &[&str] = &[
    "SHOYA_CLOUDFLARE_API_TOKEN",
    "HONYA_CLOUDFLARE_API_TOKEN",
    "CLOUDFLARE_API_TOKEN",
    "CLOUDFLARE_API_KEY",
    "CF_API_TOKEN",
];
/// Fallback key file (in the config dir) for OpenCodeGo.
pub const OPENCODE_KEY_FILE: &str = "opencode.key";

/// Wire protocol and endpoint of one provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wire {
    /// OpenAI-compatible chat completions at this fixed base URL.
    OpenAiCompatible(&'static str),
    /// Gemini Interactions API at this fixed base URL.
    GoogleInteractions(&'static str),
    /// Cloudflare Workers AI: `<prefix>/<account_id>/ai/v1`.
    CloudflareWorkersAi { prefix: &'static str },
}

/// One persisted [`AppConfig`] field a provider credential can come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SavedField {
    ApiKey,
    TokenrouterApiKey,
    OpencodeApiKey,
    GoogleApiKey,
    CloudflareAccountId,
    CloudflareApiToken,
}

impl SavedField {
    /// The field's raw value in `cfg` (emptiness is the caller's call).
    pub fn get(self, cfg: &AppConfig) -> Option<&str> {
        match self {
            SavedField::ApiKey => cfg.api_key.as_deref(),
            SavedField::TokenrouterApiKey => cfg.tokenrouter_api_key.as_deref(),
            SavedField::OpencodeApiKey => cfg.opencode_api_key.as_deref(),
            SavedField::GoogleApiKey => cfg.google_api_key.as_deref(),
            SavedField::CloudflareAccountId => cfg.cloudflare_account_id.as_deref(),
            SavedField::CloudflareApiToken => cfg.cloudflare_api_token.as_deref(),
        }
    }
}

/// Where a provider's credentials come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeySpec {
    /// One bearer key: env vars, then a saved field, then an optional file.
    Single {
        env: &'static [&'static str],
        saved: SavedField,
        file: Option<&'static str>,
    },
    /// An account id plus an API token, each env-first (Cloudflare).
    Cloudflare {
        token_env: &'static [&'static str],
        token: SavedField,
        account_env: &'static [&'static str],
        account: SavedField,
    },
}

impl KeySpec {
    /// Env var names in precedence order for the bearer key/token.
    pub fn env(self) -> &'static [&'static str] {
        match self {
            KeySpec::Single { env, .. } => env,
            KeySpec::Cloudflare { token_env, .. } => token_env,
        }
    }

    /// Saved config field for the bearer key/token.
    pub fn saved(self) -> SavedField {
        match self {
            KeySpec::Single { saved, .. } => saved,
            KeySpec::Cloudflare { token, .. } => token,
        }
    }

    /// Fallback key file name in the config dir, if the provider has one.
    pub fn file(self) -> Option<&'static str> {
        match self {
            KeySpec::Single { file, .. } => file,
            KeySpec::Cloudflare { .. } => None,
        }
    }

    /// Env var names for the account id (empty unless account-scoped).
    pub fn account_env(self) -> &'static [&'static str] {
        match self {
            KeySpec::Single { .. } => &[],
            KeySpec::Cloudflare { account_env, .. } => account_env,
        }
    }

    /// Saved config field for the account id, if account-scoped.
    pub fn account_saved(self) -> Option<SavedField> {
        match self {
            KeySpec::Single { .. } => None,
            KeySpec::Cloudflare { account, .. } => Some(account),
        }
    }
}

/// One row of the provider identity table: everything that used to be
/// repeated between the provider enum, the base-URL constants, the key
/// resolvers and `ClientSet`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderSpec {
    pub provider: Provider,
    /// Serde (kebab-case) name; also the model-cache file slug.
    pub slug: &'static str,
    /// Label the debug/wire log uses for this provider's client.
    pub debug_label: &'static str,
    pub wire: Wire,
    pub key: KeySpec,
}

pub const OPENROUTER: ProviderSpec = ProviderSpec {
    provider: Provider::OpenRouter,
    slug: "open-router",
    debug_label: "openrouter",
    wire: Wire::OpenAiCompatible(OPENROUTER_BASE_URL),
    key: KeySpec::Single {
        env: OPENROUTER_VARS,
        saved: SavedField::ApiKey,
        file: None,
    },
};
pub const TOKENROUTER: ProviderSpec = ProviderSpec {
    provider: Provider::Tokenrouter,
    slug: "tokenrouter",
    debug_label: "tokenrouter",
    wire: Wire::OpenAiCompatible(TOKENROUTER_BASE_URL),
    key: KeySpec::Single {
        env: TOKENROUTER_VARS,
        saved: SavedField::TokenrouterApiKey,
        file: None,
    },
};
pub const GOOGLE: ProviderSpec = ProviderSpec {
    provider: Provider::Google,
    slug: "google",
    debug_label: "google",
    wire: Wire::GoogleInteractions(GOOGLE_INTERACTIONS_BASE_URL),
    key: KeySpec::Single {
        env: GOOGLE_VARS,
        saved: SavedField::GoogleApiKey,
        file: None,
    },
};
pub const CLOUDFLARE: ProviderSpec = ProviderSpec {
    provider: Provider::Cloudflare,
    slug: "cloudflare",
    debug_label: "cloudflare",
    wire: Wire::CloudflareWorkersAi {
        prefix: CLOUDFLARE_WORKERS_AI_BASE_URL_PREFIX,
    },
    key: KeySpec::Cloudflare {
        token_env: CLOUDFLARE_TOKEN_VARS,
        token: SavedField::CloudflareApiToken,
        account_env: CLOUDFLARE_ACCOUNT_VARS,
        account: SavedField::CloudflareAccountId,
    },
};
pub const OPENCODEGO: ProviderSpec = ProviderSpec {
    provider: Provider::OpenCodeGo,
    slug: "opencode-go",
    debug_label: "opencode-go",
    wire: Wire::OpenAiCompatible(OPENCODEGO_BASE_URL),
    key: KeySpec::Single {
        env: OPENCODE_VARS,
        saved: SavedField::OpencodeApiKey,
        file: Some(OPENCODE_KEY_FILE),
    },
};

/// Every provider's identity, in [`Provider::ALL`] order.
pub const REGISTRY: [ProviderSpec; 5] = [OPENROUTER, TOKENROUTER, GOOGLE, CLOUDFLARE, OPENCODEGO];

/// The registry row for `provider`. Exhaustive on purpose: a new provider
/// fails to compile here until it gets a row.
pub fn provider_spec(provider: Provider) -> ProviderSpec {
    match provider {
        Provider::OpenRouter => OPENROUTER,
        Provider::Tokenrouter => TOKENROUTER,
        Provider::Google => GOOGLE,
        Provider::Cloudflare => CLOUDFLARE,
        Provider::OpenCodeGo => OPENCODEGO,
    }
}

/// Deterministic Zen Go session id (`ses_` + 32 lowercase hex) for `seed`.
/// Same seed → same id, so every chunk of one book project reuses one warm
/// session (KV/prompt caching) while different projects get different ids.
pub fn opencode_session_id(seed: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(seed.as_bytes());
    let hex: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("ses_{}", &hex[..32])
}

/// The session id for an endpoint: `Some` only for opencode.ai URLs, derived
/// from the working directory so it is stable per project. Falls back to a
/// once-per-process id when the directory is unavailable — never a fresh
/// random id per request, never one global hardcode shared by all projects.
pub(crate) fn opencode_session_for_url(base_url: &str) -> Option<String> {
    if !base_url.contains("opencode.ai") {
        return None;
    }
    Some(match std::env::current_dir() {
        Ok(dir) => opencode_session_id(&dir.to_string_lossy()),
        Err(_) => process_fallback_session_id().clone(),
    })
}

fn process_fallback_session_id() -> &'static String {
    static FALLBACK: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    FALLBACK.get_or_init(|| {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        opencode_session_id(&format!("shoya-fallback-{}-{nanos}", std::process::id()))
    })
}

/// Normalize an endpoint for scheduler keys: trailing slashes never create a
/// second gate for the same provider. Applied at client construction so every
/// `scheduler_key` for one endpoint is byte-identical.
pub fn normalize_endpoint(base_url: &str) -> String {
    base_url.trim_end_matches('/').to_string()
}

/// Bare Zen Go model id for the wire. OpenCode names Go models
/// `opencode-go/<id>` (its `/models` picker spelling); copied into a
/// free-text model field that spelling reaches us verbatim, and the
/// gateway exact-matches ids — `opencode-go/muse-ember-1.1-free` gets
/// HTTP 400 `Model opencode-go/muse-ember-1.1-free isn't included in
/// OpenCode Go` even though `/models` lists the bare id. Strip the
/// prefix for opencode.ai endpoints only; every other provider keeps
/// its ids untouched (OpenRouter ids legitimately contain `/`).
pub(crate) fn normalize_opencode_go_model<'a>(base_url: &str, model: &'a str) -> &'a str {
    if !base_url.contains("opencode.ai") {
        return model;
    }
    model
        .strip_prefix("opencode-go/")
        .filter(|rest| !rest.is_empty())
        .unwrap_or(model)
}

/// Log label for an extra lane (`lane-2 (host)`), stable per index.
pub fn lane_label(base_url: &str, index: usize) -> String {
    let after_scheme = base_url
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(base_url);
    let host = after_scheme.split('/').next().unwrap_or(after_scheme);
    format!("lane-{} ({host})", index + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_ses_id(id: &str) -> bool {
        id.len() == 36
            && id.starts_with("ses_")
            && id[4..]
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    }
    fn fixed_url(provider: Provider) -> Option<&'static str> {
        match provider_spec(provider).wire {
            Wire::OpenAiCompatible(url) | Wire::GoogleInteractions(url) => Some(url),
            Wire::CloudflareWorkersAi { .. } => None,
        }
    }

    /// Serde round-trip over `Provider::ALL`: every provider has exactly one
    /// registry row, and its serde name is the row's slug.
    #[test]
    fn registry_round_trips_every_provider() {
        assert_eq!(REGISTRY.len(), Provider::ALL.len());
        for p in Provider::ALL {
            let spec = provider_spec(p);
            assert_eq!(spec.provider, p);
            assert_eq!(REGISTRY.iter().filter(|s| s.provider == p).count(), 1);
            let json = serde_json::to_string(&p).expect("provider serializes");
            assert_eq!(json, format!("\"{}\"", spec.slug));
            let back: Provider = serde_json::from_str(&json).expect("provider deserializes");
            assert_eq!(back, p);
        }
    }

    /// The registry keeps the exact endpoint each provider had before.
    #[test]
    fn registry_endpoints_are_pinned() {
        assert_eq!(
            fixed_url(Provider::OpenRouter),
            Some("https://openrouter.ai/api/v1")
        );
        assert_eq!(
            fixed_url(Provider::Tokenrouter),
            Some("https://api.tokenrouter.com/v1")
        );
        assert_eq!(
            fixed_url(Provider::OpenCodeGo),
            Some("https://opencode.ai/zen/go/v1")
        );
        assert_eq!(
            fixed_url(Provider::Google),
            Some("https://generativelanguage.googleapis.com/v1beta")
        );
        assert_eq!(fixed_url(Provider::Cloudflare), None);
        assert_eq!(
            provider_spec(Provider::Cloudflare).wire,
            Wire::CloudflareWorkersAi {
                prefix: "https://api.cloudflare.com/client/v4/accounts"
            }
        );
        for spec in REGISTRY {
            match spec.wire {
                Wire::OpenAiCompatible(url) | Wire::GoogleInteractions(url) => {
                    assert!(url.starts_with("https://"), "{url}");
                    assert!(!url.ends_with('/'), "{url}");
                }
                Wire::CloudflareWorkersAi { prefix } => {
                    assert!(prefix.starts_with("https://"), "{prefix}")
                }
            }
        }
    }

    /// Every row names a real env list and a saved field that yields a value.
    #[test]
    fn registry_key_locations_resolve() {
        let cfg = AppConfig {
            api_key: Some("openrouter-key".into()),
            tokenrouter_api_key: Some("tokenrouter-key".into()),
            google_api_key: Some("google-key".into()),
            cloudflare_account_id: Some("account-id".into()),
            cloudflare_api_token: Some("cloudflare-token".into()),
            opencode_api_key: Some("opencode-key".into()),
            ..AppConfig::default()
        };
        for spec in REGISTRY {
            let key = spec.key;
            assert!(!key.env().is_empty(), "{:?}", spec.provider);
            assert!(key.env().iter().all(|v| !v.is_empty()));
            assert!(key.saved().get(&cfg).is_some(), "{:?}", spec.provider);
            if let Some(account) = key.account_saved() {
                assert!(account.get(&cfg).is_some(), "{:?}", spec.provider);
            }
        }
        assert_eq!(
            provider_spec(Provider::OpenRouter).key.saved(),
            SavedField::ApiKey
        );
        assert_eq!(
            provider_spec(Provider::Tokenrouter).key.saved(),
            SavedField::TokenrouterApiKey
        );
        assert_eq!(
            provider_spec(Provider::Google).key.saved(),
            SavedField::GoogleApiKey
        );
        assert_eq!(
            provider_spec(Provider::Cloudflare).key.saved(),
            SavedField::CloudflareApiToken
        );
        assert_eq!(
            provider_spec(Provider::Cloudflare).key.account_saved(),
            Some(SavedField::CloudflareAccountId)
        );
        assert_eq!(
            provider_spec(Provider::OpenCodeGo).key.file(),
            Some("opencode.key")
        );
    }

    /// Only Cloudflare pairs an account-scoped endpoint with a two-part key;
    /// `ClientSet` relies on that pairing.
    #[test]
    fn cloudflare_is_the_only_account_scoped_provider() {
        for spec in REGISTRY {
            let paired = matches!(
                (spec.wire, spec.key),
                (Wire::CloudflareWorkersAi { .. }, KeySpec::Cloudflare { .. })
            );
            assert_eq!(paired, spec.provider == Provider::Cloudflare);
        }
    }

    #[test]
    fn session_id_is_deterministic_per_seed() {
        assert_eq!(opencode_session_id("book-a"), opencode_session_id("book-a"));
    }

    #[test]
    fn session_id_differs_per_seed_and_has_shape() {
        let a = opencode_session_id("book-a");
        let b = opencode_session_id("book-b");
        assert!(is_ses_id(&a), "{a}");
        assert!(is_ses_id(&b), "{b}");
        assert_ne!(a, b);
    }

    #[test]
    fn session_id_handles_empty_seed() {
        assert!(is_ses_id(&opencode_session_id("")));
    }

    #[test]
    fn normalize_endpoint_trims_trailing_slashes() {
        assert_eq!(normalize_endpoint("https://x.ai/v1///"), "https://x.ai/v1");
        assert_eq!(normalize_endpoint("https://x.ai/v1"), "https://x.ai/v1");
    }

    #[test]
    fn lane_label_is_stable_per_index_and_host() {
        assert_eq!(
            lane_label("https://api.openrouter.ai/api/v1", 0),
            "lane-1 (api.openrouter.ai)"
        );
        assert_eq!(
            lane_label("https://api.openrouter.ai/api/v1", 1),
            "lane-2 (api.openrouter.ai)"
        );
        assert_eq!(
            lane_label("no-scheme-host/v1", 0),
            "lane-1 (no-scheme-host)"
        );
    }

    #[test]
    fn session_for_url_only_on_opencode_endpoints() {
        assert_eq!(
            opencode_session_for_url("https://api.openrouter.ai/api/v1"),
            None
        );
        let some = opencode_session_for_url("https://opencode.ai/zen/go/v1");
        assert!(some.as_deref().is_some_and(is_ses_id), "{some:?}");
    }

    #[test]
    fn opencode_go_model_prefix_stripped_only_on_opencode_endpoints() {
        let zen = "https://opencode.ai/zen/go/v1";
        assert_eq!(
            normalize_opencode_go_model(zen, "opencode-go/muse-ember-1.1-free"),
            "muse-ember-1.1-free"
        );
        assert_eq!(
            normalize_opencode_go_model(zen, "muse-spark-1.2-contributor"),
            "muse-spark-1.2-contributor"
        );
        assert_eq!(
            normalize_opencode_go_model(zen, "opencode-go/"),
            "opencode-go/"
        );
        assert_eq!(
            normalize_opencode_go_model(
                "https://openrouter.ai/api/v1",
                "opencode-go/muse-ember-1.1-free"
            ),
            "opencode-go/muse-ember-1.1-free"
        );
    }
}
