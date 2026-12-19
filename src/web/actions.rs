//! Project actions behind the Overview/Project views: bio edit, cover,
//! headless run start/stop, chapter requeue, export, book import.
//!
//! Every handler re-reads the project from a fresh shelf scan and
//! checks the run lock before writing (409 while a run is live, see
//! [`crate::web::guard`]). Spawns go through the `shoya` CLI in
//! `WebState::cli_bin` with the exact argv shapes the Streamlit
//! `runner.py`/`actions.py` used.

use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::{
    Json,
    body::Bytes,
    extract::{Path as AxumPath, Query, State},
    http::StatusCode,
};
use serde::{Deserialize, Serialize};

use crate::model::ChapterStatus;
use crate::web::WebState;
use crate::web::guard::{self, ApiErr};
use crate::web::projects::{find_cover, find_project};

/// Source extensions the Rust importer accepts (`--import <file>`),
/// mirroring Streamlit `IMPORT_EXTS`.
pub const IMPORT_EXTS: &[&str] = &["epub", "pdf", "docx", "html", "txt", "md"];

#[derive(Debug, Clone, Serialize)]
pub struct MessageView {
    pub ok: bool,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requeued: Option<u32>,
}

impl MessageView {
    fn ok(message: impl Into<String>) -> Self {
        Self {
            ok: true,
            message: message.into(),
            pid: None,
            requeued: None,
        }
    }
}

async fn project_or_404(state: &WebState, id: &str) -> Result<crate::model::Project, ApiErr> {
    find_project(state, id)
        .await
        .ok_or_else(|| guard::not_found(format!("project not found: {id}")))
}

/// Resolve a volume by number on a freshly scanned project.
fn volume_of<'a>(
    project: &'a crate::model::Project,
    number: u32,
) -> Result<&'a crate::model::Volume, ApiErr> {
    project
        .volumes
        .iter()
        .find(|v| v.number == number)
        .ok_or_else(|| guard::not_found(format!("volume not found: Vol_{number:02}")))
}

// --------------------------------------------------------------------- bio ---

#[derive(Debug, Deserialize)]
pub struct BioBody {
    pub body: String,
}

/// `PUT /api/projects/{id}/bio` — rewrite the `PROJECT.md` body (the
/// synopsis editor), preserving the trailing `honya:data` block exactly
/// as [`crate::workspace::io::data_block::write_body`] does (the Rust
/// core's own body-preserving write).
pub async fn put_bio(
    State(state): State<WebState>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<BioBody>,
) -> Result<Json<MessageView>, ApiErr> {
    let project = project_or_404(&state, &id).await?;
    guard::require_idle(&project.dir)?;
    crate::workspace::io::data_block::write_body(&project.dir.join("PROJECT.md"), &body.body)
        .map_err(|e| guard::io_error(format!("save failed: {e}")))?;
    Ok(Json(MessageView::ok("bio saved")))
}

// ------------------------------------------------------------------- cover ---

/// `GET /api/projects/{id}/cover` — the first cover image of the project.
pub async fn get_cover(
    State(state): State<WebState>,
    AxumPath(id): AxumPath<String>,
) -> Result<axum::response::Response, ApiErr> {
    let project = project_or_404(&state, &id).await?;
    let cover = find_cover(&project.dir)
        .ok_or_else(|| guard::not_found(format!("no cover for project: {id}")))?;
    let bytes = tokio::fs::read(&cover)
        .await
        .map_err(|e| guard::io_error(format!("read cover failed: {e}")))?;
    Ok(axum::response::Response::builder()
        .status(StatusCode::OK)
        .header(
            axum::http::header::CONTENT_TYPE,
            crate::web::static_files::content_type(&cover),
        )
        .body(axum::body::Body::from(bytes))
        .unwrap_or_else(|_| axum::response::Response::new(axum::body::Body::empty())))
}

// --------------------------------------------------------------------- run ---

