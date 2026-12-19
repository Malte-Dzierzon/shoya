//! Run-Lock guard shared by every project-bound writing endpoint.
//!
//! A translation run holds `<project>/.honya.lock` ([`crate::lockfile`]);
//! while one is live, mutating project files from the web UI is refused
//! with 409 — a fresh-read whole-file write could otherwise land on a
//! snapshot the running pipeline is concurrently rewriting (audit F3).
//! Reads stay available. Settings endpoints are not project-bound (no
//! project dir to lock) and are deliberately not gated here.

use std::path::Path;

use axum::{Json, http::StatusCode};
use serde::Serialize;

use crate::lockfile::RunLock;
use crate::web::projects::ErrorBody;

/// `(status, {error})` pair every handler in `src/web/` returns on failure.
pub type ApiErr = (StatusCode, Json<ErrorBody>);

/// Live-run view serialized into project/monitor DTOs (mirrors the
/// Streamlit `run_state` dict: `{"running", "pid", "via"}`).
#[derive(Debug, Clone, Serialize)]
pub struct RunView {
    pub running: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    /// `"lock"` | `"session"` when running, else `null`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub via: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
}

impl RunView {
    pub fn idle() -> Self {
        Self {
            running: false,
            pid: None,
            via: None,
            mode: None,
            started_at: None,
        }
    }
}

/// Current run state for one project directory, read fresh from disk:
/// the canonical lockfile first, then a live-elsewhere session
/// checkpoint (same precedence as Python `run_state`).
pub fn live_run(project_dir: &Path) -> RunView {
    if let Some(info) = RunLock::check_live(project_dir) {
        return RunView {
            running: true,
            pid: Some(info.pid),
            via: Some("lock"),
            mode: Some(info.mode),
            started_at: Some(info.started_at),
        };
    }
    if let Some(cp) = crate::workspace::session::load_for(project_dir)
        && cp.is_live_elsewhere()
    {
        return RunView {
            running: true,
            pid: Some(cp.pid),
            via: Some("session"),
            mode: None,
            started_at: Some(cp.started_at.to_rfc3339()),
        };
    }
    RunView::idle()
}

/// `Err(409)` when a run is live for `project_dir`; the message names the
/// holder so the UI can show it verbatim.
pub fn require_idle(project_dir: &Path) -> Result<(), ApiErr> {
    let run = live_run(project_dir);
    if run.running {
        let pid = run.pid.map_or_else(|| "?".to_string(), |p| p.to_string());
        return Err(conflict(format!(
            "translation run in progress (pid {pid}, via {}) — stop the run before writing",
            run.via.unwrap_or("lock")
        )));
    }
    Ok(())
}

pub fn conflict(message: String) -> ApiErr {
    (StatusCode::CONFLICT, Json(ErrorBody { error: message }))
}

pub fn bad_request(message: String) -> ApiErr {
    (StatusCode::BAD_REQUEST, Json(ErrorBody { error: message }))
}

pub fn not_found(message: String) -> ApiErr {
    (StatusCode::NOT_FOUND, Json(ErrorBody { error: message }))
}

pub fn io_error(message: String) -> ApiErr {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(ErrorBody { error: message }),
    )
}
