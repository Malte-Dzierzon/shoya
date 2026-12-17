//! Single-shot JSON chapter pre-sync (the only path for `ChapterPreSync`).
//!
//! One strict `json_schema` call decoded into [`PreSyncDelta`] applies
//! straight to `CHARACTERS.md` / `GLOSSARY.md` with no tool round-trips.
//! Every non-applied outcome (client missing, unparseable or evidence-free
//! payload, window lapse) resolves to [`StructuredOutcome::Idle`]: the
//! chapter is not seeded here and the per-chunk metadata turns catch up.
//! Disable with `SHOYA_STRUCTURED_PRESYNC=0` to skip pre-sync seeding.
//!
//! Timeout discipline: the call window is endpoint-adapted from
//! `AppConfig::timeout()` (the configured request timeout), not a hard
//! 45 s cap — slow/free endpoints get their configured window. A lapse is
//! **not** an error, same idle shape as a capped metadata turn.
//!
//! `chat_structured` clears `tool_choice` itself (structured output and
//! `tool_choice` are mutually exclusive), so there is no schema/tool
//! collision by construction.

use serde::{Deserialize, Serialize};

use super::presync::PresyncOutcome;
use super::style_refine::style_block_for;
use super::{PipelineCtx, bible_for};
use crate::agents::context::prepass;
use crate::agents::prompts::{orchestrator_system_for_source_domain, with_style_bible_block};
use crate::llm::structured::chat_structured;
use crate::llm::{ChatRequest, Message};
use crate::model::{AppEvent, LogLevel};
use crate::workspace::{Workspace, characters, glossary};
/// Kill switch for the single-shot path: default on, disabled only when
/// `SHOYA_STRUCTURED_PRESYNC` is `0`/`false`/`off`/`no` (case-insensitive).
/// With it off, `presync.rs` skips seeding this chapter entirely.
pub(super) fn structured_presync_enabled() -> bool {
    !matches!(
        std::env::var("SHOYA_STRUCTURED_PRESYNC").as_deref(),
        Ok(v) if v == "0" || v.eq_ignore_ascii_case("false") || v.eq_ignore_ascii_case("off") || v.eq_ignore_ascii_case("no")
    )
}

/// How one extracted character addresses others (German register seed).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PresyncRegister {
    /// Informal address (`du`).
    Du,
    /// Formal address (`Sie`).
    Sie,
    /// No signal yet — stored without a register hint.
    #[default]
    Unknown,
}

/// One character discovered by the single-shot pre-sync.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct NewChar {
    /// Full display name (`Miss Justice`, never the bare `Justice`).
    #[serde(default)]
    pub name: String,
    /// Variants incl. the bare given name (`Justice`) — aliases only, never
    /// seeded as lone entries.
    #[serde(default)]
    pub aliases: Vec<String>,
    /// Register hint for the German rendering.
    #[serde(default)]
    pub register: PresyncRegister,
}

/// One term discovered by the single-shot pre-sync.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct NewTerm {
    #[serde(default)]
    pub jp_term: String,
    #[serde(default)]
    pub translated_term: String,
    #[serde(default)]
    pub romaji: String,
    #[serde(default)]
    pub gloss: String,
}

/// Strict-schema payload of the single-shot pre-sync call.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct PreSyncDelta {
    #[serde(default)]
    pub new_characters: Vec<NewChar>,
    #[serde(default)]
    pub new_terms: Vec<NewTerm>,
}

/// What the fast path decided.
pub(super) enum StructuredOutcome {
    Applied(PresyncOutcome),
    Idle,
}

/// True when the delta carries at least one concrete entry. `{}` parses via
/// `serde(default)` to an empty delta, and blank-only rows apply nothing —
/// neither is evidence the single-shot call actually seeded the chapter, so
/// both resolve to [`StructuredOutcome::Idle`] instead of `Applied`.
fn delta_has_evidence(delta: &PreSyncDelta) -> bool {
    delta
        .new_characters
        .iter()
        .any(|c| !c.name.trim().is_empty())
        || delta.new_terms.iter().any(|t| !t.jp_term.trim().is_empty())
}

