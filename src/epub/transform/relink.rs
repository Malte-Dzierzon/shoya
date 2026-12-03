//! Legacy relink: re-attach a shelf EPUB as `Vol_NN/original.epub`.
//!
//! Volumes imported before faithful export keep no `original.epub` and no
//! `chapter_spine`, so export falls back to a rebuilt book and translated
//! chapter titles never reach the original layout. Relink re-runs the
//! deterministic half of the import segmentation (mechanical classes only,
//! no LLM judge) over each loose `.epub` in the shelf and adopts the single
//! candidate whose logical chapters line up with the workspace `raw/`
//! chapters one-to-one (same count, same image-only pattern). `translated/`
//! is never written — only `original.epub` (copied in) and `chapter_spine`
//! in `VOLUME.md` change.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use crate::cleanse;
use crate::epub::import::import_epub;
use crate::epub::segment::{self, DocInput, LogicalKind};
use crate::model::SourceLanguage;
use crate::workspace::{volume, Workspace};

/// File faithfully-exported EPUBs are keyed on inside each volume dir.
pub const ORIGINAL_EPUB: &str = "original.epub";
/// `VOLUME.md` source-metadata key holding the import-time source path.
const SOURCE_FILE_KEY: &str = "Source file";

/// Outcome of [`relink_volume`]; the caller decides what to log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RelinkOutcome {
    /// `original.epub` already present — nothing to do.
    AlreadyLinked,
    /// A shelf EPUB matched and was adopted.
    Relinked { source: PathBuf, chapters: usize },
    /// No shelf EPUB reproduces the workspace chapter sequence.
    NoMatch,
    /// Several shelf EPUBs match; refusing to guess between them.
    Ambiguous { candidates: Vec<PathBuf> },
}

/// Chapter number → spine hrefs, in reading order.
type SpineGroups = Vec<(u32, Vec<String>)>;

/// Expected chapter sequence of a volume: `(number, is_image_only)`, by the
/// same rule `scan` classifies `raw/ch_NNN.md` with.
fn workspace_kinds(ws: &Workspace) -> Vec<(u32, bool)> {
    let mut numbers: Vec<u32> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(ws.vol_dir.join("raw")) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some(num) = name
                .strip_prefix("ch_")
                .and_then(|s| s.strip_suffix(".md"))
                .and_then(|s| s.parse::<u32>().ok())
            {
                numbers.push(num);
            }
        }
    }
    numbers.sort_unstable();
    numbers
        .into_iter()
        .map(|n| {
            let raw =
                std::fs::read_to_string(ws.vol_dir.join("raw").join(format!("ch_{n:03}.md")))
                    .unwrap_or_default();
            let image_only = !raw.trim().is_empty() && cleanse::is_image_only(&raw);
            (n, image_only)
        })
        .collect()
}

/// Import-time source path recorded in `VOLUME.md`, when it still exists.
fn stored_source_file(ws: &Workspace) -> Option<PathBuf> {
    let data = volume::load(ws);
    data.source_metadata.get(SOURCE_FILE_KEY).map(PathBuf::from)
}

