//! Read/update VOLUME.md. The data block is the full `VolumeData` JSON; the
//! Markdown body above it is re-rendered from that payload on every write.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};

use super::cell;
use crate::model::{
    ChapterRun, ContinuityNote, ReaderAnnotation, ReaderBookmark, RunHistoryEntry,
    RunHistoryStatus, StyleExample, UsageStats, VolumeData,
};
use crate::workspace::Workspace;
use crate::workspace::io::data_block;

/// Load the volume metadata (defaults when VOLUME.md is absent/empty).
pub fn load(ws: &Workspace) -> VolumeData {
    data_block::read_data_block(&ws.volume_md())
}

/// Set the volume synopsis (raw source + Thai translation) and persist.
pub fn set_synopsis(ws: &Workspace, raw: &str, translated: &str) -> std::io::Result<()> {
    let mut data = load(ws);
    data.synopsis_raw = raw.trim().to_string();
    data.translated_synopsis = translated.trim().to_string();
    write(ws, &data)
}

/// Replace source-file metadata discovered during import and persist.
pub fn set_source_metadata(
    ws: &Workspace,
    metadata: BTreeMap<String, String>,
) -> std::io::Result<()> {
    if metadata.is_empty() {
        return Ok(());
    }
    let mut data = load(ws);
    data.source_metadata = metadata;
    write(ws, &data)
}

/// Mark the pre-extraction pass as done (or not) for this volume and persist.
pub fn set_prepass_done(ws: &Workspace, done: bool) -> std::io::Result<()> {
    let mut data = load(ws);
    data.prepass_done = done;
    write(ws, &data)
}

/// Record the number of prepass attempts spent for this volume and persist
/// (P2 attempted-marker; counts attempts, unlike `set_prepass_done`).
pub fn set_prepass_attempts(ws: &Workspace, attempts: u32) -> std::io::Result<()> {
    let mut data = load(ws);
    data.prepass_attempts = attempts;
    write(ws, &data)
}

/// Merge successfully completed window-extraction hashes (S3 done-cache)
/// into the volume's per-chapter record and persist. Existing hashes are
/// kept; duplicates are not repeated.
///
/// P0/S4 (Q6): the cache is capped at 8192 hashes in total — past the
/// cap the oldest entries (front of each chapter's insertion-ordered
/// vec, chapters in map order) are dropped first, so the newest
/// hashes always remain. Dropping a hash only costs a re-extraction
/// of that window on a later run; correctness is hash-gated either way.
pub fn add_window_scan_done(
    ws: &Workspace,
    done: &BTreeMap<u32, Vec<String>>,
) -> std::io::Result<()> {
    /// Total done-cache hashes retained per volume (S4 growth bound).
    const MAX_WINDOW_SCAN_DONE_HASHES: usize = 8192;
    let mut data = load(ws);
    for (chapter, hashes) in done {
        let entry = data
            .window_scan_done
            .entry(chapter.to_string())
            .or_default();
        for hash in hashes {
            if !entry.contains(hash) {
                entry.push(hash.clone());
            }
        }
    }
    let mut total: usize = data.window_scan_done.values().map(Vec::len).sum();
    if total > MAX_WINDOW_SCAN_DONE_HASHES {
        for entry in data.window_scan_done.values_mut() {
            if total <= MAX_WINDOW_SCAN_DONE_HASHES {
                break;
            }
            let excess = entry.len().min(total - MAX_WINDOW_SCAN_DONE_HASHES);
            entry.drain(0..excess);
            total -= excess;
        }
        data.window_scan_done.retain(|_, hashes| !hashes.is_empty());
    }
    write(ws, &data)
}

/// Record the raw-chapter fingerprint of the last clean volume scan
/// (S4) and persist.
pub fn set_volume_scan_fingerprint(ws: &Workspace, fingerprint: &str) -> std::io::Result<()> {
    let mut data = load(ws);
    data.volume_scan_fingerprint = fingerprint.to_string();
    write(ws, &data)
}

/// Merge freshly-extracted style exemplars into the volume's set (de-duplicated on
/// the JP side, capped) and persist. Hand-edited entries are preserved.
pub fn add_style_examples(ws: &Workspace, examples: Vec<StyleExample>) -> std::io::Result<()> {
    const MAX_STYLE_EXAMPLES: usize = 6;
    let mut data = load(ws);
    for ex in examples {
        let jp = ex.jp.trim();
        let translated = ex.translated_text.trim();
        if jp.is_empty() || translated.is_empty() {
            continue;
        }
        if data.style_examples.iter().any(|e| e.jp.trim() == jp) {
            continue;
        }
        data.style_examples.push(StyleExample {
            jp: jp.to_string(),
            translated_text: translated.to_string(),
            note: ex.note.filter(|n| !n.trim().is_empty()),
        });
    }
    data.style_examples.truncate(MAX_STYLE_EXAMPLES);
    write(ws, &data)
}

