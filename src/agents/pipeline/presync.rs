//! Pre-sync: glossary/character warm-up, proper-noun coverage, orchestrator metadata.
//! (from `pipeline.rs`; unchanged.)

use super::attempt::target_glossary_terms;
use super::style_refine::style_block_for;
use super::{Acc, PipelineCtx, bible_for, emit_usage, note_served_tier, stats_from_usage};
use crate::agents::entity_candidates;
use crate::agents::prompts::{
    build_orchestrator_metadata_msg, orchestrator_system_for_source_domain, with_style_bible_block,
};
use crate::agents::tools::{WorkspaceTools, orchestrator_tools};
use crate::cleanse;
use crate::llm::tool_loop::run_tool_loop;
use crate::llm::{ChatRequest, Message, Tool, Usage};
use crate::model::{AppEvent, GlossaryTerm, LogLevel, SourceLanguage, TranslatorOut};
use crate::workspace::{Workspace, characters, glossary};
pub(super) const MAX_GLOSSARY_IN_CTX: usize = 80;
pub(super) const MAX_CHARACTERS_IN_CTX: usize = 40;
const MAX_PROTECTED_TERMS_FOR_ORCH: usize = 40;
pub const ORCHESTRATOR_MAX_TOOL_ROUNDS: usize = 32;

/// Per-chunk metadata budget: round 1 batches upsert_glossary/upsert_character
/// calls, round 2 optionally advances the volume recap via
/// update_volume_recap, then hard break.
const CHAPTER_METADATA_MAX_TOOL_ROUNDS: usize = 2;

/// Tool rounds the per-chunk metadata turn may spend: round 1 batches the
/// upserts, round 2 optionally advances the recap, then hard break.
pub fn metadata_tool_rounds() -> usize {
    CHAPTER_METADATA_MAX_TOOL_ROUNDS.min(ORCHESTRATOR_MAX_TOOL_ROUNDS)
}

/// Case-insensitive, inflection-tolerant chunk term test. The single
/// implementation lives in [`crate::workspace::glossary::term_in_chunk`] so
/// the snapshot filter and the Top-K blurb share one matching mechanic by
/// construction; this wrapper keeps the pipeline-facing name.
pub fn term_in_chunk(chunk_text_lower: &str, term: &str) -> bool {
    crate::workspace::glossary::term_in_chunk(chunk_text_lower, term)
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
/// looks like to a string test.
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

/// Per-source-language name-candidate data (U9): what counts as
/// capitalization noise, which determiners bind a following capitalized
/// word as a common noun, which verbs mark a speaker, and which title
/// bases lead a `Title + Name` phrase. Data lives here (not in
/// `model/language.rs`) so the presync heuristic owns its word lists.
///
/// `noun_capitalized` is the German case: every noun is capitalized, so
/// an uppercase first letter carries no name signal at all. Such a token
/// is only a candidate when it stands bare (not article-bound) at least
/// twice or directly next to a speech verb — never by case alone.
pub(super) struct PresyncProfile {
    pub(super) articles: &'static str,
    noise_words: &'static str,
    speech_verbs: &'static str,
    title_bases: &'static [&'static str],
    pub(super) noun_capitalized: bool,
}

/// Exact membership in a space-separated word-list constant.
fn in_word_list(list: &str, word: &str) -> bool {
    list.split_whitespace().any(|w| w == word)
}

/// Closed-class English words that capitalize at a sentence start but
/// never name anyone. Deliberately excludes name-shaped words ("Will",
/// "Mark", "Rose", ...) even where they double as verbs or nouns.
/// Word lists are space-separated strings (compact under the module
/// LOC cap); membership is an exact `split_whitespace` match.
const EN_NOISE: &str = concat!(
    "a an the i you he she it we they me him her us them my your his its our their mine yours ",
    "hers ours theirs this that these those who whom whose which what and but or nor so yet for ",
    "if after before then than when where while because since until although though however ",
    "therefore thus hence also just even still already now here there well yes no not never ",
    "always often sometimes usually suddenly today tonight yesterday tomorrow once meanwhile ",
    "moreover furthermore instead otherwise indeed perhaps maybe oh ah hey hello hi please",
);