#[derive(Debug, Default, Deserialize)]
pub struct RunBody {
    pub volume: Option<u32>,
    pub chapter: Option<u32>,
}

/// Exact detached-run argv (Vertrag A of Streamlit `runner.run_argv`).
pub fn run_argv(
    cli_bin: &Path,
    project_id: &str,
    volume: Option<u32>,
    chapter: Option<u32>,
) -> Vec<String> {
    let mut cmd = vec![
        cli_bin.display().to_string(),
        "--headless".into(),
        "--project".into(),
        project_id.to_string(),
    ];
    if let Some(volume) = volume {
        cmd.push("--volume".into());
        cmd.push(volume.to_string());
    }
    if let Some(chapter) = chapter {
        cmd.push("--chapter".into());
        cmd.push(chapter.to_string());
    }
    cmd
}

/// Runner log path for a project: `<config>/runner-<sanitized id>.log`
/// (same sanitization as Streamlit `runner.start_run`).
pub fn runner_log_path(config_dir: &Path, project_id: &str) -> PathBuf {
    let safe: String = project_id
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let safe = if safe.is_empty() { "project" } else { &safe };
    config_dir.join(format!("runner-{safe}.log"))
}

/// Last `n` lines of a file, read from the end (bounded; mirror of the
/// Streamlit `_log_tail`/`_tail_lines` helpers).
pub fn tail_lines(path: &Path, n: usize) -> Vec<String> {
    let Ok(mut fh) = std::fs::File::open(path) else {
        return Vec::new();
    };
    use std::io::{Read, Seek, SeekFrom};
    let Ok(size) = fh.seek(SeekFrom::End(0)) else {
        return Vec::new();
    };
    let mut data: Vec<u8> = Vec::new();
    let mut remaining = size;
    while (data.iter().filter(|&&b| b == b'\n').count()) <= n && remaining > 0 {
        let step = remaining.min(4096);
        remaining -= step;
        if fh.seek(SeekFrom::Start(remaining)).is_err() {
            break;
        }
        let mut buf = vec![0u8; step as usize];
        if fh.read_exact(&mut buf).is_err() {
            break;
        }
        let mut chunk = buf;
        chunk.extend_from_slice(&data);
        data = chunk;
    }
    let text = String::from_utf8_lossy(&data);
    text.lines()
        .rev()
        .take(n)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .map(str::to_string)
        .collect()
}

