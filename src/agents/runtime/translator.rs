//! Run the Translator agent (Thai, json_schema `translation_result`) for one chunk.

use crate::agents::context::budget::adaptive_max_tokens;
use crate::agents::continuity::{SourceWindow, build_translator_user_msg_for_source};
use crate::agents::prompts::{translator_system_for_source_domain, with_style_bible_block};
use crate::agents::tokenize::estimate_tokens;
use crate::llm::client::{LlmClient, LlmError};
use crate::llm::structured::{
    StructuredStreamDelta, chat_structured_stream_fields, translator_schema_for,
};
use crate::llm::{ChatRequest, Message, Usage};
use crate::model::{
    AgentModel, DomainProfile, LanguageCode, SourceLanguage, TargetLanguage, ThoughtProcessField,
    TranslatorOut,
};

/// Every value that can change a Translator request. Lookahead drafts are reusable
/// only when this complete value still matches after the preceding metadata turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranslatorInput {
    pub model: AgentModel,
    pub target_language: TargetLanguage,
    /// Detected language of `raw_chunk` (Auto behaves like Japanese).
    pub source_language: SourceLanguage,
    /// Chapter-start resolved effective source code, threaded from
    /// the chapter snapshot (`und` when unresolved/textless). Binds
    /// the TM fuzzy key; prompts still compose from
    /// `source_language` above.
    pub source_code: LanguageCode,
    /// Domain profile (U13): selects prompt framing + strict schema
    /// (`pov`/`new_characters` optional in generic mode).
    pub domain_profile: DomainProfile,
    /// Complete project STYLE.md for the system prompt (KV-Ordnung).
    pub style_md: std::sync::Arc<str>,
    /// Volume bible text for the volume (`Vol_NN/volume_bible.md`, may be
    /// empty): static system-prefix block alongside `style_md`.
    pub bible_md: std::sync::Arc<str>,
    pub reference_ctx: std::sync::Arc<str>,
    pub previous_translation: Vec<String>,
    pub current_pov: Option<String>,
    /// Previous chunk's tail sentences (read-only pronoun/flow anchor).
    pub prev_source_tail: std::sync::Arc<str>,
    /// Next chunk's head sentence (read-only direction cue).
    pub next_source_head: std::sync::Arc<str>,
    pub raw_chunk: std::sync::Arc<str>,
    pub feedback: Option<String>,
    pub attempt: u32,
}

#[derive(Debug, thiserror::Error)]
#[error("{source}")]
pub struct TranslatorStreamError {
    #[source]
    source: LlmError,
    partial_translated_text: String,
    /// True when salvage recovered only the prefix of a payload the model
    /// never finished (length cutoff). Such drafts must enter the
    /// pipeline's `length_truncation` retry path instead of being
    /// committed — or TM-stored — as a complete translation.
    length_truncated: bool,
}

impl TranslatorStreamError {
    pub fn partial_translated_text(&self) -> &str {
        &self.partial_translated_text
    }

    /// True when the underlying failure is a provider content-policy block (e.g.
    /// Gemini `PROHIBITED_CONTENT`), which a verbatim retry can't clear.
    pub fn is_content_policy_block(&self) -> bool {
        self.source.is_content_policy_block()
    }

    /// True for `finish_reason=length`, which needs a tighten-output retry.
    pub fn is_length_truncation(&self) -> bool {
        self.length_truncated || self.source.is_length_truncation()
    }

    /// True for an HTTP 429 / explicit rate-limit fault after transport retries.
    pub fn is_rate_limited(&self) -> bool {
        self.source.is_rate_limited()
    }

    /// Server's `Retry-After` hint (seconds) behind the wrapped fault, if any.
    /// Feeds the pipeline network-hold so a 429 waits the requested window.
    pub fn retry_after_secs(&self) -> Option<u64> {
        self.source.retry_after_secs()
    }

    /// True for a pure infrastructure fault (DNS/timeout/reset/refused, HTTP
    /// 408/429/502/503/504/529): wait it out instead of failing the chunk.
    pub fn is_infra_hold(&self) -> bool {
        self.source.is_infra_hold()
    }

    pub fn is_provider_pressure(&self) -> bool {
        matches!(
            self.source,
            LlmError::RateLimited { .. } | LlmError::Transport(_)
        ) || self.source.is_retryable()
    }

    /// HTTP status behind the wrapped fault, if any (M1 5xx accounting).
    pub fn api_status(&self) -> Option<u16> {
        self.source.api_status()
    }

    /// The wrapped transport fault (M3 egress routing classifies it).
    pub fn llm_error(&self) -> &LlmError {
        &self.source
    }

    #[cfg(test)]
    pub(crate) fn for_test(source: LlmError) -> Self {
        Self {
            source,
            partial_translated_text: String::new(),
            length_truncated: false,
        }
    }
}

