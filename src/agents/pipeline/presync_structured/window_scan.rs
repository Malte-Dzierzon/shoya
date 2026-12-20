//! Scanner E1: LLM window extraction for source languages without a
//! dedicated profile (no algorithmic scanner; see
//! [`is_scannerless_code`] after `resolve_for_text`).
//!
//! The chapter text is cut into windows of at most
//! [`WINDOW_MAX_CHARS`] chars at sentence boundaries (one sentence of
//! overlap between consecutive windows). Each window gets exactly one
//! structured extraction call (plus one retry on failure) returning
//! verbatim text spans plus dictionary-form lemmas. An entry is only
//! accepted when its span occurs verbatim in the window after NFC
//! normalization on both sides; the lemma is never checked against
//! the text (inflection is legitimate). Accepted entries are merged
//! by NFC-normalized, case-folded lemma across all windows/chapters
//! and written through the same presync apply path and gates as
//! scanner enrichment — no extra enrichment call. Window SHA-256
//! hashes are collected on the outcome only for windows that completed
//! successfully (S3 done-cache, persisted per chapter in VOLUME.md);
//! failed windows are never recorded and re-enter on the next run.
//! Entries are applied and the done-cache persisted per completed
//! chapter as windows stream in (not after the last window), so an
//! aborted scan keeps earlier chapters' finds in CHARACTERS.md /
//! GLOSSARY.md and resume skips exactly those chapters.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use futures::{StreamExt, stream};
use serde::Deserialize;
use unicode_normalization::UnicodeNormalization;

use super::super::PipelineCtx;
use super::scanner::ScannerOutcome;
use super::{NewChar, NewTerm, PreSyncDelta, PresyncKind, apply_delta_detailed};
use crate::llm::client::LlmClient;
use crate::llm::structured::chat_structured;
use crate::llm::translation_memory::hash_fields;
use crate::llm::{ChatRequest, Message, Usage};
use crate::model::{AgentModel, AppEvent, LanguageCode, LogLevel, SourceLanguage, profile_for};

/// Maximum chars per extraction window.
pub(in crate::agents::pipeline) const WINDOW_MAX_CHARS: usize = 6000;
/// Maximum entries accepted from one window call; the surplus is
/// counted as truncated, never silently dropped.
pub(in crate::agents::pipeline) const WINDOW_MAX_ENTRIES: usize = 64;
/// Hard completion-token ceiling per window call (incl. the reasoning
/// model's thinking share): 64 entries × 256 tokens is far above a
/// lean entry (~100-150 visible tokens with capped note/aliases) and
/// binds only runaway reasoning/verbosity.
pub(in crate::agents::pipeline) const WINDOW_MAX_COMPLETION_TOKENS: u32 = 16384;
/// In-flight cap for parallel window extraction: window calls are
/// latency-bound (a tiny output can still take the full request
/// timeout), so overlapping up to three keeps the slowest window —
/// not the sum — on the critical path. The cap stays low because
/// parallel calls raise the per-call timeout odds on free tiers.
const WINDOW_PARALLELISM: usize = 3;
/// Evidence spans kept per merged lemma.
const WINDOW_EVIDENCE_PER_ENTRY: usize = 3;
/// Prompt-version salt for the window done-cache (S3, `DIGEST_VERSION`
/// pattern): folded into every window hash together with the system
/// prompt and model id, so an edited extraction can never hit a stale
/// done entry. Bump when window prompt/schema semantics change.
const WINDOW_SCAN_PROMPT_VERSION: u32 = 2;
/// True when `code` has no dedicated algorithmic scanner. Derived
/// from the language registry (`profile_for(...).scanner`) instead of
/// a second hardcoded subtag list: the seven dedicated profiles
/// (ja/zh/ko/th/de/en/fr) carry a dedicated `ScannerKind`, the
/// generic fallback `Generic` — the same set the former match (and
/// `has_dedicated`) enumerated.
pub(in crate::agents::pipeline) fn is_scannerless_code(code: &LanguageCode) -> bool {
    !profile_for(code).scanner.has_scanner()
}

/// Scannerless check resolved against concrete chapter text (an
/// `Auto` source detects its script from the text, like
/// `entity_scan::scan_chapter`).
pub(in crate::agents::pipeline) fn is_scannerless_text(source: SourceLanguage, text: &str) -> bool {
    is_scannerless_code(&source.resolve_for_text(text))
}

fn is_sentence_end(c: char) -> bool {
    matches!(c, '.' | '!' | '?' | '。' | '！' | '？' | '…' | '\n')
}

fn is_closer(c: char) -> bool {
    matches!(c, ')' | ']' | '}' | '"' | '\'' | '”' | '’' | '»')
}

/// Sentence byte ranges of `text`: a sentence ends after a sentence
/// terminator plus any following closers; a trailing fragment without
/// a terminator is one range. Whitespace-only ranges are dropped.
pub(super) fn sentence_ranges(text: &str) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut start = 0usize;
    for (i, ch) in text.char_indices() {
        if i < start || !is_sentence_end(ch) {
            continue;
        }
        let mut end = i + ch.len_utf8();
        for c in text[end..].chars() {
            if !is_closer(c) {
                break;
            }
            end += c.len_utf8();
        }
        ranges.push((start, end));
        start = end;
    }
    if start < text.len() {
        ranges.push((start, text.len()));
    }
    ranges.retain(|&(s, e)| !text[s..e].trim().is_empty());
    ranges
}

fn push_hard_chunks(out: &mut Vec<String>, s: &str, max_chars: usize) {
    let mut start = 0usize;
    let mut count = 0usize;
    for (i, _) in s.char_indices() {
        if count == max_chars {
            out.push(s[start..i].to_string());
            start = i;
            count = 0;
        }
        count += 1;
    }
    if start < s.len() {
        out.push(s[start..].to_string());
    }
}

/// Cut `text` into windows of at most `max_chars` chars at sentence
/// boundaries, with one sentence of overlap between consecutive
/// windows. A single sentence longer than `max_chars` is hard-split
/// at char boundaries (no overlap into/out of its chunks).
pub(super) fn window_texts(text: &str, max_chars: usize) -> Vec<String> {
    if max_chars == 0 || text.trim().is_empty() {
        return Vec::new();
    }
    let ranges = sentence_ranges(text);
    let mut windows = Vec::new();
    let mut idx = 0usize;
    while idx < ranges.len() {
        let (s0, e0) = ranges[idx];
        let first_len = text[s0..e0].chars().count();
        if first_len > max_chars {
            push_hard_chunks(&mut windows, &text[s0..e0], max_chars);
            idx += 1;
            continue;
        }
        let mut end_idx = idx;
        let mut chars = first_len;
        while end_idx + 1 < ranges.len() {
            let (s, e) = ranges[end_idx + 1];
            let next_len = text[s..e].chars().count();
            if chars + next_len > max_chars {
                break;
            }
            chars += next_len;
            end_idx += 1;
        }
        windows.push(text[s0..ranges[end_idx].1].to_string());
        if end_idx + 1 >= ranges.len() {
            break;
        }
        // One-sentence overlap: the next window reopens at this
        // window's last sentence. A single-sentence window cannot
        // reopen at itself (it would never advance), so it moves on.
        idx = if end_idx == idx { idx + 1 } else { end_idx };
    }
    windows
}