/// `POST /api/projects/{id}/run` — launch a detached headless run.
/// Refused (409) while a run is live; a process exiting within 2 s is
/// reported with its exit code + log tail instead of a fake "started"
/// (same fast-exit check as Streamlit `start_run`).
pub async fn post_run(
    State(state): State<WebState>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<RunBody>,
) -> Result<(StatusCode, Json<MessageView>), ApiErr> {
    let project = project_or_404(&state, &id).await?;
    guard::require_idle(&project.dir)?;
    if let Some(volume) = body.volume {
        volume_of(&project, volume)?;
    }
    let argv = run_argv(&state.cli_bin, &project.id, body.volume, body.chapter);
    let command_text = argv.join(" ");
    let log_path = runner_log_path(&state.config_dir, &project.id);
    let shelf = state.shelf_path();
    let cli_bin = state.cli_bin.clone();
    let outcome = tokio::task::spawn_blocking(move || -> std::io::Result<Result<u32, String>> {
        use std::io::Write;
        let mut log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)?;
        writeln!(log, "\n$ {command_text}")?;
        log.flush()?;
        let mut cmd = std::process::Command::new(&cli_bin);
        cmd.args(&argv[1..])
            .current_dir(&shelf)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::from(log.try_clone()?));
        // Detach into a new session so the run outlives this request
        // (Streamlit `start_new_session=True`).
        #[cfg(unix)]
        unsafe {
            use std::os::unix::process::CommandExt;
            cmd.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = cmd.stderr(std::process::Stdio::from(log)).spawn()?;
        let pid = child.id();
        // Fast-exit probe: still running after 2 s = started.
        for _ in 0..20 {
            match child.try_wait()? {
                Some(status) => {
                    let tail = tail_lines(&log_path, 8).join(" / ");
                    let tail = if tail.is_empty() {
                        "(empty log)".to_string()
                    } else {
                        tail
                    };
                    return Ok(Err(match status.code() {
                        Some(0) => format!(
                            "headless exited at once (nothing to do?) — {tail} — log: {}",
                            log_path.display()
                        ),
                        Some(code) => format!(
                            "headless failed fast (exit {code}) — {tail} — log: {}",
                            log_path.display()
                        ),
                        None => format!(
                            "headless killed fast — {tail} — log: {}",
                            log_path.display()
                        ),
                    }));
                }
                None => std::thread::sleep(Duration::from_millis(100)),
            }
        }
        Ok(Ok(pid))
    })
    .await
    .map_err(|e| guard::io_error(format!("run spawn failed: {e}")))?;
    match outcome {
        Ok(Ok(pid)) => Ok((
            StatusCode::ACCEPTED,
            Json(MessageView {
                ok: true,
                message: format!(
                    "headless run started (pid {pid}) — log: {}",
                    runner_log_path(&state.config_dir, &project.id).display()
                ),
                pid: Some(pid),
                requeued: None,
            }),
        )),
        Ok(Err(message)) => Err(guard::conflict(message)),
        Err(e) => Err(guard::io_error(format!("start failed: {e}"))),
    }
}

/// Signal `pid` with SIGTERM (unix) / termination (windows); `Ok` when
/// the signal was delivered.
#[cfg(unix)]
fn signal_stop(pid: u32) -> std::io::Result<()> {
    if pid == 0 || pid > i32::MAX as u32 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "bad pid",
        ));
    }
    let rc = unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(windows)]
fn signal_stop(pid: u32) -> std::io::Result<()> {
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};
    if pid == 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "bad pid",
        ));
    }
    let handle = unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) };
    if handle == 0 {
        return Err(std::io::Error::last_os_error());
    }
    let ok = unsafe { TerminateProcess(handle, 0) };
    unsafe { windows_sys::Win32::Foundation::CloseHandle(handle) };
    if ok != 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(not(any(unix, windows)))]
fn signal_stop(_pid: u32) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "stop unsupported",
    ))
}