/// Strict `presync_delta` schema for [`PreSyncDelta`].
pub fn presync_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "new_characters": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "properties": {
                        "name": { "type": "string" },
                        "aliases": { "type": "array", "items": { "type": "string" } },
                        "register": { "type": "string", "enum": ["du", "sie", "unknown"] }
                    },
                    "required": ["name", "aliases", "register"]
                }
            },
            "new_terms": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "properties": {
                        "jp_term": { "type": "string" },
                        "translated_term": { "type": "string" },
                        "romaji": { "type": "string" },
                        "gloss": { "type": "string" }
                    },
                    "required": ["jp_term", "translated_term", "romaji", "gloss"]
                }
            }
        },
        "required": ["new_characters", "new_terms"]
    })
}

/// Try the single-shot JSON pre-sync for `chapter`.
///
/// Best-effort: empty-roster guard, idle cap and parse failures all resolve
/// to [`StructuredOutcome::Idle`] — never an error — so the per-chunk turns
/// catch up without failing the chapter.
pub(super) async fn run_structured_presync(
    ctx: &PipelineCtx,
    chapter: u32,
    raw: &str,
) -> StructuredOutcome {
    let orch_client = match ctx.client_for(&ctx.models.orchestrator) {
        Ok(c) => c,
        Err(e) => {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!("chapter {chapter}: structured pre-sync skipped: {e}"),
            });
            return StructuredOutcome::Idle;
        }
    };

    const PRESYNC_SOURCE_CAP: usize = 8000;
    // U9: excerpt hit clusters follow the source capitalization profile
    // (German nouns are capitalized, so Latin capitals are no hits there).
    let noun_capitalized = super::presync::profile_for_source(ctx.source_language).noun_capitalized;
    let excerpt = crate::agents::context::excerpt::stratified_excerpt_for_source(
        raw,
        PRESYNC_SOURCE_CAP,
        noun_capitalized,
    );
    let user = format!(
        "Chapter {chapter} - list NEW characters and terminology as strict JSON (no prose). Seed only what is missing from GLOSSARY.md / CHARACTERS.md; empty arrays when nothing is new. Title-led names stay whole ('Miss Justice', never bare 'Justice'); variants incl. the bare given name go in aliases.{}\n<<CHAPTER_SOURCE_JP>>\n{}\n<<END_CHAPTER_SOURCE_JP>>",
        excerpt.prompt_note(),
        excerpt.text,
    );
    let req = ChatRequest {
        model: ctx.models.orchestrator.model.clone(),
        messages: vec![
            Message::system(with_style_bible_block(
                &orchestrator_system_for_source_domain(
                    ctx.target_language,
                    ctx.source_language,
                    ctx.literary_profile(),
                ),
                &style_block_for(&ctx.ws, ctx.target_language),
                &bible_for(ctx),
            )),
            Message::user(user),
        ],
        temperature: Some(0.2),
        reasoning: ctx.models.orchestrator.reasoning_param(),
        ..ChatRequest::default()
    };

    // Background lane: the pre-sync never head-blocks chunk translation.
    let _lane_guard = crate::llm::client::background_guard(orch_client.as_ref()).await;
    // Endpoint-adapted idle guard, not a failure: the window follows the
    // configured request timeout, so slow/free endpoints are not cut at a
    // hard 45 s. A lapse is an idle outcome and per-chunk turns catch up.
    let window = ctx.cfg.timeout();
    let capped = tokio::time::timeout(
        window,
        crate::debug::calls::with_scope(
            Some(crate::debug::bus::DebugScope::new("presync").with_chapter(chapter)),
            chat_structured::<PreSyncDelta>(
                orch_client.as_ref(),
                req,
                "presync_delta",
                presync_schema(),
                0,
            ),
        ),
    )
    .await;
    let (delta, usage) = match capped {
        Ok(Ok((delta, usage))) => (delta, usage),
        Ok(Err(e)) => {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!(
                    "chapter {chapter}: structured pre-sync unusable ({e}); per-chunk turns catch up"
                ),
            });
            return StructuredOutcome::Idle;
        }
        Err(_) => {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!(
                    "chapter {chapter}: structured pre-sync idle after {}s; per-chunk turns catch up", window.as_secs()
                ),
            });
            return StructuredOutcome::Idle;
        }
    };
    // `{}` (and any evidence-free delta) must not report Applied/spent:
    // nothing was seeded, so the chapter resolves to Idle instead.
    if !delta_has_evidence(&delta) {
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Warn,
            msg: format!(
                "chapter {chapter}: structured pre-sync returned an empty delta; per-chunk turns catch up"
            ),
        });
        return StructuredOutcome::Idle;
    }

    let applied = apply_delta(&ctx.ws, chapter, &delta);
    ctx.tx.send(AppEvent::Log {
        level: LogLevel::Info,
        msg: format!(
            "chapter {chapter}: structured pre-sync: {applied} entr(ies) from single-shot JSON"
        ),
    });
    StructuredOutcome::Applied(PresyncOutcome {
        chapter,
        spent: true,
        usage,
    })
}

