//! Discover projects/volumes/chapters on disk for the Shelf and Project screens.
//! A project is a dir with a `PROJECT.md`; volumes are `Vol_NN` subdirs (the
//! materialization convention import writes) — free-named dirs holding chapter
//! files are discovered too (U14). Chapters are `raw/ch_NNN.md` with status
//! from the matching `translated/ch_NNN.md`; free `.md` names in `raw/`,
//! direct `.md` files and chapter subdirs are discovered with natural
//! (lexicographic-numeric) ordering.
//! All functions are sync (std::fs + walkdir) so they stay usable from render paths.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use chrono::{DateTime, Utc};

use crate::cleanse;
use crate::model::{Chapter, ChapterKind, ChapterStatus, Project, Volume, VolumeData};
use crate::workspace::io::data_block;

/// Discover projects one level under `root` (a child dir with `PROJECT.md`),
/// ascending by id, each fully populated with volumes and chapters.
pub fn scan_projects(root: &Path) -> Vec<Project> {
    let mut projects = Vec::new();
    let entries = match std::fs::read_dir(root) {
        Ok(e) => e,
        Err(_) => return projects,
    };

    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        if let Some(project) = scan_one_project(&dir) {
            projects.push(project);
        }
    }

    projects.sort_by(|a, b| a.id.cmp(&b.id));
    projects
}

/// Build a single [`Project`] from a directory, or `None` if it is not a project
/// (no `PROJECT.md`, or an unusable directory name). Used both by the shelf scan
/// and by crash-recovery resume, which must reopen a project by absolute path
/// even when it lives outside the current working root.
pub fn scan_one_project(dir: &Path) -> Option<Project> {
    if !dir.join("PROJECT.md").is_file() {
        return None;
    }
    let id = dir.file_name().map(|n| n.to_string_lossy().into_owned())?;
    if id.is_empty() {
        return None;
    }

    let volumes = scan_volumes(dir);
    let (created, touched) = dir_times(dir);
    let title = read_project_title(dir).unwrap_or_else(|| id.clone());
    let translated_title = super::scaffold::read_translated_title(dir);
    let target_language = super::scaffold::read_target_language(dir);
    let source_language = super::scaffold::read_source_language(dir);
    let domain = super::scaffold::read_domain_profile(dir);

    Some(Project {
        id,
        dir: dir.to_path_buf(),
        title,
        translated_title,
        target_language,
        source_language,
        domain,
        created,
        touched,
        volumes,
        models: None,
    })
}

/// Discover volumes under a project directory, ascending by number.
/// `Vol_NN` dirs keep their parsed number (legacy projects scan exactly as
/// before); free-named dirs that hold chapter files (U14: `raw/` subdir,
/// `VOLUME.md`, direct `.md` files, or chapter subdirs) take their first
/// embedded number, or the next unused number in natural name order.
pub fn scan_volumes(project_dir: &Path) -> Vec<Volume> {
    let mut candidates: Vec<(PathBuf, String, Option<u32>)> = Vec::new();
    let entries = match std::fs::read_dir(project_dir) {
        Ok(e) => e,
        Err(_) => return Vec::new(),
    };

    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let name = match dir.file_name().and_then(|n| n.to_str()) {
            Some(n) => n.to_string(),
            None => continue,
        };
        if name.starts_with('.') || name.eq_ignore_ascii_case("images") {
            continue;
        }
        let legacy = parse_vol_number(&name);
        if legacy.is_none() && !looks_like_volume(&dir) {
            continue;
        }
        let extracted = legacy.or_else(|| first_number_in(&name));
        candidates.push((dir, name, extracted));
    }

    let items: Vec<(&str, Option<u32>)> = candidates
        .iter()
        .map(|(_, name, n)| (name.as_str(), *n))
        .collect();
    let numbers = assign_numbers(&items);

    let mut volumes: Vec<Volume> = candidates
        .into_iter()
        .zip(numbers)
        .map(|((dir, _, _), number)| {
            // VOLUME.md's data block carries the persisted per-chapter usage totals.
            let vol_data: VolumeData = data_block::read_data_block(&dir.join("VOLUME.md"));
            let chapters = scan_chapters(&dir, &vol_data);
            let label = read_volume_label(&dir);
            Volume {
                number,
                dir,
                label,
                chapters,
            }
        })
        .collect();

    volumes.sort_by_key(|v| v.number);
    volumes
}

