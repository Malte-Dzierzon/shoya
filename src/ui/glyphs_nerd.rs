//! Nerd Font overrides for [`crate::ui::glyphs`].
//!
//! An opt-in third repertoire: where a Nerd Font icon exists for a glyph, the
//! `Nerd` set draws it; everywhere else it falls back to the Unicode form
//! (never to ASCII — a Nerd Font covers the geometric shapes). Every override
//! is one column, pinned by the test below, so layout math never changes.

/// (Unicode form, Nerd Font form) pairs. Unmapped glyphs fall back to Unicode.
/// Codepoints are Font Awesome slots in the Nerd Fonts PUA range.
const NERD_OVERRIDES: &[(&str, &str)] = &[
    ("✓", "\u{f00c}"), // U+F00C fa-check
    ("✗", "\u{f00d}"), // U+F00D fa-close
    ("×", "\u{f00d}"), // U+F00D fa-close
    ("⚑", "\u{f024}"), // U+F024 fa-flag
    ("‖", "\u{f04c}"), // U+F04C fa-pause
    ("~", "\u{f110}"), // U+F110 fa-spinner
    ("●", "\u{f111}"), // U+F111 fa-circle
    ("○", "\u{f10c}"), // U+F10C fa-circle-o
    ("◉", "\u{f192}"), // U+F192 fa-dot-circle-o
    ("◼", "\u{f14a}"), // U+F14A fa-check-square
    ("◻", "\u{f096}"), // U+F096 fa-square-o
    ("▣", "\u{f03e}"), // U+F03E fa-image
    ("▸", "\u{f054}"), // U+F054 fa-chevron-right
    ("▾", "\u{f078}"), // U+F078 fa-chevron-down
    ("›", "\u{f105}"), // U+F105 fa-angle-right
    ("⬆", "\u{f062}"), // U+F062 fa-arrow-up
    ("⇄", "\u{f0ec}"), // U+F0EC fa-exchange
    ("…", "\u{f141}"), // U+F141 fa-ellipsis-h
    ("◆", "\u{f219}"), // U+F219 fa-diamond
    ("▲", "\u{f0d8}"), // U+F0D8 fa-caret-up
    ("■", "\u{f0c8}"), // U+F0C8 fa-square
];

/// The Nerd Font form for `unicode`, if one is mapped. A `match`, not a scan
/// of `NERD_OVERRIDES`: keep the two in step (the pin test below fails if an
/// override stops resolving).
pub fn nerd_for_unicode(unicode: &str) -> Option<&'static str> {
    Some(match unicode {
        "✓" => "\u{f00c}",
        "✗" | "×" => "\u{f00d}",
        "⚑" => "\u{f024}",
        "‖" => "\u{f04c}",
        "~" => "\u{f110}",
        "●" => "\u{f111}",
        "○" => "\u{f10c}",
        "◉" => "\u{f192}",
        "◼" => "\u{f14a}",
        "◻" => "\u{f096}",
        "▣" => "\u{f03e}",
        "▸" => "\u{f054}",
        "▾" => "\u{f078}",
        "›" => "\u{f105}",
        "⬆" => "\u{f062}",
        "⇄" => "\u{f0ec}",
        "…" => "\u{f141}",
        "◆" => "\u{f219}",
        "▲" => "\u{f0d8}",
        "■" => "\u{f0c8}",
        _ => return None,
    })
}

/// Every mapped Nerd form, so tests cannot miss one.
pub fn all_nerd() -> Vec<(&'static str, &'static str)> {
    NERD_OVERRIDES.to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;
    use unicode_width::UnicodeWidthStr;

    #[test]
    fn nerd_forms_exist_and_are_single_column() {
        assert!(!NERD_OVERRIDES.is_empty(), "no overrides mapped");
        for (unicode, nerd) in NERD_OVERRIDES {
            assert!(!unicode.is_empty() && !nerd.is_empty(), "empty mapping");
            assert_ne!(
                unicode.width(),
                2,
                "{unicode:?} source is wide ― pin cols first"
            );
            assert_eq!(
                nerd.width(),
                1,
                "nerd form {nerd:?} for {unicode:?} is not one column"
            );
        }
    }

    #[test]
    fn every_override_resolves() {
        for (unicode, nerd) in all_nerd() {
            assert_eq!(nerd_for_unicode(unicode), Some(nerd));
        }
        assert_eq!(nerd_for_unicode("\u{2500}"), None, "unmapped must fall back");
    }
}
