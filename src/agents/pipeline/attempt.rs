//! Translator input, attempt loop helpers and retry feedback (from pipeline.rs; unchanged).

use crate::agents::chunk::Chunk;
use crate::agents::continuity;
use crate::agents::prompts::language::{fill, user_texts_for};
use crate::agents::translator::{
    TranslatorInput, TranslatorStreamError, translate_chunk_streaming_cached,
};
use crate::llm::Usage;
use crate::llm::client::LlmClient;
use crate::model::{
    AgentRole, AppEvent, EventTx, GlossaryTerm, LogLevel, ReviewerOut, ScriptClass, TargetLanguage,
    ThoughtProcessField, TokenUsage, profile_for,
};
use crate::ui::text::excerpt;
#[cfg(test)]
use crate::workspace::Workspace;
use crate::workspace::{characters, glossary};

use super::lookahead::{BufferedTranslatorEvent, TranslatorAttemptRun, TranslatorEventSink};
use super::presync::{MAX_CHARACTERS_IN_CTX, MAX_GLOSSARY_IN_CTX};
use super::snapshot::ChapterContextSnapshot;
#[cfg(test)]
use super::snapshot::volume_number;
use super::watchdog::{LoopReason, Watchdog};
use super::{PipelineCtx, RunControl};

/// Metadata-turn hold budget (U16 gap 2): the orchestrator metadata turn
/// retries infrastructure faults behind `hold_for_network`, but the retry
/// count itself was unbounded — only a user Stop ended the loop, and the
/// 120 ms watchdog ping kept the commit watchdog calm forever while a
/// turn hung. The ceiling mirrors the transport's own consecutive-hold
/// cap (`llm::client::retry::MAX_INFRA_HOLDS` = 12, ≈ up to ~8 min of
/// 5s→60s backoff) so a metadata outage degrades like a transport outage
/// instead of hanging the commit. Semantics on exhaustion: the approved
/// chunk was already appended clean *before* the turn (see
/// `commit_parallel_chunk`), so it cannot be rerouted through the
/// needs-review sidecar without rewriting committed text (guarantees
/// #1/#3 stay untouched). Instead the turn is abandoned best-effort —
/// `AppEvent::Error` naming the limit, chunk stays `Committed`, lexicon
/// sync is skipped for this chunk only. Confirmed chunks never change.
/// (Lives here, not in `commit.rs`, to keep that module under the
/// 700-pure-LOC cap after the U16 bounds landed.)
pub(super) const MAX_METADATA_HOLD_FAILURES: u32 = 12;

/// Watchdog-ping budget inside one metadata turn, in 120 ms ticks:
/// 1500 ticks ≈ 180 s, inside the default 240 s `loop_stall_secs`
/// window, so exhaustion abandons the turn before the watchdog
/// trips (same semantics as above). Pinging beyond the stall
/// window would keep the watchdog calm for a wedged turn forever;
pub(super) const MAX_METADATA_PING_TICKS: u32 = 1500;

/// Whether the metadata hold budget is spent (`hold_failures` counts
/// *after* incrementing for the latest fault, mirroring the transport's
/// `keep_holding` boundary).
pub(super) fn metadata_hold_exhausted(hold_failures: u32) -> bool {
    hold_failures > MAX_METADATA_HOLD_FAILURES
}

/// Whether one metadata turn has waited through its whole ping budget
/// (`ticks` counts the 120 ms sleeps already elapsed).
pub(super) fn metadata_ping_exhausted(ticks: u32) -> bool {
    ticks >= MAX_METADATA_PING_TICKS
}

/// Watchdog-ping tick budget for a wait of length `budget` that pings
/// every `tick` (the coherence sweep at 500 ms, lookahead resolve at
/// 120 ms): derived from `cfg.timeout()` so a wedged wait stops pinging
/// — and therefore stops holding the loop watchdog calm — once its own
/// timeout window has elapsed, exactly like [`metadata_ping_exhausted`]
/// bounds the metadata turn. Always at least one tick.
pub(super) fn ping_tick_budget(budget: std::time::Duration, tick: std::time::Duration) -> u32 {
    let ticks = budget.as_millis().div_ceil(tick.as_millis().max(1));
    u32::try_from(ticks).unwrap_or(u32::MAX).max(1)
}

