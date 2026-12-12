//! XHTML/HTML -> clean Markdown for honya's raw chapter files. Self-contained.
//!
//! Load-bearing cleanse rules: `<br>`->`---` thematic break (an empty `<p><br></p>`
//! scene-break spacer, or a stacked run of them, becomes a single divider — never a
//! literal token); b/strong/span.b->`**..**`;
//! i/em/span.em->`*..*`; 「」->“”, 『』->‘’; ruby->`Base (Furigana)`;
//! `<img>`->`![Illustration](../../images/FILE.png)`; other tags stripped; block elements
//! separated by a blank line; 3+ newlines collapsed to 2.
//!
//! Gaiji (外字): an inline `<img>`/SVG `<image>` that is a single external glyph
//! (class/id/filename marked `gaiji`, or a lone non-ASCII `alt`) is emitted as
//! prose inline — NOT as an illustration link — so the sentence stays whole.
//! Its `alt`/`title` is usually the glyph itself ("!!!", "あ゛", "40°") → emitted
//! verbatim; some publishers instead store the punctuation's *name* ("かんたんふ"
//! = 感嘆符) → mapped to the real mark ("!!!"); a label-less gaiji is dropped.
//! Source text is also scrubbed of Private-Use-Area codepoints
//! (`sanitize_external_chars`) — they collide with the IMG sentinels below and
//! don't render anyway.
//!
//! Ordering matters: emphasis/ruby/img happen during the DOM walk; quotes + whitespace
//! run in a textual post-pass guarded by IMG_OPEN/IMG_CLOSE sentinels so they never
//! touch image alt/URL. Entities are NOT re-decoded — html5ever already did.

pub mod gaiji;
pub mod markdown;
pub mod ruby;
pub mod sanitize;

/// The fixed chapter-relative prefix for relocated images (hard spec).
pub(crate) const IMAGE_PREFIX: &str = "../../images/";
/// Default image alt text for relocated images without a caption.
pub(crate) const IMAGE_ALT: &str = "Illustration";

// Sentinels keep the textual post-pass from changing image alt text or URLs.
// Both live in the Private Use Area where gaiji codepoints also live, so source
// text is scrubbed of PUA (`sanitize_external_chars`) before it reaches `out`.
pub(crate) const IMG_OPEN: char = '\u{E000}';
pub(crate) const IMG_CLOSE: char = '\u{E001}';