/// Discover chapters of one volume, ascending by chapter number. Legacy
/// `raw/ch_NNN.md` files keep their parsed number, exact paths and status
/// derivation. Free layouts (U14) are discovered alongside: any `.md`
/// name in `raw/` (`Kapitel 1.md`, `chapter-01.md`), direct `.md` files in
/// the volume dir (except `VOLUME*.md` metadata), and chapter subdirs
/// (`Kapitel 1/…md`). Numbers come from the legacy parse, else the first
/// embedded digit run, else the next unused number in natural name order.
/// Title defaults to "Chapter NNN" since the EPUB TOC title is not
/// persisted on disk. `vol_data` supplies each chapter's persisted
/// lifetime usage.
pub fn scan_chapters(vol_dir: &Path, vol_data: &VolumeData) -> Vec<Chapter> {
    struct Candidate {
        key: String,
        extracted: Option<u32>,
        raw_path: PathBuf,
        folder: Option<PathBuf>,
    }
    let file_key = |path: &Path| {
        path.file_name()
            .and_then(|n| n.to_str())
            .map(str::to_string)
    };
    let mut candidates: Vec<Candidate> = Vec::new();

    // Convention layout first: every `.md` in raw/ (legacy ch_NNN plus free names).
    if let Ok(entries) = std::fs::read_dir(vol_dir.join("raw")) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() || !is_md_name(&path) {
                continue;
            }
            let Some(key) = file_key(&path) else { continue };
            let extracted = parse_chapter_number(Some(&key)).or_else(|| first_number_in(&key));
            candidates.push(Candidate {
                key,
                extracted,
                raw_path: path,
                folder: None,
            });
        }
    }

    // Free layouts: direct .md files and chapter subdirs in the volume dir.
    if let Ok(entries) = std::fs::read_dir(vol_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = file_key(&path) else {
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            if path.is_file() && is_md_name(&path) {
                if name.eq_ignore_ascii_case("VOLUME.md")
                    || name.eq_ignore_ascii_case("VOLUME_BIBLE.md")
                {
                    continue;
                }
                let extracted =
                    parse_chapter_number(Some(&name)).or_else(|| first_number_in(&name));
                candidates.push(Candidate {
                    key: name,
                    extracted,
                    raw_path: path,
                    folder: None,
                });
            } else if path.is_dir()
                && name != "raw"
                && name != "translated"
                && let Some(md) = first_md_in(&path)
            {
                let extracted = first_number_in(&name).or_else(|| {
                    md.file_name()
                        .and_then(|n| n.to_str())
                        .and_then(first_number_in)
                });
                candidates.push(Candidate {
                    key: name,
                    extracted,
                    raw_path: md,
                    folder: Some(path),
                });
            }
        }
    }

    // One chapter per source file even if two layouts name it.
    let mut seen: HashSet<PathBuf> = HashSet::new();
    candidates.retain(|c| seen.insert(c.raw_path.clone()));

    let items: Vec<(&str, Option<u32>)> = candidates
        .iter()
        .map(|c| (c.key.as_str(), c.extracted))
        .collect();
    let numbers = assign_numbers(&items);

    let mut ordered: Vec<(u32, Candidate)> = candidates
        .into_iter()
        .zip(numbers)
        .map(|(c, n)| (n, c))
        .collect();
    ordered.sort_by_key(|(number, _)| *number);

    ordered
        .into_iter()
        .map(|(number, candidate)| {
            let raw_path = candidate.raw_path.clone();
            let tr_path = translated_candidate(
                vol_dir,
                &candidate.raw_path,
                candidate.folder.as_deref(),
                number,
            );
            let raw_fp = file_fp(&raw_path);
            let tr_fp = file_fp(&tr_path);
            // M1.3: unchanged files skip the full re-read; usage/spine ride
            // from the live `vol_data` so run accounting never goes stale.
            if let Some(hit) = chapter_cache_get(vol_dir, number, &raw_fp, &tr_fp) {
                let mut chapter = hit;
                chapter.usage = vol_data
                    .chapter_usage
                    .get(&number.to_string())
                    .copied()
                    .unwrap_or_default();
                chapter.spine_hrefs = vol_data
                    .chapter_spine
                    .get(&number.to_string())
                    .cloned()
                    .unwrap_or_default();
                return chapter;
            }
            let chapter = build_chapter(vol_dir, vol_data, number, &raw_path, &tr_path);
            chapter_cache_put(vol_dir, number, raw_fp, tr_fp, chapter.clone());
            chapter
        })
        .collect()
}

