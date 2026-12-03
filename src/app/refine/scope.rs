//! Refine mention scope (from refine.rs; unchanged).

use crate::model::Project;
#[cfg(test)]
use crate::ui::input;

/// Structured `@` mention used as both context and default tool scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MentionTarget {
    Volume { vol: u32 },
    Chapter { vol: u32, ch: u32 },
    Lexicon,
    Characters,
    Glossary,
    Style,
    Project,
    Recap,
}

impl MentionTarget {
    pub(super) fn token(&self) -> String {
        match self {
            MentionTarget::Volume { vol } => format!("@v{vol}"),
            MentionTarget::Chapter { vol, ch } => format!("@v{vol}/c{ch}"),
            MentionTarget::Lexicon => "@lexicon".into(),
            MentionTarget::Characters => "@characters".into(),
            MentionTarget::Glossary => "@glossary".into(),
            MentionTarget::Style => "@style".into(),
            MentionTarget::Project => "@project".into(),
            MentionTarget::Recap => "@recap".into(),
        }
    }
}

pub(super) fn resource_target(name: &str) -> Option<MentionTarget> {
    match name {
        "lexicon" => Some(MentionTarget::Lexicon),
        "characters" | "cast" => Some(MentionTarget::Characters),
        "glossary" | "terms" => Some(MentionTarget::Glossary),
        "style" => Some(MentionTarget::Style),
        "project" => Some(MentionTarget::Project),
        "recap" | "synopsis" => Some(MentionTarget::Recap),
        _ => None,
    }
}

pub(super) fn parse_mention(tok: &str) -> Option<MentionTarget> {
    let tok = tok.trim();
    if tok.is_empty() {
        return None;
    }
    if let Some(rest) = tok.strip_prefix(['v', 'V']) {
        let mut parts = rest.splitn(2, '/');
        let vol: u32 = parts.next().unwrap_or("").parse().ok()?;
        if let Some(cpart) = parts.next() {
            let ch: u32 = cpart.trim_start_matches(['c', 'C']).parse().ok()?;
            return Some(MentionTarget::Chapter { vol, ch });
        }
        return Some(MentionTarget::Volume { vol });
    }
    resource_target(&tok.to_lowercase())
}

pub fn parse_scope(input: &str) -> Vec<MentionTarget> {
    let mut out = Vec::new();
    for raw in input.split_whitespace() {
        let Some(tok) = raw.strip_prefix('@') else {
            continue;
        };
        let tok = tok.trim_end_matches([',', '.', ';', ':', '!', '?']);
        if let Some(t) = parse_mention(tok)
            && !out.contains(&t)
        {
            out.push(t);
        }
    }
    out
}

pub(super) const SLASH_COMMANDS: &[(&str, &str)] = &[
    ("/help", "list commands"),
    ("/clear", "clear this conversation"),
    ("/cancel", "stop the in-flight reply"),
    ("/new", "start a new conversation"),
    ("/sessions", "switch between conversations"),
    ("/rename", "rename this conversation"),
    ("/delete", "delete this conversation"),
    ("/model", "set the refine model"),
    ("/undo", "restore the last chapter edit"),
    ("/diff", "diff the last chapter edit"),
    ("/compact", "compact the conversation now"),
    ("/context", "show context-window usage"),
    ("/export", "export this conversation to markdown"),
    ("/fix-review-needed", "triage and fix review-needed chunks"),
    ("/grep", "search the project for text"),
    ("/resume", "pick a session to resume"),
];

/// Lines of a sub-agent's own transcript kept in its block. Enough to read
/// what it did; not enough for a long run to grow without bound.
pub(super) const CHILD_TRANSCRIPT_CAP: usize = 400;

pub const COMPACT_SUMMARY_PREFIX: &str =
    "[Earlier conversation, compacted to fit the context window]";

pub(super) const FIX_REVIEW_NEEDED_PROMPT: &str = r#"Investigate and fix `honya:review-needed` chunks across the requested scope.

Use `update_plan`. First list/count the flagged chunks, then categorize them before editing:
- name/honorific/surface: wrong alias, full-name expansion, `さん`/`先輩`.
- dialogue/POV/pronoun/register: speaker attribution, `俺/僕/あたし/自分`, addressee forms, polite vs rough particles.
- source fidelity: mistranslation, wrong subject, missing line, skipped title/credit.
- residue/format/ruby: Japanese punctuation, `（ ）`, furigana/original glosses, Markdown/HTML drift.
- glossary/terminology: hard_locked/preferred/forbidden terms and handles.
- target-language quality/SFX: awkward literal phrasing, tone drift, unnatural onomatopoeia.
- infrastructure: translator stream cutoff, refusal/policy notice, empty or partial output.