/// Replace the running recap and persist.
pub fn set_recap(ws: &Workspace, recap: &str) -> std::io::Result<()> {
    let mut data = load(ws);
    data.running_recap = recap.trim().to_string();
    write(ws, &data)
}

/// Set (or overwrite) a single chapter's one-line summary and persist.
pub fn set_chapter_summary(ws: &Workspace, chapter: u32, summary: &str) -> std::io::Result<()> {
    let mut data = load(ws);
    data.chapters
        .insert(chapter.to_string(), summary.trim().to_string());
    write(ws, &data)
}

/// Replace the per-chapter spine map (chapter number -> spine hrefs) and
/// persist. Stored per volume because one project can hold several EPUBs.
pub fn set_chapter_spine(
    ws: &Workspace,
    map: BTreeMap<String, Vec<String>>,
) -> std::io::Result<()> {
    let mut data = load(ws);
    data.chapter_spine = map;
    write(ws, &data)
}

/// Append a continuity note and persist.
pub fn add_note(ws: &Workspace, note: ContinuityNote) -> std::io::Result<()> {
    let mut data = load(ws);
    data.notes.push(note);
    write(ws, &data)
}

/// Append a human Reader annotation and persist. Empty notes are ignored so an
/// accidental Enter in the editor never dirties VOLUME.md.
pub fn add_reader_annotation(
    ws: &Workspace,
    mut annotation: ReaderAnnotation,
) -> std::io::Result<()> {
    let note = annotation.note.trim();
    if note.is_empty() {
        return Ok(());
    }
    annotation.note = note.to_string();
    annotation.line = annotation.line.max(1);

    let mut data = load(ws);
    data.annotations.push(annotation);
    write(ws, &data)
}

/// Return this chapter's Reader annotations in stable on-page order.
pub fn reader_annotations(ws: &Workspace, chapter: u32) -> Vec<ReaderAnnotation> {
    let mut annotations: Vec<ReaderAnnotation> = load(ws)
        .annotations
        .into_iter()
        .filter(|annotation| annotation.chapter == chapter)
        .collect();
    annotations.sort_by_key(|annotation| (annotation.line, annotation.created_at));
    annotations
}

/// Toggle a navigation bookmark at `chapter`/`line`: remove an existing bookmark on
/// that exact line, otherwise add one. Returns `true` when a bookmark was added,
/// `false` when one was removed — the caller surfaces the right toast. The `line` is
/// normalized to 1-based to match annotation anchoring.
pub fn toggle_reader_bookmark(
    ws: &Workspace,
    chapter: u32,
    line: u32,
    label: &str,
) -> std::io::Result<bool> {
    let line = line.max(1);
    let mut data = load(ws);
    if let Some(pos) = data
        .bookmarks
        .iter()
        .position(|b| b.chapter == chapter && b.line == line)
    {
        data.bookmarks.remove(pos);
        write(ws, &data)?;
        return Ok(false);
    }
    data.bookmarks.push(ReaderBookmark {
        chapter,
        line,
        label: label.trim().to_string(),
        created_at: Some(Utc::now()),
    });
    write(ws, &data)?;
    Ok(true)
}

/// Return every bookmark in the volume, sorted by (chapter, line) for the picker.
pub fn reader_bookmarks(ws: &Workspace) -> Vec<ReaderBookmark> {
    let mut bookmarks = load(ws).bookmarks;
    bookmarks.sort_by_key(|b| (b.chapter, b.line, b.created_at));
    bookmarks
}

/// Add one run's usage `delta` to a chapter's cumulative lifetime total and
/// persist. The volume total is the sum over all chapters; the project total is
/// the sum over all volumes — neither is stored separately, so they never drift.
pub fn add_chapter_usage(ws: &Workspace, chapter: u32, delta: &UsageStats) -> std::io::Result<()> {
    let mut data = load(ws);
    data.chapter_usage
        .entry(chapter.to_string())
        .or_default()
        .add(delta);
    write(ws, &data)
}

/// Keep at most this many durable run rows. The newest rows are retained; older
/// entries are already reflected in the cumulative chapter usage totals.
const MAX_RUN_HISTORY: usize = 100;

/// Upsert a `running` history row when a translation run starts (or resumes from
/// an older checkpoint whose row is missing). The row shares its id with the
/// crash-recovery checkpoint.
pub fn record_run_started(ws: &Workspace, run: RunHistoryEntry) -> std::io::Result<()> {
    let mut data = load(ws);
    if let Some(existing) = data.run_history.iter_mut().find(|r| r.id == run.id) {
        existing.status = RunHistoryStatus::Running;
        existing.finished_at = None;
        existing.chapters = run.chapters;
        if existing.honya_version.trim().is_empty() {
            existing.honya_version = run.honya_version;
        }
    } else {
        data.run_history.push(run);
    }
    trim_run_history(&mut data.run_history);
    write(ws, &data)
}