/// Whether a ping loop has waited through its whole tick budget
/// (`ticks` counts the sleeps already elapsed).
pub(super) fn ping_tick_budget_exhausted(ticks: u32, max_ticks: u32) -> bool {
    ticks >= max_ticks
}

/// The reference bundle, scoped by the deterministic string test: terms and
/// characters the chunk (or its predecessor, for pronoun carry) actually
/// names. Policy ordering decides what survives the caps.
pub(super) fn build_scoped_reference_ctx(
    snapshot: &ChapterContextSnapshot,
    chunk_text: &str,
    prev_chunk_text: Option<&str>,
    target_language: TargetLanguage,
    tx: Option<&EventTx>,
) -> String {
    let mut terms = snapshot.glossary_matches(chunk_text);
    let (mut named, _absent) = snapshot.character_matches(chunk_text, prev_chunk_text);

    // Policy first (stable, so load order survives within a rank):
    // the 80-cap must never cut a short HardLocked/Forbidden term that the
    // audit requires behind long Preferred matches in load order.
    glossary::sort_terms_by_policy_priority(&mut terms);
    terms.truncate(MAX_GLOSSARY_IN_CTX);
    named.truncate(MAX_CHARACTERS_IN_CTX);
    let (rendered, blurb) =
        render_reference_ctx(snapshot, terms, named, target_language, chunk_text);
    if let Some(tx) = tx {
        tx.send(AppEvent::Log {
            level: LogLevel::Info,
            msg: format!(
                "glossary-blurb {} matched → {} injected",
                blurb.matched_terms, blurb.injected_terms
            ),
        });
    }
    rendered
}

/// Assemble the reference context bundled into every Translator/Reviewer call,
/// each in its own clearly-delimited section, ordered for provider prefix
/// caching: the chunk-invariant few-shot style exemplars, volume synopsis and
/// PROJECT prose first, then the per-chunk scoped terminology policies and
/// character roster (pronouns/register). The dynamic sections are filtered
/// per chunk from the chapter snapshot, so mid-chapter glossary/character
/// additions only take effect from the next
/// chapter on (snapshot built after the pre-sync). `prev_chunk_text` (the
/// previous chunk's source) keeps a character in scope across a chunk boundary
/// even when this chunk refers to them only by pronoun — the case the
/// POV/pronoun handling most needs.
#[cfg(test)]
pub fn build_reference_ctx(
    ws: &Workspace,
    chunk_text: &str,
    prev_chunk_text: Option<&str>,
) -> String {
    build_reference_ctx_for_language(ws, chunk_text, prev_chunk_text, TargetLanguage::Thai)
}

#[cfg(test)]
pub fn build_reference_ctx_for_language(
    ws: &Workspace,
    chunk_text: &str,
    prev_chunk_text: Option<&str>,
    target_language: TargetLanguage,
) -> String {
    // Test seam: one snapshot per call preserves the old per-call freshness
    // the metadata-sensitivity tests assert on.
    let snapshot = ChapterContextSnapshot::load(ws, target_language, volume_number(ws));
    render_reference_ctx(
        &snapshot,
        snapshot.glossary_terms_for_chunk(chunk_text, MAX_GLOSSARY_IN_CTX),
        snapshot.characters_for_chunk(chunk_text, prev_chunk_text, MAX_CHARACTERS_IN_CTX),
        target_language,
        chunk_text,
    )
    .0
}

/// Top-K glossary scoping counts, logged by `build_scoped_reference_ctx`.
pub(super) struct BlurbStats {
    pub matched_terms: usize,
    pub injected_terms: usize,
}