For each chunk you edit, read the matching SOURCE_JP, translated chunk, CHARACTERS, GLOSSARY, and STYLE. Treat the reviewer reason as a clue, not as automatic truth. Fix only actionable issues that SOURCE_JP/REFERENCE confirms. If a reviewer note says a point is correct/acceptable/not an issue, leave that point alone and fix the actual remaining issue.

Special dialogue rule: `自分` inside dialogue may mean the speaker or the listener. Resolve it from adjacent turns; when it means the listener, use that listener's established target-language address form from CHARACTERS rather than a generic form.

Use surgical `multi_edit_chapter`/`edit_chapter`, verify changed regions, and report counts by category plus files changed.

Default scope: the whole project unless the user supplied an explicit @volume/@chapter scope."#;

pub(super) const RESOURCE_CANDS: &[(&str, &str)] = &[
    ("@lexicon", "cast + glossary"),
    ("@characters", "the cast"),
    ("@glossary", "terminology"),
    ("@style", "style guide"),
    ("@project", "project metadata"),
    ("@recap", "synopsis / recap"),
];

pub struct MentionCandidate {
    pub(super) insert: String,
    pub(super) label: String,
}


/// One completion offered for the token under the caret.
#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completion {
    /// What replaces the token.
    pub insert: String,
    /// What the row reads as — the insert plus what it means.
    pub label: String,
}

/// Where the token under the caret starts, and what it is.
#[cfg(test)]
pub(super) fn token_at(input: &str, cursor: usize) -> (usize, &str) {
    let c = input::clamp_cursor(input, cursor);
    let start = input[..c]
        .rfind(char::is_whitespace)
        .map(|i| i + 1)
        .unwrap_or(0);
    (start, &input[start..c])
}

/// What `/` and `@` offer for this buffer and caret.
///
/// A free function so a front end with its own text field gets the same
/// completions from the same lists, rather than a second copy of them: `/` at
/// the start of the line is a command, `@` anywhere is a chapter, a volume or
/// a piece of reference data.
#[cfg(test)]
pub fn completions(input: &str, cursor: usize, project: Option<&Project>) -> Vec<Completion> {
    let (start, token) = token_at(input, cursor);
    if let Some(q) = token.strip_prefix('@') {
        return mention_candidates(project, q)
            .into_iter()
            .map(|c| Completion {
                insert: c.insert,
                label: c.label,
            })
            .collect();
    }
    if start == 0 && token.starts_with('/') {
        return SLASH_COMMANDS
            .iter()
            .filter(|(name, _)| name.starts_with(token))
            .map(|(name, what)| Completion {
                insert: (*name).to_string(),
                label: format!("{name}  —  {what}"),
            })
            .collect();
    }
    Vec::new()
}

/// Replace the token under the caret with `insert`, leaving the caret after it.
#[cfg(test)]
pub fn accept_completion(input: &mut String, cursor: &mut usize, insert: &str) {
    let (start, _) = token_at(input, *cursor);
    let c = input::clamp_cursor(input, *cursor);
    // A separating space, unless there already is one: completing mid-line
    // should not leave a double space behind the caret.
    let spaced = input[c..].starts_with(char::is_whitespace);
    let replacement = if spaced {
        insert.to_string()
    } else {
        format!("{insert} ")
    };
    input.replace_range(start..c, &replacement);
    *cursor = start + replacement.len();
}

pub(super) fn mention_candidates(project: Option<&Project>, q: &str) -> Vec<MentionCandidate> {
    let ql = q.to_lowercase();
    let matches = |hay: &str| hay.to_lowercase().contains(&ql);
    let mut items: Vec<MentionCandidate> = Vec::new();

    for (insert, desc) in RESOURCE_CANDS {
        if ql.is_empty() || matches(insert) {
            items.push(MentionCandidate {
                insert: (*insert).to_string(),
                label: format!("{insert}  —  {desc}"),
            });
        }
    }

    if let Some(p) = project {
        for v in &p.volumes {
            let vtok = format!("@v{}", v.number);
            if ql.is_empty() || matches(&vtok) {
                let label = match &v.label {
                    Some(l) => format!("{vtok}  —  Vol.{} {l}", v.number),
                    None => format!("{vtok}  —  Vol.{}", v.number),
                };
                items.push(MentionCandidate {
                    insert: vtok,
                    label,
                });
            }
            for ch in &v.chapters {
                let ctok = format!("@v{}/c{}", v.number, ch.number);
                if ql.is_empty() || matches(&ctok) || matches(&ch.title) {
                    items.push(MentionCandidate {
                        insert: ctok.clone(),
                        label: format!("{ctok}  —  {}", ch.title),
                    });
                }
            }
        }
    }

    items.truncate(40);
    items
}
