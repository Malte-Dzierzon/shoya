//! Discover projects/volumes/chapters on disk for the Shelf and Project screens.
//! A project is a dir with a `PROJECT.md`; volumes are `Vol_NN` subdirs; chapters
//! are `raw/ch_NNN.md` with status from the matching `translated/ch_NNN.md`.
//! All functions are sync (std::fs + walkdir) so they stay usable from render paths.

use std::collections::HashMap;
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
    let literary_profile = super::scaffold::read_literary_profile(dir);

    Some(Project {
        id,
        dir: dir.to_path_buf(),
        title,
        translated_title,
        target_language,
        source_language,
        literary_profile,
        created,
        touched,
        volumes,
        models: None,
    })
}

/// Discover `Vol_NN` volumes under a project directory, ascending by number.
pub fn scan_volumes(project_dir: &Path) -> Vec<Volume> {
    let mut volumes = Vec::new();
    let entries = match std::fs::read_dir(project_dir) {
        Ok(e) => e,
        Err(_) => return volumes,
    };

    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let name = match dir.file_name().and_then(|n| n.to_str()) {
            Some(n) => n,
            None => continue,
        };
        let number = match parse_vol_number(name) {
            Some(n) => n,
            None => continue,
        };

        // VOLUME.md's data block carries the persisted per-chapter usage totals.
        let vol_data: VolumeData = data_block::read_data_block(&dir.join("VOLUME.md"));
        let chapters = scan_chapters(&dir, &vol_data);
        let label = read_volume_label(&dir);
        volumes.push(Volume {
            number,
            dir,
            label,
            chapters,
        });
    }

    volumes.sort_by_key(|v| v.number);
    volumes
}

/// Discover chapters from `raw/ch_NNN.md`, ascending. Title defaults to
/// "Chapter NNN" since the EPUB TOC title is not persisted on disk. `vol_data`
/// supplies each chapter's persisted lifetime usage.
pub fn scan_chapters(vol_dir: &Path, vol_data: &VolumeData) -> Vec<Chapter> {
    let raw_dir = vol_dir.join("raw");
    let mut numbers: Vec<u32> = Vec::new();

    if let Ok(entries) = std::fs::read_dir(&raw_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            if let Some(n) = parse_chapter_number(path.file_name().and_then(|n| n.to_str())) {
                numbers.push(n);
            }
        }
    }

    numbers.sort_unstable();
    numbers.dedup();

    numbers
        .into_iter()
        .map(|number| {
            let raw_path = vol_dir.join("raw").join(format!("ch_{number:03}.md"));
            let tr_path = vol_dir
                .join("translated")
                .join(format!("ch_{number:03}.md"));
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

/// Read a volume label from VOLUME.md's running recap header (`เล่ม: ...`).
fn read_volume_label(vol_dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(vol_dir.join("VOLUME.md")).ok()?;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(label) = trimmed.strip_prefix("เล่ม:") {
            let label = label.trim();
            if !label.is_empty() {
                return Some(label.to_string());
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
}