fn window_hash(text: &str, model: &AgentModel, system: &str) -> String {
    let version = WINDOW_SCAN_PROMPT_VERSION.to_string();
    hash_fields(&["shoya-window-scan-v1", &version, system, &model.model, text])
}

pub(super) fn nfc(s: &str) -> String {
    s.chars().nfc().collect()
}

/// Dedup key: NFC-normalized, case-folded lemma (case folding is a
/// no-op on caseless scripts).
pub(super) fn dedup_key(lemma: &str) -> String {
    nfc(lemma.trim()).to_lowercase()
}

fn source_language_label(code: &LanguageCode) -> String {
    let label = match code.primary_subtag() {
        "ja" => "Japanese",
        "zh" => "Chinese",
        "ko" => "Korean",
        "th" => "Thai",
        "de" => "German",
        "en" => "English",
        "fr" => "French",
        "ru" => "Russian",
        "uk" => "Ukrainian",
        "bg" => "Bulgarian",
        "ar" => "Arabic",
        "fa" => "Persian",
        "he" => "Hebrew",
        "hi" => "Hindi",
        "el" => "Greek",
        "es" => "Spanish",
        "pt" => "Portuguese",
        "it" => "Italian",
        "pl" => "Polish",
        "tr" => "Turkish",
        "vi" => "Vietnamese",
        "id" => "Indonesian",
        other => return format!("{other} ({})", code.as_str()),
    };
    format!("{label} ({})", code.as_str())
}

/// English system prompt for window extraction (repo rule: system
/// prompts are always English; the source language is named).
pub(super) fn window_system_prompt(code: &LanguageCode, target_label: &str) -> String {
    format!(
        "You extract named entities from one window of a {} source text. List EVERY named entity in the window: every person, deity, place, organization, item, title and religion name, with no sampling and no omissions. Return at most 64 entries as strict JSON. For each entry: span is the EXACT substring copied verbatim from the window text (an inflected form as it appears there); lemma is the canonical dictionary form of that name (e.g. an inflected genitive span maps to its nominative lemma); kind is one of character|deity|religion|location|organization|item|title|other; translated is the rendering in {target_label} (person kinds: the person's name, other kinds: the term); attrs carries gender (female|male|unknown), aliases (at most 3 variants incl. the bare given name), honorific, speech_style and romaji/transliteration; note is at most 8 words — a character trait for person kinds, a term meaning for the others — empty when unsure; confidence is 0..1, your certainty this is a real entity with these attributes. Leave unknown fields empty instead of guessing. Never invent a span that does not occur verbatim in the window.",
        source_language_label(code)
    )
}

fn window_user_prompt(chapter: u32, window: &str) -> String {
    format!("Chapter {chapter} window:\n<<WINDOW>>\n{window}\n<<END_WINDOW>>")
}

/// Structured payload of one window extraction call.
#[derive(Debug, Clone, Default, Deserialize)]
struct WindowPayload {
    #[serde(default)]
    entries: Vec<WindowEntry>,
}

/// One extracted entry. `attrs` mirrors the enrichment fields.
#[derive(Debug, Clone, Default, Deserialize)]
struct WindowEntry {
    #[serde(default)]
    span: String,
    #[serde(default)]
    lemma: String,
    #[serde(default)]
    kind: Option<PresyncKind>,
    #[serde(default)]
    translated: String,
    #[serde(default)]
    attrs: WindowAttrs,
    #[serde(default)]
    note: String,
    #[serde(default)]
    confidence: Option<f64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct WindowAttrs {
    #[serde(default)]
    gender: String,
    #[serde(default)]
    aliases: Vec<String>,
    #[serde(default)]
    honorific: String,
    #[serde(default)]
    speech_style: String,
    #[serde(default)]
    romaji: String,
}

/// Strict schema for [`WindowPayload`] (`window_scan`).
pub(super) fn window_scan_schema() -> serde_json::Value {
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
    serde_json::json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "entries": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "properties": {
                        "span": { "type": "string" },
                        "lemma": { "type": "string" },
                        "kind": { "type": "string", "enum": kind_enum },
                        "translated": { "type": "string" },
                        "attrs": {
                            "type": "object",
                            "additionalProperties": false,
                            "properties": {
                                "gender": { "type": "string" },
                                "aliases": { "type": "array", "items": { "type": "string" } },
                                "honorific": { "type": "string" },
                                "speech_style": { "type": "string" },
                                "romaji": { "type": "string" }
                            },
                            "required": ["gender", "aliases", "honorific", "speech_style", "romaji"]
                        },
                        "note": { "type": "string" },
                        "confidence": { "type": "number", "minimum": 0, "maximum": 1 }
                    },
                    "required": ["span", "lemma", "kind", "translated", "attrs", "note", "confidence"]
                }
            }
        },
        "required": ["entries"]
    })
}

/// One structured window call. `Err(())` covers parse failure,
/// client error and window lapse; the caller retries exactly once.
async fn extract_window(
    client: &dyn LlmClient,
    model: &AgentModel,
    system: &str,
    chapter: u32,
    window: &str,
    timeout: Duration,
) -> Result<(WindowPayload, Usage), ()> {
    let req = ChatRequest {
        model: model.model.clone(),
        messages: vec![
            Message::system(system.to_string()),
            Message::user(window_user_prompt(chapter, window)),
        ],
        temperature: Some(0.2),
        reasoning: model.reasoning_param(),
        max_tokens: Some(WINDOW_MAX_COMPLETION_TOKENS),
        ..ChatRequest::default()
    };
    match tokio::time::timeout(
        timeout,
        crate::debug::calls::with_scope(
            Some(crate::debug::bus::DebugScope::new("window-scan").with_chapter(chapter)),
            chat_structured::<WindowPayload>(client, req, "window_scan", window_scan_schema(), 0),
        ),
    )
    .await
    {
        Ok(Ok(pair)) => Ok(pair),
        _ => Err(()),
    }
}

/// Entries sharing one dedup key, merged across windows/chapters.
struct MergedEntry {
    key: String,
    /// Exact lemma spellings in first-seen order with counts; the
    /// display form is the most frequent one.
    lemma_counts: Vec<(String, usize)>,
    first_chapter: u32,
    frequency: usize,
    evidence: Vec<String>,
    /// Highest-confidence entry seen for this lemma (kind/attrs source).
    representative: WindowEntry,
    representative_confidence: f64,
}

impl MergedEntry {
    fn display_lemma(&self) -> String {
        let mut best: Option<&(String, usize)> = None;
        for item in &self.lemma_counts {
            if best.is_none_or(|b| item.1 > b.1) {
                best = Some(item);
            }
        }
        best.map(|(s, _)| s.clone()).unwrap_or_default()
    }
}

