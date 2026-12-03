//! `--headless` server mode: run the shelf queue with no terminal at all.
//!
//! No `enable_raw_mode`, no alternate screen, no Ratatui — just the regular
//! pipeline writing compact timestamped lines to stdout (for `journald`).
//! The most recently modified shelf project runs, or `--project <name>`
//! picks one. SIGTERM/SIGINT request a graceful stop after the current
//! chunk; exit `0` means the queue drained, `1` a fatal error.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use crate::agents::pipeline::{ChapterQueue, PipelineCtx, RunControl, run_project_pipeline};
use crate::agents::VolumePlan;
use crate::lockfile::RunLock;
use crate::model::{AppEvent, ChapterKind, ChapterStatus, LogLevel};
use crate::workspace::Workspace;

fn stamp() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// One status line on stdout; journald adds the rest.
fn log_line(msg: &str) {
    println!("[{}] {msg}", stamp());
}

/// Pick the shelf project to run: `--project <name>` matches id, directory
/// name or title (exact, then case-insensitive substring); without a filter
/// the most recently modified project directory wins.
fn pick_project(
    projects: &[crate::model::Project],
    filter: Option<&str>,
) -> anyhow::Result<crate::model::Project> {
    if projects.is_empty() {
        anyhow::bail!("no projects in the shelf (run the TUI once to import one)");
    }
    if let Some(want) = filter {
        if let Some(hit) = projects.iter().find(|p| {
            p.id == want
                || dir_name(&p.dir) == want
                || p.title == want
        }) {
            return Ok(hit.clone());
        }
        let folded = want.to_lowercase();
        if let Some(hit) = projects.iter().find(|p| {
            p.id.to_lowercase().contains(&folded)
                || dir_name(&p.dir).to_lowercase().contains(&folded)
                || p.title.to_lowercase().contains(&folded)
        }) {
            return Ok(hit.clone());
        }
        anyhow::bail!("no shelf project matches '{want}'");
    }
    // Most recently modified project directory first.
    let mut ranked: Vec<_> = projects.iter().collect();
    ranked.sort_by_key(|p| modified(&p.dir).unwrap_or(SystemTime::UNIX_EPOCH));
    Ok(ranked.pop().cloned().expect("non-empty shelf"))
}