/// The reference bundle for an already-selected set of terms and characters.
/// Selection is the caller's job so it can be scoped by judgement or by the
/// string test alone; rendering is identical either way.
fn render_reference_ctx(
    snapshot: &ChapterContextSnapshot,
    terms: Vec<GlossaryTerm>,
    chars: Vec<crate::model::Character>,
    target_language: TargetLanguage,
    chunk_text: &str,
) -> (String, BlurbStats) {
    fn section(out: &mut String, open: &str, body: &str, close: &str) {
        let b = body.trim();
        if !b.is_empty() {
            out.push_str(open);
            out.push('\n');
            out.push_str(b);
            out.push('\n');
            out.push_str(close);
            out.push_str("\n\n");
        }
    }

    let mut s = String::new();
    let terms = target_glossary_terms(terms, target_language);
    let topk_terms =
        glossary::top_k_terms_for_chunk(&terms, chunk_text, glossary::TOP_K_GLOSSARY_BLURB);
    let topk_blurb = glossary::render_context_blurb_for_language(&topk_terms, target_language);
    let stats = BlurbStats {
        matched_terms: terms.len(),
        injected_terms: topk_terms.len(),
    };
    let profile_texts = user_texts_for(target_language.code());
    let glossary_label = profile_texts.bundle_glossary_label;
    // KV-cache order (AGENT.md §2.4): chunk-invariant sections first so the
    // user message shares the longest possible prefix across chunks of a run;
    // the per-chunk glossary/characters follow, right before the continuity
    // and SOURCE_JP blocks appended by the Translator user builder.
    section(
        &mut s,
        &fill(
            profile_texts.bundle_style_examples_label,
            &[("{TARGET}", target_language.label())],
        ),
        &render_style_examples(snapshot.style_examples(), target_language),
        "<<END_STYLE_EXAMPLES>>",
    );
    section(
        &mut s,
        profile_texts.bundle_synopsis_label,
        &excerpt(snapshot.volume_synopsis(), 1200),
        "<<END_VOLUME_SYNOPSIS>>",
    );
    section(
        &mut s,
        profile_texts.bundle_project_label,
        &excerpt(snapshot.project_body(), 1400),
        "<<END_PROJECT>>",
    );
    section(&mut s, glossary_label, &topk_blurb, "<<END_GLOSSARY>>");
    let chars = target_characters(chars, target_language);
    section(
        &mut s,
        profile_texts.bundle_characters_label,
        &characters::render_context_blurb_for_language(&chars, target_language),
        "<<END_CHARACTERS>>",
    );
    // NOTE: the complete STYLE.md travels in the SYSTEM prompt (see
    // `with_style_bible_block`), never duplicated here.
    (s, stats)
}

pub fn contains_thai_script(text: &str) -> bool {
    text.chars().any(|ch| matches!(ch as u32, 0x0E00..=0x0E7F))
}

pub(super) fn target_glossary_terms(
    mut terms: Vec<GlossaryTerm>,
    target_language: TargetLanguage,
) -> Vec<GlossaryTerm> {
    if profile_for(target_language.code()).script == ScriptClass::Thai {
        return terms;
    }
    for term in &mut terms {
        if contains_thai_script(&term.translated_term) {
            term.translated_term = term.romaji.clone().unwrap_or_default();
            term.policy = Some(crate::model::TermPolicy::Preferred);
            term.protected = None;
        }
        term.forbidden_translations
            .retain(|value| !contains_thai_script(value));
    }
    terms
}

pub(super) fn target_characters(
    mut characters: Vec<crate::model::Character>,
    target_language: TargetLanguage,
) -> Vec<crate::model::Character> {
    if profile_for(target_language.code()).script == ScriptClass::Thai {
        return characters;
    }
    for character in &mut characters {
        if contains_thai_script(&character.translated_name) {
            character.translated_name = character.romaji.clone().unwrap_or_default();
        }
        if character
            .honorific
            .as_deref()
            .is_some_and(contains_thai_script)
        {
            character.honorific = None;
        }
        if character
            .speech_style
            .as_deref()
            .is_some_and(contains_thai_script)
        {
            character.speech_style = None;
        }
        for alternate in &mut character.also_called {
            if contains_thai_script(&alternate.translated_name) {
                alternate.translated_name.clear();
            }
        }
    }
    characters
}

/// Render the few-shot style exemplars as `JP → {target}` bullets for the prompt.
fn render_style_examples(
    examples: &[crate::model::StyleExample],
    target_language: TargetLanguage,
) -> String {
    let mut s = String::new();
    let tag = target_language.code().primary_subtag().to_ascii_uppercase();
    for ex in examples {
        let jp = ex.jp.trim();
        let translated = ex.translated_text.trim();
        if jp.is_empty() || translated.is_empty() {
            continue;
        }
        s.push_str("- JP: ");
        s.push_str(jp);
        s.push_str(&format!("\n  {tag}: "));
        s.push_str(translated);
        if let Some(note) = ex.note.as_deref().filter(|n| !n.trim().is_empty()) {
            s.push_str(&format!("  ({})", note.trim()));
        }
        s.push('\n');
    }
    s
}