fn merge_entry(
    merged: &mut Vec<MergedEntry>,
    index: &mut HashMap<String, usize>,
    entry: WindowEntry,
    chapter: u32,
) {
    let key = dedup_key(&entry.lemma);
    let confidence = entry.confidence.unwrap_or(0.0);
    match index.get(&key) {
        Some(&i) => {
            let m = &mut merged[i];
            m.frequency += 1;
            m.first_chapter = m.first_chapter.min(chapter);
            let lemma = nfc(entry.lemma.trim());
            match m.lemma_counts.iter_mut().find(|(s, _)| *s == lemma) {
                Some((_, count)) => *count += 1,
                None => m.lemma_counts.push((lemma, 1)),
            }
            let span = entry.span.trim().to_string();
            if m.evidence.len() < WINDOW_EVIDENCE_PER_ENTRY && !m.evidence.contains(&span) {
                m.evidence.push(span);
            }
            if confidence > m.representative_confidence {
                m.representative = entry;
                m.representative_confidence = confidence;
            }
        }
        None => {
            index.insert(key.clone(), merged.len());
            merged.push(MergedEntry {
                key,
                lemma_counts: vec![(nfc(entry.lemma.trim()), 1)],
                first_chapter: chapter,
                frequency: 1,
                evidence: vec![entry.span.trim().to_string()],
                representative_confidence: confidence,
                representative: entry,
            });
        }
    }
}

/// Gender gate: only a concrete `attrs.gender` is written; empty and
/// "unknown" stay unset (the enrichment apply path stores the rest).
fn window_gender(gender: &str) -> String {
    let g = gender.trim().to_lowercase();
    if g.is_empty() || g == "unknown" {
        String::new()
    } else {
        g
    }
}

fn to_new_char(m: &MergedEntry) -> NewChar {
    let rep = &m.representative;
    let name = m.display_lemma();
    NewChar {
        name: name.clone(),
        translated_name: rep.translated.trim().to_string(),
        aliases: rep
            .attrs
            .aliases
            .iter()
            .map(|a| a.trim().to_string())
            .filter(|a| !a.is_empty() && a != &name)
            .collect(),
        register: super::PresyncRegister::Unknown,
        kind: Some(rep.kind.unwrap_or_default()),
        gender: window_gender(&rep.attrs.gender),
        romaji: rep.attrs.romaji.trim().to_string(),
        honorific: rep.attrs.honorific.trim().to_string(),
        speech_style: rep.attrs.speech_style.trim().to_string(),
        notes: rep.note.trim().to_string(),
        confidence: rep.confidence,
    }
}

fn to_new_term(m: &MergedEntry) -> NewTerm {
    let rep = &m.representative;
    NewTerm {
        jp_term: m.display_lemma(),
        translated_term: rep.translated.trim().to_string(),
        romaji: rep.attrs.romaji.trim().to_string(),
        gloss: rep.note.trim().to_string(),
        kind: Some(rep.kind.unwrap_or_default()),
        notes: rep.note.trim().to_string(),
        confidence: rep.confidence,
    }
}

/// Extraction core over chapter texts (client injected, like the
/// scanner enrichment core): window each chapter, extract per window
/// (one retry per window, then the window counts failed and the run
/// continues), reconcile spans verbatim, merge by lemma, dedup
/// against roster/glossary, and apply through `apply_delta_detailed`
/// grouped by first-seen chapter so the apply path stamps each entry
/// with its own first chapter.
/// Extraction calls for distinct windows overlap (bounded by
/// [`WINDOW_PARALLELISM`]); results stream in window order and each
/// chapter is applied + done-persisted as soon as its last window
/// lands (see `flush_chapter`), so findings are visible/abortable
/// per chapter and a stopped run resumes after them. Tradeoff: a
/// representative update for a lemma from a later chapter is not
/// re-applied once its first chapter flushed.
/// `done_hashes` is the S3 done-cache for these chapters: windows
/// whose salted hash is in the set are skipped before any budget or
/// call. Successful windows are reported on the outcome
/// (`window_done`) and persisted per chapter flush inside this core.
#[allow(clippy::too_many_arguments)]
pub(super) async fn extract_and_apply(
    client: &dyn LlmClient,
    model: &AgentModel,
    ws: &crate::workspace::Workspace,
    chapters: &[(u32, &str)],
    system: &str,
    timeout: Duration,
    max_windows: Option<usize>,
    done_hashes: &HashSet<String>,
) -> ScannerOutcome {
    let mut outcome = ScannerOutcome::default();
    let mut merged: Vec<MergedEntry> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    // Phase 1 (plan): window every chapter in order, applying the E2
    // volume budget exactly as the serial loop did — past the cap a
    // window counts as deferred, never called. Cached windows (S3) are
    // skipped first and consume no budget. The salted hash rides along
    // on the job so the streaming loop can record successes without re-hashing.
    let mut jobs: Vec<(u32, String, String)> = Vec::new();
    let mut remaining: HashMap<u32, usize> = HashMap::new();
    for &(chapter, text) in chapters {
        for window in window_texts(text, WINDOW_MAX_CHARS) {
            let hash = window_hash(&window, model, system);
            if done_hashes.contains(&hash) {
                outcome.windows_cached += 1;
                continue;
            }
            if max_windows.is_some_and(|budget| outcome.windows >= budget) {
                outcome.windows_deferred += 1;
                continue;
            }
            outcome.windows += 1;
            jobs.push((chapter, window, hash));
            *remaining.entry(chapter).or_default() += 1;
        }
    }
    // Phase 2 (collect): extraction calls overlap at up to
    // [`WINDOW_PARALLELISM`]; each window keeps its one retry (a
    // second failure resolves to `None` and never disturbs the
    // others). `buffered` yields results in window order, so the
    // streaming loop below consumes exactly the serial sequence.
    let mut pending = stream::iter(jobs)
        .map(|(chapter, window, hash)| async move {
            let result =
                match extract_window(client, model, system, chapter, &window, timeout).await {
                    Ok(pair) => Some(pair),
                    Err(()) => extract_window(client, model, system, chapter, &window, timeout)
                        .await
                        .ok(),
                };
            (chapter, window, hash, result)
        })
        .buffered(WINDOW_PARALLELISM);
    // Streaming apply: results consumed in window order; a chapter
    // flushes (apply + done-persist) when its last window landed, so
    // CHARACTERS.md/GLOSSARY.md and the resume cache advance per
    // chapter instead of after the slowest window of the whole run.
    while let Some((chapter, window, hash, result)) = pending.next().await {
        match result {
            Some((payload, usage)) => {
                // S3: only completed extractions enter the done-cache —
                // recording plan-time hashes here would exempt failed
                // windows forever.
                outcome.window_hashes.push(hash.clone());
                outcome.window_done.entry(chapter).or_default().push(hash);
                outcome.calls += 1;
                outcome.usage.add(&usage);
                let entries = payload.entries;
                if entries.len() > WINDOW_MAX_ENTRIES {
                    outcome.truncated += entries.len() - WINDOW_MAX_ENTRIES;
                }
                let haystack = nfc(&window);
                for entry in entries.into_iter().take(WINDOW_MAX_ENTRIES) {
                    let span = entry.span.trim();
                    // Verbatim reconciliation: NFC on both sides; the
                    // lemma is never checked against the text.
                    if span.is_empty() || !haystack.contains(&nfc(span)) {
                        outcome.dropped_hallucinated += 1;
                        continue;
                    }
                    if entry.lemma.trim().is_empty() {
                        outcome.dropped_invalid += 1;
                        continue;
                    }
                    // E3 union: remember every verbatim-accepted span +
                    // lemma (NFC-casefolded) for candidate reconciliation.
                    outcome.window_surfaces.push(dedup_key(span));
                    outcome.window_surfaces.push(dedup_key(&entry.lemma));
                    merge_entry(&mut merged, &mut index, entry, chapter);
                }
            }
            None => outcome.failed_windows += 1,
        }
        let left = remaining.entry(chapter).or_default();
        *left = left.saturating_sub(1);
        if *left == 0 {
            flush_chapter(ws, &mut outcome, &merged, chapter);
        }
    }
    outcome.failed = outcome.windows > 0 && outcome.failed_windows == outcome.windows;
    outcome
}