/// `POST /api/projects/{id}/stop` — SIGTERM the pid recorded in the
/// live run (lock first, then live session checkpoint).
pub async fn post_stop(
    State(state): State<WebState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<MessageView>, ApiErr> {
    let project = project_or_404(&state, &id).await?;
    let run = guard::live_run(&project.dir);
    let Some(pid) = run.pid else {
        return Err(guard::conflict("no live run for this project".into()));
    };
    signal_stop(pid).map_err(|e| guard::io_error(format!("stop failed: {e}")))?;
    let via = run.via.unwrap_or("lock");
    Ok(Json(MessageView::ok(format!(
        "stop signal sent to pid {pid} (via {via})"
    ))))
}

// ----------------------------------------------------------------- requeue ---

#[derive(Debug, Deserialize)]
pub struct RequeueBody {
    pub volume: u32,
    pub chapter: Option<u32>,
}

/// Rename `translated/ch_NNN.md` aside to `.md.bak` (never delete), so
/// the next run redoes it; mirrors `actions.requeue_chapter`.
fn requeue_one(vol_dir: &Path, number: u32) -> Result<(), String> {
    let src = vol_dir
        .join("translated")
        .join(format!("ch_{number:03}.md"));
    if !src.is_file() {
        return Err(format!(
            "ch_{number:03}.md has no translated output to requeue"
        ));
    }
    let dst = src.with_extension("md.bak");
    std::fs::rename(&src, &dst).map_err(|e| format!("requeue failed: {e}"))
}

/// `POST /api/projects/{id}/requeue` — requeue one chapter ({volume, chapter}).
pub async fn post_requeue(
    State(state): State<WebState>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<RequeueBody>,
) -> Result<Json<MessageView>, ApiErr> {
    let project = project_or_404(&state, &id).await?;
    guard::require_idle(&project.dir)?;
    let Some(chapter) = body.chapter else {
        return Err(guard::bad_request("chapter is required".into()));
    };
    let volume = volume_of(&project, body.volume)?.clone();
    requeue_one(&volume.dir, chapter).map_err(guard::bad_request)?;
    Ok(Json(MessageView {
        ok: true,
        message: format!("ch_{chapter:03}.md requeued (backup at ch_{chapter:03}.md.bak)"),
        pid: None,
        requeued: Some(1),
    }))
}

/// `POST /api/projects/{id}/requeue-needs-review` — requeue every
/// translated NeedsReview chapter of one volume ({volume}).
pub async fn post_requeue_needs_review(
    State(state): State<WebState>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<RunBody>,
) -> Result<Json<MessageView>, ApiErr> {
    let project = project_or_404(&state, &id).await?;
    guard::require_idle(&project.dir)?;
    let Some(volume_no) = body.volume else {
        return Err(guard::bad_request("volume is required".into()));
    };
    let volume = volume_of(&project, volume_no)?.clone();
    let mut done = 0u32;
    for chapter in &volume.chapters {
        if chapter.status == ChapterStatus::NeedsReview
            && requeue_one(&volume.dir, chapter.number).is_ok()
        {
            done += 1;
        }
    }
    Ok(Json(MessageView {
        ok: true,
        message: if done > 0 {
            format!("{done} chapter(s) requeued")
        } else {
            "nothing to requeue (no translated NeedsReview chapters)".to_string()
        },
        pid: None,
        requeued: Some(done),
    }))
}

// ------------------------------------------------------------------ export ---

#[derive(Debug, Deserialize)]
pub struct ExportBody {
    pub volume: Option<u32>,
    #[serde(default = "default_true")]
    pub bilingual: bool,
}

fn default_true() -> bool {
    true
}

/// Run a CLI command to completion with a timeout; returns
/// `(success, combined output tail)`.
pub(crate) async fn run_cli_capture(args: Vec<String>, timeout: Duration) -> (bool, String) {
    let output = tokio::time::timeout(
        timeout,
        tokio::process::Command::new(&args[0])
            .args(&args[1..])
            .stdin(std::process::Stdio::null())
            .output(),
    )
    .await;
    match output {
        Ok(Ok(out)) => {
            let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
            if !out.stderr.is_empty() {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&String::from_utf8_lossy(&out.stderr));
            }
            (out.status.success(), text.trim().to_string())
        }
        Ok(Err(e)) => (false, format!("spawn failed: {e}")),
        Err(_) => (false, format!("timed out after {}", timeout.as_secs())),
    }
}

fn tail_text(text: &str, n: usize) -> String {
    text.lines()
        .rev()
        .take(n)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<Vec<_>>()
        .join(" / ")
}

/// `POST /api/projects/{id}/export` — render Markdown · EPUB · DOCX via
/// the CLI (`export --project <dir> [--volume <n>] [--bilingual]`).
pub async fn post_export(
    State(state): State<WebState>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<ExportBody>,
) -> Result<Json<MessageView>, ApiErr> {
    let project = project_or_404(&state, &id).await?;
    guard::require_idle(&project.dir)?;
    if let Some(volume) = body.volume {
        volume_of(&project, volume)?;
    }
    let mut args = vec![
        state.cli_bin.display().to_string(),
        "export".into(),
        "--project".into(),
        project.dir.display().to_string(),
    ];
    if let Some(volume) = body.volume {
        args.push("--volume".into());
        args.push(volume.to_string());
    }
    if body.bilingual {
        args.push("--bilingual".into());
    }
    let command_text = args.join(" ");
    let (ok, output) = run_cli_capture(args, Duration::from_secs(600)).await;
    if ok {
        Ok(Json(MessageView::ok(
            "Export finished (Markdown · EPUB · DOCX)",
        )))
    } else {
        let tail = tail_text(&output, 5);
        Err((
            StatusCode::BAD_GATEWAY,
            Json(crate::web::projects::ErrorBody {
                error: format!(
                    "export failed: {} — run manually: {command_text}",
                    if tail.is_empty() {
                        "exit 1".to_string()
                    } else {
                        tail
                    }
                ),
            }),
        ))
    }
}