const EN_SPEECH: &str = "said asked replied whispered shouted";
const DE_SPEECH: &str =
    "sagte fragte flüsterte antwortete rief erklärte erzählte meinte erwiderte murmelte";
/// Legacy union (EN+DE speech verbs) for the generic/Japanese profile:
/// exactly the pre-U9 `is_speech_verb` set.
const LEGACY_SPEECH: &str =
    "said asked replied whispered shouted sagte fragte flüsterte antwortete";

/// German determiners/articles: a capitalized word right after one of
/// these (allowing one intervening adjective) is a common noun, not a
/// name. The same forms are part of `DE_NOISE`, so articles themselves
/// are never candidates at any position.
const DE_ARTICLES: &str = concat!(
    "der die das den dem des ein eine einen einem einer eines kein keine keinen keinem keiner ",
    "mein meine meinen meinem dein deine sein seine ihr ihre unser unsere euer eure dieser diese ",
    "dieses diesem diesen jener jene jenes jeder jede jedem jeden alle allem allen",
);

/// Closed-class German words (articles included): pronouns, conjunctions,
/// prepositions and adverbs that capitalize sentence-initially or as
/// nouns lookalikes, but never name anyone.
const DE_NOISE: &str = concat!(
    "der die das den dem des ein eine einen einem einer eines kein keine keinen keinem keiner ",
    "er sie es wir ihr ich du mich ihn ihnen uns mein meine dein deine sein seine ihr ihre ",
    "unser unsere euer eure dieser diese dieses diesem diesen jener jene jenes wer wen wem was ",
    "welcher welche welchem welchen und aber oder denn weil dass wenn als ob obwohl damit in an ",
    "auf aus bei mit nach von zu zum zur im am ans ins vom beim ist sind war waren wird werden ",
    "hat haben hatte nicht auch schon noch nur sehr heute gestern morgen jetzt dann dort hier da ",
    "nun doch ja nein jeder jede jedem jeden alle allem allen man jemand niemand etwas nichts ",
    "außerdem jedoch daher deshalb trotzdem danach zuvor schließlich endlich zuerst",
);

const FR_ARTICLES: &str = "le la les un une des du de";
const FR_NOISE: &str = concat!(
    "le la les un une des du de ce cet cette ces je tu il elle nous vous ils elles mon ton son ",
    "notre votre leur ma ta sa mes tes ses nos vos leurs et mais ou donc car que qui quoi dont ",
    "dans sur chez avec sans pour vers par en au aux est sont hier demain maintenant alors ici ",
    "aussi déjà encore non",
);
const FR_SPEECH: &str = "dit demanda cria murmura expliqua raconta";

const EN_PROFILE: PresyncProfile = PresyncProfile {
    articles: "the a an",
    noise_words: EN_NOISE,
    speech_verbs: EN_SPEECH,
    title_bases: entity_candidates::TITLE_BASES_EN,
    noun_capitalized: false,
};

const DE_PROFILE: PresyncProfile = PresyncProfile {
    articles: DE_ARTICLES,
    noise_words: DE_NOISE,
    speech_verbs: DE_SPEECH,
    title_bases: entity_candidates::TITLE_BASES_DE,
    noun_capitalized: true,
};

const FR_PROFILE: PresyncProfile = PresyncProfile {
    articles: FR_ARTICLES,
    noise_words: FR_NOISE,
    speech_verbs: FR_SPEECH,
    title_bases: entity_candidates::TITLE_BASES_FR,
    noun_capitalized: false,
};

/// Generic/unknown and Japanese: the exact pre-U9 EN heuristic (EN noise
/// list, EN+DE speech verbs, EN title bases, katakana scan). `Auto`
/// resolves here via the legacy Japanese effective source, so JP and
/// unresolved projects behave byte-identically to before U9.
const GENERIC_PROFILE: PresyncProfile = PresyncProfile {
    articles: "the a an",
    noise_words: EN_NOISE,
    speech_verbs: LEGACY_SPEECH,
    title_bases: entity_candidates::TITLE_BASES_EN,
    noun_capitalized: false,
};