/// Apply one completed chapter's merged entries and persist the
/// done-cache accumulated so far (streaming flush): person kinds land
/// in CHARACTERS.md, other kinds in GLOSSARY.md, both through the one
/// presync apply path. Known surfaces are re-read per flush, so a
/// lemma seeded by an earlier chapter of this same run dedups here.
fn flush_chapter(
    ws: &crate::workspace::Workspace,
    outcome: &mut ScannerOutcome,
    merged: &[MergedEntry],
    chapter: u32,
) {
    let known = super::scanner::known_surfaces(ws);
    let mut delta = PreSyncDelta::default();
    for m in merged.iter().filter(|m| m.first_chapter == chapter) {
        let lemma = m.display_lemma();
        if super::scanner::surface_known(&lemma, &known)
            || m.evidence
                .iter()
                .any(|s| super::scanner::surface_known(s, &known))
        {
            outcome.deduped += 1;
            continue;
        }
        outcome.sent += 1;
        outcome.adjudicated_surfaces.push(m.key.clone());
        let kind = m.representative.kind.unwrap_or_default();
        if kind.is_person() {
            delta.new_characters.push(to_new_char(m));
        } else {
            delta.new_terms.push(to_new_term(m));
        }
    }
    if !delta.new_characters.is_empty() || !delta.new_terms.is_empty() {
        let report = apply_delta_detailed(ws, chapter, &delta);
        outcome.applied += report.applied;
        outcome.below_confidence += report.below_confidence;
        outcome.refused += report.refused;
    }
    persist_window_done(ws, outcome);
}

/// S3 done-cache read: salted hashes persisted for `chapters` in
/// VOLUME.md. The hash already folds in prompt version, system prompt
/// and model id, so a plain set membership test is the whole gate.
pub(super) fn window_done_hashes(
    ws: &crate::workspace::Workspace,
    chapters: &[u32],
) -> HashSet<String> {
    let data = crate::workspace::volume::load(ws);
    let mut out = HashSet::new();
    for chapter in chapters {
        if let Some(hashes) = data.window_scan_done.get(&chapter.to_string()) {
            out.extend(hashes.iter().cloned());
        }
    }
    out
}

/// Item 91 coverage: true when every window of `text` under the
/// current model/system salt has its hash in the persisted done set.
/// An empty text (no windows) is trivially covered. This only ever
/// answers "already extracted" — extraction successes are the only
/// hashes ever persisted (failed/deferred windows re-enter).
pub(super) fn chapter_fully_cached(
    text: &str,
    model: &AgentModel,
    system: &str,
    done: &HashSet<String>,
) -> bool {
    window_texts(text, WINDOW_MAX_CHARS)
        .iter()
        .all(|window| done.contains(&window_hash(window, model, system)))
}

/// S3 persist: merge the outcome's phase-3 successes into VOLUME.md
/// (best-effort — a failed write only loses the cache, never the run).
pub(super) fn persist_window_done(ws: &crate::workspace::Workspace, outcome: &ScannerOutcome) {
    if !outcome.window_done.is_empty() {
        let _ = crate::workspace::volume::add_window_scan_done(ws, &outcome.window_done);
    }
}

fn log_window_summary(ctx: &PipelineCtx, scope: &str, outcome: &ScannerOutcome) {
    if outcome.failed_windows > 0 {
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Warn,
            msg: format!(
                "{scope}: window-scan {} failed window(s) after one retry; continuing with the rest",
                outcome.failed_windows
            ),
        });
    }
    ctx.tx.send(AppEvent::Log {
        level: LogLevel::Info,
        msg: format!(
            "{scope}: window-scan: windows={} windows_deferred={} windows_cached={} hashes={} sent={} applied={} deduped={} dropped_hallucinated={} dropped_invalid={} truncated={} below_confidence={} refused={} failed_windows={} calls={}",
            outcome.windows,
            outcome.windows_deferred,
            outcome.windows_cached,
            outcome.window_hashes.len(),
            outcome.sent,
            outcome.applied,
            outcome.deduped,
            outcome.dropped_hallucinated,
            outcome.dropped_invalid,
            outcome.truncated,
            outcome.below_confidence,
            outcome.refused,
            outcome.failed_windows,
            outcome.calls
        ),
    });
}

/// Per-chapter window extraction (chapter presync path). `enabled`
/// is the caller's kill-switch result: off means zero calls.
pub(in crate::agents::pipeline) async fn run_window_scan_for_chapter(
    ctx: &PipelineCtx,
    chapter: u32,
    raw: &str,
    enabled: bool,
) -> ScannerOutcome {
    if !enabled {
        return ScannerOutcome::default();
    }
    let orch_client = match ctx.client_for(&ctx.models.orchestrator) {
        Ok(c) => c,
        Err(e) => {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!("chapter {chapter}: window-scan skipped: {e}"),
            });
            return ScannerOutcome {
                failed: true,
                ..ScannerOutcome::default()
            };
        }
    };
    let code = ctx.source_language.resolve_for_text(raw);
    let system = window_system_prompt(&code, ctx.target_language.label());
    // Background lane, like the structured pre-sync: never head-blocks,
    // bounded by `cfg.timeout()` with the same failed/skip outcome as a
    // missing client when the lane stays busy past the budget.
    let Some(_lane_guard) =
        crate::llm::client::background_guard_timeout(orch_client.as_ref(), ctx.cfg.timeout()).await
    else {
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Warn,
            msg: format!(
                "chapter {chapter}: window-scan skipped after {}s (background lane busy)",
                ctx.cfg.timeout().as_secs()
            ),
        });
        return ScannerOutcome {
            failed: true,
            ..ScannerOutcome::default()
        };
    };
    let done = window_done_hashes(&ctx.ws, &[chapter]);
    let outcome = extract_and_apply(
        orch_client.as_ref(),
        &ctx.models.orchestrator,
        &ctx.ws,
        &[(chapter, raw)],
        &system,
        ctx.cfg.timeout(),
        Some(super::scanner::SCANNER_CHAPTER_MAX_WINDOWS),
        &done,
    )
    .await;
    persist_window_done(&ctx.ws, &outcome);
    log_window_summary(ctx, &format!("chapter {chapter}"), &outcome);
    outcome
}