pub async fn translate_chunk_streaming<F>(
    client: &dyn LlmClient,
    input: &TranslatorInput,
    on_delta: F,
    on_reasoning_delta: impl for<'a> FnMut(&'a str) + Send,
    on_thought_delta: impl for<'a> FnMut(ThoughtProcessField, &'a str) + Send,
    scope: Option<crate::debug::bus::DebugScope>,
) -> std::result::Result<(TranslatorOut, Usage, bool), TranslatorStreamError>
where
    F: for<'a> FnMut(&'a str) + Send,
{
    let req = translator_request_for_language(
        &input.model,
        input.target_language,
        input.source_language,
        input.domain_profile,
        &input.style_md,
        &input.bible_md,
        &input.reference_ctx,
        &input.previous_translation,
        input.current_pov.as_deref(),
        &SourceWindow::new(
            input.prev_source_tail.clone(),
            input.next_source_head.clone(),
        ),
        &input.raw_chunk,
        input.feedback.as_deref(),
        input.attempt,
    );
    let mut partial_translated_text = String::new();
    let mut on_delta = on_delta;
    let mut on_reasoning_delta = on_reasoning_delta;
    let mut on_thought_delta = on_thought_delta;
    let mut streamed_translated_text = false;
    let mut relay_delta = |stream_delta: StructuredStreamDelta<'_>| match stream_delta {
        StructuredStreamDelta::Reasoning(delta) => on_reasoning_delta(delta),
        StructuredStreamDelta::Field(field, delta) => match field {
            "scene_analysis" => on_thought_delta(ThoughtProcessField::SceneAnalysis, delta),
            "glossary_check" => on_thought_delta(ThoughtProcessField::GlossaryCheck, delta),
            "translated_text" => {
                streamed_translated_text = true;
                partial_translated_text.push_str(delta);
                on_delta(delta);
            }
            _ => {}
        },
    };

    // The pipeline owns Translator retries so it can react to partial streamed
    // `translated_text` instead of silently replaying the same prompt here.
    let res = crate::debug::calls::with_scope(
        scope,
        chat_structured_stream_fields::<TranslatorOut, _>(
            client,
            req,
            "translation_result",
            translator_schema_for(input.domain_profile, input.target_language),
            0,
            &["scene_analysis", "glossary_check", "translated_text"],
            &mut relay_delta,
        ),
    )
    .await;

    match res {
        Ok((out, usage, _)) => Ok((out, usage, streamed_translated_text)),
        Err(source) => {
            // The model sometimes returns a valid translation with a missing
            // or malformed analysis block (e.g. after a be-concise retry).
            // A missing `thought_process` must never void a good translation.
            // A merely truncated payload is different: only a prefix
            // arrived, so it must not commit as a complete draft.
            if let Some(raw) = source.parse_raw()
                && let Some((out, truncated)) = salvage_translator_out(raw)
            {
                if !truncated {
                    return Ok((out, Usage::default(), streamed_translated_text));
                }
                // Surface as length_truncation so the pipeline retries
                // tightened; the salvaged prefix rides along as partial
                // text for the final-attempt salvage-to-review path.
                let partial = if partial_translated_text.is_empty() {
                    out.translated_text
                } else {
                    partial_translated_text
                };
                return Err(TranslatorStreamError {
                    source,
                    partial_translated_text: partial,
                    length_truncated: true,
                });
            }
            Err(TranslatorStreamError {
                source,
                partial_translated_text,
                length_truncated: false,
            })
        }
    }
}

/// Context + prompt versions for one translator input (see
/// [`tm_key_for_input`]). Split out so the fuzzy-suggestion path can
/// query candidates under the *same* context version the exact key
/// uses — candidates from any other context are never surfaced.
fn tm_versions_for_input(input: &TranslatorInput) -> (String, String) {
    let version = crate::llm::translation_memory::context_version(
        &input.style_md,
        &input.bible_md,
        &input.reference_ctx,
        &input.previous_translation,
        &input.prev_source_tail,
        &input.next_source_head,
        input.current_pov.as_deref(),
    );
    let prompt_version = crate::llm::translation_memory::prompt_version(
        &translator_system_for_source_domain(
            input.target_language,
            input.source_language,
            input.domain_profile,
        ),
        &translator_schema_for(input.domain_profile, input.target_language).to_string(),
    );
    (version, prompt_version)
}

/// Reference block for fuzzy TM suggestions, appended to the user-side
/// reference context (never the static system prefix, §2.4). Each
/// candidate shows its stored source and previous translation so the
/// model can judge the resemblance itself; the framing is explicit
/// that these are references, not instructions and not the text to
/// translate. Fields are char-capped so a long stored chunk cannot
/// bloat the prompt unboundedly.
fn fuzzy_reference_block(
    suggestions: &[crate::llm::translation_memory::TmSuggestion],
    target_language: TargetLanguage,
) -> String {
    fn cap(text: &str, max_chars: usize) -> String {
        if text.chars().count() <= max_chars {
            text.to_string()
        } else {
            let cut: String = text.chars().take(max_chars).collect();
            format!("{cut}…")
        }
    }
    // Framing follows the target language; non-German targets get the
    // neutral English framing instead of hardcoded German.
    let (header, source_label, previous_label) = match target_language {
        TargetLanguage::German => (
            "Frühere Übersetzungen ähnlicher Quelltexte (nur Referenz — \
             übersetze den aktuellen Quelltext eigenständig und übernimm \
             nichts, was zu ihm nicht passt):",
            "Quelltext",
            "Frühere Übersetzung",
        ),
        _ => (
            "Previous translations of similar source texts (reference only — \
             translate the current source text independently and do not \
             adopt anything that does not fit it):",
            "Source text",
            "Previous translation",
        ),
    };
    let mut out = format!("<<TM_FUZZY_SUGGESTIONS>>\n{header}");
    for (i, s) in suggestions.iter().enumerate() {
        let previous = serde_json::from_str::<TranslatorOut>(&s.payload)
            .map(|o| o.translated_text)
            .unwrap_or_else(|_| s.payload.clone());
        out.push_str(&format!(
            "\n[{}] score={} permille\n{source_label}: {}\n{previous_label}: {}",
            i + 1,
            s.score_permille,
            cap(&s.source, 600),
            cap(&previous, 600),
        ));
    }
    out.push_str("\n<<END_TM_FUZZY_SUGGESTIONS>>");
    out
}

