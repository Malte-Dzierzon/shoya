//! Workspace domain model: characters, glossary, style, volume and
//! volume bible, consistency checks, and the `honya:data` block format
//! embedded in project Markdown files.

pub mod characters;
pub mod consistency;
pub mod data_block;
pub mod glossary;
pub(crate) mod kana;
pub(crate) mod lexicon_lock;
pub mod style;
pub mod volume;
pub mod volume_bible;

/// Escape a value for a Markdown table cell: blanks render as an em dash,
/// pipes are escaped and newlines flattened so a value never breaks the
/// table. Shared by the glossary, volume and character roster renderers.
pub(crate) fn cell(s: &str) -> String {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return "—".to_string();
    }
    trimmed.replace('|', "\\|").replace('\n', " ")
}

/// [`cell`] for an optional value: `None`/blank renders as an em dash.
pub(crate) fn opt_cell(s: &Option<String>) -> String {
    match s {
        Some(v) if !v.trim().is_empty() => cell(v),
        _ => "—".to_string(),
    }
}
