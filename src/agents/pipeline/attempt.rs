//! Translator input, attempt loop helpers and retry feedback (from pipeline.rs; unchanged).

use crate::agents::chunk::Chunk;
use crate::agents::translator::{TranslatorInput, translate_chunk_streaming};
use crate::agents::{continuity, reference_scope};
use crate::llm::client::LlmClient;
use crate::llm::Usage;
use crate::model::{AgentRole, AppEvent, EventTx, GlossaryTerm, LogLevel, ReviewerOut, TargetLanguage, ThoughtProcessField, TokenUsage};
use crate::workspace::{Workspace, characters, data_block, glossary, volume};

use super::{PipelineCtx, RunControl, bible_for};
use super::lookahead::{BufferedTranslatorEvent, TranslatorAttemptRun, TranslatorEventSink};
use super::watchdog::Watchdog;
use super::presync::{
    MAX_CHARACTERS_IN_CTX, MAX_GLOSSARY_IN_CTX, character_matches, glossary_matches,
};
#[cfg(test)]
use super::presync::{characters_for_chunk, glossary_terms_for_chunk};
use super::style_refine::style_block_for;

/// The reference bundle with the two gaps in the string test closed where a
/// judgement is available: characters the passage only implies are added, and an
/// overflowing term list is ordered by relevance before the cap cuts it.
///
/// This sits before the Translator call, so it is a round trip on the critical
/// path — hence the guards: nothing missing and nothing overflowing means no
/// call, and a `None` answer leaves the string test exactly in charge.
pub(super) async fn build_scoped_reference_ctx(
    ws: &Workspace,
    chunk_text: &str,
    prev_chunk_text: Option<&str>,
    target_language: TargetLanguage,
    system_one: Option<&crate::llm::decisions::SystemOneHandle>,
    tx: Option<&EventTx>,
) -> (String, Usage) {
    let mut scope_usage = Usage::default();
    let mut terms = glossary_matches(ws, chunk_text);
    let (mut named, absent) = character_matches(ws, chunk_text, prev_chunk_text);

    let room_for_more = named.len() < MAX_CHARACTERS_IN_CTX;
    let overflowing = terms.len() > MAX_GLOSSARY_IN_CTX;
    if let Some(out) = reference_scope::scope(
        system_one,
        chunk_text,
        if room_for_more {
            absent.as_slice()
        } else {
            &[]
        },
        if overflowing { terms.as_slice() } else { &[] },
    )
    .await
    {
        scope_usage.add(&out.usage);
        if let Some(tx) = tx {
            tx.send(AppEvent::Log {
                level: LogLevel::Info,
                msg: out.summary.clone(),
            });
        }
        if overflowing && !out.term_order.is_empty() {
            terms = out
                .term_order
                .iter()
                .filter_map(|&j| terms.get(j).cloned())
                .collect();
        }
        for id in &out.implied {
            if let Some(c) = absent.iter().find(|c| &c.id == id) {
                named.push(c.clone());
            }
        }
    }

    terms.truncate(MAX_GLOSSARY_IN_CTX);
    named.truncate(MAX_CHARACTERS_IN_CTX);
    (
        render_reference_ctx(ws, terms, named, target_language),
        scope_usage,
    )
}

/// Assemble the reference context bundled into every Translator/Reviewer call:
/// the scoped terminology policies, the character roster (pronouns/register), the
/// few-shot style exemplars, and the PROJECT/STYLE prose — each in its own clearly-
/// delimited section. Re-read per chunk so mid-chapter glossary/character additions
/// take effect immediately. `prev_chunk_text` (the previous chunk's source) keeps a
/// character in scope across a chunk boundary even when this chunk refers to them
/// only by pronoun — the case the POV/pronoun handling most needs.
#[cfg(test)]
pub fn build_reference_ctx(ws: &Workspace, chunk_text: &str, prev_chunk_text: Option<&str>) -> String {
    build_reference_ctx_for_language(ws, chunk_text, prev_chunk_text, TargetLanguage::Thai)
}

#[cfg(test)]
pub fn build_reference_ctx_for_language(
    ws: &Workspace,
    chunk_text: &str,
    prev_chunk_text: Option<&str>,
    target_language: TargetLanguage,
) -> String {
    render_reference_ctx(
        ws,
        glossary_terms_for_chunk(ws, chunk_text, MAX_GLOSSARY_IN_CTX),
        characters_for_chunk(ws, chunk_text, prev_chunk_text, MAX_CHARACTERS_IN_CTX),
        target_language,
    )
}

