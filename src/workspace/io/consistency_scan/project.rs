//! Disk layer of the consistency scan: load a project, scan every translated
//! chapter, write the JSON/Markdown report, and apply bounded repairs.
//!
//! Repair application mirrors the refine agent's `replace_across_project`
//! path but stays chapter-scoped: a repair group replaces one literal form in
//! one chapter only, archives the previous chapter text under
//! `reruns/ch_NNN/` first (same convention as refine), writes atomically, and
//! appends one JSON line per applied group to `consistency-fixes.jsonl` in
//! the project root. Application is dry-run by default; `--apply` opts in.
//! A group whose occurrence count no longer matches the report is skipped
//! (stale report) instead of guessing.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::Context;

use super::scan::{Repair, Report, ScanChapter, scan_chapters};
use crate::workspace::domain::volume_bible;
use crate::workspace::io::data_block;
use crate::workspace::{
    Workspace, characters, glossary, scan as project_scan, translation, volume,
};

/// Report file names written into the project root by a scan.
pub const REPORT_JSON: &str = "consistency-report.json";
pub const REPORT_MD: &str = "consistency-report.md";
/// Append-only log of applied repair groups (one JSON object per line).
pub const FIXES_LOG: &str = "consistency-fixes.jsonl";

/// One repair group outcome (one `find -> replace` in one chapter).
#[derive(Debug, Clone, serde::Serialize)]
pub struct GroupResult {
    pub vol: u32,
    pub chapter: u32,
    pub find: String,
    pub replace: String,
    /// Occurrences the report predicted and the current file still holds.
    pub occurrences: usize,
    /// `would_change` | `changed` | `skipped`.
    pub status: String,
    pub note: String,
}

/// Outcome of a dry-run plan or an applied repair pass.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct ApplySummary {
    pub dry_run: bool,
    pub groups: Vec<GroupResult>,
}

impl ApplySummary {
    pub fn changed(&self) -> usize {
        self.groups.iter().filter(|g| g.status == "changed").count()
    }
    pub fn would_change(&self) -> usize {
        self.groups
            .iter()
            .filter(|g| g.status == "would_change")
            .count()
    }
    pub fn skipped(&self) -> usize {
        self.groups.iter().filter(|g| g.status == "skipped").count()
    }
}

type GroupKey = (u32, u32, String, String);

fn group_key(vol: u32, chapter: u32, repair: &Repair) -> GroupKey {
    (vol, chapter, repair.find.clone(), repair.replace.clone())
}

/// Load the canonical mappings and every translated chapter of the project
/// and run the pure scan. Chapters without a translated file are skipped;
/// a missing raw file scans as `""` (source-gated rules then stay silent).
pub fn scan_project(root: &Path, only_vol: Option<u32>) -> anyhow::Result<Report> {
    let volumes = project_scan::scan_volumes(root);
    if volumes.is_empty() {
        anyhow::bail!("no volumes found under {}", root.display());
    }
    let anchor = Workspace::new(root.to_path_buf(), volumes[0].number);
    let chars = characters::load(&anchor);
    let terms = glossary::load(&anchor);
    let conflicts = glossary::conflicts(&anchor);

    let mut bible_by_vol: BTreeMap<u32, String> = BTreeMap::new();
    let mut chapters: Vec<ScanChapter> = Vec::new();
    for vol in &volumes {
        if only_vol.is_some_and(|want| want != vol.number) {
            continue;
        }
        let ws = Workspace::new(root.to_path_buf(), vol.number);
        bible_by_vol.insert(vol.number, volume_bible::volume_bible_text(&ws, vol.number));
        for chapter in &vol.chapters {
            let translated = translation::read_translated_blocking(&ws, chapter.number);
            if translated.trim().is_empty() {
                continue;
            }
            let source = std::fs::read_to_string(ws.raw(chapter.number)).unwrap_or_default();
            chapters.push(ScanChapter {
                vol: vol.number,
                chapter: chapter.number,
                source,
                translated,
            });
        }
    }

    let name = root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| root.display().to_string());
    Ok(scan_chapters(
        &name,
        &chars,
        &terms,
        &conflicts,
        &bible_by_vol,
        &chapters,
    ))
}

/// Write the JSON (machine-readable) and Markdown reports atomically.
pub fn write_report(
    root: &Path,
    report: &Report,
    json_path: &Path,
    md_path: &Path,
) -> anyhow::Result<()> {
    data_block::atomic_write_json(json_path, report)
        .with_context(|| format!("writing {}", json_path.display()))?;
    data_block::atomic_write(md_path, &report.render_markdown())
        .with_context(|| format!("writing {}", md_path.display()))?;
    let _ = root;
    Ok(())
}

