//! Refine tool argument schemas (from refine.rs; unchanged).

use super::READ_CAP;
use crate::model::{PlanStep, Relationship, TermPolicy};
use serde::Deserialize;

#[derive(Deserialize)]
pub(super) struct VolArg {
    #[serde(default)]
    pub(super) vol: Option<u32>,
}
#[derive(Deserialize)]
pub(super) struct ReadChapterArgs {
    #[serde(default)]
    pub(super) vol: Option<u32>,
    pub(super) ch: u32,
    #[serde(default = "default_true")]
    pub(super) include_jp: bool,
    #[serde(default = "default_true", alias = "include_th")]
    pub(super) include_translation: bool,
    #[serde(default)]
    pub(super) offset: Option<usize>,
    #[serde(default)]
    pub(super) limit: Option<usize>,
}
#[derive(Deserialize)]
pub(super) struct GrepChapterArgs {
    #[serde(default)]
    pub(super) vol: Option<u32>,
    pub(super) ch: u32,
    pub(super) query: String,
    #[serde(default)]
    pub(super) side: Option<String>,
    #[serde(default = "default_true")]
    pub(super) ignore_case: bool,
}
#[derive(Deserialize)]
pub(super) struct ReadMetaArgs {
    #[serde(default)]
    pub(super) vol: Option<u32>,
    #[serde(default)]
    pub(super) kind: Option<String>,
}
#[derive(Deserialize)]
pub(super) struct UpdatePlanArgs {
    pub(super) steps: Vec<PlanStep>,
}
#[derive(Deserialize)]
pub(super) struct ReadLexiconArgs {
    #[serde(default)]
    pub(super) vol: Option<u32>,
    #[serde(default)]
    pub(super) query: Option<String>,
    #[serde(default)]
    pub(super) kind: Option<String>,
}
#[derive(Deserialize)]
pub(super) struct SearchArgs {
    pub(super) query: String,
    #[serde(default)]
    pub(super) vol: Option<u32>,
}
#[derive(Deserialize)]
pub(super) struct UpsertCharacterArgs {
    #[serde(default)]
    pub(super) vol: Option<u32>,
    #[serde(default)]
    pub(super) id: Option<String>,
    pub(super) jp_name: String,
    #[serde(alias = "thai_name")]
    pub(super) translated_name: String,
    #[serde(default)]
    pub(super) romaji: Option<String>,
    #[serde(default)]
    pub(super) gender: Option<String>,
    #[serde(default)]
    pub(super) honorific: Option<String>,
    #[serde(default)]
    pub(super) speech_style: Option<String>,
    #[serde(default)]
    pub(super) relationships: Vec<Relationship>,
    #[serde(default)]
    pub(super) aliases: Vec<String>,
    #[serde(default)]
    pub(super) also_called: Vec<crate::model::AltName>,
    #[serde(default)]
    pub(super) notes: Option<String>,
    #[serde(default)]
    pub(super) first_seen_chapter: Option<u32>,
}
#[derive(Deserialize)]
pub(super) struct MergeCharacterArgs {
    #[serde(default)]
    pub(super) vol: Option<u32>,
    pub(super) from_id: String,
    pub(super) into_id: String,
}
#[derive(Deserialize)]
pub(super) struct RemoveCharacterArgs {
    #[serde(default)]
    pub(super) vol: Option<u32>,
    pub(super) id: String,
}
#[derive(Deserialize)]
pub(super) struct UpsertGlossaryArgs {
    #[serde(default)]
    pub(super) vol: Option<u32>,
    pub(super) jp_term: String,
    #[serde(alias = "thai_term")]
    pub(super) translated_term: String,
    #[serde(default)]
    pub(super) romaji: Option<String>,
    #[serde(default)]
    pub(super) category: Option<String>,
    #[serde(default)]
    pub(super) gloss: Option<String>,
    #[serde(default)]
    pub(super) policy: Option<TermPolicy>,
    #[serde(default, alias = "forbidden_thai")]
    pub(super) forbidden_translations: Vec<String>,
    #[serde(default)]
    pub(super) context_rule: Option<String>,
    #[serde(default)]
    pub(super) do_not_translate: Option<bool>,
    #[serde(default)]
    pub(super) first_seen_chapter: Option<u32>,
}
#[derive(Deserialize)]
pub(super) struct RemoveGlossaryArgs {
    #[serde(default)]
    pub(super) vol: Option<u32>,
    pub(super) jp_term: String,
}
#[derive(Deserialize)]
pub(super) struct SetRecapArgs {
    #[serde(default)]
    pub(super) vol: Option<u32>,
    pub(super) recap: String,
}
#[derive(Deserialize)]
pub(super) struct SetChapterSummaryArgs {
    #[serde(default)]
    pub(super) vol: Option<u32>,
    pub(super) chapter: u32,
    pub(super) summary: String,
}
#[derive(Deserialize)]
pub(super) struct SetSynopsisArgs {
    #[serde(default)]
    pub(super) vol: Option<u32>,
    #[serde(default)]
    pub(super) raw: Option<String>,
    #[serde(alias = "thai")]
    pub(super) translated_synopsis: String,
}
#[derive(Deserialize)]
pub(super) struct StyleNoteArgs {
    #[serde(default)]
    pub(super) vol: Option<u32>,
    pub(super) note: String,
}
#[derive(Deserialize)]
pub(super) struct StyleExampleArgs {
    #[serde(default)]
    pub(super) vol: Option<u32>,
    pub(super) jp: String,
    #[serde(alias = "th")]
    pub(super) translated_text: String,
    #[serde(default)]
    pub(super) note: Option<String>,
}
#[derive(Deserialize)]
pub(super) struct ReplaceChapterArgs {
    #[serde(default)]
    pub(super) vol: Option<u32>,
    pub(super) ch: u32,
    pub(super) new_text: String,
}
#[derive(Deserialize)]
pub(super) struct EditChapterArgs {
    #[serde(default)]
    pub(super) vol: Option<u32>,
    pub(super) ch: u32,
    pub(super) old: String,
    pub(super) new: String,
    #[serde(default)]
    pub(super) replace_all: bool,
}
#[derive(Deserialize)]
pub(super) struct EditOp {
    pub(super) old: String,
    pub(super) new: String,
    #[serde(default)]
    pub(super) replace_all: bool,
}
#[derive(Deserialize)]
pub(super) struct MultiEditArgs {
    #[serde(default)]
    pub(super) vol: Option<u32>,
    pub(super) ch: u32,
    pub(super) edits: Vec<EditOp>,
}
#[derive(Deserialize)]
pub(super) struct ReplaceAcrossArgs {
    #[serde(default)]
    pub(super) vol: Option<u32>,
    pub(super) find: String,
    pub(super) replace: String,
    #[serde(default)]
    pub(super) dry_run: bool,
}
#[derive(Deserialize)]
pub(super) struct ListFlaggedArgs {
    #[serde(default)]
    pub(super) vol: Option<u32>,
    #[serde(default)]
    pub(super) ch: Option<u32>,
}
#[derive(Deserialize)]
pub(super) struct AddNoteArgs {
    #[serde(default)]
    pub(super) vol: Option<u32>,
    pub(super) severity: String,
    pub(super) note: String,
    #[serde(default)]
    pub(super) chapter: Option<u32>,
    #[serde(default)]
    pub(super) kind: Option<String>,
}
#[derive(Deserialize)]
pub(super) struct RetranslateArgs {
    #[serde(default)]
    pub(super) vol: Option<u32>,
    pub(super) chapters: Vec<u32>,
}
#[derive(Deserialize)]
pub(super) struct RefineChapterArgs {
    #[serde(default)]
    pub(super) vol: Option<u32>,
    pub(super) ch: u32,
    pub(super) feedback: String,
}

pub(super) fn default_true() -> bool {
    true
}

pub(super) fn slugify(name: &str) -> String {
    crate::workspace::slugify(name)
}

pub(super) fn cap_to(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n…(truncated)", &s[..end])
}

pub(super) fn cap(s: &str) -> String {
    cap_to(s, READ_CAP)
}

pub(super) const DEFAULT_LINE_LIMIT: usize = 400;

/// Return a capped, 1-based line window with the `N│ ` prefix the model must strip.
/// Tuple is `(numbered_text, total_lines, returned_to_line)`.
pub(super) fn numbered_window(text: &str, offset: usize, limit: usize) -> (String, usize, usize) {
    let lines: Vec<&str> = text.lines().collect();
    let total = lines.len();
    let start = offset.saturating_sub(1).min(total);
    let end = start.saturating_add(limit).min(total);
    let width = (end).max(1).to_string().len();
    let mut out = String::new();
    for (i, line) in lines[start..end].iter().enumerate() {
        let n = start + i + 1;
        out.push_str(&format!("{n:>width$}│ {line}\n"));
    }
    (cap(out.trim_end_matches('\n')), total, end)
}