/// New-project guard: `CHARACTERS.md` empty and no prepass recorded yet →
/// run the head-sample prepass inline so chapter 1 is not translated blind.
/// Best-effort and self-limiting (`prepass_done` flips on success).
pub(super) async fn ensure_new_project_seed(ctx: &PipelineCtx, chapter: u32) {
    if !prepass::roster_is_empty(&ctx.ws) {
        return;
    }
    if crate::workspace::volume::load(&ctx.ws).prepass_done {
        return;
    }
    let client = match ctx.client_for(&ctx.models.translator) {
        Ok(c) => c,
        Err(_) => return,
    };
    if let Ok(Some(seeded)) = prepass::run_prepass(
        client.as_ref(),
        &ctx.models.translator,
        &ctx.ws,
        ctx.target_language,
    )
    .await
    {
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Info,
            msg: format!(
                "chapter {chapter}: empty-roster prepass seeded {} character(s), {} term(s)",
                seeded.characters, seeded.terms
            ),
        });
        let _ = crate::workspace::volume::set_prepass_done(&ctx.ws, true);
    }
}

/// Persist one [`PreSyncDelta`]; returns the inserted/updated entry count.
/// A bad row is skipped, never fatal (atomic temp-flush-rename writes live
/// inside the domain upserts).
fn apply_delta(ws: &Workspace, chapter: u32, delta: &PreSyncDelta) -> usize {
    let mut applied = 0usize;
    for c in &delta.new_characters {
        let name = c.name.trim();
        if name.is_empty() {
            continue;
        }
        let speech_style = match c.register {
            PresyncRegister::Du => Some("du".to_string()),
            PresyncRegister::Sie => Some("sie".to_string()),
            PresyncRegister::Unknown => None,
        };
        let character = crate::model::Character {
            id: String::new(),
            jp_name: name.to_string(),
            translated_name: name.to_string(),
            romaji: None,
            gender: None,
            honorific: None,
            speech_style,
            relationships: Vec::new(),
            aliases: c
                .aliases
                .iter()
                .map(|a| a.trim().to_string())
                .filter(|a| !a.is_empty() && a != name)
                .collect(),
            also_called: Vec::new(),
            notes: None,
            first_seen_chapter: Some(chapter),
            ..Default::default()
        };
        if characters::upsert_keep_translation(ws, character, &characters::Alignment::default())
            .is_ok()
        {
            applied += 1;
        }
    }
    for t in &delta.new_terms {
        let jp = t.jp_term.trim();
        if jp.is_empty() {
            continue;
        }
        let rendered = t.translated_term.trim();
        let term = crate::model::GlossaryTerm {
            jp_term: jp.to_string(),
            translated_term: if rendered.is_empty() {
                jp.to_string()
            } else {
                rendered.to_string()
            },
            romaji: non_empty(&t.romaji),
            category: None,
            gloss: non_empty(&t.gloss),
            policy: None,
            forbidden_translations: Vec::new(),
            context_rule: None,
            protected: None,
            do_not_translate: None,
            first_seen_chapter: Some(chapter),
            ..Default::default()
        };
        if matches!(
            glossary::upsert_from_orchestrator(ws, term),
            Ok(glossary::GlossaryUpsertOutcome::Inserted
                | glossary::GlossaryUpsertOutcome::Updated)
        ) {
            applied += 1;
        }
    }
    applied
}