/// Re-derive one candidate's logical chapters (archive-relative spine hrefs +
/// image-only flags), or `None` when it does not reproduce `expected`.
fn match_candidate(
    candidate: &Path,
    expected: &[(u32, bool)],
) -> Option<SpineGroups> {
    let stem = candidate
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("book");
    // Unique per call: relink runs once per export/trigger, and its tests run
    // in parallel inside one process, so a pid-only name would race.
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let work = std::env::temp_dir().join(format!(
        "honya-relink-{}-{stem}-{n}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&work);
    let book = import_epub(candidate, &work).ok()?;
    let groups = segment_book(&book);
    let _ = std::fs::remove_dir_all(&work);

    if groups.len() != expected.len() {
        return None;
    }
    let kinds_match = groups
        .iter()
        .zip(expected.iter())
        .all(|((_, kind, _), (_, want))| kind == want);
    if !kinds_match {
        return None;
    }
    Some(
        groups
            .into_iter()
            .zip(expected.iter())
            .map(|((_, _, hrefs), (n, _))| (*n, hrefs))
            .collect(),
    )
}

/// Cleanse + mechanically segment every spine doc of an extracted book.
/// Mirrors the import path without the LLM judge (`roles` empty) and without
/// media relocation (image URLs stay archive-relative, which the kind and
/// title heuristics do not depend on).
fn segment_book(book: &crate::epub::EpubBook) -> Vec<(String, bool, Vec<String>)> {
    let mut toc_titles: HashMap<String, String> = HashMap::new();
    for entry in &book.toc {
        toc_titles
            .entry(entry.content_path.clone())
            .or_insert_with(|| entry.title.clone());
    }
    let empty_map: HashMap<String, String> = HashMap::new();
    let mut docs: Vec<DocInput> = Vec::new();
    for path in book.reading_order_paths() {
        let html = match std::fs::read_to_string(book.disk_path(path)) {
            Ok(h) => h,
            Err(_) => continue,
        };
        let md = cleanse::xhtml_to_markdown_for_source(
            &html,
            &empty_map,
            SourceLanguage::detect(&html),
        );
        docs.push(DocInput {
            archive_path: path.to_string(),
            markdown: md,
            toc_title: toc_titles
                .get(path)
                .cloned()
                .or_else(|| cleanse::leading_image_title(&html))
                .or_else(|| cleanse::leading_prose_title(&html)),
            internal_link_count: count_internal_xhtml_links(&html),
            body_class: body_class(&html),
        });
    }
    let sample: String = docs.iter().map(|d| d.markdown.as_str()).collect();
    let source = SourceLanguage::detect(&sample);
    segment::segment_with_roles_for_source(&docs, &[], source)
        .into_iter()
        .map(|lc| {
            (
                lc.title.unwrap_or_default(),
                lc.kind == LogicalKind::ImageOnly,
                lc.spine_hrefs,
            )
        })
        .collect()
}

/// Adopt `candidate` for `ws`: copy it to `original.epub` and record the
/// chapter→spine map. `translated/` is not touched.
fn adopt(ws: &Workspace, candidate: &Path, groups: SpineGroups) -> std::io::Result<usize> {
    std::fs::copy(candidate, ws.vol_dir.join(ORIGINAL_EPUB))?;
    let map: BTreeMap<String, Vec<String>> = groups
        .into_iter()
        .filter(|(_, hrefs)| !hrefs.is_empty())
        .map(|(n, hrefs)| (n.to_string(), hrefs))
        .collect();
    let chapters = map.len();
    volume::set_chapter_spine(ws, map)?;
    Ok(chapters)
}

/// Re-attach the matching shelf EPUB to `ws` when `original.epub` is absent.
pub fn relink_volume(ws: &Workspace, shelf: &Path) -> std::io::Result<RelinkOutcome> {
    if ws.vol_dir.join(ORIGINAL_EPUB).is_file() {
        return Ok(RelinkOutcome::AlreadyLinked);
    }
    let expected = workspace_kinds(ws);
    if expected.is_empty() {
        return Ok(RelinkOutcome::NoMatch);
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(stored) = stored_source_file(ws)
        && stored.is_file()
        && !candidates.contains(&stored)
    {
        candidates.push(stored);
    }
    if let Ok(entries) = std::fs::read_dir(shelf) {
        let mut loose: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.is_file()
                    && p.extension()
                        .and_then(|e| e.to_str())
                        .map(|e| e.eq_ignore_ascii_case("epub"))
                        .unwrap_or(false)
            })
            .collect();
        loose.sort();
        for path in loose {
            if !candidates.contains(&path) {
                candidates.push(path);
            }
        }
    }
    let mut hits: Vec<(PathBuf, SpineGroups)> = Vec::new();
    for candidate in &candidates {
        if let Some(groups) = match_candidate(candidate, &expected) {
            hits.push((candidate.clone(), groups));
        }
    }
    match hits.len() {
        0 => Ok(RelinkOutcome::NoMatch),
        1 => {
            let (source, groups) = hits.pop().expect("single hit");
            let chapters = adopt(ws, &source, groups)?;
            Ok(RelinkOutcome::Relinked { source, chapters })
        }
        _ => Ok(RelinkOutcome::Ambiguous {
            candidates: hits.into_iter().map(|(p, _)| p).collect(),
        }),
    }
}

// Mirrors of the `App` import helpers in `crate::app` (kept local so this
// module stays usable without the UI layer); keep the logic in sync.
fn count_internal_xhtml_links(html: &str) -> usize {
    let lower = html.to_ascii_lowercase();
    let mut count = 0;
    let mut rest = lower.as_str();
    while let Some(p) = rest.find("<a") {
        let after = &rest[p + 2..];
        let is_tag = after
            .chars()
            .next()
            .map(|c| c.is_whitespace() || c == '>')
            .unwrap_or(false);
        let end = after.find('>').unwrap_or(after.len());
        let tag = &after[..end];
        if is_tag && tag.contains("href") && tag.contains(".xhtml") {
            count += 1;
        }
        rest = &after[end..];
    }
    count
}

/// First `<body class="…">` value, if any.
fn body_class(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let pos = lower.find("<body")?;
    let rest = &html[pos..];
    let end = rest.find('>').map(|e| e + 1).unwrap_or(rest.len());
    extract_attr(&rest[..end], "class")
}

fn extract_attr(tag: &str, attr: &str) -> Option<String> {
    let needle = format!("{attr}=");
    let pos = tag.find(&needle)?;
    let mut value = tag[pos + needle.len()..].trim_start().to_string();
    if value.starts_with('"') || value.starts_with('\'') {
        let quote = value.remove(0);
        return Some(value.split(quote).next().unwrap_or("").to_string());
    }
    Some(
        value
            .split(|c: char| c.is_whitespace() || c == '>')
            .next()
            .unwrap_or("")
            .to_string(),
    )
}

#[cfg(test)]
mod tests;
