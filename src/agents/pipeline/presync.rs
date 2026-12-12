//! Pre-sync: glossary/character warm-up, proper-noun coverage, orchestrator metadata.
//! (from `pipeline.rs`; unchanged.)

use super::attempt::target_glossary_terms;
use super::style_refine::style_block_for;
use super::{Acc, PipelineCtx, bible_for, emit_usage, note_served_tier, stats_from_usage};
use crate::agents::entity_candidates;
use crate::agents::prompts::{
    build_orchestrator_metadata_msg, orchestrator_system_for_source, with_style_bible_block,
};
use crate::agents::tools::{WorkspaceTools, orchestrator_tools};
use crate::cleanse;
use crate::llm::tool_loop::run_tool_loop;
use crate::llm::{ChatRequest, Message, Tool, Usage};
use crate::model::{AppEvent, GlossaryTerm, LogLevel, TranslatorOut};
use crate::workspace::{Workspace, characters, glossary};
pub(super) const MAX_GLOSSARY_IN_CTX: usize = 80;
pub(super) const MAX_CHARACTERS_IN_CTX: usize = 40;
const MAX_PROTECTED_TERMS_FOR_ORCH: usize = 40;
pub const ORCHESTRATOR_MAX_TOOL_ROUNDS: usize = 32;
/// Pre-sync budget: at most 2 tool rounds within 45 s, then a clean abort
/// (no chapter reset) so the per-chunk turns catch up. The pre-sync is a
/// best-effort seed, never worth stalling the chapter. Round 1 batches the
/// upsert_glossary/upsert_character calls; round 2 is the optional recap
/// update; then the loop hard-breaks.
const PRESYNC_MAX_TOOL_ROUNDS: usize = 2;
pub const PRESYNC_TIMEOUT_SECS: u64 = 45;

/// Per-chunk metadata budget: same 2-round shape as the pre-sync — round 1
/// batches upsert_glossary/upsert_character calls, round 2 optionally
/// advances the volume recap via update_volume_recap, then hard break.
const CHAPTER_METADATA_MAX_TOOL_ROUNDS: usize = 2;

/// Tool rounds the pre-sync may spend. Capped well below the orchestrator
/// budget — the seed turn only files glossary/characters.
pub fn presync_tool_rounds() -> usize {
    PRESYNC_MAX_TOOL_ROUNDS.min(ORCHESTRATOR_MAX_TOOL_ROUNDS)
}

/// Tool rounds the per-chunk metadata turn may spend: round 1 batches the
/// upserts, round 2 optionally advances the recap, then hard break.
pub fn metadata_tool_rounds() -> usize {
    CHAPTER_METADATA_MAX_TOOL_ROUNDS.min(ORCHESTRATOR_MAX_TOOL_ROUNDS)
}

/// Case-insensitive term test with English inflection tolerance: the chunk
/// matches when it contains the term or the term with an `s`/`es`/`ed`/`ing`
/// ending (plus the silent-`e` drop for `ing`/`ed`). `to_lowercase` is the
/// casefold available in Rust std. Japanese terms are unaffected — kana and
/// kanji have no case and never take these endings.
pub fn term_in_chunk(chunk_text_lower: &str, term: &str) -> bool {
    let needle = term.to_lowercase();
    let needle = needle.trim();
    if needle.is_empty() {
        return false;
    }
    if chunk_text_lower.contains(needle) {
        return true;
    }
    // ASCII-only fast path: inflection suffixes only exist on Latin terms.
    if !needle.is_ascii() || needle.len() < 3 {
        return false;
    }
    // Plain `s` keeps the silent `e` (`makes`); `ed`/`ing` drop it (`making`).
    for ending in ["s", "es"] {
        let mut cand = String::with_capacity(needle.len() + 2);
        cand.push_str(needle);
        cand.push_str(ending);
        if chunk_text_lower.contains(&cand) {
            return true;
        }
    }
    if let Some(stem) = needle.strip_suffix('e') {
        for ending in ["ed", "ing"] {
            let mut cand = String::with_capacity(needle.len() + 3);
            cand.push_str(stem);
            cand.push_str(ending);
            if chunk_text_lower.contains(&cand) {
                return true;
            }
        }
    }
    false
}

