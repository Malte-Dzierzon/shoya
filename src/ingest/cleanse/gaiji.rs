//! Inline-glyph (`<img>`/`<image>`) dispatch: gaiji prose vs illustration link.

use std::collections::HashMap;

use super::sanitize::{basename, resolve_image, sanitize_external_chars};
use super::{IMAGE_ALT, IMAGE_PREFIX, IMG_CLOSE, IMG_OPEN};

/// Emit an `<img>` / SVG `<image>`: an inline gaiji becomes its substitute text
/// (see `gaiji_replacement`) as prose so the sentence stays intact; anything
/// else is a relocated illustration link wrapped in IMG sentinels.
pub(crate) fn emit_image_or_gaiji(
    el: &scraper::node::Element,
    src: &str,
    image_map: &HashMap<String, String>,
    out: &mut String,
) {
    if let Some(text) = gaiji_replacement(el, src) {
        out.push_str(&text);
        return;
    }
    let file = resolve_image(src, image_map);
    out.push(IMG_OPEN);
    out.push_str("![");
    out.push_str(IMAGE_ALT);
    out.push_str("](");
    out.push_str(IMAGE_PREFIX);
    out.push_str(&file);
    out.push(')');
    out.push(IMG_CLOSE);
}

/// The inline substitute for a gaiji glyph (see the module doc for the policy):
/// `None` = ordinary illustration (stays an image link), `Some("")` = drop it.
fn gaiji_replacement(el: &scraper::node::Element, src: &str) -> Option<String> {
    let alt = el.attr("alt").map(str::trim).filter(|s| !s.is_empty());
    if !is_gaiji_img(el, src, alt) {
        return None;
    }
    let label = alt.or_else(|| el.attr("title").map(str::trim).filter(|s| !s.is_empty()));
    let Some(label) = label else {
        return Some(String::new());
    };
    // A punctuation NAME ("かんたんふ") must become the mark, never the literal
    // word — else the translator renders "exclamation mark" as prose.
    if let Some(glyph) = punctuation_name_to_glyph(label) {
        return Some(glyph.to_string());
    }
    // Otherwise the label IS the glyph; drop any raw PUA it carries.
    Some(sanitize_external_chars(label).into_owned())
}

/// Map a punctuation-mark *name* that some publishers put in a gaiji `alt`
/// (e.g. "かんたんふ" = 感嘆符) to the actual mark. Safe because it is only
/// reached for detected gaiji, so the label is a mark name, not prose. The
/// exclamation glyph these books ship is a triple "!!!". Extend as needed.
fn punctuation_name_to_glyph(label: &str) -> Option<&'static str> {
    match label {
        "かんたんふ" | "かんたんぷ" | "感嘆符" | "感歎符" => Some("!!!"),
        "ぎもんふ" | "ぎもんぷ" | "疑問符" => Some("?"),
        "かんたんふぎもんふ" | "感嘆符疑問符" => Some("!?"),
        _ => None,
    }
}

/// A gaiji image carries an explicit `gaiji` marker on its class/id/filename, or
/// an `alt` that is a single non-ASCII glyph (the character itself, not a caption).
fn is_gaiji_img(el: &scraper::node::Element, src: &str, alt: Option<&str>) -> bool {
    fn has_gaiji_token(s: &str) -> bool {
        s.to_ascii_lowercase().contains("gaiji")
    }
    if el
        .attr("class")
        .is_some_and(|c| c.split_whitespace().any(has_gaiji_token))
    {
        return true;
    }
    if el.attr("id").is_some_and(has_gaiji_token) {
        return true;
    }
    if has_gaiji_token(basename(src)) {
        return true;
    }
    if let Some(a) = alt {
        let mut chars = a.chars();
        if let (Some(c), None) = (chars.next(), chars.next()) {
            return !c.is_ascii();
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    #[test]
    fn gaiji_img_with_glyph_alt_becomes_prose() {
        assert_eq!(
            crate::cleanse::xhtml_to_markdown(
                "<p><img src=\"gaiji.png\" alt=\"あ\"></p>",
                &HashMap::new()
            ),
            "あ"
        );
    }
}
