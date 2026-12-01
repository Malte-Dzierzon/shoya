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
use super::html::{blocks_to_xhtml_lang, esc, esc_attr};
use crate::epub::patch;

/// Deterministic EPUB metadata timestamp.
const MODIFIED: &str = "2024-01-01T00:00:00Z";

/// Which EPUB builder path produced the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EpubPath {
    /// Original archive cloned byte-identical, chapters patched in.
    OriginalClone,
    /// Clean-room builder (no original.epub present).
    FallbackBuilder,
}

impl EpubPath {
    /// Short human label used in the Activity Log line.
    pub fn label(self) -> &'static str {
        match self {
            EpubPath::OriginalClone => "Path A (Original Clone)",
            EpubPath::FallbackBuilder => "Path B (Fallback Builder)",
        }
    }
}

/// Minimal EPUB export telemetry for the Activity Log: which path ran plus
/// embedded chapter and copied asset counts. No behavior change, just numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EpubTelemetry {
    pub path: EpubPath,
    pub chapters: usize,
    pub assets: usize,
}

impl EpubTelemetry {
    /// Clear one-line summary, e.g.
    /// `EPUB export · Path A (Original Clone) · 3 chapter(s), 5 asset(s)`.
    pub fn log_line(self) -> String {
        format!(
            "EPUB export · {} · {} chapter(s), {} asset(s)",
            self.path.label(),
            self.chapters,
            self.assets
        )
    }
}

/// True for archive entries that count as copied assets (images/fonts/css).
fn is_asset_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [
        ".png", ".jpg", ".jpeg", ".gif", ".svg", ".webp", ".css", ".ttf", ".otf", ".woff",
        ".woff2",
    ]
    .iter()
    .any(|ext| lower.ends_with(ext))
}

/// EPUB export switches. All fields default off (plain faithful export).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EpubOptions {
    /// Path A only: mirror every translated `<p>` with its source paragraph
    /// (`<p class="honya-src">`) for parallel reading. Cover, fonts and
    /// illustrations are unaffected — they already ride the clone path.
    pub bilingual: bool,
}

