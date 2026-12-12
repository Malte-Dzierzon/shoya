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
        opencode_session_id(&format!("honya-fallback-{}-{nanos}", std::process::id()))
    })
}

/// Normalize an endpoint for scheduler keys: trailing slashes never create a
/// second gate for the same provider. Applied at client construction so every
/// `scheduler_key` for one endpoint is byte-identical.
pub fn normalize_endpoint(base_url: &str) -> String {
    base_url.trim_end_matches('/').to_string()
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