pub use markdown::{
    clean_markdown, leading_image_title, leading_prose_title, xhtml_to_markdown,
    xhtml_to_markdown_for_source, xhtml_to_markdown_with_titles,
};
pub use sanitize::{is_image_only, is_image_only_with_threshold};

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn md(html: &str) -> String {
        xhtml_to_markdown(html, &HashMap::new())
    }

    #[test]
    fn br_becomes_thematic_break() {
        assert_eq!(md("a<br/>b"), "a\n\n---\n\nb");
        assert_eq!(md("a<br>b"), "a\n\n---\n\nb");
    }

    #[test]
    fn br_paragraph_spacer_becomes_one_rule() {
        // `<p><br/></p>` scene-break spacers become a single `---` divider, never a
        // literal `&nbsp;` token (which the LLM translator otherwise replicates all
        // over the output).
        let out = md("<p>a</p><p><br/></p><p>b</p>");
        assert_eq!(out, "a\n\n---\n\nb");
        assert!(!out.contains("nbsp"));
        // Several stacked spacers collapse to ONE divider, not a stack of rules.
        assert_eq!(
            md("<p>a</p><p><br/></p><p><br/></p><p>b</p>"),
            "a\n\n---\n\nb"
        );
        assert_eq!(
            md("<p>a</p><p><br/></p><p><br/></p><p><br/></p><p>b</p>"),
            "a\n\n---\n\nb"
        );
    }

    #[test]
    fn bold_variants() {
        assert_eq!(md("<b>x</b>"), "**x**");
        assert_eq!(md("<strong>x</strong>"), "**x**");
        assert_eq!(md(r#"<span class="b">x</span>"#), "**x**");
    }

    #[test]
    fn italic_variants() {
        assert_eq!(md("<i>x</i>"), "*x*");
        assert_eq!(md("<em>x</em>"), "*x*");
        assert_eq!(md(r#"<span class="em">x</span>"#), "*x*");
    }

    #[test]
    fn plain_span_is_transparent() {
        assert_eq!(md(r#"<span class="other">x</span>"#), "x");
        assert_eq!(md("<span>x</span>"), "x");
    }

    #[test]
    fn corner_quotes_to_curly() {
        assert_eq!(md("「やあ」"), "\u{201C}やあ\u{201D}");
    }

    #[test]
    fn double_corner_quotes_to_single_curly() {
        assert_eq!(md("『心の声』"), "\u{2018}心の声\u{2019}");
    }

    #[test]
    fn ruby_base_furigana() {
        assert_eq!(md("<ruby>漢<rt>かん</rt></ruby>"), "漢 (かん)");
    }

    #[test]
    fn ruby_reading_dropped_for_non_japanese_source() {
        use crate::model::SourceLanguage;
        let html = "<ruby>漢<rt>かん</rt></ruby>";
        for source in [
            SourceLanguage::English,
            SourceLanguage::German,
            SourceLanguage::Chinese,
        ] {
            assert_eq!(
                xhtml_to_markdown_for_source(html, &HashMap::new(), source),
                "漢",
                "no furigana expansion for {source:?}"
            );
        }
    }

    #[test]
    fn ruby_with_rp_and_rb() {
        // rb transparent, rp stripped.
        let html = "<ruby><rb>漢字</rb><rp>(</rp><rt>かんじ</rt><rp>)</rp></ruby>";
        assert_eq!(md(html), "漢字 (かんじ)");
    }

    #[test]
    fn img_uses_fixed_prefix_and_alt() {
        assert_eq!(
            md(r#"<img src="i001.png"/>"#),
            "![Illustration](../../images/i001.png)"
        );
    }

    #[test]
    fn img_resolves_via_map_src_key() {
        let mut map = HashMap::new();
        map.insert("../Images/a.png".to_string(), "a_1.png".to_string());
        let out = xhtml_to_markdown(r#"<img src="../Images/a.png"/>"#, &map);
        assert_eq!(out, "![Illustration](../../images/a_1.png)");
    }

    #[test]
    fn svg_image_is_rendered() {
        let map = HashMap::new();
        let out = xhtml_to_markdown(
            r#"<svg xmlns:xlink="http://www.w3.org/1999/xlink"><image xlink:href="cover.png"/></svg>"#,
            &map,
        );
        assert_eq!(out, "![Illustration](../../images/cover.png)");
        assert!(is_image_only(&out));
    }

    #[test]
    fn img_resolves_via_basename_key() {
        let mut map = HashMap::new();
        map.insert("cover.png".to_string(), "cover_2.png".to_string());
        let out = xhtml_to_markdown(r#"<img src="OEBPS/Images/cover.png"/>"#, &map);
        assert_eq!(out, "![Illustration](../../images/cover_2.png)");
    }

    #[test]
    fn img_alt_and_url_survive_quote_pass() {
        // A corner quote adjacent to an image must NOT bleed into the image md.
        let out = md(r#"「<img src="x.png"/>」"#);
        assert_eq!(out, "\u{201C}![Illustration](../../images/x.png)\u{201D}");
    }

    #[test]
    fn other_tags_stripped_text_kept() {
        assert_eq!(md(r#"<a href="x">link</a>"#), "link");
    }

    #[test]
    fn block_elements_separate_paragraphs() {
        assert_eq!(md("<p>one</p><p>two</p>"), "one\n\ntwo");
    }

    #[test]
    fn collapses_excess_blank_lines() {
        // div nesting could produce extra breaks; cap at two newlines.
        let out = md("<div>a</div><div></div><div></div><div>b</div>");
        assert_eq!(out, "a\n\nb");
    }

    #[test]
    fn does_not_redecode_entities() {
        // html5ever already decodes &amp; -> &; we must not double-process.
        assert_eq!(md("Tom &amp; Jerry"), "Tom & Jerry");
    }

    #[test]
    fn is_image_only_true_for_pure_image() {
        let m = "![Illustration](../../images/i.png)";
        assert!(is_image_only(m));
    }

    #[test]
    fn is_image_only_false_with_prose() {
        let m = "![Illustration](../../images/i.png)\n\nここに本文がある。";
        assert!(!is_image_only(m));
    }

    #[test]
    fn is_image_only_false_without_image() {
        assert!(!is_image_only("ただのテキスト"));
    }

    #[test]
    fn is_image_only_threshold_allows_small_residual() {
        let m = "![Illustration](../../images/i.png)\n*"; // 1 stray char
        assert!(!is_image_only(m)); // strict: 0 budget
        assert!(is_image_only_with_threshold(m, 2)); // tolerant
    }

    #[test]
    fn nested_emphasis() {
        assert_eq!(md("<b>a<i>b</i>c</b>"), "**a*b*c**");
    }

    #[test]
    fn intra_line_space_runs_squeezed() {
        assert_eq!(md("a    b"), "a b");
    }

    #[test]
    fn mixed_paragraph_with_ruby_and_quote() {
        let html = "<p>「<ruby>君<rt>きみ</rt></ruby>」</p>";
        assert_eq!(md(html), "\u{201C}君 (きみ)\u{201D}");
    }

    #[test]
    fn gaiji_punctuation_name_alt_maps_to_mark() {
        // Real publisher convention: alt is the punctuation NAME (感嘆符 =
        // "かんたんふ"), not the glyph. It must become "!!!", never the word.
        assert_eq!(
            md(r#"飲んでないよ<img class="gaiji" alt="かんたんふ"/>"#),
            "飲んでないよ!!!"
        );
        assert_eq!(md(r#"なに<img class="gaiji" alt="感嘆符"/>"#), "なに!!!");
    }

    #[test]
    fn gaiji_literal_glyph_alt_is_emitted_verbatim() {
        // Sibling volumes store the glyph itself in alt — emit it as-is.
        assert_eq!(md(r#"だめ<img class="gaiji" alt="!!!"/>"#), "だめ!!!");
        assert_eq!(md(r#"<img class="gaiji" alt="あ゛"/>"#), "あ゛");
        assert_eq!(md(r#"<img class="gaiji" alt="40°"/>"#), "40°");
    }

    #[test]
    fn gaiji_without_label_is_dropped() {
        // No alt/title and no name to map → emit nothing (no tofu marker), so the
        // surrounding text simply joins up.
        assert_eq!(
            md(r#"名は<img class="gaiji" src="g.png"/>った"#),
            "名はった"
        );
        assert_eq!(md(r#"名は<img id="gaiji_3" src="x.png"/>った"#), "名はった");
    }

    #[test]
    fn gaiji_detected_by_src_basename() {
        assert_eq!(
            md(r#"名は<img src="../image/gaiji-001.png" alt="彁"/>った"#),
            "名は彁った"
        );
    }

    #[test]
    fn single_glyph_alt_is_treated_as_gaiji() {
        // No gaiji marker, but a lone non-ASCII alt IS the character.
        assert_eq!(md(r#"名は<img src="x.png" alt="彁"/>った"#), "名は彁った");
    }

    #[test]
    fn gaiji_with_pua_alt_is_dropped() {
        // alt holds a raw PUA codepoint — unrenderable and hint-less, so drop it.
        assert_eq!(
            md("名は<img class=\"gaiji\" alt=\"\u{E5C0}\"/>った"),
            "名はった"
        );
    }

    #[test]
    fn ordinary_illustration_still_renders_as_image_link() {
        // Regression: a normal alt (caption, multi-char) is NOT mistaken for gaiji.
        assert_eq!(
            md(r#"<img src="i001.png" alt="挿絵1"/>"#),
            "![Illustration](../../images/i001.png)"
        );
    }

    #[test]
    fn gaiji_inside_quotes_keeps_sentence_intact() {
        assert_eq!(
            md(r#"「飲めるか<img class="gaiji" alt="かんたんふ"/>」"#),
            "\u{201C}飲めるか!!!\u{201D}"
        );
    }

    #[test]
    fn pua_in_source_text_is_dropped_not_corrupting_sentinels() {
        // A raw PUA char in prose — including the exact IMG sentinel codepoints
        // U+E000/U+E001 — is removed, so it can't derail the sentinel post-pass.
        assert_eq!(md("名\u{E000}は\u{E001}る"), "名はる");
        assert_eq!(md("名\u{F8FF}る"), "名る");
    }

    #[test]
    fn pua_in_text_does_not_eat_adjacent_image() {
        // A stray PUA char immediately before a real image must not swallow the
        // following image markdown (the bug a literal IMG_OPEN would have caused).
        // (alt is a multi-char caption, so the image stays an illustration link.)
        assert_eq!(
            md("あ\u{E000}<img src=\"i.png\" alt=\"挿絵の説明\"/>"),
            "あ![Illustration](../../images/i.png)"
        );
    }

    #[test]
    fn leading_prose_title_from_kadokawa_chapter_head() {
        let html = r#"<p class="bold mfont font-110per" id="toc-002">１　雨が降る放課後、ふたりと<ruby>山<rt>やま</rt>田<rt>だ</rt></ruby></p>"#;
        assert_eq!(
            leading_prose_title(html).as_deref(),
            Some("１ 雨が降る放課後、ふたりと山田")
        );
    }
}