fn expected_groups(report: &Report) -> BTreeMap<GroupKey, usize> {
    let mut groups: BTreeMap<GroupKey, usize> = BTreeMap::new();
    for f in &report.findings {
        if let Some(repair) = &f.repair {
            *groups
                .entry(group_key(f.vol, f.chapter, repair))
                .or_insert(0) += 1;
        }
    }
    groups
}

/// Archive the current chapter text before the first applied group touches
/// it (refine's `reruns/ch_NNN/<stamp>.md` convention + run-record link).
fn archive_chapter(ws: &Workspace, chapter: u32, content: &str) -> std::io::Result<()> {
    let dir = ws.reruns_dir(chapter);
    std::fs::create_dir_all(&dir)?;
    let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S").to_string();
    let fname = format!("{stamp}.md");
    std::fs::write(dir.join(&fname), content)?;
    let rel = format!("reruns/ch_{chapter:03}/{fname}");
    let review_needed = translation::review_needed_chunk_indices_in(content).len() as u32;
    let committed = translation::committed_chunk_indices_in(content).len() as u32;
    let total = translation::total_chunks_in(content).unwrap_or(committed);
    let finished_at = std::fs::metadata(ws.translated(chapter))
        .and_then(|m| m.modified())
        .map(chrono::DateTime::<chrono::Utc>::from)
        .unwrap_or_else(|_| chrono::Utc::now());
    volume::archive_prev_version(
        ws,
        chapter,
        &rel,
        volume::PriorVersion {
            finished_at,
            review_needed,
            failed: false,
            total_chunks: total,
            committed_chunks: committed,
        },
    )
}

fn append_fix_log(root: &Path, lines: &[String]) -> std::io::Result<()> {
    if lines.is_empty() {
        return Ok(());
    }
    let path = root.join(FIXES_LOG);
    let mut existing = std::fs::read_to_string(&path).unwrap_or_default();
    if !existing.is_empty() && !existing.ends_with('\n') {
        existing.push('\n');
    }
    for line in lines {
        existing.push_str(line);
        existing.push('\n');
    }
    data_block::atomic_write(&path, &existing)
}

/// Plan (`dry_run = true`) or apply the report's bounded repairs.
///
/// Dry-run touches nothing. Apply archives each touched chapter once, writes
/// each chapter atomically, and logs every applied group; groups whose
/// current occurrence count differs from the report are skipped.
pub fn apply_repairs(root: &Path, report: &Report, dry_run: bool) -> anyhow::Result<ApplySummary> {
    let groups = expected_groups(report);
    let mut summary = ApplySummary {
        dry_run,
        groups: Vec::new(),
    };
    let mut log_lines: Vec<String> = Vec::new();
    let mut dirty: BTreeMap<(u32, u32), String> = BTreeMap::new();
    let mut archived: BTreeSet<(u32, u32)> = BTreeSet::new();

    for ((vol, chapter, find, replace), expected) in &groups {
        let ws = Workspace::new(root.to_path_buf(), *vol);
        // Later groups in one chapter see the already-repaired text.
        let current = match dirty.get(&(*vol, *chapter)) {
            Some(text) => text.clone(),
            None => translation::read_translated_blocking(&ws, *chapter),
        };
        let count = current.matches(find.as_str()).count();
        let result = |status: &str, note: String| GroupResult {
            vol: *vol,
            chapter: *chapter,
            find: find.clone(),
            replace: replace.clone(),
            occurrences: count,
            status: status.to_string(),
            note,
        };
        if count != *expected {
            summary.groups.push(result(
                "skipped",
                format!("report predicted {expected} occurrence(s), file holds {count}"),
            ));
            continue;
        }
        if dry_run {
            summary.groups.push(result("would_change", String::new()));
            continue;
        }
        if archived.insert((*vol, *chapter))
            && let Err(e) = archive_chapter(&ws, *chapter, &current)
        {
            anyhow::bail!("archiving vol {vol} ch {chapter} failed: {e}");
        }
        dirty.insert(
            (*vol, *chapter),
            current.replace(find.as_str(), replace.as_str()),
        );
        let record = serde_json::json!({
            "at_unix": chrono::Utc::now().timestamp(),
            "vol": vol,
            "chapter": chapter,
            "find": find,
            "replace": replace,
            "occurrences": count,
        });
        log_lines.push(record.to_string());
        summary.groups.push(result("changed", String::new()));
    }

    if !dry_run {
        for ((vol, chapter), text) in &dirty {
            let ws = Workspace::new(root.to_path_buf(), *vol);
            data_block::atomic_write(&ws.translated(*chapter), text)
                .with_context(|| format!("writing vol {vol} ch {chapter}"))?;
        }
        append_fix_log(root, &log_lines).context("appending consistency-fixes.jsonl")?;
    }
    Ok(summary)
}

