//! Deterministic narrative boundary signals (roadmap 5.7) for `chunk_chapter`.
//!
//! Pure text heuristics over consecutive prose paragraphs — no LLM
//! preprocessing, no lore names, paragraph boundaries only, so protected
//! atoms and the hard token caps are untouched:
//! The lexical pattern lists (POV markers, speech verbs, transitions)
//! come from the source-language profile selected by the caller
//! (`profile_for(source_code)`, U10/S4); profiles without such lists
//! (generic fallback included) get only the language-neutral signals
//! (structural breaks, paragraph structure, profile quote pairs).
//!
//! - **POV change:** the dominant first-person narrator marker outside quotes
//!   changes, and the new marker already appears in the current paragraph's
//!   first sentence (the narrator is declared up front, not mid-paragraph).
//! - **Speaker change:** an explicit speech attribution (`Xは言った`,
//!   `X said`) names a different subject than the previous paragraph's
//!   attribution, unless both paragraphs are quote-led turns of an ongoing
//!   dialogue exchange (alternating speakers there are normal, not a break).
//! - **Location change:** the paragraph opens with an explicit time/place
//!   transition marker (`翌日`, `一方、`, `Meanwhile,`, `The next morning`, …).
//!
//! Every signal is a pure function of the two neighbouring paragraph texts,
//! so chunking stays deterministic and unit-testable.

use super::NarrativeSignal;
use crate::model::LanguageProfile;

/// Narrative signal before each unit (aligned with `units`; structural-break
/// units and the first prose unit get `None`). The comparison partner is the
/// most recent prose unit, so a divider run does not reset POV tracking.
pub(super) fn signals_before_units(
    units: &[String],
    profile: &LanguageProfile,
) -> Vec<Option<NarrativeSignal>> {
    let mut out = vec![None; units.len()];
    let mut prev_prose: Option<&str> = None;
    for (i, unit) in units.iter().enumerate() {
        if super::is_structural_break(unit) {
            continue;
        }
        if let Some(prev) = prev_prose {
            out[i] = narrative_signal_before(prev, unit, profile);
        }
        prev_prose = Some(unit.as_str());
    }
    out
}

/// Strongest signal at the `prev` → `cur` paragraph boundary, if any.
fn narrative_signal_before(
    prev: &str,
    cur: &str,
    profile: &LanguageProfile,
) -> Option<NarrativeSignal> {
    if pov_changed(prev, cur, profile) {
        return Some(NarrativeSignal::PovChange);
    }
    if speaker_changed(prev, cur, profile) {
        return Some(NarrativeSignal::SpeakerChange);
    }
    if transition_opener(cur, profile) {
        return Some(NarrativeSignal::LocationChange);
    }
    None
}

/// True when the dominant outside-quote first-person marker differs between
/// the paragraphs and `cur` declares its (new) marker in its first sentence.
fn pov_changed(prev: &str, cur: &str, profile: &LanguageProfile) -> bool {
    let (Some(prev_marker), Some(cur_marker)) = (
        dominant_pov_marker(&strip_quotes(prev, profile), profile),
        dominant_pov_marker(
            first_sentence(&strip_quotes(cur, profile), profile),
            profile,
        ),
    ) else {
        return false;
    };
    prev_marker != cur_marker
}

/// No-space scripts (CJK kana/han) match markers/verbs/transitions as
/// substrings; spaced scripts match whole words (see below).
fn is_no_space(profile: &LanguageProfile) -> bool {
    matches!(
        profile.script,
        crate::model::ScriptClass::CjkKana | crate::model::ScriptClass::CjkHan
    )
}

/// Dominant first-person marker from the profile's `pov_markers` in
/// already quote-stripped text; `None` on no marker or a tie (an
/// ambiguous paragraph anchors nothing). No-space scripts count
/// substrings (JP has no word boundaries); spaced scripts count
/// standalone words, contractions included (`I.` / `I'm …`).
/// `自分` is excluded from the JP list: it can address the listener,
/// not only the speaker.
fn dominant_pov_marker(stripped: &str, profile: &LanguageProfile) -> Option<&'static str> {
    let mut best: Option<(&'static str, usize)> = None;
    let mut tied = false;
    let mut consider = |marker: &'static str, count: usize| {
        if count == 0 {
            return;
        }
        match best {
            Some((_, b)) if count < b => {}
            Some((_, b)) if count == b => tied = true,
            _ => {
                best = Some((marker, count));
                tied = false;
            }
        }
    };
    if is_no_space(profile) {
        for marker in profile.pov_markers.iter().copied() {
            consider(marker, stripped.matches(marker).count());
        }
    } else {
        let toks: Vec<&str> = stripped
            .split_whitespace()
            .map(|tok| tok.trim_matches(|c: char| !c.is_alphanumeric() && c != '\''))
            .collect();
        for marker in profile.pov_markers.iter().copied() {
            let count = toks
                .iter()
                .filter(|&tok| {
                    *tok == marker
                        || tok
                            .strip_prefix(marker)
                            .is_some_and(|rest| rest.starts_with('\''))
                })
                .count();
            consider(marker, count);
        }
    }
    if tied { None } else { best.map(|(m, _)| m) }
}

/// Text up to and including the first profile sentence terminator (or a
/// line break; whole text when there is none).
fn first_sentence<'a>(text: &'a str, profile: &LanguageProfile) -> &'a str {
    match text
        .char_indices()
        .find(|(_, c)| profile.sentence_terminators.contains(c) || *c == '\n')
    {
        Some((idx, c)) => &text[..idx + c.len_utf8()],
        None => text,
    }
}

