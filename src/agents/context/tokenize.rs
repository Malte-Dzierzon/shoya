//! Tokenizer-free token estimation by script class: a cheap stable estimate to
//! keep chunks near a target budget without invoking a real BPE tokenizer.
use std::borrow::Cow;

use crate::model::{LanguageCode, LanguageProfile, ScriptClass, profile_for};

/// Per-char token weight by Unicode script block (U10). Latin 0.30 and
/// CJK 1.05 are the former estimator values (JP/EN/DE budgets unchanged);
/// Hangul (0.65), Thai (0.60) and Arabic/Hebrew (0.45) are denser under
/// byte-level BPE and were systematically underestimated at 0.30. The
/// Hangul/Thai values mirror `ScriptClass::token_weight` (the profile
/// registry is their home); keep them in sync.
pub fn script_weight(c: char) -> f32 {
    match c as u32 {
        0xAC00..=0xD7A3 | 0x1100..=0x11FF | 0x3130..=0x318F | 0xA960..=0xA97F | 0xD7B0..=0xD7FB => {
            0.65
        }
        0x0E00..=0x0E7F => 0.60,
        0x0600..=0x06FF | 0x0750..=0x077F | 0x08A0..=0x08FF | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF => {
            0.45
        }
        0x0590..=0x05FF => 0.45,
        _ if is_cjk(c) => 1.05,
        _ => 0.30,
    }
}

/// True when `c` sits in `script`'s primary letter blocks.
fn in_script(c: char, script: ScriptClass) -> bool {
    let cp = c as u32;
    match script {
        ScriptClass::Latin => {
            matches!(cp, 0x41..=0x5A | 0x61..=0x7A | 0xC0..=0x24F | 0x1E00..=0x1EFF)
        }
        ScriptClass::Thai => matches!(cp, 0x0E00..=0x0E7F),
        ScriptClass::Hangul => {
            matches!(cp, 0xAC00..=0xD7A3 | 0x1100..=0x11FF | 0x3130..=0x318F | 0xA960..=0xA97F | 0xD7B0..=0xD7FB)
        }
        ScriptClass::CjkKana => {
            matches!(cp, 0x3040..=0x309F | 0x30A0..=0x30FF | 0x31F0..=0x31FF | 0xFF65..=0xFF9F)
        }
        ScriptClass::CjkHan => {
            matches!(cp, 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2FA1F)
        }
        ScriptClass::Other => false,
    }
}

/// Estimate tokens of `s` by per-char script weight, summed and ceil'd.
pub fn estimate_tokens(s: &str) -> usize {
    let mut weighted = 0.0_f64;
    for c in s.chars() {
        weighted += f64::from(script_weight(c));
    }
    weighted.ceil() as usize
}

