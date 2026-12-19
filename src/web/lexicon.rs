//! Lexicon & Style editor endpoints (Streamlit `views/lexicon.py` parity).
//!
//! Project-root GLOSSARY/CHARACTERS are read/written through the Rust
//! domain stores (data block authoritative, body re-rendered by the
//! core, writes under `lexicon_lock`) — the same semantics as the TUI
//! lexicon screen. Volume-scope files and STYLE.md are body files:
//! structured edits there render the body and write it preserving the
//! trailing `honya:data` block byte-identically. Raw mode edits the
//! body directly for every file.
//!
//! Save merge (audit F3): the client sends its full edited row list
//! plus `deleted_keys`; the server re-reads the store fresh, applies
//! edits/deletions by stable row key, appends rows it was not sent
//! (concurrent additions, filter-hidden rows kept client-side), and
//! only then writes — never a whole stale snapshot.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use axum::{
    Json,
    extract::{Path as AxumPath, Query, State},
};
use serde::{Deserialize, Serialize};

use crate::model::{Character, GlossaryTerm, Relationship, TargetLanguage, TermPolicy};
use crate::web::WebState;
use crate::web::actions::MessageView;
use crate::web::guard::{self, ApiErr};
use crate::web::lexicon_body;
use crate::web::projects::find_project;
use crate::workspace::Workspace;
use crate::workspace::domain::{characters, glossary};

pub const FILES: [&str; 3] = ["GLOSSARY.md", "CHARACTERS.md", "STYLE.md"];