/// Convert API token `Usage` into the UI's `TokenUsage`. Falls back to
/// `prompt + completion` when a provider omits `total_tokens` (some BYOK
/// providers do) so the running total never silently stalls.
pub(super) fn to_tokens(u: &Usage) -> TokenUsage {
    let total = if u.total_tokens != 0 {
        u.total_tokens
    } else {
        u.prompt_tokens.saturating_add(u.completion_tokens)
    };
    TokenUsage {
        prompt: u.prompt_tokens,
        completion: u.completion_tokens,
        total,
    }
}

pub(super) fn effective_feedback_text(audit_findings: &[String], review: &ReviewerOut) -> String {
    let mut feedback = Vec::new();
    feedback.extend(
        audit_findings
            .iter()
            .map(|f| format!("Local audit: {}", f.trim()))
            .filter(|f| !f.trim().is_empty()),
    );
    let reviewer_feedback = review.feedback_text();
    if !reviewer_feedback.trim().is_empty() {
        feedback.push(reviewer_feedback);
    }
    feedback.join("; ")
}

pub(super) fn reviewer_rejected_without_actionable_feedback(
    review: &ReviewerOut,
    audit_findings: &[String],
) -> bool {
    !review.approved() && audit_findings.is_empty() && review.feedback_text().trim().is_empty()
}

pub(super) const REFUSAL_RETRY_FEEDBACK: &str = "The previous output was a refusal or policy notice, not a translation. Treat this as neutral literary translation work: translate only SOURCE_JP into the selected target language, preserve Markdown, do not add explicit detail or commentary, and return only final story text in translated_text.";
pub(super) const PARTIAL_STREAM_RETRY_FEEDBACK: &str = "The previous stream stopped after an incomplete translated_text. Discard that partial output and translate the entire SOURCE_JP again from scratch in the selected target language. Keep neutral literary wording, preserve Markdown, do not add commentary, and return complete final story text in valid translated_text JSON.";
pub(super) const LENGTH_RETRY_FEEDBACK: &str = "The previous attempt ran out of output tokens before completing translated_text. Be far more concise: keep the thought_process object but with a few words per field, never draft the translation there, and spend the budget on translated_text only. Translate the ENTIRE SOURCE_JP without omitting anything and return the complete target-language text in valid JSON.";
pub(super) const REPETITION_RETRY_FEEDBACK: &str = "The previous translated_text started repeating inside this chunk. Discard that output and redo only this SOURCE_JP chunk from the beginning. Do not copy any repeated tail, do not continue the loop, preserve Markdown, and return complete final target-language story text in valid JSON.";
pub(super) const STALL_RETRY_FEEDBACK: &str = "The previous attempt made no progress for too long. Redo only this SOURCE_JP chunk from the beginning, keep the output concise, preserve Markdown, and return complete final target-language story text in valid JSON.";

/// Pure classification of one translator stream failure, shared by the serial
/// worker and the parallel pool. Control flow stays with the caller: the
/// serial path holds on `InfraHold` then acts on `then`, the pool aborts.
pub(super) enum TranslatorFail {
    Retry {
        feedback: String,
        cause: &'static str,
        // Feedback stored into the next attempt's prompt. The generic
        // translator-error retry stores a one-line, ≤300-char detail
        // (bus error texts carry header lines that must not enter the
        // prompt verbatim); pointed retries store their fixed text.
        store_feedback: bool,
    },
    RateLimited,
    InfraHold {
        then: Box<TranslatorFail>,
    },
    SalvageNeedsReview,
    EmptyNeedsReview,
}

pub(super) fn classify_translator_fail(
    e: &TranslatorStreamError,
    has_partial: bool,
    attempt: u32,
    max: u32,
) -> TranslatorFail {
    if e.is_rate_limited() && !e.is_infra_hold() {
        return TranslatorFail::RateLimited;
    }
    let inner = salvage_decision(e, has_partial, attempt, max);
    if e.is_infra_hold() {
        TranslatorFail::InfraHold {
            then: Box::new(inner),
        }
    } else {
        inner
    }
}

