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

use super::presync::{PresyncOutcome, fold_presync_outcome};
use super::style_refine::style_block_for;
use super::{Acc, PipelineCtx, bible_for};
use crate::agents::context::prepass;
use crate::agents::prompts::{orchestrator_system_for_source_domain, with_style_bible_block};
use crate::llm::structured::chat_structured;
use crate::llm::{ChatRequest, Message};
use crate::model::{AppEvent, LogLevel};
use crate::workspace::{Workspace, characters, glossary};

/// Scanner-B enrichment submodule (keeps this file under the LOC cap):
/// dedup/batching/reconciliation for `entity_scan` candidates.
pub(super) mod scanner;
/// Scanner-E3 union submodule: window extraction + algorithmic
/// candidates for scanner languages, reconciled and screened by the
/// neutral classification stage before enrichment.
pub(super) mod union_scan;
/// Scanner-E1 window extraction submodule: LLM spans for scannerless
/// source languages, written through the same apply path as enrichment.
pub(super) mod window_scan;
/// Kill switch for the single-shot path: default on, disabled only when
/// With it off, `presync.rs` skips seeding this chapter entirely — neither
/// the structured pre-sync nor scanner enrichment runs (Scanner B).
pub(super) fn structured_presync_enabled() -> bool {
    !matches!(
        std::env::var("SHOYA_STRUCTURED_PRESYNC").as_deref(),
        Ok(v) if v == "0" || v.eq_ignore_ascii_case("false") || v.eq_ignore_ascii_case("off") || v.eq_ignore_ascii_case("no")
    )
}

/// Join a spawned background pre-sync and fold its spend into the run
/// total (never a chapter meter). The join is bounded by `cfg.timeout()`:
/// a warm-up that never settles is aborted at the cap and resolves to
/// `covered = false`, so the chapter's foreground pre-sync covers it —
/// the same degrade as a lost join, never a head-blocked chapter start.
/// Returns true when the warmed chapter settled covered, so the caller
/// can skip the foreground repeat for it. (Moved from `presync.rs` with
/// the bound-closure joins; the serial and parallel volume drivers share
/// this one helper.)
pub(super) async fn join_presync_outcome(
    ctx: &PipelineCtx,
    acc: &mut Acc,
    mut handle: tokio::task::JoinHandle<PresyncOutcome>,
    chapter: u32,
) -> bool {
    match tokio::time::timeout(ctx.cfg.timeout(), &mut handle).await {
        Ok(Ok(outcome)) => {
            if outcome.chapter != chapter {
                ctx.tx.send(AppEvent::Log {
                    level: LogLevel::Warn,
                    msg: format!(
                        "chapter {chapter}: background pre-sync warmed chapter {}, folding its spend here",
                        outcome.chapter
                    ),
                });
            }
            let covered = outcome.covered && outcome.chapter == chapter;
            fold_presync_outcome(ctx, acc, outcome);
            covered
        }
        Ok(Err(e)) => {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!(
                    "chapter {chapter}: background pre-sync lost ({e}); foreground pre-sync covers it"
                ),
            });
            false
        }
        Err(_) => {
            handle.abort();
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!(
                    "chapter {chapter}: background pre-sync timed out after {}s; foreground pre-sync covers it",
                    ctx.cfg.timeout().as_secs()
                ),
            });
            false
        }
    }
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

/// Entity kind of a pre-sync / scanner entry (Scanner B, S2).
///
/// Decision (Scanner B): extend [`NewChar`]/[`NewTerm`] instead of adding a
/// parallel scanner delta type, so exactly one apply path exists
/// ([`apply_delta_detailed`]) for the single-shot pre-sync and for scanner
/// enrichment. Routing is by kind, not by the array an entry arrived in:
/// person kinds (`character`, `deity`) land in the roster via
/// `characters::upsert_aligned`, every other kind lands in the glossary via
/// `glossary::upsert_from_orchestrator` with `category = kind` (unprotected,
/// refinable — the prepass-term precedent). A legacy entry without `kind`
/// keeps its array semantics (characters array → roster, terms array →
/// glossary, `category = None`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PresyncKind {
    Character,
    Deity,
    Religion,
    Location,
    Organization,
    Item,
    Title,
    #[default]
    Other,
}

