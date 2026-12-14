//! Post-hoc whole-work consistency scan + retro-fix (see `scan` for the
//! rule set, `project` for disk/CLI application). New leaf module: it reads
//! the existing roster/glossary stores and never modifies review paths.

pub mod project;
pub mod scan;

pub use project::{
    ApplySummary, FIXES_LOG, GroupResult, REPORT_JSON, REPORT_MD, apply_repairs, run_cli,
    scan_project, write_report,
};
pub use scan::{Finding, FindingKind, Repair, Report, ScanChapter, scan_chapters};

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
