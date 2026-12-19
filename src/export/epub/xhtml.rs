//! epub/xhtml — split from epub.rs.
use super::super::book::ExportBook;
use super::super::html::esc;
use super::assets::{cover_name, media_type};
use crate::epub::patch;
use std::path::PathBuf;

/// Deterministic EPUB metadata timestamp.
const MODIFIED: &str = "2024-01-01T00:00:00Z";

/// Which EPUB builder path produced the file.
pub(crate) const CONTAINER: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;

pub(crate) fn chapter_href(n: u32) -> String {
    format!("chap_{n:03}.xhtml")
}

fn xhtml_shell(title: &str, lang: &str, body: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE html>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops" xml:lang="{lang}" lang="{lang}">
<head><meta charset="utf-8"/><title>{title}</title></head>
<body>
{body}</body>
</html>"#,
        lang = patch::escape_xml(lang),
        title = et(title, lang),
        body = body,
    )
}

/// Escape text content with book typography for German targets.
fn et(s: &str, lang: &str) -> String {
    esc(&patch::localize_plain(s, lang))
}

pub(crate) fn chapter_xhtml(title: &str, body_html: &str, lang: &str) -> String {
    let body = format!("<h1>{}</h1>\n{}", et(title, lang), body_html);
    xhtml_shell(title, lang, &body)
}

pub(crate) fn front_xhtml(book: &ExportBook) -> String {
    let lang = book.language.as_str();
    let mut body = format!("<h1>{}</h1>\n", et(&book.display_title(), lang));
    if let Some(label) = book.volume_label.as_ref().filter(|l| !l.trim().is_empty()) {
        body.push_str(&format!(
            "<p><strong>{}</strong></p>\n",
            et(label.trim(), lang)
        ));
    }
    let synopsis = book.translated_synopsis.trim();
    if !synopsis.is_empty() {
        body.push_str(&format!("<h2>{}</h2>\n", et(book.synopsis_heading(), lang)));
        for para in synopsis.split("\n\n") {
            let p = para.trim();
            if !p.is_empty() {
                body.push_str(&format!("<p>{}</p>\n", et(p, lang)));
            }
        }
    }
    xhtml_shell(&book.display_title(), &book.language, &body)
}

pub(crate) fn nav_xhtml(book: &ExportBook) -> String {
    let lang = book.language.as_str();
    let toc_title = book.export_labels().contents;
    let mut items = String::new();
    items.push_str(&format!(
        "      <li><a href=\"front.xhtml\">{}</a></li>\n",
        et(&book.display_title(), lang)
    ));
    for ch in &book.chapters {
        items.push_str(&format!(
            "      <li><a href=\"{}\">{}</a></li>\n",
            chapter_href(ch.number),
            et(&ch.title, lang)
        ));
    }
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE html>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops" xml:lang="{lang}" lang="{lang}">
<head><meta charset="utf-8"/><title>{toc_title}</title></head>
<body>
<nav epub:type="toc" id="toc">
  <h1>{toc_title}</h1>
  <ol>
{items}  </ol>
</nav>
</body>
</html>"#,
        lang = patch::escape_xml(&book.language),
        toc_title = toc_title,
        items = items,
    )
}

pub(crate) fn content_opf(book: &ExportBook, cover: Option<&PathBuf>) -> String {
    let mut manifest = String::from(
        "    <item id=\"nav\" href=\"nav.xhtml\" media-type=\"application/xhtml+xml\" properties=\"nav\"/>\n\
         \x20   <item id=\"front\" href=\"front.xhtml\" media-type=\"application/xhtml+xml\"/>\n",
    );
    let mut spine = String::from("    <itemref idref=\"front\"/>\n");
    for ch in &book.chapters {
        let id = format!("ch{}", ch.number);
        manifest.push_str(&format!(
            "    <item id=\"{id}\" href=\"{}\" media-type=\"application/xhtml+xml\"/>\n",
            chapter_href(ch.number)
        ));
        spine.push_str(&format!("    <itemref idref=\"{id}\"/>\n"));
    }
    for (i, file) in book.images.iter().enumerate() {
        manifest.push_str(&format!(
            "    <item id=\"img{i}\" href=\"images/{file}\" media-type=\"{}\"/>\n",
            media_type(file)
        ));
    }
    let mut cover_meta = String::new();
    if let Some(path) = cover {
        let name = cover_name(path);
        if !book.images.iter().any(|f| f == &name) {
            manifest.push_str(&format!(
                "    <item id=\"cover-image\" href=\"images/{name}\" media-type=\"{}\" properties=\"cover-image\"/>\n",
                media_type(&name)
            ));
            cover_meta = "    <meta name=\"cover\" content=\"cover-image\"/>\n".to_string();
        }
    }
    let identifier = format!("urn:shoya:{}:vol{:02}", book.project_id, book.volume_number);
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="bookid">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:identifier id="bookid">{id}</dc:identifier>
    <dc:title>{title}</dc:title>
    <dc:language>{lang}</dc:language>
    <meta property="dcterms:modified">{modified}</meta>
{cover_meta}  </metadata>
  <manifest>
{manifest}  </manifest>
  <spine>
{spine}  </spine>
</package>"#,
        id = esc(&identifier),
        title = esc(&book.display_title()),
        lang = esc(&book.language),
        modified = MODIFIED,
        manifest = manifest,
        spine = spine,
    )
}

