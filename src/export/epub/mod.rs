//! EPUB3 export for translated volumes.
//!
//! Two paths:
//! - Path A (faithful): when `Vol_NN/original.epub` exists, copy every original
//!   archive entry byte-identical (mimetype first + Stored) and replace only the
//!   mapped chapter XHTML files with patched translations, plus OPF language,
//!   per-chapter html lang, and nav/ncx title text. Unmapped chapters keep
//!   their original bytes (partial-export safe).
//! - Path B (clean-room builder): previous hand-built OPF/nav/chapters, used
//!   when no original.epub is present (old projects). Includes cover support
//!   when a cover file exists in the project dir.
mod assets;
mod render;
mod xhtml;
#[allow(unused_imports)] // test-only names also resolve here
pub use self::assets::media_type;
#[allow(unused_imports)] // used only under cfg(test)
use self::render::original_epub_for;
#[allow(unused_imports)] // test-only names also resolve here
pub use self::render::{EpubOptions, EpubPath, EpubTelemetry, write_with_options};
#[allow(unused_imports)] // used only under cfg(test)
use super::book::ExportBook;
#[cfg(test)]
mod tests {
    use super::super::book::ExportChapter;
    use super::*;
    use crate::epub::patch;
    use std::io::Read;
    use std::io::Write;
    use std::path::Path;
    use zip::write::{SimpleFileOptions, ZipWriter};

    #[test]
    fn media_type_by_extension() {
        assert_eq!(media_type("a.png"), "image/png");
        assert_eq!(media_type("a.JPG"), "image/jpeg");
        assert_eq!(media_type("a.jpeg"), "image/jpeg");
        assert_eq!(media_type("a.gif"), "image/gif");
        assert_eq!(media_type("noext"), "image/png");
    }

