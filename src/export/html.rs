//! Render block IR to EPUB XHTML body fragments. Missing images degrade to alt text
//! so every `<img>` references a manifested file.

use std::collections::HashSet;

use super::blocks::{Block, Inline};

/// Escape text for XML element content.
pub fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
    out
}

/// Escape text for an XML attribute value (adds quote escaping).
pub fn esc_attr(s: &str) -> String {
    esc(s).replace('"', "&quot;")
}

/// Render block IR to an XHTML body fragment.
// Kept as the language-neutral entry point (tests); production paths use
// [`blocks_to_xhtml_lang`].
#[allow(dead_code)]
pub fn blocks_to_xhtml(blocks: &[Block], img_prefix: &str, embedded: &HashSet<String>) -> String {
    blocks_to_xhtml_lang(blocks, img_prefix, embedded, "")
}

/// [`blocks_to_xhtml`] with book typography: for German targets text runs
/// get German quotes and dashes. Alt text keeps ASCII quotes on purpose — it
/// also feeds the `<img alt="…">` attribute, which must stay untouched.
pub fn blocks_to_xhtml_lang(
    blocks: &[Block],
    img_prefix: &str,
    embedded: &HashSet<String>,
    lang: &str,
) -> String {
    let mut out = String::new();
    for block in blocks {
        match block {
            Block::Heading { level, spans } => {
                let lvl = (*level).clamp(1, 6);
                out.push_str(&format!(
                    "<h{lvl}>{}</h{lvl}>\n",
                    inlines_to_xhtml_lang(spans, img_prefix, embedded, lang)
                ));
            }
            Block::Para(spans) => {
                out.push_str(&format!(
                    "<p>{}</p>\n",
                    inlines_to_xhtml_lang(spans, img_prefix, embedded, lang)
                ));
            }
            Block::Image { alt, file } => {
                out.push_str(&format!(
                    "<p class=\"illus\">{}</p>\n",
                    image_or_caption_lang(alt, file, img_prefix, embedded, lang)
                ));
            }
            Block::Rule => out.push_str("<hr/>\n"),
        }
    }
    out
}

fn inlines_to_xhtml_lang(
    spans: &[Inline],
    img_prefix: &str,
    embedded: &HashSet<String>,
    lang: &str,
) -> String {
    use crate::epub::patch::localize_plain;
    let mut out = String::new();
    for span in spans {
        match span {
            Inline::Text(t) => out.push_str(&esc(&localize_plain(t, lang))),
            Inline::Bold(inner) => out.push_str(&format!(
                "<strong>{}</strong>",
                inlines_to_xhtml_lang(inner, img_prefix, embedded, lang)
            )),
            Inline::Italic(inner) => out.push_str(&format!(
                "<em>{}</em>",
                inlines_to_xhtml_lang(inner, img_prefix, embedded, lang)
            )),
            Inline::Image { alt, file } => {
                out.push_str(&image_or_caption_lang(alt, file, img_prefix, embedded, lang))
            }
        }
    }
    out
}

fn image_or_caption_lang(
    alt: &str,
    file: &str,
    img_prefix: &str,
    embedded: &HashSet<String>,
    lang: &str,
) -> String {
    use crate::epub::patch::localize_plain;
    if embedded.contains(file) {
        format!(
            "<img src=\"{}{}\" alt=\"{}\"/>",
            img_prefix,
            esc_attr(file),
            esc_attr(alt)
        )
    } else if alt.is_empty() {
        String::new()
    } else {
        esc(&localize_plain(alt, lang))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::blocks::parse_blocks;

    fn embedded(files: &[&str]) -> HashSet<String> {
        files.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn renders_subset_and_escapes() {
        let md = "# A & B\n\nfoo **bold** <x> *it*\n\n---";
        let html = blocks_to_xhtml(&parse_blocks(md), "images/", &embedded(&[]));
        assert!(html.contains("<h1>A &amp; B</h1>"));
        assert!(html.contains("<strong>bold</strong>"));
        assert!(html.contains("&lt;x&gt;"));
        assert!(html.contains("<em>it</em>"));
        assert!(html.contains("<hr/>"));
    }

    #[test]
    fn image_emitted_only_when_embedded() {
        let md = "![cap](../../images/p.png)";
        let blocks = parse_blocks(md);
        let yes = blocks_to_xhtml(&blocks, "images/", &embedded(&["p.png"]));
        assert!(yes.contains("<img src=\"images/p.png\" alt=\"cap\"/>"));
        let no = blocks_to_xhtml(&blocks, "images/", &embedded(&[]));
        assert!(!no.contains("<img"));
        assert!(no.contains("cap"));
    }

    #[test]
    fn german_typography_hits_text_not_attributes() {
        let md = "Er sagte \"Hallo\" -- ok\n\n![sag \"hi\"](../../images/p.png)";
        let blocks = parse_blocks(md);
        let de = blocks_to_xhtml_lang(&blocks, "images/", &embedded(&["p.png"]), "de");
        assert!(de.contains("„Hallo“ — ok"), "{de}");
        // `alt` doubles as an attribute value: ASCII quotes stay escaped there.
        assert!(de.contains("alt=\"sag &quot;hi&quot;\""), "{de}");
        let th = blocks_to_xhtml_lang(&blocks, "images/", &embedded(&["p.png"]), "th");
        assert!(th.contains("\"Hallo\" -- ok"), "{th}");
    }
}