/// Terminal summary used to close out a durable run-history row.
pub struct RunHistoryFinish {
    pub status: RunHistoryStatus,
    pub finished_at: DateTime<Utc>,
    /// Chapter queue for fallback rows (for example a crash between checkpoint
    /// write and run-history start write).
    pub chapters: Vec<u32>,
    pub chapters_done: u32,
    pub chapters_failed: u32,
    pub chapters_need_review: u32,
    pub usage: UsageStats,
}

/// Finalize a run-history row when the pipeline reports its terminal summary.
pub fn record_run_finished(
    ws: &Workspace,
    run_id: &str,
    finish: RunHistoryFinish,
) -> std::io::Result<()> {
    let mut data = load(ws);
    if let Some(existing) = data.run_history.iter_mut().find(|r| r.id == run_id) {
        existing.finished_at = Some(finish.finished_at);
        existing.status = finish.status;
        if existing.chapters.is_empty() && !finish.chapters.is_empty() {
            existing.chapters = finish.chapters;
        }
        existing.chapters_done = finish.chapters_done;
        existing.chapters_failed = finish.chapters_failed;
        existing.chapters_need_review = finish.chapters_need_review;
        // Recovery cleanup may not know the final run total; do not erase a
        // nonzero value if a future progress writer already populated it.
        if !finish.usage.is_zero() || existing.usage.is_zero() {
            existing.usage = finish.usage;
        }
    } else {
        data.run_history.push(RunHistoryEntry {
            id: run_id.to_string(),
            started_at: finish.finished_at,
            finished_at: Some(finish.finished_at),
            status: finish.status,
            chapters: finish.chapters,
            chapters_done: finish.chapters_done,
            chapters_failed: finish.chapters_failed,
            chapters_need_review: finish.chapters_need_review,
            usage: finish.usage,
            honya_version: crate::update::current_version().to_string(),
        });
    }
    trim_run_history(&mut data.run_history);
    write(ws, &data)
}

/// Mark an interrupted run as intentionally abandoned when the user chooses
/// "discard" in the recovery prompt.
pub fn record_run_discarded(ws: &Workspace, run_id: &str) -> std::io::Result<()> {
    let mut data = load(ws);
    if let Some(existing) = data.run_history.iter_mut().find(|r| r.id == run_id) {
        existing.finished_at = Some(Utc::now());
        existing.status = RunHistoryStatus::Discarded;
        write(ws, &data)
    } else {
        Ok(())
    }
}

fn trim_run_history(history: &mut Vec<RunHistoryEntry>) {
    if history.len() > MAX_RUN_HISTORY {
        let overflow = history.len() - MAX_RUN_HISTORY;
        history.drain(0..overflow);
    }
}

/// Per-chapter run records (for rerun comparison) retained per chapter. Older
/// versions' archived Thai is deleted when trimmed.
const MAX_RUNS_PER_CHAPTER: usize = 5;

/// Append a finished chapter's per-run record (cost / QA / glossary deltas) and
/// persist. Trims to the most recent `MAX_RUNS_PER_CHAPTER` per chapter, deleting
/// the archived Thai of any run that falls off the back.
pub fn record_chapter_run(ws: &Workspace, run: ChapterRun) -> std::io::Result<()> {
    let mut data = load(ws);
    data.chapter_runs.push(run);
    trim_chapter_runs(ws, &mut data);
    write(ws, &data)
}

/// This chapter's run records, oldest → newest. The newest record without an
/// `archived` path is the live version; the newest record *with* one points at the
/// most recently displaced version, which the Reader diffs against.
pub fn chapter_runs(ws: &Workspace, chapter: u32) -> Vec<ChapterRun> {
    let mut runs: Vec<ChapterRun> = load(ws)
        .chapter_runs
        .into_iter()
        .filter(|r| r.chapter == chapter)
        .collect();
    runs.sort_by_key(|r| r.finished_at);
    runs
}

/// Best-effort facts about the version being archived, used to synthesize a run
/// record for a translation that predates per-run recording.
pub struct PriorVersion {
    pub finished_at: DateTime<Utc>,
    pub review_needed: u32,
    pub failed: bool,
    pub total_chunks: u32,
    pub committed_chunks: u32,
}