/// Read one chapter's derived display state from disk (the full re-read path).
/// Pure function of the two file contents plus `vol_data`; the memo above
/// skips it when both fingerprints are unchanged.
fn build_chapter(
    _vol_dir: &Path,
    vol_data: &VolumeData,
    number: u32,
    raw_path: &Path,
    tr_path: &Path,
) -> Chapter {
    let raw_md = std::fs::read_to_string(raw_path).unwrap_or_default();
    let kind = if !raw_md.trim().is_empty() && cleanse::is_image_only(&raw_md) {
        ChapterKind::ImageOnly
    } else if raw_md.trim().is_empty() {
        ChapterKind::Empty
    } else {
        ChapterKind::Prose
    };
    let tr_text = std::fs::read_to_string(tr_path).unwrap_or_default();
    let scan = super::translation::scan_chapter_markers(&tr_text);
    let status = derive_status_from_scan(kind, tr_path.is_file(), &tr_text, &scan);
    let last_run = file_modified(tr_path).or_else(|| file_modified(raw_path));

    Chapter {
        number,
        // Import writes the TOC title as a leading `# ` heading; fall
        // back to the generic label when absent.
        title: first_md_heading(&raw_md).unwrap_or_else(|| format!("Chapter {number:03}")),
        kind,
        status,
        source_segments: count_segments(&raw_md),
        total_chunks: scan.total.unwrap_or_default(),
        committed_chunks: scan.committed.len() as u32,
        skipped_chunks: scan.skipped.len() as u32,
        last_run,
        usage: vol_data
            .chapter_usage
            .get(&number.to_string())
            .copied()
            .unwrap_or_default(),
        // Absent for old projects without Vol_NN/original.epub.
        spine_hrefs: vol_data
            .chapter_spine
            .get(&number.to_string())
            .cloned()
            .unwrap_or_default(),
    }
}

/// (mtime, size) fingerprint of a chapter file. `None` when the file is
/// missing or its metadata is unreadable — callers treat that as a miss so
/// unreadable metadata never serves stale data.
type FileFp = Option<(u128, u64)>;

fn file_fp(path: &Path) -> FileFp {
    let meta = std::fs::metadata(path).ok()?;
    let mtime = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    Some((mtime.as_nanos(), meta.len()))
}

/// Memoized per-chapter display state, validated by both file fingerprints.
/// `usage`/`spine_hrefs` are refreshed from the live `vol_data` on every hit
/// (they live in VOLUME.md, not in the fingerprinted files).
struct CachedChapter {
    raw_fp: FileFp,
    tr_fp: FileFp,
    chapter: Chapter,
}

/// Shelf-scan memo (M1.3): a second shelf open with unchanged files skips the
/// full `read_to_string` re-read and only pays `metadata()` per file. Keyed
/// by `(vol_dir, chapter)`; any fingerprint mismatch recomputes. Sync-only
/// (`std::sync::Mutex`, never across `.await` — every scan fn is sync) with
/// epoch eviction past the cap so a giant shelf can't grow it unboundedly.
static CHAPTER_CACHE: LazyLock<Mutex<HashMap<(PathBuf, u32), CachedChapter>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

const CHAPTER_CACHE_CAP: usize = 2048;

fn chapter_cache_get(
    vol_dir: &Path,
    number: u32,
    raw_fp: &FileFp,
    tr_fp: &FileFp,
) -> Option<Chapter> {
    let cache = CHAPTER_CACHE.lock().ok()?;
    let hit = cache.get(&(vol_dir.to_path_buf(), number))?;
    if &hit.raw_fp == raw_fp && &hit.tr_fp == tr_fp {
        Some(hit.chapter.clone())
    } else {
        None
    }
}

fn chapter_cache_put(vol_dir: &Path, number: u32, raw_fp: FileFp, tr_fp: FileFp, chapter: Chapter) {
    let Ok(mut cache) = CHAPTER_CACHE.lock() else {
        return;
    };
    if cache.len() >= CHAPTER_CACHE_CAP {
        cache.clear();
    }
    cache.insert(
        (vol_dir.to_path_buf(), number),
        CachedChapter {
            raw_fp,
            tr_fp,
            chapter,
        },
    );
}

/// Title from a leading `# ` heading; stops at the first non-heading line so
/// narrative text is never mistaken for a title.
fn first_md_heading(md: &str) -> Option<String> {
    for line in md.lines() {
        let t = line.trim_start();
        if let Some(h) = t.strip_prefix("# ") {
            let h = h.trim();
            if !h.is_empty() {
                return Some(h.to_string());
            }
        }
        if !t.is_empty() && !t.starts_with('#') {
            break;
        }
    }
    None
}

/// Find importable files one level under `root` (with byte size) for the Shelf
/// import list; depth 1 so we don't descend into existing project dirs.
pub fn find_importable_files(root: &Path) -> Vec<(PathBuf, u64)> {
    crate::document_import::importable_files(root)
}

pub fn find_unimported_epubs(root: &Path) -> Vec<(PathBuf, u64)> {
    find_importable_files(root)
        .into_iter()
        .filter(|(path, _)| crate::document_import::is_epub_path(path))
        .collect()
}