/// Pure core of the per-chunk term recall over an already-loaded term list:
/// only terms the chunk actually uses, with longest-match suppression. The
/// chapter snapshot filters its in-memory copy through this, so file-backed
/// and snapshot-backed matching share one code path by construction.
pub(super) fn filter_glossary_terms(terms: &[GlossaryTerm], chunk_text: &str) -> Vec<GlossaryTerm> {
    let mut terms: Vec<GlossaryTerm> = terms.to_vec();
    // Keep only terms the chunk actually uses, so the injected glossary tracks
    // the chunk rather than the whole, ever-growing volume.
    let chunk_lower = chunk_text.to_lowercase();
    terms.retain(|t| term_in_chunk(&chunk_lower, t.jp_term.trim()));
    // Longest match wins: a longer phrase already covering a text span
    // suppresses its shorter substrings (`Miss Justice` beats `Justice`).
    entity_candidates::longest_match_filter(terms, |t| t.jp_term.trim(), &chunk_lower)
}

/// Split an already-loaded roster into those the text names and those it does
/// not. The second half is what a passage carrying someone by pronoun or title
/// looks like to a string test, and is what `reference_scope` is asked about.
pub(super) fn filter_character_roster(
    chars: &[crate::model::Character],
    chunk_text: &str,
    prev_chunk_text: Option<&str>,
) -> (Vec<crate::model::Character>, Vec<crate::model::Character>) {
    let chunk_lower = chunk_text.to_lowercase();
    let prev_lower: Option<String> = prev_chunk_text.map(str::to_lowercase);
    let mentions = |c: &crate::model::Character, lower: &str| {
        let hit = |form: &str| term_in_chunk(lower, form.trim());
        hit(&c.jp_name)
            || c.aliases.iter().any(|a| hit(a))
            || c.also_called.iter().any(|a| hit(&a.jp))
    };
    chars.iter().cloned().partition(|c| {
        mentions(c, &chunk_lower) || prev_lower.as_deref().is_some_and(|prev| mentions(c, prev))
    })
}

fn controlled_terms_for_orchestrator(ws: &Workspace, out: &TranslatorOut) -> Vec<GlossaryTerm> {
    if out.new_terms.is_empty() {
        return Vec::new();
    }

    let mut terms: Vec<GlossaryTerm> = glossary::load(ws)
        .into_iter()
        .filter(glossary::blocks_automatic_update)
        .collect();

    // Prioritize controlled terms that resemble this chunk's reported discoveries,
    // then include a bounded fallback list so the Orchestrator can still reason
    // about nearby terminology without ballooning the prompt.
    terms.sort_by_key(|t| !controlled_term_matches_discovery(t, out));
    terms.truncate(MAX_PROTECTED_TERMS_FOR_ORCH);
    terms
}

fn controlled_term_matches_discovery(term: &GlossaryTerm, out: &TranslatorOut) -> bool {
    let jp = term.jp_term.trim();
    let translated = term.translated_term.trim();
    out.new_terms.iter().any(|new| {
        let new_jp = new.jp_term.trim();
        let new_translation = new.translated_term.trim();
        (!jp.is_empty() && !new_jp.is_empty() && (jp.contains(new_jp) || new_jp.contains(jp)))
            || (!translated.is_empty()
                && !new_translation.is_empty()
                && (translated.contains(new_translation) || new_translation.contains(translated)))
    })
}

