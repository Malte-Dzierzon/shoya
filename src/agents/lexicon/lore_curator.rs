//! Lore Curator: consolidate one chapter digest into the additive roster layer.
//!
//! The Curator runs *beside* chapter translation, never inside it. Per
//! chapter it reads a short digest (new faces, new abilities/ranks/factions,
//! relationship shifts, fresh terms) plus the active roster/term snapshot,
//! and returns a [`CuratorDelta`] through strict `curator_result` JSON. The
//! apply step only ever adds: aliases append, notes append, relationships
//! union, established renderings stay, protected glossary rows refuse.
//!
//! # Async embedding (no `flow.rs` edit in this slice)
//!
//! [`spawn_curate_join_handle`] is `tokio::spawn`-compatible and returns the
//! join handle the chapter flow joins later. Planned join point, owned by the
//! flow (not this module):
//!
//! 1. After chapter N commits, snapshot the roster/term map for N+1.
//! 2. Spawn the curator on N's digest with that snapshot — it runs in
//!    parallel while chunk N+1 translates.
//! 3. Join the handle *before* commit(N+1) and apply the delta, so N+1
//!    commits on a roster that already knows N's lore.
//!
//! The task holds no `std::sync::Mutex` across `.await` and sets no total
//! timeout: staleness is bounded by the join point itself, and a failed or
//! slow curator resolves to an empty delta (best-effort, never blocking).
//!
//! # Profile condense cadence
//!
//! [`maybe_condense_profiles`] trims overlong character notes every 6th
//! chapter (`chapter_no % 6 == 0`, mirroring the style-refine cadence) and
//! [`curator_volume_end_hook`] trims once more at the volume end. Trimming
//! keeps every `Register:` marker plus the first content lines, so the core
//! and the register rules survive compaction.
//!
//! # Prompt order (KV-cache)
//!
//! Static first: STYLE.md + volume bible prefix the system prompt via
//! [`curator_system_prompt`]. Variable last: the user message from
//! [`build_curator_user_msg`] carries active entries, the term map,
//! continuity notes, then the digest. No lore names appear in this file —
//! only generic labels (`Ability:`, `Rank:`, `Faction:`, `Register:`).

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::agents::lexicon::prompts::{
    build_curator_user_msg, curator_system_for_source, with_style_bible_block,
};
use crate::llm::client::LlmClient;
use crate::llm::structured::chat_structured;
use crate::llm::{ChatRequest, Message, Usage};
use crate::model::{
    AgentModel, Character, GlossaryTerm, MemoryMeta, Relationship, SourceLanguage, TargetLanguage,
};
use crate::workspace::Workspace;

use super::memory_model;

/// One roster entry the digest refines, additively. Abilities, ranks and
/// factions fold into appended note lines (`Ability: …`); `register_change`
/// (`Du`/`Sie`) only fills a missing `Register:` marker, never flips one.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CuratorCharacterUpdate {
    /// Roster `id` receiving the additions; unknown ids are skipped as no-ops.
    #[serde(default)]
    pub target_id: String,
    #[serde(default)]
    pub add_aliases: Vec<String>,
    #[serde(default)]
    pub add_abilities: Vec<String>,
    #[serde(default)]
    pub add_ranks: Vec<String>,
    #[serde(default)]
    pub add_factions: Vec<String>,
    #[serde(default)]
    pub add_relationships: Vec<Relationship>,
    /// Desired address register (`Du`/`Sie`); additive only.
    #[serde(default)]
    pub register_change: Option<String>,
    #[serde(default)]
    pub notes_append: Option<String>,
}

/// One chapter's consolidated lore: missed faces, roster refinements, terms.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CuratorDelta {
    #[serde(default)]
    pub missed_characters: Vec<Character>,
    #[serde(default)]
    pub character_updates: Vec<CuratorCharacterUpdate>,
    #[serde(default)]
    pub new_terms: Vec<GlossaryTerm>,
}