/// Resting lifecycle status from disk: `Done` when translated/ is non-empty (or,
/// for `ImageOnly`, merely present), else `Pending`. When the pipeline recorded
/// the expected chunk total (`<!-- honya:chunks-total N -->`), a file missing
/// chunks is `Partial` (run stopped or failed mid-chapter) instead of `Done`.
/// Files without that marker predate it; for them disk can't tell "mid-run"
/// from "finished", so non-empty still reads as `Done`.
pub fn derive_status(vol_dir: &Path, chapter: u32, kind: ChapterKind) -> ChapterStatus {
    let translated = vol_dir
        .join("translated")
        .join(format!("ch_{:03}.md", chapter));
    let text = std::fs::read_to_string(&translated).unwrap_or_default();
    let scan = super::translation::scan_chapter_markers(&text);
    derive_status_from_scan(kind, translated.is_file(), &text, &scan)
}

fn derive_status_from_scan(
    kind: ChapterKind,
    translated_is_file: bool,
    text: &str,
    scan: &super::translation::ChapterScan,
) -> ChapterStatus {
    if matches!(kind, ChapterKind::ImageOnly) {
        return if translated_is_file {
            ChapterStatus::Done
        } else {
            ChapterStatus::Pending
        };
    }
    if text.trim().is_empty() {
        return ChapterStatus::Pending;
    }
    if let Some(total) = scan.total
        && !(0..total).all(|i| scan.committed.contains(&i))
    {
        return if scan.committed.is_empty() {
            ChapterStatus::Pending
        } else {
            ChapterStatus::Partial
        };
    }
    if scan.has_review_needed {
        ChapterStatus::NeedsReview
    } else {
        ChapterStatus::Done
    }
}

/// Best-effort source-segment count: non-empty lines of the raw markdown.
fn count_segments(raw_md: &str) -> u32 {
    raw_md.lines().filter(|l| !l.trim().is_empty()).count() as u32
}

/// Parse `Vol_07` → `7`.
fn parse_vol_number(name: &str) -> Option<u32> {
    let rest = name.strip_prefix("Vol_")?;
    rest.parse::<u32>().ok()
}

/// Parse `ch_003.md` → `3`.
fn parse_chapter_number(name: Option<&str>) -> Option<u32> {
    let name = name?;
    let stem = name.strip_suffix(".md")?;
    let num = stem.strip_prefix("ch_")?;
    num.parse::<u32>().ok()
}

/// True for a `.md` path (extension case-insensitive, U14 free names).
fn is_md_name(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.to_str().is_some_and(|e| e.eq_ignore_ascii_case("md")))
}

/// First `.md` file directly inside `dir` in natural name order (U14
/// chapter-folder layout: `Kapitel 1/text.md`).
fn first_md_in(dir: &Path) -> Option<PathBuf> {
    let mut names: Vec<PathBuf> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if path.is_file() && is_md_name(&path) && !name.starts_with('.') {
                names.push(path);
            }
        }
    }
    names.sort_by(|a, b| {
        natural_cmp(
            a.file_name().and_then(|n| n.to_str()).unwrap_or(""),
            b.file_name().and_then(|n| n.to_str()).unwrap_or(""),
        )
    });
    names.into_iter().next()
}

/// A free-named dir counts as a volume when it carries chapter material:
/// a `raw/` subdir, `VOLUME.md`, direct `.md` files, or chapter subdirs.
fn looks_like_volume(dir: &Path) -> bool {
    if dir.join("raw").is_dir() || dir.join("VOLUME.md").is_file() {
        return true;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() && is_md_name(&path) {
            return true;
        }
        if path.is_dir() && first_md_in(&path).is_some() {
            return true;
        }
    }
    false
}

/// Translated counterpart for display-status derivation: the same file
/// name under `translated/`, else the legacy `ch_NNN.md`, else (chapter
/// folders) the folder name under `translated/`. First existing wins;
/// legacy chapters resolve to exactly their old path (both names equal).
fn translated_candidate(
    vol_dir: &Path,
    raw_path: &Path,
    folder: Option<&Path>,
    number: u32,
) -> PathBuf {
    let tr_dir = vol_dir.join("translated");
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(name) = raw_path.file_name() {
        candidates.push(tr_dir.join(name));
    }
    candidates.push(tr_dir.join(format!("ch_{number:03}.md")));
    if let Some(folder) = folder
        && let Some(name) = folder.file_name()
    {
        candidates.push(tr_dir.join(format!("{}.md", name.to_string_lossy())));
    }
    candidates
        .iter()
        .find(|p| p.is_file())
        .cloned()
        .unwrap_or_else(|| candidates.into_iter().next().expect("legacy candidate"))
}

