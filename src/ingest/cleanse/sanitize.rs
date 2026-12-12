//! Text scrubbing: PUA removal, image resolution, whitespace post-pass.

use std::collections::HashMap;
use std::borrow::Cow;
use std::sync::OnceLock;

use regex::Regex;

use super::{IMG_CLOSE, IMG_OPEN};

/// Drop every Private-Use-Area codepoint from source text. The PUA holds
/// non-standard gaiji *and* our IMG sentinels (U+E000/E001), so a raw PUA char
/// in prose would both fail to render and corrupt the sentinel-based post-pass.
pub(crate) fn sanitize_external_chars(s: &str) -> Cow<'_, str> {
    if !s.chars().any(is_private_use) {
        return Cow::Borrowed(s);
    }
    Cow::Owned(s.chars().filter(|&c| !is_private_use(c)).collect())
}

/// ASCII case-insensitive substring search without allocating a lowercased
/// copy of the haystack (needles are ASCII markup fragments).
pub(crate) fn contains_ascii_ci(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    haystack
        .as_bytes()
        .windows(needle.len())
        .any(|w| w.eq_ignore_ascii_case(needle.as_bytes()))
}

fn is_private_use(c: char) -> bool {
    matches!(
        c as u32,
        0xE000..=0xF8FF            // BMP PUA (includes the IMG_OPEN/IMG_CLOSE sentinels)
        | 0xF_0000..=0xF_FFFD     // Plane 15 (PUA-A)
        | 0x10_0000..=0x10_FFFD   // Plane 16 (PUA-B)
    )
}

/// Append `text` to `out`, scrubbing any external-character (PUA) codepoints.
/// Fast path pushes the whole slice; only PUA-bearing text pays per-char.
pub(crate) fn push_sanitized(out: &mut String, text: &str) {
    if !text.chars().any(is_private_use) {
        out.push_str(text);
        return;
    }
    out.extend(text.chars().filter(|&c| !is_private_use(c)));
}

/// Resolve an `<img src>` to a relocated basename. Lookup order:
///   1. exact `src` key in image_map,
///   2. basename of `src` as a key in image_map,
///   3. raw basename of `src` (when no map entry exists).
pub(crate) fn resolve_image(src: &str, image_map: &HashMap<String, String>) -> String {
    if let Some(mapped) = image_map.get(src) {
        return mapped.clone();
    }
    let base = basename(src);
    if let Some(mapped) = image_map.get(base) {
        return mapped.clone();
    }
    base.to_string()
}

pub(crate) fn basename(src: &str) -> &str {
    crate::fs::basename(src)
}

/// `OnceLock`-cached compiled regex: every getter below is the same
/// `get_or_init` shape, differing only in pattern, so one macro stamps them.
macro_rules! cached_re {
    ($name:ident, $pat:literal) => {
        fn $name() -> &'static Regex {
            static RE: OnceLock<Regex> = OnceLock::new();
            // Proof: every expansion passes a string literal; an invalid pattern
            // fails fast once at first use (a bug, not user data), never in a loop.
            RE.get_or_init(|| Regex::new($pat).expect("static cleanse regex is valid"))
        }
    };
}

// Three or more newlines (optionally with interleaved spaces/tabs) -> two.
cached_re!(ws_collapse_re, r"\n{3,}");

// A line consisting only of spaces/tabs (between newlines) -> empty line.
cached_re!(blank_line_re, r"(?m)^[ \t]+$");

// Strip trailing whitespace, including stray CR from non-conforming input.
cached_re!(trailing_ws_re, r"(?m)[ \t\r]+$");

// Runs of 2+ ASCII spaces/tabs (mid-line) -> single space.
cached_re!(run_spaces_re, r"[ \t]{2,}");

// Two or more `---` thematic breaks separated only by a blank line -> one.
cached_re!(rule_run_re, r"---(?:\n\n---)+");

/// Apply quote conversion + whitespace normalization. Image markdown lives
/// inside IMG_OPEN..IMG_CLOSE sentinels: we split on those, normalize ONLY the
/// non-image segments, then reassemble (sentinels removed).
pub(crate) fn post_process(input: &str) -> String {
    let mut result = String::with_capacity(input.len());

    let mut rest = input;
    while let Some(open_idx) = rest.find(IMG_OPEN) {
        let (before, after_open) = rest.split_at(open_idx);
        result.push_str(&normalize_text(before));

        let after_open = &after_open[IMG_OPEN.len_utf8()..];
        match after_open.find(IMG_CLOSE) {
            Some(close_idx) => {
                let (img_md, after_close) = after_open.split_at(close_idx);
                result.push_str(img_md); // verbatim
                rest = &after_close[IMG_CLOSE.len_utf8()..];
            }
            None => {
                // Unterminated sentinel (shouldn't happen): emit rest as text.
                result.push_str(&normalize_text(after_open));
                rest = "";
            }
        }
    }
    result.push_str(&normalize_text(rest));

    // Strip blank-only lines BEFORE collapsing newline runs, then cap block breaks at 2.
    // `Cow` chain: a pass that matches nothing borrows instead of allocating.
    let s = blank_line_re().replace_all(&result, "");
    let s = trailing_ws_re().replace_all(&s, "");
    let s = ws_collapse_re().replace_all(&s, "\n\n");
    // Collapse a run of consecutive thematic breaks (stacked <br> spacers) into one.
    let s = rule_run_re().replace_all(&s, "---");

    s.trim_matches('\n').to_string()
}

/// Normalize ONE non-image text segment: convert CJK corner quotes to curly
/// quotes and squeeze runs of intra-line ASCII spaces. (Newline collapsing is
/// done once globally in `post_process`, after sentinels are gone.)
fn normalize_text(seg: &str) -> String {
    if seg.is_empty() {
        return String::new();
    }
    // S5: unified entry point (`false, false` = identity mapping; the
    // corner→curly presentation mapping below stays local — curly quotes are
    // ingest display, not audit residue).
    let seg = crate::agents::guard::audit::normalize_inner(seg, false, false);
    let mut s = String::with_capacity(seg.len());
    for ch in seg.chars() {
        match ch {
            '「' => s.push('\u{201C}'), // “
            '」' => s.push('\u{201D}'), // ”
            '『' => s.push('\u{2018}'), // ‘
            '』' => s.push('\u{2019}'), // ’
            other => s.push(other),
        }
    }
    run_spaces_re().replace_all(&s, " ").into_owned()
}

/// A chapter is "image-only" if, after removing image markdown links, no
/// meaningful residual text remains (using the default threshold of 0 chars).
pub fn is_image_only(markdown: &str) -> bool {
    is_image_only_with_threshold(markdown, 0)
}

// Matches a markdown image: ![alt](url)
cached_re!(img_md_re, r"!\[[^\]]*\]\([^)]*\)");

/// `is_image_only` with a configurable residual-character budget. The chapter
/// must contain at least one image, and after stripping all image links the
/// remaining non-whitespace character count must be <= `max_residual_chars`.
pub fn is_image_only_with_threshold(markdown: &str, max_residual_chars: usize) -> bool {
    let has_image = img_md_re().is_match(markdown);
    if !has_image {
        return false;
    }
    let residual = img_md_re().replace_all(markdown, "");
    let residual_chars = residual.chars().filter(|c| !c.is_whitespace()).count();
    residual_chars <= max_residual_chars
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pua_chars_are_dropped() {
        assert_eq!(sanitize_external_chars("a\u{E000}b").as_ref(), "ab");
    }
}
