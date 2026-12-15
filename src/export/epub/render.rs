//! epub/render — split from epub.rs.
use super::super::blocks::parse_blocks;
use super::super::book::ExportBook;
use super::super::html::blocks_to_xhtml_lang;
use super::assets::{cover_name, find_cover_file, is_asset_name};
use super::xhtml::{CONTAINER, chapter_href, chapter_xhtml, content_opf, front_xhtml, nav_xhtml};
use crate::epub::patch;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use zip::CompressionMethod;
use zip::write::{SimpleFileOptions, ZipWriter};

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
/// embedded chapter and copied asset counts. `fallback_reason` names why
/// Path A was abandoned for Path B. (`missing_hrefs` is retained for
/// telemetry consumers; since W4 a missing href is a hard Err before any
/// output is written, so a successful Path A always reports it empty.)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpubTelemetry {
    pub path: EpubPath,
    pub chapters: usize,
    pub assets: usize,
    pub fallback_reason: Option<String>,
    pub missing_hrefs: Vec<String>,
}

impl EpubTelemetry {
    /// Clear one-line summary, e.g.
    /// `EPUB export · Path A (Original Clone) · 3 chapter(s), 5 asset(s)`.
    pub fn log_line(&self) -> String {
        let mut line = format!(
            "EPUB export · {} · {} chapter(s), {} asset(s)",
            self.path.label(),
            self.chapters,
            self.assets
        );
        if let Some(reason) = &self.fallback_reason {
            line.push_str(&format!(" · {reason}"));
        }
        if !self.missing_hrefs.is_empty() {
            line.push_str(&format!(
                " · {} unpatched chapter file(s) kept original: {}",
                self.missing_hrefs.len(),
                self.missing_hrefs.join(", ")
            ));
        }
        line
    }

    /// Human-readable non-fatal export problems, for the caller warnings channel.
    pub fn warnings(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(reason) = &self.fallback_reason {
            out.push(reason.clone());
        }
        for href in &self.missing_hrefs {
            out.push(format!("chapter file not patched (kept original): {href}"));
        }
        out
    }
}

/// EPUB export switches. All fields default off (plain faithful export).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EpubOptions {
    /// Path A only: mirror every translated `<p>` with its source paragraph
    /// (`<p class="honya-src">`) for parallel reading. Cover, fonts and
    /// illustrations are unaffected — they already ride the clone path.
    pub bilingual: bool,
}

/// Prefix of the hard missing-href error from [`write_path_a`]. Internal
/// contract between the two: this failure must propagate as Err and never be
/// laundered into a Path-B rebuild returning Ok (a different, wrong book).
const UNPATCHED_HREF_ERROR: &str = "unpatched spine href(s)";

/// Write the EPUB with explicit options and report path telemetry.
pub fn write_with_options(
    book: &ExportBook,
    out_path: &Path,
    options: EpubOptions,
) -> io::Result<EpubTelemetry> {
    // NeedsReview prose must not enter the EPUB silently: gather strips the
    // review banner via export_prose, so without this gate flagged text ships
    // as if finished. Refuse loudly, naming the chapters and the way out.
    let needs_review: Vec<&str> = book
        .warnings
        .iter()
        .map(String::as_str)
        .filter(|w| w.contains("NeedsReview"))
        .collect();
    if !needs_review.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "EPUB export refused: NeedsReview chapter(s) must not enter the EPUB silently ({}); run consistency scan / repair first",
                needs_review.join("; ")
            ),
        ));
    }
    crate::fs::ensure_parent_dir(out_path)?;
    if let Some(original) = original_epub_for(book)
        && original.is_file()
    {
        match write_path_a(book, &original, out_path, options.bilingual) {
            Ok(telemetry) => return Ok(telemetry),
            Err(e) if e.to_string().starts_with(UNPATCHED_HREF_ERROR) => return Err(e),
            Err(e) => {
                // Never swallow the reason: Path B is a different book.
                let mut telemetry = write_path_b(book, out_path)?;
                telemetry.fallback_reason =
                    Some(format!("Path A failed ({e}); rebuilt via Path B"));
                return Ok(telemetry);
            }
        }
    }
    write_path_b(book, out_path)
}