/// Volume-first window extraction over every `raw/ch_*.md` text
/// (the volume scan's scannerless branch): extraction over all
/// chapters, merged volume-wide by lemma with each entry's earliest
/// chapter stamped at apply time. Best-effort like the algorithmic
/// volume scan: a failed window never blocks chapter 1. E2 budget:
/// at most [`super::scanner::SCANNER_VOLUME_MAX_WINDOWS`] windows are
/// called; the surplus counts as `windows_deferred` and re-enters via
/// its chapter's presync window scan.
pub(in crate::agents::pipeline) async fn run_window_scan_volume(
    ctx: &PipelineCtx,
    enabled: bool,
    chapters: &[(u32, String)],
) -> ScannerOutcome {
    if !enabled || chapters.is_empty() {
        return ScannerOutcome::default();
    }
    let vol = ctx.vol_number();
    let orch_client = match ctx.client_for(&ctx.models.orchestrator) {
        Ok(c) => c,
        Err(e) => {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!("volume {vol}: window-scan skipped: {e}"),
            });
            return ScannerOutcome {
                failed: true,
                ..ScannerOutcome::default()
            };
        }
    };
    let code = ctx.source_language.resolve_for_text(&chapters[0].1);
    let system = window_system_prompt(&code, ctx.target_language.label());
    let refs: Vec<(u32, &str)> = chapters.iter().map(|(ch, t)| (*ch, t.as_str())).collect();
    let Some(_lane_guard) =
        crate::llm::client::background_guard_timeout(orch_client.as_ref(), ctx.cfg.timeout()).await
    else {
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Warn,
            msg: format!(
                "volume {vol}: window-scan skipped after {}s (background lane busy)",
                ctx.cfg.timeout().as_secs()
            ),
        });
        return ScannerOutcome {
            failed: true,
            ..ScannerOutcome::default()
        };
    };
    let chapter_numbers: Vec<u32> = chapters.iter().map(|(ch, _)| *ch).collect();
    let done = window_done_hashes(&ctx.ws, &chapter_numbers);
    let outcome = extract_and_apply(
        orch_client.as_ref(),
        &ctx.models.orchestrator,
        &ctx.ws,
        &refs,
        &system,
        ctx.cfg.timeout(),
        Some(super::scanner::SCANNER_VOLUME_MAX_WINDOWS),
        &done,
    )
    .await;
    persist_window_done(&ctx.ws, &outcome);
    log_window_summary(ctx, &format!("volume {vol}"), &outcome);
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::client::Result as LlmResult;
    use crate::llm::{ChatResponse, Choice, ResponseFormat, ResponseMessage};
    use crate::workspace::{characters, glossary};
    use async_trait::async_trait;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn response(content: &str) -> ChatResponse {
        ChatResponse {
            id: None,
            model: None,
            usage: Some(Usage {
                prompt_tokens: 5,
                completion_tokens: 5,
                total_tokens: 10,
                ..Usage::default()
            }),
            service_tier: None,
            choices: vec![Choice {
                index: 0,
                message: ResponseMessage {
                    role: Some("assistant".to_string()),
                    content: Some(content.to_string()),
                    tool_calls: None,
                },
                finish_reason: Some("stop".to_string()),
            }],
        }
    }

    /// Queued `window_scan` answers per call (index clamped at the
    /// last); `Err` entries fail the call like an API error.
    struct QueueWindow {
        calls: AtomicU32,
        responses: Vec<Result<String, ()>>,
    }

    #[async_trait]
    impl LlmClient for QueueWindow {
        async fn chat(&self, req: &ChatRequest) -> LlmResult<ChatResponse> {
            let idx = self.calls.fetch_add(1, Ordering::SeqCst) as usize;
            let schema = match &req.response_format {
                Some(ResponseFormat::JsonSchema { json_schema }) => json_schema.name.as_str(),
                _ => "",
            };
            if schema != "window_scan" {
                return Ok(response("{}"));
            }
            match self
                .responses
                .get(idx.min(self.responses.len().saturating_sub(1)))
            {
                Some(Ok(content)) => Ok(response(content)),
                Some(Err(())) => Err(crate::llm::client::LlmError::Api {
                    status: 500,
                    message: "window mock failure".to_string(),
                }),
                None => Ok(response("{}")),
            }
        }
    }

    fn entry(span: &str, lemma: &str, kind: &str, gender: &str) -> serde_json::Value {
        serde_json::json!({
            "span": span, "lemma": lemma, "kind": kind,
            "translated": lemma,
            "attrs": {"gender": gender, "aliases": [], "honorific": "", "speech_style": "", "romaji": ""},
            "note": "", "confidence": 0.9
        })
    }

    fn payload(entries: Vec<serde_json::Value>) -> String {
        serde_json::json!({ "entries": entries }).to_string()
    }

    fn temp_ws(name: &str) -> (std::path::PathBuf, crate::workspace::Workspace) {
        let dir = std::env::temp_dir().join(format!("shoya_window_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        (dir.clone(), crate::workspace::Workspace::new(dir, 1))
    }

    async fn run_core(
        client: &dyn LlmClient,
        ws: &crate::workspace::Workspace,
        chapters: &[(u32, &str)],
    ) -> ScannerOutcome {
        run_core_done(client, ws, chapters, &HashSet::new()).await
    }

    async fn run_core_done(
        client: &dyn LlmClient,
        ws: &crate::workspace::Workspace,
        chapters: &[(u32, &str)],
        done: &HashSet<String>,
    ) -> ScannerOutcome {
        extract_and_apply(
            client,
            &AgentModel::openrouter("mock"),
            ws,
            chapters,
            "test system",
            Duration::from_secs(5),
            None,
            done,
        )
        .await
    }

    fn roster_names(ws: &crate::workspace::Workspace) -> Vec<String> {
        let mut names: Vec<String> = characters::load(ws)
            .into_iter()
            .map(|c| c.jp_name)
            .collect();
        names.sort();
        names
    }

    #[test]
    fn window_texts_overlap_and_hard_split() {
        let text = "Анна пришла домой. Борис ушёл в сад. Вера читала книгу. Гриша спал на диване.";
        let windows = window_texts(text, 40);
        assert!(windows.len() >= 2, "{windows:?}");
        assert!(
            windows.iter().all(|w| w.chars().count() <= 40),
            "{windows:?}"
        );
        assert!(
            windows[0].contains("Борис ушёл в сад.") && windows[1].contains("Борис ушёл в сад."),
            "one-sentence overlap: {windows:?}"
        );
        assert_eq!(
            window_texts(text, 6000).len(),
            1,
            "no trailing overlap-only window"
        );
        let long = "А".repeat(95) + ".";
        let split = window_texts(&long, 40);
        assert_eq!(split.len(), 3);
        assert!(split.iter().all(|w| w.chars().count() <= 40));
        assert!(window_texts("   ", 40).is_empty());
    }

    #[test]
    fn scannerless_detection_and_system_prompt_language() {
        let ru = "Иван вошёл в комнату и сел у окна.";
        assert!(is_scannerless_text(SourceLanguage::Auto, ru));
        let ar = "دخلت ليلى إلى السوق وابتسمت.";
        assert!(is_scannerless_text(SourceLanguage::Auto, ar));
        assert!(!is_scannerless_text(
            SourceLanguage::English,
            "Alice walked home."
        ));
        assert!(!is_scannerless_text(
            SourceLanguage::German,
            "Hoffmann sagte laut."
        ));
        let prompt = window_system_prompt(&LanguageCode::new("ru").unwrap(), "German");
        assert!(prompt.contains("Russian (ru)"), "{prompt}");
        let prompt = window_system_prompt(&LanguageCode::AR, "German");
        assert!(prompt.contains("Arabic (ar)"), "{prompt}");
    }

    #[test]
    fn scannerless_set_matches_dedicated_registry() {
        // Every dedicated subtag (the former hardcoded seven) must
        // stay non-scannerless via `has_dedicated: true`.
        for code in [
            LanguageCode::JA,
            LanguageCode::ZH,
            LanguageCode::KO,
            LanguageCode::TH,
            LanguageCode::EN,
            LanguageCode::DE,
            LanguageCode::FR,
        ] {
            assert!(
                !is_scannerless_code(&code),
                "{code} has a dedicated profile/scanner"
            );
            assert!(crate::model::profile_for(&code).has_dedicated, "{code}");
        }
        // Regional variants keep primary-subtag semantics.
        let de_de = LanguageCode::new("de-DE").unwrap();
        assert!(!is_scannerless_code(&de_de), "de-DE selects the DE profile");
        // Codes without a dedicated profile stay scannerless.
        for code in [
            LanguageCode::new("ru").unwrap(),
            LanguageCode::AR,
            LanguageCode::new("es").unwrap(),
            LanguageCode::UND,
        ] {
            assert!(is_scannerless_code(&code), "{code} must be scannerless");
            assert!(!crate::model::profile_for(&code).has_dedicated, "{code}");
        }
        // ES carries register terms via the generic profile but no
        // dedicated scanner — the two registry flags stay independent.
        assert!(
            crate::model::profile_for(&LanguageCode::new("es").unwrap())
                .register
                .is_some()
        );
    }

    #[tokio::test]
    async fn ru_window_dedup_inflected_spans_to_lemmas() {
        let (dir, ws) = temp_ws("ru");
        let ch2 = "Иван вошёл в комнату. Мария поговорила с Иваном. Он отдал письмо Ивану. \
                   Анна увидела Петра. Дмитрий улыбнулся Ольге. Сергей кивнул Елене. Мария засмеялась.";
        let ch5 = "Иван вернулся домой. Ольга ушла в сад.";
        let first = payload(vec![
            entry("Иван", "Иван", "character", "male"),
            entry("Иваном", "Иван", "character", "male"),
            entry("Ивану", "Иван", "character", "male"),
            entry("Мария", "Мария", "character", "female"),
            entry("Анна", "Анна", "character", "female"),
            entry("Петра", "Пётр", "character", "male"),
            entry("Дмитрий", "Дмитрий", "character", "male"),
            entry("Ольге", "Ольга", "character", "female"),
            entry("Сергей", "Сергей", "character", "unknown"),
            entry("Елене", "Елена", "character", "female"),
        ]);
        let second = payload(vec![
            entry("Иван", "Иван", "character", "male"),
            entry("Ольга", "Ольга", "character", "female"),
        ]);
        let client = QueueWindow {
            calls: AtomicU32::new(0),
            responses: vec![Ok(first), Ok(second)],
        };
        let outcome = run_core(&client, &ws, &[(2, ch2), (5, ch5)]).await;
        assert_eq!(outcome.dropped_hallucinated, 0);
        assert_eq!(outcome.applied, 8, "{outcome:?}");
        assert_eq!(
            roster_names(&ws),
            [
                "Анна",
                "Дмитрий",
                "Елена",
                "Иван",
                "Мария",
                "Ольга",
                "Пётр",
                "Сергей"
            ]
        );
        let roster = characters::load(&ws);
        let ivan = roster
            .iter()
            .find(|c| c.jp_name == "Иван")
            .expect("one merged Иван");
        assert_eq!(ivan.first_seen_chapter, Some(2), "earliest chapter wins");
        let sergey = roster
            .iter()
            .find(|c| c.jp_name == "Сергей")
            .expect("Сергей seeded");
        assert_eq!(sergey.gender, None, "gender=unknown is never written");
        let maria = roster
            .iter()
            .find(|c| c.jp_name == "Мария")
            .expect("Мария seeded");
        assert_eq!(maria.gender.as_deref(), Some("female"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn hallucinated_span_is_dropped_and_counted() {
        let (dir, ws) = temp_ws("hallucination");
        let text = "Анна пришла домой и села у окна.";
        let body = payload(vec![
            entry("Анна", "Анна", "character", "female"),
            entry("Борис", "Борис", "character", "male"),
        ]);
        let client = QueueWindow {
            calls: AtomicU32::new(0),
            responses: vec![Ok(body)],
        };
        let outcome = run_core(&client, &ws, &[(1, text)]).await;
        assert_eq!(outcome.dropped_hallucinated, 1);
        assert_eq!(outcome.applied, 1);
        assert_eq!(roster_names(&ws), ["Анна"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn ar_window_extraction_seeds_entries() {
        let (dir, ws) = temp_ws("ar");
        let text = "دخلت ليلى إلى السوق. رأى عمر ليلى في المكتبة. ابتسم خالد لسارة وضحك الجميع.";
        let body = payload(vec![
            entry("ليلى", "ليلى", "character", "female"),
            entry("عمر", "عمر", "character", "male"),
            entry("خالد", "خالد", "character", "male"),
            entry("سارة", "سارة", "character", "female"),
        ]);
        let client = QueueWindow {
            calls: AtomicU32::new(0),
            responses: vec![Ok(body)],
        };
        let outcome = run_core(&client, &ws, &[(1, text)]).await;
        assert_eq!(outcome.applied, 4, "{outcome:?}");
        assert_eq!(roster_names(&ws), ["خالد", "سارة", "عمر", "ليلى"]);
        assert!(glossary::load(&ws).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn failed_window_retries_once_then_run_continues() {
        let (dir, ws) = temp_ws("window_failure");
        // >6000 chars of short sentences => at least two windows.
        let text = "Анна сказала слово и улыбнулась. ".repeat(400);
        let body = payload(vec![entry("Анна", "Анна", "character", "female")]);
        let client = QueueWindow {
            calls: AtomicU32::new(0),
            responses: vec![Err(()), Err(()), Ok(body)],
        };
        let outcome = run_core(&client, &ws, &[(1, &text)]).await;
        assert!(
            outcome.windows >= 2,
            "fixture spans windows: {}",
            outcome.windows
        );
        assert_eq!(outcome.failed_windows, 1);
        assert!(!outcome.failed, "later windows landed");
        assert_eq!(roster_names(&ws), ["Анна"], "window-2 entries present");
        assert_eq!(
            client.calls.load(Ordering::SeqCst),
            (outcome.windows + 1) as u32,
            "one extra attempt for the failed window's single retry"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn known_lemma_is_deduped_without_apply() {
        let (dir, ws) = temp_ws("known_dedup");
        let text = "Анна пришла домой.";
        let body = payload(vec![entry("Анна", "Анна", "character", "female")]);
        let client = QueueWindow {
            calls: AtomicU32::new(0),
            responses: vec![Ok(body)],
        };
        let first = run_core(&client, &ws, &[(1, text)]).await;
        assert_eq!(first.applied, 1);
        let second = run_core(&client, &ws, &[(1, text)]).await;
        assert_eq!(second.applied, 0);
        assert_eq!(second.deduped, 1, "already-known lemma skipped at apply");
        assert_eq!(roster_names(&ws), ["Анна"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Content-dispatched window mock for the parallel-collect test:
    /// the first window sleeps longest, so completion order differs
    /// from window order; in-flight overlap is tracked so the test
    /// proves concurrency by counter, not by wall-clock timing.
    struct SlowFirstWindow {
        calls: AtomicU32,
        inflight: AtomicU32,
        max_inflight: AtomicU32,
    }

    #[async_trait]
    impl LlmClient for SlowFirstWindow {
        async fn chat(&self, req: &ChatRequest) -> LlmResult<ChatResponse> {
            let schema = match &req.response_format {
                Some(ResponseFormat::JsonSchema { json_schema }) => json_schema.name.as_str(),
                _ => "",
            };
            if schema != "window_scan" {
                return Ok(response("{}"));
            }
            self.calls.fetch_add(1, Ordering::SeqCst);
            let prompt = req
                .messages
                .iter()
                .filter_map(|m| m.content.as_deref())
                .collect::<Vec<_>>()
                .join("\n");
            // Window segments are monotonic (Альфа, then Бета, then
            // Гамма), so the latest marker present names the window.
            let (kind, body) = if prompt.contains("Гамма") {
                (
                    2,
                    payload(vec![
                        entry_named("Анна", "Анна", "AnnaThird"),
                        entry_named("Гришу", "Гриша", "Grisha"),
                    ]),
                )
            } else if prompt.contains("Бета") {
                (
                    1,
                    payload(vec![
                        entry_named("Анна", "Анна", "AnnaSecond"),
                        entry_named("Веру", "Вера", "Vera"),
                    ]),
                )
            } else {
                (
                    0,
                    payload(vec![
                        entry_named("Анна", "Анна", "AnnaFirst"),
                        entry_named("Бориса", "Борис", "Boris"),
                    ]),
                )
            };
            let now = self.inflight.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_inflight.fetch_max(now, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(if kind == 0 { 300 } else { 30 })).await;
            self.inflight.fetch_sub(1, Ordering::SeqCst);
            Ok(response(&body))
        }
    }

    fn entry_named(span: &str, lemma: &str, translated: &str) -> serde_json::Value {
        serde_json::json!({
            "span": span, "lemma": lemma, "kind": "character",
            "translated": translated,
            "attrs": {"gender": "female", "aliases": [], "honorific": "", "speech_style": "", "romaji": ""},
            "note": "", "confidence": 0.9
        })
    }

    #[tokio::test]
    async fn parallel_collect_preserves_window_order_and_dedup() {
        let (dir, ws) = temp_ws("parallel_order");
        // Three >6000-char segments => several windows; Анна appears
        // in every window with equal confidence, so the first
        // window's entry must win the representative tie-break even
        // though its (slowest) call completes last.
        let text = format!(
            "{}{}{}",
            "Анна встретила Бориса Альфа. ".repeat(250),
            "Анна встретила Веру Бета. ".repeat(250),
            "Анна встретила Гришу Гамма. ".repeat(250),
        );
        let client = SlowFirstWindow {
            calls: AtomicU32::new(0),
            inflight: AtomicU32::new(0),
            max_inflight: AtomicU32::new(0),
        };
        let outcome = run_core(&client, &ws, &[(1, &text)]).await;
        assert!(outcome.windows >= 3, "fixture spans windows: {outcome:?}");
        assert_eq!(outcome.failed_windows, 0);
        assert_eq!(outcome.dropped_hallucinated, 0);
        assert_eq!(
            outcome.calls, outcome.windows,
            "every window landed first try"
        );
        assert_eq!(outcome.applied, 4, "{outcome:?}");
        assert_eq!(roster_names(&ws), ["Анна", "Борис", "Вера", "Гриша"]);
        let roster = characters::load(&ws);
        let anna = roster
            .iter()
            .find(|c| c.jp_name == "Анна")
            .expect("one merged Анна");
        assert_eq!(
            anna.translated_name, "AnnaFirst",
            "representative tie-break follows window order, not completion order"
        );
        assert_eq!(anna.first_seen_chapter, Some(1));
        let max_inflight = client.max_inflight.load(Ordering::SeqCst);
        assert!(
            (2..=WINDOW_PARALLELISM as u32).contains(&max_inflight),
            "window calls overlapped within the bound (max_inflight={max_inflight})"
        );
        assert_eq!(
            client.calls.load(Ordering::SeqCst) as usize,
            outcome.windows,
            "no retries: counters match the sequential shape"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// S3: a second run over the same texts with the first run's
    /// successful hashes as the done set makes zero window calls.
    #[tokio::test]
    async fn done_cache_second_run_makes_zero_window_calls() {
        let (dir, ws) = temp_ws("done_cache_hit");
        let text = "Анна пришла домой и села у окна.";
        let body = payload(vec![entry("Анна", "Анна", "character", "female")]);
        let client = QueueWindow {
            calls: AtomicU32::new(0),
            responses: vec![Ok(body)],
        };
        let first = run_core(&client, &ws, &[(1, text)]).await;
        assert_eq!(client.calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            first.window_done[&1].len(),
            1,
            "success recorded: {first:?}"
        );
        let done: HashSet<String> = first.window_done.values().flatten().cloned().collect();
        let second = run_core_done(&client, &ws, &[(1, text)], &done).await;
        assert_eq!(
            client.calls.load(Ordering::SeqCst),
            1,
            "cached window makes no new call"
        );
        assert_eq!(second.windows, 0);
        assert_eq!(second.windows_cached, 1);
        assert_eq!(second.calls, 0);
        assert!(second.window_done.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// S3 trap case: a window that failed after its retry is NOT recorded
    /// (plan-time hashes must never persist), so the next run repeats it.
    #[tokio::test]
    async fn failed_window_is_not_cached_and_is_repeated_next_run() {
        let (dir, ws) = temp_ws("done_cache_miss_failed");
        let text = "Анна пришла домой и села у окна.";
        let body = payload(vec![entry("Анна", "Анна", "character", "female")]);
        let client = QueueWindow {
            calls: AtomicU32::new(0),
            responses: vec![Err(()), Err(()), Ok(body)],
        };
        let first = run_core(&client, &ws, &[(1, text)]).await;
        assert_eq!(first.failed_windows, 1);
        assert!(first.window_hashes.is_empty(), "no plan-time hash kept");
        assert!(first.window_done.is_empty(), "failed window not persisted");
        assert_eq!(client.calls.load(Ordering::SeqCst), 2, "try + one retry");
        let done: HashSet<String> = first.window_done.values().flatten().cloned().collect();
        let second = run_core_done(&client, &ws, &[(1, text)], &done).await;
        assert_eq!(
            client.calls.load(Ordering::SeqCst),
            3,
            "failed window repeated on the next run"
        );
        assert_eq!(second.failed_windows, 0);
        assert_eq!(second.window_done[&1].len(), 1);
        assert_eq!(roster_names(&ws), ["Анна"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// S3 salt: the done-cache key binds model and system prompt, so a
    /// model swap or prompt edit can never hit a stale entry.
    #[test]
    fn window_hash_differs_by_system_and_model() {
        let text = "Анна пришла домой.";
        let a = window_hash(text, &AgentModel::openrouter("mock-a"), "sys-a");
        let same = window_hash(text, &AgentModel::openrouter("mock-a"), "sys-a");
        let other_model = window_hash(text, &AgentModel::openrouter("mock-b"), "sys-a");
        let other_system = window_hash(text, &AgentModel::openrouter("mock-a"), "sys-b");
        assert_eq!(a, same);
        assert_ne!(a, other_model);
        assert_ne!(a, other_system);
    }

    /// Fix-A invariant: the strict schema carries exactly one
    /// translated field and one capped free-text field per entry
    /// (no parallel notes/gloss or name/term twins), the prompt caps
    /// note/aliases, and the completion ceiling leaves >=128
    /// tokens/entry of headroom over the 64-entry window cap.
    #[test]
    fn window_scan_schema_and_prompt_bound_output() {
        let schema = window_scan_schema();
        let items = &schema["properties"]["entries"]["items"];
        let props: Vec<&str> = items["properties"]
            .as_object()
            .expect("entry properties")
            .keys()
            .map(String::as_str)
            .collect();
        for gone in ["translated_name", "translated_term", "notes", "gloss"] {
            assert!(
                !props.contains(&gone),
                "schema still carries {gone}: {props:?}"
            );
        }
        for kept in [
            "span",
            "lemma",
            "kind",
            "translated",
            "attrs",
            "note",
            "confidence",
        ] {
            assert!(props.contains(&kept), "schema dropped {kept}: {props:?}");
        }
        let prompt = window_system_prompt(&LanguageCode::JA, "German");
        assert!(prompt.contains("at most 8 words"), "{prompt}");
        assert!(prompt.contains("at most 3 variants"), "{prompt}");
        assert!(
            WINDOW_MAX_COMPLETION_TOKENS as usize >= WINDOW_MAX_ENTRIES * 128,
            "completion ceiling below 128 tokens/entry"
        );
    }

    /// Content-dispatched mock whose chapter-2 window blocks until
    /// released, proving chapter 1 flushed (both stores) before the
    /// later window completes.
    struct BlockingSecondWindow {
        release: std::sync::Arc<tokio::sync::Notify>,
    }

    #[async_trait]
    impl LlmClient for BlockingSecondWindow {
        async fn chat(&self, req: &ChatRequest) -> LlmResult<ChatResponse> {
            let schema = match &req.response_format {
                Some(ResponseFormat::JsonSchema { json_schema }) => json_schema.name.as_str(),
                _ => "",
            };
            if schema != "window_scan" {
                return Ok(response("{}"));
            }
            let prompt = req
                .messages
                .iter()
                .filter_map(|m| m.content.as_deref())
                .collect::<Vec<_>>()
                .join("\n");
            if prompt.contains("Вера увидела") {
                self.release.notified().await;
                Ok(response(&payload(vec![
                    entry("Вера", "Вера", "character", "female"),
                    entry("Гришу", "Гриша", "character", "male"),
                    entry("Париже", "Париж", "location", ""),
                ])))
            } else {
                Ok(response(&payload(vec![
                    entry("Анна", "Анна", "character", "female"),
                    entry("Бориса", "Борис", "character", "male"),
                    entry("Лондоне", "Лондон", "location", ""),
                ])))
            }
        }
    }

    fn glossary_terms(ws: &crate::workspace::Workspace) -> Vec<String> {
        let mut terms: Vec<String> = glossary::load(ws).into_iter().map(|t| t.jp_term).collect();
        terms.sort();
        terms
    }

    /// Fix B: chapter 1 lands in CHARACTERS.md (character kinds) and
    /// GLOSSARY.md (location kind) while chapter 2's window is still
    /// blocked — the old end-batching applied nothing until every
    /// window of the run had collected.
    #[tokio::test]
    async fn chapter_flush_lands_in_both_stores_before_later_window() {
        let (dir, ws) = temp_ws("chapter_flush");
        let ws = std::sync::Arc::new(ws);
        let ch1 = "Анна встретила Бориса в Лондоне.";
        let ch2 = "Вера увидела Гришу в Париже.";
        let release = std::sync::Arc::new(tokio::sync::Notify::new());
        let client = std::sync::Arc::new(BlockingSecondWindow {
            release: release.clone(),
        });
        let ws_run = ws.clone();
        let client_run = client.clone();
        let handle = tokio::spawn(async move {
            extract_and_apply(
                client_run.as_ref(),
                &AgentModel::openrouter("mock"),
                &ws_run,
                &[(1, ch1), (2, ch2)],
                "test system",
                Duration::from_secs(10),
                None,
                &HashSet::new(),
            )
            .await
        });
        let mut landed = false;
        for _ in 0..200 {
            if roster_names(&ws).iter().any(|n| n == "Анна")
                && glossary_terms(&ws).iter().any(|t| t == "Лондон")
            {
                landed = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let early_roster = roster_names(&ws);
        release.notify_one();
        let outcome = handle.await.expect("extraction task");
        assert!(
            landed,
            "chapter 1 finds visible in both stores before chapter 2 completes"
        );
        assert!(
            !early_roster.iter().any(|n| n == "Вера"),
            "chapter 2 must not be applied before its window lands"
        );
        assert_eq!(outcome.applied, 6, "{outcome:?}");
        assert_eq!(roster_names(&ws), ["Анна", "Борис", "Вера", "Гриша"]);
        assert_eq!(glossary_terms(&ws), ["Лондон", "Париж"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Fix C: the done-cache round-trips through VOLUME.md — a
    /// second run over the same text with the persisted hashes
    /// makes zero window calls (the resume path of both wrappers).
    #[tokio::test]
    async fn window_scan_done_cache_hit_skips_rescan() {
        let (dir, ws) = temp_ws("done_persisted");
        let text = "Анна пришла домой и села у окна.";
        let body = payload(vec![entry("Анна", "Анна", "character", "female")]);
        let client = QueueWindow {
            calls: AtomicU32::new(0),
            responses: vec![Ok(body)],
        };
        let first = run_core(&client, &ws, &[(1, text)]).await;
        assert_eq!(client.calls.load(Ordering::SeqCst), 1);
        persist_window_done(&ws, &first);
        let done = window_done_hashes(&ws, &[1]);
        assert_eq!(done.len(), 1, "hash round-tripped through VOLUME.md");
        let second = run_core_done(&client, &ws, &[(1, text)], &done).await;
        assert_eq!(
            client.calls.load(Ordering::SeqCst),
            1,
            "persisted done-cache hit makes no new window call"
        );
        assert_eq!(second.windows_cached, 1);
        assert_eq!(second.calls, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