/// Run the Orchestrator metadata turn for a just-approved chunk: a single tool
/// loop that lets the Orchestrator persist new characters / terms / continuity
/// notes and advance the volume recap through the backend tools.
/// Name candidates in a raw chunk: Latin words starting uppercase (plus
/// apostrophe/genitive tails) and katakana runs. Used to skip an Orchestrator
/// metadata turn when the chunk surfaced nothing new.
pub fn proper_noun_candidates(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    // Katakana runs: the proper-noun signal in Japanese-source text. CJK
    // scripts have no case, so a shared "alphabetic" run would glue a whole
    // sentence together — scan katakana separately.
    let mut cur = String::new();
    for ch in text.chars() {
        if ('\u{30A1}'..='\u{30F6}').contains(&ch) || ch == '\u{30FC}' {
            cur.push(ch);
        } else if cur.chars().count() >= 2 {
            out.push(std::mem::take(&mut cur));
        } else {
            cur.clear();
        }
    }
    if cur.chars().count() >= 2 {
        out.push(cur);
    }
    // Capitalized Latin words (names in English/German-source text, including
    // genitives like "Klein's"). A sentence-initial capitalized word is only a
    // name candidate when it repeats in the chapter text or sits directly next
    // to a speech verb ("Klein said") — a lone sentence-initial "The"/"Klein"
    // is capitalization noise, not a name. Mid-sentence capitalized tokens
    // still count as before, and katakana runs above are untouched.
    let mut span_start: Option<usize> = None;
    let mut spans: Vec<(usize, &str)> = Vec::new();
    for (i, ch) in text.char_indices() {
        let keep = ch.is_ascii_alphanumeric() || ch == '\'' || ch == '\u{2019}' || ch == '-';
        if keep {
            if span_start.is_none() {
                span_start = Some(i);
            }
        } else if let Some(s) = span_start.take() {
            spans.push((s, &text[s..i]));
        }
    }
    if let Some(s) = span_start {
        spans.push((s, &text[s..]));
    }
    let mut freq: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for (_, token) in &spans {
        let token = token.trim_matches(|c| c == '\'' || c == '\u{2019}' || c == '-');
        *freq.entry(token).or_insert(0) += 1;
    }
    for (idx, (start, token)) in spans.iter().enumerate() {
        let token = token.trim_matches(|c| c == '\'' || c == '\u{2019}' || c == '-');
        if token.len() < 2
            || !token
                .chars()
                .next()
                .is_some_and(|first| first.is_ascii_uppercase())
        {
            continue;
        }
        if !is_sentence_initial(text, *start) {
            out.push(token.to_string());
            continue;
        }
        if is_sentence_noise(token) {
            continue;
        }
        // shortcut: a repeated or speech-verb-adjacent sentence starter is a
        // speaker name; a one-off starter is capitalization noise.
        let repeated = freq.get(token).is_some_and(|&n| n >= 2);
        let next_to_speech = (idx > 0
            && spans.get(idx - 1).is_some_and(|(_, t)| {
                is_speech_verb(t.trim_matches(|c| c == '\'' || c == '\u{2019}' || c == '-'))
            }))
            || spans.get(idx + 1).is_some_and(|(_, t)| {
                is_speech_verb(t.trim_matches(|c| c == '\'' || c == '\u{2019}' || c == '-'))
            });

        if repeated || next_to_speech {
            out.push(token.to_string());
        }
    }
    // Title-led phrases (`Miss Justice`, `Mr. Hanged Man`) are one
    // candidate; the bare trailing word must not seed the Orchestrator alone.
    out.extend(entity_candidates::title_collocations(text));
    entity_candidates::suppress_bare_title_words(text, &mut out);
    out
}

/// True when the token at `token_start` opens a sentence: start of text or
/// right after a sentence-terminal mark. Closing quotes/brackets and
/// whitespace are skipped looking back, so `." He` still counts as fresh.
fn is_sentence_initial(text: &str, token_start: usize) -> bool {
    for ch in text[..token_start].chars().rev() {
        if ch.is_whitespace()
            || matches!(
                ch,
                '"' | '\''
                    | '\u{2018}'
                    | '\u{2019}'
                    | '\u{201C}'
                    | '\u{201D}'
                    | '\u{00AB}'
                    | '\u{00BB}'
                    | '('
                    | ')'
                    | '['
                    | ']'
                    | '「'
                    | '『'
            )
        {
            continue;
        }
        return matches!(ch, '.' | '!' | '?' | '\u{2026}' | '。' | '？' | '！' | ':');
    }
    true
}