/// TM key for one translator input: normalized source + languages +
/// model, versioned by the full non-source prompt context (style,
/// bible, chunk-filtered glossary/characters, continuity, window, POV)
/// and by the prompt version (core system prompt + output schema), so a
/// prompt-pack edit invalidates entries rendered under the old prompt.
fn tm_key_for_input(input: &TranslatorInput) -> String {
    let (version, prompt_version) = tm_versions_for_input(input);
    crate::llm::translation_memory::tm_key(
        &input.raw_chunk,
        input.source_language,
        input.target_language,
        &input.model,
        &version,
        &prompt_version,
    )
}

/// Cache-telemetry tags for one translator input: the fingerprint of the
/// exact leading `system` message `translator_request_for_language`
/// builds (style/bible block over the language pack) and the TM prompt
/// version over the same pack + schema. Purely observational — computed
/// from the input, never fed back into the request.
pub fn input_cache_tags(
    input: &TranslatorInput,
) -> (crate::llm::metering::PrefixFingerprint, String) {
    let base = translator_system_for_source_domain(
        input.target_language,
        input.source_language,
        input.domain_profile,
    );
    let system = with_style_bible_block(&base, &input.style_md, &input.bible_md);
    let fingerprint = crate::llm::metering::prefix_fingerprint(&[Message::system(system)]);
    let version = crate::llm::translation_memory::prompt_version(
        &base,
        &translator_schema_for(input.domain_profile, input.target_language).to_string(),
    );
    (fingerprint, version)
}

/// [`translate_chunk_streaming`] behind the translation memory: an
/// exact hit replays the stored draft (one `on_delta` with the full
/// text) and skips the LLM call; a miss fills the cache after a
/// successful call. On a miss, lexical fuzzy suggestions (same
/// context version only) are injected as reference material — never
/// replayed. Feedback-conditioned retries bypass the cache entirely
/// (exact and fuzzy alike), so review/guard repair always reaches
/// the model unchanged.
#[allow(clippy::too_many_arguments)]
pub async fn translate_chunk_streaming_cached<F>(
    client: &dyn LlmClient,
    input: &TranslatorInput,
    tm: Option<&crate::llm::translation_memory::TranslationMemory>,
    mut on_delta: F,
    on_reasoning_delta: impl for<'a> FnMut(&'a str) + Send,
    on_thought_delta: impl for<'a> FnMut(ThoughtProcessField, &'a str) + Send,
    scope: Option<crate::debug::bus::DebugScope>,
) -> std::result::Result<(TranslatorOut, Usage, bool), TranslatorStreamError>
where
    F: for<'a> FnMut(&'a str) + Send,
{
    let cacheable = tm.is_some() && input.feedback.is_none();
    let versions = cacheable.then(|| tm_versions_for_input(input));
    let key = cacheable.then(|| tm_key_for_input(input));
    if let (Some(mem), Some(key)) = (tm, key.as_deref())
        && let Some(payload) = mem.get(key, &input.raw_chunk)
        && let Ok(out) = serde_json::from_str::<TranslatorOut>(&payload)
        && !out.translated_text.is_empty()
    {
        crate::debug::bus::global().record_tm_hit(scope.as_ref());
        on_delta(&out.translated_text);
        return Ok((out, Usage::default(), true));
    }
    // Exact miss: lexical fuzzy suggestions (same context version and
    // same fuzzy binding — languages, prompt version, model/effort)
    // ride along as reference material in the user-side context. They
    // never replay a draft — the model call below always runs, and the
    // fresh result is stored under the exact key. Feedback retries are
    // not cacheable, so they never see suggestions either.
    let suggestions = match (tm, versions.as_ref()) {
        (Some(mem), Some((ctx, prompt_version))) => {
            let binding = crate::llm::translation_memory::fuzzy_binding_for_code(
                input.source_code.as_str(),
                input.target_language,
                &input.model,
                prompt_version,
            );
            mem.suggest(&input.raw_chunk, ctx, &binding)
        }
        _ => Vec::new(),
    };
    let augmented;
    let request_input = if suggestions.is_empty() {
        input
    } else {
        let best = suggestions.first().map_or(0, |s| s.score_permille);
        crate::debug::bus::global().record_tm_suggestions(scope.as_ref(), suggestions.len(), best);
        augmented = TranslatorInput {
            reference_ctx: format!(
                "{}\n\n{}",
                input.reference_ctx,
                fuzzy_reference_block(&suggestions, input.target_language)
            )
            .into(),
            ..input.clone()
        };
        &augmented
    };
    let res = translate_chunk_streaming(
        client,
        request_input,
        on_delta,
        on_reasoning_delta,
        on_thought_delta,
        scope,
    )
    .await;
    // Only complete drafts reach this store: a length-truncated salvage
    // returns Err from `translate_chunk_streaming`, so it can never be
    // cached here ahead of audit/review. The store carries source +
    // context + binding metadata (v3) so later chunks can fuzzy-suggest it.
    if cacheable
        && let Ok((out, _, _)) = &res
        && !out.translated_text.is_empty()
        && let (Some(mem), Some(key), Some((ctx, prompt_version))) =
            (tm, key.as_deref(), versions.as_ref())
        && let Ok(payload) = serde_json::to_string(out)
    {
        let binding = crate::llm::translation_memory::fuzzy_binding_for_code(
            input.source_code.as_str(),
            input.target_language,
            &input.model,
            prompt_version,
        );
        mem.store_with_source(key.to_string(), payload, &input.raw_chunk, ctx, &binding);
    }
    res
}