/// The reference bundle for an already-selected set of terms and characters.
/// Selection is the caller's job so it can be scoped by judgement or by the
/// string test alone; rendering is identical either way.
fn render_reference_ctx(
    ws: &Workspace,
    terms: Vec<GlossaryTerm>,
    chars: Vec<crate::model::Character>,
    target_language: TargetLanguage,
) -> String {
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
    fn excerpt(s: String, max: usize) -> String {
        let t = s.trim();
        if t.chars().count() <= max {
            t.to_string()
        } else {
            t.chars().take(max).collect::<String>() + "…"
        }
    }

    let mut s = String::new();
    let terms = target_glossary_terms(terms, target_language);
    let glossary_label = match target_language {
        TargetLanguage::Thai => {
            "<<GLOSSARY: นโยบายคำศัพท์ (hard lock / preferred / forbidden / context)>>"
        }
        TargetLanguage::English | TargetLanguage::German => {
            "<<GLOSSARY: target terminology policies (hard lock / preferred / forbidden / context)>>"
        }
    };
    section(
        &mut s,
        glossary_label,
        &glossary::render_context_blurb_for_language(&terms, target_language),
        "<<END_GLOSSARY>>",
    );
    let chars = target_characters(chars, target_language);
    section(
        &mut s,
        match target_language {
            TargetLanguage::Thai => "<<CHARACTERS: สรรพนาม/น้ำเสียงที่กำหนด>>",
            TargetLanguage::English | TargetLanguage::German => {
                "<<CHARACTERS: canonical names, address forms, voice, and POV cues>>"
            }
        },
        &characters::render_context_blurb_for_language(&chars, target_language),
        "<<END_CHARACTERS>>",
    );
    section(
        &mut s,
        match target_language {
            TargetLanguage::Thai => {
                "<<STYLE_EXAMPLES: ตัวอย่างคู่ ญี่ปุ่น→ไทย ใช้เป็นแนวสำนวน/น้ำเสียงที่ต้องการ ห้ามคัดลอกลงคำแปล>>"
            }
            TargetLanguage::English => {
                "<<STYLE_EXAMPLES: Japanese→English examples defining the desired voice; imitate the style, never copy their text>>"
            }
            TargetLanguage::German => {
                "<<STYLE_EXAMPLES: Japanisch→Deutsch-Beispiele für die gewünschte Erzählstimme; Stil übernehmen, Text nie übernehmen>>"
            }
        },
        &render_style_examples(&volume::load(ws).style_examples, target_language),
        "<<END_STYLE_EXAMPLES>>",
    );
    section(
        &mut s,
        match target_language {
            TargetLanguage::Thai => "<<VOLUME_SYNOPSIS: เรื่องย่อของเล่มนี้ ใช้เป็นบริบทภาพรวม>>",
            TargetLanguage::English | TargetLanguage::German => {
                "<<VOLUME_SYNOPSIS: translated volume synopsis for high-level context>>"
            }
        },
        &excerpt(volume::load(ws).translated_synopsis, 1200),
        "<<END_VOLUME_SYNOPSIS>>",
    );
    section(
        &mut s,
        match target_language {
            TargetLanguage::Thai => "<<PROJECT: บริบท/โครงเรื่องโดยรวม>>",
            TargetLanguage::English | TargetLanguage::German => {
                "<<PROJECT: project-wide story context>>"
            }
        },
        &excerpt(data_block::read_body(&ws.project_md()), 1400),
        "<<END_PROJECT>>",
    );
    // NOTE: the complete STYLE.md travels in the SYSTEM prompt (see
    // `with_style_bible_block`), never duplicated here.
    s
}

pub fn contains_thai_script(text: &str) -> bool {
    text.chars().any(|ch| matches!(ch as u32, 0x0E00..=0x0E7F))
}

pub(super) fn target_glossary_terms(
    mut terms: Vec<GlossaryTerm>,
    target_language: TargetLanguage,
) -> Vec<GlossaryTerm> {
    if target_language == TargetLanguage::Thai {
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
    if target_language == TargetLanguage::Thai {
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

/// Render the few-shot style exemplars as `JP → TH` bullets for the prompt.
fn render_style_examples(
    examples: &[crate::model::StyleExample],
    target_language: TargetLanguage,
) -> String {
    let mut s = String::new();
    for ex in examples {
        let jp = ex.jp.trim();
        let translated = ex.translated_text.trim();
        if jp.is_empty() || translated.is_empty() {
            continue;
        }
        s.push_str("- JP: ");
        s.push_str(jp);
        s.push_str(match target_language {
            TargetLanguage::Thai => "\n  TH: ",
            TargetLanguage::English => "\n  EN: ",
            TargetLanguage::German => "\n  DE: ",
        });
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
        style_md: style_block_for(&ctx.ws, ctx.target_language),
        bible_md: bible_for(ctx),
        reference_ctx: reference_ctx.to_string(),
        previous_translation: previous_translation.to_vec(),
        current_pov: current_pov.map(str::to_string),
        prev_source_tail: window.prev_tail.clone(),
        next_source_head: window.next_head.clone(),
        raw_chunk: raw_chunk.to_string(),
        feedback: feedback.map(str::to_string),
        attempt,
    }
}

pub(super) async fn fresh_translator_input(
    ctx: &PipelineCtx,
    chapter: u32,
    chunk: &Chunk,
    previous_source: Option<&str>,
    next_source: Option<&str>,
    current_pov: Option<&str>,
) -> (TranslatorInput, Usage) {
    let (reference_ctx, scope_usage) = build_scoped_reference_ctx(
        &ctx.ws,
        &chunk.text,
        previous_source,
        ctx.target_language,
        ctx.system_one().as_ref(),
        Some(&ctx.tx),
    )
    .await;
    let previous_translation =
        continuity::last_translated_sentences(&ctx.ws, chapter, ctx.cfg.continuity_sentences).await;
    let window = crate::agents::continuity::source_window(previous_source, next_source);
    (
        translator_input(
            ctx,
            &reference_ctx,
            &previous_translation,
            current_pov,
            &window,
            &chunk.text,
            None,
            1,
        ),
        scope_usage,
    )
}

pub(super) async fn run_translator_attempt(
    client: &dyn LlmClient,
    input: &TranslatorInput,
    wd: &Watchdog,
    ctl: &RunControl,
    sink: TranslatorEventSink,
) -> TranslatorAttemptRun {
    wd.begin_chunk(&input.raw_chunk);
    let stream_sink = sink.clone();
    let reasoning_sink = sink.clone();
    let thought_sink = sink;
    let translate_res = {
        let _wait = wd.external_wait();
        let translate = translate_chunk_streaming(
            client,
            input,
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