/// Closed-class English words that capitalize at a sentence start but never
/// name anyone: articles, pronouns, demonstratives and the like. Deliberately
/// excludes name-shaped words ("Will", "Mark", "Rose", ...) even where they
/// double as verbs or nouns. Compared case-insensitively after stripping an
/// English genitive tail ("He's" counts as "he").
fn is_sentence_noise(token: &str) -> bool {
    let lower = token.to_lowercase();
    let base = lower
        .strip_suffix("'s")
        .or_else(|| lower.strip_suffix("’s"))
        .unwrap_or(&lower);
    matches!(
        base,
        "a" | "an"
            | "the"
            | "i"
            | "you"
            | "he"
            | "she"
            | "it"
            | "we"
            | "they"
            | "me"
            | "him"
            | "her"
            | "us"
            | "them"
            | "my"
            | "your"
            | "his"
            | "its"
            | "our"
            | "their"
            | "mine"
            | "yours"
            | "hers"
            | "ours"
            | "theirs"
            | "this"
            | "that"
            | "these"
            | "those"
            | "who"
            | "whom"
            | "whose"
            | "which"
            | "what"
            | "and"
            | "but"
            | "or"
            | "nor"
            | "so"
            | "yet"
            | "for"
            | "if"
            | "after"
            | "before"
            | "then"
            | "than"
            | "when"
            | "where"
            | "while"
            | "because"
            | "since"
            | "until"
            | "although"
            | "though"
            | "however"
            | "therefore"
            | "thus"
            | "hence"
            | "also"
            | "just"
            | "even"
            | "still"
            | "already"
            | "now"
            | "here"
            | "there"
            | "well"
            | "yes"
            | "no"
            | "not"
            | "never"
            | "always"
            | "often"
            | "sometimes"
            | "usually"
            | "suddenly"
            | "today"
            | "tonight"
            | "yesterday"
            | "tomorrow"
            | "once"
            | "meanwhile"
            | "moreover"
            | "furthermore"
            | "instead"
            | "otherwise"
            | "indeed"
            | "perhaps"
            | "maybe"
            | "oh"
            | "ah"
            | "hey"
            | "hello"
            | "hi"
            | "please"
    )
}

/// Dialogue verbs: a sentence-initial capitalized word directly next to one
/// is a speaker name ("Klein said"), not capitalization noise.
fn is_speech_verb(token: &str) -> bool {
    matches!(
        token.to_lowercase().as_str(),
        "said"
            | "asked"
            | "replied"
            | "whispered"
            | "shouted"
            | "sagte"
            | "fragte"
            | "flüsterte"
            | "antwortete"
    )
}
/// True when every proper-noun candidate in the chunk already matches a known
/// glossary term or character (case-insensitive, inflection-tolerant), so an
/// Orchestrator turn would only restate the index.
pub fn chunk_proper_nouns_covered(ws: &Workspace, text: &str) -> bool {
    let candidates = proper_noun_candidates(text);
    if candidates.is_empty() {
        return true;
    }
    let known: Vec<String> = glossary::load(ws)
        .into_iter()
        .map(|t| t.jp_term)
        .chain(
            characters::load(ws)
                .into_iter()
                .flat_map(|c| std::iter::once(c.jp_name).chain(c.aliases)),
        )
        .map(|k| k.trim().to_lowercase())
        .filter(|k| !k.is_empty())
        .collect();
    candidates.iter().all(|cand| {
        let cand_lower = cand.to_lowercase();
        known.iter().any(|k| term_in_chunk(&cand_lower, k))
    })
}

