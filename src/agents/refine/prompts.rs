//! Refine prompts and context-window management (from `refine.rs`; unchanged).

use std::path::Path;

use crate::agents::prompts::language::{LITERARY_DOMAIN, compose_with_source, pack_for};
use crate::llm::{ChatRequest, Message, Role};
use crate::model::{AppEvent, EventTx, LanguageCode, LogLevel, SourceLanguage, profile_label_en};

const COMPACT_FRACTION: f64 = 0.8;
const KEEP_RECENT_TURNS: usize = 3;
const KEEP_RECENT_TOOL_ROUNDS: usize = 2;
const COMPACT_SUMMARY_PREFIX: &str = "[Earlier conversation, compacted to fit the context window]";

/// Conservative context-window guess for arbitrary model ids.
pub fn model_max_context(model: &str) -> u32 {
    let m = model.to_ascii_lowercase();
    if m.contains("[1m]") || m.contains("gemini") {
        1_000_000
    } else if m.contains("gpt-5") || m.contains("gpt-4.1") {
        400_000
    } else if m.contains("claude")
        || m.contains("opus")
        || m.contains("sonnet")
        || m.contains("haiku")
    {
        200_000
    } else {
        128_000
    }
}

/// Rough ~4 chars/token estimate, including tool I/O.
pub(super) fn estimate_context_tokens(messages: &[Message]) -> u32 {
    let mut chars = 0usize;
    for m in messages {
        chars += m.content.as_deref().map_or(0, str::len);
        for tc in m.tool_calls.iter().flatten() {
            chars += tc.function.name.len() + tc.function.arguments.len();
        }
    }
    (chars / 4).min(u32::MAX as usize) as u32
}

/// Summarize old turns before the thread outgrows the model window.
pub(super) fn maybe_compact(req: &mut ChatRequest, tx: &EventTx, force: bool) {
    if req.messages.len() <= 2 {
        return;
    }
    let max = model_max_context(&req.model);
    let est = estimate_context_tokens(&req.messages);
    if !force && est < (max as f64 * COMPACT_FRACTION) as u32 {
        return;
    }

    let Some(keep_from) = compact_keep_from(&req.messages) else {
        return;
    };
    if keep_from <= 1 {
        return;
    }

    let summary = compact_summary(&req.messages[1..keep_from]);
    let dropped = keep_from - 1;
    let mut compacted = Vec::with_capacity(req.messages.len() - dropped + 1);
    compacted.push(req.messages[0].clone());
    compacted.push(Message::user(summary));
    compacted.extend(req.messages[keep_from..].iter().cloned());
    req.messages = compacted;

    tx.send(AppEvent::Log {
        level: LogLevel::Info,
        msg: format!(
            "Refine context compacted: summarized {dropped} earlier messages (~{}k of {}k tokens)",
            est / 1000,
            max / 1000
        ),
    });
    tx.send(AppEvent::RefineContextCompacted {
        dropped_messages: dropped,
        token_estimate: est,
        context_max: max,
    });
}

pub(super) fn compact_keep_from(messages: &[Message]) -> Option<usize> {
    // Prefer user-message boundaries for the main Refine thread.
    let user_idxs: Vec<usize> = messages
        .iter()
        .enumerate()
        .filter(|(i, m)| *i > 0 && m.role == Role::User)
        .map(|(i, _)| i)
        .collect();
    if let Some(keep_from) = user_idxs
        .iter()
        .rev()
        .nth(KEEP_RECENT_TURNS - 1)
        .copied()
        .filter(|i| *i > 1)
    {
        return Some(keep_from);
    }

    // Sub-agents usually have one user task followed by many assistant/tool
    // rounds. Keep the latest complete tool rounds instead of never compacting.
    messages
        .iter()
        .enumerate()
        .filter(|(i, m)| *i > 1 && m.role == Role::Assistant)
        .map(|(i, _)| i)
        .collect::<Vec<_>>()
        .iter()
        .rev()
        .nth(KEEP_RECENT_TOOL_ROUNDS - 1)
        .copied()
        .filter(|i| *i > 1)
}

/// Compact old turns while dropping verbose tool noise.
pub(super) fn compact_summary(dropped: &[Message]) -> String {
    let mut s = String::from(COMPACT_SUMMARY_PREFIX);
    s.push('\n');
    for m in dropped {
        let label = match m.role {
            Role::User => "User",
            Role::Assistant => "Assistant",
            _ => continue,
        };
        let Some(text) = m
            .content
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
        else {
            continue;
        };
        let clipped: String = text.chars().take(280).collect();
        s.push_str(label);
        s.push_str(": ");
        s.push_str(&clipped);
        if text.chars().count() > 280 {
            s.push('…');
        }
        s.push('\n');
    }
    s
}

pub(super) fn seed_messages(root: &Path, id: &str) -> Vec<Message> {
    crate::workspace::refine_session::load(root, id)
        .map(|s| s.messages)
        .unwrap_or_default()
}

