//! Static delivery of the frontend build with SPA fallback.
//!
//! Resolution is a pure path mapping ([`resolve_static_path`]): percent-
//! decode, reject `..`/backslash/control segments, serve an existing file,
//! else fall back to `index.html` for extensionless SPA routes and 404 for
//! asset-looking misses. Unknown `/api/*` paths answer JSON 404 (the
//! fallback only runs when no API route matched). When no dist directory
//! was found at startup, static requests answer with a build hint while
//! the API keeps working.

use std::path::{Path, PathBuf};

// Build-time embedded frontend dist (`build.rs`): `(relative/path, bytes)`
// for every file under `web/dist` at compile time; empty before the
// first `npm run build`. Served only when no on-disk dist was resolved
// and the state enables it (`--dist` always wins).
include!(concat!(env!("OUT_DIR"), "/web_dist.rs"));

use axum::{
    Json,
    body::Body,
    extract::{OriginalUri, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};

use crate::web::WebState;
use crate::web::projects::ErrorBody;

const NOT_BUILT_HINT: &str =
    "shoya web: frontend not built — run `npm run build` in web/ (or pass --dist <dir>).";

/// MIME type by file extension (the handful a Vite build emits).
pub fn content_type(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "wasm" => "application/wasm",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// Decode `%XX` escapes (ASCII fast path); malformed escapes stay literal.
fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = |b: u8| -> Option<u8> {
                match b {
                    b'0'..=b'9' => Some(b - b'0'),
                    b'a'..=b'f' => Some(b - b'a' + 10),
                    b'A'..=b'F' => Some(b - b'A' + 10),
                    _ => None,
                }
            };
            if let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push(hi * 16 + lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Map a request path to a file under `root`, or `None` for "404".
///
/// - `..`, backslash, or control-character segments reject the whole path
///   (no traversal outside `root`, no SPA fallback either);
/// - an existing file wins;
/// - extensionless routes (SPA client-side routing) fall back to
///   `index.html`;
/// - asset-looking misses (last segment contains `.`) are a hard 404.
pub fn resolve_static_path(root: &Path, uri_path: &str) -> Option<PathBuf> {
    let decoded = percent_decode(uri_path);
    if decoded.chars().any(char::is_control) {
        return None;
    }
    let mut candidate = root.to_path_buf();
    let mut last_segment: Option<&str> = None;
    for segment in decoded.split('/').filter(|s| !s.is_empty()) {
        if segment == ".." || segment.contains('\\') {
            return None;
        }
        candidate.push(segment);
        last_segment = Some(segment);
    }
    if candidate.is_file() {
        return Some(candidate);
    }
    let spa_route = match last_segment {
        None => true,
        Some(segment) => !segment.contains('.'),
    };
    if spa_route {
        let index = root.join("index.html");
        if index.is_file() {
            return Some(index);
        }
    }
    None
}

fn json_not_found(error: String) -> Response {
    (StatusCode::NOT_FOUND, Json(ErrorBody { error })).into_response()
}

fn text_response(status: StatusCode, body: &str) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        body.to_string(),
    )
        .into_response()
}

/// Fallback handler: static files + SPA shell for everything the API
/// routes did not claim.
pub async fn serve_static(
    State(state): State<WebState>,
    OriginalUri(uri): OriginalUri,
) -> Response {
    let path = uri.path();
    if path == "/api" || path.starts_with("/api/") {
        return json_not_found(format!("not found: {path}"));
    }
    if let Some(root) = state.static_dir.as_deref() {
        let Some(file) = resolve_static_path(root, path) else {
            return text_response(StatusCode::NOT_FOUND, "not found");
        };
        return match tokio::fs::read(&file).await {
            Ok(bytes) => Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, content_type(&file))
                .body(Body::from(bytes))
                .unwrap_or_else(|_| {
                    text_response(StatusCode::INTERNAL_SERVER_ERROR, "render error")
                }),
            Err(_) => text_response(StatusCode::NOT_FOUND, "not found"),
        };
    }
    if state.embedded_enabled
        && let Some((rel, bytes)) = resolve_embedded(path)
    {
        return Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, content_type(Path::new(rel)))
            .body(Body::from(bytes))
            .unwrap_or_else(|_| text_response(StatusCode::INTERNAL_SERVER_ERROR, "render error"));
    }
    if EMBEDDED_DIST.is_empty() || !state.embedded_enabled {
        return text_response(StatusCode::NOT_FOUND, NOT_BUILT_HINT);
    }
    text_response(StatusCode::NOT_FOUND, "not found")
}

/// Embedded counterpart of [`resolve_static_path`]: same traversal rules,
/// exact-file hit wins, extensionless routes fall back to `index.html`.
pub fn resolve_embedded(uri_path: &str) -> Option<(&'static str, &'static [u8])> {
    let decoded = percent_decode(uri_path);
    if decoded.chars().any(char::is_control) {
        return None;
    }
    let mut segments: Vec<&str> = Vec::new();
    for segment in decoded.split('/').filter(|s| !s.is_empty()) {
        if segment == ".." || segment.contains('\\') {
            return None;
        }
        segments.push(segment);
    }
    let rel = segments.join("/");
    if let Some(hit) = EMBEDDED_DIST.iter().find(|(p, _)| *p == rel) {
        return Some(*hit);
    }
    let spa_route = match segments.last() {
        None => true,
        Some(segment) => !segment.contains('.'),
    };
    if spa_route {
        return EMBEDDED_DIST
            .iter()
            .find(|(p, _)| *p == "index.html")
            .copied();
    }
    None
}