/// Chapter pre-sync (parallel phase 1): a local proper-noun prefilter over the
/// whole chapter decides before any call is spent. All names already indexed
/// means 0 calls; otherwise exactly 1 bundled Orchestrator call seeds the
/// chapter's characters/terms, its tools running sequentially to keep file
/// writes ordered. Glossary/character files land on disk before the chunk
/// phase. Best-effort: a failed seed only logs, the per-chunk turns catch up.
/// Outcome of one chapter pre-sync. `spent` is false when the local prefilter
/// already covered every name (0 calls) or the seed was skipped/failed.
pub struct PresyncOutcome {
    pub(super) chapter: u32,
    pub(super) spent: bool,
    pub(super) usage: Usage,
}

pub(super) async fn run_chapter_presync(ctx: &PipelineCtx, acc: &mut Acc, chapter: u32, raw: &str) {
    let outcome = run_chapter_presync_inner(ctx, chapter, raw).await;
    fold_presync_outcome(ctx, acc, outcome);
}

/// Fold a finished pre-sync into the run total. Pre-sync spend is the run's
/// cost, never a chapter meter's (like the prepass): only `run` grows, so a
/// background pre-sync folds the same whether its chapter still matches.
pub(super) fn fold_presync_outcome(ctx: &PipelineCtx, acc: &mut Acc, outcome: PresyncOutcome) {
    if !outcome.spent {
        return;
    }
    acc.run.add(&stats_from_usage(&outcome.usage));
    note_served_tier(ctx, acc, &ctx.models.orchestrator, &outcome.usage);
    emit_usage(ctx, acc);
}

/// While chapter N drains its pool, warm chapter N+1 in the background
/// (prefilter + ChapterPreSync) on a cloned ctx — never N's live `&mut Acc`.
/// N+1's foreground prefilter then usually finds 0 calls, and the bundled
/// call's usage folds into `acc` when N+1 starts. Spawned once at drain start:
/// the pool join dominates the chapter's wall time, so a finer threshold
/// would save little. Returns `None` when there is no next chapter to warm.
pub(super) fn spawn_next_chapter_presync(
    ctx: &PipelineCtx,
    current: u32,
) -> Option<tokio::task::JoinHandle<PresyncOutcome>> {
    if ctx.cfg.orchestrator_mode != crate::model::OrchestratorMode::ChapterPreSync
        || ctx.ctl.is_stopped()
    {
        return None;
    }
    let vol = ctx.vol_number();
    let (_, pending) = ctx.queue.snapshot();
    let next = pending
        .into_iter()
        .find(|(v, c)| *v == vol && *c != current)
        .map(|(_, c)| c)?;
    let task_ctx = ctx.clone();
    Some(tokio::spawn(async move {
        let idle = || PresyncOutcome {
            chapter: next,
            spent: false,
            usage: Usage::default(),
        };
        if task_ctx.ctl.is_stopped() {
            return idle();
        }
        let raw_path = task_ctx.ws.raw(next);
        let raw = match tokio::fs::read_to_string(&raw_path).await {
            Ok(raw) => raw,
            Err(e) => {
                task_ctx.tx.send(AppEvent::Log {
                    level: LogLevel::Warn,
                    msg: format!("chapter {next}: background pre-sync skipped: {e}"),
                });
                return idle();
            }
        };
        if raw.trim().is_empty() || cleanse::is_image_only(&raw) {
            return idle();
        }
        run_chapter_presync_inner(&task_ctx, next, &raw).await
    }))
}

