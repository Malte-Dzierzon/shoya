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
    let mut paths = Vec::with_capacity(total);
    let mut epub_telemetry: Option<EpubTelemetry> = None;

    for (i, &format) in formats.iter().enumerate() {
        tx.send(AppEvent::ExportProgress {
            done: i,
            total,
            label: format.label().to_string(),
        });

        let out = dir.join(format!("{base}.{}", format.ext()));
        let book = Arc::clone(&book);
        let out_for_task = out.clone();
        let rendered = tokio::task::spawn_blocking(move || render(format, &book, &out_for_task, epub_options))
            .await?
            .map_err(|e| anyhow::anyhow!("{}: {e}", format.label()))?;
        if format == ExportFormat::Epub {
            epub_telemetry = rendered;
        }
        paths.push(out);

        tx.send(AppEvent::ExportProgress {
            done: i + 1,
            total,
            label: format.label().to_string(),
        });
        tokio::task::yield_now().await;
    }

    Ok((paths, warnings, epub_telemetry))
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
mod tests {
    use super::book::{ExportBook, ExportChapter};
    use super::epub::EpubPath;
    use super::*;
    use crate::model::EventTx;
    use std::io::Read as _;

    fn fake_png() -> Vec<u8> {
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        png.extend_from_slice(&[0, 0, 0, 13]);
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&8u32.to_be_bytes());
        png.extend_from_slice(&8u32.to_be_bytes());
        png
    }

    /// Round-trip an exported EPUB through the production importer.
    #[tokio::test]
    async fn epub_export_round_trips_through_importer() {
        let root = std::env::temp_dir().join(format!("honya_epub_rt_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let images = root.join("images");
        std::fs::create_dir_all(&images).unwrap();
        std::fs::write(images.join("p.png"), fake_png()).unwrap();

        let book = ExportBook {
            project_title: "Test Novel".to_string(),
            project_id: "test".to_string(),
            volume_number: 1,
            volume_label: None,
            translated_synopsis: "เรื่องย่อ".to_string(),
            language: "th".to_string(),
            chapters: vec![
                ExportChapter {
                    number: 1,
                    title: "บทที่ ๑".to_string(),
                    markdown: "เนื้อหาบทแรก\n\n![ภาพ](../../images/p.png)".to_string(),
                    spine_hrefs: Vec::new(),
                },
                ExportChapter {
                    number: 2,
                    title: "บทที่ ๒".to_string(),
                    markdown: "เนื้อหาบทสอง".to_string(),
                    spine_hrefs: Vec::new(),
                },
            ],
            images_dir: images.clone(),
            images: vec!["p.png".to_string()],
            warnings: vec![],
        };

        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let ws = crate::workspace::Workspace::new(root.clone(), 1);
        let (paths, warnings, telemetry) =
            export_volume(&ws, book, &[ExportFormat::Epub], &EventTx(tx), EpubOptions::default())
                .await
                .unwrap();
        assert_eq!(paths.len(), 1);
        assert!(warnings.is_empty());
        let tele = telemetry.expect("EPUB render reports telemetry");
        assert_eq!(tele.path, EpubPath::FallbackBuilder);
        assert_eq!(tele.chapters, 2);
        assert_eq!(tele.assets, 1);
        assert!(tele.log_line().contains("Path B (Fallback Builder)"));
        let epub = &paths[0];
        assert!(epub.exists());

        let work = root.join("reimport");
        let imported = crate::epub::import::import_epub(epub, &work).unwrap();
        assert_eq!(imported.spine.len(), 3);
        assert!(
            imported
                .metadata
                .title
                .as_deref()
                .unwrap_or_default()
                .contains("Test Novel")
        );
        assert_eq!(imported.metadata.language.as_deref(), Some("th"));
        assert!(imported.manifest.iter().any(|m| m.href.contains("p.png")));

        let _ = std::fs::remove_dir_all(&root);
    }

    /// Legacy volume + matching shelf EPUB: the relink runs before rendering,
    /// so this very export goes through Path A despite the stale spine map.
    #[tokio::test]
    async fn epub_export_relinks_legacy_volume_before_render() {
        // T1
        use std::io::Write as _;
        fn wf(zw: &mut zip::ZipWriter<std::fs::File>, name: &str, data: &[u8]) {
            zw.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zw.write_all(data).unwrap();
        }
        // T2
        let root = std::env::temp_dir().join(format!(
            "honya_export_relink_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let proj = root.join("proj");
        let vl = proj.join("Vol_01");
        std::fs::create_dir_all(vl.join("raw")).unwrap();
        std::fs::write(vl.join("raw/ch_001.md"), "# Erstes Kapitel\n\nAlter Rohtext.\n").unwrap();
        // T3
        let doc = "<html><head><title>Alter Titel</title></head><body><h1>Erstes Kapitel</h1><p>Alter Rohtext.</p></body></html>";
        let opf = "<package><metadata></metadata><manifest>\
            <item id=\"c1\" href=\"Text/c1.xhtml\" media-type=\"application/xhtml+xml\"/>\
            </manifest><spine><itemref idref=\"c1\"/></spine></package>";
        let epub_path = root.join("book.epub");
        {
            let f = std::fs::File::create(&epub_path).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            wf(&mut zw, "mimetype", b"application/epub+zip");
            wf(&mut zw, "META-INF/container.xml",
                b"<container><rootfiles><rootfile full-path=\"OEBPS/content.opf\"/>\
                </rootfiles></container>");
            wf(&mut zw, "OEBPS/content.opf", opf.as_bytes());
            wf(&mut zw, "OEBPS/Text/c1.xhtml", doc.as_bytes());
            zw.finish().unwrap();
        }
        // T4
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let ws = crate::workspace::Workspace::new(proj.clone(), 1);
        let book = ExportBook {
            project_title: "T".to_string(),
            project_id: "t".to_string(),
            volume_number: 1,
            volume_label: None,
            translated_synopsis: String::new(),
            language: "de".to_string(),
            images_dir: proj.join("images"),
            images: vec![],
            warnings: vec![],
            chapters: vec![ExportChapter {
                number: 1,
                title: "Kapitel \"eins\" -- Anfang".to_string(),
                markdown: "Neuer Text **fett**".to_string(),
                spine_hrefs: Vec::new(),
            }],
        };
        // T5
        let (paths, warnings, telemetry) =
            export_volume(&ws, book, &[ExportFormat::Epub], &EventTx(tx), EpubOptions::default())
                .await
                .unwrap();
        assert_eq!(paths.len(), 1, "one EPUB, warnings: {warnings:?}");
        assert!(
            warnings.iter().any(|w| w.contains("relink")),
            "relink must be reported, got {warnings:?}"
        );
        // T6
        assert!(vl.join("original.epub").is_file(), "source EPUB adopted");
        let data = crate::workspace::volume::load(&ws);
        assert_eq!(
            data.chapter_spine.get("1"),
            Some(&vec!["OEBPS/Text/c1.xhtml".to_string()]),
            "spine map rebuilt"
        );
        let bytes = std::fs::read(&paths[0]).unwrap();
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
        let mut names = Vec::new();
        for i in 0..zip.len() {
            names.push(zip.by_index(i).unwrap().name().to_string());
        }
        assert!(names.contains(&"OEBPS/Text/c1.xhtml".to_string()), "{names:?}");
        let mut patched = String::new();
        zip.by_name("OEBPS/Text/c1.xhtml")
            .unwrap()
            .read_to_string(&mut patched)
            .unwrap();
        assert!(patched.contains("Neuer Text"), "{patched}");
        assert!(patched.contains("<title>Kapitel „eins“ — Anfang</title>"), "{patched}");
        let tele = telemetry.expect("Path A render reports telemetry");
        assert_eq!(tele.path, EpubPath::OriginalClone);
        assert_eq!(tele.chapters, 1);
        let line = tele.log_line();
        assert!(line.contains("Path A (Original Clone)"), "{line}");
        assert!(line.contains("1 chapter(s)"), "{line}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Both telemetry lines name their path plus chapter/asset counts.
    #[test]
    fn epub_telemetry_log_line_names_path_and_counts() {
        let a = EpubTelemetry {
            path: EpubPath::OriginalClone,
            chapters: 3,
            assets: 5,
        }
        .log_line();
        assert!(a.contains("Path A (Original Clone)"), "{a}");
        assert!(a.contains("3 chapter(s)"), "{a}");
        assert!(a.contains("5 asset(s)"), "{a}");
        let b = EpubTelemetry {
            path: EpubPath::FallbackBuilder,
            chapters: 2,
            assets: 1,
        }
        .log_line();
        assert!(b.contains("Path B (Fallback Builder)"), "{b}");
        assert!(b.contains("2 chapter(s)"), "{b}");
        assert!(b.contains("1 asset(s)"), "{b}");
    }
}