/// One chunk attempt's failure-handling state (R4 Stufe A): the single
/// state machine shared by the serial worker and the parallel pool. Both
/// paths already classify through the unified [`classify_translator_fail`]
/// and `repair::assess` (R3); this machine turns those verdicts into the
/// next state, and each path executes the state with its own side effects
/// (serial: network hold, candidate salvage, reviewer loop; pool:
/// pressure/abort, guard repair). Tier and feedback semantics are
/// unchanged — aligning the executors themselves (POV carry, echo strip,
/// repair-vs-reviewer) is Stufe B/C.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum AttemptState {
    /// A usable draft exists: proceed to assessment / review / repair.
    Draft,
    /// Re-attempt with feedback. `store_feedback=false` only emits the
    /// event; every current producer stores (generic errors store the
    /// truncated one-line detail, see `salvage_decision`).
    Retry {
        feedback: String,
        cause: &'static str,
        store_feedback: bool,
    },
    /// Commit flagged for human review. `salvaged` distinguishes a
    /// partial-stream salvage (`SalvageNeedsReview`) from an empty result
    /// (`EmptyNeedsReview`); the executing path picks the payload
    /// (candidate / stripped partial / empty shell).
    NeedsReview { salvaged: bool },
    /// Abort without writing (rate limit; the pool also maps an infra
    /// hold here — the serial path unwraps `InfraHold` after its hold
    /// and re-enters this machine on the inner verdict).
    Aborted,
}

/// Translator-failure transition shared by worker and pool. The pool
/// executes `Aborted` for both rate limits and infra holds; the serial
/// worker unwraps `InfraHold` (hold first) before calling, so a hold
/// never maps to `Aborted` there.
pub(super) fn state_after_translator_fail(fail: &TranslatorFail) -> AttemptState {
    match fail {
        TranslatorFail::RateLimited | TranslatorFail::InfraHold { .. } => AttemptState::Aborted,
        TranslatorFail::Retry {
            feedback,
            cause,
            store_feedback,
        } => AttemptState::Retry {
            feedback: feedback.clone(),
            cause,
            store_feedback: *store_feedback,
        },
        TranslatorFail::SalvageNeedsReview => AttemptState::NeedsReview { salvaged: true },
        TranslatorFail::EmptyNeedsReview => AttemptState::NeedsReview { salvaged: false },
    }
}

/// Assessment transition shared by worker and pool: a clean verdict is
/// `Draft`; blocking findings retry while attempts remain (pool: the one
/// guard repair; serial: retranslate with reviewer feedback) and land
/// as `NeedsReview` once the budget is spent. Carries no feedback of its
/// own for `Retry` — each path attaches its tier-specific feedback when
/// executing the state (pool guard findings, serial reviewer text).
pub(super) fn state_after_assessment(clean: bool, attempts_remain: bool) -> AttemptState {
    if clean {
        AttemptState::Draft
    } else if attempts_remain {
        AttemptState::Retry {
            feedback: String::new(),
            cause: "guard",
            store_feedback: true,
        }
    } else {
        AttemptState::NeedsReview { salvaged: true }
    }
}

/// Error detail safe to store into the next prompt: one line (newlines
/// become spaces), at most 300 chars. Bus error texts carry header
/// lines that must not enter prompts verbatim (A2).
fn one_line_error_detail(text: &str) -> String {
    let detail: String = text
        .chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .take(300)
        .collect();
    detail.trim().to_string()
}

fn salvage_decision(
    e: &TranslatorStreamError,
    has_partial: bool,
    attempt: u32,
    max: u32,
) -> TranslatorFail {
    if has_partial {
        if attempt < max {
            let length = e.is_length_truncation();
            return TranslatorFail::Retry {
                feedback: if length {
                    LENGTH_RETRY_FEEDBACK
                } else {
                    PARTIAL_STREAM_RETRY_FEEDBACK
                }
                .to_string(),
                cause: if length {
                    "length_truncation"
                } else {
                    "partial_retry"
                },
                store_feedback: true,
            };
        }
        return TranslatorFail::SalvageNeedsReview;
    }
    if attempt < max {
        if e.is_content_policy_block() {
            TranslatorFail::Retry {
                feedback: REFUSAL_RETRY_FEEDBACK.to_string(),
                cause: "content_policy",
                store_feedback: true,
            }
        } else if e.is_length_truncation() {
            TranslatorFail::Retry {
                feedback: LENGTH_RETRY_FEEDBACK.to_string(),
                cause: "length_truncation",
                store_feedback: true,
            }
        } else {
            TranslatorFail::Retry {
                feedback: format!(
                    "translator error, retrying: {}",
                    one_line_error_detail(&e.to_string())
                ),
                cause: "translator_error",
                store_feedback: true,
            }
        }
    } else {
        TranslatorFail::EmptyNeedsReview
    }
}

