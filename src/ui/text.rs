//! CJK/Thai-safe column measurement + truncation.
//!
//! Terminal layout MUST be driven by display columns, never byte length or
//! scalar count: a CJK glyph is two columns, many Thai marks are zero, emoji
//! vary. Every UI width decision flows through these helpers. NEVER use
//! `str::len()` / `str::chars().count()` for layout — they lie about render width.

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// Display width of `s` in terminal columns (CJK = 2, combining marks = 0).
pub fn col_width(s: &str) -> usize {
    UnicodeWidthStr::width(s)
}

/// Truncate `s` to at most `max_cols` columns, appending a single-column `…`
/// when it doesn't fit (max_cols 0 → empty, 1 → just the ellipsis).
pub fn truncate_cols(s: &str, max_cols: usize) -> String {
    if col_width(s) <= max_cols {
        return s.to_string();
    }
    if max_cols == 0 {
        return String::new();
    }
    // Reserve one column for the ellipsis.
    let budget = max_cols - 1;
    let mut out = String::new();
    let mut used = 0usize;
    for g in s.graphemes(true) {
        let w = col_width(g);
        if used + w > budget {
            break;
        }
        out.push_str(g);
        used += w;
    }
    out.push('…');
    out
}

/// Keep the newest end of `s` within `max_cols`, prefixed by an ellipsis when cut.
pub fn truncate_tail_cols(s: &str, max_cols: usize) -> String {
    if col_width(s) <= max_cols {
        return s.to_string();
    }
    if max_cols == 0 {
        return String::new();
    }
    let budget = max_cols - 1;
    let mut used = 0usize;
    let mut start = s.len();
    for (idx, g) in s.grapheme_indices(true).rev() {
        let width = col_width(g);
        if used + width > budget {
            break;
        }
        start = idx;
        used += width;
    }
    format!("…{}", &s[start..])
}

/// Trimmed char-prefix of `text` with an ellipsis when cut. For prompt
/// excerpts and log/detail strings only — NEVER for layout; column math
/// must go through [`truncate_cols`], char counts lie about render width.
pub fn excerpt(text: &str, max: usize) -> String {
    let t = text.trim();
    if t.chars().count() <= max {
        t.to_string()
    } else {
        t.chars().take(max).collect::<String>() + "…"
    }
}

/// Right-pad (or truncate) `s` so it renders exactly `cols` columns wide.
pub fn pad_to_cols(s: &str, cols: usize) -> String {
    let w = col_width(s);
    if w == cols {
        return s.to_string();
    }
    if w < cols {
        let mut out = String::with_capacity(s.len() + (cols - w));
        out.push_str(s);
        out.extend(std::iter::repeat_n(' ', cols - w));
        return out;
    }
    // Too wide — truncate, then pad any residual gap (a 2-col glyph boundary can
    // land one column short of `cols`).
    let trimmed = truncate_cols(s, cols);
    let tw = col_width(&trimmed);
    if tw < cols {
        let mut out = String::with_capacity(trimmed.len() + (cols - tw));
        out.push_str(&trimmed);
        out.extend(std::iter::repeat_n(' ', cols - tw));
        out
    } else {
        trimmed
    }
}

/// Decompose Thai SARA AM (U+0E33) into NIKHAHIT (U+0E4D) + SARA AA (U+0E32):
/// many terminals advance only one column for the composed form while ratatui
/// treats it as two, so stale glyphs smear; splitting it keeps every cell at one
/// column while preserving total width. When a tone/above mark precedes SARA AM
/// (for example `น้ำ`), move that mark after NIKHAHIT so the decomposed cluster
/// renders in the same stable order as Unicode normalization.
pub fn thai_display_safe(s: &str) -> String {
    if !s.contains('\u{0E33}') {
        return s.to_string();
    }
    let mut out: Vec<char> = Vec::with_capacity(s.chars().count() + 2);
    for ch in s.chars() {
        if ch == '\u{0E33}' {
            let mark_start = out
                .iter()
                .rposition(|&prev| !is_thai_above_mark(prev))
                .map_or(0, |idx| idx + 1);
            let marks: Vec<char> = out.drain(mark_start..).collect();
            out.push('\u{0E4D}');
            out.extend(marks);
            out.push('\u{0E32}');
        } else {
            out.push(ch);
        }
    }
    out.into_iter().collect()
}

