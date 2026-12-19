//! Read-only HTTP server behind `shoya web` (web-ui slice 0).
//!
//! The router exposes scan/overview JSON DTOs built on the canonical Rust
//! workspace scan ([`crate::workspace::scan`]), an SSE monitor stream fed by
//! polling the file-backed debug-bus snapshot, and static delivery of the
//! Solid frontend build under `web/dist` with SPA fallback. Handlers never
//! write to disk and never start runs; the CLI binds `127.0.0.1` only.
//! Static assets are served from the filesystem (not embedded) so a plain
//! `cargo build` never depends on a prior frontend build; packaging the
//! dist into the binary is a later packaging decision.

pub mod monitor;
pub mod projects;
pub mod static_files;

#[cfg(test)]
mod tests;

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use axum::{Router, routing::get};

/// Shared state for every web handler. Constructed explicitly by the CLI
/// (and by tests with temp fixtures) — handlers never read the ambient
/// environment themselves.
#[derive(Debug, Clone)]
pub struct WebState {
    /// Shelf root scanned for projects (`PROJECT.md` children).
    pub shelf: PathBuf,
    /// Config dir holding `debug-snapshot.json`. Resolved once at startup
    /// via [`crate::config::config_dir`]; tests point it at a temp dir.
    pub config_dir: PathBuf,
    /// Frontend build output (`web/dist`), or `None` when none was found —
    /// API routes still serve, static requests answer with a build hint.
    pub static_dir: Option<PathBuf>,
}

impl WebState {
    pub fn new(shelf: PathBuf, config_dir: PathBuf, static_dir: Option<PathBuf>) -> Self {
        Self {
            shelf,
            config_dir,
            static_dir,
        }
    }
}

/// Build the full router: API routes first, static/SPA fallback last.
pub fn router(state: WebState) -> Router {
    Router::new()
        .route("/api/projects", get(projects::list_projects))
        .route(
            "/api/projects/{id}/overview",
            get(projects::project_overview),
        )
        .route("/api/monitor", get(monitor::monitor_sse))
        .fallback(static_files::serve_static)
        .with_state(state)
}

/// Bind `addr` (port `0` picks a free port), print the listening line, and
/// serve until Ctrl-C. Binding is the caller's choice — the CLI restricts
/// it to `127.0.0.1`.
pub async fn serve(state: WebState, addr: SocketAddr) -> anyhow::Result<()> {
    let listener = tokio::net::TcpListener::bind(addr).await?;
    let bound = listener.local_addr()?;
    println!("shoya web listening on http://{bound}/");
    axum::serve(listener, router(state))
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    Ok(())
}

async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
}

/// Shelf resolution for `shoya web`: explicit `--shelf`, else `SHOYA_SHELF`
/// (deprecated `HONYA_SHELF` fallback), else the current directory — the
/// same precedence the Streamlit shelf picker uses, over the Rust scan.
pub fn resolve_shelf(explicit: Option<&str>) -> PathBuf {
    if let Some(value) = explicit.map(str::trim).filter(|v| !v.is_empty()) {
        return expand_user(value);
    }
    for var in ["SHOYA_SHELF", "HONYA_SHELF"] {
        if let Some(value) = crate::config::env_var(var).filter(|v| !v.trim().is_empty()) {
            return expand_user(value.trim());
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// Frontend dist resolution: explicit `--dist`, else `$SHOYA_WEB_DIST`,
/// else `web/dist` under the cwd, else `web/dist` next to the executable.
/// Returns `None` when no candidate directory exists.
pub fn resolve_static_dir(explicit: Option<&str>) -> Option<PathBuf> {
    if let Some(value) = explicit.map(str::trim).filter(|v| !v.is_empty()) {
        let dir = expand_user(value);
        return dir.is_dir().then_some(dir);
    }
    if let Some(value) = crate::config::env_var("SHOYA_WEB_DIST").filter(|v| !v.trim().is_empty()) {
        let dir = expand_user(value.trim());
        return dir.is_dir().then_some(dir);
    }
    let mut candidates = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("web").join("dist"));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        candidates.push(dir.join("web").join("dist"));
    }
    candidates.into_iter().find(|dir| dir.is_dir())
}

/// Minimal `~` / `~/…` expansion (mirrors Python `Path.expanduser` for the
/// cases a shelf/dist path realistically takes).
fn expand_user(value: &str) -> PathBuf {
    let path = Path::new(value);
    let Ok(rest) = path.strip_prefix("~") else {
        return path.to_path_buf();
    };
    match std::env::var_os("HOME") {
        Some(home) if !home.is_empty() => PathBuf::from(home).join(rest),
        _ => path.to_path_buf(),
    }
}