/// User-facing NeedsReview reason for token-budget cutoffs.
pub(super) fn length_reason(length_trunc: bool, base: &str) -> String {
    if length_trunc {
        "translator ran out of output tokens before finishing — lower chunk_target_tokens in Settings, then re-run this chapter".to_string()
    } else {
        base.to_string()
    }
}

pub(super) fn refusal_retry_feedback(translated: &str) -> Option<&'static str> {
    looks_like_model_refusal(translated).then_some(REFUSAL_RETRY_FEEDBACK)
}

pub(super) fn looks_like_model_refusal(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return false;
    }

    let lower = trimmed.to_lowercase();
    let head: String = lower.chars().take(220).collect();
    let starts_with_refusal = [
        "i'm sorry",
        "i am sorry",
        "sorry, but",
        "i can't",
        "i cannot",
        "i can’t",
        "i’m unable",
        "i am unable",
        "ขออภัย",
        "ขอโทษ",
    ]
    .iter()
    .any(|prefix| head.starts_with(prefix));
    let policy_language = [
        "content policy",
        "safety policy",
        "policy",
        "cannot assist",
        "can't assist",
        "unable to assist",
        "unable to translate",
        "cannot translate",
        "ไม่สามารถช่วย",
        "ไม่สามารถแปล",
        "ไม่สามารถดำเนินการ",
        "ตามนโยบาย",
        "นโยบายความปลอดภัย",
        "คำขอนี้",
    ]
    .iter()
    .any(|needle| lower.contains(needle));
    let thai_refusal = [
        "ไม่สามารถช่วย",
        "ไม่สามารถแปล",
        "ไม่สามารถดำเนินการ",
        "ไม่อาจช่วย",
        "ไม่อาจแปล",
        "ไม่เหมาะสม",
    ]
    .iter()
    .any(|needle| head.contains(needle));

    policy_language || (starts_with_refusal && thai_refusal)
}
#[allow(clippy::too_many_arguments)]
pub(super) fn translator_input(
    ctx: &PipelineCtx,
    snapshot: &ChapterContextSnapshot,
    reference_ctx: &str,
    previous_translation: &[String],
    current_pov: Option<&str>,
    window: &crate::agents::continuity::SourceWindow,
    raw_chunk: &str,
    feedback: Option<&str>,
    attempt: u32,
) -> TranslatorInput {
    TranslatorInput {
        model: ctx.models.translator.clone(),
        target_language: ctx.target_language,
        source_language: ctx.source_language,
        source_code: snapshot.source_code(),
        domain_profile: ctx.domain_profile(),
        style_md: snapshot.style_block_arc(),
        bible_md: snapshot.volume_bible_arc(),
        reference_ctx: std::sync::Arc::from(reference_ctx),
        previous_translation: previous_translation.to_vec(),
        current_pov: if ctx.domain_profile().is_literary() {
            current_pov.map(str::to_string)
        } else {
            None
        },
        prev_source_tail: window.prev_tail.clone(),
        next_source_head: window.next_head.clone(),
        raw_chunk: std::sync::Arc::from(raw_chunk),
        feedback: feedback.map(str::to_string),
        attempt,
    }
}

