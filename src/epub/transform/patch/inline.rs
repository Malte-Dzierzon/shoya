//! patch/inline — split from patch.rs.

use crate::cleanse::sanitize::contains_ascii_ci;
use crate::model::{LanguageCode, MorphologyKind, profile_for};
/// Strip `[REVIEW NEEDED]` / `[ÜBERPRÜFUNG ERFORDERLICH]` markers inline.
pub fn strip_review_markers(s: &str) -> String {
    s.replace("[REVIEW NEEDED]", "")
        .replace("[ÜBERPRÜFUNG ERFORDERLICH]", "")
        .replace("[REVIEW-NEEDED]", "")
}

/// Shared XML escaper: `&<>` always, `"` only when `quotes` holds.
/// [`escape_xml`] passes `true`; content-only callers pass `false`.
pub fn escape_xml_inner(s: &str, quotes: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if quotes => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

/// Escape `&<>"` for XML text content.
pub fn escape_xml(s: &str) -> String {
    escape_xml_inner(s, true)
}

/// True for German book targets: `lang` parses to a code whose profile has
/// German morphology (`de`, `de-DE`, …); typography and title localization
/// below apply only then, never to other languages. Unparseable codes are
/// not German targets.
pub fn is_german_target(lang: &str) -> bool {
    LanguageCode::new(lang)
        .is_ok_and(|code| profile_for(&code).morphology == MorphologyKind::German)
}

/// German book typography for plain text (never markup): ASCII `"` runs
/// alternate `„`/`"`, ASCII `'` runs alternate `‚`/`'` (a `'` between word
/// characters is an apostrophe and stays), and `--` becomes `—`.
/// URL-like spans (`http://…`, `https://…`, `www.…` to whitespace) pass
/// through untouched; output contains no convertible ASCII left, so the
/// function is idempotent.
pub fn german_typography(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut double_open = true;
    let mut single_open = true;
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '-' && chars.get(i + 1) == Some(&'-') {
            out.push('—');
            i += 2;
            continue;
        }
        if s_starts_url(&chars, i) {
            while i < chars.len() && !chars[i].is_whitespace() {
                out.push(chars[i]);
                i += 1;
            }
            continue;
        }
        match chars[i] {
            '"' => {
                out.push(if double_open { '„' } else { '“' });
                double_open = !double_open;
                i += 1;
            }
            '\'' => {
                let prev_word = i > 0 && is_word_char(chars[i - 1]);
                let next_word = chars.get(i + 1).is_some_and(|c| is_word_char(*c));
                if prev_word && next_word {
                    out.push('\'');
                } else {
                    out.push(if single_open { '‚' } else { '‘' });
                    single_open = !single_open;
                }
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric()
}

const URL_PREFIXES: &[&[char]] = &[
    &['h', 't', 't', 'p', ':', '/', '/'],
    &['h', 't', 't', 'p', 's', ':', '/', '/'],
    &['w', 'w', 'w', '.'],
];

fn s_starts_url(chars: &[char], i: usize) -> bool {
    URL_PREFIXES.iter().any(|p| chars[i..].starts_with(p))
}

/// Plain-text localization: German typography for German targets, identity
/// otherwise. Apply to text content before XML-escaping, never to markup.
pub fn localize_plain(s: &str, lang: &str) -> String {
    if is_german_target(lang) {
        german_typography(s)
    } else {
        s.to_string()
    }
}

/// Replace `![alt](url)` spans with their alt text so no new `<img>` is
/// injected on the faithful path (original images stay untouched).
fn image_spans_to_alt(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(open) = rest.find("![") {
        out.push_str(&rest[..open]);
        let after = &rest[open + 2..];
        match (after.find(']'), after.find(')')) {
            (Some(cb), Some(cp)) if cb < cp => {
                out.push_str(&after[..cb]);
                rest = &after[cp + 1..];
            }
            _ => {
                out.push_str(&rest[open..]);
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Minimal `**bold**` → `<strong>`, `*italic*` → `<em>` with XML-escaping, with
/// text runs (never the `<strong>`/`<em>` tags or attributes) get German
/// quotes and dashes via [`localize_plain`] before escaping.
pub fn markdown_inline_to_xml_lang(s: &str, lang: &str) -> String {
    let s = image_spans_to_alt(&strip_review_markers(s));
    let bytes: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut buf = String::new();
    let mut i = 0;
    let flush = |buf: &mut String, out: &mut String| {
        out.push_str(&escape_xml(&localize_plain(buf, lang)));
        buf.clear();
    };
    while i < bytes.len() {
        if bytes[i] == '*' && bytes.get(i + 1) == Some(&'*') {
            if let Some(end) = find_close(&bytes, i + 2, true) {
                flush(&mut buf, &mut out);
                let inner: String = bytes[i + 2..end].iter().collect();
                out.push_str("<strong>");
                out.push_str(&escape_xml(&localize_plain(inner.trim(), lang)));
                out.push_str("</strong>");
                i = end + 2;
                continue;
            }
            buf.push_str("**");
            i += 2;
        } else if bytes[i] == '*' {
            if let Some(end) = find_close(&bytes, i + 1, false) {
                flush(&mut buf, &mut out);
                let inner: String = bytes[i + 1..end].iter().collect();
                out.push_str("<em>");
                out.push_str(&escape_xml(&localize_plain(inner.trim(), lang)));
                out.push_str("</em>");
                i = end + 1;
                continue;
            }
            buf.push('*');
            i += 1;
        } else {
            buf.push(bytes[i]);
            i += 1;
        }
    }
    flush(&mut buf, &mut out);
    out
}

fn find_close(chars: &[char], from: usize, double: bool) -> Option<usize> {
    let mut i = from;
    while i < chars.len() {
        if double {
            if chars[i] == '*' && chars.get(i + 1) == Some(&'*') {
                return Some(i);
            }
            i += 1;
        } else {
            if chars[i] == '*' && chars.get(i + 1) != Some(&'*') && i > from {
                return Some(i);
            }
            i += 1;
        }
    }
    None
}

/// Split translated markdown into paragraph blocks. Drops rule lines and
/// image-only wrappers are reduced to alt text by the inline renderer.
pub fn split_markdown_blocks(md: &str) -> Vec<String> {
    let cleaned = strip_review_markers(md);
    let mut blocks = Vec::new();
    for para in cleaned.split("\n\n") {
        let t = para.trim();
        if t.is_empty() {
            continue;
        }
        if t == "---" || t == "***" || t == "___" {
            continue;
        }
        let mut lines = Vec::new();
        for line in t.lines() {
            let lt = line.trim();
            if lt.is_empty() || lt == "---" || lt == "***" || lt == "___" {
                continue;
            }
            let stripped = lt.trim_start_matches('#').trim();
            lines.push(stripped.to_string());
        }
        let joined = lines.join(" ").trim().to_string();
        if !joined.is_empty() {
            blocks.push(joined);
        }
    }
    blocks
}

fn is_container_tag(tag: &str) -> bool {
    matches!(
        tag,
        "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "li" | "blockquote"
    )
}

pub fn is_media_inner(inner: &str) -> bool {
    [
        "<img", "<figure", "<hr", "<svg", "<image", "<audio", "<video",
    ]
    .iter()
    .any(|needle| contains_ascii_ci(inner, needle))
}

/// Index of the `>` ending the tag that starts at `from`, skipping quoted
/// attribute values; `None` when the tag never closes.
pub fn tag_end_in_quotes(bytes: &[u8], from: usize) -> Option<usize> {
    let mut in_quote = None::<u8>;
    let mut k = from;
    while k < bytes.len() {
        let c = bytes[k];
        match in_quote {
            Some(q) => {
                if c == q {
                    in_quote = None;
                }
            }
            None if c == b'"' || c == b'\'' => in_quote = Some(c),
            None if c == b'>' => return Some(k),
            None => {}
        }
        k += 1;
    }
    None
}

struct Container {
    open_start: usize,
    open_end: usize,
    tag: String,
    attrs: String,
    close_start: usize,
    close_end: usize,
}

fn find_containers(xhtml: &str) -> Vec<Container> {
    let lower = xhtml.to_ascii_lowercase();
    let mut out = Vec::new();
    let b = xhtml.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'<' {
            i += 1;
            continue;
        }
        if b.get(i + 1) == Some(&b'/') || b.get(i + 1) == Some(&b'!') || b.get(i + 1) == Some(&b'?')
        {
            i += 1;
            continue;
        }
        let mut j = i + 1;
        while j < b.len() && (b[j].is_ascii_alphanumeric()) {
            j += 1;
        }
        let tag = xhtml[i + 1..j].to_ascii_lowercase();
        if !is_container_tag(&tag) {
            i = j;
            continue;
        }
        let Some(k) = tag_end_in_quotes(b, j) else {
            break;
        };
        let open_end = k + 1;
        let attrs = xhtml[j..k].to_string();
        let close_tag = format!("</{}>", tag);
        let Some(rel) = lower[open_end..].find(&close_tag) else {
            i = open_end;
            continue;
        };
        let close_start = open_end + rel;
        let close_end = close_start + close_tag.len();
        out.push(Container {
            open_start: i,
            open_end,
            tag,
            attrs,
            close_start,
            close_end,
        });
        i = close_end;
    }
    out
}

/// Patch chapter XHTML: map `blocks` onto text containers in document order.
/// More blocks than containers → clone previous `<p>` attrs for extras.
/// Fewer → surplus prose containers are dropped, media ones kept untouched.
pub fn patch_xhtml(original: &str, blocks: &[String], lang: &str) -> String {
    let containers = find_containers(original);
    if containers.is_empty() {
        return set_html_lang(original, lang);
    }
    let rendered: Vec<String> = blocks
        .iter()
        .map(|b| markdown_inline_to_xml_lang(b, lang))
        .collect();
    let mut result = String::with_capacity(original.len() + 1024);
    let mut last = 0;
    let n = containers.len().min(rendered.len());
    for (idx, c) in containers.iter().enumerate() {
        if idx < n {
            result.push_str(&original[last..c.open_end]);
            result.push_str(&rendered[idx]);
            result.push_str(&original[c.close_start..c.close_end]);
            last = c.close_end;
        } else if idx >= rendered.len() {
            let inner = &original[c.open_end..c.close_start];
            if is_media_inner(inner) {
                result.push_str(&original[last..c.close_end]);
            } else {
                result.push_str(&original[last..c.open_start]);
            }
            last = c.close_end;
        } else {
            result.push_str(&original[last..c.close_end]);
            last = c.close_end;
        }
    }
    if rendered.len() > containers.len() {
        let last_p_attrs = containers
            .iter()
            .rev()
            .find(|c| c.tag == "p")
            .map(|c| c.attrs.clone())
            .or_else(|| containers.last().map(|c| c.attrs.clone()))
            .unwrap_or_default();
        // Extras go before </body> (else </html>), never past the root end
        // tag, so the patched chapter stays well-formed XML.
        let tail = &original[last..];
        let lower = tail.to_ascii_lowercase();
        let cut = lower
            .rfind("</body>")
            .or_else(|| lower.rfind("</html>"))
            .unwrap_or(tail.len());
        result.push_str(&tail[..cut]);
        for extra in &rendered[containers.len()..] {
            result.push_str(&format!("<p{last_p_attrs}>{extra}</p>"));
        }
        result.push_str(&tail[cut..]);
        last = original.len();
    }
    result.push_str(&original[last..]);
    set_html_lang(&result, lang)
}

/// Set `lang` + `xml:lang` on the `<html>` element, preserving other attrs.
pub fn set_html_lang(xhtml: &str, lang: &str) -> String {
    let Some(start) = xhtml.find("<html") else {
        return xhtml.to_string();
    };
    let after = start + 5;
    let Some(rel_end) = xhtml[after..].find('>') else {
        return xhtml.to_string();
    };
    let end = after + rel_end;
    let mut tag = xhtml[start..end].to_string();
    for attr in [" lang", " xml:lang"] {
        while let Some(pos) = tag.find(attr) {
            let rest = &tag[pos + attr.len()..];
            let rest = rest.strip_prefix('=').unwrap_or(rest);
            let rest = rest.trim_start_matches(['=', ' ', '\t', '\n']);
            let first = rest.as_bytes().first().copied();
            let skip = if let Some(qb) = first.filter(|b| *b == b'"' || *b == b'\'') {
                let q = qb as char;
                match rest[1..].find(q) {
                    Some(e) => 1 + e + 1,
                    None => rest.len(),
                }
            } else {
                rest.find([' ', '\t', '\n']).unwrap_or(rest.len())
            };
            let abs = pos + attr.len() + (tag[pos + attr.len()..].len() - rest.len()) + skip;
            tag.replace_range(pos..abs, "");
        }
    }
    tag.push_str(&format!(" lang=\"{lang}\" xml:lang=\"{lang}\""));
    format!("{}{tag}{}", &xhtml[..start], &xhtml[end..])
}

/// Replace the first `<title>…</title>` content with the translated chapter
/// title (escaped, with book typography for German targets). Anchors and
/// attributes elsewhere are untouched; documents without `<title>` pass
/// through unchanged.
pub fn set_xhtml_title(xhtml: &str, title: &str, lang: &str) -> String {
    let Some(start) = xhtml.find("<title") else {
        return xhtml.to_string();
    };
    let after = start + "<title".len();
    let Some(rel_end) = xhtml[after..].find('>') else {
        return xhtml.to_string();
    };
    let content_start = after + rel_end + 1;
    let Some(rel_close) = xhtml[content_start..].find("</title>") else {
        return xhtml.to_string();
    };
    let content_end = content_start + rel_close;
    format!(
        "{}{}{}",
        &xhtml[..content_start],
        escape_xml(&localize_plain(title.trim(), lang)),
        &xhtml[content_end..]
    )
}

#[cfg(test)]
mod tranche_one_tests {
    use super::*;

    #[test]
    fn review_markers_are_stripped() {
        assert_eq!(
            strip_review_markers(
                "a [REVIEW NEEDED] b [ÜBERPRÜFUNG ERFORDERLICH] c [REVIEW-NEEDED] d"
            ),
            "a  b  c  d"
        );
    }

    #[test]
    fn xml_escaper_handles_quotes_flag() {
        assert_eq!(
            escape_xml_inner("a&b<c>d\"e", false),
            "a&amp;b&lt;c&gt;d\"e"
        );
        assert_eq!(escape_xml("a&b<c>d\"e"), "a&amp;b&lt;c&gt;d&quot;e");
    }

    #[test]
    fn german_target_detection_via_morphology_kind() {
        assert!(is_german_target("de"));
        assert!(is_german_target("de-DE"));
        assert!(!is_german_target("en"));
        assert!(!is_german_target("th"));
        assert!(!is_german_target("fr"));
        assert!(!is_german_target("!!"));
    }

    #[test]
    fn german_typography_quotes_dashes_and_apostrophes() {
        assert_eq!(
            german_typography("Er sagte \"Hallo\" -- wirklich."),
            "Er sagte „Hallo“ — wirklich."
        );
        assert_eq!(german_typography("don't stop"), "don't stop");
        // Idempotent: a second pass changes nothing.
        let once = german_typography("\"Test\" -- ok");
        assert_eq!(german_typography(&once), once);
        // URLs pass through untouched, even with quote-like characters.
        assert_eq!(
            german_typography("siehe https://x.de/\"a\" Ende"),
            "siehe https://x.de/\"a\" Ende"
        );
    }

    #[test]
    fn localize_plain_only_localizes_german() {
        assert_eq!(localize_plain("\"Hi\" --", "de"), "„Hi“ —");
        assert_eq!(localize_plain("\"Hi\" --", "en"), "\"Hi\" --");
    }

    #[test]
    fn markdown_inline_renders_emphasis_and_alt_text() {
        assert_eq!(
            markdown_inline_to_xml_lang("**fett** und *kursiv*", "en"),
            "<strong>fett</strong> und <em>kursiv</em>"
        );
        assert_eq!(
            markdown_inline_to_xml_lang("![Alt](http://x/y.png) Text", "en"),
            "Alt Text"
        );
        assert_eq!(markdown_inline_to_xml_lang("a * b", "en"), "a * b");
        // Unbalanced runs pair greedily; the pairing itself is deterministic.
        assert_eq!(
            markdown_inline_to_xml_lang("un*closed und **offen", "en"),
            "un<em>closed und *</em>offen"
        );
        assert_eq!(
            markdown_inline_to_xml_lang("**\"Hi\"**", "de"),
            "<strong>„Hi“</strong>"
        );
    }

    #[test]
    fn split_blocks_drops_rules_and_joins_lines() {
        assert_eq!(
            split_markdown_blocks("# Titel\n\nText **fett**\nmehr\n\n---\n\n![Nur](bild.png)"),
            vec![
                "Titel".to_string(),
                "Text **fett** mehr".to_string(),
                "![Nur](bild.png)".to_string()
            ]
        );
        assert!(split_markdown_blocks("---\n\n***").is_empty());
    }

    #[test]
    fn patch_xhtml_maps_blocks_onto_containers() {
        let original = "<html><body><p>Alt1</p><p>Alt2</p></body></html>";
        let patched = patch_xhtml(original, &["Neu1".to_string(), "Neu2".to_string()], "en");
        assert!(
            patched.contains("<p>Neu1</p>") && patched.contains("<p>Neu2</p>"),
            "{patched}"
        );
        assert!(!patched.contains("Alt1"), "{patched}");
        assert!(patched.contains("lang=\"en\""), "{patched}");
    }

    #[test]
    fn patch_xhtml_drops_surplus_and_appends_extras() {
        let original = "<html><body><p>A</p><p>B</p></body></html>";
        let fewer = patch_xhtml(original, &["Neu".to_string()], "en");
        assert!(
            fewer.contains("Neu") && !fewer.contains("<p>B</p>"),
            "{fewer}"
        );
        let more = patch_xhtml(
            original,
            &["E1".to_string(), "E2".to_string(), "E3".to_string()],
            "en",
        );
        assert!(
            more.contains("<p>E3</p>") && more.contains("</body>"),
            "{more}"
        );
        // Media-only containers keep the document untouched apart from the lang.
        let media = "<html><body><div><img src=\"a.png\"/></div></body></html>";
        assert!(patch_xhtml(media, &["X".to_string()], "en").contains("<img src=\"a.png\"/>"));
    }

    #[test]
    fn html_lang_and_title_setters_preserve_rest() {
        let tagged = set_html_lang("<html lang=\"en\"><head></head></html>", "de");
        assert!(
            tagged.contains("lang=\"de\"") && tagged.contains("xml:lang=\"de\""),
            "{tagged}"
        );
        assert!(!tagged.contains("lang=\"en\""), "{tagged}");
        assert_eq!(set_html_lang("<head></head>", "de"), "<head></head>");

        let titled = set_xhtml_title(
            "<html><head><title>Old & Raw</title></head></html>",
            "\"Neu\" --",
            "de",
        );
        assert!(titled.contains("<title>„Neu“ —</title>"), "{titled}");
        assert_eq!(
            set_xhtml_title("<html></html>", "Neu", "de"),
            "<html></html>"
        );
    }
}