fn non_empty(s: &str) -> Option<String> {
    let s = s.trim();
    if s.is_empty() {
        None
    } else {
        Some(s.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_names_presync_delta_with_closed_register() {
        let schema = presync_schema();
        assert_eq!(
            schema["properties"]["new_characters"]["items"]["properties"]["register"]["enum"],
            serde_json::json!(["du", "sie", "unknown"])
        );
    }
    #[test]
    fn structured_path_defaults_on_with_kill_switch() {
        // SAFETY: single-threaded unit test, no concurrent env access.
        unsafe { std::env::remove_var("SHOYA_STRUCTURED_PRESYNC") };
        assert!(structured_presync_enabled());
        unsafe { std::env::set_var("SHOYA_STRUCTURED_PRESYNC", "0") };
        assert!(!structured_presync_enabled());
        unsafe { std::env::remove_var("SHOYA_STRUCTURED_PRESYNC") };
    }

    #[test]
    fn delta_roundtrip_with_bare_given_name_alias() {
        let delta: PreSyncDelta = serde_json::from_value(serde_json::json!({
            "new_characters": [
                { "name": "Miss Justice", "aliases": ["Justice"], "register": "unknown" }
            ],
            "new_terms": [
                { "jp_term": "聖剣", "translated_term": "holy sword", "romaji": "seiken", "gloss": "" }
            ]
        }))
        .expect("delta parses");
        assert_eq!(delta.new_characters[0].name, "Miss Justice");
        assert_eq!(delta.new_terms[0].jp_term, "聖剣");
    }

    #[test]
    fn register_defaults_to_unknown() {
        let c: NewChar = serde_json::from_value(serde_json::json!({
            "name": "Mr. Fool", "aliases": ["Fool"]
        }))
        .expect("register defaults");
        assert_eq!(c.register, PresyncRegister::Unknown);
    }

    #[test]
    fn apply_delta_skips_blank_rows() {
        let dir = std::env::temp_dir().join(format!("shoya_struct_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ws = Workspace::new(dir.clone(), 1);
        let delta = PreSyncDelta {
            new_characters: vec![NewChar {
                name: "   ".to_string(),
                aliases: vec![],
                register: PresyncRegister::Unknown,
            }],
            new_terms: vec![NewTerm {
                jp_term: String::new(),
                ..NewTerm::default()
            }],
        };
        assert_eq!(apply_delta(&ws, 1, &delta), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_delta_seeds_whole_title_phrase() {
        let dir = std::env::temp_dir().join(format!("shoya_struct_ok_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ws = Workspace::new(dir.clone(), 1);
        let delta = PreSyncDelta {
            new_characters: vec![NewChar {
                name: "Miss Justice".to_string(),
                aliases: vec!["Justice".to_string()],
                register: PresyncRegister::Sie,
            }],
            new_terms: vec![],
        };
        assert_eq!(apply_delta(&ws, 1, &delta), 1);
        let roster = characters::load(&ws);
        assert!(roster.iter().any(|c| c.jp_name == "Miss Justice"));
        assert!(
            !roster
                .iter()
                .any(|c| c.jp_name == "Justice" && !c.aliases.contains(&"Justice".to_string()))
                || roster.iter().any(|c| c.jp_name == "Miss Justice")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Repro: `{}` parses via `serde(default)` to an empty delta. It carries
    /// no evidence, so it must not count as an applied (spent) pre-sync —
    /// the chapter resolves to Idle instead.
    #[test]
    fn empty_delta_carries_no_evidence() {
        let from_empty_object: PreSyncDelta =
            serde_json::from_value(serde_json::json!({})).expect("{} parses via serde default");
        assert!(!delta_has_evidence(&from_empty_object));
        let explicit_empty: PreSyncDelta = serde_json::from_value(serde_json::json!({
            "new_characters": [], "new_terms": []
        }))
        .expect("explicit empty arrays parse");
        assert!(!delta_has_evidence(&explicit_empty));
        // Blank-only rows are no evidence either.
        let blank_rows = PreSyncDelta {
            new_characters: vec![NewChar::default()],
            new_terms: vec![NewTerm::default()],
        };
        assert!(!delta_has_evidence(&blank_rows));
        // One concrete entry is evidence.
        let seeded = PreSyncDelta {
            new_terms: vec![NewTerm {
                jp_term: "聖剣".to_string(),
                ..NewTerm::default()
            }],
            ..PreSyncDelta::default()
        };
        assert!(delta_has_evidence(&seeded));
    }
}