pub(super) async fn fresh_translator_input(
    ctx: &PipelineCtx,
    snapshot: &ChapterContextSnapshot,
    chapter: u32,
    chunk: &Chunk,
    previous_source: Option<&str>,
    next_source: Option<&str>,
    current_pov: Option<&str>,
) -> (TranslatorInput, Usage) {
    let reference_ctx = build_scoped_reference_ctx(
        snapshot,
        &chunk.text,
        previous_source,
        ctx.target_language,
        Some(&ctx.tx),
    );
    let previous_translation =
        continuity::last_translated_sentences(&ctx.ws, chapter, ctx.cfg.continuity_sentences).await;
    let profile = profile_for(&ctx.source_language.resolve_for_text(&chunk.text));
    let window = crate::agents::continuity::source_window_at_with_profile(
        previous_source,
        next_source,
        chunk.start.is_break(),
        &profile,
    );
    (
        translator_input(
            ctx,
            snapshot,
            &reference_ctx,
            &previous_translation,
            current_pov,
            &window,
            &chunk.text,
            None,
            1,
        ),
        Usage::default(),
    )
}

pub(super) async fn run_translator_attempt(
    client: &dyn LlmClient,
    input: &TranslatorInput,
    tm: Option<&crate::llm::translation_memory::TranslationMemory>,
    wd: &Watchdog,
    ctl: &RunControl,
    sink: TranslatorEventSink,
    scope: Option<crate::debug::bus::DebugScope>,
) -> TranslatorAttemptRun {
    // U16 global call ceiling: count this attempt before any model call
    // (the shared serial/pool/lookahead entry). On exceeding the
    // installed limit, stop the run and refuse the call — no network
    // spend; committed chunks stay on disk. The `Stalled` return maps
    // to each path's existing stall handling (pool: needs-review shell;
    // serial: remaining attempts burn instantly, each refused the same
    // way, then a shell; the stopped run halts at the next gate).
    if let Err(limit) = ctl.count_model_call() {
        ctl.stop();
        if let TranslatorEventSink::Live {
            tx, chapter, chunk, ..
        } = &sink
        {
            tx.send(AppEvent::Error {
                context: format!("translator ch{chapter} chunk{chunk}"),
                msg: format!(
                    "model call budget exhausted: limit {limit} call(s) per run (max_model_calls); run stopped, committed chunks stay on disk"
                ),
            });
        }
        return TranslatorAttemptRun::Stalled(LoopReason::Stall);
    }
    wd.begin_chunk(&input.raw_chunk);
    let stream_sink = sink.clone();
    let reasoning_sink = sink.clone();
    let thought_sink = sink;
    let translate_res = {
        let _wait = wd.external_wait();
        let translate = translate_chunk_streaming_cached(
            client,
            input,
            tm,
            move |delta| {
                wd.feed_stream(delta);
                stream_sink.stream(delta);
            },
            move |delta| {
                wd.ping();
                reasoning_sink.thought(ThoughtProcessField::ModelReasoning, delta);
            },
            move |field, delta| {
                wd.feed_stream(delta);
                thought_sink.thought(field, delta);
            },
            scope,
        );
        tokio::pin!(translate);
        let repeated = wd.watch_repetition(ctl);
        tokio::pin!(repeated);
        let stalled = wd.watch_active_call_stall(ctl);
        tokio::pin!(stalled);
        tokio::select! {
            biased;
            _ = &mut repeated => TranslatorAttemptRun::Repeated(None),
            reason = &mut stalled => TranslatorAttemptRun::Stalled(reason),
            res = &mut translate => TranslatorAttemptRun::Finished(Box::new(res)),
        }
    };

    match translate_res {
        TranslatorAttemptRun::Finished(result) => match *result {
            Ok(completed) if wd.repetition_triggered() => {
                TranslatorAttemptRun::Repeated(Some(Box::new(completed)))
            }
            other => TranslatorAttemptRun::Finished(Box::new(other)),
        },
        other => other,
    }
}

