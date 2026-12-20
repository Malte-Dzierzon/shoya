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

use crate::agents::VolumePlan;
use crate::agents::pipeline::{ChapterQueue, PipelineCtx, RunControl, run_project_pipeline};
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
        if let Some(hit) = projects
            .iter()
            .find(|p| p.id == want || dir_name(&p.dir) == want || p.title == want)
        {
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
    let Some(project) = ranked.pop().cloned() else {
        anyhow::bail!("no projects in the shelf (run the TUI once to import one)");
    };
    Ok(project)
}

fn dir_name(dir: &Path) -> String {
    dir.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn modified(dir: &Path) -> Option<SystemTime> {
    std::fs::metadata(dir).and_then(|m| m.modified()).ok()
}

/// Explicit chapter/volume selection for `--headless`.
///
/// `--volume <n>` narrows the run to one volume; `--chapter <n>`,
/// `--chapters <csv>` or `--chapters-csv <csv>` pick chapters. An explicit
/// chapter list bypasses the queue-status filter (Pending/NeedsReview/Done
/// all run); a bare `--volume` keeps it. Used by the Web lane, which calls
/// `shoya --headless --project <id> --chapter <ch>` per chapter.
#[derive(Debug, Clone, Default)]
pub struct HeadlessSelection {
    pub volume: Option<u32>,
    pub chapters: Vec<u32>,
}

impl HeadlessSelection {
    /// True when `--volume` and/or `--chapter(s)` narrowed the run.
    pub fn is_selective(&self) -> bool {
        self.volume.is_some() || !self.chapters.is_empty()
    }

    /// Parse `--volume`, `--chapter`, `--chapters`, `--chapters-csv` from the
    /// raw CLI args (both `--flag value` and `--flag=value` forms).
    pub fn from_args(args: &[String]) -> Self {
        let value_of = |name: &str| -> Option<String> {
            let flag = format!("--{name}");
            let prefixed = format!("--{name}=");
            let mut iter = args.iter().peekable();
            while let Some(a) = iter.next() {
                if *a == flag {
                    if let Some(v) = iter.peek() {
                        let v = v.to_string();
                        if !v.starts_with("--") {
                            return Some(v);
                        }
                    }
                    return None;
                }
                if let Some(v) = a.strip_prefix(&prefixed) {
                    return Some(v.to_string());
                }
            }
            None
        };
        let volume = value_of("volume").and_then(|v| v.parse::<u32>().ok());
        let mut chapters = Vec::new();
        if let Some(v) = value_of("chapter") {
            chapters.extend(parse_chapter_list(&v));
        }
        // `--chapters` and `--chapters-csv` are aliases (`3,4,5`).
        for name in ["chapters", "chapters-csv"] {
            if let Some(v) = value_of(name) {
                chapters.extend(parse_chapter_list(&v));
            }
        }
        chapters.sort_unstable();
        chapters.dedup();
        Self { volume, chapters }
    }
}

/// Parse a chapter list like `3,4,5` (whitespace tolerated); non-numeric or
/// zero entries are dropped.
pub fn parse_chapter_list(raw: &str) -> Vec<u32> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse::<u32>().ok())
        .filter(|n| *n > 0)
        .collect()
}

/// The same disk-aware queue rule as the TUI project plan: prose chapters
/// that are not terminal, failed, or incomplete on disk.
fn headless_plan(
    project: &crate::model::Project,
    cfg: &crate::model::AppConfig,
    sel: &HeadlessSelection,
) -> Vec<VolumePlan> {
    project
        .volumes
        .iter()
        // `--volume <n>` narrows the run to that single volume.
        .filter(|v| sel.volume.is_none_or(|want| v.number == want))
        .filter_map(|v| {
            let ws = Workspace::new(project.dir.clone(), v.number);
            // An explicit `--chapter` list runs those prose chapters as-is,
            // regardless of Pending/NeedsReview/Done status.
            let chapters: Vec<u32> = if sel.chapters.is_empty() {
                v.chapters
                    .iter()
                    .filter(|c| {
                        if !matches!(c.kind, ChapterKind::Prose) {
                            return false;
                        }
                        !c.status.is_terminal()
                            || c.status == ChapterStatus::Failed
                            || !crate::app::flows::progress::chapter_complete_on_disk(
                                &ws, c.number, cfg,
                            )
                    })
                    .map(|c| c.number)
                    .collect()
            } else {
                let mut picked: Vec<u32> = v
                    .chapters
                    .iter()
                    .filter(|c| {
                        matches!(c.kind, ChapterKind::Prose) && sel.chapters.contains(&c.number)
                    })
                    .map(|c| c.number)
                    .collect();
                picked.sort_unstable();
                picked
            };
            (!chapters.is_empty()).then(|| VolumePlan {
                vol: v.number,
                label: v.label.clone(),
                chapters,
            })
        })
        .collect()
}