async fn run_chapter_presync_inner(ctx: &PipelineCtx, chapter: u32, raw: &str) -> PresyncOutcome {
    let idle = || PresyncOutcome {
        chapter,
        spent: false,
        usage: Usage::default(),
    };
    if ctx.ctl.is_stopped() {
        return idle();
    }
    if chunk_proper_nouns_covered(&ctx.ws, raw) {
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Info,
            msg: format!("chapter {chapter}: pre-sync: all names already indexed - 0 calls"),
        });
        return idle();
    }
    // New-project guard: an empty roster seeds from the head-sample prepass
    // before either path runs, so chapter 1 is never translated blind.
    super::presync_structured::ensure_new_project_seed(ctx, chapter).await;
    // Single-shot JSON is the primary path (default on): one strict-schema
    // call, endpoint-adapted idle window. `UseToolLoop` (client missing or
    // unparseable payload) falls through to the legacy 2-round tool loop.
    if super::presync_structured::structured_presync_enabled() {
        match super::presync_structured::run_structured_presync(ctx, chapter, raw).await {
            super::presync_structured::StructuredOutcome::Applied(outcome) => return outcome,
            super::presync_structured::StructuredOutcome::Idle => return idle(),
            super::presync_structured::StructuredOutcome::UseToolLoop => {}
        }
    }
    let orch_client = match ctx.client_for(&ctx.models.orchestrator) {
        Ok(c) => c,
        Err(e) => {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!("chapter {chapter}: pre-sync skipped: {e}"),
            });
            return idle();
        }
    };
    const PRESYNC_SOURCE_CAP: usize = 8000;
    let excerpt = crate::agents::context::excerpt::stratified_excerpt(raw, PRESYNC_SOURCE_CAP);
    let user = format!(
        "Chapter {chapter} - pre-translation seeding. Read the source below and persist any NEW characters or terminology via your tools BEFORE translation begins. Existing roster: trust GLOSSARY.md / CHARACTERS.md on disk. If everything is already indexed, stop without calling tools.{}\n<<CHAPTER_SOURCE_JP>>\n{}\n<<END_CHAPTER_SOURCE_JP>>",
        excerpt.prompt_note(),
        excerpt.text,
    );
    let tools: Vec<Tool> = match serde_json::from_value(orchestrator_tools()) {
        Ok(t) => t,
        Err(e) => {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!("chapter {chapter}: pre-sync skipped: {e}"),
            });
            return idle();
        }
    };
    let req = ChatRequest {
        model: ctx.models.orchestrator.model.clone(),
        messages: vec![
            Message::system(with_style_bible_block(
                &orchestrator_system_for_source(ctx.target_language, ctx.source_language),
                &style_block_for(&ctx.ws, ctx.target_language),
                &bible_for(ctx),
            )),
            Message::user(user),
        ],
        temperature: Some(0.2),
        tools: Some(tools),
        reasoning: ctx.models.orchestrator.reasoning_param(),
        debug_scope: Some(crate::debug_bus::DebugScope::new("presync").with_chapter(chapter)),
        ..ChatRequest::default()
    };
    let executor = WorkspaceTools::new(
        ctx.ws.root.clone(),
        ctx.vol_number(),
        ctx.tx.clone(),
        chapter,
        ctx.system_one(),
    );
    // M6: presync is background — yields to in-flight chunk translation.
    let _lane_guard = crate::llm::client::background_guard(orch_client.as_ref()).await;
    // Cap: 2 rounds / 45 s. Round 1 batches upserts, round 2 optionally
    // advances the recap, then hard break. A capped pre-sync aborts cleanly
    // (no chapter reset) and the per-chunk turns catch up.
    let capped = tokio::time::timeout(
        std::time::Duration::from_secs(PRESYNC_TIMEOUT_SECS),
        run_tool_loop(orch_client.as_ref(), req, &executor, presync_tool_rounds()),
    )
    .await;
    match capped {
        Ok(Ok(outcome)) => {
            let mut usage = outcome.usage;
            usage.add(&executor.take_judgement_usage());
            let tool_calls = outcome.tool_calls;
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Info,
                msg: format!(
                    "chapter {chapter}: pre-sync: 1 bundled call, {tool_calls} tool call(s)"
                ),
            });
            PresyncOutcome {
                chapter,
                spent: true,
                usage,
            }
        }
        Ok(Err(e)) => {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!("chapter {chapter}: pre-sync failed ({e}); per-chunk turns catch up"),
            });
            idle()
        }
        Err(_) => {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!(
                    "chapter {chapter}: pre-sync: capped after 2 rounds/45s, continuing to translation"
                ),
            });
            idle()
        }
    }
}