fn is_thai_above_mark(ch: char) -> bool {
    matches!(
        ch,
        '\u{0E31}' | '\u{0E34}'..='\u{0E37}' | '\u{0E47}'..='\u{0E4E}'
    )
}

/// Which compact-number dialect to render. Two dialects exist in use today
/// (`120.0k` in token meters, `120k` in refine rows) and are preserved
/// as-is here; unifying them is a product call, not a cleanup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompactNumStyle {
    /// Always one decimal: `950`, `1.5k`, `120.0k`, `3.0M`.
    Decimal,
    /// One decimal below 10k, whole `k` above: `950`, `1.5k`, `120k`, `3.0M`.
    WholeK,
}

/// Compact token/count rendering: `950`, `1.5k`, `120k`, `3.0M`.
pub fn compact_num(n: u32, style: CompactNumStyle) -> String {
    if n < 1_000 {
        n.to_string()
    } else if n < 1_000_000 {
        match style {
            CompactNumStyle::Decimal => format!("{:.1}k", n as f64 / 1_000.0),
            CompactNumStyle::WholeK if n < 10_000 => format!("{:.1}k", n as f64 / 1_000.0),
            CompactNumStyle::WholeK => format!("{}k", n / 1_000),
        }
    } else {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    }
}

/// Last path segment of a model id (`anthropic/claude-sonnet-5` →
/// `claude-sonnet-5`); the vendor prefix is the part nobody is choosing between.
pub fn short_model(model: &str) -> &str {
    model.rsplit('/').next().unwrap_or(model)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sara_am_decomposes_and_keeps_width() {
        let composed = "ค\u{0E33}"; // คำ
        let safe = thai_display_safe(composed);
        assert!(!safe.contains('\u{0E33}'));
        assert!(safe.contains('\u{0E4D}') && safe.contains('\u{0E32}'));
        assert_eq!(col_width(composed), col_width(&safe));
    }

    #[test]
    fn sara_am_after_tone_mark_reorders_cluster() {
        let composed = "น\u{0E49}\u{0E33}"; // น้ำ
        let safe = thai_display_safe(composed);
        assert_eq!(safe, "น\u{0E4D}\u{0E49}\u{0E32}");
        assert_eq!(col_width(composed), col_width(&safe));
    }

    #[test]
    fn non_thai_is_untouched() {
        let s = "日本語 ABC 123";
        assert_eq!(thai_display_safe(s), s);
    }

    #[test]
    fn tail_truncation_keeps_latest_graphemes_and_display_width() {
        assert_eq!(truncate_tail_cols("abcdef", 4), "…def");
        assert_eq!(truncate_tail_cols("日本語", 5), "…本語");
        assert_eq!(col_width(&truncate_tail_cols("日本語", 4)), 3);
        assert_eq!(truncate_tail_cols("abc", 0), "");
    }

    #[test]
    fn chapter_title_end_truncates_with_single_trailing_ellipsis() {
        // Project tree name cells (name_w = 22 here) cut the tail, never the head.
        let out = truncate_cols("Chapter 214: Labyrinth of the Sleeping Gods", 22);
        assert_eq!(col_width(&out), 22);
        assert!(out.starts_with("Chapter 214: "), "keeps the head: {out}");
        assert!(out.ends_with('…'), "single trailing ellipsis: {out}");
        assert!(!out.starts_with('…'), "never a leading ellipsis: {out}");
    }

    #[test]
    fn compact_num_keeps_both_dialects() {
        use CompactNumStyle::{Decimal, WholeK};
        assert_eq!(compact_num(950, Decimal), "950");
        assert_eq!(compact_num(1_500, Decimal), "1.5k");
        assert_eq!(compact_num(120_000, Decimal), "120.0k");
        assert_eq!(compact_num(3_000_000, Decimal), "3.0M");
        assert_eq!(compact_num(950, WholeK), "950");
        assert_eq!(compact_num(1_500, WholeK), "1.5k");
        assert_eq!(compact_num(120_000, WholeK), "120k");
        assert_eq!(compact_num(3_000_000, WholeK), "3.0M");
    }

    #[test]
    fn short_model_drops_vendor_prefix() {
        assert_eq!(short_model("anthropic/claude-sonnet-5"), "claude-sonnet-5");
        assert_eq!(short_model("gpt-x"), "gpt-x");
    }
}