/// What [`apply_curator_delta`] filed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CuratorApplyOutcome {
    pub characters_added: usize,
    pub characters_updated: usize,
    pub terms_inserted: usize,
    pub terms_updated: usize,
    pub terms_protected: usize,
}

/// Strict `curator_result` schema for [`CuratorDelta`]. Presence is strict
/// (every struct field is required, empty string/array when unknown) while
/// parsing stays lenient through `#[serde(default)]` on every field.
pub fn curator_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["missed_characters", "character_updates", "new_terms"],
        "properties": {
            "missed_characters": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["id", "jp_name", "translated_name", "romaji", "gender", "honorific", "speech_style", "notes", "aliases", "relationships"],
                    "properties": {
                        "id": { "type": "string" },
                        "jp_name": { "type": "string" },
                        "translated_name": { "type": "string" },
                        "romaji": { "type": "string" },
                        "gender": { "type": "string" },
                        "honorific": { "type": "string" },
                        "speech_style": { "type": "string" },
                        "notes": { "type": "string" },
                        "aliases": { "type": "array", "items": { "type": "string" } },
                        "relationships": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "additionalProperties": false,
                                "required": ["target_id", "relation"],
                                "properties": {
                                    "target_id": { "type": "string" },
                                    "relation": { "type": "string" }
                                }
                            }
                        }
                    }
                }
            },
            "character_updates": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["target_id", "add_aliases", "add_abilities", "add_ranks", "add_factions", "add_relationships", "register_change", "notes_append"],
                    "properties": {
                        "target_id": { "type": "string" },
                        "add_aliases": { "type": "array", "items": { "type": "string" } },
                        "add_abilities": { "type": "array", "items": { "type": "string" } },
                        "add_ranks": { "type": "array", "items": { "type": "string" } },
                        "add_factions": { "type": "array", "items": { "type": "string" } },
                        "add_relationships": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "additionalProperties": false,
                                "required": ["target_id", "relation"],
                                "properties": {
                                    "target_id": { "type": "string" },
                                    "relation": { "type": "string" }
                                }
                            }
                        },
                        "register_change": { "type": "string" },
                        "notes_append": { "type": "string" }
                    }
                }
            },
            "new_terms": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["jp_term", "translated_term", "category", "gloss"],
                    "properties": {
                        "jp_term": { "type": "string" },
                        "translated_term": { "type": "string" },
                        "category": { "type": "string" },
                        "gloss": { "type": "string" }
                    }
                }
            }
        }
    })
}

/// Static system prompt for the curator: STYLE.md + volume bible first, so
/// the KV-cache stays hot across chapters of one volume.
pub fn curator_system_prompt(
    target: TargetLanguage,
    source: SourceLanguage,
    style_md: &str,
    bible_md: &str,
) -> String {
    with_style_bible_block(
        &curator_system_for_source(target, source),
        style_md,
        bible_md,
    )
}

/// Build the variable user message: active roster, term map, continuity,
/// digest last (see [`build_curator_user_msg`]).
pub fn curator_user_msg(
    active_characters: &str,
    term_map: &str,
    continuity_notes: &str,
    chapter_digest: &str,
) -> String {
    build_curator_user_msg(
        active_characters,
        term_map,
        continuity_notes,
        chapter_digest,
    )
}

/// Outcome of a spawned curator task. `Err` carries the display string so
/// the join site can log it and fall back to an empty delta.
pub type CuratorSpawnResult = Result<(CuratorDelta, Usage), String>;