/// First ASCII digit run (≤6 digits) in a free name: `Kapitel 12` → 12,
/// `chapter-01` → 1. Longer runs (years-as-names aside) are not chapter
/// numbers and yield `None` (the caller assigns sequentially instead).
fn first_number_in(name: &str) -> Option<u32> {
    let mut run = String::new();
    for ch in name.chars() {
        if ch.is_ascii_digit() {
            run.push(ch);
        } else if !run.is_empty() {
            break;
        }
    }
    if run.is_empty() || run.len() > 6 {
        None
    } else {
        run.parse().ok()
    }
}

/// Assign unique numbers aligned with `items`: extracted numbers claim
/// first (in natural name order, duplicates bump to the sequential pool),
/// unnumbered entries take the smallest unused positive number in
/// natural order. Pure-legacy inputs keep their parsed numbers exactly.
fn assign_numbers(items: &[(&str, Option<u32>)]) -> Vec<u32> {
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by(|&a, &b| natural_cmp(items[a].0, items[b].0).then_with(|| a.cmp(&b)));
    let mut used: HashSet<u32> = HashSet::new();
    let mut out = vec![0u32; items.len()];
    for &i in &order {
        if let Some(n) = items[i].1
            && used.insert(n)
        {
            out[i] = n;
        }
    }
    let mut next = 1u32;
    for &i in &order {
        if out[i] == 0 {
            while used.contains(&next) {
                next += 1;
            }
            out[i] = next;
            used.insert(next);
        }
    }
    out
}

/// Natural (lexicographic-numeric) ordering: digit runs compare by value
/// (`Kapitel 2` < `Kapitel 10`), other chars case-insensitively; the
/// plain string compare breaks remaining ties (`01` vs `1`).
fn natural_cmp(a: &str, b: &str) -> Ordering {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let (mut i, mut j) = (0usize, 0usize);
    while i < a.len() && j < b.len() {
        if a[i].is_ascii_digit() && b[j].is_ascii_digit() {
            let (si, mut ei) = (i, i);
            while ei < a.len() && a[ei].is_ascii_digit() {
                ei += 1;
            }
            let (sj, mut ej) = (j, j);
            while ej < b.len() && b[ej].is_ascii_digit() {
                ej += 1;
            }
            let na: String = a[si..ei].iter().filter(|c| **c != '0').collect();
            let nb: String = b[sj..ej].iter().filter(|c| **c != '0').collect();
            let ord = na.len().cmp(&nb.len()).then_with(|| na.cmp(&nb));
            if ord != Ordering::Equal {
                return ord;
            }
            i = ei;
            j = ej;
        } else {
            let ca = a[i].to_lowercase().next().unwrap_or(a[i]);
            let cb = b[j].to_lowercase().next().unwrap_or(b[j]);
            if ca != cb {
                return ca.cmp(&cb);
            }
            i += 1;
            j += 1;
        }
    }
    (a.len() - i).cmp(&(b.len() - j)).then_with(|| {
        a.iter()
            .collect::<String>()
            .cmp(&b.iter().collect::<String>())
    })
}

/// Read the project title from PROJECT.md's first `# ` heading.
fn read_project_title(dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(dir.join("PROJECT.md")).ok()?;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if let Some(title) = trimmed.strip_prefix("# ") {
            let title = title.trim();
            if !title.is_empty() {
                return Some(title.to_string());
            }
        }
    }
    None
}

/// Read a volume label from VOLUME.md's running recap header
/// (`{volume word}: ...`, e.g. `เล่ม: ...` / `Band: ...` — W3 seed label in
/// the project's target language; the legacy TH/EN prefixes stay accepted).
fn read_volume_label(vol_dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(vol_dir.join("VOLUME.md")).ok()?;
    let mut prefixes: Vec<String> = crate::model::TargetLanguage::ALL
        .iter()
        .map(|l| format!("{}:", crate::model::export_labels_for(l.code()).volume))
        .collect();
    prefixes.push("Volume:".to_string());
    for line in text.lines() {
        let trimmed = line.trim();
        for prefix in &prefixes {
            if let Some(label) = trimmed.strip_prefix(prefix.as_str()) {
                let label = label.trim();
                if !label.is_empty() {
                    return Some(label.to_string());
                }
            }
        }
    }
    None
}

/// Filesystem created/modified times for a directory, as UTC datetimes.
fn dir_times(dir: &Path) -> (Option<DateTime<Utc>>, Option<DateTime<Utc>>) {
    let meta = match std::fs::metadata(dir) {
        Ok(m) => m,
        Err(_) => return (None, None),
    };
    let created = meta.created().ok().map(DateTime::<Utc>::from);
    let touched = meta.modified().ok().map(DateTime::<Utc>::from);
    (created, touched)
}