/// Requeue explicitly requested chapters: move each planned
/// `translated/ch_NNN.md` aside to `ch_NNN.md.bak` (same convention as the
/// Web lane's requeue), so the pipeline retranslates from scratch instead of
/// resume-skipping every already-committed chunk. Chapters without translated
/// output (pending/skipped) are untouched.
fn requeue_explicit_chapters(
    project_dir: &std::path::Path,
    plan: &[VolumePlan],
) -> anyhow::Result<()> {
    for entry in plan {
        for &chapter in &entry.chapters {
            let src = project_dir
                .join(format!("Vol_{:02}", entry.vol))
                .join("translated")
                .join(format!("ch_{chapter:03}.md"));
            if !src.is_file() {
                continue;
            }
            let bak = src.with_extension("md.bak");
            std::fs::rename(&src, &bak)
                .map_err(|e| anyhow::anyhow!("cannot requeue ch_{chapter:03}: {e}"))?;
            log_line(&format!(
                "requeued ch_{chapter:03} (previous translation → {})",
                bak.file_name().unwrap_or_default().to_string_lossy()
            ));
        }
    }
    Ok(())
}

#[derive(Default)]
struct RunSummary {
    done: u32,
    failed: u32,
    need_review: u32,
    stopped: bool,
}

/// Drain events into journald-style stdout lines; `on_event` decides what
/// each mode prints (and, for the pipeline, records the final summary).
async fn drain_events<F: FnMut(AppEvent)>(
    mut rx: tokio::sync::mpsc::UnboundedReceiver<AppEvent>,
    mut on_event: F,
) {
    while let Some(ev) = rx.recv().await {
        // The curated debug-bus projection was previously wired only into
        // the TUI (`App::on_app_event`), so headless/web-lane runs left no
        // chapter/presync/chunk/commit records in the bus at all — only raw
        // LLM/tool records. Mirror every event here, before the handler.
        crate::debug::bus::global().record_app_event(&ev);
        on_event(ev);
    }
}

