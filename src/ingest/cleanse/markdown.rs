//! DOM walk: XHTML/HTML -> Markdown blocks (emphasis, breaks, images, ruby dispatch).

use std::collections::HashMap;
use std::sync::LazyLock;

use ego_tree::NodeRef;
use scraper::Html;
use scraper::node::Node;

use super::gaiji::emit_image_or_gaiji;
use super::ruby::render_ruby;
use super::sanitize::{post_process, push_sanitized, sanitize_external_chars};

/// Block-level HTML elements: each forces a paragraph break in the output.
fn is_block(tag: &str) -> bool {
    matches!(
        tag,
        "p" | "div"
            | "section"
            | "article"
            | "header"
            | "footer"
            | "aside"
            | "nav"
            | "blockquote"
            | "ul"
            | "ol"
            | "li"
            | "dl"
            | "dt"
            | "dd"
            | "table"
            | "tr"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "figure"
            | "figcaption"
            | "hr"
            | "pre"
    )
}

/// Convert an XHTML/HTML fragment into clean Markdown per the honya cleanse rules.
pub fn xhtml_to_markdown(html: &str, image_map: &HashMap<String, String>) -> String {
    xhtml_to_markdown_for_source(html, image_map, crate::model::SourceLanguage::Japanese)
}

/// [`xhtml_to_markdown`], with furigana expansion gated on the source language:
/// `<ruby>` base text keeps its `(furigana)` reading only for Japanese sources.
pub fn xhtml_to_markdown_for_source(
    html: &str,
    image_map: &HashMap<String, String>,
    source: crate::model::SourceLanguage,
) -> String {
    xhtml_to_markdown_with_titles(html, image_map, source).0
}

/// Single-parse entry point: `(markdown, leading_image_title, leading_prose_title)`
/// from one fragment parse, for callers that need all three (the import paths
/// previously parsed the same document up to three times).
pub fn xhtml_to_markdown_with_titles(
    html: &str,
    image_map: &HashMap<String, String>,
    source: crate::model::SourceLanguage,
) -> (String, Option<String>, Option<String>) {
    let doc = Html::parse_fragment(html);
    let image_title = leading_image_title_of(&doc);
    let prose_title = leading_prose_title_of(&doc);
    let mut out = String::with_capacity(html.len());
    walk(doc.tree.root(), image_map, &mut out, source);
    (post_process(&out), image_title, prose_title)
}

pub fn leading_image_title(html: &str) -> Option<String> {
    leading_image_title_of(&Html::parse_fragment(html))
}

fn leading_image_title_of(doc: &Html) -> Option<String> {
    match first_visible_content(doc.tree.root()) {
        VisibleContent::Image(label) => label,
        VisibleContent::Text | VisibleContent::None => None,
    }
}

/// Kadokawa/MF-style chapter heads: `<p id="toc-…" class="bold mfont …">Title</p>`.
pub fn leading_prose_title(html: &str) -> Option<String> {
    leading_prose_title_of(&Html::parse_fragment(html))
}

fn leading_prose_title_of(doc: &Html) -> Option<String> {
    static SELECTOR: LazyLock<scraper::Selector> = LazyLock::new(|| {
        scraper::Selector::parse("p[id^=\"toc-\"], p.bold.mfont, p.mfont.bold")
            .expect("static selector")
    });
    let p = doc.select(&SELECTOR).next()?;
    let mut raw = String::new();
    collect_title_text(*p, &mut raw);
    let title = sanitize_external_chars(&raw)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    (!title.is_empty()).then_some(title)
}

fn collect_title_text(node: NodeRef<'_, Node>, out: &mut String) {
    match node.value() {
        Node::Text(text) => out.push_str(text),
        Node::Element(el) => match el.name() {
            "rt" | "rp" => {}
            "ruby" => {
                for child in node.children() {
                    match child.value() {
                        Node::Text(text) => out.push_str(text),
                        Node::Element(el) if el.name() != "rt" && el.name() != "rp" => {
                            collect_title_text(child, out);
                        }
                        _ => {}
                    }
                }
            }
            _ => {
                for child in node.children() {
                    collect_title_text(child, out);
                }
            }
        },
        _ => {
            for child in node.children() {
                collect_title_text(child, out);
            }
        }
    }
}

/// Apply honya's quote, external-glyph, and whitespace cleanup to Markdown that
/// came from another converter such as MarkItDown.
pub fn clean_markdown(markdown: &str) -> String {
    post_process(&sanitize_external_chars(markdown))
}

enum VisibleContent {
    None,
    Text,
    Image(Option<String>),
}