    #[test]
    fn path_b_falls_back_without_original_epub() {
        let dir = std::env::temp_dir().join(format!(
            "shoya_epub_b_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let images = dir.join("images");
        std::fs::create_dir_all(&images).unwrap();
        // Old projects carry no spine map; even a chapter that claims one must
        // still export through the fallback builder when original.epub is absent.
        let book = ExportBook {
            project_title: "T".to_string(),
            project_id: "t".to_string(),
            volume_number: 1,
            volume_label: None,
            translated_synopsis: String::new(),
            language: "de".to_string(),
            chapters: vec![ExportChapter {
                number: 1,
                title: "Kapitel".to_string(),
                markdown: "Text **fett**".to_string(),
                spine_hrefs: vec!["OEBPS/Text/ch1.xhtml".to_string()],
            }],
            images_dir: images,
            images: vec![],
            warnings: vec![],
            needs_review_chapters: Vec::new(),
        };
        let orig = original_epub_for(&book).expect("path computes");
        assert!(!orig.is_file());
        let out = dir.join("Vol_01").join("out.epub");
        write_with_options(&book, &out, EpubOptions::default()).unwrap();
        assert!(out.is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn path_a_preserves_cover_manifest_property() {
        let opf = r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:language>en</dc:language></metadata><manifest><item id="cover-image" href="Images/cover.png" media-type="image/png" properties="cover-image"/></manifest></package>"#;
        assert!(patch::opf_has_cover_image(opf));
        let next = patch::set_opf_language(opf, "de");
        assert!(patch::opf_has_cover_image(&next));
        assert!(next.contains("<dc:language>de</dc:language>"));
    }

    fn write_zip(path: &Path, files: &[(&str, &[u8])]) {
        let f = std::fs::File::create(path).unwrap();
        let mut zip = ZipWriter::new(f);
        for (name, data) in files {
            zip.start_file(*name, SimpleFileOptions::default()).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
    }

    fn read_zip(path: &Path, name: &str) -> String {
        let f = std::fs::File::open(path).unwrap();
        let mut zip = zip::ZipArchive::new(f).unwrap();
        let mut s = String::new();
        zip.by_name(name).unwrap().read_to_string(&mut s).unwrap();
        s
    }

    #[test]
    fn path_a_syncs_title_per_file_and_keeps_anchors_on_multi_spine() {
        let dir = std::env::temp_dir().join(format!(
            "shoya_epub_a_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let vol = dir.join("Vol_01");
        let images = dir.join("images");
        std::fs::create_dir_all(&vol).unwrap();
        std::fs::create_dir_all(&images).unwrap();
        let opf = r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:language>ja</dc:language></metadata><manifest><item id="nav" href="Text/nav.xhtml" media-type="application/xhtml+xml" properties="nav"/><item id="a1" href="Text/a1.xhtml" media-type="application/xhtml+xml"/><item id="a2" href="Text/a2.xhtml" media-type="application/xhtml+xml"/><item id="b" href="Text/b.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="a1"/><itemref idref="a2"/><itemref idref="b"/></spine></package>"#;
        let chap = |title: &str, body: &str| {
            format!(
                "<html><head><title>{title}</title></head>\
                 <body><h1 id=\"sec1\" class=\"h\">{title}</h1><p>{body}</p><p>anchor</p></body></html>"
            )
        };
        let nav = "<html><body><nav><ol>\
            <li><a href=\"Text/a1.xhtml#sec1\">alt</a></li>\
            <li><a href=\"Text/a2.xhtml\">alt</a></li>\
            <li><a href=\"Text/b.xhtml\">alt</a></li>\
            </ol></nav></body></html>";
        write_zip(
            &vol.join("original.epub"),
            &[
                ("mimetype", b"application/epub+zip"),
                (
                    "META-INF/container.xml",
                    b"<container><rootfiles><rootfile full-path=\"OEBPS/content.opf\"/></rootfiles></container>",
                ),
                ("OEBPS/content.opf", opf.as_bytes()),
                ("OEBPS/Text/nav.xhtml", nav.as_bytes()),
                ("OEBPS/Text/a1.xhtml", chap("alt", "alt").as_bytes()),
                ("OEBPS/Text/a2.xhtml", chap("alt", "alt").as_bytes()),
                ("OEBPS/Text/b.xhtml", chap("alt", "alt").as_bytes()),
            ],
        );
        // Chapter 1 spans two spine files (multi-spine); chapter 2 one file.
        let book = ExportBook {
            project_title: "T".to_string(),
            project_id: "t".to_string(),
            volume_number: 1,
            volume_label: None,
            translated_synopsis: String::new(),
            language: "de".to_string(),
            chapters: vec![
                ExportChapter {
                    number: 1,
                    title: "Start \"Tor\" -- eins".to_string(),
                    markdown: "Sagte \"Hallo\" -- los.".to_string(),
                    spine_hrefs: vec![
                        "OEBPS/Text/a1.xhtml".to_string(),
                        "OEBPS/Text/a2.xhtml".to_string(),
                    ],
                },
                ExportChapter {
                    number: 2,
                    title: "Kapitel Zwei".to_string(),
                    markdown: "Weiter.".to_string(),
                    spine_hrefs: vec!["OEBPS/Text/b.xhtml".to_string()],
                },
            ],
            images_dir: images,
            images: vec![],
            warnings: vec![],
            needs_review_chapters: Vec::new(),
        };
        let out = dir.join("Vol_01").join("out.epub");
        write_with_options(&book, &out, EpubOptions::default()).unwrap();
        for name in ["OEBPS/Text/a1.xhtml", "OEBPS/Text/a2.xhtml"] {
            let xhtml = read_zip(&out, name);
            // Translated title lands in <title> with German typography.
            assert!(
                xhtml.contains("<title>Start „Tor“ — eins</title>"),
                "{name}: {xhtml}"
            );
            // Translated body text, typographically converted.
            assert!(xhtml.contains("Sagte „Hallo“ — los."), "{name}: {xhtml}");
            // Anchors on the original page survive the patch.
            assert!(xhtml.contains("id=\"sec1\""), "{name}: {xhtml}");
            assert!(xhtml.contains("class=\"h\""), "{name}: {xhtml}");
        }
        let b = read_zip(&out, "OEBPS/Text/b.xhtml");
        assert!(b.contains("<title>Kapitel Zwei</title>"), "{b}");
        // Fragment anchor in nav survives; only the link text changes.
        let nav_out = read_zip(&out, "OEBPS/Text/nav.xhtml");
        assert!(nav_out.contains("href=\"Text/a1.xhtml#sec1\""), "{nav_out}");
        assert!(nav_out.contains("Start „Tor“ — eins"), "{nav_out}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn bilingual_book(dir: &std::path::Path, markdown: &str) -> ExportBook {
        ExportBook {
            project_title: "T".to_string(),
            project_id: "t".to_string(),
            volume_number: 1,
            volume_label: None,
            translated_synopsis: String::new(),
            language: "de".to_string(),
            chapters: vec![ExportChapter {
                number: 1,
                title: "Kapitel".to_string(),
                markdown: markdown.to_string(),
                spine_hrefs: vec!["OEBPS/Text/a1.xhtml".to_string()],
            }],
            images_dir: dir.join("images"),
            images: vec![],
            warnings: vec![],
            needs_review_chapters: Vec::new(),
        }
    }

    fn bilingual_original(vol: &std::path::Path) {
        let opf = r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:language>ja</dc:language></metadata><manifest><item id="a1" href="Text/a1.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="a1"/></spine></package>"#;
        let chap = "<html><head><title>alt</title></head><body>\
            <p>彼女は「こんにちは」と言った。</p><p>風が吹いた。</p></body></html>";
        write_zip(
            &vol.join("original.epub"),
            &[
                ("mimetype", b"application/epub+zip"),
                (
                    "META-INF/container.xml",
                    b"<container><rootfiles><rootfile full-path=\"OEBPS/content.opf\"/></rootfiles></container>",
                ),
                ("OEBPS/content.opf", opf.as_bytes()),
                ("OEBPS/Text/a1.xhtml", chap.as_bytes()),
            ],
        );
    }

    #[test]
    fn bilingual_path_a_mirrors_source_after_each_paragraph() {
        let dir = std::env::temp_dir().join(format!(
            "shoya_epub_bi_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let vol = dir.join("Vol_01");
        std::fs::create_dir_all(&vol).unwrap();
        std::fs::create_dir_all(dir.join("images")).unwrap();
        bilingual_original(&vol);
        // „…" in the translation must survive the injection untouched.
        let book = bilingual_book(&dir, "Sie sagte „Hallo…“.\n\nDer Wind wehte.");
        let out = vol.join("out.epub");
        write_with_options(&book, &out, EpubOptions { bilingual: true }).unwrap();
        let xhtml = read_zip(&out, "OEBPS/Text/a1.xhtml");
        assert!(xhtml.contains("Sie sagte „Hallo…“."), "{xhtml}");
        assert!(xhtml.contains("<p class=\"shoya-src\""), "{xhtml}");
        assert!(xhtml.contains("彼女は「こんにちは」と言った。"), "{xhtml}");
        assert!(xhtml.contains("風が吹いた。"), "{xhtml}");
        // One mirror per translated paragraph, in source order.
        assert_eq!(xhtml.matches("shoya-src").count(), 2);
        let first_de = xhtml.find("Sie sagte").unwrap();
        let first_src = xhtml.find("彼女は").unwrap();
        let second_de = xhtml.find("Der Wind").unwrap();
        assert!(first_de < first_src && first_src < second_de);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bilingual_off_by_default_leaves_chapters_untouched() {
        assert!(!EpubOptions::default().bilingual);
        let dir = std::env::temp_dir().join(format!(
            "shoya_epub_bi_off_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let vol = dir.join("Vol_01");
        std::fs::create_dir_all(&vol).unwrap();
        std::fs::create_dir_all(dir.join("images")).unwrap();
        bilingual_original(&vol);
        let book = bilingual_book(&dir, "Sie sagte „Hallo…“.\n\nDer Wind wehte.");
        // Default path (plain `EpubOptions::default()`) injects nothing.
        let out = vol.join("out.epub");
        write_with_options(&book, &out, EpubOptions::default()).unwrap();
        let xhtml = read_zip(&out, "OEBPS/Text/a1.xhtml");
        assert!(!xhtml.contains("shoya-src"), "{xhtml}");
        assert!(xhtml.contains("Sie sagte „Hallo…“."), "{xhtml}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn e1_book(dir: &std::path::Path, hrefs: &[&str]) -> ExportBook {
        ExportBook {
            project_title: "T".to_string(),
            project_id: "t".to_string(),
            volume_number: 1,
            volume_label: None,
            translated_synopsis: String::new(),
            language: "de".to_string(),
            chapters: vec![ExportChapter {
                number: 1,
                title: "Kapitel Eins".to_string(),
                markdown: "Übersetzter Text hier.".to_string(),
                spine_hrefs: hrefs.iter().map(|h| h.to_string()).collect(),
            }],
            images_dir: dir.join("images"),
            images: vec![],
            warnings: vec![],
            needs_review_chapters: Vec::new(),
        }
    }

    fn e1_original(vol: &std::path::Path, archive_name: &str) {
        let opf = r#"<?xml version="1.0"?><package><metadata><dc:language xmlns:dc="http://purl.org/dc/elements/1.1/">ja</dc:language></metadata><manifest><item id="a1" href="Text/ch1.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="a1"/></spine></package>"#;
        let chap = "<html><head><title>alt</title></head><body><p>原文です。</p></body></html>";
        write_zip(
            &vol.join("original.epub"),
            &[
                ("mimetype", b"application/epub+zip"),
                ("META-INF/container.xml", b"<container><rootfiles><rootfile full-path=\"OEBPS/content.opf\"/></rootfiles></container>"),
                ("OEBPS/content.opf", opf.as_bytes()),
                (archive_name, chap.as_bytes()),
            ],
        );
    }

    fn e1_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "shoya_epub_{tag}_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(dir.join("Vol_01")).unwrap();
        std::fs::create_dir_all(dir.join("images")).unwrap();
        dir
    }

    #[test]
    fn path_a_percent_encoded_href_patches_spaced_archive_name() {
        let dir = e1_dir("e1_pct");
        e1_original(&dir.join("Vol_01"), "OEBPS/Text/chapter 1.xhtml");
        let book = e1_book(&dir, &["OEBPS/Text/chapter%201.xhtml"]);
        let out = dir.join("Vol_01/out.epub");
        let tele = write_with_options(&book, &out, EpubOptions::default()).unwrap();
        assert_eq!(tele.path, EpubPath::OriginalClone);
        assert!(tele.missing_hrefs.is_empty(), "{tele:?}");
        assert_eq!(tele.chapters, 1);
        let xhtml = read_zip(&out, "OEBPS/Text/chapter 1.xhtml");
        assert!(xhtml.contains("Übersetzter Text hier."), "{xhtml}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn path_a_missing_href_is_a_hard_error_and_writes_no_book() {
        // W4-3: an unfindable spine href must never ship the ORIGINAL chapter
        // inside a German EPUB, and the failure must not be laundered into a
        // silent Path-B rebuild with Ok. Err names chapter + href; no file.
        let dir = e1_dir("e1_missing_hard");
        e1_original(&dir.join("Vol_01"), "OEBPS/Text/ch1.xhtml");
        let book = e1_book(&dir, &["OEBPS/Text/gone.xhtml"]);
        let out = dir.join("Vol_01/out.epub");
        let err = write_with_options(&book, &out, EpubOptions::default())
            .expect_err("missing href must fail loudly, not ship originals");
        let msg = err.to_string();
        assert!(msg.contains("gone.xhtml"), "href named: {msg}");
        assert!(
            msg.contains("Kapitel Eins") || msg.contains("ch_001") || msg.contains('1'),
            "chapter named: {msg}"
        );
        assert!(!out.exists(), "no false book on disk after hard error");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn needs_review_chapter_is_a_hard_error_for_epub() {
        // W4-3: NeedsReview prose must not enter the EPUB silently (the review
        // banner is stripped on gather). Err names the chapter and points at
        // consistency scan / repair instead of a silent exclusion.
        let dir = e1_dir("e1_needsreview");
        e1_original(&dir.join("Vol_01"), "OEBPS/Text/ch1.xhtml");
        let mut book = e1_book(&dir, &["OEBPS/Text/ch1.xhtml"]);
        book.needs_review_chapters
            .push("ch_001 “Kapitel Eins”".to_string());
        book.warnings
            .push("ch_001 “Kapitel Eins” — still NeedsReview".to_string());
        let out = dir.join("Vol_01/out.epub");
        let err = write_with_options(&book, &out, EpubOptions::default())
            .expect_err("NeedsReview prose must not enter the EPUB silently");
        let msg = err.to_string();
        assert!(msg.contains("NeedsReview"), "reason named: {msg}");
        assert!(msg.contains("ch_001"), "chapter label named: {msg}");
        assert!(
            msg.contains("consistency") && msg.contains("repair"),
            "consistency-scan/repair hint present: {msg}"
        );
        assert!(!out.exists(), "no book with flagged prose on disk");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn epub_export_refuses_needs_review_from_typed_field_not_warning_text() {
        // E1: the gate reads the typed field; an empty/renamed warning text
        // must not silently disable it.
        let dir = e1_dir("e1_typed_gate");
        e1_original(&dir.join("Vol_01"), "OEBPS/Text/ch1.xhtml");
        let mut book = e1_book(&dir, &["OEBPS/Text/ch1.xhtml"]);
        assert!(book.warnings.is_empty());
        book.needs_review_chapters
            .push("ch_001 “Kapitel Eins”".to_string());
        let out = dir.join("Vol_01/out.epub");
        let err = write_with_options(&book, &out, EpubOptions::default())
            .expect_err("typed NeedsReview field must block the EPUB");
        let msg = err.to_string();
        assert!(msg.contains("ch_001"), "chapter label named: {msg}");
        assert!(!out.exists(), "no book with flagged prose on disk");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn needs_review_warning_text_alone_does_not_block_epub() {
        // E1 counter-test: the display warning string alone (no typed field)
        // must not block — only the typed field gates.
        let dir = e1_dir("e1_warning_only");
        e1_original(&dir.join("Vol_01"), "OEBPS/Text/ch1.xhtml");
        let mut book = e1_book(&dir, &["OEBPS/Text/ch1.xhtml"]);
        book.warnings
            .push("ch_001 “Kapitel Eins” — still NeedsReview".to_string());
        assert!(book.needs_review_chapters.is_empty());
        let out = dir.join("Vol_01/out.epub");
        write_with_options(&book, &out, EpubOptions::default())
            .expect("warning text alone must not block the EPUB");
        assert!(out.is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_original_falls_back_to_path_b_with_reason() {
        let dir = e1_dir("e1_corrupt");
        std::fs::write(dir.join("Vol_01/original.epub"), b"not a zip at all").unwrap();
        let book = e1_book(&dir, &["OEBPS/Text/ch1.xhtml"]);
        let out = dir.join("Vol_01/out.epub");
        let tele = write_with_options(&book, &out, EpubOptions::default()).unwrap();
        assert_eq!(tele.path, EpubPath::FallbackBuilder);
        let reason = tele
            .fallback_reason
            .as_ref()
            .expect("fallback reason visible");
        assert!(reason.contains("Path A failed"), "{reason}");
        assert!(tele.warnings().iter().any(|w| w.contains("Path A failed")));
        assert!(out.is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