#[cfg(test)]
mod tranche_one_tests {
    use super::*;
    use crate::export::book::ExportChapter;

    fn book() -> ExportBook {
        ExportBook {
            project_title: "Roman".to_string(),
            project_id: "roman".to_string(),
            volume_number: 2,
            volume_label: Some("Band 2".to_string()),
            translated_synopsis: "Erste Zeile.\n\nZweite Zeile.".to_string(),
            language: "de".to_string(),
            chapters: vec![
                ExportChapter {
                    number: 1,
                    title: "Anfang & Ende".to_string(),
                    markdown: String::new(),
                    spine_hrefs: Vec::new(),
                },
                ExportChapter {
                    number: 12,
                    title: "Weiter".to_string(),
                    markdown: String::new(),
                    spine_hrefs: Vec::new(),
                },
            ],
            images_dir: std::path::PathBuf::from("/tmp/img"),
            images: vec!["a.png".to_string()],
            warnings: Vec::new(),
            needs_review_chapters: Vec::new(),
        }
    }

    #[test]
    fn chapter_href_zero_pads() {
        assert_eq!(chapter_href(1), "chap_001.xhtml");
        assert_eq!(chapter_href(12), "chap_012.xhtml");
    }

    #[test]
    fn chapter_xhtml_escapes_and_wraps() {
        let html = chapter_xhtml("Anfang & Ende", "<p>Text</p>", "de");
        assert!(html.contains("<h1>Anfang &amp; Ende</h1>"), "{html}");
        assert!(html.contains("<p>Text</p>"), "{html}");
        assert!(html.contains("xml:lang=\"de\""), "{html}");
    }

    #[test]
    fn front_xhtml_lists_title_label_and_synopsis() {
        let html = front_xhtml(&book());
        assert!(html.contains("Roman — Band 02"), "{html}");
        assert!(html.contains("Band 2"), "{html}");
        assert!(html.contains("Klappentext"), "{html}");
        assert!(!html.contains("Volume"), "{html}");
        assert!(html.contains("Erste Zeile."), "{html}");
    }

    #[test]
    fn nav_xhtml_links_every_chapter() {
        let html = nav_xhtml(&book());
        assert!(html.contains("chap_001.xhtml"), "{html}");
        assert!(html.contains("chap_012.xhtml"), "{html}");
        assert!(html.contains("Anfang &amp; Ende"), "{html}");
    }

    #[test]
    fn content_opf_manifests_nav_front_chapters_images() {
        let opf = content_opf(&book(), None);
        assert!(opf.contains("urn:shoya:roman:vol02"), "{opf}");
        assert!(
            opf.contains("chap_001.xhtml") && opf.contains("chap_012.xhtml"),
            "{opf}"
        );
        assert!(opf.contains("images/a.png"), "{opf}");
        assert!(!opf.contains("cover-image"), "{opf}");
        assert!(opf.contains("2024-01-01T00:00:00Z"), "{opf}");
    }

    #[test]
    fn content_opf_adds_cover_only_when_not_in_images() {
        let opf = content_opf(&book(), Some(&std::path::PathBuf::from("/r/cover.jpg")));
        assert!(opf.contains("cover-image"), "{opf}");
        assert!(opf.contains("image/jpeg"), "{opf}");
        let dup = content_opf(&book(), Some(&std::path::PathBuf::from("/r/a.png")));
        assert!(!dup.contains("cover-image"), "{dup}");
    }

    #[test]
    fn french_book_head_uses_french_profile_labels_and_lang() {
        let mut fr = book();
        fr.language = "fr".to_string();
        let front = front_xhtml(&fr);
        assert!(front.contains("xml:lang=\"fr\""), "{front}");
        assert!(front.contains("Roman — Tome 02"), "{front}");
        assert!(front.contains("Résumé"), "{front}");
        assert!(!front.contains("German"), "{front}");
        assert!(!front.contains("Volume"), "{front}");
        let nav = nav_xhtml(&fr);
        assert!(nav.contains("xml:lang=\"fr\""), "{nav}");
        assert!(nav.contains("<title>Sommaire</title>"), "{nav}");
        let opf = content_opf(&fr, None);
        assert!(opf.contains("<dc:language>fr</dc:language>"), "{opf}");
    }

    #[test]
    fn generic_language_falls_back_to_default_labels_without_crashing() {
        let mut es = book();
        es.language = "es".to_string();
        let front = front_xhtml(&es);
        assert!(front.contains("xml:lang=\"es\""), "{front}");
        assert!(front.contains("Roman — Volume 02"), "{front}");
        assert!(front.contains("Synopsis"), "{front}");
        let nav = nav_xhtml(&es);
        assert!(nav.contains("<title>Contents</title>"), "{nav}");
        assert!(nav.contains("xml:lang=\"es\""), "{nav}");
    }
}
