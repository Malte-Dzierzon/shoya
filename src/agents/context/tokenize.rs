//! Tokenizer-free token estimation by script class: a cheap stable estimate to
//! keep chunks near a target budget without invoking a real BPE tokenizer.
use std::borrow::Cow;

use crate::model::{LanguageCode, LanguageProfile, profile_for};

/// Estimate tokens of `s`: CJK chars weigh 1.05 tok/char, others 0.30, summed and ceil'd.
pub fn estimate_tokens(s: &str) -> usize {
    let mut weighted = 0.0_f64;
    for c in s.chars() {
        if is_cjk(c) {
            weighted += 1.05;
        } else {
            weighted += 0.30;
        }
    }
    weighted.ceil() as usize
}

/// True when `c` is in a Japanese/CJK script block the estimator treats as dense (≈1 tok/char).
pub fn is_cjk(c: char) -> bool {
    matches!(c as u32,
        // CJK Symbols and Punctuation (。「」、々〆〇 …)
        0x3000..=0x303F
        // Hiragana
        | 0x3040..=0x309F
        // Katakana (incl. ・ ー and the iteration marks)
        | 0x30A0..=0x30FF
        // Katakana Phonetic Extensions
        | 0x31F0..=0x31FF
        // CJK Unified Ideographs, Extension A
        | 0x3400..=0x4DBF
        // CJK Unified Ideographs (the main block)
        | 0x4E00..=0x9FFF
        // CJK Compatibility Ideographs
        | 0xF900..=0xFAFF
        // Halfwidth and Fullwidth Forms (fullwidth ASCII, halfwidth kana, …)
        | 0xFF00..=0xFFEF
    )
}

/// Dominant-script profile for `text` (U10): letters are counted per
/// script block and the winner resolves through [`profile_for`] —
/// Arabic/Hebrew have no dedicated profile and land on the generic
/// fallback. Ties keep the earlier candidate (kana → han → hangul →
/// thai → arabic → hebrew → latin); letterless text falls back to the
/// English profile (the former latin/abbreviation behaviour). Callers
/// that know the source code should pass `profile_for(source_code)` to
/// the chunker directly instead of relying on detection.
pub fn detect_script_profile(text: &str) -> Cow<'static, LanguageProfile> {
    let (mut kana, mut han, mut hangul, mut thai, mut arabic, mut hebrew, mut latin) =
        (0u32, 0u32, 0u32, 0u32, 0u32, 0u32, 0u32);
    for c in text.chars() {
        match c as u32 {
            0x3040..=0x309F | 0x30A0..=0x30FF | 0x31F0..=0x31FF | 0xFF65..=0xFF9F => kana += 1,
            0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF => han += 1,
            0xAC00..=0xD7A3
            | 0x1100..=0x11FF
            | 0x3130..=0x318F
            | 0xA960..=0xA97F
            | 0xD7B0..=0xD7FB => hangul += 1,
            0x0E00..=0x0E7F => thai += 1,
            0x0600..=0x06FF
            | 0x0750..=0x077F
            | 0x08A0..=0x08FF
            | 0xFB50..=0xFDFF
            | 0xFE70..=0xFEFF => arabic += 1,
            0x0590..=0x05FF => hebrew += 1,
            0x41..=0x5A | 0x61..=0x7A | 0xC0..=0x24F | 0x1E00..=0x1EFF => latin += 1,
            _ => {}
        }
    }
    let counts = [kana, han, hangul, thai, arabic, hebrew, latin];
    let mut pick = 6usize;
    for i in 0..6 {
        if counts[i] > counts[pick] {
            pick = i;
        }
    }
    match pick {
        0 => profile_for(&LanguageCode::JA),
        1 => profile_for(&LanguageCode::ZH),
        2 => profile_for(&LanguageCode::KO),
        3 => profile_for(&LanguageCode::TH),
        4 => generic_profile_for("ar"),
        5 => generic_profile_for("he"),
        _ => profile_for(&LanguageCode::EN),
    }
}

fn generic_profile_for(code: &str) -> Cow<'static, LanguageProfile> {
    match LanguageCode::new(code) {
        Ok(code) => profile_for(&code),
        Err(_) => profile_for(&LanguageCode::EN),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estimate_tokens_weights_unchanged_for_all_classes() {
        // Bytegleich guard: the two weights must not drift.
        assert_eq!(estimate_tokens(&"a".repeat(100)), 31); // 100×0.30 accumulates to 30.000…05, ceil'd
        assert_eq!(estimate_tokens(&"\u{0e01}".repeat(100)), 31);
        assert_eq!(estimate_tokens(&"\u{4e2d}".repeat(100)), 105);
        assert_eq!(estimate_tokens(""), 0);
    }
}
