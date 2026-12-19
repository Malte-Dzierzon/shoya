//! Project monitor DTO (Streamlit `views/monitor.py` parity): run
//! hero state, pipeline flow, current-chapter chunk progress, live
//! preview, combined logs and diagnostics — all derived fresh from
//! disk per request. The debug-bus SSE stream (`monitor.rs`) stays
//! the transport for active calls; this DTO is polled by the view
//! every 2 s only while a run is live (like the Streamlit fragment).

use std::path::Path;

use axum::{
    Json,
    extract::{Path as AxumPath, Query, State},
};
use serde::{Deserialize, Serialize};

use crate::model::{ChapterKind, ChapterStatus};
use crate::web::WebState;
use crate::web::actions::{MessageView, runner_log_path, tail_lines};
use crate::web::guard::{self, ApiErr, RunView};
use crate::web::projects::find_project;

#[derive(Debug, Clone, Serialize)]
pub struct PipelineStage {
    pub role: String,
    pub model: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PipelineView {
    pub stages: Vec<PipelineStage>,
    pub workers: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CurrentView {
    pub chapter: Option<u32>,
    pub title: Option<String>,
    pub chunk_done: u32,
    pub chunk_total: u32,
    /// Translated file path of the active chapter, if any.
    pub path: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct VolumeProgressView {
    pub done: u32,
    pub total: u32,
    pub needs_review: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct PreviewView {
    pub heading: String,
    pub body: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiagnosticsView {
    pub lock_path: String,
    pub runner_log_path: String,
    pub debug_log_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runtime_secs: Option<u64>,
    pub run: RunView,
}

#[derive(Debug, Clone, Serialize)]
pub struct MonitorView {
    pub run: RunView,
    pub volume: Option<u32>,
    pub pipeline: PipelineView,
    /// Session checkpoint JSON (fields as written by the run), if any.
    pub checkpoint: Option<serde_json::Value>,
    pub current: CurrentView,
    pub volume_progress: Option<VolumeProgressView>,
    pub preview: PreviewView,
    /// Combined last-50 lines: debug.log tail + `[runner] …` lines.
    pub logs: Vec<String>,
    pub diagnostics: DiagnosticsView,
}

#[derive(Debug, Deserialize)]
pub struct MonitorQuery {
    pub volume: Option<u32>,
}

/// Strip `<!-- honya:… -->` machine comments (single pass; unterminated
/// comments are kept literal at the tail).
fn strip_honya_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("<!--") {
        let after = &rest[start + 4..];
        let trimmed = after.trim_start();
        if let Some(end) = trimmed
            .find("-->")
            .filter(|_| trimmed.starts_with("honya:"))
        {
            out.push_str(&rest[..start]);
            rest = &trimmed[end + 3..];
            continue;
        }
        out.push_str(&rest[..start + 4]);
        rest = after;
    }
    out.push_str(rest);
    out
}

/// `(heading, body)` of the live preview: comments stripped, newest
/// paragraphs last (last 8 prose paragraphs without a review tag).
fn preview_of(text: &str) -> (String, String) {
    let cleaned = strip_honya_comments(text);
    let paras: Vec<&str> = cleaned
        .split("\n\n")
        .filter(|p| !p.trim().is_empty())
        .collect();
    let heading = paras
        .iter()
        .find(|p| p.trim_start().starts_with('#'))
        .map(|p| p.trim().trim_start_matches('#').trim().to_string())
        .unwrap_or_default();
    let tail: Vec<&str> = paras
        .iter()
        .filter(|p| !p.trim_start().starts_with('#') && !p.contains("[REVIEW NEEDED]"))
        .rev()
        .take(8)
        .copied()
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    (heading, tail.join("\n\n"))
}

/// Newest `translated/ch_*.md` (by mtime) in the volume dir.
fn newest_translated(vol_dir: &Path) -> Option<(u32, std::path::PathBuf)> {
    let dir = vol_dir.join("translated");
    let mut best: Option<(u32, std::path::PathBuf, std::time::SystemTime)> = None;
    for entry in std::fs::read_dir(&dir).ok()?.flatten() {
        let path = entry.path();
        let name = path.file_name()?.to_string_lossy().into_owned();
        let Some(num) = name
            .strip_prefix("ch_")
            .and_then(|rest| rest.strip_suffix(".md"))
            .and_then(|digits| digits.parse::<u32>().ok())
        else {
            continue;
        };
        let mtime = entry
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
        if best.as_ref().is_none_or(|(_, _, mt)| mtime > *mt) {
            best = Some((num, path, mtime));
        }
    }
    best.map(|(n, p, _)| (n, p))
}

/// `GET /api/projects/{id}/monitor?volume=<n>` — full monitor DTO.
pub async fn get_monitor(
    State(state): State<WebState>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<MonitorQuery>,
) -> Result<Json<MonitorView>, ApiErr> {
    let project = find_project(&state, &id)
        .await
        .ok_or_else(|| guard::not_found(format!("project not found: {id}")))?;
    let volume = query
        .volume
        .or_else(|| project.volumes.first().map(|v| v.number));
    let vol = volume.and_then(|n| project.volumes.iter().find(|v| v.number == n));

    let cfg = crate::config::load_at(&state.config_dir);
    let stage_model = |agent: Option<&crate::model::AgentModel>| -> String {
        agent
            .map(|a| a.model.trim().to_string())
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| "—".to_string())
    };
    let repair_model = match &cfg.models.repair {
        Some(agent) if !agent.model.trim().is_empty() => agent.model.trim().to_string(),
        _ => "auto (reviewer)".to_string(),
    };
    let pipeline = PipelineView {
        stages: vec![
            PipelineStage {
                role: "orchestrator".into(),
                model: stage_model(Some(&cfg.models.orchestrator)),
            },
            PipelineStage {
                role: "translator".into(),
                model: stage_model(Some(&cfg.models.translator)),
            },
            PipelineStage {
                role: "reviewer".into(),
                model: stage_model(Some(&cfg.models.reviewer)),
            },
            PipelineStage {
                role: "repair".into(),
                model: repair_model,
            },
        ],
        workers: Some(serde_json::json!(cfg.parallel_workers)),
    };

    let (current, preview) = match (vol, newest_translated_opt(vol)) {
        (Some(volume), Some((number, path))) => {
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            let scan = crate::workspace::translation::scan_chapter_markers(&text);
            let title = volume
                .chapters
                .iter()
                .find(|c| c.number == number)
                .map(|c| c.title.clone());
            let (heading, body) = preview_of(&text);
            (
                CurrentView {
                    chapter: Some(number),
                    title,
                    chunk_done: scan.committed.len() as u32,
                    chunk_total: scan.total.unwrap_or(0),
                    path: Some(path.display().to_string()),
                },
                PreviewView { heading, body },
            )
        }
        _ => (
            CurrentView {
                chapter: None,
                title: None,
                chunk_done: 0,
                chunk_total: 0,
                path: None,
            },
            PreviewView {
                heading: String::new(),
                body: String::new(),
            },
        ),
    };

    let volume_progress = vol.map(|volume| {
        let prose: Vec<_> = volume
            .chapters
            .iter()
            .filter(|c| c.kind == ChapterKind::Prose)
            .collect();
        let done = prose
            .iter()
            .filter(|c| {
                matches!(
                    c.status,
                    ChapterStatus::Done | ChapterStatus::Appended | ChapterStatus::NeedsReview
                )
            })
            .count() as u32;
        let needs_review = prose
            .iter()
            .filter(|c| c.status == ChapterStatus::NeedsReview)
            .count() as u32;
        VolumeProgressView {
            done,
            total: prose.len() as u32,
            needs_review,
        }
    });

    let debug_log = state.config_dir.join("debug.log");
    let runner_log = runner_log_path(&state.config_dir, &project.id);
    let mut logs = tail_lines(&debug_log, 50);
    logs.extend(
        tail_lines(&runner_log, 50)
            .into_iter()
            .map(|l| format!("[runner] {l}")),
    );
    let logs: Vec<String> = logs
        .into_iter()
        .rev()
        .take(50)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();

    let lock_path = project.dir.join(".honya.lock");
    let runtime_secs = std::fs::metadata(&lock_path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|mt| mt.elapsed().ok())
        .map(|d| d.as_secs());
    let run = guard::live_run(&project.dir);
    let checkpoint = crate::workspace::session::load_for(&project.dir)
        .and_then(|cp| serde_json::to_value(&cp).ok());

    Ok(Json(MonitorView {
        run: run.clone(),
        volume,
        pipeline,
        checkpoint,
        current,
        volume_progress,
        preview,
        logs,
        diagnostics: DiagnosticsView {
            lock_path: lock_path.display().to_string(),
            runner_log_path: runner_log.display().to_string(),
            debug_log_path: debug_log.display().to_string(),
            runtime_secs,
            run,
        },
    }))
}

fn newest_translated_opt(vol: Option<&crate::model::Volume>) -> Option<(u32, std::path::PathBuf)> {
    vol.and_then(|v| newest_translated(&v.dir))
}

/// `POST /api/projects/{id}/monitor/clear-log` — truncate the runner
/// log (409 while a run is live; the task's write-guard applies).
pub async fn post_clear_log(
    State(state): State<WebState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<MessageView>, ApiErr> {
    let project = find_project(&state, &id)
        .await
        .ok_or_else(|| guard::not_found(format!("project not found: {id}")))?;
    guard::require_idle(&project.dir)?;
    let path = runner_log_path(&state.config_dir, &project.id);
    std::fs::write(&path, "").map_err(|e| guard::io_error(format!("clear failed: {e}")))?;
    Ok(Json(MessageView {
        ok: true,
        message: "runner log cleared".to_string(),
        pid: None,
        requeued: None,
    }))
}