/// `Vol_NN/original.epub` derived from the export book (images_dir = root/images).
pub(crate) fn original_epub_for(book: &ExportBook) -> Option<PathBuf> {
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
        if bytes[i] == b'<'
            && para_open_at(xhtml, i)
            && let Some(gt) = patch::tag_end_in_quotes(bytes, i + 2).map(|k| k - i)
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

/// Normalize an archive path for comparison: strip any fragment/query,
/// percent-decode, and resolve `.`/`..`/empty segments. Spine hrefs and
/// archive names must meet in this form or percent-encoded names
/// (`chapter%201.xhtml`) and `./Text/a1.xhtml` silently miss their entry.
fn normalize_archive_path(path: &str) -> String {
    let path = path.split(['#', '?']).next().unwrap_or(path);
    let decoded = percent_decode(path);
    let mut parts: Vec<&str> = Vec::new();
    for seg in decoded.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    parts.join("/")
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
            if let Ok(v) = u8::from_str_radix(hex, 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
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

    // chapter href -> (translated title, markdown blocks); nav href -> translated
    // title (first spine href wins per chapter), localized so nav/ncx entries
    // carry German book typography too. Blocks are shared per chapter (Rc) so a
    // multi-spine chapter is cloned by pointer, not by value.
    let mut bodies: BTreeMap<String, (u32, String, Rc<Vec<String>>)> = BTreeMap::new();
    let mut titles: BTreeMap<String, String> = BTreeMap::new();
    for ch in &book.chapters {
        let cleaned = patch::strip_review_markers(&ch.markdown);
        let blocks = Rc::new(patch::split_markdown_blocks(&cleaned));
        for href in &ch.spine_hrefs {
            bodies.insert(href.clone(), (ch.number, ch.title.clone(), blocks.clone()));
            titles
                .entry(href.clone())
                .or_insert_with(|| patch::localize_plain(&ch.title, &book.language));
        }
    }

    let opf_xml = opf_idx
        .and_then(|i| std::str::from_utf8(&entries[i].2).ok())
        .unwrap_or_default();
    let manifest = patch::opf_manifest_items(opf_xml);
    let nav_href = manifest
        .iter()
        .find(|m| m.properties.split_whitespace().any(|p| p == "nav"))
        .map(|m| m.href.clone());
    let ncx_href = manifest
        .iter()
        .find(|m| m.media_type == "application/x-dtbncx+xml" || m.href.ends_with(".ncx"))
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

    // Patched replacements: actual archive name -> new bytes. Hrefs match
    // entries on their normalized form; unmatched hrefs are a hard error
    // below (never shipped as originals, never silently dropped).
    let normalized_names: Vec<String> = entries
        .iter()
        .map(|(n, _, _)| normalize_archive_path(n))
        .collect();
    let find_entry = |href: &str| {
        let want = normalize_archive_path(href);
        normalized_names.iter().position(|n| n == &want)
    };
    let mut patched: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut missing_hrefs: Vec<String> = Vec::new();
    let mut patched_chapters: BTreeSet<u32> = BTreeSet::new();
    for (href, (number, title, blocks)) in &bodies {
        let patched_ok = find_entry(href).and_then(|i| {
            let text = std::str::from_utf8(&entries[i].2).ok()?;
            let next = patch::patch_xhtml(text, blocks, &book.language);
            let next = patch::set_xhtml_title(&next, title, &book.language);
            let next = if bilingual {
                inject_bilingual_src(&next, text)
            } else {
                next
            };
            Some((entries[i].0.clone(), next.into_bytes()))
        });
        match patched_ok {
            Some((name, bytes)) => {
                patched.insert(name, bytes);
                patched_chapters.insert(*number);
            }
            None => missing_hrefs.push(href.clone()),
        }
    }
    // Hard error: an unpatched spine href would ship the ORIGINAL chapter
    // inside the translated book. Fail before any byte is written, naming
    // chapter and href; never fall through to a silent Path-B rebuild.
    if !missing_hrefs.is_empty() {
        let details: Vec<String> = missing_hrefs
            .iter()
            .map(|href| match bodies.get(href) {
                Some((number, title, _)) => format!("ch_{number:03} “{title}” ({href})"),
                None => href.clone(),
            })
            .collect();
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "{UNPATCHED_HREF_ERROR}: chapter(s) would ship in the original language: {}",
                details.join(", ")
            ),
        ));
    }
    // OPF: language only; manifest untouched so cover-image survives.
    if let Some(i) = opf_idx {
        // Lossy copy only here: the manifest parse above borrows the entry
        // bytes, but the language patch must also survive invalid UTF-8.
        let opf_owned = String::from_utf8_lossy(&entries[i].2).into_owned();
        let next = patch::set_opf_language(&opf_owned, &book.language);
        debug_assert!(
            patch::opf_has_cover_image(&next) == patch::opf_has_cover_image(&opf_owned)
                || !patch::opf_has_cover_image(&opf_owned),
            "cover-image manifest property must survive export"
        );
        patched.insert(entries[i].0.clone(), next.into_bytes());
    }
    if let Some(href) = nav_href.as_ref() {
        let name = resolve(href);
        if let Some(i) = find_entry(&name)
            && let Ok(text) = std::str::from_utf8(&entries[i].2)
        {
            let bytes = patch::update_nav_xhtml(text, &titles).into_bytes();
            patched.insert(entries[i].0.clone(), bytes);
        }
    }
    if let Some(href) = ncx_href.as_ref() {
        let name = resolve(href);
        if let Some(i) = find_entry(&name)
            && let Ok(text) = std::str::from_utf8(&entries[i].2)
        {
            let bytes = patch::update_ncx(text, &titles).into_bytes();
            patched.insert(entries[i].0.clone(), bytes);
        }
    }

    // Emit: mimetype first + Stored, then everything else in original order.
    // Chapters actually patched in (distinct chapters with a replaced href).
    let chapters = patched_chapters.len();
    let assets = entries.iter().filter(|(n, _, _)| is_asset_name(n)).count();
    crate::workspace::data_block::atomic_write_with(out_path, |file| {
        let mut zip = ZipWriter::new(file);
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
        }
        zip.finish()?;
        Ok(EpubTelemetry {
            path: EpubPath::OriginalClone,
            chapters,
            assets,
            fallback_reason: None,
            missing_hrefs,
        })
    })
}