/// The candidate profile for an effective source language. Unknown or
/// generic codes fall back to the conservative legacy profile — no
/// guessing at a language's capitalization semantics.
pub(super) fn profile_for_source(source: SourceLanguage) -> &'static PresyncProfile {
    match source.effective() {
        SourceLanguage::Known(code) => match code.primary_subtag() {
            "de" => &DE_PROFILE,
            "en" => &EN_PROFILE,
            "fr" => &FR_PROFILE,
            _ => &GENERIC_PROFILE,
        },
        SourceLanguage::Auto => &GENERIC_PROFILE,
    }
}

/// Name candidates in a raw chunk under the generic (legacy) profile.
/// Used to skip an Orchestrator metadata turn when the chunk surfaced
/// nothing new; profile-aware callers use
/// [`proper_noun_candidates_for_source`].
#[allow(dead_code)]
pub fn proper_noun_candidates(text: &str) -> Vec<String> {
    candidates_with_profile(text, &GENERIC_PROFILE)
}

/// Name candidates under the profile of the effective source language.
pub(super) fn proper_noun_candidates_for_source(text: &str, source: SourceLanguage) -> Vec<String> {
    candidates_with_profile(text, profile_for_source(source))
}

fn trim_span_token(token: &str) -> &str {
    token.trim_matches(|c| c == '\'' || c == '\u{2019}' || c == '-')
}