/// Best-effort lexicon sync for needs-review chunks. A chunk rejected over a
/// light register hint (Sie/Du mix) still carries a usable translation with
/// the translator's discoveries, so the bundled metadata turn still runs and
/// new names reach CHARACTERS.md/GLOSSARY.md. Empty/aborted chunks skip the
/// turn entirely so no LLM call is wasted. Failures never fail the chunk —
/// its needs-review outcome stands either way.
pub(super) async fn sync_lexicon_for_needs_review(
    ctx: &PipelineCtx,
    acc: &mut Acc,
    chapter: u32,
    out: &TranslatorOut,
    chunk_text: &str,
    translated: &str,
) {
    if translated.trim().is_empty() {
        return;
    }
    match run_orchestrator_metadata_turn(ctx, chapter, out, chunk_text).await {
        Ok((o_usage, _)) => {
            acc.fold(&o_usage);
        }
        Err(e) => {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!("lexicon sync skipped for needs-review ch{chapter} chunk: {e}"),
            });
        }
    }
}

pub(super) async fn run_orchestrator_metadata_turn(
    ctx: &PipelineCtx,
    chapter: u32,
    out: &TranslatorOut,
    chunk_text: &str,
) -> anyhow::Result<(Usage, usize)> {
    // Local prefilter before the paid call: no discoveries and every name-like
    // token already indexed means the turn could only restate the index.
    if out.new_characters.is_empty()
        && out.new_terms.is_empty()
        && out.continuity_notes.is_empty()
        && chunk_proper_nouns_covered(&ctx.ws, chunk_text)
    {
        return Ok((Usage::default(), 0));
    }
    let controlled_terms = target_glossary_terms(
        controlled_terms_for_orchestrator(&ctx.ws, out),
        ctx.target_language,
    );
    let user = build_orchestrator_metadata_msg(chapter, out, &controlled_terms);

    let tools: Vec<Tool> = serde_json::from_value(orchestrator_tools())
        .map_err(|e| anyhow::anyhow!("failed to build orchestrator tools: {e}"))?;

    // tools present + tool_choice unset => OpenRouter defaults to "auto".
    // Leaving tool_choice at its Default avoids coupling to its exact field type.
    let req = ChatRequest {
        model: ctx.models.orchestrator.model.clone(),
        messages: vec![
            Message::system(with_style_bible_block(
                &orchestrator_system_for_source(ctx.target_language, ctx.source_language),
                &style_block_for(&ctx.ws, ctx.target_language),
                &bible_for(ctx),
            )),
            Message::user(user),
        ],
        temperature: Some(0.2),
        tools: Some(tools),
        reasoning: ctx.models.orchestrator.reasoning_param(),
        debug_scope: Some(crate::debug_bus::DebugScope::new("orchestrator").with_chapter(chapter)),
        ..ChatRequest::default()
    };

    let executor = WorkspaceTools::new(
        ctx.ws.root.clone(),
        ctx.vol_number(),
        ctx.tx.clone(),
        chapter,
        ctx.system_one(),
    );

    let orch_client = ctx.client_for(&ctx.models.orchestrator)?;
    // M6: orchestrator metadata is background — translation preempts it.
    let _lane_guard = crate::llm::client::background_guard(orch_client.as_ref()).await;
    // Cap: 2 rounds per chapter — round 1 batches upsert_glossary /
    // upsert_character calls, round 2 optionally advances the recap via
    // update_volume_recap, then the tool loop hard-breaks.
    let outcome = run_tool_loop(orch_client.as_ref(), req, &executor, metadata_tool_rounds())
        .await
        .map_err(|e| anyhow::anyhow!("orchestrator tool loop failed: {e}"))?;

    // A tool may have asked System One to align a character. That spend has no
    // accumulator of its own down there, so it rides back with the turn's.
    let mut usage = outcome.usage;
    usage.add(&executor.take_judgement_usage());
    Ok((usage, outcome.tool_calls))
}