// ---------------------------------------------------------------------------
// Path B: clean-room builder (no original.epub) + cover support.
// ---------------------------------------------------------------------------

fn write_path_b(book: &ExportBook, out_path: &Path) -> io::Result<EpubTelemetry> {
    crate::workspace::data_block::atomic_write_with(out_path, |file| {
        let mut zip = ZipWriter::new(file);

        // mimetype MUST be the first entry and stored uncompressed (OCF spec).
        let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        zip.start_file("mimetype", stored)?;
        zip.write_all(b"application/epub+zip")?;

        let deflated = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        let add =
            |zip: &mut ZipWriter<&mut std::fs::File>, name: &str, bytes: &[u8]| -> io::Result<()> {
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
                && let Ok(bytes) = std::fs::read(cover_path)
            {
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
            fallback_reason: None,
            missing_hrefs: Vec::new(),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn para_open_at_requires_a_tag_name_boundary() {
        assert!(para_open_at("<p>hi</p>", 0));
        assert!(para_open_at("<p class=\"x\">hi</p>", 0));
        assert!(para_open_at("<p/>", 0));
        assert!(!para_open_at("<pre>hi</pre>", 0));
        assert!(!para_open_at("<path/>", 0));
        assert!(!para_open_at("<p", 0));
        assert!(para_open_at("x<p>hi</p>", 1));
    }

    #[test]
    fn para_ranges_extracts_inner_text_in_document_order() {
        let xhtml = "<p>hi</p><pre>x</pre><p>a</p>";
        let ranges = para_ranges(xhtml);
        assert_eq!(ranges.len(), 2);
        assert_eq!(&xhtml[ranges[0].0..ranges[0].1], "hi");
        assert_eq!(&xhtml[ranges[1].0..ranges[1].1], "a");
        assert_eq!(&xhtml[ranges[0].1..ranges[0].2], "</p>");
    }

    #[test]
    fn para_ranges_stops_at_an_unclosed_paragraph() {
        assert!(para_ranges("<p>never closed").is_empty());
        assert!(para_ranges("no paragraphs").is_empty());
    }

    #[test]
    fn normalize_archive_path_decodes_and_resolves() {
        assert_eq!(
            normalize_archive_path("OEBPS/Text/chapter%201.xhtml"),
            "OEBPS/Text/chapter 1.xhtml"
        );
        assert_eq!(
            normalize_archive_path("./OEBPS/Text/a1.xhtml"),
            "OEBPS/Text/a1.xhtml"
        );
        assert_eq!(
            normalize_archive_path("OEBPS/Text/../Text/a1.xhtml"),
            "OEBPS/Text/a1.xhtml"
        );
        assert_eq!(
            normalize_archive_path("/OEBPS//Text/a1.xhtml#s1"),
            "OEBPS/Text/a1.xhtml"
        );
        assert_eq!(
            normalize_archive_path("OEBPS/Text/%ZZ.xhtml"),
            "OEBPS/Text/%ZZ.xhtml"
        );
    }
}
