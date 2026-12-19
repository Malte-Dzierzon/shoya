//! Translator, reviewer, glossary and workspace annotation types (from model.rs; unchanged).

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use super::memory::MemoryMeta;

/// Translator strict-schema output for `translation_result`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TranslatorOut {
    pub thought_process: ThoughtProcess,
    pub translated_text: String,
    /// Who is narrating at the END of this chunk — the first-person POV character
    /// and their target-language self-reference, or third-person. Carried into the next chunk so
    /// a POV section that spans a chunk boundary keeps the right "I". Empty when
    /// unknown/unchanged.
    #[serde(default)]
    pub pov: String,
    #[serde(default)]
    pub new_characters: Vec<NewCharacter>,
    #[serde(default)]
    pub new_terms: Vec<NewTerm>,
    #[serde(default)]
    pub continuity_notes: Vec<String>,
}

/// Concise pre-translation analysis; never draft the translation here.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ThoughtProcess {
    /// อารมณ์ / ความสัมพันธ์ / การเลือกสรรพนาม.
    pub scene_analysis: String,
    /// การอ้างอิงคำศัพท์จาก GLOSSARY.
    pub glossary_check: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThoughtProcessField {
    ModelReasoning,
    SceneAnalysis,
    GlossaryCheck,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewCharacter {
    pub jp_name: String,
    #[serde(alias = "thai_name")]
    pub translated_name: String,
    pub gender: String,
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewTerm {
    pub jp_term: String,
    #[serde(alias = "thai_term")]
    pub translated_term: String,
    pub category: String,
    pub gloss: String,
    #[serde(default)]
    pub policy: Option<TermPolicy>,
    #[serde(default, alias = "forbidden_thai")]
    pub forbidden_translations: Vec<String>,
    #[serde(default)]
    pub context_rule: Option<String>,
    #[serde(default)]
    pub do_not_translate: Option<bool>,
}

/// Reviewer strict-schema output ("review_result") — matches the product spec exactly:
/// a binary verdict plus an itemized feedback list (empty when approved).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewerOut {
    pub status: ReviewVerdict,
    #[serde(default)]
    pub feedback: Vec<String>,
}

impl ReviewerOut {
    pub fn approved(&self) -> bool {
        matches!(self.status, ReviewVerdict::Approve)
    }
    /// Itemized feedback collapsed to one string for retry prompts / log lines.
    pub fn feedback_text(&self) -> String {
        self.feedback
            .iter()
            .map(|item| item.trim())
            .filter(|item| !item.is_empty())
            .collect::<Vec<_>>()
            .join("; ")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReviewVerdict {
    Approve,
    Reject,
}

// Workspace metadata types, tool-mutated in CHARACTERS.md / GLOSSARY.md / VOLUME.md.

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Character {
    pub id: String,
    pub jp_name: String,
    #[serde(alias = "thai_name")]
    pub translated_name: String,
    #[serde(default)]
    pub romaji: Option<String>,
    #[serde(default)]
    pub gender: Option<String>,
    #[serde(default)]
    pub honorific: Option<String>,
    #[serde(default)]
    pub speech_style: Option<String>,
    #[serde(default)]
    pub relationships: Vec<Relationship>,
    /// JP variants that render to this character's canonical translated name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    /// Address forms for this character, each with its own translated rendering.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also_called: Vec<AltName>,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub first_seen_chapter: Option<u32>,
    /// Hierarchical memory metadata (Roadmap 5.1): provenance, canon tier and
    /// the digest/bible version this entry was derived from.
    #[serde(default, skip_serializing_if = "MemoryMeta::is_unset")]
    pub memory: MemoryMeta,
}

/// Alternate address form with a fixed translated rendering.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AltName {
    pub jp: String,
    #[serde(default, alias = "thai")]
    pub translated_name: String,
    /// Who uses this name, when that context matters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Relationship {
    pub target_id: String,
    pub relation: String,
}

/// How a glossary entry should constrain terminology in translation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TermPolicy {
    /// Use the saved rendering exactly whenever the source term appears.
    HardLocked,
    /// Use the saved rendering by default, but allow natural context-sensitive variation.
    Preferred,
    /// The saved/forbidden renderings must not appear for this source term.
    Forbidden,
    /// The rendering depends on context; `context_rule` explains when/how to choose.
    ContextDependent,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GlossaryTerm {
    pub jp_term: String,
    #[serde(alias = "thai_term")]
    pub translated_term: String,
    /// Stable entity ID derived from the normalized compound key
    /// `(jp_term, category)`; preserved across updates/merges so references
    /// survive spelling/case changes and chapter boundaries.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    #[serde(default)]
    pub romaji: Option<String>,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub gloss: Option<String>,
    /// New terminology-control model. When absent, legacy `protected=true` maps
    /// to [`TermPolicy::HardLocked`]; otherwise the entry is treated as preferred.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy: Option<TermPolicy>,
    /// Target-language renderings that must not be used for this Japanese term.
    #[serde(
        default,
        alias = "forbidden_thai",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub forbidden_translations: Vec<String>,
    /// Context rule for [`TermPolicy::ContextDependent`] entries. Free text,
    /// optionally in the machine-checkable branch convention
    /// `marker => rendering; marker => rendering` (see
    /// `workspace::glossary::parse_context_rule_branches`): a branch whose
    /// marker occurs in the source then deterministically requires its
    /// rendering. Prose rules keep the advisory-only behaviour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_rule: Option<String>,
    /// Back-compat / manual protection flag: automatic Orchestrator upserts must
    /// not rewrite controlled human-confirmed terms.
    #[serde(default, alias = "locked")]
    pub protected: Option<bool>,
    #[serde(default)]
    pub do_not_translate: Option<bool>,
    #[serde(default)]
    pub first_seen_chapter: Option<u32>,
    /// Hierarchical memory metadata (Roadmap 5.1), same shape as on
    /// [`Character`]: provenance, canon tier and evidence version.
    #[serde(default, skip_serializing_if = "MemoryMeta::is_unset")]
    pub memory: MemoryMeta,
}

/// VOLUME.md honya:data payload.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VolumeData {
    /// User-provided volume synopsis (เรื่องย่อ), raw untranslated source text.
    #[serde(default)]
    pub synopsis_raw: String,
    /// Target-language translation of `synopsis_raw` — injected into every chunk's reference
    /// context so the agents share the volume's overall arc.
    #[serde(default, alias = "synopsis_th")]
    pub translated_synopsis: String,
    #[serde(default)]
    pub running_recap: String,
    /// True once the pre-extraction pass has seeded the roster/glossary for this
    /// volume, so a re-run or resume does not repeat it.
    #[serde(default)]
    pub prepass_done: bool,
    /// Prepass attempts spent (P2): incremented before each attempt by
    /// `maybe_run_prepass`; at the attempt ceiling with a non-empty
    /// roster the prepass is skipped instead of re-paying a failing call
    /// on every follow-up run. Deliberately separate from `prepass_done`
    /// — a failure must not read as done (the empty-roster seed path
    /// keys on `prepass_done`).
    #[serde(default)]
    pub prepass_attempts: u32,
    /// Salted window-extraction hashes already completed successfully,
    /// per chapter (S3 done-cache): a re-run skips extraction calls for
    /// windows whose hash is recorded here. Only successes are stored —
    /// failed windows re-enter on the next run.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub window_scan_done: BTreeMap<String, Vec<String>>,
    /// Fingerprint of the raw chapters at the last clean volume scan
    /// (S4): an unchanged re-run skips the scan entirely. Only set after
    /// a non-failed, non-deferred outcome, so equality implies the last
    /// scan completed without deferrals.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub volume_scan_fingerprint: String,
    /// A few short Japanese→target exemplar pairs demonstrating the target register, injected
    /// into every Translator call as few-shot style anchors. Seeded by the
    /// pre-extraction pass and editable by hand in VOLUME.md.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub style_examples: Vec<StyleExample>,
    /// Source-file metadata discovered at import time (title, author, language, etc.).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub source_metadata: BTreeMap<String, String>,
    /// chapter number (as string key) -> one-line summary.
    #[serde(default)]
    pub chapters: BTreeMap<String, String>,
    /// chapter number (as string key) -> cumulative lifetime usage. The volume
    /// total is the sum of these; the project total is the sum across volumes.
    #[serde(default)]
    pub chapter_usage: BTreeMap<String, UsageStats>,
    /// chapter number (as string key) -> spine hrefs this chapter was segmented
    /// from (archive-relative, e.g. `OEBPS/Text/ch01.xhtml`). Per-volume because
    /// one project can hold multiple imported EPUBs. Empty/missing for old
    /// projects without `Vol_NN/original.epub` — scan maps those to empty vecs.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub chapter_spine: BTreeMap<String, Vec<String>>,
    /// Append-only-ish audit trail of translation runs for this volume. Updated at
    /// run start/finish so crash recovery can leave a durable breadcrumb instead
    /// of only an ephemeral TUI log.
    #[serde(default)]
    pub run_history: Vec<RunHistoryEntry>,
    /// Per-chapter run outcomes retained for rerun comparison (cost / QA / glossary
    /// deltas + archived Thai). Trimmed to the most recent few runs per chapter.
    #[serde(default)]
    pub chapter_runs: Vec<ChapterRun>,
    #[serde(default)]
    pub notes: Vec<ContinuityNote>,
    /// Human proofreading notes anchored to Reader lines in translated chapters.
    #[serde(default)]
    pub annotations: Vec<ReaderAnnotation>,
    /// User navigation bookmarks anchored to Reader lines.
    #[serde(default)]
    pub bookmarks: Vec<ReaderBookmark>,
}

/// One short Japanese→target exemplar pair anchoring the translation register. A
/// handful of these injected into the Translator prompt steer voice/tone far more
/// concretely than abstract STYLE.md prose.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StyleExample {
    /// Source Japanese sentence/snippet.
    pub jp: String,
    /// Its target-register rendering.
    #[serde(alias = "th")]
    pub translated_text: String,
    /// Optional one-line note on what the pair demonstrates (register, pronoun, …).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContinuityNote {
    #[serde(default)]
    pub chapter: Option<u32>,
    pub severity: String, // info|warning|conflict
    #[serde(default)]
    pub kind: Option<String>,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReaderAnnotation {
    /// Chapter number within this volume.
    pub chapter: u32,
    /// 1-based translated-file line anchor. The Reader inserts the note after this line.
    pub line: u32,
    /// Human note text, e.g. "awkward phrasing" or "check honorific".
    pub note: String,
    /// Creation timestamp for sorting/display. Optional keeps old/manual data tolerant.
    #[serde(default)]
    pub created_at: Option<DateTime<Utc>>,
}

/// A user navigation bookmark anchored to a Reader line in a chapter. Like
/// [`ReaderAnnotation`] but carries no note body — just a jump target plus a short
/// label (the bookmarked line's text) so the jump picker reads well.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReaderBookmark {
    /// Chapter number within this volume.
    pub chapter: u32,
    /// 1-based line anchor within the chapter (same basis as `ReaderAnnotation.line`).
    pub line: u32,
    /// Short label for the picker — typically a preview of the bookmarked line.
    #[serde(default)]
    pub label: String,
    /// Creation timestamp for sorting/display. Optional keeps old/manual data tolerant.
    #[serde(default)]
    pub created_at: Option<DateTime<Utc>>,
}

