//! Provider base URLs, session header and Zen Go session ids (from `client.rs`; unchanged).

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