fn candidates_with_profile(text: &str, profile: &PresyncProfile) -> Vec<String> {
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
    // Capitalized words. Title-case languages (EN/FR/generic): a
    // sentence-initial capitalized word is only a candidate when it
    // repeats or sits next to a speech verb; mid-sentence capitals count.
    // Noun-capitalizing languages (DE): case is no signal — a capitalized
    // token counts only when bare (not article-bound) at least twice or
    // next to a speech verb, and noise words never count.
    let mut span_start: Option<usize> = None;
    let mut spans: Vec<(usize, &str)> = Vec::new();
    for (i, ch) in text.char_indices() {
        let keep = ch.is_ascii_alphanumeric()
            || (profile.noun_capitalized && ch.is_alphanumeric())
            || ch == '\''
            || ch == '\u{2019}'
            || ch == '-';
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
    let eligible = |token: &str| -> bool {
        if profile.noun_capitalized {
            token.chars().count() >= 2 && token.chars().next().is_some_and(|f| f.is_uppercase())
        } else {
            token.len() >= 2 && token.chars().next().is_some_and(|f| f.is_ascii_uppercase())
        }
    };
    let initial: Vec<bool> = spans
        .iter()
        .map(|(start, _)| is_sentence_initial(text, *start))
        .collect();
    let speech_adjacent = |idx: usize| -> bool {
        (idx > 0
            && spans
                .get(idx - 1)
                .is_some_and(|(_, t)| is_speech_for(trim_span_token(t), profile)))
            || spans
                .get(idx + 1)
                .is_some_and(|(_, t)| is_speech_for(trim_span_token(t), profile))
    };
    // DE only: article-bound occurrences (determiner on either of the two
    // preceding tokens, so an intervening adjective still binds) and the
    // bare-occurrence count per token.
    let mut bound: Vec<bool> = vec![false; spans.len()];
    let mut bare: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    if profile.noun_capitalized {
        for idx in 0..spans.len() {
            if initial[idx] {
                continue;
            }
            let article_before = |back: usize| -> bool {
                idx >= back
                    && spans.get(idx - back).is_some_and(|(_, t)| {
                        in_word_list(profile.articles, &lower_base(trim_span_token(t)))
                    })
            };
            bound[idx] = article_before(1) || article_before(2);
        }
        for (idx, (_, raw)) in spans.iter().enumerate() {
            let token = trim_span_token(raw);
            if eligible(token) && !bound[idx] && !is_noise_for(token, profile.noise_words) {
                *bare.entry(token).or_insert(0) += 1;
            }
        }
    }
    let mut freq: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for (_, token) in &spans {
        *freq.entry(trim_span_token(token)).or_insert(0) += 1;
    }
    for (idx, token) in spans.iter().map(|(_, t)| trim_span_token(t)).enumerate() {
        if !eligible(token) {
            continue;
        }
        if profile.noun_capitalized {
            if bound[idx] || is_noise_for(token, profile.noise_words) {
                continue;
            }
            if speech_adjacent(idx) || bare.get(token).is_some_and(|&n| n >= 2) {
                out.push(token.to_string());
            }
            continue;
        }
        if !initial[idx] {
            out.push(token.to_string());
            continue;
        }
        if is_noise_for(token, profile.noise_words) {
            continue;
        }
        // A repeated or speech-verb-adjacent sentence starter is a speaker
        // name; a one-off starter is capitalization noise.
        let repeated = freq.get(token).is_some_and(|&n| n >= 2);
        if repeated || speech_adjacent(idx) {
            out.push(token.to_string());
        }
    }
    // Title-led phrases (`Miss Justice`, `Mr. Hanged Man`) are one
    // candidate; the bare trailing word must not seed the Orchestrator alone.
    // A phrase whose follower is a profile noise word is dropped: in DE a
    // title base like `Frau` is also a common noun, so `… die Frau. Die …`
    // would otherwise glue the next sentence's article on as a fake name.
    out.extend(
        entity_candidates::title_collocations_with(text, profile.title_bases)
            .into_iter()
            .filter(|phrase| {
                phrase
                    .split_whitespace()
                    .skip(1)
                    .all(|w| !is_noise_for(w, profile.noise_words))
            }),
    );
    entity_candidates::suppress_bare_title_words_with(text, &mut out, profile.title_bases);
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

/// Lowercased comparison base of a token, genitive tail stripped
/// ("He's" counts as "he").
fn lower_base(token: &str) -> String {
    let lower = token.to_lowercase();
    lower
        .strip_suffix("'s")
        .or_else(|| lower.strip_suffix("’s"))
        .unwrap_or(&lower)
        .to_string()
}

/// True when the token is a closed-class word of the profile's language
/// (compared case-insensitively on [`lower_base`]).
fn is_noise_for(token: &str, words: &str) -> bool {
    in_word_list(words, &lower_base(token))
}

/// True when the token is a speech verb of the profile's language. A
/// capitalized word directly next to one is a speaker name ("Klein
/// said" / "Klein sagte"), not capitalization noise.
fn is_speech_for(token: &str, profile: &PresyncProfile) -> bool {
    in_word_list(profile.speech_verbs, &token.to_lowercase())
}
/// True when every proper-noun candidate in the chunk already matches a known
/// glossary term or character (case-insensitive, inflection-tolerant), so an
/// Orchestrator turn would only restate the index. Generic-profile entry
/// point kept for existing callers; source-aware callers use
/// [`chunk_proper_nouns_covered_for_source`].
#[allow(dead_code)]
pub fn chunk_proper_nouns_covered(ws: &Workspace, text: &str) -> bool {
    covered_candidates(ws, &proper_noun_candidates(text))
}

/// [`chunk_proper_nouns_covered`] under the effective source language's
/// profile (U9): a German chunk's article-bound nouns no longer force a
/// metadata turn on their own.
pub(super) fn chunk_proper_nouns_covered_for_source(
    ws: &Workspace,
    text: &str,
    source: SourceLanguage,
) -> bool {
    covered_candidates(ws, &proper_noun_candidates_for_source(text, source))
}

fn covered_candidates(ws: &Workspace, candidates: &[String]) -> bool {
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
    let vol = ctx.vol_number();
    let (_, pending) = ctx.queue.snapshot();
    let next = pending
        .into_iter()
        .find(|(v, c)| *v == vol && *c != current)
        .map(|(_, c)| c)?;
    spawn_chapter_presync(
        ctx,
        next,
        super::presync_structured::structured_presync_enabled(),
    )
}

/// Spawn exactly one chapter's pre-sync (scanner enrichment included, see
/// `run_chapter_presync_inner`) on the background lane. The caller owns the
/// single handle and joins it before the chapter builds its snapshot, so
/// lexicon writes from the scanner never race a second scanner/presync.
/// `scanner_enabled` is the caller's `structured_presync_enabled()` result:
/// kill switch off means no spawn at all (Scanner B behavior — the chapter
/// then foreground-pre-syncs with the scanner gated off inside). A join
/// failure resolves to idle at the caller; the chapter proceeds with its
/// foreground pre-sync / old roster.
pub(super) fn spawn_chapter_presync(
    ctx: &PipelineCtx,
    next: u32,
    scanner_enabled: bool,
) -> Option<tokio::task::JoinHandle<PresyncOutcome>> {
    if !scanner_enabled
        || ctx.cfg.orchestrator_mode != crate::model::OrchestratorMode::ChapterPreSync
        || ctx.ctl.is_stopped()
    {
        return None;
    }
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

/// Join a spawned background pre-sync and fold its spend into the run
/// total (never a chapter meter). A lost join only logs — the chapter's
/// foreground pre-sync covers it, so a scanner failure never blocks or
/// fails the chapter that was waiting on it.
pub(super) async fn join_presync_outcome(
    ctx: &PipelineCtx,
    acc: &mut Acc,
    handle: tokio::task::JoinHandle<PresyncOutcome>,
    chapter: u32,
) {
    match handle.await {
        Ok(outcome) => {
            if outcome.chapter != chapter {
                ctx.tx.send(AppEvent::Log {
                    level: LogLevel::Warn,
                    msg: format!(
                        "chapter {chapter}: background pre-sync warmed chapter {}, folding its spend here",
                        outcome.chapter
                    ),
                });
            }
            fold_presync_outcome(ctx, acc, outcome);
        }
        Err(e) => {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!(
                    "chapter {chapter}: background pre-sync lost ({e}); foreground pre-sync covers it"
                ),
            });
        }
    }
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
    // S0 gate counters (Scanner A): the text-derived candidate list is
    // computed once and feeds both the G5 covered gate and the counter
    // lines below. Counting only — no behavior change beyond the G5 order.
    let candidates = proper_noun_candidates_for_source(raw, ctx.source_language);
    let roster_empty_before = crate::agents::context::prepass::roster_is_empty(&ctx.ws);
    // (Scanner B: the S1 shadow log is replaced by LLM enrichment below,
    // after the new-project seed — see the scanner block after G6.)
    // New-project guard FIRST (G5 ordering fix, Scanner A): an empty roster
    // must seed from the head-sample prepass even when the candidate list is
    // vacuously covered (script-blind profile, empty roster => covered=true),
    // otherwise the seed prepass is unreachable for such chapters.
    super::presync_structured::ensure_new_project_seed(ctx, chapter).await;
    // G6 seed gate: roster transition counts what the seed applied without
    // threading a return value through ensure_new_project_seed.
    let roster_empty_after = crate::agents::context::prepass::roster_is_empty(&ctx.ws);
    ctx.tx.send(AppEvent::Log {
        level: LogLevel::Info,
        msg: format!(
            "chapter {chapter}: presync gate G6 seed: candidates={} roster_empty_before={roster_empty_before} roster_empty_after={roster_empty_after}",
            candidates.len()
        ),
    });
    // Scanner B (S2): LLM-enrich the algorithmic entity-scan candidates.
    // Same position class as the S1 shadow log it replaces (inside
    // `run_chapter_presync_inner`, seed ordering from A unchanged: the
    // new-project seed above still runs before the G5 covered gate), but
    // after the seed so dedup sees the seeded surfaces, and before the
    // covered gate so a legacy-vacuous chapter (e.g. TH, G5) still gets
    // its scanner candidates enriched. Behind the same kill switch as
    // the structured pre-sync: off = neither path runs (G7 below).
    let mut scanner_outcome = super::presync_structured::run_scanner_enrichment(
        ctx,
        chapter,
        raw,
        super::presync_structured::structured_presync_enabled(),
    )
    .await;
    let covered = covered_candidates(&ctx.ws, &candidates);
    if covered {
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Info,
            msg: format!(
                "chapter {chapter}: pre-sync: all names already indexed - 0 calls (gate G5 covered: candidates={} vacuous={})",
                candidates.len(),
                candidates.is_empty()
            ),
        });
        if scanner_outcome.spent() {
            return PresyncOutcome {
                chapter,
                spent: true,
                usage: std::mem::take(&mut scanner_outcome.usage),
            };
        }
        return idle();
    }
    ctx.tx.send(AppEvent::Log {
        level: LogLevel::Info,
        msg: format!(
            "chapter {chapter}: presync gate G5 uncovered: candidates={}",
            candidates.len()
        ),
    });
    // Single-shot JSON is the only path (default on): one strict-schema
    // call, endpoint-adapted idle window. Every non-applied outcome
    // resolves to Idle — no seeding this chapter; the per-chunk metadata
    // turns catch up.
    if super::presync_structured::structured_presync_enabled() {
        match super::presync_structured::run_structured_presync(ctx, chapter, raw).await {
            super::presync_structured::StructuredOutcome::Applied(outcome) => {
                ctx.tx.send(AppEvent::Log {
                    level: LogLevel::Info,
                    msg: format!(
                        "chapter {chapter}: presync gate G8 structured-presync: outcome=applied candidates={}",
                        candidates.len()
                    ),
                });
                let mut outcome = outcome;
                if scanner_outcome.calls > 0 {
                    outcome.usage.add(&scanner_outcome.usage);
                }
                return outcome;
            }
            super::presync_structured::StructuredOutcome::Idle => {
                ctx.tx.send(AppEvent::Log {
                    level: LogLevel::Info,
                    msg: format!(
                        "chapter {chapter}: presync gate G8 structured-presync: outcome=idle candidates={}",
                        candidates.len()
                    ),
                });
                if scanner_outcome.spent() {
                    return PresyncOutcome {
                        chapter,
                        spent: true,
                        usage: std::mem::take(&mut scanner_outcome.usage),
                    };
                }
                return idle();
            }
        }
    }
    // G7 dispatch gate: structured pre-sync disabled by env kill switch.
    ctx.tx.send(AppEvent::Log {
        level: LogLevel::Info,
        msg: format!(
            "chapter {chapter}: presync gate G7 structured-presync: outcome=disabled candidates={}",
            candidates.len()
        ),
    });
    idle()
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