#[derive(Debug, Deserialize)]
pub struct ExportQuery {
    /// `epub` | `md` | `docx`: serve the newest export of that format.
    pub latest: Option<String>,
}

/// Newest file with `ext` under `<project>/exports/`, by mtime.
fn newest_export(project_dir: &Path, ext: &str) -> Option<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(project_dir.join("exports"))
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case(ext))
        })
        .collect();
    files.sort_by_key(|p| {
        std::fs::metadata(p)
            .and_then(|m| m.modified())
            .unwrap_or(std::time::SystemTime::UNIX_EPOCH)
    });
    files.pop()
}

/// `GET /api/projects/{id}/exports/{file}` — direct download of one
/// export file (basename only, must live directly in `exports/`), or
/// `?latest=<ext>` for the newest of a format (EPUB/Markdown/DOCX).
pub async fn get_export_file(
    State(state): State<WebState>,
    AxumPath((id, file)): AxumPath<(String, String)>,
    Query(query): Query<ExportQuery>,
) -> Result<axum::response::Response, ApiErr> {
    let project = project_or_404(&state, &id).await?;
    let path = if let Some(ext) = query.latest.as_deref() {
        if !matches!(ext, "epub" | "md" | "docx") {
            return Err(guard::bad_request(format!("unknown export format: {ext}")));
        }
        newest_export(&project.dir, ext)
            .ok_or_else(|| guard::not_found(format!("no {ext} export yet")))?
    } else {
        if file.contains('/') || file.contains('\\') || file == ".." {
            return Err(guard::bad_request("invalid export file name".into()));
        }
        let candidate = project.dir.join("exports").join(&file);
        if !candidate.is_file() {
            return Err(guard::not_found(format!("export not found: {file}")));
        }
        candidate
    };
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|e| guard::io_error(format!("read export failed: {e}")))?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "export".into());
    Ok(axum::response::Response::builder()
        .status(StatusCode::OK)
        .header(
            axum::http::header::CONTENT_TYPE,
            crate::web::static_files::content_type(&path),
        )
        .header(
            axum::http::header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{name}\""),
        )
        .body(axum::body::Body::from(bytes))
        .unwrap_or_else(|_| axum::response::Response::new(axum::body::Body::empty())))
}

// -------------------------------------------------------------------- bible ---

#[derive(Debug, Serialize)]
pub struct BibleView {
    pub body: String,
}

/// `GET /api/projects/{id}/volumes/{vol}/bible` — `VOLUME_BIBLE.md` body
/// (first 2000 chars, like the Streamlit popover); empty when absent.
pub async fn get_bible(
    State(state): State<WebState>,
    AxumPath((id, vol)): AxumPath<(String, u32)>,
) -> Result<Json<BibleView>, ApiErr> {
    let project = project_or_404(&state, &id).await?;
    let volume = volume_of(&project, vol)?;
    let body = crate::workspace::io::data_block::read_body(&volume.dir.join("VOLUME_BIBLE.md"));
    Ok(Json(BibleView {
        body: body.chars().take(2000).collect(),
    }))
}

// ------------------------------------------------------------------- import ---