/// Spawn the curator turn as a `tokio` task and hand back its join handle.
///
/// The future holds no `std::sync::Mutex` across `.await` and applies no
/// total timeout itself — the pipeline join bounds it by `cfg.timeout()`
/// (abort + log-and-skip on expiry; see `pipeline::curator`). The caller
/// owns the snapshot the digest was built from; on join/LLM failure the
/// caller applies [`CuratorDelta::default()`].
pub fn spawn_curate_join_handle(
    client: Arc<dyn LlmClient>,
    model: AgentModel,
    system: String,
    user_msg: String,
    chapter: u32,
) -> tokio::task::JoinHandle<CuratorSpawnResult> {
    tokio::spawn(async move {
        let req = ChatRequest {
            model: model.model.clone(),
            messages: vec![Message::system(system), Message::user(user_msg)],
            temperature: Some(0.2),
            reasoning: model.reasoning_param(),
            ..ChatRequest::default()
        };
        crate::debug::calls::with_scope(
            Some(crate::debug::bus::DebugScope::new("curator").with_chapter(chapter)),
            chat_structured::<CuratorDelta>(&*client, req, "curator_result", curator_schema(), 1),
        )
        .await
        .map_err(|e| e.to_string())
    })
}

/// Fold one update's lore additions into appended note lines. Generic labels
/// only (`Ability:`, `Rank:`, `Faction:`, `Register:`) — never lore names.
fn update_notes_text(u: &CuratorCharacterUpdate) -> Option<String> {
    let mut lines: Vec<String> = Vec::new();
    for a in &u.add_abilities {
        if !a.trim().is_empty() {
            lines.push(format!("Ability: {}", a.trim()));
        }
    }
    for r in &u.add_ranks {
        if !r.trim().is_empty() {
            lines.push(format!("Rank: {}", r.trim()));
        }
    }
    for f in &u.add_factions {
        if !f.trim().is_empty() {
            lines.push(format!("Faction: {}", f.trim()));
        }
    }
    if let Some(rc) = u.register_change.as_deref()
        && !rc.trim().is_empty()
    {
        lines.push(format!("Register: {}", rc.trim()));
    }
    if let Some(n) = u.notes_append.as_deref() {
        for line in n.lines().map(str::trim).filter(|l| !l.is_empty()) {
            lines.push(line.to_string());
        }
    }
    if lines.is_empty() {
        None
    } else {
        Some(lines.join("\n"))
    }
}

/// File one curator delta additively. Missed faces go through
/// `upsert_keep_translation` (established names survive); updates append via
/// `curator_apply_update` (aliases/notes/relationships only); terms go
/// through the curator guard with `force = false` so protected rows and the
/// `(source, persona)` compound key keep their locks. Every write funnels
/// into `data_block::write_with_data` (atomic temp-flush-rename).
pub fn apply_curator_delta(
    ws: &Workspace,
    delta: &CuratorDelta,
) -> std::io::Result<CuratorApplyOutcome> {
    use crate::workspace::characters;
    use crate::workspace::glossary::GlossaryUpsertOutcome;
    use crate::workspace::glossary::curator_guard::curator_upsert;

    let mut out = CuratorApplyOutcome::default();
    for c in &delta.missed_characters {
        if c.jp_name.trim().is_empty() {
            continue;
        }
        let mut character = c.clone();
        memory_model::stamp_curator_character(ws, &mut character);
        match characters::upsert_keep_translation(ws, character, &characters::Alignment::default())
        {
            Ok(characters::CharacterUpsertOutcome::Inserted) => out.characters_added += 1,
            Ok(characters::CharacterUpsertOutcome::InsertedWithCandidates { .. }) => {
                out.characters_added += 1
            }
            Ok(characters::CharacterUpsertOutcome::Merged { .. }) => out.characters_updated += 1,
            Ok(characters::CharacterUpsertOutcome::SkippedRemoved { .. }) => {}
            Err(e) => return Err(e),
        }
    }
    let mut update_memory = MemoryMeta::default();
    memory_model::stamp_curator_guess(ws, &mut update_memory);
    for u in &delta.character_updates {
        if u.target_id.trim().is_empty() {
            continue;
        }
        match characters::curator_apply_update_with_memory(
            ws,
            &u.target_id,
            &u.add_aliases,
            update_notes_text(u).as_deref(),
            &u.add_relationships,
            &update_memory,
        ) {
            Ok(true) => out.characters_updated += 1,
            Ok(false) => {}
            Err(e) => return Err(e),
        }
    }
    for t in &delta.new_terms {
        if t.jp_term.trim().is_empty() {
            continue;
        }
        let mut term = t.clone();
        memory_model::stamp_curator_term(ws, &mut term);
        match curator_upsert(ws, term) {
            Ok(GlossaryUpsertOutcome::Inserted) => out.terms_inserted += 1,
            Ok(GlossaryUpsertOutcome::Updated) => out.terms_updated += 1,
            Ok(GlossaryUpsertOutcome::Protected { .. }) => out.terms_protected += 1,
            Err(e) => return Err(e),
        }
    }
    Ok(out)
}