impl PresyncKind {
    /// Stable lowercase schema/storage token (`category` for glossary rows).
    pub fn as_str(self) -> &'static str {
        match self {
            PresyncKind::Character => "character",
            PresyncKind::Deity => "deity",
            PresyncKind::Religion => "religion",
            PresyncKind::Location => "location",
            PresyncKind::Organization => "organization",
            PresyncKind::Item => "item",
            PresyncKind::Title => "title",
            PresyncKind::Other => "other",
        }
    }

    /// Person kinds are roster entries; all other kinds are glossary terms.
    pub fn is_person(self) -> bool {
        matches!(self, PresyncKind::Character | PresyncKind::Deity)
    }
}

/// Entries the LLM marks below this confidence are counted, never written.
/// `None` (legacy payloads without the field) passes — the strict schema
/// requires `confidence` from real calls, hand-built test payloads omit it.
pub(super) const PRESYNC_CONFIDENCE_THRESHOLD: f64 = 0.5;

fn confidence_passes(confidence: Option<f64>) -> bool {
    confidence.is_none_or(|c| c >= PRESYNC_CONFIDENCE_THRESHOLD)
}

/// One character discovered by the single-shot pre-sync. The attribute
/// fields mirror `PrepassCharacter` (`prepass.rs`), plus `kind`/`confidence`
/// for scanner adjudication and routing.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct NewChar {
    /// Full display name (`Miss Justice`, never the bare `Justice`).
    #[serde(default)]
    pub name: String,
    /// Target-language rendering chosen by the LLM (never blindly the
    /// surface; blanked by apply when an existing entry already carries a
    /// translation — the prepass rule).
    #[serde(default)]
    pub translated_name: String,
    /// Variants incl. the bare given name (`Justice`) — aliases only, never
    /// seeded as lone entries.
    #[serde(default)]
    pub aliases: Vec<String>,
    /// Register hint for the German rendering (legacy field; the free-text
    /// `speech_style` below wins when both are supplied).
    #[serde(default)]
    pub register: PresyncRegister,
    #[serde(default)]
    pub kind: Option<PresyncKind>,
    #[serde(default)]
    pub gender: String,
    #[serde(default)]
    pub romaji: String,
    #[serde(default)]
    pub honorific: String,
    #[serde(default)]
    pub speech_style: String,
    #[serde(default)]
    pub notes: String,
    /// LLM confidence in `0..=1`; `None` on legacy payloads.
    #[serde(default)]
    pub confidence: Option<f64>,
}

/// One term discovered by the single-shot pre-sync. Mirrors
/// `PrepassTerm`, plus `kind`/`confidence`/`notes` for scanner routing
/// (`notes` folds into `gloss` when `gloss` is empty — glossary rows have
/// no notes field).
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
    #[serde(default)]
    pub kind: Option<PresyncKind>,
    #[serde(default)]
    pub notes: String,
    /// LLM confidence in `0..=1`; `None` on legacy payloads.
    #[serde(default)]
    pub confidence: Option<f64>,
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

