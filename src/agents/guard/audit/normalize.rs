//! Unified character-level normalizer (S5): single source of truth for the
//! three previously parallel normalizers.
//!
//! - `ja_residue = true`: Japanese punctuation residue → ASCII (the audit
//!   residue mapping; byte-identical to the pre-S5
//!   `normalize_japanese_punctuation_residue`).
//! - `ja_residue = false`: identity mapping (no character is rewritten).
//! - `fold_case = true`: Unicode lowercase fold on top (new seam; every
//!   current call site passes `false`, so behavior is unchanged).
//!
//! Whitespace handling stays composed at each call site (strip in
//! `span::normalize_for_duplicate_check`, collapse in
//! `ingest::cleanse::sanitize::normalize_text`), and sanitize's corner→curly
//! *presentation* mapping stays in sanitize: curly quotes are ingest display,
//! not audit residue.

/// Shared character-mapping core; see module docs for the flag contract.
pub fn normalize_inner(s: &str, ja_residue: bool, fold_case: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        let mut ch = ch;
        if ja_residue {
            ch = match ch {
                '。' => '.',
                '、' => ',',
                '？' => '?',
                '！' => '!',
                '（' => '(',
                '）' => ')',
                '「' | '」' => '"',
                '『' | '』' => '\'',
                _ => ch,
            };
        }
        out.push(ch);
    }
    if fold_case { out.to_lowercase() } else { out }
}

#[cfg(test)]
mod tests {
    use super::normalize_inner;

    #[test]
    fn residue_maps_japanese_punctuation_to_ascii() {
        assert_eq!(
            normalize_inner("。、？！「」『』（）", true, false),
            ".,?!\"\"''()"
        );
    }

    #[test]
    fn residue_leaves_other_text_untouched() {
        assert_eq!(
            normalize_inner("Hallo, Welt! 123", true, false),
            "Hallo, Welt! 123"
        );
    }

    #[test]
    fn identity_mapping_changes_nothing() {
        let s = "。、？！「Test ÄÖÜ";
        assert_eq!(normalize_inner(s, false, false), s);
    }

    #[test]
    fn fold_case_lowercases_after_mapping() {
        assert_eq!(normalize_inner("ＡＢC ÄÖÜ SS", false, true), "ａｂc äöü ss");
        assert_eq!(normalize_inner("「A」", true, true), "\"a\"");
    }

    #[test]
    fn empty_stays_empty() {
        assert_eq!(normalize_inner("", true, true), "");
    }
}