/// True on curator cadence: every 6th chapter, mirroring style-refine.
pub fn should_condense_profiles(chapter_no: u32) -> bool {
    chapter_no != 0 && chapter_no.is_multiple_of(6)
}

/// Content lines kept per profile besides `Register:` markers.
pub const CONDENSE_KEEP_LINES: usize = 12;
/// Notes at or below this line count are left byte-identical (no churn).
pub const CONDENSE_MIN_LINES: usize = 14;

/// Pure profile compaction: keep every `Register:` marker plus the first
/// [`CONDENSE_KEEP_LINES`] content lines. `None` when there is nothing
/// worth storing.
pub fn condense_notes_for_storage(notes: Option<&str>) -> Option<String> {
    let text = notes?;
    let mut kept: Vec<&str> = Vec::new();
    let mut content_kept = 0usize;
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if line.to_lowercase().starts_with("register:") {
            if !kept.contains(&line) {
                kept.push(line);
            }
        } else if content_kept < CONDENSE_KEEP_LINES {
            content_kept += 1;
            kept.push(line);
        }
    }
    if kept.is_empty() {
        None
    } else {
        Some(kept.join("\n"))
    }
}
pub fn maybe_condense_profiles(ws: &Workspace, chapter_no: u32) -> std::io::Result<usize> {
    if !should_condense_profiles(chapter_no) {
        return Ok(0);
    }
    condense_all_profiles(ws)
}

/// Volume-end hook: compact every overlong profile once, regardless of the
/// chapter cadence. Core facts and register markers survive; dropped lines
/// are the overflow tail only.
pub fn curator_volume_end_hook(ws: &Workspace) -> std::io::Result<usize> {
    condense_all_profiles(ws)
}

