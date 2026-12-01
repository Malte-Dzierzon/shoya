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

use std::collections::{BTreeMap, HashSet};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use zip::CompressionMethod;
use zip::write::{SimpleFileOptions, ZipWriter};

use super::blocks::parse_blocks;
use super::book::ExportBook;
use super::html::{blocks_to_xhtml, esc, esc_attr};
use crate::epub::patch;

/// Deterministic EPUB metadata timestamp.
const MODIFIED: &str = "2024-01-01T00:00:00Z";

/// Write the EPUB to `out_path`.
pub fn write(book: &ExportBook, out_path: &Path) -> io::Result<()> {
    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if let Some(original) = original_epub_for(book)
        && original.is_file()
        && let Ok(()) = write_path_a(book, &original, out_path)
    {
        return Ok(());
    }
    write_path_b(book, out_path)
}

/// `Vol_NN/original.epub` derived from the export book (images_dir = root/images).
fn original_epub_for(book: &ExportBook) -> Option<PathBuf> {
    let root = book.images_dir.parent()?;
    Some(
        root.join(format!("Vol_{:02}", book.volume_number))
            .join("original.epub"),
    )
}

// ---------------------------------------------------------------------------
// Path A: faithful original copy with patched chapters.
// ---------------------------------------------------------------------------

fn write_path_a(book: &ExportBook, original: &Path, out_path: &Path) -> io::Result<()> {
    let bytes = std::fs::read(original)?;
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes))
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;

    // Snapshot every entry (order-preserving) so we can rewrite deterministically.
    let mut entries: Vec<(String, CompressionMethod, Vec<u8>)> = Vec::new();
    for i in 0..archive.len() {
        let mut file = archive
            .by_index(i)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let name = file.name().to_string();
        let method = file.compression();
        let mut data = Vec::new();
        file.read_to_end(&mut data)?;
        entries.push((name, method, data));
    }
    drop(archive);

    let container_xml = entries
        .iter()
        .find(|(n, _, _)| n == "META-INF/container.xml")
        .map(|(_, _, d)| String::from_utf8_lossy(d).into_owned())
        .unwrap_or_default();
    let opf_path = patch::container_opf_path(&container_xml).unwrap_or_default();
    let opf_idx = entries.iter().position(|(n, _, _)| *n == opf_path);

    // chapter href -> (translated title, markdown blocks)
    let mut bodies: BTreeMap<String, (String, Vec<String>)> = BTreeMap::new();
    for ch in &book.chapters {
        let cleaned = patch::strip_review_markers(&ch.markdown);
        let blocks = patch::split_markdown_blocks(&cleaned);
        for href in &ch.spine_hrefs {
            bodies.insert(href.clone(), (ch.title.clone(), blocks.clone()));
        }
    }
    // nav href -> translated title (first spine href wins per chapter)
    let mut titles: BTreeMap<String, String> = BTreeMap::new();
    for ch in &book.chapters {
        for href in &ch.spine_hrefs {
            titles.entry(href.clone()).or_insert_with(|| ch.title.clone());
        }
    }

    let opf_xml = opf_idx
        .and_then(|i| String::from_utf8(entries[i].2.clone()).ok())
        .unwrap_or_default();
    let manifest = patch::opf_manifest_items(&opf_xml);
    let nav_href = manifest
        .iter()
        .find(|m| m.properties.split_whitespace().any(|p| p == "nav"))
        .map(|m| m.href.clone());
    let ncx_href = manifest
        .iter()
        .find(|m| {
            m.media_type == "application/x-dtbncx+xml" || m.href.ends_with(".ncx")
        })
        .map(|m| m.href.clone());
    let opf_dir = opf_path
        .rsplit_once('/')
        .map(|(d, _)| d.to_string())
        .unwrap_or_default();
    let resolve = |href: &str| {
        if opf_dir.is_empty() {
            href.to_string()
        } else {
            format!("{opf_dir}/{href}")
        }
    };

    // Patched replacements: archive name -> new bytes.
    let mut patched: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for (href, (title, blocks)) in &bodies {
        if let Some(entry) = entries.iter().find(|(n, _, _)| n == href)
            && let Ok(text) = std::str::from_utf8(&entry.2) {
                let _ = title;
                let next = patch::patch_xhtml(text, blocks, &book.language);
                patched.insert(href.clone(), next.into_bytes());
            }
    }
    // OPF: language only; manifest untouched so cover-image survives.
    if let Some(i) = opf_idx {
        let next = patch::set_opf_language(
            &String::from_utf8_lossy(&entries[i].2),
            &book.language,
        );
        debug_assert!(
            patch::opf_has_cover_image(&next) == patch::opf_has_cover_image(&opf_xml)
                || !patch::opf_has_cover_image(&opf_xml),
            "cover-image manifest property must survive export"
        );
        patched.insert(entries[i].0.clone(), next.into_bytes());
    }
    if let Some(href) = nav_href.as_ref() {
        let name = resolve(href);
        if let Some(entry) = entries.iter().find(|(n, _, _)| *n == name)
            && let Ok(text) = std::str::from_utf8(&entry.2) {
                patched.insert(name, patch::update_nav_xhtml(text, &titles).into_bytes());
            }
    }
    if let Some(href) = ncx_href.as_ref() {
        let name = resolve(href);
        if let Some(entry) = entries.iter().find(|(n, _, _)| *n == name)
            && let Ok(text) = std::str::from_utf8(&entry.2) {
                patched.insert(name, patch::update_ncx(text, &titles).into_bytes());
            }
    }

    // Emit: mimetype first + Stored, then everything else in original order.
    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let file = std::fs::File::create(out_path)?;
    let mut zip = ZipWriter::new(file);
    let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    let mut ordered: Vec<usize> = (0..entries.len()).collect();
    ordered.sort_by_key(|&i| (entries[i].0 != "mimetype", i));
    for i in ordered {
        let (name, method, data) = &entries[i];
        let bytes: &[u8] = patched
            .get(name)
            .map(Vec::as_slice)
            .unwrap_or(data.as_slice());
        let use_method = if name == "mimetype" {
            CompressionMethod::Stored
        } else if patched.contains_key(name) {
            CompressionMethod::Deflated
        } else {
            *method
        };
        let opts = SimpleFileOptions::default().compression_method(use_method);
        zip.start_file(name, opts)?;
        zip.write_all(bytes)?;
        let _ = stored;
    }
    zip.finish()?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Path B: clean-room builder (no original.epub) + cover support.