fn first_visible_content(node: NodeRef<'_, Node>) -> VisibleContent {
    match node.value() {
        Node::Text(text) => {
            if text.trim().is_empty() {
                VisibleContent::None
            } else {
                VisibleContent::Text
            }
        }
        Node::Element(el) => match el.name() {
            "head" | "script" | "style" | "title" | "br" => VisibleContent::None,
            "img" | "image" => VisibleContent::Image(image_title(el)),
            _ => first_visible_child(node),
        },
        _ => first_visible_child(node),
    }
}

fn first_visible_child(node: NodeRef<'_, Node>) -> VisibleContent {
    for child in node.children() {
        match first_visible_content(child) {
            VisibleContent::None => {}
            found => return found,
        }
    }
    VisibleContent::None
}

fn image_title(el: &scraper::node::Element) -> Option<String> {
    let label = el
        .attr("alt")
        .or_else(|| el.attr("title"))
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let title = sanitize_external_chars(label)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    (!title.is_empty()).then_some(title)
}

/// Recursively render a node and its subtree into `out`.
pub(crate) fn walk(
    node: NodeRef<'_, Node>,
    image_map: &HashMap<String, String>,
    out: &mut String,
    source: crate::model::SourceLanguage,
) {
    match node.value() {
        Node::Text(text) => {
            push_sanitized(out, text);
        }
        Node::Element(el) => {
            let tag = el.name();
            match tag {
                // Script/style text must never leak into the markdown.
                "head" | "script" | "style" | "title" => {}
                "br" => {
                    // Scene-break divider. Light novels use empty <p><br></p> paragraphs
                    // (often stacked) as vertical scene gaps; render each as a Markdown
                    // thematic break `---`, emitted block-level so it always parses as a
                    // rule. A run of them collapses to a single rule in post_process. This
                    // leaves no inline token for the LLM translator to over-replicate.
                    ensure_block_break(out);
                    out.push_str("---");
                    ensure_block_break(out);
                }
                "img" => {
                    let src = el.attr("src").unwrap_or("");
                    emit_image_or_gaiji(el, src, image_map, out);
                }
                // SVG href may be namespaced, so match "href" or ":href".
                "image" => {
                    let src = el
                        .attrs()
                        .find(|(k, _)| *k == "href" || k.ends_with(":href"))
                        .map(|(_, v)| v)
                        .unwrap_or("");
                    emit_image_or_gaiji(el, src, image_map, out);
                }
                "b" | "strong" => {
                    out.push_str("**");
                    walk_children(node, image_map, out, source);
                    out.push_str("**");
                }
                "i" | "em" => {
                    out.push('*');
                    walk_children(node, image_map, out, source);
                    out.push('*');
                }
                "span" => match span_emphasis(el) {
                    SpanEmphasis::Bold => {
                        out.push_str("**");
                        walk_children(node, image_map, out, source);
                        out.push_str("**");
                    }
                    SpanEmphasis::Italic => {
                        out.push('*');
                        walk_children(node, image_map, out, source);
                        out.push('*');
                    }
                    SpanEmphasis::None => walk_children(node, image_map, out, source),
                },
                "ruby" => {
                    render_ruby(node, image_map, out, source);
                }
                // Loose rt/rp outside a <ruby>: ignore quietly.
                "rt" | "rp" => {}
                _ => {
                    // Transparent; block elements still separate paragraphs.
                    if is_block(tag) {
                        ensure_block_break(out);
                        walk_children(node, image_map, out, source);
                        ensure_block_break(out);
                    } else {
                        walk_children(node, image_map, out, source);
                    }
                }
            }
        }
        _ => walk_children(node, image_map, out, source),
    }
}

pub(crate) fn walk_children(
    node: NodeRef<'_, Node>,
    image_map: &HashMap<String, String>,
    out: &mut String,
    source: crate::model::SourceLanguage,
) {
    for child in node.children() {
        walk(child, image_map, out, source);
    }
}
enum SpanEmphasis {
    Bold,
    Italic,
    None,
}

/// Classify a `<span>` by its `class` tokens: "b" => bold, "em" => italic.
fn span_emphasis(el: &scraper::node::Element) -> SpanEmphasis {
    if let Some(class) = el.attr("class") {
        for tok in class.split_whitespace() {
            match tok {
                "b" => return SpanEmphasis::Bold,
                "em" => return SpanEmphasis::Italic,
                _ => {}
            }
        }
    }
    SpanEmphasis::None
}

/// Ensure the output ends with exactly a paragraph break (two newlines), without
/// piling up blank lines (the final collapse pass will tidy anything remaining).
fn ensure_block_break(out: &mut String) {
    if out.is_empty() {
        return;
    }
    if !out.ends_with('\n') {
        out.push('\n');
    }
    if !out.ends_with("\n\n") {
        out.push('\n');
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn para_renders_as_plain_text() {
        assert_eq!(xhtml_to_markdown("<p>hi</p>", &HashMap::new()), "hi");
    }
}
