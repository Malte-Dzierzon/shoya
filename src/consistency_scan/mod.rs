//! Post-hoc whole-work consistency scan + bounded retro-fix.
//!
//! The translation Reviewer does not check `Preferred`/`ContextDependent`
//! glossary policies and only advises on character names, so a rendering
//! decided *after* a chapter shipped (a rename in CHARACTERS.md/GLOSSARY.md)
//! never gets re-checked against the chapters already on disk. This module
//! closes that gap after the fact:
//!
//! * [`scan_project`] walks every translated chapter of a project, anchors
//!   each roster/glossary entry against the raw chapter (and the volume
//!   bible), extracts the renderings actually present per chunk, and reports
//!   drift with exact locations (vol/chapter/chunk/line/byte span).
//! * [`apply_repairs`] turns fixable findings into bounded repair jobs — the
//!   same literal-replace semantics as the Refine agent's
//!   `replace_across_project`, but scoped to the reported chapters only.
//!   Dry-run is the default; every real apply is appended to
//!   `consistency-repairs.jsonl` in the project root.
//!
//! The scan is deterministic (no model calls): TAR-style rule checking here,
//! targeted revision only where a rule fired.

mod cli;
mod repair;
mod scan;

pub use cli::run_cli;
pub use repair::{RepairJob, RepairOutcome, apply_repairs, plan_repairs};
pub use scan::scan_project;

use serde::Serialize;

/// One drift finding at an exact location in a translated chapter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Finding {
    pub kind: FindingKind,
    /// `"character"` or `"term"`.
    pub entity_kind: &'static str,
    /// Character id, or the glossary `jp_term`.
    pub entity_id: String,
    /// Source (JP) form the entity was anchored on, when known.
    pub jp_form: String,
    /// The rendering found in the translated text.
    pub found: String,
    /// The canonical rendering that should stand there, if one is mandated.
    pub expected: Option<String>,
    pub vol: u32,
    pub chapter: u32,
    /// 0-based chunk index from the `honya:chunk` marker, `None` before the
    /// first marker.
    pub chunk: Option<u32>,
    /// 1-based line number in the translated file.
    pub line: u32,
    /// Byte span of `found` inside the translated file.
    pub byte_start: usize,
    pub byte_end: usize,
    /// Trimmed source line, truncated for display.
    pub excerpt: String,
    /// Whether [`apply_repairs`] may rewrite `found` → `expected` literally.
    pub fixable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingKind {
    /// A glossary rendering the entry forbids appears in the text.
    ForbiddenRendering,
    /// A superseded rendering (losing entry of a duplicate roster group,
    /// decided by earliest first-seen chapter) still stands in a chapter.
    StaleRendering,
    /// A per-form alternate rendering (`also_called`) was used where the
    /// canonical form's rendering belongs, or vice versa.
    AliasInconsistency,
}

/// Result of scanning one project.
#[derive(Debug, Clone, Serialize)]
pub struct ScanReport {
    pub project: String,
    pub volumes_scanned: Vec<u32>,
    pub chapters_scanned: usize,
    pub findings: Vec<Finding>,
}

impl ScanReport {
    pub fn count(&self, kind: FindingKind) -> usize {
        self.findings.iter().filter(|f| f.kind == kind).count()
    }

    pub fn is_clean(&self) -> bool {
        self.findings.is_empty()
    }

    /// Machine-readable JSON report (the same shape `serde` derives).
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".to_string())
    }

    /// Human-readable Markdown report.
    pub fn to_markdown(&self) -> String {
        let mut s = String::new();
        s.push_str("# Consistency scan\n\n");
        s.push_str(&format!("- Project: `{}`\n", self.project));
        s.push_str(&format!(
            "- Volumes scanned: {}\n",
            self.volumes_scanned
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        ));
        s.push_str(&format!("- Chapters scanned: {}\n", self.chapters_scanned));
        s.push_str(&format!(
            "- Findings: {} (forbidden {}, stale {}, alias {})\n\n",
            self.findings.len(),
            self.count(FindingKind::ForbiddenRendering),
            self.count(FindingKind::StaleRendering),
            self.count(FindingKind::AliasInconsistency)
        ));
        if self.findings.is_empty() {
            s.push_str("No drift found.\n");
            return s;
        }
        s.push_str("| Kind | Entity | JP | Found | Expected | Vol/Ch | Chunk | Line | Fixable |\n");
        s.push_str("|---|---|---|---|---|---|---|---|---|\n");
        for f in &self.findings {
            let expected = f.expected.as_deref().unwrap_or("—");
            let chunk = f
                .chunk
                .map(|c| c.to_string())
                .unwrap_or_else(|| "—".to_string());
            s.push_str(&format!(
                "| {} | {} `{}` | {} | {} | {} | {}/{} | {} | {} | {} |\n",
                kind_label(f.kind),
                f.entity_kind,
                md_cell(&f.entity_id),
                md_cell(&f.jp_form),
                md_cell(&f.found),
                md_cell(expected),
                f.vol,
                f.chapter,
                chunk,
                f.line,
                if f.fixable { "yes" } else { "no" }
            ));
        }
        s.push_str("\n## Details\n\n");
        for f in &self.findings {
            s.push_str(&format!(
                "- **{}** {} `{}` — vol {}, chapter {}, chunk {}, line {} (bytes {}..{}): \
                 found `{}`{}\n  > {}\n",
                kind_label(f.kind),
                f.entity_kind,
                f.entity_id,
                f.vol,
                f.chapter,
                f.chunk.map(|c| c.to_string()).unwrap_or_else(|| "—".into()),
                f.line,
                f.byte_start,
                f.byte_end,
                f.found,
                f.expected
                    .as_ref()
                    .map(|e| format!(" (expected `{e}`)"))
                    .unwrap_or_default(),
                f.excerpt
            ));
        }
        s
    }
}

pub(crate) fn kind_label(kind: FindingKind) -> &'static str {
    match kind {
        FindingKind::ForbiddenRendering => "forbidden_rendering",
        FindingKind::StaleRendering => "stale_rendering",
        FindingKind::AliasInconsistency => "alias_inconsistency",
    }
}

fn md_cell(s: &str) -> String {
    s.replace('|', "\\|").replace('\n', " ").trim().to_string()
}

#[cfg(test)]
mod tests;
