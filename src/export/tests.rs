//! Export unit tests.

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
    let root = std::env::temp_dir().join(format!("shoya_epub_rt_{}", std::process::id()));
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
        needs_review_chapters: vec![],
    };

    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let ws = crate::workspace::Workspace::new(root.clone(), 1);
    let (paths, warnings, telemetry) = export_volume(
        &ws,
        book,
        &[ExportFormat::Epub],
        &EventTx(tx),
        EpubOptions::default(),
    )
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
        "shoya_export_relink_{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let proj = root.join("proj");
    let vl = proj.join("Vol_01");
    std::fs::create_dir_all(vl.join("raw")).unwrap();
    std::fs::write(
        vl.join("raw/ch_001.md"),
        "# Erstes Kapitel\n\nAlter Rohtext.\n",
    )
    .unwrap();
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
        wf(
            &mut zw,
            "META-INF/container.xml",
            b"<container><rootfiles><rootfile full-path=\"OEBPS/content.opf\"/>\
                </rootfiles></container>",
        );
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
        needs_review_chapters: vec![],
        chapters: vec![ExportChapter {
            number: 1,
            title: "Kapitel \"eins\" -- Anfang".to_string(),
            markdown: "Neuer Text **fett**".to_string(),
            spine_hrefs: Vec::new(),
        }],
    };
    // T5
    let (paths, warnings, telemetry) = export_volume(
        &ws,
        book,
        &[ExportFormat::Epub],
        &EventTx(tx),
        EpubOptions::default(),
    )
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
    assert!(
        names.contains(&"OEBPS/Text/c1.xhtml".to_string()),
        "{names:?}"
    );
    let mut patched = String::new();
    zip.by_name("OEBPS/Text/c1.xhtml")
        .unwrap()
        .read_to_string(&mut patched)
        .unwrap();
    assert!(patched.contains("Neuer Text"), "{patched}");
    assert!(
        patched.contains("<title>Kapitel „eins“ — Anfang</title>"),
        "{patched}"
    );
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
        fallback_reason: None,
        missing_hrefs: vec![],
    }
    .log_line();
    assert!(a.contains("Path A (Original Clone)"), "{a}");
    assert!(a.contains("3 chapter(s)"), "{a}");
    assert!(a.contains("5 asset(s)"), "{a}");
    let b = EpubTelemetry {
        path: EpubPath::FallbackBuilder,
        chapters: 2,
        assets: 1,
        fallback_reason: Some("Path A failed (corrupt); rebuilt via Path B".to_string()),
        missing_hrefs: vec!["OEBPS/Text/gone.xhtml".to_string()],
    }
    .log_line();
    assert!(b.contains("Path B (Fallback Builder)"), "{b}");
    assert!(b.contains("Path A failed"), "{b}");
    assert!(b.contains("gone.xhtml"), "{b}");
    assert!(b.contains("2 chapter(s)"), "{b}");
    assert!(b.contains("1 asset(s)"), "{b}");
}