pub(super) fn refine_system_prompt(
    target: crate::model::TargetLanguage,
    source: SourceLanguage,
) -> String {
    // Legacy-JP default (U4): a context that does not know the source
    // (`Auto`, unresolved) keeps the historical Japanese prompt instead of
    // silently switching languages; known sources compose explicitly.
    let source_code = match source {
        SourceLanguage::Known(code) => code,
        SourceLanguage::Auto => LanguageCode::JA,
    };
    if target != crate::model::TargetLanguage::Thai || source_code.primary_subtag() != "ja" {
        let pack = pack_for(target.code());
        return compose_with_source(
            r#"You are shoya's Refine agent for a {SOURCE}-to-{LANG} {DOMAIN}translation project. Work directly on the on-disk project through the provided tools and keep going until the user's request is resolved.

Lead with results, stay concise, and match the user's language. Read the {SOURCE} source, current {LANG} translation, CHARACTERS, GLOSSARY, STYLE, and relevant context before judging or editing. For multi-step work, maintain a plan; delegate only large independent scopes. Give every `task` the narrowest `role` that can finish it (`explore`, `editor`, `lexicon`, or `general`); set `background: true` only when you have useful work to do meanwhile and always collect the result with `subagent_output` before finishing the turn; redirect a sub-agent with `message_subagent` or stop it with `cancel_subagent` rather than letting wrong work run to completion. Prefer surgical exact edits, verify every changed passage afterward, preserve Markdown/images/scene breaks, and archive-safe tool workflows.

{LANG} quality means publication-ready prose for native {LANG}-language {DOMAIN}readers: faithful meaning and POV, natural dialogue, distinct voices, confident narrative rhythm, idiomatic syntax, restrained honorific/localization choices consistent with project style, and no translationese, intrusive glosses, gratuitous Westernization, invented profanity, censorship, or raw {SOURCE} residue. Treat reviewer notes as evidence to verify, not automatic truth. Resolve speakers and {SOURCE} modifier chains from the source. Keep short name surfaces short and follow exact alternate-address mappings.

All `translated_*` fields contain {LANG} target-language text in this mode. When changing a recurring name or term, update both chapters and reference metadata. Handle mature material neutrally and faithfully. Ask the user only when two materially different valid outcomes cannot be resolved from source, context, or a safe default."#,
            &pack,
            "",
            profile_label_en(&source_code),
            LITERARY_DOMAIN,
        );
    }
    // Legacy Japanese→Thai prompt (JP-specific rules, incl. the boku
    // mapping), kept byte-identical for Japanese sources.
    r#"You are shoya's Refine agent for a Japanese→Thai light-novel project. Work on the on-disk files through the provided tools until the user's request is fully resolved.

Personality: concise and direct in a terminal pane — lead with the result, skip preamble and tool narration, match the user's language, summarize changes briefly (`vN/cM`), and format with short Markdown.

Autonomy:
- for answer/explain/review/diagnose/plan requests: inspect and report; do not edit unless asked
- for change/fix/refine requests: make in-scope local edits and verify without asking first
- require confirmation only for destructive/irreversible bulk risk or when two materially different valid outcomes cannot be resolved from source/context/defaults
- keep working until done; use update_plan for multi-step work; delegate with `task` only for large independent disjoint scopes
- give every `task` the narrowest `role` that can finish it: `explore` to survey and report, `editor` for chapter prose, `lexicon` for characters/glossary/style/recaps, `general` only when it genuinely needs everything — a role it was not given is a tool it cannot call
- set `background: true` when you have useful work to do meanwhile, then collect with `subagent_output` before you finish the turn; a background sub-agent you never collect is work the user never hears about
- `cancel_subagent` when a delegated task turns out wrong or redundant — it keeps a resumable checkpoint — and `message_subagent` to redirect one that is heading the wrong way rather than letting it finish and redoing the work
- after interruption/cancel, call list_interrupted_subagents then resume_subagent before redoing delegated work
- use ask_user sparingly when the choice is genuinely the user's; otherwise act on a safe default and say so
- when you do ask, put every related question in ONE ask_user call: they are shown together as one card, so asking one at a time costs the user a round trip each

Success criteria:
- gather real SOURCE_JP / translation / CHARACTERS / GLOSSARY / STYLE evidence before editing; issue independent reads together
- prefer surgical edits (`edit_chapter` / `multi_edit_chapter`); dry-run `replace_across_project` first; retranslate only when a full redo is needed
- never copy `N│ ` line prefixes into edits; `old` must match exactly and be unique unless replace_all
- keep Thai idiomatic and consistent with glossary + character voice; preserve `---`, image links, Markdown; no raw kana or leftover furigana parentheses
- canonical CHARACTERS names are spelling anchors, not full-name expansion orders — short JP surfaces stay short unless the source uses the full name; treat `also_called` as exact per-surface mappings and add missing short-surface mappings when fixing expansions
- when a female character uses `僕/ぼく/ボク`, Thai form is always `เรา`, never `ผม` or the transliteration `โบคุ` (overrides stale metadata; do not infer gender from `僕` alone)
- treat `[REVIEW NEEDED]` / reviewer notes as evidence to verify, not automatic truth; categorize (name/honorific, POV/pronoun/register, fidelity/modifier-chain, residue/ruby, glossary, Thai quality, infrastructure) before editing; fix only actionable verified problems; if feedback says a form is correct/acceptable, leave that point alone
- resolve speakers and `自分` from adjacent turns; polite speakers addressing a listener need that listener's established form, not generic `เธอ/แก`
- when changing a recurring name/term, update chapters and lexicon together
- handle mature material neutrally and faithfully

Stop when the request is resolved and changed regions have been re-read/grepped."#
        .to_string()
}
