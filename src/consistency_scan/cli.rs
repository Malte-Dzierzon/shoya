//! `shoya consistency-scan <project> [--apply] [--vol N] [--json P] [--md P]`
//!
//! Dry-run by default: writes the Markdown/JSON reports and prints the
//! planned repairs without touching chapters. `--apply` additionally runs
//! the bounded retro-fix and logs it. Exit 1 when drift is found and not
//! applied (CI-friendly), 0 when clean or successfully applied, 2 on usage
//! or IO errors.

use std::path::{Path, PathBuf};

use crate::workspace::data_block;

use super::{apply_repairs, scan_project};

const USAGE: &str = "\
shoya consistency-scan <project> [--apply] [--vol N] [--json <path>] [--md <path>]

Scans every translated chapter of <project> (a directory) against the
canonical CHARACTERS.md/GLOSSARY.md renderings and reports drift
(forbidden renderings, stale renderings after a rename, inconsistent
alias renderings) with vol/chapter/chunk/line locations.

Reports default to <project>/consistency-report.md and .json.
Without --apply nothing is modified (dry-run). With --apply, fixable
findings are rewritten literally in their chapters (bounded repair),
atomically, and logged to <project>/consistency-repairs.jsonl.
Exit: 0 clean/applied, 1 drift found, 2 usage/IO error.
";

pub fn run_cli(args: &[String]) -> i32 {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print!("{USAGE}");
        return 0;
    }
    let mut project: Option<String> = None;
    let mut apply = false;
    let mut only_vol: Option<u32> = None;
    let mut json_path: Option<PathBuf> = None;
    let mut md_path: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--apply" => apply = true,
            "--vol" => {
                let Some(v) = args.get(i + 1).and_then(|s| s.parse::<u32>().ok()) else {
                    eprintln!("shoya consistency-scan: --vol needs a number");
                    return 2;
                };
                only_vol = Some(v);
                i += 1;
            }
            "--json" => {
                let Some(v) = args.get(i + 1) else {
                    eprintln!("shoya consistency-scan: --json needs a path");
                    return 2;
                };
                json_path = Some(PathBuf::from(v));
                i += 1;
            }
            "--md" => {
                let Some(v) = args.get(i + 1) else {
                    eprintln!("shoya consistency-scan: --md needs a path");
                    return 2;
                };
                md_path = Some(PathBuf::from(v));
                i += 1;
            }
            other if other.starts_with('-') => {
                eprintln!("shoya consistency-scan: unknown flag {other}");
                print!("{USAGE}");
                return 2;
            }
            other => {
                if project.is_some() {
                    eprintln!("shoya consistency-scan: unexpected argument {other}");
                    return 2;
                }
                project = Some(other.to_string());
            }
        }
        i += 1;
    }
    let Some(project) = project else {
        eprintln!("shoya consistency-scan: <project> is required");
        print!("{USAGE}");
        return 2;
    };
    let root = resolve_project(&project);
    let Some(root) = root else {
        eprintln!("shoya consistency-scan: no such project directory: {project}");
        return 2;
    };

    let report = scan_project(&root, only_vol);
    let json_path = json_path.unwrap_or_else(|| root.join("consistency-report.json"));
    let md_path = md_path.unwrap_or_else(|| root.join("consistency-report.md"));
    if let Err(e) = data_block::atomic_write(&json_path, &report.to_json())
        .and_then(|_| data_block::atomic_write(&md_path, &report.to_markdown()))
    {
        eprintln!("shoya consistency-scan: writing report failed: {e}");
        return 2;
    }

    println!(
        "consistency-scan: {} chapter(s) in {} volume(s), {} finding(s) \
         (forbidden {}, stale {}, alias {})",
        report.chapters_scanned,
        report.volumes_scanned.len(),
        report.findings.len(),
        report.count(super::FindingKind::ForbiddenRendering),
        report.count(super::FindingKind::StaleRendering),
        report.count(super::FindingKind::AliasInconsistency),
    );
    println!("report: {} / {}", md_path.display(), json_path.display());

    match apply_repairs(&root, &report, !apply) {
        Ok(outcome) => {
            if apply {
                println!(
                    "apply: rewrote {} occurrence(s) across {} job(s){}",
                    outcome.applied,
                    outcome.jobs.len(),
                    outcome
                        .log_path
                        .as_ref()
                        .map(|p| format!(" (logged to {p})"))
                        .unwrap_or_default()
                );
                0
            } else {
                for job in &outcome.jobs {
                    println!(
                        "dry-run: vol {} ch {} `{}` -> `{}` ({}x, {})",
                        job.vol,
                        job.chapter,
                        job.find,
                        job.replace,
                        job.occurrences,
                        super::kind_label(job.kind)
                    );
                }
                if report.is_clean() { 0 } else { 1 }
            }
        }
        Err(e) => {
            eprintln!("shoya consistency-scan: repair failed: {e}");
            2
        }
    }
}

/// `<project>` may be a path or a bare name under the current directory.
fn resolve_project(project: &str) -> Option<PathBuf> {
    let path = Path::new(project);
    if path.is_dir() {
        return Some(path.to_path_buf());
    }
    None
}