/// Strict schema for [`PreSyncDelta`], shared by the single-shot pre-sync
/// (`presync_delta`) and scanner enrichment (`scanner_delta`, Scanner B):
/// one payload type, one apply path. Every field is required in the strict
/// schema (unknowns are `""` / `0.0`); the Rust structs default-fill legacy
/// payloads that omit the Scanner-B fields.
pub fn presync_schema() -> serde_json::Value {
    let kind_enum = serde_json::json!([
        "character",
        "deity",
        "religion",
        "location",
        "organization",
        "item",
        "title",
        "other"
    ]);
    let confidence = serde_json::json!({ "type": "number", "minimum": 0, "maximum": 1 });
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
                        "translated_name": { "type": "string" },
                        "aliases": { "type": "array", "items": { "type": "string" } },
                        "register": { "type": "string", "enum": ["du", "sie", "unknown"] },
                        "kind": { "type": "string", "enum": kind_enum.clone() },
                        "gender": { "type": "string" },
                        "romaji": { "type": "string" },
                        "honorific": { "type": "string" },
                        "speech_style": { "type": "string" },
                        "notes": { "type": "string" },
                        "confidence": confidence.clone()
                    },
                    "required": ["name", "translated_name", "aliases", "register", "kind", "gender", "romaji", "honorific", "speech_style", "notes", "confidence"]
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
                        "gloss": { "type": "string" },
                        "kind": { "type": "string", "enum": kind_enum },
                        "notes": { "type": "string" },
                        "confidence": confidence
                    },
                    "required": ["jp_term", "translated_term", "romaji", "gloss", "kind", "notes", "confidence"]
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
        "Chapter {chapter} - list NEW characters and terminology as strict JSON (no prose). Seed only what is missing from GLOSSARY.md / CHARACTERS.md; empty arrays when nothing is new. Title-led names stay whole ('Miss Justice', never bare 'Justice'); variants incl. the bare given name go in aliases. Fill kind (character|deity|religion|location|organization|item|title|other), translated_name/translated_term, gender, romaji, honorific, speech_style, notes, gloss and confidence (0..1) for every entry; use \"\" for unknown text fields and never invent a translation — for a proper name carried over unchanged, return the surface as the explicit translation.{}\n<<CHAPTER_SOURCE_JP>>\n{}\n<<END_CHAPTER_SOURCE_JP>>",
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
    // Bounded by the same window as the call below: a lane held by a
    // whole chapter of translation (or a re-extended Retry-After gate)
    // resolves to the same idle outcome as a lapsed call window.
    let window = ctx.cfg.timeout();
    let Some(_lane_guard) =
        crate::llm::client::background_guard_timeout(orch_client.as_ref(), window).await
    else {
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Warn,
            msg: format!(
                "chapter {chapter}: structured pre-sync idle after {}s (background lane busy); per-chunk turns catch up",
                window.as_secs()
            ),
        });
        return StructuredOutcome::Idle;
    };
    // Endpoint-adapted idle guard, not a failure: the window follows the
    // configured request timeout, so slow/free endpoints are not cut at a
    // hard 45 s. A lapse is an idle outcome and per-chunk turns catch up.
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

    let report = apply_delta_detailed(&ctx.ws, chapter, &delta);
    if report.applied == 0 {
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Warn,
            msg: format!(
                "chapter {chapter}: structured pre-sync applied 0 entries (below_confidence={}); per-chunk turns catch up",
                report.below_confidence
            ),
        });
        return StructuredOutcome::Idle;
    }
    ctx.tx.send(AppEvent::Log {
        level: LogLevel::Info,
        msg: format!(
            "chapter {chapter}: structured pre-sync: {} entr(ies) from single-shot JSON (below_confidence={})",
            report.applied, report.below_confidence
        ),
    });
    StructuredOutcome::Applied(PresyncOutcome {
        chapter,
        spent: true,
        usage,
        covered: true,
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
    // Orchestrator lane, same ownership call as `maybe_run_prepass`.
    let client = match ctx.client_for(&ctx.models.orchestrator) {
        Ok(c) => c,
        Err(_) => return,
    };
    if let Ok(Some(seeded)) = prepass::run_prepass(
        client.as_ref(),
        &ctx.models.orchestrator,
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

/// What one [`apply_delta_detailed`] pass did — the counters scanner
/// reconciliation reads (sent vs. returned vs. applied per batch).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct ApplyReport {
    /// Entries actually written (inserted/updated; protected refusals and
    /// below-confidence rows are not counted here).
    pub applied: usize,
    /// Entries returned by the LLM but withheld below
    /// [`PRESYNC_CONFIDENCE_THRESHOLD`].
    pub below_confidence: usize,
    /// Lowercased surfaces the LLM returned (entry surface + aliases),
    /// regardless of confidence or upsert outcome — scanner reconciliation
    /// matches sent candidates against this set.
    pub returned_surfaces: Vec<String>,
}

/// One delta row flattened for routing: both arrays become the same entry
/// shape so a single apply path decides by `kind` (see [`PresyncKind`]).
struct ApplyEntry {
    surface: String,
    translated: String,
    romaji: Option<String>,
    gender: Option<String>,
    honorific: Option<String>,
    speech_style: Option<String>,
    notes: Option<String>,
    gloss: Option<String>,
    aliases: Vec<String>,
    kind: Option<PresyncKind>,
    confidence: Option<f64>,
    from_characters: bool,
}

impl ApplyEntry {
    fn from_char(c: &NewChar) -> Self {
        let register_style = match c.register {
            PresyncRegister::Du => Some("du".to_string()),
            PresyncRegister::Sie => Some("sie".to_string()),
            PresyncRegister::Unknown => None,
        };
        Self {
            surface: c.name.trim().to_string(),
            translated: c.translated_name.trim().to_string(),
            romaji: non_empty(&c.romaji),
            gender: non_empty(&c.gender),
            honorific: non_empty(&c.honorific),
            speech_style: non_empty(&c.speech_style).or(register_style),
            notes: non_empty(&c.notes),
            gloss: None,
            aliases: c
                .aliases
                .iter()
                .map(|a| a.trim().to_string())
                .filter(|a| !a.is_empty() && a != c.name.trim())
                .collect(),
            kind: c.kind,
            confidence: c.confidence,
            from_characters: true,
        }
    }

    fn from_term(t: &NewTerm) -> Self {
        let notes = non_empty(&t.notes);
        Self {
            surface: t.jp_term.trim().to_string(),
            translated: t.translated_term.trim().to_string(),
            romaji: non_empty(&t.romaji),
            gender: None,
            honorific: None,
            speech_style: None,
            gloss: non_empty(&t.gloss).or_else(|| notes.clone()),
            notes: non_empty(&t.notes).or_else(|| non_empty(&t.gloss)),
            aliases: Vec::new(),
            kind: t.kind,
            confidence: t.confidence,
            from_characters: false,
        }
    }

    /// Person routing by kind; legacy rows without `kind` keep the
    /// semantics of the array they arrived in.
    fn is_person(&self) -> bool {
        self.kind
            .map_or(self.from_characters, PresyncKind::is_person)
    }
}

/// Persist one [`PreSyncDelta`]; returns the inserted/updated entry count.
/// A bad row is skipped, never fatal (atomic temp-flush-rename writes live
/// inside the domain upserts).
#[cfg(test)]
fn apply_delta(ws: &Workspace, chapter: u32, delta: &PreSyncDelta) -> usize {
    apply_delta_detailed(ws, chapter, delta).applied
}

/// [`apply_delta`] with the counters the scanner reconciliation needs.
/// Person kinds go through `characters::upsert_aligned` (with the prepass
/// translated-name blanking below); other kinds go through
/// `glossary::upsert_from_orchestrator` with `category = kind`, so
/// protected/established glossary rows refuse overwrites by the existing
/// conflict guard instead of being silently replaced. `translated` is
/// never defaulted to the surface — the LLM supplies it or it stays blank.
pub(super) fn apply_delta_detailed(
    ws: &Workspace,
    chapter: u32,
    delta: &PreSyncDelta,
) -> ApplyReport {
    let mut report = ApplyReport::default();
    // Prepass rule: blank the incoming rendering when an existing entry for
    // the same surface already carries one, so the established translation
    // survives the merge (`merge_into` keeps existing values on blank).
    let existing_chars = characters::load(ws);
    let entries: Vec<ApplyEntry> = delta
        .new_characters
        .iter()
        .map(ApplyEntry::from_char)
        .chain(delta.new_terms.iter().map(ApplyEntry::from_term))
        .collect();
    for entry in &entries {
        if entry.surface.is_empty() {
            continue;
        }
        report
            .returned_surfaces
            .push(entry.surface.trim().to_lowercase());
        for alias in &entry.aliases {
            report.returned_surfaces.push(alias.trim().to_lowercase());
        }
        if !confidence_passes(entry.confidence) {
            report.below_confidence += 1;
            continue;
        }
        let written = if entry.is_person() {
            apply_character(ws, chapter, entry, &existing_chars)
        } else {
            apply_term(ws, chapter, entry)
        };
        if written {
            report.applied += 1;
        }
    }
    report
}

fn apply_character(
    ws: &Workspace,
    chapter: u32,
    entry: &ApplyEntry,
    existing_chars: &[crate::model::Character],
) -> bool {
    let surface_eq = |e: &crate::model::Character| {
        e.jp_name.trim() == entry.surface || e.aliases.iter().any(|a| a.trim() == entry.surface)
    };
    let translated = if existing_chars
        .iter()
        .any(|e| surface_eq(e) && !e.translated_name.trim().is_empty())
    {
        String::new()
    } else {
        entry.translated.clone()
    };
    let character = crate::model::Character {
        id: String::new(),
        jp_name: entry.surface.clone(),
        translated_name: translated,
        romaji: entry.romaji.clone(),
        gender: entry.gender.clone(),
        honorific: entry.honorific.clone(),
        speech_style: entry.speech_style.clone(),
        relationships: Vec::new(),
        aliases: entry.aliases.clone(),
        also_called: Vec::new(),
        notes: entry.notes.clone(),
        first_seen_chapter: Some(chapter),
        ..Default::default()
    };
    characters::upsert_aligned(ws, character, &characters::Alignment::default()).is_ok()
}

fn apply_term(ws: &Workspace, chapter: u32, entry: &ApplyEntry) -> bool {
    let term = crate::model::GlossaryTerm {
        jp_term: entry.surface.clone(),
        translated_term: entry.translated.clone(),
        romaji: entry.romaji.clone(),
        category: entry.kind.map(|k| k.as_str().to_string()),
        gloss: entry.gloss.clone().or_else(|| entry.notes.clone()),
        policy: None,
        forbidden_translations: Vec::new(),
        context_rule: None,
        protected: None,
        do_not_translate: None,
        first_seen_chapter: Some(chapter),
        ..Default::default()
    };
    matches!(
        glossary::upsert_from_orchestrator(ws, term),
        Ok(glossary::GlossaryUpsertOutcome::Inserted | glossary::GlossaryUpsertOutcome::Updated)
    )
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
                ..NewChar::default()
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
                ..NewChar::default()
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

    fn temp_ws(name: &str) -> (std::path::PathBuf, Workspace) {
        let dir = std::env::temp_dir().join(format!("shoya_struct_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        (dir.clone(), Workspace::new(dir, 1))
    }

    #[test]
    fn schema_carries_kind_enum_and_confidence_bounds() {
        let schema = presync_schema();
        let kinds = serde_json::json!([
            "character",
            "deity",
            "religion",
            "location",
            "organization",
            "item",
            "title",
            "other"
        ]);
        for arr in ["new_characters", "new_terms"] {
            let items = &schema["properties"][arr]["items"];
            assert_eq!(
                items["properties"]["kind"]["enum"], kinds,
                "{arr} kind enum"
            );
            assert_eq!(
                items["properties"]["confidence"]["maximum"], 1,
                "{arr} confidence max"
            );
            let required: Vec<&str> = items["required"]
                .as_array()
                .expect("required list")
                .iter()
                .filter_map(|v| v.as_str())
                .collect();
            assert!(
                required.contains(&"kind"),
                "{arr} requires kind: {required:?}"
            );
            assert!(
                required.contains(&"confidence"),
                "{arr} requires confidence: {required:?}"
            );
        }
        let char_props = &schema["properties"]["new_characters"]["items"]["properties"];
        for field in [
            "translated_name",
            "gender",
            "romaji",
            "honorific",
            "speech_style",
            "notes",
        ] {
            assert!(char_props.get(field).is_some(), "character field {field}");
        }
    }

    #[test]
    fn apply_preserves_character_attributes() {
        let (dir, ws) = temp_ws("attrs_char");
        let delta = PreSyncDelta {
            new_characters: vec![NewChar {
                name: "ヒカリ".to_string(),
                translated_name: "Hikari".to_string(),
                aliases: vec!["光".to_string()],
                kind: Some(PresyncKind::Character),
                gender: "female".to_string(),
                romaji: "Hikari".to_string(),
                honorific: "san".to_string(),
                speech_style: "formal".to_string(),
                notes: "protagonist".to_string(),
                confidence: Some(0.9),
                ..NewChar::default()
            }],
            new_terms: vec![],
        };
        assert_eq!(apply_delta(&ws, 1, &delta), 1);
        let roster = characters::load(&ws);
        let c = roster
            .iter()
            .find(|c| c.jp_name == "ヒカリ")
            .expect("seeded");
        assert_eq!(c.translated_name, "Hikari");
        assert_eq!(c.gender.as_deref(), Some("female"));
        assert_eq!(c.romaji.as_deref(), Some("Hikari"));
        assert_eq!(c.honorific.as_deref(), Some("san"));
        assert_eq!(c.speech_style.as_deref(), Some("formal"));
        assert_eq!(c.notes.as_deref(), Some("protagonist"));
        assert_eq!(c.aliases, vec!["光".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_routes_term_kind_to_glossary_with_category() {
        let (dir, ws) = temp_ws("attrs_term");
        let delta = PreSyncDelta {
            new_characters: vec![],
            new_terms: vec![NewTerm {
                jp_term: "エメリア王国".to_string(),
                translated_term: "Kingdom of Emeria".to_string(),
                romaji: "Emeria Okoku".to_string(),
                gloss: "a kingdom".to_string(),
                kind: Some(PresyncKind::Location),
                confidence: Some(0.9),
                ..NewTerm::default()
            }],
        };
        assert_eq!(apply_delta(&ws, 1, &delta), 1);
        assert!(
            characters::load(&ws).is_empty(),
            "location is no roster entry"
        );
        let terms = glossary::load(&ws);
        let t = terms
            .iter()
            .find(|t| t.jp_term == "エメリア王国")
            .expect("seeded");
        assert_eq!(t.translated_term, "Kingdom of Emeria");
        assert_eq!(t.category.as_deref(), Some("location"));
        assert_eq!(t.romaji.as_deref(), Some("Emeria Okoku"));
        assert_eq!(t.gloss.as_deref(), Some("a kingdom"));
        assert_eq!(
            t.protected, None,
            "seeded unprotected/refinable (prepass precedent)"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_routes_person_kind_term_to_roster() {
        let (dir, ws) = temp_ws("attrs_deity");
        let delta = PreSyncDelta {
            new_characters: vec![],
            new_terms: vec![NewTerm {
                jp_term: "星の女神".to_string(),
                translated_term: "Star Goddess".to_string(),
                gloss: "a goddess".to_string(),
                kind: Some(PresyncKind::Deity),
                confidence: Some(0.88),
                ..NewTerm::default()
            }],
        };
        assert_eq!(apply_delta(&ws, 1, &delta), 1);
        assert!(
            glossary::load(&ws).is_empty(),
            "deity is a roster entry, not a term"
        );
        let roster = characters::load(&ws);
        let c = roster
            .iter()
            .find(|c| c.jp_name == "星の女神")
            .expect("seeded");
        assert_eq!(c.translated_name, "Star Goddess");
        assert_eq!(c.notes.as_deref(), Some("a goddess"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_skips_below_confidence_entries() {
        let (dir, ws) = temp_ws("below_conf");
        let delta = PreSyncDelta {
            new_characters: vec![NewChar {
                name: "ヒカリ".to_string(),
                confidence: Some(0.2),
                ..NewChar::default()
            }],
            new_terms: vec![NewTerm {
                jp_term: "聖剣".to_string(),
                confidence: Some(0.1),
                ..NewTerm::default()
            }],
        };
        let report = apply_delta_detailed(&ws, 1, &delta);
        assert_eq!(report.applied, 0);
        assert_eq!(report.below_confidence, 2);
        assert!(characters::load(&ws).is_empty());
        assert!(glossary::load(&ws).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_blanks_translated_when_existing_translation_present() {
        let (dir, ws) = temp_ws("blanking");
        characters::upsert(
            &ws,
            crate::model::Character {
                jp_name: "ヒカリ".to_string(),
                translated_name: "Alt-Hikari".to_string(),
                ..Default::default()
            },
        )
        .unwrap();
        let delta = PreSyncDelta {
            new_characters: vec![NewChar {
                name: "ヒカリ".to_string(),
                translated_name: "Neu-Hikari".to_string(),
                gender: "female".to_string(),
                kind: Some(PresyncKind::Character),
                confidence: Some(0.9),
                ..NewChar::default()
            }],
            new_terms: vec![],
        };
        assert_eq!(apply_delta(&ws, 1, &delta), 1);
        let roster = characters::load(&ws);
        let c = roster
            .iter()
            .find(|c| c.jp_name == "ヒカリ")
            .expect("seeded");
        assert_eq!(
            c.translated_name, "Alt-Hikari",
            "established rendering survives"
        );
        assert_eq!(
            c.gender.as_deref(),
            Some("female"),
            "new attributes still land"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_refuses_protected_term_conflict() {
        let (dir, ws) = temp_ws("protected_term");
        glossary::upsert(
            &ws,
            crate::model::GlossaryTerm {
                jp_term: "聖剣".to_string(),
                translated_term: "Heiliges Schwert".to_string(),
                protected: Some(true),
                policy: Some(crate::model::TermPolicy::HardLocked),
                ..Default::default()
            },
        )
        .unwrap();
        let delta = PreSyncDelta {
            new_characters: vec![],
            new_terms: vec![NewTerm {
                jp_term: "聖剣".to_string(),
                translated_term: "Heiligklinge".to_string(),
                kind: Some(PresyncKind::Item),
                confidence: Some(0.95),
                ..NewTerm::default()
            }],
        };
        assert_eq!(
            apply_delta(&ws, 1, &delta),
            0,
            "protected conflict is refused"
        );
        let terms = glossary::load(&ws);
        let t = terms
            .iter()
            .find(|t| t.jp_term == "聖剣")
            .expect("still seeded");
        assert_eq!(
            t.translated_term, "Heiliges Schwert",
            "protected rendering unchanged"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_legacy_delta_without_kind_keeps_array_semantics() {
        let (dir, ws) = temp_ws("legacy_kind");
        let delta = PreSyncDelta {
            new_characters: vec![NewChar {
                name: "ミサキ".to_string(),
                ..NewChar::default()
            }],
            new_terms: vec![NewTerm {
                jp_term: "聖剣".to_string(),
                translated_term: "holy sword".to_string(),
                ..NewTerm::default()
            }],
        };
        assert_eq!(apply_delta(&ws, 1, &delta), 2);
        let roster = characters::load(&ws);
        let c = roster
            .iter()
            .find(|c| c.jp_name == "ミサキ")
            .expect("seeded");
        assert_eq!(c.translated_name, "", "never blindly the surface");
        let terms = glossary::load(&ws);
        let t = terms.iter().find(|t| t.jp_term == "聖剣").expect("seeded");
        assert_eq!(t.category, None, "legacy term keeps category=None");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
