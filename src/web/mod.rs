//! HTTP server behind `shoya web` (web-ui slice 1: full Streamlit parity).
//!
//! Read DTOs are built on the canonical Rust workspace scan
//! ([`crate::workspace::scan`]); every writing handler re-reads fresh
//! from disk, goes through the domain stores / atomic writes of the
//! core, and is refused with 409 while a translation run holds the
//! project's `.honya.lock` (see [`guard`]). The SSE monitor stream is
//! fed by polling the file-backed debug-bus snapshot. Frontend assets
//! come from `--dist` on disk when present, else from the dist embedded
//! at build time (`build.rs`); the CLI binds `127.0.0.1` only.

pub mod actions;
pub mod guard;
pub mod lexicon;
pub mod lexicon_body;
pub mod monitor;
pub mod project_monitor;
pub mod projects;
pub mod qa;
pub mod settings;
pub mod static_files;

#[cfg(test)]
mod tests;

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use axum::{
    Json, Router,
    routing::{get, post, put},
};
use serde::Serialize;

use crate::web::projects::ErrorBody;

/// Shared state for every web handler. Constructed explicitly by the CLI
/// (and by tests with temp fixtures) — handlers never read the ambient
/// environment themselves, except where the core itself resolves paths
/// (model-cache dir default, session checkpoints).
#[derive(Debug, Clone)]
pub struct WebState {
    /// Shelf root scanned for projects; mutable at runtime behind the
    /// shelf picker (`POST /api/shelf`), read fresh per request.
    shelf: Arc<RwLock<PathBuf>>,
    /// Config dir holding `config.json`, `debug-snapshot.json`, runner
    /// logs and the session checkpoints' parent. Resolved once at
    /// startup via [`crate::config::config_dir`]; tests point it at a
    /// temp dir.
    pub config_dir: PathBuf,
    /// Frontend build output (`web/dist`), or `None` when none was found
    /// on disk — the embedded dist then serves (unless disabled).
    pub static_dir: Option<PathBuf>,
    /// Binary used for run/import/export/doctor spawns (the running
    /// executable by default; tests substitute a harmless script).
    pub cli_bin: PathBuf,
    /// Model-catalog cache dir (`models-<slug>.json` files).
    pub cache_dir: PathBuf,
    /// Serve the build-time embedded dist when no on-disk dist exists.
    pub embedded_enabled: bool,
}
impl WebState {
    pub fn new(shelf: PathBuf, config_dir: PathBuf, static_dir: Option<PathBuf>) -> Self {
        Self {
            shelf: Arc::new(RwLock::new(shelf)),
            config_dir,
            static_dir,
            cli_bin: std::env::current_exe().unwrap_or_else(|_| PathBuf::from("shoya")),
            cache_dir: crate::llm::models::cache_dir(),
            embedded_enabled: true,
        }
    }

    /// Current shelf root (fresh per call — the picker may have moved it).
    pub fn shelf_path(&self) -> PathBuf {
        self.shelf
            .read()
            .map(|s| s.clone())
            .unwrap_or_else(|p| p.into_inner().clone())
    }

    pub fn set_shelf(&self, shelf: PathBuf) {
        match self.shelf.write() {
            Ok(mut slot) => *slot = shelf,
            Err(poisoned) => *poisoned.into_inner() = shelf,
        }
    }

    /// Builder for tests/smoke: spawns go to `cli_bin` instead of self.
    pub fn with_cli_bin(mut self, cli_bin: PathBuf) -> Self {
        self.cli_bin = cli_bin;
        self
    }

    /// Builder for tests: point the model catalog at a fixture dir.
    pub fn with_cache_dir(mut self, cache_dir: PathBuf) -> Self {
        self.cache_dir = cache_dir;
        self
    }

    /// Builder for tests: never serve the embedded dist (deterministic
    /// "not built" hint without a frontend build).
    pub fn without_embedded(mut self) -> Self {
        self.embedded_enabled = false;
        self
    }
}