/// Modified time of a file as a UTC datetime, if it exists.
fn file_modified(path: &Path) -> Option<DateTime<Utc>> {
    let meta = std::fs::metadata(path).ok()?;
    meta.modified().ok().map(DateTime::<Utc>::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ModelSet, TargetLanguage};
    use crate::workspace::translation::REVIEW_NEEDED_MARKER;

    #[test]
    fn scan_reads_the_language_stored_by_each_project() {
        let base = std::env::temp_dir().join(format!("shoya_scan_language_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let project_dir = base.join("english-project");
        crate::workspace::scaffold::create_project_for_language(
            &project_dir,
            "夜の影",
            &ModelSet::default(),
            1,
            TargetLanguage::English,
        )
        .unwrap();

        let project = scan_one_project(&project_dir).unwrap();
        assert_eq!(project.target_language, TargetLanguage::English);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn scan_defaults_projects_without_a_language_to_thai() {
        let base =
            std::env::temp_dir().join(format!("shoya_scan_legacy_language_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let project_dir = base.join("legacy-project");
        let project_md = project_dir.join("PROJECT.md");
        data_block::write_with_data(
            &project_md,
            "# Legacy Project",
            &serde_json::json!({
                "title": "Legacy Project",
                "created": "2025-01-01",
                "models": ModelSet::default()
            }),
        )
        .unwrap();

        let project = scan_one_project(&project_dir).unwrap();
        assert_eq!(project.target_language, TargetLanguage::Thai);

        let _ = std::fs::remove_dir_all(&base);
    }

    /// Resting status from disk distinguishes a clean translation from one that
    /// carries the review-needed marker, so a `NeedsReview` chapter stays flagged
    /// across a project re-scan instead of reverting to `Done`.
    #[test]
    fn derive_status_flags_review_needed_marker() {
        let base = std::env::temp_dir().join(format!("shoya_scan_status_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let tdir = base.join("translated");
        std::fs::create_dir_all(&tdir).unwrap();

        // Plain committed content → Done.
        std::fs::write(tdir.join("ch_001.md"), "<!-- honya:chunk 0 -->\nเนื้อหา\n").unwrap();
        assert_eq!(
            derive_status(&base, 1, ChapterKind::Prose),
            ChapterStatus::Done
        );

        // Carries the review-needed marker → NeedsReview.
        std::fs::write(
            tdir.join("ch_002.md"),
            format!("<!-- honya:chunk 0 -->\n{REVIEW_NEEDED_MARKER}\nเนื้อหา\n"),
        )
        .unwrap();
        assert_eq!(
            derive_status(&base, 2, ChapterKind::Prose),
            ChapterStatus::NeedsReview
        );

        // Absent translated file → Pending.
        assert_eq!(
            derive_status(&base, 3, ChapterKind::Prose),
            ChapterStatus::Pending
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    /// A chapter whose run stopped or failed mid-way must not read back as Done:
    /// the recorded chunk total exposes the missing chunks as `Partial`.
    #[test]
    fn derive_status_detects_partial_translation() {
        let base = std::env::temp_dir().join(format!("shoya_scan_partial_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let tdir = base.join("translated");
        std::fs::create_dir_all(&tdir).unwrap();

        // 2 of 4 chunks committed → Partial (the old behavior wrongly said Done).
        std::fs::write(
            tdir.join("ch_001.md"),
            "<!-- honya:chunks-total 4 -->\n\n<!-- honya:chunk 0 -->\nหนึ่ง\n\n<!-- honya:chunk 1 -->\nสอง\n",
        )
        .unwrap();
        assert_eq!(
            derive_status(&base, 1, ChapterKind::Prose),
            ChapterStatus::Partial
        );

        // All chunks committed → Done.
        std::fs::write(
            tdir.join("ch_002.md"),
            "<!-- honya:chunks-total 2 -->\n\n<!-- honya:chunk 0 -->\nหนึ่ง\n\n<!-- honya:chunk 1 -->\nสอง\n",
        )
        .unwrap();
        assert_eq!(
            derive_status(&base, 2, ChapterKind::Prose),
            ChapterStatus::Done
        );

        // Complete but carrying a review-needed chunk → NeedsReview still wins.
        std::fs::write(
            tdir.join("ch_003.md"),
            format!(
                "<!-- honya:chunks-total 1 -->\n\n<!-- honya:chunk 0 -->\n{REVIEW_NEEDED_MARKER}\nเนื้อหา\n"
            ),
        )
        .unwrap();
        assert_eq!(
            derive_status(&base, 3, ChapterKind::Prose),
            ChapterStatus::NeedsReview
        );

        // Only the header marker landed (stopped before the first commit) → Pending.
        std::fs::write(tdir.join("ch_004.md"), "<!-- honya:chunks-total 3 -->\n").unwrap();
        assert_eq!(
            derive_status(&base, 4, ChapterKind::Prose),
            ChapterStatus::Pending
        );

        // The recorded total also surfaces as the chapter's resting chunk progress.
        let text1 = std::fs::read_to_string(tdir.join("ch_001.md")).unwrap();
        assert_eq!(
            crate::workspace::translation::scan_chapter_markers(&text1).total,
            Some(4)
        );
        let missing = std::fs::read_to_string(tdir.join("ch_099.md")).unwrap_or_default();
        assert_eq!(
            crate::workspace::translation::scan_chapter_markers(&missing).total,
            None
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn legacy_volume_without_spine_map_scans_to_empty_hrefs() {
        let base = std::env::temp_dir().join(format!("shoya_scan_spine_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let vol_dir = base.join("Vol_01");
        std::fs::create_dir_all(vol_dir.join("raw")).unwrap();
        std::fs::write(vol_dir.join("raw").join("ch_001.md"), "# Title\n\nbody\n").unwrap();
        // VOLUME.md without the chapter_spine field (old project layout).
        std::fs::write(
            vol_dir.join("VOLUME.md"),
            "# Vol\n\n<!-- honya:data {\"synopsis_raw\":\"\"} honya:data -->",
        )
        .unwrap();

        assert!(!vol_dir.join("original.epub").exists());
        let vol_data =
            crate::workspace::volume::load(&crate::workspace::Workspace::new(base.clone(), 1));
        let chapters = scan_chapters(&vol_dir, &vol_data);
        assert_eq!(chapters.len(), 1);
        assert!(chapters[0].spine_hrefs.is_empty());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn spine_map_from_volume_data_reaches_chapters() {
        let base = std::env::temp_dir().join(format!("shoya_scan_spine2_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let vol_dir = base.join("Vol_01");
        std::fs::create_dir_all(vol_dir.join("raw")).unwrap();
        std::fs::write(vol_dir.join("raw").join("ch_001.md"), "# Title\n\nbody\n").unwrap();
        std::fs::write(
            vol_dir.join("VOLUME.md"),
            "# Vol\n\n<!-- honya:data {\"synopsis_raw\":\"\",\"chapter_spine\":{\"1\":[\"OEBPS/Text/ch1.xhtml\"]}} honya:data -->",
        )
        .unwrap();

        let vol_data =
            crate::workspace::volume::load(&crate::workspace::Workspace::new(base.clone(), 1));
        let chapters = scan_chapters(&vol_dir, &vol_data);
        assert_eq!(chapters.len(), 1);
        assert_eq!(
            chapters[0].spine_hrefs,
            vec!["OEBPS/Text/ch1.xhtml".to_string()]
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn chapter_memo_serves_repeats_and_invalidates_on_write() {
        let base = std::env::temp_dir().join(format!("shoya_scan_memo_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let vol_dir = base.join("Vol_01");
        std::fs::create_dir_all(vol_dir.join("raw")).unwrap();
        std::fs::create_dir_all(vol_dir.join("translated")).unwrap();
        std::fs::write(vol_dir.join("raw").join("ch_001.md"), "# Title\n\nbody\n").unwrap();
        std::fs::write(vol_dir.join("translated").join("ch_001.md"), "แปลแล้ว\n").unwrap();
        std::fs::write(
            vol_dir.join("VOLUME.md"),
            "# Vol\n\n<!-- honya:data {\"synopsis_raw\":\"\"} honya:data -->",
        )
        .unwrap();

        let vol_data =
            crate::workspace::volume::load(&crate::workspace::Workspace::new(base.clone(), 1));
        let first = scan_chapters(&vol_dir, &vol_data);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].total_chunks, 0);
        // Repeat with unchanged files: identical result (served from the memo).
        let second = scan_chapters(&vol_dir, &vol_data);
        assert_eq!(second[0].title, first[0].title);
        assert_eq!(second[0].status, first[0].status);
        // Rewrite the translation with chunk markers (different size): the
        // memo must invalidate and the new state must surface.
        std::fs::write(
            vol_dir.join("translated").join("ch_001.md"),
            "<!-- honya:chunks-total 2 -->\n<!-- honya:chunk 0 -->\nแปลแล้ว\n",
        )
        .unwrap();
        let third = scan_chapters(&vol_dir, &vol_data);
        assert_eq!(third[0].total_chunks, 2);
        assert_eq!(third[0].committed_chunks, 1);

        let _ = std::fs::remove_dir_all(&base);
    }

    fn write_md(path: &std::path::Path, heading: &str) {
        std::fs::create_dir_all(path.parent().expect("parent")).unwrap();
        std::fs::write(path, format!("# {heading}\n\nbody text\n")).unwrap();
    }

    /// U14: legacy `Vol_NN/raw/ch_NNN.md` projects scan with unchanged
    /// numbers (gaps preserved, no renumbering) and order.
    #[test]
    fn legacy_vol_chapter_fixture_keeps_parsed_numbers_and_order() {
        let base =
            std::env::temp_dir().join(format!("shoya_scan_legacy_u14_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        for vol in [2u32, 5] {
            let dir = base.join(format!("Vol_{vol:02}"));
            write_md(&dir.join("raw/ch_010.md"), "Zehn");
            write_md(&dir.join("raw/ch_002.md"), "Zwei");
            write_md(&dir.join("raw/ch_001.md"), "Eins");
        }
        let volumes = scan_volumes(&base);
        let numbers: Vec<u32> = volumes.iter().map(|v| v.number).collect();
        assert_eq!(numbers, vec![2, 5], "legacy volume numbers unchanged");
        let chapters = &volumes[0].chapters;
        let got: Vec<(u32, &str)> = chapters
            .iter()
            .map(|c| (c.number, c.title.as_str()))
            .collect();
        assert_eq!(got, vec![(1, "Eins"), (2, "Zwei"), (10, "Zehn")]);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// U14: free `.md` names in `raw/` are discovered in natural numeric
    /// order (2 before 10), unnumbered names take the next free number.
    #[test]
    fn free_chapter_filenames_discover_in_natural_order() {
        let base =
            std::env::temp_dir().join(format!("shoya_scan_free_files_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let vol = base.join("Roman");
        write_md(&vol.join("raw/Kapitel 10.md"), "Zehn");
        write_md(&vol.join("raw/Kapitel 2.md"), "Zwei");
        write_md(&vol.join("raw/Kapitel 1.md"), "Eins");
        let chapters = scan_chapters(&vol, &VolumeData::default());
        let got: Vec<(u32, &str)> = chapters
            .iter()
            .map(|c| (c.number, c.title.as_str()))
            .collect();
        assert_eq!(
            got,
            vec![(1, "Eins"), (2, "Zwei"), (10, "Zehn")],
            "natural order, not lexicographic"
        );

        // Unnumbered-only names order naturally and number sequentially.
        let vol2 = base.join("Notizen");
        write_md(&vol2.join("raw/Beta.md"), "Beta");
        write_md(&vol2.join("raw/Alpha.md"), "Alpha");
        let chapters = scan_chapters(&vol2, &VolumeData::default());
        let got: Vec<(u32, &str)> = chapters
            .iter()
            .map(|c| (c.number, c.title.as_str()))
            .collect();
        assert_eq!(got, vec![(1, "Alpha"), (2, "Beta")]);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// U14: chapter folders (`Kapitel N/…md`) and free volume dirs are
    /// discovered; dotdirs and `images/` are not volumes.
    #[test]
    fn chapter_folders_and_free_volume_dirs_discover() {
        let base =
            std::env::temp_dir().join(format!("shoya_scan_free_dirs_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let proj = base.join("projekt");
        write_md(&proj.join("Band 10/Kapitel 1/text.md"), "Band10Kap1");
        write_md(&proj.join("Band 2/Kapitel 10/text.md"), "Zehn");
        write_md(&proj.join("Band 2/Kapitel 2/text.md"), "Zwei");
        write_md(&proj.join("Band 2/Kapitel 1/text.md"), "Eins");
        write_md(&proj.join("Band 1/raw/ch_001.md"), "Band1Kap1");
        write_md(&proj.join(".hidden/raw/ch_001.md"), "hidden");
        std::fs::create_dir_all(proj.join("images")).unwrap();
        std::fs::write(proj.join("images/bild.md"), "kein Kapitel").unwrap();

        let volumes = scan_volumes(&proj);
        let numbers: Vec<u32> = volumes.iter().map(|v| v.number).collect();
        assert_eq!(
            numbers,
            vec![1, 2, 10],
            "free volume dirs by embedded number"
        );
        let band2 = &volumes[1];
        let got: Vec<(u32, &str)> = band2
            .chapters
            .iter()
            .map(|c| (c.number, c.title.as_str()))
            .collect();
        assert_eq!(
            got,
            vec![(1, "Eins"), (2, "Zwei"), (10, "Zehn")],
            "chapter folders in natural order"
        );

        // Direct .md files in a flat volume dir (no raw/, no folders).
        let flat = base.join("Flach");
        write_md(&flat.join("02-zweiter.md"), "Zweit");
        write_md(&flat.join("01-erster.md"), "Erst");
        write_md(&flat.join("VOLUME.md"), "Metadaten");
        let chapters = scan_chapters(&flat, &VolumeData::default());
        let got: Vec<(u32, &str)> = chapters
            .iter()
            .map(|c| (c.number, c.title.as_str()))
            .collect();
        assert_eq!(
            got,
            vec![(1, "Erst"), (2, "Zweit")],
            "direct files; VOLUME.md is metadata, not a chapter"
        );
        let _ = std::fs::remove_dir_all(&base);
    }
}