/// Mark that `rel_path` (relative to the volume dir) now holds the archived Thai of
/// a chapter's current, about-to-be-overwritten version. Attaches the path to that
/// version's existing run record; if none exists (a translation made before this
/// feature), synthesizes a `"(prior)"` record so the text diff still works (its
/// per-run cost shows as n/a). Call this right before `reset_chapter`.
pub fn archive_prev_version(
    ws: &Workspace,
    chapter: u32,
    rel_path: &str,
    prior: PriorVersion,
) -> std::io::Result<()> {
    let mut data = load(ws);
    let latest = data
        .chapter_runs
        .iter_mut()
        .filter(|r| r.chapter == chapter && r.archived.is_none())
        .max_by_key(|r| r.finished_at);
    match latest {
        Some(run) => run.archived = Some(rel_path.to_string()),
        None => data.chapter_runs.push(ChapterRun {
            chapter,
            run_id: "(prior)".to_string(),
            finished_at: prior.finished_at,
            usage: UsageStats::default(),
            usage_unknown: true,
            review_needed: prior.review_needed,
            failed: prior.failed,
            total_chunks: prior.total_chunks,
            committed_chunks: prior.committed_chunks,
            glossary_added: Vec::new(),
            glossary_changed: Vec::new(),
            archived: Some(rel_path.to_string()),
        }),
    }
    trim_chapter_runs(ws, &mut data);
    write(ws, &data)
}

/// Keep only the newest [`MAX_RUNS_PER_CHAPTER`] records per chapter, deleting the
/// archived Thai files of the runs that fall off so `reruns/` cannot grow without
/// bound.
fn trim_chapter_runs(ws: &Workspace, data: &mut VolumeData) {
    let mut per_chapter: std::collections::BTreeMap<u32, Vec<usize>> =
        std::collections::BTreeMap::new();
    for (i, r) in data.chapter_runs.iter().enumerate() {
        per_chapter.entry(r.chapter).or_default().push(i);
    }
    let mut remove: std::collections::HashSet<usize> = std::collections::HashSet::new();
    for idxs in per_chapter.values() {
        if idxs.len() > MAX_RUNS_PER_CHAPTER {
            let mut by_age = idxs.clone();
            by_age.sort_by_key(|&i| data.chapter_runs[i].finished_at);
            for &i in by_age.iter().take(idxs.len() - MAX_RUNS_PER_CHAPTER) {
                remove.insert(i);
            }
        }
    }
    if remove.is_empty() {
        return;
    }
    for &i in &remove {
        if let Some(rel) = &data.chapter_runs[i].archived {
            let _ = std::fs::remove_file(ws.vol_rel(rel));
        }
    }
    let kept: Vec<ChapterRun> = std::mem::take(&mut data.chapter_runs)
        .into_iter()
        .enumerate()
        .filter(|(i, _)| !remove.contains(i))
        .map(|(_, r)| r)
        .collect();
    data.chapter_runs = kept;
}

/// One `## title` + table section: `empty_hint` when there are no rows, and
/// no output at all when both rows and hint are absent (the conditional
/// sections). Always ends with the blank separator line.
fn push_table_section(
    out: &mut String,
    title: &str,
    empty_hint: Option<&str>,
    header: &str,
    rows: &[String],
) {
    if rows.is_empty() && empty_hint.is_none() {
        return;
    }
    out.push_str(title);
    if rows.is_empty() {
        out.push_str(empty_hint.unwrap_or_default());
    } else {
        out.push_str(header);
        for row in rows {
            out.push_str(row);
        }
    }
    out.push('\n');
}