/// Remove dialogue-quoted spans per the profile's quote pairs (single-char
/// pairs only): pronouns inside quotes belong to the speaker of that
/// line, never to the narrator.
fn strip_quotes(text: &str, profile: &LanguageProfile) -> String {
    fn single_char_pair(pair: &(&'static str, &'static str), c: char) -> Option<char> {
        let open = pair.0.chars().next()?;
        (open == c && pair.0.chars().count() == 1)
            .then(|| pair.1.chars().next())
            .flatten()
    }
    let mut out = String::with_capacity(text.len());
    let mut close: Option<char> = None;
    for c in text.chars() {
        match close {
            Some(k) if c == k => close = None,
            Some(_) => {}
            None => match profile
                .quotes
                .iter()
                .find_map(|pair| single_char_pair(pair, c))
            {
                Some(k) => close = Some(k),
                None => out.push(c),
            },
        }
    }
    out
}

fn starts_with_quote(text: &str, profile: &LanguageProfile) -> bool {
    let Some(c) = text.trim_start().chars().next() else {
        return false;
    };
    profile
        .quotes
        .iter()
        .any(|(open, _)| open.chars().count() == 1 && open.starts_with(c))
}

/// Explicit attribution subject of the first profile speech verb in
/// `text`, if any. No-space scripts: the token run right before the
/// verb (after the last non-ASCII sentence/quote close, trailing
/// は/が dropped). Spaced scripts: the word before the verb, or after
/// it for inverted attribution (`"Hi," said Alice`).
fn attribution_subject(text: &str, profile: &LanguageProfile) -> Option<String> {
    if is_no_space(profile) {
        jp_attribution_subject(text, profile)
    } else {
        en_attribution_subject(text, profile)
    }
}

fn jp_attribution_subject(text: &str, profile: &LanguageProfile) -> Option<String> {
    let verb_at = profile
        .speech_verbs
        .iter()
        .filter_map(|&v| text.find(v))
        .min()?;
    let before = &text[..verb_at];
    let seg_start = before
        .rfind(|c: char| {
            c == '\n'
                || (!c.is_ascii()
                    && (profile.sentence_terminators.contains(&c) || profile.closers.contains(&c)))
        })
        .map(|i| i + before[i..].chars().next().map_or(1, char::len_utf8))
        .unwrap_or(0);
    let seg = before[seg_start..]
        .trim()
        .trim_end_matches(['、', ' ', '　']);
    let seg = seg.strip_suffix(['は', 'が']).unwrap_or(seg);
    let run: String = seg
        .chars()
        .rev()
        .take_while(|c| !c.is_whitespace() && !"「『、。！？!?".contains(*c))
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    let run = run.trim_start_matches('と');
    (!run.is_empty()).then(|| run.to_string())
}

fn en_attribution_subject(text: &str, profile: &LanguageProfile) -> Option<String> {
    fn clean(tok: &str) -> &str {
        tok.trim_matches(|c: char| !c.is_alphanumeric())
    }
    let raw: Vec<&str> = text.split_whitespace().collect();
    let verb_at = raw.iter().position(|tok| {
        let tok = clean(tok).to_ascii_lowercase();
        profile.speech_verbs.contains(&tok.as_str())
    })?;
    // `"…, " she said` attributes to the preceding word; `"…," said Alice`
    // (previous token still ends in a profile closer/quote) to the next.
    if verb_at > 0 {
        let prev_raw = raw[verb_at - 1];
        let ends_quote = prev_raw.chars().last().is_some_and(|c| {
            profile.closers.contains(&c)
                || profile.quotes.iter().any(|(_, close)| close.ends_with(c))
        });
        if !ends_quote {
            let subject = clean(prev_raw);
            if !subject.is_empty()
                && !profile
                    .speech_verbs
                    .contains(&subject.to_ascii_lowercase().as_str())
            {
                return Some(subject.to_string());
            }
        }
    }
    raw.get(verb_at + 1)
        .map(|tok| clean(tok).to_string())
        .filter(|s| !s.is_empty())
}

/// True when both paragraphs carry an explicit attribution naming different
/// subjects — except inside an ongoing quote-led dialogue exchange, where
/// alternating speakers are the norm and must not fragment the chapter.
fn speaker_changed(prev: &str, cur: &str, profile: &LanguageProfile) -> bool {
    let (Some(a), Some(b)) = (
        attribution_subject(prev, profile),
        attribution_subject(cur, profile),
    ) else {
        return false;
    };
    let same = if a.is_ascii() && b.is_ascii() {
        a.eq_ignore_ascii_case(&b)
    } else {
        a == b
    };
    !same && !(starts_with_quote(prev, profile) && starts_with_quote(cur, profile))
}

/// Paragraph-initial explicit time/place transition opener from the
/// profile's `transitions`: prefix match for no-space scripts,
/// lowercase prefix + word boundary for spaced scripts.
fn transition_opener(text: &str, profile: &LanguageProfile) -> bool {
    let head = text.trim_start();
    if is_no_space(profile) {
        return profile.transitions.iter().any(|p| head.starts_with(p));
    }
    let lower = head.to_ascii_lowercase();
    profile.transitions.iter().any(|p| {
        lower.starts_with(p)
            && lower[p.len()..]
                .chars()
                .next()
                .is_none_or(|c| !c.is_ascii_alphabetic())
    })
}