/// CLI entry for `shoya consistency-scan <project> [...]`.
/// Exit codes: `0` scan completed (with `--strict`: only when no findings),
/// `1` usage/project error.
pub fn run_cli(args: &[String]) -> i32 {
    match run_cli_inner(args) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("shoya consistency-scan: {e:#}");
            1
        }
    }
}

fn opt_value(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|i| args.get(i + 1).cloned())
        .or_else(|| {
            args.iter().find_map(|a| {
                a.strip_prefix(&format!("{flag}="))
                    .filter(|v| !v.is_empty())
                    .map(str::to_string)
            })
        })
}

fn run_cli_inner(args: &[String]) -> anyhow::Result<i32> {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print_cli_help();
        return Ok(0);
    }
    let project_arg =
        opt_value(args, "--project").or_else(|| args.iter().find(|a| !a.starts_with('-')).cloned());
    let Some(project_arg) = project_arg else {
        anyhow::bail!(
            "missing project directory (usage: shoya consistency-scan <project> [--apply])"
        );
    };
    let root: PathBuf = project_arg.into();
    if !root.join("PROJECT.md").is_file() {
        anyhow::bail!("{} is not a shoya project (no PROJECT.md)", root.display());
    }
    let apply = args.iter().any(|a| a == "--apply");
    let strict = args.iter().any(|a| a == "--strict");
    let only_vol = opt_value(args, "--volume").and_then(|v| v.parse::<u32>().ok());

    let report = scan_project(&root, only_vol)?;
    let json_path: PathBuf = opt_value(args, "--json")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join(REPORT_JSON));
    let md_path: PathBuf = opt_value(args, "--md")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join(REPORT_MD));
    write_report(&root, &report, &json_path, &md_path)?;

    println!(
        "consistency-scan: {} chapter(s), {} finding(s) ({} repairable)",
        report.chapters_scanned,
        report.findings.len(),
        report.repairable()
    );
    crate::debug::bus::global().record_log(
        "info",
        &format!(
            "consistency-scan · {} chapter(s), {} finding(s) ({} repairable){}",
            report.chapters_scanned,
            report.findings.len(),
            report.repairable(),
            if apply { " · apply" } else { " · dry-run" }
        ),
    );
    println!("  json: {}", json_path.display());
    println!("  md:   {}", md_path.display());

    if report.repairable() > 0 {
        let summary = apply_repairs(&root, &report, !apply)?;
        if apply {
            println!(
                "apply: {} group(s) changed, {} skipped (logged to {})",
                summary.changed(),
                summary.skipped(),
                root.join(FIXES_LOG).display()
            );
        } else {
            println!(
                "dry-run: {} group(s) would change, {} skipped — pass --apply to write (each applied group is archived + logged)",
                summary.would_change(),
                summary.skipped()
            );
        }
        for g in &summary.groups {
            println!(
                "  vol {:02} ch {:03}: `{}` -> `{}` ×{} [{}]{}",
                g.vol,
                g.chapter,
                g.find,
                g.replace,
                g.occurrences,
                g.status,
                if g.note.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", g.note)
                }
            );
        }
    }
    Ok(if strict && !report.findings.is_empty() {
        1
    } else {
        0
    })
}

fn print_cli_help() {
    println!(
        "shoya consistency-scan — post-hoc whole-work consistency scan\n\n\
         USAGE:\n    shoya consistency-scan <project> [--apply] [--strict] [--volume <n>] [--json <path>] [--md <path>]\n\n\
         Scans every translated chapter against the canonical CHARACTERS/GLOSSARY mappings\n\
         (incl. forbidden renderings, refused glossary attempts, same-reading renames and\n\
         also_called alias forms) and writes {REPORT_JSON} + {REPORT_MD} into the project.\n\
         Repairs are dry-run by default; --apply writes chapter-bounded replacements,\n\
         archives each touched chapter under reruns/, and logs to {FIXES_LOG}.\n\
         --strict exits 1 when findings exist."
    );
}
