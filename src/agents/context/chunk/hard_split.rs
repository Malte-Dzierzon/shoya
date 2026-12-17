//! Last-resort hard splitting (U10/S3), extracted from `chunk.rs` to
//! keep the parent module under the pure-LOC limit: protected atoms
//! stay whole, plain runs break only at safe boundaries.

use super::{Atom, atomize};
use crate::agents::tokenize::{estimate_tokens_for, script_weight};
use crate::model::{LanguageProfile, ScriptClass};

/// Last-resort split: keep protected atoms whole and cap plain-text runs.
pub(super) fn hard_split_unit(
    text: &str,
    hard_cap: usize,
    profile: &LanguageProfile,
) -> Vec<String> {
    let cap = hard_cap.max(1);
    let mut out: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut current_tokens = 0usize;

    let flush = |current: &mut String, current_tokens: &mut usize, out: &mut Vec<String>| {
        let trimmed = current.trim();
        if !trimmed.is_empty() {
            out.push(trimmed.to_string());
        }
        current.clear();
        *current_tokens = 0;
    };

    for atom in atomize(text) {
        let fragments = match atom {
            Atom::Protected(s) => vec![s],
            Atom::Plain(s) if estimate_tokens_for(&s, profile) <= cap => vec![s],
            Atom::Plain(s) => break_plain_capped(&s, cap, profile),
        };
        for frag in fragments {
            let t = estimate_tokens_for(&frag, profile);
            if !current.is_empty() && current_tokens + t > cap {
                flush(&mut current, &mut current_tokens, &mut out);
            }
            current.push_str(&frag);
            current_tokens += t;
            if current_tokens >= cap {
                flush(&mut current, &mut current_tokens, &mut out);
            }
        }
    }
    flush(&mut current, &mut current_tokens, &mut out);
    out
}

/// Break plain text under `cap`, splitting only at safe boundaries:
/// after whitespace, after a profile sentence terminator or closer, or
/// after clause punctuation (`,;:、，；：`). In space-using scripts
/// (everything except CJK kana/han) a run with no safe boundary yet is
/// inside one word: it rides whole past the cap instead of being cut
/// mid-word, and flushes at its closing safe boundary. In no-space
/// scripts the terminator boundaries are preferred the same way, but
/// with none present the cap still cuts at char boundaries
/// (Unicode-safe: never inside a char).
pub(super) fn break_plain_capped(s: &str, cap: usize, profile: &LanguageProfile) -> Vec<String> {
    let cap = cap.max(1) as f64;
    let spaced = !matches!(profile.script, ScriptClass::CjkKana | ScriptClass::CjkHan);
    let is_safe = |c: char| {
        c.is_whitespace()
            || profile.sentence_terminators.contains(&c)
            || profile.closers.contains(&c)
            || matches!(c, ',' | ';' | ':' | '、' | '，' | '；' | '：')
    };
    let mut out: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut weight = 0.0_f64;
    // Byte offset in `current` just past the most recent safe char.
    let mut last_safe: Option<usize> = None;
    // `weight` over `current[..last_safe]`, so a split recovers the tail
    // weight in O(1) instead of re-summing.
    let mut safe_weight = 0.0_f64;

    for ch in s.chars() {
        let w = f64::from(script_weight(ch));
        if weight + w > cap && !current.is_empty() {
            match last_safe.filter(|&i| i > 0 && i <= current.len()) {
                Some(idx) => {
                    // Carry the tail after the last safe boundary along.
                    let tail = current.split_off(idx);
                    out.push(std::mem::take(&mut current));
                    current = tail;
                    weight -= safe_weight;
                }
                None if spaced => {
                    // Mid-word in a space-using script: keep accumulating
                    // until the word's closing safe boundary (below).
                }
                None => {
                    out.push(std::mem::take(&mut current));
                    weight = 0.0;
                }
            }
            if last_safe.is_some() {
                last_safe = None;
                safe_weight = 0.0;
            }
        }
        current.push(ch);
        weight += w;
        if is_safe(ch) {
            if spaced && weight > cap {
                // The over-cap word ends here: flush it whole.
                out.push(std::mem::take(&mut current));
                weight = 0.0;
                last_safe = None;
                safe_weight = 0.0;
            } else {
                last_safe = Some(current.len());
                safe_weight = weight;
            }
        }
    }
    if !current.trim().is_empty() {
        out.push(current);
    }
    out
}
