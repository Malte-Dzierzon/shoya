//! QA & Reader endpoints (Streamlit `views/qa.py` parity): chapter
//! case reads (raw + translated + review-reasons sidecar + lexicon
//! highlight terms), translation saves, and approve-and-clear-flags.
//!
//! Banner recognition uses the Rust core predicate
//! ([`crate::workspace::translation::is_review_banner_line`]); the
//! display-side banner cleaning/highlighting lives in the frontend
//! model (`web/src/qaModel.ts`), ported from `qa.py` with node tests.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use axum::{
    Json,
    extract::{Path as AxumPath, State},
};
use serde::{Deserialize, Serialize};

use crate::model::ChapterStatus;
use crate::web::WebState;
use crate::web::actions::MessageView;
use crate::web::guard::{self, ApiErr};
use crate::web::lexicon_body;
use crate::web::projects::{find_project, scan_shelf};
use crate::workspace::Workspace;
use crate::workspace::domain::{characters, glossary};
use crate::workspace::translation::{REVIEW_NEEDED_MARKER, contains_review_banner};

/// Sidecar presence counts as flagged when it parses as JSON at all
/// (Streamlit `read_json_cached` returns the parsed value or `None`).
fn reasons_value(path: &Path) -> Option<serde_json::Value> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

/// True when a translated chapter carries review flags: sidecar
/// present, review-needed marker, or a visible review banner.
fn has_flags(translated: &str, reasons_path: &Path) -> bool {
    reasons_value(reasons_path).is_some()
        || translated.contains(REVIEW_NEEDED_MARKER)
        || contains_review_banner(translated)
}

fn kind_str(kind: crate::model::ChapterKind) -> &'static str {
    match kind {
        crate::model::ChapterKind::Prose => "prose",
        crate::model::ChapterKind::ImageOnly => "image_only",
        crate::model::ChapterKind::Empty => "empty",
    }
}

