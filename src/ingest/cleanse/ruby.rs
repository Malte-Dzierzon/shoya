//! `<ruby>` handling: base text + optional furigana reading.

use std::collections::HashMap;

use ego_tree::NodeRef;
use scraper::node::Node;

use super::markdown::{walk, walk_children};
use super::sanitize::push_sanitized;

/// Render `<ruby>`: base text followed by " (furigana)". `<rb>` is transparent,
/// `<rp>` (parenthesis fallbacks) are dropped, `<rt>` is the annotation.
pub(crate) fn render_ruby(
    node: NodeRef<'_, Node>,
    image_map: &HashMap<String, String>,
    out: &mut String,
    source: crate::model::SourceLanguage,
) {
    let mut base = String::new();
    let mut furigana = String::new();

    collect_ruby(node, image_map, &mut base, &mut furigana);

    let base = base.trim();
    let furigana = furigana.trim();
    out.push_str(base);
    // Furigana readings are a Japanese-source convention; other sources keep
    // the base text alone so no spurious `(reading)` leaks into the markdown.
    if !furigana.is_empty() && source.is_japanese() {
        out.push_str(" (");
        out.push_str(furigana);
        out.push(')');
    }
}

/// Split a ruby subtree's content into base text and furigana (rt) text.
fn collect_ruby(
    node: NodeRef<'_, Node>,
    image_map: &HashMap<String, String>,
    base: &mut String,
    furigana: &mut String,
) {
    for child in node.children() {
        match child.value() {
            Node::Text(t) => push_sanitized(base, t),
            Node::Element(el) => match el.name() {
                "rt" => {
                    let mut sub = String::new();
                    // Collect-only: the keep/drop decision happens in `render_ruby`.
                    walk_children(
                        child,
                        image_map,
                        &mut sub,
                        crate::model::SourceLanguage::Japanese,
                    );
                    furigana.push_str(&sub);
                }
                // rp: parenthesis fallback for non-ruby readers, dropped entirely.
                "rp" => {}
                // rb: transparent base container.
                "rb" => {
                    collect_ruby(child, image_map, base, furigana);
                }
                _ => {
                    // Collect-only (see above).
                    walk(
                        child,
                        image_map,
                        base,
                        crate::model::SourceLanguage::Japanese,
                    );
                }
            },
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    #[test]
    fn ruby_keeps_furigana_for_japanese_source() {
        assert_eq!(
            crate::cleanse::xhtml_to_markdown("<ruby>漢<rt>かん</rt></ruby>", &HashMap::new()),
            "漢 (かん)"
        );
    }
}