/// Result every backend tool handler returns (serialized into the role:"tool" message).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolResult {
    pub ok: bool,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
}

impl ToolResult {
    pub fn ok(msg: impl Into<String>) -> Self {
        Self {
            ok: true,
            message: msg.into(),
            data: None,
        }
    }
    pub fn data(msg: impl Into<String>, d: serde_json::Value) -> Self {
        Self {
            ok: true,
            message: msg.into(),
            data: Some(d),
        }
    }
    pub fn err(msg: impl Into<String>) -> Self {
        Self {
            ok: false,
            message: msg.into(),
            data: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AgentRole {
    Orchestrator,
    Translator,
    Reviewer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LogLevel {
    Trace,
    Info,
    Warn,
    Error,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct TokenUsage {
    pub prompt: u32,
    pub completion: u32,
    pub total: u32,
}

/// Persisted usage accounting at one aggregation level (chapter; summed for
/// volume/project). Costs are cumulative "lifetime spend" — re-translating a
/// chapter adds to it.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct UsageStats {
    #[serde(default)]
    pub tokens: TokenUsage,
    /// Total USD (BYOK-aware: OpenRouter fee + upstream provider charge).
    #[serde(default)]
    pub cost_usd: f64,
    #[serde(default)]
    pub tool_calls: u32,
}

impl UsageStats {
    /// True when nothing has been recorded yet (drives "hide if empty" UI).
    pub fn is_zero(&self) -> bool {
        self.tokens.total == 0
            && self.tokens.prompt == 0
            && self.tokens.completion == 0
            && self.tool_calls == 0
            && self.cost_usd == 0.0
    }

    /// Fold another record into this one (saturating tokens/tool-calls, summed USD).
    pub fn add(&mut self, o: &UsageStats) {
        self.tokens.prompt = self.tokens.prompt.saturating_add(o.tokens.prompt);
        self.tokens.completion = self.tokens.completion.saturating_add(o.tokens.completion);
        self.tokens.total = self.tokens.total.saturating_add(o.tokens.total);
        self.cost_usd += o.cost_usd;
        self.tool_calls = self.tool_calls.saturating_add(o.tool_calls);
    }
}

/// Durable lifecycle state for one translation run in a volume's run history.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RunHistoryStatus {
    /// Run has been started and a recovery checkpoint should also exist.
    #[default]
    Running,
    /// Every queued chapter finished cleanly.
    Completed,
    /// All queued chapters finished, but at least one chunk was committed with a
    /// visible review-needed marker.
    NeedsReview,
    /// The run completed some work but one or more chapters failed.
    Partial,
    /// No queued chapter completed successfully.
    Failed,
    /// The user stopped the run cooperatively from the Translate screen.
    Stopped,
    /// The user discarded an interrupted checkpoint instead of resuming it.
    Discarded,
}

/// One persisted run-history row in `VOLUME.md`'s data block. This is not used as
/// the resume substrate (translated chunk markers are); it is the human/audit
/// trail that explains what happened across crashes, stops, retries, and reruns.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunHistoryEntry {
    /// Stable id shared with the crash-recovery checkpoint.
    pub id: String,
    pub started_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub status: RunHistoryStatus,
    /// Chapter queue requested for this run, in order.
    #[serde(default)]
    pub chapters: Vec<u32>,
    #[serde(default)]
    pub chapters_done: u32,
    #[serde(default)]
    pub chapters_failed: u32,
    #[serde(default)]
    pub chapters_need_review: u32,
    /// Whole-run usage/cost total emitted by the pipeline at finish.
    #[serde(default)]
    pub usage: UsageStats,
    /// shoya version that created the run entry.
    #[serde(default)]
    pub honya_version: String,
}

impl RunHistoryEntry {
    pub fn started(
        id: String,
        started_at: DateTime<Utc>,
        chapters: Vec<u32>,
        honya_version: String,
    ) -> Self {
        Self {
            id,
            started_at,
            finished_at: None,
            status: RunHistoryStatus::Running,
            chapters,
            chapters_done: 0,
            chapters_failed: 0,
            chapters_need_review: 0,
            usage: UsageStats::default(),
            honya_version,
        }
    }
}

/// One chapter's outcome from a single translation run, retained per-chapter in
/// VOLUME.md so reruns can be compared (cost / QA / glossary deltas, plus a path
/// to the archived Thai this run produced once a later rerun displaces it). Unlike
/// `chapter_usage` (which is the *cumulative* lifetime total), `usage` here is the
/// spend of this one run — exactly the "cost difference" a rerun comparison needs.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChapterRun {
    pub chapter: u32,
    /// Run id shared with the recovery checkpoint / run-history row. The sentinel
    /// `"(prior)"` marks a version translated before this feature existed, whose
    /// per-run cost was never recorded (`usage_unknown`).
    pub run_id: String,
    pub finished_at: DateTime<Utc>,
    /// This run's spend on this chapter (per-run delta, NOT the lifetime total).
    #[serde(default)]
    pub usage: UsageStats,
    /// True when `usage` was never captured (a pre-feature version) — display n/a
    /// rather than a misleading `$0.0000`.
    #[serde(default)]
    pub usage_unknown: bool,
    /// QA signal: chunks left flagged review-needed after this run (0 = clean).
    #[serde(default)]
    pub review_needed: u32,
    /// QA signal: the chapter ended `Failed`.
    #[serde(default)]
    pub failed: bool,
    #[serde(default)]
    pub total_chunks: u32,
    #[serde(default)]
    pub committed_chunks: u32,
    /// jp_terms inserted into the glossary during this run.
    #[serde(default)]
    pub glossary_added: Vec<String>,
    /// jp_terms whose Thai rendering changed during this run.
    #[serde(default)]
    pub glossary_changed: Vec<String>,
    /// Path (relative to the volume dir, e.g. `reruns/ch_003/<run>.md`) to the Thai
    /// this run produced, archived when a later rerun displaced it. `None` while
    /// this run is still the live version in `translated/`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived: Option<String>,
}