fn status_str(status: ChapterStatus) -> &'static str {
    match status {
        ChapterStatus::Pending => "pending",
        ChapterStatus::Chunking => "chunking",
        ChapterStatus::Translating => "translating",
        ChapterStatus::Reviewing => "reviewing",
        ChapterStatus::Appended => "appended",
        ChapterStatus::Done => "done",
        ChapterStatus::NeedsReview => "needs_review",
        ChapterStatus::Failed => "failed",
        ChapterStatus::Paused => "paused",
        ChapterStatus::Partial => "partial",
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct QaChapterView {
    pub project_id: String,
    pub project_title: String,
    pub dir: String,
    pub volume: u32,
    pub chapter: u32,
    pub title: String,
    pub status: &'static str,
    pub kind: &'static str,
    pub has_flags: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct QaListView {
    pub chapters: Vec<QaChapterView>,
    pub total: u32,
    pub flagged: u32,
}

/// `GET /api/qa` — every chapter of every project with its flag state
/// (the QA picker's data source; counts cover the whole shelf).
pub async fn list_qa(State(state): State<WebState>) -> Json<QaListView> {
    let projects = scan_shelf(state.shelf_path()).await;
    let mut chapters = Vec::new();
    for project in &projects {
        for volume in &project.volumes {
            for chapter in &volume.chapters {
                let tra_path = volume
                    .dir
                    .join("translated")
                    .join(format!("ch_{:03}.md", chapter.number));
                let translated = std::fs::read_to_string(&tra_path).unwrap_or_default();
                let reasons_path = volume
                    .dir
                    .join(format!("review-reasons-{:02}.json", chapter.number));
                chapters.push(QaChapterView {
                    project_id: project.id.clone(),
                    project_title: project.title.clone(),
                    dir: project.dir.display().to_string(),
                    volume: volume.number,
                    chapter: chapter.number,
                    title: chapter.title.clone(),
                    status: status_str(chapter.status),
                    kind: kind_str(chapter.kind),
                    has_flags: has_flags(&translated, &reasons_path),
                });
            }
        }
    }
    let flagged = chapters.iter().filter(|c| c.has_flags).count() as u32;
    Json(QaListView {
        total: chapters.len() as u32,
        flagged,
        chapters,
    })
}

// ------------------------------------------------------------------- terms ---

fn is_cjk(ch: char) -> bool {
    matches!(ch as u32, 0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF)
}

fn has_cjk(text: &str) -> bool {
    text.chars().any(is_cjk)
}

fn has_latin(text: &str) -> bool {
    text.chars()
        .any(|c| c.is_ascii_alphabetic() || matches!(c, 'À'..='Ö' | 'Ø'..='ö' | 'ø'..='ÿ'))
}

const HEADER_TOKENS: &[&str] = &["id", "日本語", "source", "character"];
const HIGHLIGHT_TERM_CAP: usize = 1500;

/// `(term, tooltip)` pairs per side, longest first, capped — the
/// server equivalent of Streamlit `lexicon_highlights` (root domain
/// stores merged with volume body tables).
type TermPairs = Vec<(String, String)>;

fn lexicon_terms(project_dir: &Path, vol_dir: Option<&Path>) -> (TermPairs, TermPairs) {
    let mut raw: HashMap<String, (String, String)> = HashMap::new();
    let mut tra: HashMap<String, (String, String)> = HashMap::new();
    let add = |side: &mut HashMap<String, (String, String)>, term: &str, tip: String| {
        let t = term.trim();
        if t.is_empty() || (has_latin(t) && t.chars().count() < 2) {
            return;
        }
        side.entry(t.to_lowercase())
            .or_insert_with(|| (t.to_string(), tip));
    };

    let ws = Workspace::new(project_dir.to_path_buf(), 1);
    for term in glossary::load(&ws) {
        if HEADER_TOKENS.contains(&term.jp_term.trim().to_lowercase().as_str()) {
            continue;
        }
        let tip = format!(
            "{} · {} · {}",
            if term.translated_term.trim().is_empty() {
                term.jp_term.trim()
            } else {
                term.translated_term.trim()
            },
            term.category
                .as_deref()
                .map(str::trim)
                .filter(|c| !c.is_empty())
                .unwrap_or("—"),
            if glossary::blocks_automatic_update(&term) {
                "Protected"
            } else {
                "—"
            }
        );
        add(&mut raw, &term.jp_term, tip.clone());
        add(&mut tra, &term.translated_term, tip);
    }
    for c in characters::load(&ws) {
        let first_cell = if c.id.trim().is_empty() {
            c.jp_name.trim()
        } else {
            c.id.trim()
        };
        if HEADER_TOKENS.contains(&first_cell.to_lowercase().as_str()) {
            continue;
        }
        let tip = format!(
            "{} · {} · —",
            if c.translated_name.trim().is_empty() {
                c.jp_name.trim()
            } else {
                c.translated_name.trim()
            },
            c.speech_style
                .as_deref()
                .map(str::trim)
                .filter(|r| !r.is_empty())
                .unwrap_or("—")
        );
        add(&mut raw, &c.jp_name, tip.clone());
        add(&mut tra, &c.translated_name, tip.clone());
        for alias in &c.aliases {
            let alias = alias.trim();
            if alias.is_empty() {
                continue;
            }
            if has_cjk(alias) {
                add(&mut raw, alias, tip.clone());
            } else {
                add(&mut tra, alias, tip.clone());
            }
        }
    }

    // Volume body tables merge under the same rules (Streamlit parity).
    if let Some(vol_dir) = vol_dir {
        let glossary_body =
            crate::workspace::io::data_block::read_body(&vol_dir.join("GLOSSARY.md"));
        for row in lexicon_body::parse_glossary_body(&glossary_body) {
            if HEADER_TOKENS.contains(&row.source.trim().to_lowercase().as_str()) {
                continue;
            }
            let tip = format!(
                "{} · {} · {}",
                if row.target.trim().is_empty() {
                    row.source.trim()
                } else {
                    row.target.trim()
                },
                if row.category.trim().is_empty() {
                    "—"
                } else {
                    row.category.trim()
                },
                if row.protected { "Protected" } else { "—" }
            );
            add(&mut raw, &row.source, tip.clone());
            add(&mut tra, &row.target, tip);
        }
        let characters_body =
            crate::workspace::io::data_block::read_body(&vol_dir.join("CHARACTERS.md"));
        for row in lexicon_body::parse_characters_body(&characters_body) {
            let first_cell = if row.id.trim().is_empty() {
                row.character.trim()
            } else {
                row.id.trim()
            };
            if HEADER_TOKENS.contains(&first_cell.to_lowercase().as_str()) {
                continue;
            }
            let tip = format!(
                "{} · {} · —",
                if row.target.trim().is_empty() {
                    row.character.trim()
                } else {
                    row.target.trim()
                },
                if row.register.trim().is_empty() {
                    "—"
                } else {
                    row.register.trim()
                }
            );
            add(&mut raw, &row.character, tip.clone());
            add(&mut tra, &row.target, tip.clone());
            for alias in row.aliases.split(',') {
                let alias = alias.trim();
                if alias.is_empty() {
                    continue;
                }
                if has_cjk(alias) {
                    add(&mut raw, alias, tip.clone());
                } else {
                    add(&mut tra, alias, tip.clone());
                }
            }
        }
    }

    let longest = |side: HashMap<String, (String, String)>| -> Vec<(String, String)> {
        let mut values: Vec<(String, String)> = side.into_values().collect();
        values.sort_by_key(|(term, _)| std::cmp::Reverse(term.chars().count()));
        values.truncate(HIGHLIGHT_TERM_CAP);
        values
    };
    (longest(raw), longest(tra))
}

// --------------------------------------------------------------------- case ---

#[derive(Debug, Clone, Serialize)]
pub struct QaCaseView {
    pub project_id: String,
    /// Project directory name (case-header kicker).
    pub project_dir_name: String,
    pub volume: u32,
    pub chapter: u32,
    pub title: String,
    pub status: &'static str,
    pub kind: &'static str,
    pub has_flags: bool,
    pub raw: Option<String>,
    pub translated: Option<String>,
    pub reasons: Option<serde_json::Value>,
    /// `[term, tooltip]` pairs for highlight rendering.
    pub raw_terms: Vec<(String, String)>,
    pub tra_terms: Vec<(String, String)>,
}

struct CasePaths {
    project: crate::model::Project,
    volume: crate::model::Volume,
    chapter: crate::model::Chapter,
    raw_path: PathBuf,
    tra_path: PathBuf,
    reasons_path: PathBuf,
}

async fn resolve_case(state: &WebState, id: &str, vol: u32, ch: u32) -> Result<CasePaths, ApiErr> {
    let project = find_project(state, id)
        .await
        .ok_or_else(|| guard::not_found(format!("project not found: {id}")))?;
    let volume = project
        .volumes
        .iter()
        .find(|v| v.number == vol)
        .cloned()
        .ok_or_else(|| guard::not_found(format!("volume not found: Vol_{vol:02}")))?;
    let chapter = volume
        .chapters
        .iter()
        .find(|c| c.number == ch)
        .cloned()
        .ok_or_else(|| guard::not_found(format!("chapter not found: ch_{ch:03}")))?;
    Ok(CasePaths {
        raw_path: volume.dir.join("raw").join(format!("ch_{ch:03}.md")),
        tra_path: volume.dir.join("translated").join(format!("ch_{ch:03}.md")),
        reasons_path: volume.dir.join(format!("review-reasons-{ch:02}.json")),
        project: {
            let mut p = project;
            p.volumes.clear();
            p
        },
        volume,
        chapter,
    })
}

/// `GET /api/projects/{id}/chapters/{vol}/{ch}/case` — one QA case.
pub async fn get_case(
    State(state): State<WebState>,
    AxumPath((id, vol, ch)): AxumPath<(String, u32, u32)>,
) -> Result<Json<QaCaseView>, ApiErr> {
    let case = resolve_case(&state, &id, vol, ch).await?;
    let raw = std::fs::read_to_string(&case.raw_path).ok();
    let translated = std::fs::read_to_string(&case.tra_path).ok();
    let reasons = reasons_value(&case.reasons_path);
    let flags = has_flags(translated.as_deref().unwrap_or(""), &case.reasons_path);
    let (raw_terms, tra_terms) = lexicon_terms(&case.project.dir, Some(&case.volume.dir));
    Ok(Json(QaCaseView {
        project_id: case.project.id.clone(),
        project_dir_name: case
            .project
            .dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| case.project.id.clone()),
        volume: vol,
        chapter: ch,
        title: case.chapter.title.clone(),
        status: status_str(case.chapter.status),
        kind: kind_str(case.chapter.kind),
        has_flags: flags,
        raw,
        translated,
        reasons,
        raw_terms,
        tra_terms,
    }))
}

// ------------------------------------------------------------------- writes ---

#[derive(Debug, Deserialize)]
pub struct TranslationBody {
    pub text: String,
}

/// `PUT /api/projects/{id}/chapters/{vol}/{ch}/translation` — save the
/// edited translation (trailing newline ensured, atomic write).
pub async fn put_translation(
    State(state): State<WebState>,
    AxumPath((id, vol, ch)): AxumPath<(String, u32, u32)>,
    Json(body): Json<TranslationBody>,
) -> Result<Json<MessageView>, ApiErr> {
    let case = resolve_case(&state, &id, vol, ch).await?;
    guard::require_idle(&case.project.dir)?;
    let text = if body.text.ends_with('\n') || body.text.is_empty() {
        body.text.clone()
    } else {
        format!("{}\n", body.text)
    };
    crate::workspace::io::data_block::atomic_write(&case.tra_path, &text)
        .map_err(|e| guard::io_error(format!("save failed: {e}")))?;
    Ok(Json(MessageView {
        ok: true,
        message: "translation saved".to_string(),
        pid: None,
        requeued: None,
    }))
}

/// Drop review-needed markers + whole banner blocks (banner line plus
/// following `>`-quote/blank lines and the blank separator above it);
/// chunk markers and prose stay. Mirrors Streamlit `_clear_review_flags`
/// on top of the core banner predicate.
pub fn clear_review_flags(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if crate::workspace::translation::is_review_banner_line(lines[i]) {
            i += 1;
            while i < lines.len()
                && (lines[i].trim_start().starts_with('>') || lines[i].trim().is_empty())
            {
                i += 1;
            }
            while out.last().is_some_and(|l| l.trim().is_empty()) {
                out.pop();
            }
            continue;
        }
        if lines[i].contains(REVIEW_NEEDED_MARKER) {
            let stripped = lines[i].replace(REVIEW_NEEDED_MARKER, "");
            if stripped.trim().is_empty() {
                i += 1;
                continue;
            }
            out.push(stripped);
            i += 1;
            continue;
        }
        out.push(lines[i].to_string());
        i += 1;
    }
    let mut result = out.join("\n");
    if text.ends_with('\n') && !result.ends_with('\n') && !result.is_empty() {
        result.push('\n');
    }
    result
}

/// `POST /api/projects/{id}/chapters/{vol}/{ch}/approve` — clear all
/// review flags: rewrite the translation without markers/banners and
/// rename the reasons sidecar to `.json.cleared.bak`.
pub async fn post_approve(
    State(state): State<WebState>,
    AxumPath((id, vol, ch)): AxumPath<(String, u32, u32)>,
) -> Result<Json<MessageView>, ApiErr> {
    let case = resolve_case(&state, &id, vol, ch).await?;
    guard::require_idle(&case.project.dir)?;
    let current = std::fs::read_to_string(&case.tra_path).unwrap_or_default();
    let cleared = clear_review_flags(&current);
    crate::workspace::io::data_block::atomic_write(&case.tra_path, &cleared)
        .map_err(|e| guard::io_error(format!("approve failed: {e}")))?;
    if case.reasons_path.is_file() {
        let bak = case.reasons_path.with_extension("json.cleared.bak");
        std::fs::rename(&case.reasons_path, &bak)
            .map_err(|e| guard::io_error(format!("approve failed: {e}")))?;
    }
    Ok(Json(MessageView {
        ok: true,
        message: "review flags cleared".to_string(),
        pid: None,
        requeued: None,
    }))
}
