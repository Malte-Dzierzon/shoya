//! Deterministic narrative boundary signals (roadmap 5.7) for `chunk_chapter`.
//!
//! Pure text heuristics over consecutive prose paragraphs — no LLM
//! preprocessing, no lore names, paragraph boundaries only, so protected
//! atoms and the hard token caps are untouched:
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
    if transition_opener(cur) {
        return Some(NarrativeSignal::LocationChange);
    }
    None
}

/// True when the dominant outside-quote first-person marker differs between
/// the paragraphs and `cur` declares its (new) marker in its first sentence.
fn pov_changed(prev: &str, cur: &str, profile: &LanguageProfile) -> bool {
    let (Some(prev_marker), Some(cur_marker)) = (
        dominant_pov_marker(&strip_quotes(prev, profile)),
        dominant_pov_marker(first_sentence(&strip_quotes(cur, profile), profile)),
    ) else {
        return false;
    };
    prev_marker != cur_marker
}

/// First-person markers by script: Japanese narrator pronouns (substring
/// counts — JP has no word boundaries) plus standalone English `I`.
/// `自分` is excluded: it can address the listener, not only the speaker.
const JP_POV_MARKERS: [&str; 7] = ["俺", "私", "僕", "あたし", "わたし", "おれ", "ぼく"];

/// Dominant first-person marker in already quote-stripped text; `None` on no
/// marker or a tie (an ambiguous paragraph anchors nothing).
fn dominant_pov_marker(stripped: &str) -> Option<&'static str> {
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
    for marker in JP_POV_MARKERS {
        consider(marker, stripped.matches(marker).count());
    }
    let en_i = stripped
        .split_whitespace()
        .filter(|tok| {
            let tok = tok.trim_matches(|c: char| !c.is_alphanumeric() && c != '\'');
            tok == "I" || tok.starts_with("I'")
        })
        .count();
    consider("I", en_i);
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

/// Speech-attribution subjects (JP `Xは言った` / EN `X said`) in order of the
/// small curated verb lists below.
const JP_SPEECH_VERBS: [&str; 9] = [
    "言った",
    "答えた",
    "述べた",
    "続けた",
    "叫んだ",
    "尋ねた",
    "つぶやいた",
    "ささやいた",
    "返した",
];
const EN_SPEECH_VERBS: [&str; 9] = [
    "said",
    "replied",
    "asked",
    "whispered",
    "shouted",
    "answered",
    "muttered",
    "continued",
    "added",
];

/// Explicit attribution subject of the first speech verb in `text`, if any.
/// JP: the token run right before the verb (after the last sentence/quote
/// close, trailing は/が dropped). EN: the word before the verb, or after it
/// for inverted attribution (`"Hi," said Alice`).
fn attribution_subject(text: &str) -> Option<String> {
    if let Some(subject) = jp_attribution_subject(text) {
        return Some(subject);
    }
    en_attribution_subject(text)
}

fn jp_attribution_subject(text: &str) -> Option<String> {
    let verb_at = JP_SPEECH_VERBS.iter().filter_map(|v| text.find(v)).min()?;
    let before = &text[..verb_at];
    let seg_start = before
        .rfind(['。', '！', '？', '」', '』', '”', '\n'])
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

fn en_attribution_subject(text: &str) -> Option<String> {
    fn clean(tok: &str) -> &str {
        tok.trim_matches(|c: char| !c.is_alphanumeric())
    }
    let raw: Vec<&str> = text.split_whitespace().collect();
    let verb_at = raw.iter().position(|tok| {
        let tok = clean(tok).to_ascii_lowercase();
        EN_SPEECH_VERBS.contains(&tok.as_str())
    })?;
    // `"…, " she said` attributes to the preceding word; `"…," said Alice`
    // (previous token still ends in the quote) to the following one.
    if verb_at > 0 {
        let prev_raw = raw[verb_at - 1];
        let ends_quote = prev_raw.ends_with(['"', '”', '」', '』']);
        if !ends_quote {
            let subject = clean(prev_raw);
            if !subject.is_empty()
                && !EN_SPEECH_VERBS.contains(&subject.to_ascii_lowercase().as_str())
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
    let (Some(a), Some(b)) = (attribution_subject(prev), attribution_subject(cur)) else {
        return false;
    };
    let same = if a.is_ascii() && b.is_ascii() {
        a.eq_ignore_ascii_case(&b)
    } else {
        a == b
    };
    !same && !(starts_with_quote(prev, profile) && starts_with_quote(cur, profile))
}

/// Paragraph-initial explicit time/place transition openers.
const JP_TRANSITIONS: [&str; 11] = [
    "その頃",
    "一方",
    "数日後",
    "数時間後",
    "数週間後",
    "翌日",
    "その夜",
    "その翌日",
    "後日",
    "場所を移し",
    "場面は変わ",
];
const EN_TRANSITIONS: [&str; 15] = [
    "meanwhile",
    "elsewhere",
    "later that ",
    "later,",
    "the next morning",
    "the next day",
    "the next afternoon",
    "the next evening",
    "a few days later",
    "a few hours later",
    "a few weeks later",
    "hours later",
    "that evening",
    "that morning",
    "that night",
];

fn transition_opener(text: &str) -> bool {
    let head = text.trim_start();
    if JP_TRANSITIONS.iter().any(|p| head.starts_with(p)) {
        return true;
    }
    let lower = head.to_ascii_lowercase();
    EN_TRANSITIONS.iter().any(|p| {
        lower.starts_with(p)
            && lower[p.len()..]
                .chars()
                .next()
                .is_none_or(|c| !c.is_ascii_alphabetic())
    })
}
