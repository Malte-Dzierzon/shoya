//! Bounded retro-fix: fixable findings become per-chapter literal repair
//! jobs (the `replace_across_project` semantics restricted to the reported
//! chapters). Dry-run only counts; a real apply rewrites each affected
//! chapter atomically and appends one JSONL line per job to
//! `<project>/consistency-repairs.jsonl`.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::workspace::Workspace;
use crate::workspace::data_block;

use super::{FindingKind, ScanReport};

/// One bounded literal replacement in one chapter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RepairJob {
    pub vol: u32,
    pub chapter: u32,
    pub find: String,
    pub replace: String,
    pub kind: FindingKind,
    pub entity_id: String,
    pub occurrences: usize,
}

/// Outcome of a dry-run plan or a real apply.
#[derive(Debug, Clone, Serialize)]
pub struct RepairOutcome {
    pub dry_run: bool,
    pub jobs: Vec<RepairJob>,
    /// Total occurrences rewritten (0 on dry-run).
    pub applied: usize,
    pub log_path: Option<String>,
}

#[derive(Serialize)]
struct LogLine<'a> {
    ts_unix: u64,
    vol: u32,
    chapter: u32,
    kind: &'a str,
    entity_id: &'a str,
    find: &'a str,
    replace: &'a str,
    occurrences: usize,
}

/// Group fixable findings into per-chapter jobs. `findings` carry exact
/// occurrence positions; the job count is the finding count per group —
/// the apply pass recounts literally before writing (files may have moved
/// since the scan).
pub fn plan_repairs(report: &ScanReport) -> Vec<RepairJob> {
    let mut groups: BTreeMap<(u32, u32, String, String), RepairJob> = BTreeMap::new();
    for f in &report.findings {
        if !f.fixable {
            continue;
        }
        let Some(expected) = &f.expected else {
            continue;
        };
        if expected.is_empty() || expected == &f.found {
            continue;
        }
        let key = (f.vol, f.chapter, f.found.clone(), expected.clone());
        let job = groups.entry(key).or_insert_with(|| RepairJob {
            vol: f.vol,
            chapter: f.chapter,
            find: f.found.clone(),
            replace: expected.clone(),
            kind: f.kind,
            entity_id: f.entity_id.clone(),
            occurrences: 0,
        });
        job.occurrences += 1;
    }
    groups.into_values().collect()
}

/// Apply the planned repairs. With `dry_run` nothing is read or written
/// beyond planning; otherwise each affected chapter is rewritten atomically
/// (temp → flush → rename, via [`data_block::atomic_write`]) and the batch
/// is logged to `consistency-repairs.jsonl`.
pub fn apply_repairs(
    root: &Path,
    report: &ScanReport,
    dry_run: bool,
) -> std::io::Result<RepairOutcome> {
    let jobs = plan_repairs(report);
    if dry_run {
        return Ok(RepairOutcome {
            dry_run: true,
            jobs,
            applied: 0,
            log_path: None,
        });
    }

    // Apply per chapter so several jobs on one file compose on one read.
    let mut by_chapter: BTreeMap<(u32, u32), Vec<&RepairJob>> = BTreeMap::new();
    for job in &jobs {
        by_chapter
            .entry((job.vol, job.chapter))
            .or_default()
            .push(job);
    }
    let mut applied = 0usize;
    let mut log_lines: Vec<String> = Vec::new();
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    for ((vol, chapter), chapter_jobs) in &by_chapter {
        let ws = Workspace::new(root.to_path_buf(), *vol);
        let path = ws.translated(*chapter);
        let content = std::fs::read_to_string(&path)?;
        let mut updated = content.clone();
        for job in chapter_jobs {
            let count = updated.matches(&job.find).count();
            if count == 0 {
                continue;
            }
            updated = updated.replace(&job.find, &job.replace);
            applied += count;
            let line = LogLine {
                ts_unix: ts,
                vol: job.vol,
                chapter: job.chapter,
                kind: super::kind_label(job.kind),
                entity_id: &job.entity_id,
                find: &job.find,
                replace: &job.replace,
                occurrences: count,
            };
            log_lines.push(serde_json::to_string(&line).unwrap_or_else(|_| "{}".to_string()));
        }
        if updated != content {
            data_block::atomic_write(&path, &updated)?;
        }
    }

    let log_path = if log_lines.is_empty() {
        None
    } else {
        let path = root.join("consistency-repairs.jsonl");
        let prior = std::fs::read_to_string(&path).unwrap_or_default();
        let mut body = prior;
        if !body.is_empty() && !body.ends_with('\n') {
            body.push('\n');
        }
        for line in &log_lines {
            body.push_str(line);
            body.push('\n');
        }
        data_block::atomic_write(&path, &body)?;
        Some(path.to_string_lossy().into_owned())
    };

    Ok(RepairOutcome {
        dry_run: false,
        jobs,
        applied,
        log_path,
    })
}