#[derive(Debug, Deserialize)]
pub struct LexiconQuery {
    /// Volume number; absent = project root scope.
    pub vol: Option<u32>,
    /// `GLOSSARY.md` (default) | `CHARACTERS.md` | `STYLE.md`.
    pub file: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GlossaryRowDto {
    /// Stable row identity (term id, or `row-<n>`/`new-<n>` client keys).
    pub key: String,
    pub source: String,
    pub target: String,
    #[serde(default)]
    pub romaji: String,
    #[serde(default)]
    pub category: String,
    /// UI triple: preferred | strict | do-not-translate.
    #[serde(default = "default_policy")]
    pub policy: String,
    #[serde(default)]
    pub protected: bool,
    #[serde(default)]
    pub do_not_translate: bool,
    #[serde(default)]
    pub forbidden: String,
    #[serde(default)]
    pub first_ch: String,
    #[serde(default)]
    pub notes: String,
    /// Domain policy passthrough (hard_locked|preferred|forbidden|
    /// context_dependent) so lossless round-trips keep context rules.
    #[serde(default)]
    pub term_policy: String,
    #[serde(default)]
    pub context_rule: String,
}

fn default_policy() -> String {
    "preferred".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AltNameDto {
    pub jp: String,
    #[serde(default)]
    pub translated_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelationshipDto {
    pub target_id: String,
    pub relation: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CharacterRowDto {
    pub key: String,
    #[serde(default)]
    pub id: String,
    pub character: String,
    #[serde(default)]
    pub target: String,
    #[serde(default)]
    pub aliases: String,
    #[serde(default)]
    pub register: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub romaji: String,
    #[serde(default)]
    pub gender: String,
    #[serde(default)]
    pub honorific: String,
    #[serde(default)]
    pub first_ch: String,
    #[serde(default)]
    pub relations_text: String,
    #[serde(default)]
    pub relationships: Vec<RelationshipDto>,
    #[serde(default)]
    pub also_called: Vec<AltNameDto>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StyleView {
    pub fixed_lines: Vec<String>,
    pub rules: Vec<String>,
    pub line_count: usize,
    pub line_cap: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct LexiconView {
    pub project_id: String,
    /// `"root"` | `"vol"`.
    pub scope: String,
    pub volume: Option<u32>,
    pub file: String,
    pub rel_path: String,
    pub exists: bool,
    pub body: String,
    pub target_language: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub glossary: Option<Vec<GlossaryRowDto>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub characters: Option<Vec<CharacterRowDto>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub style: Option<StyleView>,
}

struct Scope {
    project: crate::model::Project,
    volume: Option<crate::model::Volume>,
    file: String,
    path: PathBuf,
}

impl Scope {
    fn workspace(&self) -> Workspace {
        Workspace::new(
            self.project.dir.clone(),
            self.volume.as_ref().map_or(1, |v| v.number),
        )
    }
    fn is_root(&self) -> bool {
        self.volume.is_none()
    }
}

async fn resolve_scope(state: &WebState, id: &str, query: &LexiconQuery) -> Result<Scope, ApiErr> {
    let project = find_project(state, id)
        .await
        .ok_or_else(|| guard::not_found(format!("project not found: {id}")))?;
    let file = query.file.clone().unwrap_or_else(|| FILES[0].to_string());
    if !FILES.contains(&file.as_str()) {
        return Err(guard::bad_request(format!("unknown lexicon file: {file}")));
    }
    let (volume, base) = match query.vol {
        Some(number) => {
            let volume = project
                .volumes
                .iter()
                .find(|v| v.number == number)
                .cloned()
                .ok_or_else(|| guard::not_found(format!("volume not found: Vol_{number:02}")))?;
            let base = volume.dir.clone();
            (Some(volume), base)
        }
        None => (None, project.dir.clone()),
    };
    Ok(Scope {
        path: base.join(&file),
        project,
        volume,
        file,
    })
}

fn rel_path(state: &WebState, path: &Path) -> String {
    path.strip_prefix(state.shelf_path())
        .unwrap_or(path)
        .display()
        .to_string()
}

fn target_code(project: &crate::model::Project) -> String {
    serde_json::to_value(project.target_language)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_else(|| "de".to_string())
}

// ----------------------------------------------------------------- DTO maps ---

fn glossary_key(term: &GlossaryTerm) -> String {
    if !term.id.trim().is_empty() {
        term.id.clone()
    } else {
        format!(
            "{}␀{}",
            term.jp_term.trim().to_lowercase(),
            term.category.as_deref().unwrap_or("").trim().to_lowercase()
        )
    }
}

fn ui_policy(policy: TermPolicy) -> &'static str {
    match policy {
        TermPolicy::HardLocked => "strict",
        TermPolicy::Forbidden => "do-not-translate",
        TermPolicy::Preferred | TermPolicy::ContextDependent => "preferred",
    }
}

fn term_policy_str(policy: TermPolicy) -> &'static str {
    match policy {
        TermPolicy::HardLocked => "hard_locked",
        TermPolicy::Preferred => "preferred",
        TermPolicy::Forbidden => "forbidden",
        TermPolicy::ContextDependent => "context_dependent",
    }
}

fn glossary_dto(term: &GlossaryTerm) -> GlossaryRowDto {
    let effective = glossary::effective_policy(term);
    let forbidden = if effective == TermPolicy::Forbidden {
        glossary::forbidden_renderings(term).join(", ")
    } else {
        term.forbidden_translations.join(", ")
    };
    GlossaryRowDto {
        key: glossary_key(term),
        source: term.jp_term.clone(),
        target: term.translated_term.clone(),
        romaji: term.romaji.clone().unwrap_or_default(),
        category: term.category.clone().unwrap_or_default(),
        policy: ui_policy(effective).to_string(),
        protected: matches!(term.protected, Some(true)) || effective == TermPolicy::HardLocked,
        do_not_translate: term.do_not_translate.unwrap_or(false),
        forbidden,
        first_ch: term
            .first_seen_chapter
            .map(|n| n.to_string())
            .unwrap_or_default(),
        notes: term.gloss.clone().unwrap_or_default(),
        term_policy: term_policy_str(effective).to_string(),
        context_rule: term.context_rule.clone().unwrap_or_default(),
    }
}

fn glossary_dto_from_body(row: &lexicon_body::BodyGlossaryRow, idx: usize) -> GlossaryRowDto {
    GlossaryRowDto {
        key: format!("row-{idx}"),
        source: row.source.clone(),
        target: row.target.clone(),
        romaji: row.romaji.clone(),
        category: row.category.clone(),
        policy: row.policy.clone(),
        protected: row.protected,
        do_not_translate: row.do_not_translate,
        forbidden: row.forbidden.clone(),
        first_ch: row.first_ch.clone(),
        notes: row.notes.clone(),
        term_policy: match row.policy.as_str() {
            "strict" => "hard_locked".into(),
            "do-not-translate" => "forbidden".into(),
            _ => "preferred".into(),
        },
        context_rule: String::new(),
    }
}

fn character_dto(c: &Character) -> CharacterRowDto {
    CharacterRowDto {
        key: if c.id.is_empty() {
            c.jp_name.clone()
        } else {
            c.id.clone()
        },
        id: c.id.clone(),
        character: c.jp_name.clone(),
        target: c.translated_name.clone(),
        aliases: c.aliases.join(", "),
        register: c.speech_style.clone().unwrap_or_default(),
        notes: c.notes.clone().unwrap_or_default(),
        romaji: c.romaji.clone().unwrap_or_default(),
        gender: c.gender.clone().unwrap_or_default(),
        honorific: c.honorific.clone().unwrap_or_default(),
        first_ch: c
            .first_seen_chapter
            .map(|n| n.to_string())
            .unwrap_or_default(),
        relations_text: c
            .relationships
            .iter()
            .map(|r| format!("{} → {}", r.relation, r.target_id))
            .collect::<Vec<_>>()
            .join("; "),
        relationships: c
            .relationships
            .iter()
            .map(|r| RelationshipDto {
                target_id: r.target_id.clone(),
                relation: r.relation.clone(),
            })
            .collect(),
        also_called: c
            .also_called
            .iter()
            .map(|a| AltNameDto {
                jp: a.jp.clone(),
                translated_name: a.translated_name.clone(),
                by: a.by.clone(),
            })
            .collect(),
    }
}

fn character_dto_from_body(row: &lexicon_body::BodyCharacterRow, idx: usize) -> CharacterRowDto {
    CharacterRowDto {
        key: format!("row-{idx}"),
        id: row.id.clone(),
        character: row.character.clone(),
        target: row.target.clone(),
        aliases: row.aliases.clone(),
        register: row.register.clone(),
        notes: row.notes.clone(),
        romaji: row.romaji.clone(),
        gender: row.gender.clone(),
        honorific: row.honorific.clone(),
        first_ch: row.first_ch.clone(),
        relations_text: row.relations.clone(),
        relationships: Vec::new(),
        also_called: Vec::new(),
    }
}

// ----------------------------------------------------------------------- GET ---

/// `GET /api/projects/{id}/lexicon?vol=<n>&file=<name>` — body +
/// structured rows (root scope from the domain stores, volume scope
/// parsed from the body tables).
pub async fn get_lexicon(
    State(state): State<WebState>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<LexiconQuery>,
) -> Result<Json<LexiconView>, ApiErr> {
    let scope = resolve_scope(&state, &id, &query).await?;
    let exists = scope.path.is_file();
    let body = if exists {
        crate::workspace::io::data_block::read_body(&scope.path)
    } else {
        String::new()
    };
    let mut view = LexiconView {
        project_id: scope.project.id.clone(),
        scope: if scope.is_root() { "root" } else { "vol" }.to_string(),
        volume: scope.volume.as_ref().map(|v| v.number),
        file: scope.file.clone(),
        rel_path: rel_path(&state, &scope.path),
        exists,
        body: body.clone(),
        target_language: target_code(&scope.project),
        glossary: None,
        characters: None,
        style: None,
    };
    match scope.file.as_str() {
        "GLOSSARY.md" => {
            view.glossary = Some(if scope.is_root() {
                glossary::load(&scope.workspace())
                    .iter()
                    .map(glossary_dto)
                    .collect()
            } else {
                lexicon_body::parse_glossary_body(&body)
                    .iter()
                    .enumerate()
                    .map(|(i, r)| glossary_dto_from_body(r, i))
                    .collect()
            });
        }
        "CHARACTERS.md" => {
            view.characters = Some(if scope.is_root() {
                characters::load(&scope.workspace())
                    .iter()
                    .map(character_dto)
                    .collect()
            } else {
                lexicon_body::parse_characters_body(&body)
                    .iter()
                    .enumerate()
                    .map(|(i, r)| character_dto_from_body(r, i))
                    .collect()
            });
        }
        _ => {
            let blocks = lexicon_body::parse_style_blocks(&body);
            view.style = Some(StyleView {
                fixed_lines: blocks
                    .iter()
                    .filter(|(fixed, _)| *fixed)
                    .map(|(_, text)| text.clone())
                    .collect(),
                rules: blocks
                    .iter()
                    .filter(|(fixed, _)| !*fixed)
                    .map(|(_, text)| text.clone())
                    .collect(),
                line_count: lexicon_body::style_line_count(&body),
                line_cap: lexicon_body::STYLE_LINE_CAP,
            });
        }
    }
    Ok(Json(view))
}

// ----------------------------------------------------------------- save merge ---

fn opt_str(s: &str) -> Option<String> {
    let t = s.trim();
    if t.is_empty() {
        None
    } else {
        Some(t.to_string())
    }
}

fn is_blank_glossary(row: &GlossaryRowDto) -> bool {
    row.source.trim().is_empty()
        && row.target.trim().is_empty()
        && row.romaji.trim().is_empty()
        && row.category.trim().is_empty()
        && row.forbidden.trim().is_empty()
        && row.first_ch.trim().is_empty()
        && row.notes.trim().is_empty()
        && !row.protected
        && !row.do_not_translate
}

fn is_blank_character(row: &CharacterRowDto) -> bool {
    row.character.trim().is_empty()
        && row.target.trim().is_empty()
        && row.aliases.trim().is_empty()
        && row.register.trim().is_empty()
        && row.notes.trim().is_empty()
        && row.romaji.trim().is_empty()
        && row.gender.trim().is_empty()
        && row.honorific.trim().is_empty()
        && row.first_ch.trim().is_empty()
}

/// Apply one submitted glossary DTO onto a fresh term clone (lossless:
/// id/memory/context_rule survive unless the DTO fields say otherwise).
fn apply_glossary(row: &GlossaryRowDto, term: &mut GlossaryTerm) -> Result<(), ApiErr> {
    if row.source.trim().is_empty() {
        return Err(guard::bad_request("Source is required.".into()));
    }
    term.jp_term = row.source.trim().to_string();
    term.translated_term = row.target.trim().to_string();
    term.romaji = opt_str(&row.romaji);
    term.category = opt_str(&row.category);
    if !row.context_rule.trim().is_empty() || term.context_rule.is_none() {
        term.context_rule = opt_str(&row.context_rule);
    }
    term.gloss = opt_str(&row.notes);
    term.first_seen_chapter = row.first_ch.trim().parse::<u32>().ok();
    match row.policy.as_str() {
        "strict" => {
            term.policy = Some(TermPolicy::HardLocked);
            term.protected = Some(true);
        }
        "do-not-translate" => {
            term.policy = Some(TermPolicy::Forbidden);
            term.do_not_translate = Some(true);
            term.protected = if row.protected {
                Some(true)
            } else {
                term.protected
            };
        }
        "preferred" => {
            if row.term_policy == "context_dependent"
                && glossary::effective_policy(term) == TermPolicy::ContextDependent
            {
                // Untouched context-dependent row: keep its rule.
            } else {
                term.policy = Some(TermPolicy::Preferred);
            }
            term.protected = Some(row.protected);
            term.do_not_translate = Some(row.do_not_translate);
        }
        other => {
            return Err(guard::bad_request(format!("unknown policy: {other}")));
        }
    }
    let mut forbidden: Vec<String> = row
        .forbidden
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    if term.policy == Some(TermPolicy::Forbidden) {
        // The translated term itself already counts as forbidden
        // rendering; storing it twice would double it in the body.
        forbidden.retain(|f| f.to_lowercase() != term.translated_term.to_lowercase());
    }
    term.forbidden_translations = forbidden;
    Ok(())
}

fn apply_character(row: &CharacterRowDto, c: &mut Character) -> Result<(), ApiErr> {
    if row.character.trim().is_empty() {
        return Err(guard::bad_request("Character is required.".into()));
    }
    c.jp_name = row.character.trim().to_string();
    c.translated_name = row.target.trim().to_string();
    c.romaji = opt_str(&row.romaji);
    c.gender = opt_str(&row.gender);
    c.honorific = opt_str(&row.honorific);
    c.speech_style = opt_str(&row.register);
    c.notes = opt_str(&row.notes);
    c.first_seen_chapter = row.first_ch.trim().parse::<u32>().ok();
    c.aliases = row
        .aliases
        .split(',')
        .map(str::trim)
        .filter(|a| !a.is_empty())
        .map(str::to_string)
        .collect();
    if !row.relationships.is_empty() {
        c.relationships = row
            .relationships
            .iter()
            .map(|r| Relationship {
                target_id: r.target_id.clone(),
                relation: r.relation.clone(),
            })
            .collect();
    }
    if !row.also_called.is_empty() {
        c.also_called = row
            .also_called
            .iter()
            .map(|a| crate::model::AltName {
                jp: a.jp.clone(),
                translated_name: a.translated_name.clone(),
                by: a.by.clone(),
            })
            .collect();
    }
    Ok(())
}

// ----------------------------------------------------------------------- PUT ---

#[derive(Debug, Deserialize)]
pub struct LexiconPutBody {
    #[serde(default)]
    pub glossary: Option<Vec<GlossaryRowDto>>,
    #[serde(default)]
    pub characters: Option<Vec<CharacterRowDto>>,
    #[serde(default)]
    pub style_rules: Option<Vec<String>>,
    /// Row keys the client deleted (never sent as rows).
    #[serde(default)]
    pub deleted_keys: Vec<String>,
}

/// `PUT /api/projects/{id}/lexicon?vol=&file=` — structured save with
/// the server-side fresh merge described in the module docs.
pub async fn put_lexicon(
    State(state): State<WebState>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<LexiconQuery>,
    Json(body): Json<LexiconPutBody>,
) -> Result<Json<MessageView>, ApiErr> {
    let scope = resolve_scope(&state, &id, &query).await?;
    guard::require_idle(&scope.project.dir)?;
    if !scope.path.is_file() && scope.file != "STYLE.md" {
        return Err(guard::not_found(format!(
            "{} not found — create it in the project or volume directory first",
            scope.file
        )));
    }
    let deleted: HashSet<String> = body.deleted_keys.iter().cloned().collect();
    match scope.file.as_str() {
        "GLOSSARY.md" => save_glossary(&scope, &body, &deleted),
        "CHARACTERS.md" => save_characters(&scope, &body, &deleted),
        _ => save_style(&scope, &body),
    }?;
    Ok(Json(MessageView {
        ok: true,
        message: "saved — data block kept intact".to_string(),
        pid: None,
        requeued: None,
    }))
}

fn save_glossary(
    scope: &Scope,
    body: &LexiconPutBody,
    deleted: &HashSet<String>,
) -> Result<(), ApiErr> {
    let rows = body
        .glossary
        .as_ref()
        .ok_or_else(|| guard::bad_request("glossary rows are required".into()))?;
    let kept: Vec<&GlossaryRowDto> = rows.iter().filter(|r| !is_blank_glossary(r)).collect();
    let lang: TargetLanguage = scope.project.target_language;
    if scope.is_root() {
        let ws = scope.workspace();
        let fresh = glossary::load(&ws);
        let by_key: HashMap<String, GlossaryTerm> =
            fresh.iter().map(|t| (glossary_key(t), t.clone())).collect();
        let mut submitted: HashSet<String> = HashSet::new();
        let mut merged: Vec<GlossaryTerm> = Vec::new();
        for row in &kept {
            submitted.insert(row.key.clone());
            let mut term = by_key.get(&row.key).cloned().unwrap_or_default();
            apply_glossary(row, &mut term)?;
            merged.push(term);
        }
        for term in fresh {
            let key = glossary_key(&term);
            if !submitted.contains(&key) && !deleted.contains(&key) {
                merged.push(term);
            }
        }
        glossary::replace_all(&ws, merged)
            .map_err(|e| guard::io_error(format!("save failed: {e}")))?;
    } else {
        let existing = crate::workspace::io::data_block::read_body(&scope.path);
        let fresh_rows = lexicon_body::parse_glossary_body(&existing);
        let mut merged: Vec<GlossaryTerm> = Vec::new();
        let mut submitted: HashSet<String> = HashSet::new();
        for row in &kept {
            submitted.insert(row.key.clone());
            let mut term = GlossaryTerm::default();
            apply_glossary(row, &mut term)?;
            merged.push(term);
        }
        for (i, fr) in fresh_rows.iter().enumerate() {
            let key = format!("row-{i}");
            if !submitted.contains(&key) && !deleted.contains(&key) {
                let mut term = GlossaryTerm::default();
                let dto = glossary_dto_from_body(fr, i);
                apply_glossary(&dto, &mut term)?;
                merged.push(term);
            }
        }
        let rendered = glossary::render_table_for_language(&merged, lang);
        crate::workspace::io::data_block::write_body(&scope.path, &rendered)
            .map_err(|e| guard::io_error(format!("save failed: {e}")))?;
    }
    Ok(())
}

fn save_characters(
    scope: &Scope,
    body: &LexiconPutBody,
    deleted: &HashSet<String>,
) -> Result<(), ApiErr> {
    let rows = body
        .characters
        .as_ref()
        .ok_or_else(|| guard::bad_request("character rows are required".into()))?;
    let kept: Vec<&CharacterRowDto> = rows.iter().filter(|r| !is_blank_character(r)).collect();
    let lang: TargetLanguage = scope.project.target_language;
    if scope.is_root() {
        let ws = scope.workspace();
        let fresh = characters::load(&ws);
        let by_key: HashMap<String, Character> = fresh
            .iter()
            .map(|c| {
                (
                    if c.id.is_empty() {
                        c.jp_name.clone()
                    } else {
                        c.id.clone()
                    },
                    c.clone(),
                )
            })
            .collect();
        let mut submitted: HashSet<String> = HashSet::new();
        let mut merged: Vec<Character> = Vec::new();
        for row in &kept {
            submitted.insert(row.key.clone());
            let mut c = by_key.get(&row.key).cloned().unwrap_or_default();
            apply_character(row, &mut c)?;
            merged.push(c);
        }
        for c in fresh {
            let key = if c.id.is_empty() {
                c.jp_name.clone()
            } else {
                c.id.clone()
            };
            if !submitted.contains(&key) && !deleted.contains(&key) {
                merged.push(c);
            }
        }
        let removed: Vec<String> = deleted
            .iter()
            .filter(|k| !submitted.contains(*k))
            .cloned()
            .collect();
        characters::replace_all(&ws, merged, &removed)
            .map_err(|e| guard::io_error(format!("save failed: {e}")))?;
    } else {
        let existing = crate::workspace::io::data_block::read_body(&scope.path);
        let fresh_rows = lexicon_body::parse_characters_body(&existing);
        let mut merged: Vec<Character> = Vec::new();
        let mut submitted: HashSet<String> = HashSet::new();
        for row in &kept {
            submitted.insert(row.key.clone());
            let mut c = Character::default();
            apply_character(row, &mut c)?;
            merged.push(c);
        }
        for (i, fr) in fresh_rows.iter().enumerate() {
            let key = format!("row-{i}");
            if !submitted.contains(&key) && !deleted.contains(&key) {
                let dto = character_dto_from_body(fr, i);
                let mut c = Character::default();
                apply_character(&dto, &mut c)?;
                merged.push(c);
            }
        }
        let rendered = characters::render_table_for_language(&merged, lang);
        crate::workspace::io::data_block::write_body(&scope.path, &rendered)
            .map_err(|e| guard::io_error(format!("save failed: {e}")))?;
    }
    Ok(())
}

fn save_style(scope: &Scope, body: &LexiconPutBody) -> Result<(), ApiErr> {
    let rules = body
        .style_rules
        .as_ref()
        .ok_or_else(|| guard::bad_request("style_rules are required".into()))?;
    let existing = crate::workspace::io::data_block::read_body(&scope.path);
    let blocks = lexicon_body::parse_style_blocks(&existing);
    let rendered = lexicon_body::render_style_blocks(&blocks, rules);
    crate::workspace::io::data_block::write_body(&scope.path, &rendered)
        .map_err(|e| guard::io_error(format!("save failed: {e}")))?;
    Ok(())
}

// ----------------------------------------------------------------------- raw ---

#[derive(Debug, Deserialize)]
pub struct RawBody {
    pub body: String,
}

/// `PUT /api/projects/{id}/lexicon/raw` — raw Markdown body edit; the
/// trailing `honya:data` block is preserved byte-identically.
pub async fn put_lexicon_raw(
    State(state): State<WebState>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<LexiconQuery>,
    Json(body): Json<RawBody>,
) -> Result<Json<MessageView>, ApiErr> {
    let scope = resolve_scope(&state, &id, &query).await?;
    guard::require_idle(&scope.project.dir)?;
    if !scope.path.is_file() {
        return Err(guard::not_found(format!("{} not found", scope.file)));
    }
    crate::workspace::io::data_block::write_body(&scope.path, &body.body)
        .map_err(|e| guard::io_error(format!("save failed: {e}")))?;
    Ok(Json(MessageView {
        ok: true,
        message: "saved — data block byte-identical".to_string(),
        pid: None,
        requeued: None,
    }))
}