fn condense_all_profiles(ws: &Workspace) -> std::io::Result<usize> {
    use crate::workspace::characters;

    let mut trimmed = 0usize;
    // The roster scan only picks candidate ids; each compaction re-reads the
    // entry fresh under the write lock and touches only `notes`, so entries
    // edited/merged/removed since the scan are never clobbered or revived.
    for c in characters::load(ws) {
        let overlong = c
            .notes
            .as_deref()
            .map_or(0, |n| n.lines().filter(|l| !l.trim().is_empty()).count())
            > CONDENSE_MIN_LINES;
        if !overlong {
            continue;
        }
        let mut did = false;
        let applied = characters::update_entry_fields(ws, &c.id, |entry| {
            let count = entry
                .notes
                .as_deref()
                .map_or(0, |n| n.lines().filter(|l| !l.trim().is_empty()).count());
            if count > CONDENSE_MIN_LINES
                && let Some(compact) = condense_notes_for_storage(entry.notes.as_deref())
            {
                entry.notes = Some(compact);
                did = true;
            }
        })?;
        if applied && did {
            trimmed += 1;
        }
    }
    Ok(trimmed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{CanonTier, Provenance, TermPolicy};

    #[test]
    fn curator_schema_demands_the_delta_shape_strictly() {
        let schema = curator_schema();
        let text = match serde_json::to_string(&schema) {
            Ok(s) => s,
            Err(e) => {
                panic!("schema must serialize: {e}");
            }
        };
        for key in [
            "missed_characters",
            "character_updates",
            "new_terms",
            "target_id",
            "jp_term",
            "translated_term",
            "additionalProperties",
        ] {
            assert!(text.contains(key), "schema carries {key}");
        }
        assert!(text.contains("false"), "strict object shape");
    }

    /// Strict-mode providers reject any object schema whose `required`
    /// omits a declared property (measured: 125 wire HTTP 400s on
    /// `curator_result`, each paying a minimal-payload retry round-trip).
    /// Walk the whole schema: every `properties` object must list every
    /// key in `required`.
    #[test]
    fn curator_schema_required_covers_every_property() {
        fn walk(node: &serde_json::Value) {
            match node {
                serde_json::Value::Object(map) => {
                    if let Some(serde_json::Value::Object(props)) = map.get("properties") {
                        let required: Vec<&str> = map
                            .get("required")
                            .and_then(serde_json::Value::as_array)
                            .map(|a| a.iter().filter_map(serde_json::Value::as_str).collect())
                            .unwrap_or_default();
                        for key in props.keys() {
                            assert!(
                                required.contains(&key.as_str()),
                                "property {key} declared but not required (strict providers 400)"
                            );
                        }
                    }
                    for v in map.values() {
                        walk(v);
                    }
                }
                serde_json::Value::Array(items) => {
                    for v in items {
                        walk(v);
                    }
                }
                _ => {}
            }
        }
        walk(&curator_schema());
        // The relationship fields the fallback used to carry must stay
        // emittable under the strict schema.
        let text = serde_json::to_string(&curator_schema()).expect("schema serializes");
        assert!(
            text.contains("add_relationships"),
            "schema carries add_relationships"
        );
        assert!(
            text.contains("\"relationships\""),
            "schema carries relationships"
        );
    }

    #[test]
    fn curator_delta_parses_a_minimal_strict_payload() {
        let raw = serde_json::json!({
            "missed_characters": [],
            "character_updates": [{ "target_id": "c1" }],
            "new_terms": [{ "jp_term": "Harbor", "translated_term": "Hafen" }]
        });
        let delta: CuratorDelta = match serde_json::from_value(raw) {
            Ok(d) => d,
            Err(e) => {
                panic!("minimal payload must parse: {e}");
            }
        };
        assert_eq!(delta.missed_characters.len(), 0);
        assert_eq!(delta.character_updates.len(), 1);
        assert_eq!(delta.new_terms.len(), 1);
        assert!(delta.character_updates[0].add_aliases.is_empty());
    }

    #[test]
    fn condense_runs_on_every_sixth_chapter_only() {
        assert!(!should_condense_profiles(0));
        assert!(!should_condense_profiles(5));
        assert!(should_condense_profiles(6));
        assert!(!should_condense_profiles(7));
        assert!(should_condense_profiles(12));
    }

    #[test]
    fn condense_keeps_register_markers_and_core_lines() {
        let mut long = String::from("Register: Sie\ncore fact\n");
        for i in 0..30 {
            long.push_str(&format!("overflow line {i}\n"));
        }
        let compact = match condense_notes_for_storage(Some(&long)) {
            Some(c) => c,
            None => {
                panic!("long notes must compact");
            }
        };
        assert!(compact.contains("Register: Sie"), "{compact}");
        assert!(compact.contains("core fact"), "{compact}");
        assert!(!compact.contains("overflow line 29"), "{compact}");
        assert!(condense_notes_for_storage(None).is_none());
        assert!(condense_notes_for_storage(Some("  \n ")).is_none());
    }

    fn temp_ws(tag: &str) -> Option<(std::path::PathBuf, Workspace)> {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?;
        let base = std::env::temp_dir().join(format!(
            "shoya_lore_curator_{tag}_{}_{}",
            std::process::id(),
            stamp.as_nanos()
        ));
        if std::fs::create_dir_all(&base).is_err() {
            return None;
        }
        Some((base.clone(), Workspace::new(base, 1)))
    }

    #[test]
    fn curator_apply_delta_adds_character_and_guards_protected_term() {
        use crate::workspace::glossary;

        let Some((_dir, ws)) = temp_ws("apply") else {
            return;
        };
        let mut locked = GlossaryTerm {
            jp_term: "Gate".to_string(),
            translated_term: "Tor".to_string(),
            policy: Some(TermPolicy::HardLocked),
            ..Default::default()
        };
        locked.protected = Some(true);
        if glossary::upsert(&ws, locked).is_err() {
            panic!("protected fixture failed");
        }
        let delta = CuratorDelta {
            missed_characters: vec![Character {
                id: "c9".to_string(),
                jp_name: "New Face".to_string(),
                translated_name: "Neu".to_string(),
                ..Default::default()
            }],
            character_updates: vec![CuratorCharacterUpdate {
                target_id: "absent".to_string(),
                ..Default::default()
            }],
            new_terms: vec![
                GlossaryTerm {
                    jp_term: "Gate".to_string(),
                    translated_term: "Pforte".to_string(),
                    ..Default::default()
                },
                GlossaryTerm {
                    jp_term: "Harbor".to_string(),
                    translated_term: "Hafen".to_string(),
                    ..Default::default()
                },
            ],
        };
        let out = match apply_curator_delta(&ws, &delta) {
            Ok(o) => o,
            Err(e) => {
                panic!("apply failed: {e}");
            }
        };
        assert_eq!(out.characters_added, 1, "{out:?}");
        assert_eq!(out.terms_inserted, 1, "{out:?}");
        assert_eq!(out.terms_protected, 1, "{out:?}");
        let roster = crate::workspace::characters::load(&ws);
        assert!(
            roster
                .iter()
                .any(|c| c.id == "c9" && c.translated_name == "Neu"),
            "{roster:?}"
        );
        let mut gate_kept = false;
        for t in glossary::load(&ws) {
            if t.jp_term == "Gate" {
                gate_kept = t.translated_term == "Tor";
            }
        }
        assert!(gate_kept, "protected rendering survives curator apply");
    }

    #[test]
    fn curator_stamps_speculative_memory_metadata() {
        let Some((_dir, ws)) = temp_ws("memory_stamp") else {
            return;
        };
        let delta = CuratorDelta {
            missed_characters: vec![Character {
                id: "c1".to_string(),
                jp_name: "New Face".to_string(),
                translated_name: "Neu".to_string(),
                ..Default::default()
            }],
            character_updates: Vec::new(),
            new_terms: vec![GlossaryTerm {
                jp_term: "Harbor".to_string(),
                translated_term: "Hafen".to_string(),
                ..Default::default()
            }],
        };
        let out = apply_curator_delta(&ws, &delta).expect("apply curator delta");
        assert_eq!(out.characters_added, 1);
        assert_eq!(out.terms_inserted, 1);
        let version = super::memory_model::current_version(&ws);

        let chars = crate::workspace::characters::load(&ws);
        let c = chars
            .iter()
            .find(|c| c.id == "c1")
            .expect("curated character");
        assert_eq!(c.memory.provenance, Provenance::Vermutung);
        assert_eq!(c.memory.canon_tier, CanonTier::Project);
        assert_eq!(c.memory.volume, Some(1));
        assert_eq!(c.memory.version, version);
        assert_eq!(c.memory.source.as_deref(), Some("curator"));

        let terms = crate::workspace::glossary::load(&ws);
        let t = terms
            .iter()
            .find(|t| t.jp_term == "Harbor")
            .expect("curated term");
        assert_eq!(t.memory.provenance, Provenance::Vermutung);
        assert_eq!(t.memory.canon_tier, CanonTier::Project);
        assert_eq!(t.memory.version, version);
        assert_eq!(t.memory.source.as_deref(), Some("curator"));
        assert!(!t.id.is_empty(), "curated terms carry a stable entity id");
    }
}