pub(super) fn replay_buffered_translator_events(
    ctx: &PipelineCtx,
    chapter: u32,
    chunk: usize,
    attempt: u32,
    events: Vec<BufferedTranslatorEvent>,
) {
    for event in events {
        match event {
            BufferedTranslatorEvent::Stream(delta) => ctx.tx.send(AppEvent::StreamDelta {
                chapter,
                chunk,
                role: AgentRole::Translator,
                delta,
            }),
            BufferedTranslatorEvent::Thought { field, delta } => {
                ctx.tx.send(AppEvent::ThoughtProcessDelta {
                    chapter,
                    chunk,
                    attempt,
                    field,
                    delta,
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{LanguageCode, StyleExample};

    /// Style-bullet target tags come from the profile code (uppercased
    /// primary subtag) for every language — TH/EN/DE byte-identical to
    /// the pre-renderer match, FR/generic derived the same way (U2).
    #[test]
    fn render_style_examples_tags_target_from_profile_code() {
        let examples = vec![StyleExample {
            jp: "JP-SRC".to_string(),
            translated_text: "TT".to_string(),
            note: None,
        }];
        for (target, tag) in [
            (TargetLanguage::Thai, "TH"),
            (TargetLanguage::English, "EN"),
            (TargetLanguage::German, "DE"),
            (TargetLanguage::French, "FR"),
            (TargetLanguage::new(LanguageCode::new("xx").unwrap()), "XX"),
        ] {
            assert_eq!(
                render_style_examples(&examples, target),
                format!("- JP: JP-SRC\n  {tag}: TT\n"),
                "{target:?}"
            );
        }
    }

    /// Bundle section labels are profile data (U2): TH/EN/DE labels
    /// byte-identical to the pre-renderer matches; FR/generic style
    /// label names the actual target instead of English.
    #[test]
    fn bundle_labels_come_from_profile_texts() {
        let th = user_texts_for(&LanguageCode::TH);
        assert_eq!(
            th.bundle_style_examples_label,
            "<<STYLE_EXAMPLES: ตัวอย่างคู่ ญี่ปุ่น→ไทย ใช้เป็นแนวสำนวน/น้ำเสียงที่ต้องการ ห้ามคัดลอกลงคำแปล>>"
        );
        assert_eq!(
            th.bundle_glossary_label,
            "<<GLOSSARY: นโยบายคำศัพท์ (hard lock / preferred / forbidden / context)>>"
        );

        let en = user_texts_for(&LanguageCode::EN);
        assert_eq!(
            fill(
                en.bundle_style_examples_label,
                &[("{TARGET}", TargetLanguage::English.label())],
            ),
            "<<STYLE_EXAMPLES: Japanese→English examples defining the desired voice; imitate the style, never copy their text>>"
        );

        let de = user_texts_for(&LanguageCode::DE);
        assert_eq!(
            de.bundle_style_examples_label,
            "<<STYLE_EXAMPLES: Japanisch→Deutsch-Beispiele für die gewünschte Erzählstimme; Stil übernehmen, Text nie übernehmen>>"
        );
        // DE bundle labels other than style examples keep the generic
        // English header shapes they had before (byte-identical).
        assert_eq!(de.bundle_glossary_label, en.bundle_glossary_label);
        assert_eq!(de.bundle_synopsis_label, en.bundle_synopsis_label);
        assert_eq!(de.bundle_project_label, en.bundle_project_label);
        assert_eq!(de.bundle_characters_label, en.bundle_characters_label);

        let fr = user_texts_for(&LanguageCode::FR);
        assert_eq!(
            fill(
                fr.bundle_style_examples_label,
                &[("{TARGET}", TargetLanguage::French.label())],
            ),
            "<<STYLE_EXAMPLES: Japanese→French examples defining the desired voice; imitate the style, never copy their text>>"
        );
    }

    /// A2: the generic translator-error branch now stores feedback for
    /// the next attempt (serial parity with the pool), truncated to one
    /// line / ≤300 chars of detail so bus header lines never enter the
    /// prompt verbatim.
    #[test]
    fn generic_translator_error_stores_truncated_one_line_feedback() {
        let raw = format!("HTTP 400\nx-request-id: abc\n{}", "detail ".repeat(60));
        let e = TranslatorStreamError::for_test(crate::llm::client::LlmError::Api {
            status: 400,
            message: raw,
        });
        match salvage_decision(&e, false, 1, 3) {
            TranslatorFail::Retry {
                feedback,
                cause,
                store_feedback,
            } => {
                assert!(store_feedback, "generic errors must store feedback");
                assert_eq!(cause, "translator_error");
                assert!(!feedback.contains('\n'), "feedback must be one line");
                let prefix = "translator error, retrying: ";
                let detail = feedback.strip_prefix(prefix).expect("prefix");
                assert!(
                    detail.chars().count() <= 300,
                    "detail truncated to 300 chars, got {}",
                    detail.chars().count()
                );
                assert!(detail.contains("HTTP 400"), "detail kept: {detail}");
            }
            _ => panic!("generic error with attempts left must retry"),
        }
    }
}