/// Chapter-keyed entries sorted by numeric chapter key (non-numeric last).
fn sorted_by_chapter<T>(map: &BTreeMap<String, T>) -> Vec<(&String, &T)> {
    let mut entries: Vec<(&String, &T)> = map.iter().collect();
    entries.sort_by_key(|(k, _)| k.parse::<u64>().unwrap_or(u64::MAX));
    entries
}
/// Render the human-readable Markdown body for VOLUME.md.
pub fn render_body_for_language(
    data: &VolumeData,
    target_language: crate::model::TargetLanguage,
) -> String {
    let labels = crate::model::artifact_labels_for(target_language.code());
    let mut s = String::new();
    s.push_str(&format!("# {}\n\n", labels.volume_title));

    s.push_str(&format!("## {}\n\n", labels.volume_synopsis_heading));
    if data.translated_synopsis.trim().is_empty() && data.synopsis_raw.trim().is_empty() {
        s.push_str(labels.no_synopsis);
        s.push('\n');
    } else {
        if !data.translated_synopsis.trim().is_empty() {
            s.push_str(data.translated_synopsis.trim());
            s.push('\n');
        }
        if !data.synopsis_raw.trim().is_empty() {
            s.push_str(&format!(
                "\n<details><summary>{}</summary>\n\n",
                labels.source_label
            ));
            s.push_str(data.synopsis_raw.trim());
            s.push_str("\n</details>\n");
        }
    }
    s.push('\n');

    let style_rows: Vec<String> = data
        .style_examples
        .iter()
        .map(|ex| {
            format!(
                "| {} | {} | {} |\n",
                cell(&ex.jp),
                cell(&ex.translated_text),
                ex.note
                    .as_deref()
                    .map(cell)
                    .unwrap_or_else(|| "—".to_string()),
            )
        })
        .collect();
    push_table_section(
        &mut s,
        &format!("## {}\n\n", labels.style_examples_heading),
        None,
        &format!(
            "| 日本語 | {} | {} |\n|--------|-----|----------|\n",
            labels.target_column, labels.notes_column
        ),
        &style_rows,
    );

    let source_rows: Vec<String> = data
        .source_metadata
        .iter()
        .map(|(key, value)| format!("| {} | {} |\n", cell(key), cell(value)))
        .collect();
    push_table_section(
        &mut s,
        &format!("## {}\n\n", labels.source_metadata_heading),
        None,
        &format!(
            "| {} | {} |\n|-------|-------|\n",
            labels.field_column, labels.value_column
        ),
        &source_rows,
    );

    s.push_str(&format!("## {}\n\n", labels.running_recap_heading));
    if data.running_recap.trim().is_empty() {
        s.push_str(labels.no_recap);
        s.push('\n');
    } else {
        s.push_str(data.running_recap.trim());
        s.push('\n');
    }
    s.push('\n');

    let summary_rows: Vec<String> = sorted_by_chapter(&data.chapters)
        .iter()
        .map(|(chapter, summary)| format!("| {} | {} |\n", cell(chapter), cell(summary)))
        .collect();
    push_table_section(
        &mut s,
        &format!("## {}\n\n", labels.chapter_summaries_heading),
        Some(&format!("{}\n", labels.no_chapter_summaries)),
        &format!(
            "| {} | {} |\n|----|------|\n",
            labels.chapter_column, labels.summary_column
        ),
        &summary_rows,
    );

    let usage_rows: Vec<String> = if data.chapter_usage.values().all(UsageStats::is_zero) {
        Vec::new()
    } else {
        let entries = sorted_by_chapter(&data.chapter_usage);
        let total = entries.iter().fold(UsageStats::default(), |mut t, (_, u)| {
            t.add(u);
            t
        });
        let mut rows: Vec<String> = entries
            .iter()
            .map(|(chapter, u)| {
                format!(
                    "| {} | {}/{}/{} | {} | ${:.4} |\n",
                    cell(chapter),
                    u.tokens.prompt,
                    u.tokens.completion,
                    u.tokens.total,
                    u.tool_calls,
                    u.cost_usd,
                )
            })
            .collect();
        rows.push(format!(
            "| **{}** | {}/{}/{} | {} | ${:.4} |\n",
            labels.total_label,
            total.tokens.prompt,
            total.tokens.completion,
            total.tokens.total,
            total.tool_calls,
            total.cost_usd,
        ));
        rows
    };
    push_table_section(
        &mut s,
        &format!("## {}\n\n", labels.usage_heading),
        Some(&format!("{}\n", labels.no_usage)),
        &format!(
            "| {} | tokens (in/out/total) | {} | {} |\n|----|-----------------------|-----------:|----------------:|\n",
            labels.chapter_column, labels.tool_calls_column, labels.cost_column
        ),
        &usage_rows,
    );

    let run_rows: Vec<String> = data
        .run_history
        .iter()
        .rev()
        .take(20)
        .map(|run| {
            format!(
                "| {} | {} | {} | {} | {} | {} |\n",
                cell(&short_time(run.started_at)),
                cell(
                    &run.finished_at
                        .map(short_time)
                        .unwrap_or_else(|| "—".to_string())
                ),
                cell(run_status_label(run.status, &labels)),
                cell(&chapters_cell(&run.chapters)),
                cell(&run_result_cell(run, &labels)),
                cell(&run_usage_cell(run, &labels)),
            )
        })
        .collect();
    push_table_section(
        &mut s,
        &format!("## {}\n\n", labels.run_history_heading),
        Some(&format!("{}\n", labels.no_run_history)),
        &format!(
            "| {} | {} | {} | {} | {} | usage |\n|------|----|--------|----|---------|-------|\n",
            labels.run_start_column,
            labels.run_end_column,
            labels.run_status_column,
            labels.chapter_column,
            labels.result_column
        ),
        &run_rows,
    );

    let note_rows: Vec<String> = data
        .notes
        .iter()
        .map(|note| {
            format!(
                "| {} | {} | {} | {} |\n",
                note.chapter
                    .map(|n| n.to_string())
                    .unwrap_or_else(|| "—".to_string()),
                cell(&note.severity),
                note.kind
                    .as_deref()
                    .map(cell)
                    .unwrap_or_else(|| "—".to_string()),
                cell(&note.note),
            )
        })
        .collect();
    push_table_section(
        &mut s,
        &format!("## {}\n\n", labels.continuity_heading),
        Some(&format!("{}\n", labels.no_continuity)),
        &format!(
            "| {} | {} | {} | {} |\n|----|-------|--------|--------|\n",
            labels.chapter_column, labels.severity_column, labels.kind_column, labels.note_column
        ),
        &note_rows,
    );

    let mut annotations: Vec<&ReaderAnnotation> = data.annotations.iter().collect();
    annotations.sort_by_key(|a| (a.chapter, a.line, a.created_at));
    let annotation_rows: Vec<String> = annotations
        .iter()
        .map(|annotation| {
            let created = annotation
                .created_at
                .map(short_time)
                .unwrap_or_else(|| "—".to_string());
            format!(
                "| {} | {} | {} | {} |\n",
                annotation.chapter,
                annotation.line,
                cell(&created),
                cell(&annotation.note),
            )
        })
        .collect();
    push_table_section(
        &mut s,
        &format!("## {}\n\n", labels.reader_annotations_heading),
        Some(&format!("{}\n", labels.no_reader_annotations)),
        &format!(
            "| {} | {} | {} | {} |\n|----|---------:|------|--------|\n",
            labels.chapter_column, labels.line_column, labels.time_column, labels.note_column
        ),
        &annotation_rows,
    );

    let mut bookmarks: Vec<&ReaderBookmark> = data.bookmarks.iter().collect();
    bookmarks.sort_by_key(|b| (b.chapter, b.line, b.created_at));
    let bookmark_rows: Vec<String> = bookmarks
        .iter()
        .map(|b| format!("| {} | {} | {} |\n", b.chapter, b.line, cell(&b.label),))
        .collect();
    push_table_section(
        &mut s,
        &format!("## {}\n\n", labels.bookmarks_heading),
        Some(&format!("{}\n", labels.no_bookmarks)),
        &format!(
            "| {} | {} | {} |\n|----|---------:|--------|\n",
            labels.chapter_column, labels.line_column, labels.bookmark_label_column
        ),
        &bookmark_rows,
    );

    s
}