/// G11 (Scanner C): routing for an approved chunk's translator discoveries
/// on the zero-call commit path (`ChapterPreSync` skips the metadata turn).
/// With the scanner active the translator already paid for the discoveries,
/// so they apply directly with no extra LLM call. Kill switch off keeps
/// the Scanner-A discard. `PerChunk` never reaches this decision on the
/// pool path (`should_skip_orchestrator_turn` is false there) — its
/// metadata-turn semantics and 2-round cap stay untouched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ApprovedDiscoveryRoute {
    ApplyDirectly,
    Discard,
}

pub(super) fn approved_discovery_route(
    mode: crate::model::OrchestratorMode,
    scanner_enabled: bool,
) -> ApprovedDiscoveryRoute {
    if mode == crate::model::OrchestratorMode::ChapterPreSync && scanner_enabled {
        ApprovedDiscoveryRoute::ApplyDirectly
    } else {
        ApprovedDiscoveryRoute::Discard
    }
}

/// What one direct discovery apply wrote (merged/inserted successes only).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct DiscoveryApplyReport {
    pub(super) characters: usize,
    pub(super) terms: usize,
}

/// Apply a translator's discoveries straight through the orchestrator-safe
/// upserts (dedup built in, protected terms refused by the conflict
/// guard) — the same write mechanic the metadata turn's tools use, without
/// spending a call. Mirrors the presync apply path: an established
/// character rendering is never overwritten by a re-report.
pub(super) fn apply_translator_discoveries(
    ctx: &PipelineCtx,
    chapter: u32,
    out: &TranslatorOut,
) -> DiscoveryApplyReport {
    let mut report = DiscoveryApplyReport::default();
    let existing = characters::load(&ctx.ws);
    for c in &out.new_characters {
        let surface = c.jp_name.trim();
        if surface.is_empty() {
            continue;
        }
        let established = existing.iter().any(|e| {
            (e.jp_name.trim() == surface || e.aliases.iter().any(|a| a.trim() == surface))
                && !e.translated_name.trim().is_empty()
        });
        let gender = c.gender.trim();
        let character = crate::model::Character {
            jp_name: surface.to_string(),
            translated_name: if established {
                String::new()
            } else {
                c.translated_name.trim().to_string()
            },
            gender: (!gender.is_empty() && !gender.eq_ignore_ascii_case("unknown"))
                .then(|| gender.to_string()),
            notes: (!c.notes.trim().is_empty()).then(|| c.notes.trim().to_string()),
            first_seen_chapter: Some(chapter),
            ..Default::default()
        };
        match characters::upsert_aligned(&ctx.ws, character, &characters::Alignment::default()) {
            Ok(_) => report.characters += 1,
            Err(e) => ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!("chapter {chapter}: discovery upsert_character {surface} failed: {e}"),
            }),
        }
    }
    for t in &out.new_terms {
        let surface = t.jp_term.trim();
        if surface.is_empty() {
            continue;
        }
        let term = GlossaryTerm {
            jp_term: surface.to_string(),
            translated_term: t.translated_term.trim().to_string(),
            category: (!t.category.trim().is_empty()).then(|| t.category.trim().to_string()),
            gloss: (!t.gloss.trim().is_empty()).then(|| t.gloss.trim().to_string()),
            policy: t.policy,
            forbidden_translations: t.forbidden_translations.clone(),
            context_rule: t.context_rule.clone(),
            do_not_translate: t.do_not_translate,
            first_seen_chapter: Some(chapter),
            ..Default::default()
        };
        match glossary::upsert_from_orchestrator(&ctx.ws, term) {
            Ok(
                glossary::GlossaryUpsertOutcome::Inserted
                | glossary::GlossaryUpsertOutcome::Updated,
            ) => report.terms += 1,
            Ok(_) => {}
            Err(e) => ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!(
                    "chapter {chapter}: discovery upsert_glossary_term {surface} failed: {e}"
                ),
            }),
        }
    }
    report
}

