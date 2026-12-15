//! Tokenizer-free token estimation by script class: a cheap stable estimate to
//! keep chunks near a target budget without invoking a real BPE tokenizer.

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

/// Script class of a run of text, for per-class calibration (A1-6.4).
/// `estimate_tokens` itself keeps its two weights (CJK vs. rest) byte-for-byte;
/// the finer split exists so telemetry can record which class dominated a
/// chunk and budget calibration can fit a factor per class.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ScriptClass {
    Cjk,
    Thai,
    Other,
}

impl ScriptClass {
    /// Stable label for telemetry/reports.
    pub fn as_str(&self) -> &'static str {
        match self {
            ScriptClass::Cjk => "cjk",
            ScriptClass::Thai => "thai",
            ScriptClass::Other => "other",
        }
    }
}

/// True when `c` is in the Thai block (U+0E00..=U+0E7F, incl. combining marks
/// that the plain 0.30 weight undercounts — the calibration split).
pub fn is_thai(c: char) -> bool {
    matches!(c as u32, 0x0E00..=0x0E7F)
}

/// Per-class character counts of `s` (`[cjk, thai, other]` in `ScriptClass`
/// order). Pure counting; does not change [`estimate_tokens`].
pub fn class_char_counts(s: &str) -> [u32; 3] {
    let mut counts = [0u32; 3];
    for c in s.chars() {
        let idx = if is_cjk(c) {
            0
        } else if is_thai(c) {
            1
        } else {
            2
        };
        counts[idx] = counts[idx].saturating_add(1);
    }
    counts
}

/// Dominant script class of `s` by character count (ties resolve
/// CJK > Thai > Other, matching density order). Empty text is `Other`.
pub fn dominant_class(s: &str) -> ScriptClass {
    let [cjk, thai, other] = class_char_counts(s);
    if cjk >= thai && cjk >= other && cjk > 0 {
        ScriptClass::Cjk
    } else if thai >= other && thai > 0 {
        ScriptClass::Thai
    } else {
        ScriptClass::Other
    }
}

/// Dominant class from precomputed `[cjk, thai, other]` counts (telemetry
/// replay, where the text itself is gone). All-zero counts are `Other`.
pub fn dominant_class_from_counts(counts: [u32; 3]) -> ScriptClass {
    let [cjk, thai, other] = counts;
    if cjk >= thai && cjk >= other && cjk > 0 {
        ScriptClass::Cjk
    } else if thai >= other && thai > 0 {
        ScriptClass::Thai
    } else {
        ScriptClass::Other
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estimate_tokens_weights_unchanged_for_all_classes() {
        // Bytegleich guard: calibration adds classes, it must not reweight.
        assert_eq!(estimate_tokens(&"a".repeat(100)), 31); // 100×0.30 accumulates to 30.000…05, ceil'd
        assert_eq!(estimate_tokens(&"\u{0e01}".repeat(100)), 31);
        assert_eq!(estimate_tokens(&"\u{4e2d}".repeat(100)), 105);
        assert_eq!(estimate_tokens(""), 0);
    }

    #[test]
    fn class_counts_and_dominant_split_thai_from_other() {
        assert_eq!(class_char_counts("ab\u{0e01}\u{4e2d}"), [1, 1, 2]);
        assert_eq!(dominant_class(&"\u{0e01}".repeat(10)), ScriptClass::Thai);
        assert_eq!(dominant_class(&"\u{4e2d}".repeat(10)), ScriptClass::Cjk);
        assert_eq!(dominant_class("hello world"), ScriptClass::Other);
        assert_eq!(dominant_class(""), ScriptClass::Other);
        assert_eq!(dominant_class_from_counts([0, 0, 0]), ScriptClass::Other);
        assert_eq!(ScriptClass::Thai.as_str(), "thai");
    }
}