/// Lenient fallback for a `translation_result` payload that failed strict
/// parsing: extract `translated_text` (plus `pov` when present) and fill the
/// rest with defaults. The flag is `true` when only a length-cut prefix
/// could be decoded — the payload never parsed as whole JSON, so the
/// caller must treat the draft as truncated, not complete.
fn salvage_translator_out(raw: &str) -> Option<(TranslatorOut, bool)> {
    let cleaned = strip_json_fences(raw);
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(cleaned)
        && let Some(text) = value.get("translated_text").and_then(|v| v.as_str())
        && !text.trim().is_empty()
    {
        return Some((
            TranslatorOut {
                thought_process: crate::model::ThoughtProcess::default(),
                translated_text: text.to_string(),
                pov: value
                    .get("pov")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                ..Default::default()
            },
            false,
        ));
    }
    // Truncated mid-string (length cutoff): decode what arrived so the
    // pipeline can retry the chunk tightened instead of losing it — the
    // prefix is flagged truncated and never commits as-is.
    let text = extract_truncated_json_string(cleaned, "translated_text")?;
    if text.trim().is_empty() {
        return None;
    }
    Some((
        TranslatorOut {
            thought_process: crate::model::ThoughtProcess::default(),
            translated_text: text,
            ..Default::default()
        },
        true,
    ))
}

fn strip_json_fences(raw: &str) -> &str {
    let trimmed = raw.trim();
    trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```"))
        .unwrap_or(trimmed)
        .trim_end_matches("```")
        .trim()
}