// ---------------------------------------------------------------------------

fn write_path_b(book: &ExportBook, out_path: &Path) -> io::Result<()> {
    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let file = std::fs::File::create(out_path)?;
    let mut zip = ZipWriter::new(file);

    // mimetype MUST be the first entry and stored uncompressed (OCF spec).
    let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    zip.start_file("mimetype", stored)?;
    zip.write_all(b"application/epub+zip")?;

    let deflated = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    let add = |zip: &mut ZipWriter<std::fs::File>, name: &str, bytes: &[u8]| -> io::Result<()> {
        zip.start_file(name, deflated)?;
        zip.write_all(bytes)?;
        Ok(())
    };

    add(&mut zip, "META-INF/container.xml", CONTAINER.as_bytes())?;

    let embedded: HashSet<String> = book.images.iter().cloned().collect();
    let cover = find_cover_file(book);

    add(&mut zip, "OEBPS/front.xhtml", front_xhtml(book).as_bytes())?;
    for ch in &book.chapters {
        let body = blocks_to_xhtml(&parse_blocks(&ch.markdown), "images/", &embedded);
        let doc = chapter_xhtml(&ch.title, &body, &book.language);
        add(
            &mut zip,
            &format!("OEBPS/{}", chapter_href(ch.number)),
            doc.as_bytes(),
        )?;
    }

    for file in &book.images {
        let bytes = std::fs::read(book.images_dir.join(file))?;
        add(&mut zip, &format!("OEBPS/images/{file}"), &bytes)?;
    }
    // Cover file lives outside images/ (project root or images/cover.*): embed
    // it so offline readers show a thumbnail; never fail export when missing.
    if let Some(cover_path) = cover.as_ref() {
        let name = cover_name(cover_path);
        if !book.images.iter().any(|f| f == &name)
            && let Ok(bytes) = std::fs::read(cover_path) {
                add(&mut zip, &format!("OEBPS/images/{name}"), &bytes)?;
            }
    }

    add(&mut zip, "OEBPS/nav.xhtml", nav_xhtml(book).as_bytes())?;
    add(
        &mut zip,
        "OEBPS/content.opf",
        content_opf(book, cover.as_ref()).as_bytes(),
    )?;

    zip.finish()?;
    Ok(())
}