/// [`estimate_tokens`] under a source-language profile (U10): chars in
/// the profile's own script weigh `profile.token_weight`; every other
/// char falls back to its per-char [`script_weight`]. Generic (`Other`)
/// profiles therefore still weight Arabic/Hebrew blocks at 0.45 while
/// Latin/CJK keep their former values.
pub fn estimate_tokens_for(s: &str, profile: &LanguageProfile) -> usize {
    let mut weighted = 0.0_f64;
    for c in s.chars() {
        let w = if profile.script != ScriptClass::Other && in_script(c, profile.script) {
            profile.token_weight
        } else {
            script_weight(c)
        };
        weighted += f64::from(w);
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

/// Script-presence profile for `text` (U10): letters are counted per
/// script block and resolved through [`profile_for`] — Arabic/Hebrew
/// have no dedicated profile and land on the generic fallback. Kana
/// presence selects Japanese regardless of the han count (pure Chinese
/// carries no kana, however many kanji a Japanese text carries);
/// hangul, Thai, Arabic, Hebrew and han-only text follow in that
/// order, Latin (and letterless text) falls back to English (the
/// former latin/abbreviation behaviour). Callers that know the source
/// code should pass `profile_for(source_code)` to the chunker directly
/// instead of relying on detection.
pub fn detect_script_profile(text: &str) -> Cow<'static, LanguageProfile> {
    let (mut kana, mut han, mut hangul, mut thai, mut arabic, mut hebrew) =
        (0u32, 0u32, 0u32, 0u32, 0u32, 0u32);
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
            _ => {}
        }
    }
    if kana > 0 && kana >= hangul {
        profile_for(&LanguageCode::JA)
    } else if hangul > 0 {
        profile_for(&LanguageCode::KO)
    } else if thai > 0 {
        profile_for(&LanguageCode::TH)
    } else if arabic > 0 {
        generic_profile_for("ar")
    } else if hebrew > 0 {
        generic_profile_for("he")
    } else if han > 0 {
        profile_for(&LanguageCode::ZH)
    } else {
        profile_for(&LanguageCode::EN)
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
    fn estimate_tokens_weights_by_script_class() {
        // JP/EN/DE-relevant weights are byte-identical to the former
        // estimator (Latin 0.30, CJK 1.05); TH/KO/AR/HE are corrected
        // upward from the former flat 0.30 (U10/S2).
        assert_eq!(estimate_tokens(&"a".repeat(100)), 31); // 100×0.30 accumulates to 30.000…05, ceil'd
        assert_eq!(estimate_tokens(&"\u{4e2d}".repeat(100)), 105);
        assert_eq!(estimate_tokens(&"\u{3042}".repeat(100)), 105);
        assert_eq!(estimate_tokens(&"\u{0e01}".repeat(100)), 61); // Thai 0.60
        assert_eq!(estimate_tokens(&"\u{ac00}".repeat(100)), 65); // Hangul 0.65
        assert_eq!(estimate_tokens(&"\u{0627}".repeat(100)), 45); // Arabic 0.45
        assert_eq!(estimate_tokens(&"\u{05d0}".repeat(100)), 45); // Hebrew 0.45
        assert_eq!(estimate_tokens(""), 0);
    }

    #[test]
    fn estimate_tokens_for_uses_profile_weight_for_own_script() {
        let ko = profile_for(&LanguageCode::KO);
        assert_eq!(estimate_tokens_for(&"\u{ac00}".repeat(100), &ko), 65);
        // Foreign chars keep their per-char script weight under a profile.
        assert_eq!(estimate_tokens_for(&"a".repeat(100), &ko), 31);
        let ja = profile_for(&LanguageCode::JA);
        assert_eq!(estimate_tokens_for(&"\u{3042}".repeat(100), &ja), 105);
        assert_eq!(estimate_tokens_for(&"a".repeat(100), &ja), 31);
        let de = profile_for(&LanguageCode::DE);
        assert_eq!(estimate_tokens_for(&"\u{00e4}".repeat(100), &de), 31);
        // Generic (Arabic) profile: script fallback still weighs 0.45.
        let ar = generic_profile_for("ar");
        assert_eq!(estimate_tokens_for(&"\u{0627}".repeat(100), &ar), 45);
        let th = profile_for(&LanguageCode::TH);
        assert_eq!(estimate_tokens_for(&"\u{0e01}".repeat(100), &th), 61);
    }

    #[test]
    fn detect_script_profile_picks_dominant_script() {
        assert_eq!(
            detect_script_profile("これは日本語です").code,
            LanguageCode::JA
        );
        assert_eq!(
            detect_script_profile("한국어 문장입니다").code,
            LanguageCode::KO
        );
        assert_eq!(
            detect_script_profile("これは日本語のテキストですEnglish").script,
            ScriptClass::CjkKana
        );
        assert_eq!(
            detect_script_profile("Hello world, this is English.").code,
            LanguageCode::EN
        );
        let ar = detect_script_profile("هذا نص عربي طويل");
        assert_eq!(ar.code.as_str(), "ar");
        assert!(!ar.has_dedicated);
        let he = detect_script_profile("זהו טקסט בעברית ארוך");
        assert_eq!(he.code.as_str(), "he");
        assert!(!he.has_dedicated);
    }
}