/// Best-effort decode of a `"key": "value"` string that may end mid-escape
/// (truncated stream). Returns the decoded prefix, or `None` when the key
/// has no string value.
fn extract_truncated_json_string(raw: &str, key: &str) -> Option<String> {
    let quoted = format!("\"{key}\"");
    let mut search = raw;
    let value_start = loop {
        let kpos = search.find(quoted.as_str())?;
        let after = &search[kpos + quoted.len()..];
        let colon = after.find(':')?;
        let candidate = after[colon + 1..].trim_start_matches([' ', '\t', '\n', '\r']);
        if candidate.starts_with('"') {
            break kpos
                + quoted.len()
                + colon
                + 1
                + (after[colon + 1..].len() - candidate.len())
                + 1;
        }
        search = &after[colon + 1..];
    };
    let mut out = String::new();
    let mut chars = raw[value_start..].chars();
    loop {
        match chars.next() {
            None => break, // truncated: keep the decoded prefix
            Some('"') => break,
            Some('\\') => match chars.next() {
                None => break,
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some('u') => {
                    let hex: String = chars.by_ref().take(4).collect();
                    if let Ok(code) = u32::from_str_radix(&hex, 16)
                        && let Some(c) = char::from_u32(code)
                    {
                        out.push(c);
                        continue;
                    }
                    out.push_str(&format!("\\u{hex}"));
                }
                Some(other) => out.push(other),
            },
            Some(c) => out.push(c),
        }
    }
    Some(out)
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn translator_request(
    model: &AgentModel,
    reference_ctx: &str,
    previous_translation: &[String],
    current_pov: Option<&str>,
    window: &SourceWindow,
    raw_chunk: &str,
    feedback: Option<&str>,
    attempt: u32,
) -> ChatRequest {
    translator_request_for_language(
        model,
        TargetLanguage::Thai,
        SourceLanguage::Auto,
        DomainProfile::Literary,
        "",
        "",
        reference_ctx,
        previous_translation,
        current_pov,
        window,
        raw_chunk,
        feedback,
        attempt,
    )
}

#[allow(clippy::too_many_arguments)]
fn translator_request_for_language(
    model: &AgentModel,
    target_language: TargetLanguage,
    source_language: SourceLanguage,
    domain_profile: DomainProfile,
    style_md: &str,
    bible_md: &str,
    reference_ctx: &str,
    previous_translation: &[String],
    current_pov: Option<&str>,
    window: &SourceWindow,
    raw_chunk: &str,
    feedback: Option<&str>,
    attempt: u32,
) -> ChatRequest {
    let mut user = String::new();
    let retry_feedback = feedback.map(str::trim).filter(|fb| !fb.is_empty());

    let rctx = reference_ctx.trim();
    if !rctx.is_empty() {
        user.push_str(rctx);
        user.push_str("\n\n");
    }

    user.push_str(&build_translator_user_msg_for_source(
        target_language,
        source_language,
        previous_translation,
        current_pov,
        window,
        raw_chunk,
        retry_feedback,
        attempt,
    ));

    let mut messages = vec![
        Message::system(with_style_bible_block(
            &translator_system_for_source_domain(target_language, source_language, domain_profile),
            style_md,
            bible_md,
        )),
        Message::user(user),
    ];
    if retry_feedback.is_some() {
        messages.push(Message::user(format_retry_feedback_reminder(
            target_language,
            attempt,
        )));
    }

    let prompt_estimate = prompt_estimate_tokens(&messages);
    ChatRequest {
        model: model.model.clone(),
        messages,
        temperature: Some(translator_temperature(feedback)),
        reasoning: model.reasoning_param(),
        // Proportional output cap so hidden-thinking models can't burn 10k+
        // tokens on a short paragraph; explicit overrides only raise it.
        // Retries scale the budget: a length cutoff proved the estimate too
        // small for this model's thinking + answer. M8: the heuristic stays
        // the ceiling, tightened only by real context headroom after the
        // measured prompt (which already holds the M4 snapshot overhead).
        max_tokens: Some(adaptive_max_tokens(
            &model.model,
            estimate_tokens(raw_chunk).saturating_mul(attempt.max(2) as usize),
            None,
            prompt_estimate,
            None,
        )),
        ..ChatRequest::default()
    }
}

/// Measured prompt size (system + user + retry reminder): the M4 snapshot
/// overhead (style/bible/reference ctx) and the continuity tail are in here,
/// so the M8 context cap accounts for them instead of guessing.
fn prompt_estimate_tokens(messages: &[Message]) -> usize {
    messages
        .iter()
        .filter_map(|m| m.content.as_deref())
        .map(estimate_tokens)
        .sum()
}

fn translator_temperature(feedback: Option<&str>) -> f32 {
    if feedback.is_some_and(|fb| !fb.trim().is_empty()) {
        0.15
    } else {
        0.3
    }
}

fn format_retry_feedback_reminder(target: TargetLanguage, attempt: u32) -> String {
    match target {
        TargetLanguage::Thai => format!(
            "<<RETRY_CONFIRMATION: RETRY {attempt}>>\n\
             ก่อนตอบ JSON ให้ตรวจ translated_text กับ REVIEWER_FEEDBACK ในข้อความก่อนหน้าอีกครั้ง: \
             ทุกข้อที่ถูกตีกลับต้องถูกแก้จริง ห้ามปล่อยความผิดเดิมค้าง และห้ามเขียนคำอธิบายการแก้\n\
             <<END_RETRY_CONFIRMATION>>"
        ),
        _ => format!(
            "<<RETRY_CONFIRMATION: RETRY {attempt}>>\nBefore returning JSON, verify that translated_text actually fixes every item in REVIEWER_FEEDBACK. Leave no rejected error in place and add no explanation of your edits.\n<<END_RETRY_CONFIRMATION>>"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::AgentModel;

    #[test]
    fn salvage_accepts_translation_without_thought_process() {
        // Live shape (beam-contributor after a be-concise retry): valid
        // translation, analysis block omitted.
        let raw = "{\n  \"translated_text\": \"# Kapitel 243\\n\\nKlein saß auf einer Bank.\",\n  \"pov\": \"\"\n}";
        let (out, truncated) = salvage_translator_out(raw).expect("salvage must accept it");
        assert!(out.translated_text.starts_with("# Kapitel 243"));
        assert!(!truncated, "complete JSON must not flag truncation");
    }

    #[test]
    fn salvage_rejects_unusable_payloads() {
        assert!(salvage_translator_out("not json").is_none());
        assert!(salvage_translator_out("{\"translated_text\": \"  \"}").is_none());
        assert!(salvage_translator_out("{\"thought_process\": {}}").is_none());
    }

    #[test]
    fn salvage_flags_truncated_translated_text() {
        // Length cutoff mid-string: the decoded prefix survives, but the
        // draft must be flagged so the caller retries it as
        // length_truncation instead of committing the prefix.
        let raw = "{\"translated_text\": \"# Kapitel 243\\n\\nKlein saß auf einer Bank und aß Kuchen, der nach\"";
        let (out, truncated) = salvage_translator_out(raw).expect("truncated text must salvage");
        assert!(out.translated_text.contains("Kuchen"));
        assert!(truncated, "length-cut payload must flag truncation");
    }

    #[test]
    fn retry_feedback_is_in_primary_payload_and_reminder_is_last() {
        let req = translator_request(
            &AgentModel::openrouter("test/model"),
            "",
            &[],
            None,
            &SourceWindow::empty(),
            "俺は笑った。",
            Some("POV pronoun wrong"),
            3,
        );

        assert_eq!(req.messages.len(), 3);
        let payload = req.messages[1].content.as_deref().expect("user payload");
        assert!(payload.contains("<<SOURCE_JP>>"));
        assert!(payload.contains("<<REVIEWER_FEEDBACK: RETRY 3"));
        assert!(payload.contains("POV pronoun wrong"));
        assert!(
            payload
                .find("<<REVIEWER_FEEDBACK")
                .expect("feedback marker")
                < payload.find("<<SOURCE_JP>>").expect("source marker")
        );

        let reminder = req.messages[2].content.as_deref().expect("retry reminder");
        assert!(reminder.contains("RETRY_CONFIRMATION"));
        assert!(reminder.contains("RETRY 3"));
        assert!(!reminder.contains("POV pronoun wrong"));
        assert_eq!(req.temperature, Some(0.15));
    }

    #[test]
    fn translator_request_sets_proportional_max_tokens() {
        let raw = "彼女は笑った。".repeat(50);
        let req = translator_request(
            &AgentModel::openrouter("test/model"),
            "",
            &[],
            None,
            &SourceWindow::empty(),
            &raw,
            None,
            1,
        );
        let expected = crate::llm::client::translator_max_tokens(estimate_tokens(&raw), None);
        assert_eq!(req.max_tokens, Some(expected));
        assert!((4096..=16384).contains(&expected));
    }

    #[test]
    fn first_attempt_has_no_retry_feedback_message() {
        let req = translator_request(
            &AgentModel::openrouter("test/model"),
            "",
            &[],
            None,
            &SourceWindow::empty(),
            "彼女は笑った。",
            None,
            1,
        );

        assert_eq!(req.messages.len(), 2);
        assert_eq!(req.temperature, Some(0.3));
    }

    #[test]
    fn first_attempt_starts_at_the_escalated_output_budget() {
        // A1: attempt 1 already sizes like the old attempt 2 (×2). The
        // 4096 floor used to kill first attempts on floor-sized chunks
        // (measured ≥7 chunks dying at exactly 4096); the ceiling clamp
        // in `adaptive_max_tokens` is unchanged.
        let raw = "これはテストの文です。".repeat(90);
        let req_for = |attempt: u32| {
            translator_request_for_language(
                &AgentModel::openrouter("test/model"),
                TargetLanguage::German,
                SourceLanguage::Japanese,
                DomainProfile::Literary,
                "",
                "",
                "",
                &[],
                None,
                &SourceWindow::empty(),
                &raw,
                None,
                attempt,
            )
            .max_tokens
        };
        let (a1, a2, a3) = (req_for(1), req_for(2), req_for(3));
        assert_eq!(a1, a2, "attempt 1 must equal the old attempt-2 budget");
        assert!(
            a1.is_some_and(|v| v > 4096),
            "budget must clear the 4096 floor, got {a1:?}"
        );
        assert!(
            a3.is_some_and(|v| Some(v) > a2),
            "attempt 3 still escalates: {a2:?} -> {a3:?}"
        );
    }

    #[test]
    fn english_request_uses_english_system_and_retry_reminder() {
        let req = translator_request_for_language(
            &AgentModel::openrouter("test/model"),
            TargetLanguage::English,
            SourceLanguage::Japanese,
            DomainProfile::Literary,
            "",
            "",
            "",
            &[],
            None,
            &SourceWindow::empty(),
            "彼女は笑った。",
            Some("Use idiomatic dialogue."),
            2,
        );
        let system = req.messages[0].content.as_deref().unwrap();
        let payload = req.messages[1].content.as_deref().unwrap();
        let reminder = req.messages[2].content.as_deref().unwrap();

        assert!(system.contains("publication-ready English"));
        assert!(payload.contains("final English Markdown"));
        assert!(reminder.contains("fixes every item"));
        assert!(!reminder.contains("ก่อนตอบ"));
    }

    #[test]
    fn volume_bible_text_lands_in_the_system_prompt() {
        let req = translator_request_for_language(
            &AgentModel::openrouter("test/model"),
            TargetLanguage::German,
            SourceLanguage::Japanese,
            DomainProfile::Literary,
            "STYLE-MARKER",
            "BIBLE-MARKER",
            "",
            &[],
            None,
            &SourceWindow::empty(),
            "彼女は笑った。",
            None,
            1,
        );
        let system = req.messages[0].content.as_deref().unwrap();
        assert!(system.contains("<<STYLE>>"));
        assert!(system.contains("STYLE-MARKER"));
        assert!(system.contains("<<VOLUME_BIBLE>>"));
        assert!(system.contains("BIBLE-MARKER"));
        assert!(system.find("BIBLE-MARKER") > system.find("STYLE-MARKER"));
    }

    fn canonical_input() -> TranslatorInput {
        TranslatorInput {
            model: AgentModel::openrouter("test/model"),
            target_language: TargetLanguage::Thai,
            source_language: SourceLanguage::Auto,
            source_code: LanguageCode::UND,
            domain_profile: DomainProfile::Literary,
            style_md: std::sync::Arc::from(""),
            bible_md: std::sync::Arc::from(""),
            reference_ctx: "reference".into(),
            previous_translation: vec!["continuity".into()],
            current_pov: Some("POV".into()),
            prev_source_tail: std::sync::Arc::from(""),
            next_source_head: std::sync::Arc::from(""),
            raw_chunk: "source".into(),
            feedback: None,
            attempt: 1,
        }
    }

    #[test]
    fn canonical_input_compares_every_translator_request_value() {
        let base = canonical_input();
        assert_eq!(base, canonical_input());

        let variants = [
            TranslatorInput {
                model: AgentModel::openrouter("other/model"),
                ..base.clone()
            },
            TranslatorInput {
                target_language: TargetLanguage::English,
                ..base.clone()
            },
            TranslatorInput {
                domain_profile: DomainProfile::Generic,
                ..base.clone()
            },
            TranslatorInput {
                reference_ctx: "changed reference".into(),
                ..base.clone()
            },
            TranslatorInput {
                previous_translation: vec!["changed continuity".into()],
                ..base.clone()
            },
            TranslatorInput {
                current_pov: Some("changed POV".into()),
                ..base.clone()
            },
            TranslatorInput {
                prev_source_tail: "前の文。".into(),
                ..base.clone()
            },
            TranslatorInput {
                next_source_head: "次の文。".into(),
                ..base.clone()
            },
            TranslatorInput {
                raw_chunk: "changed source".into(),
                ..base.clone()
            },
            TranslatorInput {
                feedback: Some("review feedback".into()),
                ..base.clone()
            },
            TranslatorInput {
                attempt: 2,
                ..base.clone()
            },
            TranslatorInput {
                source_language: SourceLanguage::Japanese,
                ..base.clone()
            },
            TranslatorInput {
                source_code: LanguageCode::JA,
                ..base.clone()
            },
            TranslatorInput {
                bible_md: "bible".into(),
                ..base.clone()
            },
        ];

        for variant in variants {
            assert_ne!(base, variant);
        }
    }

    #[test]
    fn provider_pressure_classifier_covers_rate_limits_and_transient_servers() {
        let rate_limited = TranslatorStreamError {
            source: LlmError::RateLimited {
                retry_after: 1,
                message: "busy".into(),
                limit_source: None,
                reset_after_secs: None,
            },
            partial_translated_text: String::new(),
            length_truncated: false,
        };
        assert!(rate_limited.is_provider_pressure());

        let unavailable = TranslatorStreamError {
            source: LlmError::Api {
                status: 503,
                message: "unavailable".into(),
            },
            partial_translated_text: String::new(),
            length_truncated: false,
        };
        assert!(unavailable.is_provider_pressure());

        let bad_request = TranslatorStreamError {
            source: LlmError::Api {
                status: 400,
                message: "bad request".into(),
            },
            partial_translated_text: String::new(),
            length_truncated: false,
        };
        assert!(!bad_request.is_provider_pressure());
    }

    #[tokio::test]
    async fn tm_hit_skips_call_and_feedback_bypasses_cache() {
        use crate::llm::mock::MockClient;
        use crate::llm::translation_memory::TranslationMemory;
        use std::sync::{Arc, Mutex};

        let dir = std::env::temp_dir().join(format!(
            "shoya-tm-translator-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let tm = TranslationMemory::open(dir.join("translation-memory.json"));
        let client = MockClient::new("cached translation");
        let input = canonical_input();

        async fn run_cached(
            client: &MockClient,
            tm: &TranslationMemory,
            input: &TranslatorInput,
        ) -> (
            std::result::Result<(TranslatorOut, Usage, bool), TranslatorStreamError>,
            Arc<Mutex<Vec<String>>>,
        ) {
            let seen: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
            let seen2 = Arc::clone(&seen);
            let res = translate_chunk_streaming_cached(
                client,
                input,
                Some(tm),
                move |delta| {
                    seen2
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(delta.into())
                },
                |_| {},
                |_, _| {},
                None,
            )
            .await;
            (res, seen)
        }

        // Miss fills the cache and calls the client once.
        let (first, _) = run_cached(&client, &tm, &input).await;
        let (out, _, _) = first.expect("first call must succeed");
        assert_eq!(out.translated_text, "cached translation");
        assert_eq!(client.chat_calls(), 1);

        // Identical input hits: no second client call, draft replayed via delta.
        let (second, seen) = run_cached(&client, &tm, &input).await;
        let (out, _, streamed) = second.expect("cached call must succeed");
        assert_eq!(out.translated_text, "cached translation");
        assert!(streamed);
        assert_eq!(
            seen.lock().unwrap_or_else(|e| e.into_inner()).as_slice(),
            ["cached translation"]
        );
        assert_eq!(client.chat_calls(), 1, "TM hit must skip the LLM call");

        // A glossary rename changes the reference context → new version → miss.
        let renamed = TranslatorInput {
            reference_ctx: "reference with renamed term".into(),
            ..input.clone()
        };
        let (third, _) = run_cached(&client, &tm, &renamed).await;
        third.expect("renamed call must succeed");
        assert_eq!(client.chat_calls(), 2, "rename must invalidate the entry");

        // Feedback retries bypass the cache: they call and never fill.
        let feedback = TranslatorInput {
            feedback: Some("reviewer objection".into()),
            ..input.clone()
        };
        let misses_before = tm.stats().misses;
        let (fourth, _) = run_cached(&client, &tm, &feedback).await;
        fourth.expect("feedback call must succeed");
        assert_eq!(client.chat_calls(), 3, "feedback must reach the client");
        assert_eq!(tm.stats().misses, misses_before);
        assert_eq!(tm.stats().hits, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Client that captures request text and returns a fresh draft —
    /// used to prove fuzzy suggestions are reference-only (the call
    /// still happens and its fresh result wins).
    struct CapturingClient {
        calls: std::sync::atomic::AtomicUsize,
        requests: std::sync::Mutex<Vec<String>>,
    }

    #[async_trait::async_trait]
    impl LlmClient for CapturingClient {
        async fn chat(
            &self,
            req: &ChatRequest,
        ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
            self.calls
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.requests
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(
                    req.messages
                        .iter()
                        .filter_map(|m| m.content.clone())
                        .collect::<Vec<_>>()
                        .join("\n"),
                );
            Ok(crate::llm::ChatResponse {
                id: Some("capturing-mock".to_string()),
                model: Some("shoya/mock".to_string()),
                choices: vec![crate::llm::Choice {
                    index: 0,
                    message: crate::llm::ResponseMessage {
                        role: Some("assistant".to_string()),
                        content: Some(
                            "{\"thought_process\": {\"scene_analysis\": \"x\", \"glossary_check\": \"y\"}, \"translated_text\": \"frische Übersetzung\"}"
                                .to_string(),
                        ),
                        tool_calls: None,
                    },
                    finish_reason: Some("stop".to_string()),
                }],
                usage: Some(Usage::default()),
                service_tier: None,
            })
        }
    }

    #[tokio::test]
    async fn fuzzy_suggestion_is_reference_only_and_feedback_bypasses_it() {
        use crate::llm::translation_memory::TranslationMemory;

        const BASE: &str =
            "Der alte Mann öffnete langsam die Tür des verlassenen Hauses und trat ein.";
        const TYPO: &str =
            "Der alte Mann öffnete langsam die Tür des verlassenen Hauses und trat ein!";

        let dir = std::env::temp_dir().join(format!(
            "shoya-tm-fuzzy-translator-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let tm = TranslationMemory::open(dir.join("translation-memory.json"));
        tm.set_fuzzy_enabled(true);
        let client = CapturingClient {
            calls: std::sync::atomic::AtomicUsize::new(0),
            requests: std::sync::Mutex::new(Vec::new()),
        };
        let input = TranslatorInput {
            raw_chunk: TYPO.into(),
            ..canonical_input()
        };
        let (ctx, prompt) = tm_versions_for_input(&input);
        let stored_key = crate::llm::translation_memory::tm_key(
            BASE,
            input.source_language,
            input.target_language,
            &input.model,
            &ctx,
            &prompt,
        );
        let old_payload = serde_json::to_string(&TranslatorOut {
            translated_text: "ALT-REFERENZ".into(),
            ..Default::default()
        })
        .expect("old payload serializes");
        tm.store_with_source(
            stored_key,
            old_payload,
            BASE,
            &ctx,
            &crate::llm::translation_memory::fuzzy_binding(
                input.source_language,
                input.target_language,
                &input.model,
                &prompt,
            ),
        );

        let (out, _, _) = translate_chunk_streaming_cached(
            &client,
            &input,
            Some(&tm),
            |_| {},
            |_| {},
            |_, _| {},
            None,
        )
        .await
        .expect("fuzzy-suggested call must still succeed via the client");
        assert_eq!(
            out.translated_text, "frische Übersetzung",
            "the fresh draft wins — a suggestion must never replay the stored one"
        );
        assert_eq!(
            client.calls.load(std::sync::atomic::Ordering::Relaxed),
            1,
            "suggestion must not skip the LLM call"
        );
        assert_eq!(tm.stats().hits, 0, "exact path must stay cold");
        assert!(tm.stats().fuzzy_candidates >= 1);
        {
            let requests = client.requests.lock().unwrap_or_else(|e| e.into_inner());
            assert!(
                requests[0].contains("<<TM_FUZZY_SUGGESTIONS>>"),
                "candidate must ride in the user-side reference context"
            );
            assert!(requests[0].contains("ALT-REFERENZ"));
            assert!(requests[0].contains("verlassenen Hauses"));
            // canonical_input targets Thai: framing must be the neutral
            // English one, not hardcoded German.
            assert!(requests[0].contains("Previous translations of similar source texts"));
            assert!(!requests[0].contains("Frühere Übersetzungen"));
        }

        // Feedback retries bypass the cache entirely — including fuzzy
        // injection — even though the typo is now stored exactly.
        let feedback = TranslatorInput {
            feedback: Some("reviewer objection".into()),
            ..input.clone()
        };
        translate_chunk_streaming_cached(
            &client,
            &feedback,
            Some(&tm),
            |_| {},
            |_| {},
            |_, _| {},
            None,
        )
        .await
        .expect("feedback call must succeed");
        assert_eq!(client.calls.load(std::sync::atomic::Ordering::Relaxed), 2);
        let requests = client.requests.lock().unwrap_or_else(|e| e.into_inner());
        assert!(
            !requests[1].contains("TM_FUZZY_SUGGESTIONS"),
            "feedback retries must not receive fuzzy references"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Stub client whose `translation_result` payload is cut mid-string
    /// (length truncation): valid JSON prefix, unterminated string.
    struct TruncatedClient {
        calls: std::sync::atomic::AtomicUsize,
    }

    #[async_trait::async_trait]
    impl LlmClient for TruncatedClient {
        async fn chat(
            &self,
            _req: &ChatRequest,
        ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
            self.calls
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Ok(crate::llm::ChatResponse {
                id: Some("truncated-mock".to_string()),
                model: Some("shoya/mock".to_string()),
                choices: vec![crate::llm::Choice {
                    index: 0,
                    message: crate::llm::ResponseMessage {
                        role: Some("assistant".to_string()),
                        content: Some(
                            "{\"thought_process\": {\"scene_analysis\": \"x\", \"glossary_check\": \"y\"}, \"translated_text\": \"# Kapitel 243\\n\\nKlein saß auf einer Bank und aß Kuchen, der nach"
                                .to_string(),
                        ),
                        tool_calls: None,
                    },
                    finish_reason: Some("length".to_string()),
                }],
                usage: Some(Usage::default()),
                service_tier: None,
            })
        }
    }

    #[tokio::test]
    async fn truncated_json_goes_to_length_retry_and_never_stores_tm() {
        use crate::llm::translation_memory::TranslationMemory;

        let dir = std::env::temp_dir().join(format!(
            "shoya-tm-truncated-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let tm = TranslationMemory::open(dir.join("translation-memory.json"));
        let client = TruncatedClient {
            calls: std::sync::atomic::AtomicUsize::new(0),
        };
        let input = canonical_input();

        for run in 1..=2 {
            let res = translate_chunk_streaming_cached(
                &client,
                &input,
                Some(&tm),
                |_| {},
                |_| {},
                |_, _| {},
                None,
            )
            .await;
            let err = res.expect_err("truncated draft must not be committed as Ok");
            assert!(
                err.is_length_truncation(),
                "run {run}: truncated draft must classify as length_truncation so the pipeline retries tightened"
            );
            assert!(
                err.partial_translated_text().contains("Kuchen"),
                "run {run}: salvaged prefix must ride along as partial text, got {:?}",
                err.partial_translated_text()
            );
            assert_eq!(
                tm.stats().entries,
                0,
                "run {run}: truncated draft must never enter the translation memory"
            );
            assert_eq!(
                client.calls.load(std::sync::atomic::Ordering::Relaxed),
                run,
                "run {run}: no TM hit may replay a truncated draft"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
