//! Export a volume as merged Markdown, EPUB3, and/or DOCX.
//! `book::gather` reads translated chapters; `export_volume` renders requested
//! formats under `<root>/exports/` and emits progress events.

pub mod blocks;
pub mod book;
pub mod docx;
pub mod epub;
pub mod html;
pub mod markdown;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::model::{AppEvent, EventTx};
use crate::workspace::Workspace;

#[cfg(test)]
pub use book::gather;
pub use book::{ExportBook, gather_for_language};
pub use epub::{EpubOptions, EpubTelemetry};

/// A deliverable output format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Markdown,
    Epub,
    Docx,
}

impl ExportFormat {
    /// All formats in display/selection order (drives the overlay checklist).
    pub const ALL: [ExportFormat; 3] = [
        ExportFormat::Markdown,
        ExportFormat::Epub,
        ExportFormat::Docx,
    ];

    /// Lower-case file extension.
    pub fn ext(self) -> &'static str {
        match self {
            ExportFormat::Markdown => "md",
            ExportFormat::Epub => "epub",
            ExportFormat::Docx => "docx",
        }
    }

    /// Short human label.
    pub fn label(self) -> &'static str {
        match self {
            ExportFormat::Markdown => "Markdown",
            ExportFormat::Epub => "EPUB",
            ExportFormat::Docx => "DOCX",
        }
    }
}

/// The `exports/` directory under a project root.
pub fn exports_dir(root: &Path) -> PathBuf {
    root.join("exports")
}

/// Render `book` to each requested `format` under `<root>/exports/`. Returns the
/// written file paths, the gathered non-fatal warnings, and EPUB telemetry when
/// an EPUB was rendered (which path ran plus chapter/asset counts for the log).
pub async fn export_volume(
    ws: &Workspace,
    book: ExportBook,
    formats: &[ExportFormat],
    tx: &EventTx,
    epub_options: crate::export::epub::EpubOptions,
) -> anyhow::Result<(Vec<PathBuf>, Vec<String>, Option<EpubTelemetry>)> {
    let dir = exports_dir(&ws.root);
    tokio::fs::create_dir_all(&dir).await?;

    let mut warnings = book.warnings.clone();
    // Legacy volumes without `original.epub` would silently fall back to a
    // rebuilt book; adopt the matching shelf EPUB first when EPUB is wanted.
    // `book` was gathered before this, so refresh its spine map from disk —
    // the relink is what makes Path A possible on this very export.
    let mut book = book;
    if formats.contains(&ExportFormat::Epub) {
        let shelf = ws.root.parent().unwrap_or(&ws.root);
        match crate::epub::relink::relink_volume(ws, shelf) {
            Ok(crate::epub::relink::RelinkOutcome::Relinked { source, chapters }) => {
                let name = source
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| source.to_string_lossy().into_owned());
                warnings.push(format!("relinked source EPUB {name} ({chapters} chapters)"));
                let data = crate::workspace::volume::load(ws);
                for ch in &mut book.chapters {
                    if let Some(hrefs) = data.chapter_spine.get(&ch.number.to_string()) {
                        ch.spine_hrefs = hrefs.clone();
                    }
                }
            }
            Ok(crate::epub::relink::RelinkOutcome::Ambiguous { candidates }) => {
                warnings.push(format!(
                    "{} shelf EPUBs match this volume; not relinked, exported from translation",
                    candidates.len()
                ));
            }
            Ok(_) | Err(_) => {}
        }
    }
    let book = Arc::new(book);
    let base = format!("{}_Vol_{:02}", book.project_id, book.volume_number);
    let total = formats.len();
    let outs: Vec<PathBuf> = formats
        .iter()
        .map(|format| dir.join(format!("{base}.{}", format.ext())))
        .collect();

    // Progress is emitted upfront per format instead of per completion:
    // the non-EPUB renders run in parallel below, so there is no serial
    // completion order left to report. Completion stays signalled by the
    // caller's finished event, not by a final progress tick.
    for (i, &format) in formats.iter().enumerate() {
        tx.send(AppEvent::ExportProgress {
            done: i,
            total,
            label: format.label().to_string(),
        });
    }

    // Spawn every non-EPUB render first, then collect the handles in
    // format order — paths, warnings and telemetry assembly below stay
    // in the requested order regardless of completion order. All
    // renderers write via atomic temp+rename, so even a duplicated
    // format in `formats` cannot tear its output file.
    let mut results: Vec<Option<anyhow::Result<Option<EpubTelemetry>>>> =
        (0..total).map(|_| None).collect();
    let mut handles: Vec<Option<tokio::task::JoinHandle<std::io::Result<Option<EpubTelemetry>>>>> =
        (0..total).map(|_| None).collect();
    for (i, &format) in formats.iter().enumerate() {
        if format == ExportFormat::Epub {
            continue;
        }
        let book = Arc::clone(&book);
        let out = outs[i].clone();
        handles[i] = Some(tokio::task::spawn_blocking(move || {
            render(format, &book, &out, epub_options)
        }));
    }
    for (i, handle) in handles.into_iter().enumerate() {
        let Some(handle) = handle else { continue };
        let label = formats[i].label();
        results[i] = Some(
            handle
                .await
                .map_err(|e| anyhow::anyhow!("{label}: {e}"))
                .and_then(|r| r.map_err(|e| anyhow::anyhow!("{label}: {e}"))),
        );
    }

    // EPUB renders last and serially: Path A snapshots the whole source
    // archive plus a patched-copy map (RAM-capped by design), so it never
    // overlaps another render's allocations.
    for (i, &format) in formats.iter().enumerate() {
        if format != ExportFormat::Epub {
            continue;
        }
        let book = Arc::clone(&book);
        let out = outs[i].clone();
        results[i] = Some(
            tokio::task::spawn_blocking(move || render(format, &book, &out, epub_options))
                .await
                .map_err(|e| anyhow::anyhow!("{}: {e}", format.label()))
                .and_then(|r| r.map_err(|e| anyhow::anyhow!("{}: {e}", format.label()))),
        );
    }

    let mut epub_telemetry: Option<EpubTelemetry> = None;
    for (i, &format) in formats.iter().enumerate() {
        let rendered = results[i].take().expect("every format rendered")?;
        if format == ExportFormat::Epub
            && let Some(telemetry) = &rendered
        {
            warnings.extend(telemetry.warnings());
        }
        if format == ExportFormat::Epub {
            epub_telemetry = rendered;
        }
    }

    Ok((outs, warnings, epub_telemetry))
}

/// Dispatch one format to its renderer (sync; runs on a blocking thread).
/// Returns EPUB telemetry for EPUB renders, `None` for other formats.
fn render(
    format: ExportFormat,
    book: &ExportBook,
    out: &Path,
    epub_options: crate::export::epub::EpubOptions,
) -> std::io::Result<Option<EpubTelemetry>> {
    match format {
        ExportFormat::Markdown => markdown::write(book, out).map(|()| None),
        ExportFormat::Epub => epub::write_with_options(book, out, epub_options).map(Some),
        ExportFormat::Docx => docx::write(book, out).map(|()| None),
    }
}

#[cfg(test)]
mod tests;