fn pipeline_log_handler(summary: Arc<Mutex<RunSummary>>) -> impl FnMut(AppEvent) {
    move |ev| match ev {
        AppEvent::PipelineFinished {
            chapters_done,
            chapters_failed,
            chapters_need_review,
            stopped,
            ..
        } => {
            *summary.lock().unwrap_or_else(|e| e.into_inner()) = RunSummary {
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
            log_line(&format!(
                "chapter {chapter} chunk {} translating…",
                chunk + 1
            ));
        }
        AppEvent::ChunkCommitted { chapter, chunk, .. } => {
            log_line(&format!("chapter {chapter} chunk {} committed", chunk + 1));
        }
        AppEvent::ChunkNeedsReview {
            chapter,
            chunk,
            reason,
            ..
        } => {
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

/// Import progress as journald-style stdout lines.
fn import_log_handler() -> impl FnMut(AppEvent) {
    |ev| match ev {
        AppEvent::ImportProgress { done, total, label } => {
            log_line(&format!("import {done}/{total} {label}"));
        }
        AppEvent::Log { msg, .. } => log_line(&format!("[info] {msg}")),
        AppEvent::Error { context, msg } => log_line(&format!("[error] {context}: {msg}")),
        _ => {}
    }
}

/// Run a headless mode to its exit code: `0` on success (after `ok` reports
/// the result), `1` on fatal error (after `err` reports it).
async fn exit_code<T>(
    fut: impl Future<Output = anyhow::Result<T>>,
    ok: impl FnOnce(&T),
    err: impl FnOnce(&anyhow::Error),
) -> i32 {
    match fut.await {
        Ok(v) => {
            ok(&v);
            0
        }
        Err(e) => {
            err(&e);
            1
        }
    }
}

pub async fn run_headless(project_filter: Option<String>, sel: HeadlessSelection) -> i32 {
    exit_code(
        run_inner(project_filter, sel),
        |_| {},
        |e| log_line(&format!("fatal: {e:#}")),
    )
    .await
}

async fn run_inner(project_filter: Option<String>, sel: HeadlessSelection) -> anyhow::Result<()> {
    let cfg = crate::config::load();
    let root = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let projects = crate::workspace::scan::scan_projects(&root);
    let project = pick_project(&projects, project_filter.as_deref())?;
    log_line(&format!(
        "project '{}' ({})",
        project.title,
        project.dir.display()
    ));

    let plan = headless_plan(&project, &cfg, &sel);
    if sel.is_selective() {
        // Report requested-but-missing chapters so callers (e.g. the Web
        // lane) fail loudly instead of silently translating nothing.
        let have: Vec<u32> = plan
            .iter()
            .flat_map(|v| v.chapters.iter().copied())
            .collect();
        let missing: Vec<u32> = sel
            .chapters
            .iter()
            .copied()
            .filter(|c| !have.contains(c))
            .collect();
        if !missing.is_empty() {
            let list = missing
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(",");
            anyhow::bail!("no such prose chapter(s) in scope: {list}");
        }
    }
    let total: usize = plan.iter().map(|v| v.chapters.len()).sum();
    if total == 0 {
        if sel.is_selective() {
            anyhow::bail!("selection matched no chapters");
        }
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

    if !sel.chapters.is_empty() {
        // Explicit `--chapter` runs whatever the status: clear committed
        // output first so Done/NeedsReview chapters retranslate from scratch
        // instead of resume-skipping every already-committed chunk.
        requeue_explicit_chapters(&project.dir, &plan)?;
    }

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
    let logger = tokio::spawn(drain_events(rx, pipeline_log_handler(summary.clone())));

    let exit_stopped = run_until_done_or_signalled(ctx, &plan, &ctl).await?;
    logger.await.ok();
    let s = summary.lock().unwrap_or_else(|e| e.into_inner());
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

/// Non-interactive import: `shoya --import <file> [--project <name>]`.
/// Reuses `import_flow::run_import` with Vol.01 defaults; `--project` overrides
/// the project title (default: the file stem). Exit `0` = project created.
/// Non-interactive export: `shoya export --project <dir|name> [--volume <n>] [--bilingual]`.
/// Renders Markdown + EPUB + DOCX under `<project>/exports/`.
/// Exit `0` = done, `1` = fatal error on stderr.
pub async fn run_export_headless(
    project_filter: Option<String>,
    volume: Option<u32>,
    bilingual: bool,
) -> i32 {
    exit_code(
        export_inner(project_filter, volume, bilingual),
        |paths| {
            for p in paths {
                log_line(&format!("exported {}", p.display()));
            }
        },
        |e| eprintln!("shoya: export failed: {e:#}"),
    )
    .await
}

async fn export_inner(
    project_filter: Option<String>,
    volume: Option<u32>,
    bilingual: bool,
) -> anyhow::Result<Vec<PathBuf>> {
    // `--project` takes a direct project directory (the Web lane passes one)
    // or a shelf filter like `--headless` does.
    let project = match project_filter {
        Some(ref want) if Path::new(want).is_dir() => {
            crate::workspace::scan::scan_one_project(Path::new(want))
                .ok_or_else(|| anyhow::anyhow!("not a shoya project: '{want}'"))?
        }
        filter => {
            let root = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            let found = crate::workspace::scan::scan_projects(&root);
            pick_project(&found, filter.as_deref())?
        }
    };
    // Exports use the translated title when available (same as the TUI).
    let title = if project.translated_title.trim().is_empty() {
        project.title.clone()
    } else {
        project.translated_title.clone()
    };
    let volumes: Vec<&crate::model::Volume> = match volume {
        Some(n) => vec![
            project
                .volumes
                .iter()
                .find(|v| v.number == n)
                .ok_or_else(|| anyhow::anyhow!("Vol.{n:02} not found"))?,
        ],
        None => project.volumes.iter().collect(),
    };
    if volumes.iter().all(|v| v.chapters.is_empty()) {
        anyhow::bail!("no chapters to export");
    }
    let (raw_tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let tx = crate::model::EventTx(raw_tx);
    let mut out = Vec::new();
    for vol in volumes {
        if vol.chapters.is_empty() {
            continue;
        }
        let ws = Workspace::new(project.dir.clone(), vol.number);
        let book = crate::export::gather_for_language(
            &ws,
            &title,
            &project.id,
            vol.number,
            vol.label.clone(),
            &vol.chapters,
            project.target_language,
        )
        .await;
        let (mut paths, warnings, _telemetry) = crate::export::export_volume(
            &ws,
            book,
            &crate::export::ExportFormat::ALL,
            &tx,
            crate::export::EpubOptions { bilingual },
        )
        .await?;
        for w in warnings {
            log_line(&format!("Vol.{:02} warning: {w}", vol.number));
        }
        out.append(&mut paths);
    }
    Ok(out)
}

pub async fn run_import_headless(source: PathBuf, title_override: Option<String>) -> i32 {
    exit_code(
        import_inner(source, title_override),
        |slug| log_line(&format!("imported project '{slug}'")),
        |e| eprintln!("shoya: import failed: {e:#}"),
    )
    .await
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

    let (raw_tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let tx = crate::model::EventTx(raw_tx);
    let logger = tokio::spawn(drain_events(rx, import_log_handler()));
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
    )
    .await;
    drop(tx);
    logger.await.ok();
    out
}

#[cfg(unix)]
/// First signal: stop after the current chunk. Second: exit hard.
fn on_signal(stopped: &mut bool, ctl: &RunControl, name: &str) {
    if *stopped {
        log_line("second signal — exiting now");
        std::process::exit(130);
    }
    *stopped = true;
    log_line(&format!("{name} — stopping after the current chunk"));
    ctl.stop();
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
            _ = sigterm.recv() => on_signal(&mut stopped, ctl, "SIGTERM"),
            _ = sigint.recv() => on_signal(&mut stopped, ctl, "SIGINT"),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Chapter, ChapterKind, ChapterStatus, Project, Volume};

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn chapter_list_parses_csv_and_drops_junk() {
        assert_eq!(parse_chapter_list("3,4,5"), vec![3, 4, 5]);
        assert_eq!(parse_chapter_list(" 2 , 4 "), vec![2, 4]);
        assert_eq!(parse_chapter_list("a,0,,7"), vec![7]);
        assert!(parse_chapter_list("").is_empty());
    }

    #[test]
    fn empty_shelf_bails_not_panics() {
        let err = pick_project(&[], None).unwrap_err();
        assert!(err.to_string().contains("no projects in the shelf"));
    }

    #[test]
    fn selection_parses_space_and_equals_forms() {
        let sel = HeadlessSelection::from_args(&args("shoya --headless --volume 2 --chapter 5"));
        assert_eq!(sel.volume, Some(2));
        assert_eq!(sel.chapters, vec![5]);

        let sel = HeadlessSelection::from_args(&args("shoya --volume=2 --chapters=3,4,5"));
        assert_eq!(sel.volume, Some(2));
        assert_eq!(sel.chapters, vec![3, 4, 5]);

        let sel = HeadlessSelection::from_args(&args("shoya --chapters-csv 6,6,7"));
        assert_eq!(sel.volume, None);
        assert_eq!(sel.chapters, vec![6, 7]);

        let sel = HeadlessSelection::from_args(&args("shoya --headless"));
        assert!(!sel.is_selective());
    }

    #[test]
    fn explicit_chapters_move_translated_aside() {
        let base = std::env::temp_dir().join(format!("shoya-req-{}", std::process::id()));
        let tdir = base.join("Vol_01").join("translated");
        std::fs::create_dir_all(&tdir).unwrap();
        std::fs::write(tdir.join("ch_005.md"), "<!-- honya:data x -->\n").unwrap();
        let plan = vec![VolumePlan {
            vol: 1,
            label: None,
            chapters: vec![5, 6],
        }];
        requeue_explicit_chapters(&base, &plan).unwrap();
        assert!(!tdir.join("ch_005.md").exists());
        assert!(tdir.join("ch_005.md.bak").is_file());
        std::fs::remove_dir_all(&base).ok();
    }

    fn chapter(number: u32, kind: ChapterKind, status: ChapterStatus) -> Chapter {
        Chapter {
            number,
            title: format!("ch {number}"),
            kind,
            status,
            source_segments: 0,
            total_chunks: 0,
            committed_chunks: 0,
            skipped_chunks: 0,
            last_run: None,
            usage: Default::default(),
            spine_hrefs: Vec::new(),
        }
    }

    fn project() -> Project {
        // Points at a directory that is never created, so every chapter
        // reads as complete-on-disk (missing raw counts as complete) and
        // the default plan follows the pure status rule.
        let base = std::env::temp_dir().join(format!("shoya-no-such-proj-{}", std::process::id()));
        Project {
            id: "p".to_string(),
            dir: base.clone(),
            title: "P".to_string(),
            translated_title: String::new(),
            target_language: Default::default(),
            source_language: Default::default(),
            domain: crate::model::DomainProfile::Literary,
            created: None,
            touched: None,
            volumes: vec![
                Volume {
                    number: 1,
                    dir: base.join("Vol_01"),
                    label: None,
                    chapters: vec![
                        chapter(1, ChapterKind::Prose, ChapterStatus::Done),
                        chapter(2, ChapterKind::Prose, ChapterStatus::Pending),
                        chapter(3, ChapterKind::ImageOnly, ChapterStatus::Pending),
                    ],
                },
                Volume {
                    number: 2,
                    dir: base.join("Vol_02"),
                    label: None,
                    chapters: vec![
                        chapter(1, ChapterKind::Prose, ChapterStatus::NeedsReview),
                        chapter(2, ChapterKind::Prose, ChapterStatus::Pending),
                    ],
                },
            ],
            models: None,
        }
    }

    #[test]
    fn default_plan_keeps_the_queue_rule() {
        let plan = headless_plan(
            &project(),
            &crate::model::AppConfig::default(),
            &HeadlessSelection::default(),
        );
        // Pending chapters only: Done/NeedsReview are terminal and complete
        // on an empty disk; the image-only chapter never queues.
        let flat: Vec<(u32, u32)> = plan
            .iter()
            .flat_map(|v| v.chapters.iter().map(|&c| (v.vol, c)))
            .collect();
        assert_eq!(flat, vec![(1, 2), (2, 2)]);
    }

    #[test]
    fn explicit_chapters_run_regardless_of_status() {
        let sel = HeadlessSelection {
            volume: None,
            chapters: vec![1],
        };
        let plan = headless_plan(&project(), &crate::model::AppConfig::default(), &sel);
        let flat: Vec<(u32, u32)> = plan
            .iter()
            .flat_map(|v| v.chapters.iter().map(|&c| (v.vol, c)))
            .collect();
        // Ch 1 of both volumes, although Done (vol 1) / NeedsReview (vol 2).
        assert_eq!(flat, vec![(1, 1), (2, 1)]);
    }

    #[test]
    fn volume_narrows_both_default_and_explicit_plans() {
        let cfg = crate::model::AppConfig::default();
        let sel = HeadlessSelection {
            volume: Some(2),
            chapters: Vec::new(),
        };
        let plan = headless_plan(&project(), &cfg, &sel);
        assert_eq!(plan.len(), 1);
        assert_eq!(plan[0].vol, 2);

        let sel = HeadlessSelection {
            volume: Some(2),
            chapters: vec![1],
        };
        let plan = headless_plan(&project(), &cfg, &sel);
        let flat: Vec<(u32, u32)> = plan
            .iter()
            .flat_map(|v| v.chapters.iter().map(|&c| (v.vol, c)))
            .collect();
        assert_eq!(flat, vec![(2, 1)]);
    }
}