/// Write the EPUB with explicit options and report path telemetry.
pub fn write_with_options(
    book: &ExportBook,
    out_path: &Path,
    options: EpubOptions,
) -> io::Result<EpubTelemetry> {
    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if let Some(original) = original_epub_for(book)
        && original.is_file()
        && let Ok(telemetry) = write_path_a(book, &original, out_path, options.bilingual)
    {
        return Ok(telemetry);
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

/// Bilingual Path A: mirror every translated `<p>` with its source paragraph
/// from the pristine entry (`<p class="honya-src">`). Pairing is by document
/// order; translated extras without a source partner get no mirror. The
/// source markup splices verbatim — never re-localized — so both sides keep
/// their own typography (German „…" included).
fn inject_bilingual_src(patched: &str, original: &str) -> String {
    let srcs: Vec<&str> = para_ranges(original)
        .iter()
        .map(|&(s, e, _)| &original[s..e])
        .collect();
    if srcs.is_empty() {
        return patched.to_string();
    }
    let targets = para_ranges(patched);
    let mut out = String::with_capacity(patched.len() + original.len() / 2);
    let mut cursor = 0usize;
    for (k, &(_, _, close_end)) in targets.iter().enumerate() {
        let Some(src) = srcs.get(k) else {
            break;
        };
        out.push_str(&patched[cursor..close_end]);
        out.push_str(
            "<p class=\"honya-src\" style=\"opacity:0.65;font-size:0.88em;margin-top:0.2em;\">",
        );
        out.push_str(src);
        out.push_str("</p>");
        cursor = close_end;
    }
    out.push_str(&patched[cursor..]);
    out
}

/// Byte ranges `(inner_start, inner_end, close_tag_end)` of `<p>…</p>`
/// elements in document order (lowercase tags, matching the EPUB output).
fn para_ranges(xhtml: &str) -> Vec<(usize, usize, usize)> {
    let bytes = xhtml.as_bytes();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'<' && para_open_at(xhtml, i)
            && let Some(gt) = xhtml[i..].find('>')
        {
            let inner_s = i + gt + 1;
            if let Some(rel_close) = xhtml[inner_s..].find("</p>") {
                let inner_e = inner_s + rel_close;
                out.push((inner_s, inner_e, inner_e + "</p>".len()));
                i = inner_e + "</p>".len();
                continue;
            }
            break;
        }
        i += 1;
    }
    out
}

/// `<p` at `pos` with a tag-name boundary (excludes `<pre>`, `<path>` …).
fn para_open_at(xhtml: &str, pos: usize) -> bool {
    let Some(rest) = xhtml.get(pos + 1..) else {
        return false;
    };
    let Some(after) = rest.strip_prefix('p') else {
        return false;
    };
    match after.chars().next() {
        Some('>') | Some('/') => true,
        Some(c) => c.is_whitespace(),
        None => false,
    }
}

fn write_path_a(
    book: &ExportBook,
    original: &Path,
    out_path: &Path,
    bilingual: bool,
) -> io::Result<EpubTelemetry> {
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
    // nav href -> translated title (first spine href wins per chapter);
    // localized so nav/ncx entries carry German book typography too.
    let mut titles: BTreeMap<String, String> = BTreeMap::new();
    for ch in &book.chapters {
        for href in &ch.spine_hrefs {
            titles
                .entry(href.clone())
                .or_insert_with(|| patch::localize_plain(&ch.title, &book.language));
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
                let next = patch::patch_xhtml(text, blocks, &book.language);
                let next = patch::set_xhtml_title(&next, title, &book.language);
                let next = if bilingual {
                    inject_bilingual_src(&next, text)
                } else {
                    next
                };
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
    // Chapters actually patched in (distinct chapters with a replaced href).
    let chapters = book
        .chapters
        .iter()
        .filter(|ch| ch.spine_hrefs.iter().any(|h| patched.contains_key(h)))
        .count();
    let assets = entries
        .iter()
        .filter(|(n, _, _)| is_asset_name(n))
        .count();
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
    Ok(EpubTelemetry {
        path: EpubPath::OriginalClone,
        chapters,
        assets,
    })
}

// ---------------------------------------------------------------------------
// Path B: clean-room builder (no original.epub) + cover support.
// ---------------------------------------------------------------------------

fn write_path_b(book: &ExportBook, out_path: &Path) -> io::Result<EpubTelemetry> {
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
        let body = blocks_to_xhtml_lang(
            &parse_blocks(&ch.markdown),
            "images/",
            &embedded,
            &book.language,
        );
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
    let mut assets = book.images.len();
    if let Some(cover_path) = cover.as_ref() {
        let name = cover_name(cover_path);
        if !book.images.iter().any(|f| f == &name) {
            assets += 1;
        }
    }
    Ok(EpubTelemetry {
        path: EpubPath::FallbackBuilder,
        chapters: book.chapters.len(),
        assets,
    })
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
        title = et(title, lang),
        body = body,
    )
}

/// Escape text content with book typography for German targets.
fn et(s: &str, lang: &str) -> String {
    esc(&patch::localize_plain(s, lang))
}

fn chapter_xhtml(title: &str, body_html: &str, lang: &str) -> String {
    let body = format!("<h1>{}</h1>\n{}", et(title, lang), body_html);
    xhtml_shell(title, lang, &body)
}

fn front_xhtml(book: &ExportBook) -> String {
    let lang = book.language.as_str();
    let mut body = format!("<h1>{}</h1>\n", et(&book.display_title(), lang));
    if let Some(label) = book.volume_label.as_ref().filter(|l| !l.trim().is_empty()) {
        body.push_str(&format!("<p><strong>{}</strong></p>\n", et(label.trim(), lang)));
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

fn nav_xhtml(book: &ExportBook) -> String {
    let lang = book.language.as_str();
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
            "honya_epub_a_{}",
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
        };
        let out = dir.join("Vol_01").join("out.epub");
        write_with_options(&book, &out, EpubOptions::default()).unwrap();
        for name in ["OEBPS/Text/a1.xhtml", "OEBPS/Text/a2.xhtml"] {
            let xhtml = read_zip(&out, name);
            // Translated title lands in <title> with German typography.
            assert!(xhtml.contains("<title>Start „Tor“ — eins</title>"), "{name}: {xhtml}");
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
            "honya_epub_bi_{}",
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
        let book = bilingual_book(
            &dir,
            "Sie sagte „Hallo…“.\n\nDer Wind wehte.",
        );
        let out = vol.join("out.epub");
        write_with_options(&book, &out, EpubOptions { bilingual: true }).unwrap();
        let xhtml = read_zip(&out, "OEBPS/Text/a1.xhtml");
        assert!(xhtml.contains("Sie sagte „Hallo…“."), "{xhtml}");
        assert!(xhtml.contains("<p class=\"honya-src\""), "{xhtml}");
        assert!(xhtml.contains("彼女は「こんにちは」と言った。"), "{xhtml}");
        assert!(xhtml.contains("風が吹いた。"), "{xhtml}");
        // One mirror per translated paragraph, in source order.
        assert_eq!(xhtml.matches("honya-src").count(), 2);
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
            "honya_epub_bi_off_{}",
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
        assert!(!xhtml.contains("honya-src"), "{xhtml}");
        assert!(xhtml.contains("Sie sagte „Hallo…“."), "{xhtml}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