fn dir_name(dir: &Path) -> String {
    dir.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn modified(dir: &Path) -> Option<SystemTime> {
    std::fs::metadata(dir).and_then(|m| m.modified()).ok()
}

/// The same disk-aware queue rule as the TUI project plan: prose chapters
/// that are not terminal, failed, or incomplete on disk.
fn headless_plan(
    project: &crate::model::Project,
    cfg: &crate::model::AppConfig,
) -> Vec<VolumePlan> {
    project
        .volumes
        .iter()
        .filter_map(|v| {
            let ws = Workspace::new(project.dir.clone(), v.number);
            let chapters: Vec<u32> = v
                .chapters
                .iter()
                .filter(|c| {
                    if !matches!(c.kind, ChapterKind::Prose) {
                        return false;
                    }
                    !c.status.is_terminal()
                        || c.status == ChapterStatus::Failed
                        || !crate::app::flows::progress::chapter_complete_on_disk(
                            &ws,
                            c.number,
                            cfg,
                        )
                })
                .map(|c| c.number)
                .collect();
            (!chapters.is_empty()).then(|| VolumePlan {
                vol: v.number,
                label: v.label.clone(),
                chapters,
            })
        })
        .collect()
}

#[derive(Default)]
struct RunSummary {
    done: u32,
    failed: u32,
    need_review: u32,
    stopped: bool,
}

/// Drain pipeline events into journald-style stdout lines; keeps the final
/// `PipelineFinished` for the exit summary.
async fn log_events(
    mut rx: tokio::sync::mpsc::UnboundedReceiver<AppEvent>,
    summary: Arc<Mutex<RunSummary>>,
) {
    while let Some(ev) = rx.recv().await {
        match ev {
            AppEvent::PipelineFinished {
                chapters_done,
                chapters_failed,
                chapters_need_review,
                stopped,
                ..
            } => {
                *summary.lock().expect("summary") = RunSummary {
                    done: chapters_done,
                    failed: chapters_failed,
                    need_review: chapters_need_review,
                    stopped,
                };
                log_line(&format!(
                    "finished: {chapters_done} done, {chapters_failed} failed, {chapters_need_review} need review{}",
                    if stopped { " (stopped)" } else { "" }
                ));
            }
            AppEvent::TranslatorRequested { chapter, chunk, .. } => {
                log_line(&format!("chapter {chapter} chunk {} translating…", chunk + 1));
            }
            AppEvent::ChunkCommitted { chapter, chunk, .. } => {
                log_line(&format!("chapter {chapter} chunk {} committed", chunk + 1));
            }
            AppEvent::ChunkNeedsReview { chapter, chunk, reason, .. } => {
                log_line(&format!(
                    "chapter {chapter} chunk {} needs review: {reason}",
                    chunk + 1
                ));
            }
            AppEvent::Log { level, msg } => {
                let tag = match level {
                    LogLevel::Error => "error",
                    LogLevel::Warn => "warn",
                    _ => "info",
                };
                log_line(&format!("[{tag}] {msg}"));
            }
            AppEvent::Error { context, msg } => {
                log_line(&format!("[error] {context}: {msg}"));
            }
            _ => {}
        }
    }
}

pub async fn run_headless(project_filter: Option<String>) -> i32 {
    match run_inner(project_filter).await {
        Ok(()) => 0,
        Err(e) => {
            log_line(&format!("fatal: {e:#}"));
            1
        }
    }
}

async fn run_inner(project_filter: Option<String>) -> anyhow::Result<()> {
    let cfg = crate::config::load();
    let root = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let projects = crate::workspace::scan::scan_projects(&root);
    let project = pick_project(&projects, project_filter.as_deref())?;
    log_line(&format!(
        "project '{}' ({})",
        project.title,
        project.dir.display()
    ));

    let plan = headless_plan(&project, &cfg);
    let total: usize = plan.iter().map(|v| v.chapters.len()).sum();
    if total == 0 {
        log_line("queue empty — nothing to translate");
        return Ok(());
    }
    log_line(&format!(
        "queue: {total} chapter(s) in {} volume(s)",
        plan.len()
    ));

    // One run per project: refuse when a live TUI/headless run holds it.
    let _lock = RunLock::acquire(&project.dir, "headless").map_err(|e| anyhow::anyhow!("{e}"))?;
    log_line("lock acquired (.honya.lock)");

    let clients = crate::build_clients(&cfg).map_err(|e| anyhow::anyhow!("{e}"))?;
    let models = project.models.clone().unwrap_or_else(|| cfg.models.clone());
    let first_vol = plan.first().map(|v| v.vol).unwrap_or(1);
    let ws = Workspace::new(project.dir.clone(), first_vol);
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let event_tx = crate::model::EventTx(tx);
    let ctl = RunControl::new();
    let queue = ChapterQueue::new(
        plan.iter()
            .flat_map(|v| v.chapters.iter().map(|&c| (v.vol, c)))
            .collect(),
    );
    let ctx = PipelineCtx {
        clients,
        ws,
        models,
        cfg,
        target_language: project.target_language,
        source_language: project.source_language,
        tx: event_tx,
        ctl: ctl.clone(),
        queue,
    };
    let summary = Arc::new(Mutex::new(RunSummary::default()));
    let logger = tokio::spawn(log_events(rx, summary.clone()));

    let exit_stopped = run_until_done_or_signalled(ctx, &plan, &ctl).await?;
    logger.await.ok();
    let s = summary.lock().expect("summary");
    if exit_stopped || s.stopped {
        log_line("stopped — partial progress stays on disk, resume re-queues it");
    } else {
        log_line(&format!(
            "queue drained: {} done, {} failed, {} need review",
            s.done, s.failed, s.need_review
        ));
    }
    Ok(())
}

/// Non-interactive import: `honya --import <file> [--project <name>]`.
/// Reuses `import_flow::run_import` with Vol.01 defaults; `--project` overrides
/// the project title (default: the file stem). Exit `0` = project created.
pub async fn run_import_headless(source: PathBuf, title_override: Option<String>) -> i32 {
    match import_inner(source, title_override).await {
        Ok(slug) => {
            log_line(&format!("imported project '{slug}'"));
            0
        }
        Err(e) => {
            eprintln!("honya: import failed: {e:#}");
            1
        }
    }
}

async fn import_inner(source: PathBuf, title_override: Option<String>) -> anyhow::Result<String> {
    if !source.is_file() {
        anyhow::bail!("import source not found: {}", source.display());
    }
    let title = match title_override {
        Some(t) if !t.trim().is_empty() => t.trim().to_string(),
        _ => source
            .file_stem()
            .map(|s| s.to_string_lossy().trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "project".to_string()),
    };
    let slug = crate::app::flows::progress::slugify(&title);
    let dest = crate::app::flows::progress::working_root().join(&slug);
    if dest.exists() {
        anyhow::bail!("project directory already exists: {}", dest.display());
    }

    let cfg = crate::config::load();
    let models = cfg.models.clone();
    let target_language = cfg.preferred_language;
    let system_one = crate::llm::client::system_one_from_config(&cfg);

    let (raw_tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let tx = crate::model::EventTx(raw_tx);
    let logger = tokio::spawn(log_import_events(rx));
    let out = crate::app::flows::import_flow::run_import(
        source,
        dest,
        title,
        String::new(),
        1,
        models,
        target_language,
        String::new(),
        String::new(),
        false,
        &tx,
        system_one,
    )
    .await;
    drop(tx);
    logger.await.ok();
    out
}

/// Import progress as journald-style stdout lines; completion is the return value.
async fn log_import_events(mut rx: tokio::sync::mpsc::UnboundedReceiver<AppEvent>) {
    while let Some(ev) = rx.recv().await {
        match ev {
            AppEvent::ImportProgress { done, total, label } => {
                log_line(&format!("import {done}/{total} {label}"));
            }
            AppEvent::Log { msg, .. } => log_line(&format!("[info] {msg}")),
            AppEvent::Error { context, msg } => log_line(&format!("[error] {context}: {msg}")),
            _ => {}
        }
    }
}

/// Drive the pipeline, turning the first SIGTERM/SIGINT into a graceful
/// stop (finish the current chunk, then halt). A second signal exits hard.
#[cfg(unix)]
async fn run_until_done_or_signalled(
    ctx: PipelineCtx,
    plan: &[VolumePlan],
    ctl: &RunControl,
) -> anyhow::Result<bool> {
    use tokio::signal::unix::{SignalKind, signal};

    let mut sigterm = signal(SignalKind::terminate())?;
    let mut sigint = signal(SignalKind::interrupt())?;
    let pipeline = run_project_pipeline(ctx, plan.to_vec());
    tokio::pin!(pipeline);
    let mut stopped = false;
    loop {
        tokio::select! {
            res = &mut pipeline => {
                res?;
                return Ok(stopped);
            }
            _ = sigterm.recv() => {
                if stopped {
                    log_line("second signal — exiting now");
                    std::process::exit(130);
                }
                stopped = true;
                log_line("SIGTERM — stopping after the current chunk");
                ctl.stop();
            }
            _ = sigint.recv() => {
                if stopped {
                    log_line("second signal — exiting now");
                    std::process::exit(130);
                }
                stopped = true;
                log_line("SIGINT — stopping after the current chunk");
                ctl.stop();
            }
        }
    }
}

#[cfg(not(unix))]
async fn run_until_done_or_signalled(
    ctx: PipelineCtx,
    plan: &[VolumePlan],
    ctl: &RunControl,
) -> anyhow::Result<bool> {
    let _ = ctl;
    run_project_pipeline(ctx, plan.to_vec()).await?;
    Ok(false)
}