/// Look for a cover file in the project dir or images dir (Path B only).
fn find_cover_file(book: &ExportBook) -> Option<PathBuf> {
    let root = book.images_dir.parent()?;
    let candidates = [
        root.join("cover.png"),
        root.join("cover.jpg"),
        root.join("cover.jpeg"),
        root.join("Cover.png"),
        root.join("Cover.jpg"),
        book.images_dir.join("cover.png"),
        book.images_dir.join("cover.jpg"),
        book.images_dir.join("cover.jpeg"),
    ];
    candidates.into_iter().find(|p| p.is_file())
}

fn cover_name(path: &Path) -> String {
    path.file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("cover.png")
        .to_string()
}

const CONTAINER: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;

fn chapter_href(n: u32) -> String {
    format!("chap_{n:03}.xhtml")
}

/// Media type for an image basename, by extension (defaults to PNG).
pub fn media_type(file: &str) -> &'static str {
    match file
        .rsplit('.')
        .next()
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        _ => "image/png",
    }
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
        lang = esc_attr(lang),
        title = esc(title),
        body = body,
    )
}

fn chapter_xhtml(title: &str, body_html: &str, lang: &str) -> String {
    let body = format!("<h1>{}</h1>\n{}", esc(title), body_html);
    xhtml_shell(title, lang, &body)
}

fn front_xhtml(book: &ExportBook) -> String {
    let mut body = format!("<h1>{}</h1>\n", esc(&book.display_title()));
    if let Some(label) = book.volume_label.as_ref().filter(|l| !l.trim().is_empty()) {
        body.push_str(&format!("<p><strong>{}</strong></p>\n", esc(label.trim())));
    }
    let synopsis = book.translated_synopsis.trim();
    if !synopsis.is_empty() {
        body.push_str(&format!("<h2>{}</h2>\n", esc(book.synopsis_heading())));
        for para in synopsis.split("\n\n") {
            let p = para.trim();
            if !p.is_empty() {
                body.push_str(&format!("<p>{}</p>\n", esc(p)));
            }
        }
    }
    xhtml_shell(&book.display_title(), &book.language, &body)
}

fn nav_xhtml(book: &ExportBook) -> String {
    let mut items = String::new();
    items.push_str(&format!(
        "      <li><a href=\"front.xhtml\">{}</a></li>\n",
        esc(&book.display_title())
    ));
    for ch in &book.chapters {
        items.push_str(&format!(
            "      <li><a href=\"{}\">{}</a></li>\n",
            chapter_href(ch.number),
            esc(&ch.title)
        ));
    }
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE html>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops" xml:lang="{lang}" lang="{lang}">
<head><meta charset="utf-8"/><title>สารบัญ</title></head>
<body>
<nav epub:type="toc" id="toc">
  <h1>สารบัญ</h1>
  <ol>
{items}  </ol>
</nav>
</body>
</html>"#,
        lang = esc_attr(&book.language),
        items = items,
    )
}

fn content_opf(book: &ExportBook, cover: Option<&PathBuf>) -> String {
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
            cover_meta =
                "    <meta name=\"cover\" content=\"cover-image\"/>\n".to_string();
        }
    }
    let identifier = format!("urn:honya:{}:vol{:02}", book.project_id, book.volume_number);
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
mod tests {
    use super::*;
    use super::super::book::ExportChapter;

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
            "honya_epub_b_{}",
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
        };
        let orig = original_epub_for(&book).expect("path computes");
        assert!(!orig.is_file());
        let out = dir.join("Vol_01").join("out.epub");
        write(&book, &out).unwrap();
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
}