/// Build the full router: API routes first, static/SPA fallback last.
pub fn router(state: WebState) -> Router {
    Router::new()
        .route(
            "/api/shelf",
            get(get_shelf).post(post_shelf).put(post_shelf),
        )
        .route("/api/projects", get(projects::list_projects))
        .route(
            "/api/projects/{id}/overview",
            get(projects::project_overview),
        )
        .route("/api/projects/{id}/bio", put(actions::put_bio))
        .route("/api/projects/{id}/cover", get(actions::get_cover))
        .route("/api/projects/{id}/run", post(actions::post_run))
        .route("/api/projects/{id}/stop", post(actions::post_stop))
        .route("/api/projects/{id}/requeue", post(actions::post_requeue))
        .route(
            "/api/projects/{id}/requeue-needs-review",
            post(actions::post_requeue_needs_review),
        )
        .route("/api/projects/{id}/export", post(actions::post_export))
        .route(
            "/api/projects/{id}/exports/{file}",
            get(actions::get_export_file),
        )
        .route(
            "/api/projects/{id}/volumes/{vol}/bible",
            get(actions::get_bible),
        )
        .route(
            "/api/projects/{id}/monitor",
            get(project_monitor::get_monitor),
        )
        .route(
            "/api/projects/{id}/monitor/clear-log",
            post(project_monitor::post_clear_log),
        )
        .route("/api/projects/{id}/lexicon", get(lexicon::get_lexicon))
        .route("/api/projects/{id}/lexicon", put(lexicon::put_lexicon))
        .route(
            "/api/projects/{id}/lexicon/raw",
            put(lexicon::put_lexicon_raw),
        )
        .route("/api/qa", get(qa::list_qa))
        .route(
            "/api/projects/{id}/chapters/{vol}/{ch}/case",
            get(qa::get_case),
        )
        .route(
            "/api/projects/{id}/chapters/{vol}/{ch}/translation",
            put(qa::put_translation),
        )
        .route(
            "/api/projects/{id}/chapters/{vol}/{ch}/approve",
            post(qa::post_approve),
        )
        .route("/api/settings", get(settings::get_settings))
        .route("/api/settings/agents", put(settings::put_agents))
        .route("/api/settings/key", put(settings::put_key))
        .route("/api/settings/key/clear", post(settings::post_clear_key))
        .route(
            "/api/settings/service-tier",
            put(settings::put_service_tier),
        )
        .route("/api/settings/pipeline", put(settings::put_pipeline))
        .route("/api/settings/general", put(settings::put_general))
        .route("/api/settings/catalog", get(settings::get_catalog))
        .route("/api/settings/redacted", get(settings::get_redacted))
        .route("/api/settings/doctor", post(settings::post_doctor))
        .route("/api/import/upload", post(actions::post_import_upload))
        .route("/api/import/shelf", post(actions::post_import_shelf))
        .route("/api/import/loose", get(actions::get_import_loose))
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

#[derive(Debug, Clone, Serialize)]
pub struct ShelfView {
    pub shelf: String,
    pub live_running: usize,
}

/// `GET /api/shelf` — current shelf root + number of live runs (the
/// Streamlit sidebar status line).
async fn get_shelf(axum::extract::State(state): axum::extract::State<WebState>) -> Json<ShelfView> {
    let shelf = state.shelf_path();
    let projects = projects::scan_shelf(shelf.clone()).await;
    let live_running = projects
        .iter()
        .filter(|p| guard::live_run(&p.dir).running)
        .count();
    Json(ShelfView {
        shelf: shelf.display().to_string(),
        live_running,
    })
}

#[derive(Debug, serde::Deserialize)]
pub struct ShelfPatch {
    pub shelf: String,
}

/// `PUT /api/shelf` (POST kept as a compatible alias) — move the shelf
/// root (sidebar Apply). Empty paths are rejected; the directory need
/// not exist (scan degrades to empty).
async fn post_shelf(
    axum::extract::State(state): axum::extract::State<WebState>,
    Json(body): Json<ShelfPatch>,
) -> Result<Json<ShelfView>, guard::ApiErr> {
    let raw = body.shelf.trim();
    if raw.is_empty() {
        return Err(guard::bad_request("shelf path is empty".into()));
    }
    state.set_shelf(expand_user(raw));
    Ok(Json(ShelfView {
        shelf: state.shelf_path().display().to_string(),
        live_running: 0,
    }))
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
/// Returns `None` when no candidate directory exists (the embedded dist
/// then serves).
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
pub(crate) fn expand_user(value: &str) -> PathBuf {
    let path = Path::new(value);
    let Ok(rest) = path.strip_prefix("~") else {
        return path.to_path_buf();
    };
    match std::env::var_os("HOME") {
        Some(home) if !home.is_empty() => PathBuf::from(home).join(rest),
        _ => path.to_path_buf(),
    }
}

/// Error type alias kept for handler signatures in this module's docs.
pub type ApiErrorBody = ErrorBody;