/// Legacy Thai rendering (byte-identical to the pre-W3 `render_body`):
/// kept for bare workspaces without a PROJECT.md and existing callers.
pub fn render_body(data: &VolumeData) -> String {
    render_body_for_language(data, crate::model::TargetLanguage::Thai)
}

fn run_result_cell(run: &RunHistoryEntry, labels: &crate::model::ArtifactLabels) -> String {
    labels
        .run_result_template
        .replace("{done}", &run.chapters_done.to_string())
        .replace("{failed}", &run.chapters_failed.to_string())
        .replace("{review}", &run.chapters_need_review.to_string())
}

fn run_usage_cell(run: &RunHistoryEntry, labels: &crate::model::ArtifactLabels) -> String {
    labels
        .run_usage_template
        .replace("{tokens}", &run.usage.tokens.total.to_string())
        .replace("{tools}", &run.usage.tool_calls.to_string())
        .replace("{cost}", &format!("{:.4}", run.usage.cost_usd))
}

fn write(ws: &Workspace, data: &VolumeData) -> std::io::Result<()> {
    let body = render_body_for_language(data, ws.target_language());
    data_block::write_with_data(&ws.volume_md(), &body, data)
}

fn short_time(t: DateTime<Utc>) -> String {
    t.format("%Y-%m-%d %H:%M").to_string()
}

fn run_status_label(
    status: RunHistoryStatus,
    labels: &crate::model::ArtifactLabels,
) -> &'static str {
    let idx = match status {
        RunHistoryStatus::Running => 0,
        RunHistoryStatus::Completed => 1,
        RunHistoryStatus::NeedsReview => 2,
        RunHistoryStatus::Partial => 3,
        RunHistoryStatus::Failed => 4,
        RunHistoryStatus::Stopped => 5,
        RunHistoryStatus::Discarded => 6,
    };
    labels.run_status_labels[idx]
}

