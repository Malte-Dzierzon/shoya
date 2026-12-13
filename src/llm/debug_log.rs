//! Persistent HTTP wire-debug log for LLM transports.
//!
//! Append-only log at `<config dir>/debug.log` (Unix mode `0600`), rotated to
//! `debug.log.1` once it passes 5 MiB. Enabled by default so a failing run
//! already carries its diagnosis; `SHOYA_DEBUG=0` disables it entirely
//! (`HONYA_DEBUG=0` is the deprecated fallback).
//! Under `cargo test` the config dir points at a sandbox, so the suite never
//! touches the real log.

use std::path::{Path, PathBuf};

/// Rotate once the log passes this size (5 MiB).
pub const MAX_BYTES: u64 = 5 * 1024 * 1024;
/// Raw body bytes kept per failure entry.
pub const SNIPPET_BYTES: usize = 2048;

/// False only when `SHOYA_DEBUG=0` (or the deprecated `HONYA_DEBUG=0`) is set.
/// Cached after the first read: the switch is a process-launch decision, and
/// callers format log lines only after this check, so a per-line environment
/// lookup would be pure cost.
pub fn enabled() -> bool {
    static ON: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        crate::config::env_var("HONYA_DEBUG")
            .map(|v| v != "0")
            .unwrap_or(true)
    });
    *ON
}

pub fn log_path() -> PathBuf {
    crate::config::config_dir().join("debug.log")
}

/// `Authorization` value with the secret masked: scheme plus last 4 chars.
pub fn mask_authorization(value: &reqwest::header::HeaderValue) -> String {
    let raw = value.to_str().unwrap_or("<unprintable>");
    let mut parts = raw.splitn(2, ' ');
    let scheme = parts.next().unwrap_or("");
    match parts.next() {
        Some(secret) => {
            let tail: String = secret
                .chars()
                .rev()
                .take(4)
                .collect::<String>()
                .chars()
                .rev()
                .collect();
            format!("{scheme} ••••{tail}")
        }
        None => "••••".to_string(),
    }
}

/// Lossy text of up to [`SNIPPET_BYTES`] raw bytes, noting truncation.
pub fn snippet(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    if bytes.len() > SNIPPET_BYTES {
        let end = text.floor_char_boundary(text.len().min(SNIPPET_BYTES));
        format!("{}…[truncated, {} bytes total]", &text[..end], bytes.len())
    } else {
        text.into_owned()
    }
}

pub fn headers_summary(headers: &reqwest::header::HeaderMap) -> String {
    let mut pairs: Vec<String> = Vec::new();
    for (name, value) in headers.iter() {
        let shown = if name == reqwest::header::AUTHORIZATION {
            mask_authorization(value)
        } else {
            value.to_str().unwrap_or("<unprintable>").to_string()
        };
        pairs.push(format!("{name}: {shown}"));
    }
    pairs.join("; ")
}

fn rotate_if_needed(path: &Path) {
    let Ok(meta) = std::fs::metadata(path) else {
        return;
    };
    if meta.len() <= MAX_BYTES {
        return;
    }
    let backup = path.with_extension("log.1");
    let _ = std::fs::remove_file(&backup);
    let _ = std::fs::rename(path, &backup);
}

fn append_to(path: &Path, line: &str) {
    if let Some(parent) = path.parent()
        && std::fs::create_dir_all(parent).is_err()
    {
        return;
    }
    rotate_if_needed(path);
    let mut opts = std::fs::OpenOptions::new();
    opts.create(true).append(true);
    let Ok(mut file) = opts.open(path) else {
        return;
    };
    use std::io::Write as _;
    let _ = writeln!(file, "{line}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
}

/// Append one line (timestamped here) to the wire-debug log. Best-effort and
/// silent: logging must never break or slow a translation run.
pub fn append(line: &str) {
    if !enabled() {
        return;
    }
    let stamp = chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f");
    append_to(&log_path(), &format!("[{stamp}] {line}"));
}

/// Request head: method, URL, model, message roles and headers with the
/// `Authorization` token masked.
pub fn log_request(
    provider: &str,
    url: &str,
    model: &str,
    roles: &str,
    headers: &reqwest::header::HeaderMap,
) {
    if !enabled() {
        return;
    }
    append(&format!(
        "→ {provider} {url} model={model} roles=[{roles}] headers: {}",
        headers_summary(headers)
    ));
}

/// Response head, logged before any JSON/SSE decoder runs.
pub fn log_head(
    provider: &str,
    url: &str,
    status: reqwest::StatusCode,
    headers: &reqwest::header::HeaderMap,
) {
    if !enabled() {
        return;
    }
    append(&format!(
        "← {provider} {url} status={status} headers: {}",
        headers_summary(headers)
    ));
}

/// Raw bytes received before a body/stream transfer failure. `total` counts
/// every byte received (`partial` is only the still-undrained tail); `cause`
/// is any displayable error, not just reqwest's (stalls have no reqwest error).
pub fn log_body_fault(
    provider: &str,
    url: &str,
    status: reqwest::StatusCode,
    headers: &reqwest::header::HeaderMap,
    partial: &[u8],
    total: usize,
    cause: &dyn std::fmt::Display,
) {
    if !enabled() {
        return;
    }
    append(&format!(
        "✕ {provider} {url} status={status} body failed after {total} bytes: {cause}; headers: {}; raw tail: {}",
        headers_summary(headers),
        snippet(partial)
    ));
}

/// A stream that went silent past the idle watchdog.
pub fn log_stream_stall(
    provider: &str,
    url: &str,
    status: reqwest::StatusCode,
    headers: &reqwest::header::HeaderMap,
    total: usize,
    idle_secs: u64,
) {
    if !enabled() {
        return;
    }
    append(&format!(
        "✕ {provider} {url} status={status} stream stalled: no chunk for {idle_secs}s after {total} bytes; headers: {}",
        headers_summary(headers),
    ));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotation_kicks_in_above_five_mib() {
        let dir = std::env::temp_dir().join(format!("honya-debuglog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("debug.log");
        std::fs::write(&path, vec![b'x'; (MAX_BYTES + 1) as usize]).unwrap();
        rotate_if_needed(&path);
        assert!(path.with_extension("log.1").exists());
        assert!(!path.exists() || std::fs::metadata(&path).unwrap().len() <= MAX_BYTES);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn authorization_is_masked_but_scheme_kept() {
        let v = reqwest::header::HeaderValue::from_str("Bearer sk-secret-abcdef").unwrap();
        let masked = mask_authorization(&v);
        assert!(masked.starts_with("Bearer "), "{masked}");
        assert!(masked.ends_with("cdef"), "{masked}");
        assert!(!masked.contains("secret"), "{masked}");
    }

    #[test]
    fn snippet_truncates_long_bodies() {
        let big = vec![b'a'; SNIPPET_BYTES + 10];
        let s = snippet(&big);
        assert!(s.contains("truncated"), "{s}");
        assert_eq!(snippet(b"ok"), "ok");
    }
}