/// Route + apply (or discard) an approved chunk's discoveries per
/// `scanner_enabled` (the caller's `structured_presync_enabled()` result).
/// The Scanner-A discard counter log becomes the applied counter when the
/// scanner is active.
pub(super) fn route_and_apply_approved_discoveries(
    ctx: &PipelineCtx,
    chapter: u32,
    chunk_index: usize,
    out: &TranslatorOut,
    scanner_enabled: bool,
) -> DiscoveryApplyReport {
    if approved_discovery_route(ctx.cfg.orchestrator_mode, scanner_enabled)
        == ApprovedDiscoveryRoute::Discard
    {
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Warn,
            msg: format!(
                "chapter {chapter} chunk {chunk_index}: presync gate G11 discovery-discard: mode={:?} discoveries=discarded",
                ctx.cfg.orchestrator_mode
            ),
        });
        return DiscoveryApplyReport::default();
    }
    let report = apply_translator_discoveries(ctx, chapter, out);
    ctx.tx.send(AppEvent::Log {
        level: LogLevel::Info,
        msg: format!(
            "chapter {chapter} chunk {chunk_index}: presync gate G11 discovery-applied: mode={:?} characters={} terms={}",
            ctx.cfg.orchestrator_mode, report.characters, report.terms
        ),
    });
    report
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
        && chunk_proper_nouns_covered_for_source(&ctx.ws, chunk_text, ctx.source_language)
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
        tools: Some(tools),
        reasoning: ctx.models.orchestrator.reasoning_param(),
        ..ChatRequest::default()
    };

    let executor = WorkspaceTools::new(
        ctx.ws.root.clone(),
        ctx.vol_number(),
        ctx.tx.clone(),
        chapter,
    );

    let orch_client = ctx.client_for(&ctx.models.orchestrator)?;
    // M6: orchestrator metadata is background — translation preempts it.
    let _lane_guard = crate::llm::client::background_guard(orch_client.as_ref()).await;
    // Cap: 2 rounds per chapter — round 1 batches upsert_glossary /
    // upsert_character calls, round 2 optionally advances the recap via
    // update_volume_recap, then the tool loop hard-breaks.
    let outcome = crate::debug::calls::with_scope(
        Some(crate::debug::bus::DebugScope::new("orchestrator").with_chapter(chapter)),
        run_tool_loop(orch_client.as_ref(), req, &executor, metadata_tool_rounds()),
    )
    .await
    .map_err(|e| anyhow::anyhow!("orchestrator tool loop failed: {e}"))?;

    Ok((outcome.usage, outcome.tool_calls))
}