fn chapters_cell(chapters: &[u32]) -> String {
    if chapters.is_empty() {
        return "—".to_string();
    }
    if chapters.len() <= 6 {
        return chapters
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(", ");
    }
    let head = chapters
        .iter()
        .take(5)
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    format!("{head}, … (+{})", chapters.len() - 5)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ReaderAnnotation, TokenUsage, UsageStats};

    fn temp_ws(tag: &str) -> (std::path::PathBuf, Workspace) {
        let base = std::env::temp_dir().join(format!("shoya_volume_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let ws = Workspace::new(base.clone(), 1);
        std::fs::create_dir_all(&ws.vol_dir).unwrap();
        (base, ws)
    }

    #[test]
    fn synopsis_is_scoped_per_volume() {
        // Two volumes under one project root must keep independent synopses, so the
        // add-volume flow's per-volume synopsis never bleeds into another volume.
        let root = std::env::temp_dir().join(format!("shoya_vol_syn_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let v1 = Workspace::new(root.clone(), 1);
        let v2 = Workspace::new(root.clone(), 2);
        std::fs::create_dir_all(&v1.vol_dir).unwrap();
        std::fs::create_dir_all(&v2.vol_dir).unwrap();

        set_synopsis(&v1, "一巻の原文", "เล่มหนึ่ง").unwrap();
        set_synopsis(&v2, "二巻の原文", "เล่มสอง").unwrap();

        assert_eq!(load(&v1).synopsis_raw, "一巻の原文");
        assert_eq!(load(&v1).translated_synopsis, "เล่มหนึ่ง");
        assert_eq!(load(&v2).synopsis_raw, "二巻の原文");
        assert_eq!(load(&v2).translated_synopsis, "เล่มสอง");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn reader_annotations_round_trip_and_render() {
        let (base, ws) = temp_ws("annotations");
        add_reader_annotation(
            &ws,
            ReaderAnnotation {
                chapter: 2,
                line: 0,
                note: "  check honorific  ".to_string(),
                created_at: Some(Utc::now()),
            },
        )
        .unwrap();
        add_reader_annotation(
            &ws,
            ReaderAnnotation {
                chapter: 2,
                line: 8,
                note: "".to_string(),
                created_at: Some(Utc::now()),
            },
        )
        .unwrap();

        let annotations = reader_annotations(&ws, 2);
        assert_eq!(annotations.len(), 1, "empty notes are ignored");
        assert_eq!(annotations[0].line, 1, "line anchors are 1-based");
        assert_eq!(annotations[0].note, "check honorific");

        let body = std::fs::read_to_string(ws.volume_md()).unwrap();
        assert!(body.contains("Reader Annotations"));
        assert!(body.contains("check honorific"));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn reader_bookmarks_toggle_and_render() {
        let (base, ws) = temp_ws("bookmarks");

        // First toggle adds; the helper reports `true` (added).
        assert!(toggle_reader_bookmark(&ws, 3, 0, "  สวัสดี  ").unwrap());
        let bookmarks = reader_bookmarks(&ws);
        assert_eq!(bookmarks.len(), 1);
        assert_eq!(bookmarks[0].line, 1, "line anchors are 1-based");
        assert_eq!(bookmarks[0].label, "สวัสดี", "label is trimmed");

        let body = std::fs::read_to_string(ws.volume_md()).unwrap();
        assert!(body.contains("Bookmarks"));
        assert!(body.contains("สวัสดี"));

        // A second toggle on the same (normalized) line removes it and reports `false`.
        assert!(!toggle_reader_bookmark(&ws, 3, 1, "ignored").unwrap());
        assert!(
            reader_bookmarks(&ws).is_empty(),
            "toggle removes the bookmark"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn run_history_start_finish_and_discard_round_trip() {
        let (base, ws) = temp_ws("history");
        let started_at = Utc::now();
        let run = RunHistoryEntry::started(
            "run-test".to_string(),
            started_at,
            vec![1, 2, 5],
            "0.test".to_string(),
        );

        record_run_started(&ws, run).unwrap();
        let data = load(&ws);
        assert_eq!(data.run_history.len(), 1);
        assert_eq!(data.run_history[0].status, RunHistoryStatus::Running);
        assert!(render_body(&data).contains("Run History"));

        let usage = UsageStats {
            tokens: TokenUsage {
                prompt: 10,
                completion: 20,
                total: 30,
            },
            cost_usd: 0.0123,
            tool_calls: 2,
        };
        record_run_finished(
            &ws,
            "run-test",
            RunHistoryFinish {
                status: RunHistoryStatus::NeedsReview,
                finished_at: Utc::now(),
                chapters: vec![1, 2, 5],
                chapters_done: 2,
                chapters_failed: 1,
                chapters_need_review: 1,
                usage,
            },
        )
        .unwrap();
        let data = load(&ws);
        let row = &data.run_history[0];
        assert_eq!(row.status, RunHistoryStatus::NeedsReview);
        assert_eq!(row.chapters_done, 2);
        assert_eq!(row.chapters_failed, 1);
        assert_eq!(row.chapters_need_review, 1);
        assert_eq!(row.usage.tokens.total, 30);
        assert!(row.finished_at.is_some());

        record_run_discarded(&ws, "run-test").unwrap();
        let data = load(&ws);
        assert_eq!(data.run_history[0].status, RunHistoryStatus::Discarded);

        let _ = std::fs::remove_dir_all(&base);
    }

    fn chapter_run(chapter: u32, id: &str, secs: i64, cost: f64) -> ChapterRun {
        ChapterRun {
            chapter,
            run_id: id.to_string(),
            finished_at: DateTime::<Utc>::from_timestamp(secs, 0).unwrap(),
            usage: UsageStats {
                cost_usd: cost,
                ..Default::default()
            },
            usage_unknown: false,
            review_needed: 0,
            failed: false,
            total_chunks: 3,
            committed_chunks: 3,
            glossary_added: Vec::new(),
            glossary_changed: Vec::new(),
            archived: None,
        }
    }

    #[test]
    fn chapter_runs_filter_sort_and_trim_deletes_archives() {
        let (base, ws) = temp_ws("chapter_runs");
        // Six runs for ch 3 (cap is 5) plus one unrelated ch 4 run.
        for i in 0..6 {
            let mut run = chapter_run(3, &format!("r{i}"), 1_000 + i, 0.01 * (i as f64 + 1.0));
            // Give the two oldest an archived file on disk to prove trim removes them.
            if i < 2 {
                let rel = format!("reruns/ch_003/r{i}.md");
                let abs = ws.vol_rel(&rel);
                std::fs::create_dir_all(abs.parent().unwrap()).unwrap();
                std::fs::write(&abs, "old").unwrap();
                run.archived = Some(rel);
            }
            record_chapter_run(&ws, run).unwrap();
        }
        record_chapter_run(&ws, chapter_run(4, "other", 2_000, 0.5)).unwrap();

        let runs = chapter_runs(&ws, 3);
        assert_eq!(runs.len(), 5, "trimmed to MAX_RUNS_PER_CHAPTER");
        // Newest-by-finished_at retained, oldest dropped → r1..=r5 survive (r0 gone).
        assert_eq!(runs.first().unwrap().run_id, "r1");
        assert_eq!(runs.last().unwrap().run_id, "r5");
        // The dropped oldest run's archive file was deleted; the surviving one stays.
        assert!(!ws.vol_rel("reruns/ch_003/r0.md").exists());
        assert!(ws.vol_rel("reruns/ch_003/r1.md").exists());
        // Other chapters are untouched.
        assert_eq!(chapter_runs(&ws, 4).len(), 1);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn archive_prev_attaches_to_latest_then_synthesizes() {
        let (base, ws) = temp_ws("archive_prev");
        // A real recorded run exists → archiving attaches the path to it.
        record_chapter_run(&ws, chapter_run(1, "real", 10, 0.04)).unwrap();
        archive_prev_version(
            &ws,
            1,
            "reruns/ch_001/real.md",
            PriorVersion {
                finished_at: DateTime::<Utc>::from_timestamp(10, 0).unwrap(),
                review_needed: 0,
                failed: false,
                total_chunks: 3,
                committed_chunks: 3,
            },
        )
        .unwrap();
        let runs = chapter_runs(&ws, 1);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].archived.as_deref(), Some("reruns/ch_001/real.md"));
        assert!(!runs[0].usage_unknown);

        // A chapter with no recorded run (pre-feature) → a "(prior)" stub is made.
        archive_prev_version(
            &ws,
            2,
            "reruns/ch_002/prior.md",
            PriorVersion {
                finished_at: DateTime::<Utc>::from_timestamp(5, 0).unwrap(),
                review_needed: 2,
                failed: false,
                total_chunks: 4,
                committed_chunks: 4,
            },
        )
        .unwrap();
        let runs = chapter_runs(&ws, 2);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].run_id, "(prior)");
        assert!(runs[0].usage_unknown);
        assert_eq!(runs[0].review_needed, 2);
        assert_eq!(runs[0].archived.as_deref(), Some("reruns/ch_002/prior.md"));

        let _ = std::fs::remove_dir_all(&base);
    }

    /// P0/S4 (Q6): `add_window_scan_done` caps the done-cache at 8192
    /// hashes total, dropping the oldest (vec-front) entries first so
    /// the newest hashes remain.
    #[test]
    fn window_scan_done_capped_newest_remain() {
        let (base, ws) = temp_ws("window_done_cap");
        let hashes: Vec<String> = (0..9000).map(|i| format!("hash-{i}")).collect();
        let mut done = BTreeMap::new();
        done.insert(1u32, hashes[..5000].to_vec());
        add_window_scan_done(&ws, &done).unwrap();
        let mut done2 = BTreeMap::new();
        done2.insert(2u32, hashes[5000..].to_vec());
        add_window_scan_done(&ws, &done2).unwrap();
        let data = load(&ws);
        let total: usize = data.window_scan_done.values().map(Vec::len).sum();
        assert_eq!(total, 8192, "cache capped at 8192 hashes");
        let ch1 = &data.window_scan_done["1"];
        assert_eq!(
            ch1[0], "hash-808",
            "oldest chapter-1 hashes dropped first (5000+4000-8192=808)"
        );
        let ch2 = &data.window_scan_done["2"];
        assert_eq!(ch2.len(), 4000, "newest chapter untouched");
        assert_eq!(ch2[3999], "hash-8999", "newest hash remains");
        let _ = std::fs::remove_dir_all(&base);
    }
}
