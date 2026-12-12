//! Faithful-export XHTML patching for Path A (original.epub copy).
//!
//! Maps translated markdown blocks onto the original chapter XHTML's text
//! containers in document order, without touching the archive layout.
mod inline;
mod title;
#[allow(unused_imports)] // test-only names also resolve here
pub use self::inline::{
    escape_xml, escape_xml_inner, german_typography, is_german_target, is_media_inner,
    localize_plain, markdown_inline_to_xml_lang, patch_xhtml,
    set_html_lang, set_xhtml_title, split_markdown_blocks, strip_review_markers,
    tag_end_in_quotes,
};
#[allow(unused_imports)] // test-only names also resolve here
pub use self::title::{
    OpfManifestItem, container_opf_path, opf_has_cover_image, opf_manifest_items, set_opf_language,
    update_nav_xhtml, update_ncx,
};
#[allow(unused_imports)] // used only under cfg(test)
use std::collections::BTreeMap;
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_bold_italic_escaped() {
        let xml = markdown_inline_to_xml_lang("a **fett** und *kursiv* <x>", "");
        assert!(xml.contains("<strong>fett</strong>"), "{xml}");
        assert!(xml.contains("<em>kursiv</em>"), "{xml}");
        assert!(xml.contains("&lt;x&gt;"), "{xml}");
    }

    #[test]
    fn markers_stripped() {
        let xml = markdown_inline_to_xml_lang("text [REVIEW NEEDED] done", "");
        assert!(!xml.contains("REVIEW"), "{xml}");
        let xml = markdown_inline_to_xml_lang("text [ÜBERPRÜFUNG ERFORDERLICH] done", "");
        assert!(!xml.contains("BERPR"), "{xml}");
    }

    #[test]
    fn more_blocks_clone_p() {
        let orig = "<html><body><p class=\"a\">alt</p></body></html>";
        let out = patch_xhtml(orig, &["eins".into(), "zwei".into()], "de");
        assert_eq!(out.matches("<p class=\"a\">").count(), 2, "{out}");
        assert!(out.contains("zwei"), "{out}");
    }

    #[test]
    fn fewer_blocks_drop_prose_keep_img() {
        let orig = "<html><body><p>alt1</p><p><img src=\"a.png\"/></p><p>alt3</p></body></html>";
        let out = patch_xhtml(orig, &["neu".into()], "de");
        assert!(out.contains("neu"), "{out}");
        assert!(out.contains("<img"), "{out}");
        assert!(!out.contains("alt3"), "{out}");
    }

    #[test]
    fn sets_html_lang() {
        let out = set_html_lang("<html xmlns=\"x\"><body/></html>", "en");
        assert!(out.contains("lang=\"en\""), "{out}");
        assert!(out.contains("xml:lang=\"en\""), "{out}");
    }

    #[test]
    fn opf_language_only_touches_dc() {
        let opf = "<package><metadata><dc:language>ja</dc:language></metadata><manifest><item properties=\"cover-image\"/></manifest></package>";
        let out = set_opf_language(opf, "de");
        assert!(out.contains("<dc:language>de</dc:language>"), "{out}");
        assert!(opf_has_cover_image(&out));
    }

    #[test]
    fn nav_text_updated_href_kept() {
        let nav = "<nav><a href=\"Text/ch1.xhtml\">旧題</a></nav>";
        let mut m = BTreeMap::new();
        m.insert("OEBPS/Text/ch1.xhtml".into(), "Neuer Titel".into());
        let out = update_nav_xhtml(nav, &m);
        assert!(out.contains("href=\"Text/ch1.xhtml\""), "{out}");
        assert!(out.contains("Neuer Titel"), "{out}");
        assert!(!out.contains("旧題"), "{out}");
    }

    #[test]
    fn ncx_text_updated_src_kept() {
        let ncx = "<ncx><content src=\"Text/ch1.xhtml\"/><text>旧題</text></ncx>";
        let mut m = BTreeMap::new();
        m.insert("OEBPS/Text/ch1.xhtml".into(), "Neu".into());
        let out = update_ncx(ncx, &m);
        assert!(out.contains("src=\"Text/ch1.xhtml\""), "{out}");
        assert!(out.contains(">Neu<"), "{out}");
    }

    #[test]
    fn german_quotes_and_dashes_converted() {
        let out = german_typography("Er sagte \"Hallo\" -- und 'Tschüss' ging.");
        assert!(out.contains("„Hallo“"), "{out}");
        assert!(out.contains("—"), "{out}");
        assert!(!out.contains("--"), "{out}");
        assert!(out.contains("‚Tschüss‘"), "{out}");
    }

    #[test]
    fn german_typography_nested_and_sequential_quotes() {
        let out = german_typography("\"eins\" und \"zwei\"");
        assert_eq!(out, "„eins“ und „zwei“", "{out}");
    }

    #[test]
    fn german_typography_keeps_apostrophes_and_skips_urls() {
        let out = german_typography("geht's gut, siehe https://a--b.de/x und www.c--d.de/y");
        assert!(out.contains("geht's"), "{out}");
        assert!(out.contains("https://a--b.de/x"), "{out}");
        assert!(out.contains("www.c--d.de/y"), "{out}");
    }

    #[test]
    fn german_typography_idempotent() {
        let once = german_typography("Er sagte \"Hallo\" -- wirklich.");
        let twice = german_typography(&once);
        assert_eq!(once, twice, "{once}");
    }

    #[test]
    fn typography_german_target_only() {
        assert_eq!(localize_plain("\"Hi\" -- ok", "th"), "\"Hi\" -- ok");
        assert_eq!(localize_plain("\"Hi\" -- ok", "en"), "\"Hi\" -- ok");
        assert!(localize_plain("\"Hi\" -- ok", "de").contains("„Hi“"));
        assert!(localize_plain("\"Hi\" -- ok", "de-DE").contains("„Hi“"));
    }

    #[test]
    fn patch_xhtml_typography_only_inside_text_nodes() {
        let orig = "<html><head><title>t</title></head><body>\
            <p class=\"a--b\" data-x=\"say &quot;hi&quot;\" data-href=\"p--q.xhtml\">alt</p>\
            <style>.a--b { content: \"x\"; }</style>\
            </body></html>";
        let out = patch_xhtml(
            orig,
            &["Er sagte \"Hallo\" -- ok, siehe https://a--b.de/x".into()],
            "de",
        );
        assert!(out.contains("„Hallo“"), "{out}");
        assert!(out.contains("—"), "{out}");
        assert!(out.contains("https://a--b.de/x"), "{out}");
        assert!(out.contains("class=\"a--b\""), "{out}");
        assert!(out.contains("data-href=\"p--q.xhtml\""), "{out}");
        assert!(out.contains(".a--b { content: \"x\"; }"), "{out}");
        assert!(out.contains("say &quot;hi&quot;"), "{out}");
    }

    #[test]
    fn patch_xhtml_no_typography_for_other_languages() {
        let orig = "<html><body><p>alt</p></body></html>";
        let out = patch_xhtml(orig, &["Er sagte \"Hallo\" -- ok".into()], "th");
        assert!(out.contains("&quot;Hallo&quot; -- ok"), "{out}");
    }

    #[test]
    fn set_xhtml_title_replaces_and_localizes() {
        let xml = "<html><head><title>Old &amp; stuff</title></head><body><p id=\"keep\">x</p></body></html>";
        let out = set_xhtml_title(xml, "Kapitel \"Eins\" -- Anfang", "de");
        assert!(
            out.contains("<title>Kapitel „Eins“ — Anfang</title>"),
            "{out}"
        );
        assert!(out.contains("<p id=\"keep\">"), "{out}");
        let out_en = set_xhtml_title(xml, "Chapter \"One\" -- start", "en");
        assert!(
            out_en.contains("<title>Chapter &quot;One&quot; -- start</title>"),
            "{out_en}"
        );
    }

    #[test]
    fn set_xhtml_title_missing_element_leaves_xml_alone() {
        let xml = "<html><body><p>x</p></body></html>";
        assert_eq!(set_xhtml_title(xml, "Neu", "de"), xml);
    }
}