/// Validate an import file name: plain basename with an allowed extension.
fn import_name(raw: &str) -> Result<String, ApiErr> {
    let name = Path::new(raw)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext_ok = Path::new(&name)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| IMPORT_EXTS.iter().any(|x| e.eq_ignore_ascii_case(x)));
    if name.is_empty() || name == ".." || !ext_ok {
        return Err(guard::bad_request(format!(
            "invalid import file name: {raw} (allowed: {})",
            IMPORT_EXTS.join(" ")
        )));
    }
    Ok(name)
}

async fn run_import(
    state: &WebState,
    source: &Path,
    project_name: Option<&str>,
) -> Result<MessageView, ApiErr> {
    let mut args = vec![
        state.cli_bin.display().to_string(),
        "--import".into(),
        source.display().to_string(),
    ];
    if let Some(name) = project_name.filter(|n| !n.trim().is_empty()) {
        args.push("--project".into());
        args.push(name.trim().to_string());
    }
    let command_text = args.join(" ");
    let (ok, output) = run_cli_capture(args, Duration::from_secs(900)).await;
    if ok {
        Ok(MessageView::ok(format!(
            "import finished (exit 0): {}",
            source
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| source.display().to_string())
        )))
    } else {
        let tail = tail_text(&output, 5);
        Err(guard::bad_request(format!(
            "import failed: {} — run manually: {command_text}",
            if tail.is_empty() {
                "exit 1".to_string()
            } else {
                tail
            }
        )))
    }
}

#[derive(Debug, Deserialize)]
pub struct ImportUploadQuery {
    pub name: String,
    pub project: Option<String>,
}

/// `POST /api/import/upload?name=<file>&project=<opt>` — save the raw
/// request body into the shelf, then run the importer (exit 0 = project
/// created). Overwrites a same-named shelf file, like the Streamlit
/// uploader path.
pub async fn post_import_upload(
    State(state): State<WebState>,
    Query(query): Query<ImportUploadQuery>,
    body: Bytes,
) -> Result<Json<MessageView>, ApiErr> {
    let name = import_name(&query.name)?;
    if body.is_empty() {
        return Err(guard::bad_request("uploaded file is empty".into()));
    }
    let dest = state.shelf_path().join(&name);
    tokio::fs::write(&dest, &body)
        .await
        .map_err(|e| guard::io_error(format!("could not save upload: {e}")))?;
    Ok(Json(
        run_import(&state, &dest, query.project.as_deref()).await?,
    ))
}

#[derive(Debug, Deserialize)]
pub struct ImportShelfBody {
    pub filename: String,
    pub project: Option<String>,
}

/// `POST /api/import/shelf` — import a loose file already in the shelf
/// (must be a direct child of the shelf root).
pub async fn post_import_shelf(
    State(state): State<WebState>,
    Json(body): Json<ImportShelfBody>,
) -> Result<Json<MessageView>, ApiErr> {
    let name = import_name(&body.filename)?;
    if name != body.filename.trim() {
        return Err(guard::bad_request(
            "filename must be a plain file name".into(),
        ));
    }
    let source = state.shelf_path().join(&name);
    if !source.is_file() {
        return Err(guard::not_found(format!("shelf file not found: {name}")));
    }
    Ok(Json(
        run_import(&state, &source, body.project.as_deref()).await?,
    ))
}

#[derive(Debug, Serialize)]
pub struct LooseFiles {
    pub files: Vec<String>,
}

/// `GET /api/import/loose` — loose source files directly in the shelf.
pub async fn get_import_loose(State(state): State<WebState>) -> Json<LooseFiles> {
    let shelf = state.shelf_path();
    let mut files: Vec<String> = match std::fs::read_dir(&shelf) {
        Ok(entries) => entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.is_file()
                    && p.extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| IMPORT_EXTS.iter().any(|x| e.eq_ignore_ascii_case(x)))
            })
            .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .collect(),
        Err(_) => Vec::new(),
    };
    files.sort();
    Json(LooseFiles { files })
}
