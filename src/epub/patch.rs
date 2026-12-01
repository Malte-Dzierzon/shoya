//! Faithful-export XHTML patching for Path A (original.epub copy).
//!
//! Maps translated markdown blocks onto the original chapter XHTML's text
//! containers in document order, without touching the archive layout.

use std::collections::BTreeMap;

/// Strip `[REVIEW NEEDED]` / `[ÜBERPRÜFUNG ERFORDERLICH]` markers inline.
pub fn strip_review_markers(s: &str) -> String {
    s.replace("[REVIEW NEEDED]", "")
        .replace("[ÜBERPRÜFUNG ERFORDERLICH]", "")
        .replace("[REVIEW-NEEDED]", "")
}

/// Escape `&<>"` for XML text content.
pub fn escape_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

/// True for German book targets (`de`, `de-DE`, …); typography and title
/// localization below apply only then, never to other languages.
pub fn is_german_target(lang: &str) -> bool {
    lang.trim().to_ascii_lowercase().starts_with("de")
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

fn s_starts_url(chars: &[char], i: usize) -> bool {
    let rest: String = chars[i..].iter().collect();
    rest.starts_with("http://") || rest.starts_with("https://") || rest.starts_with("www.")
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

/// Minimal `**bold**` → `<strong>`, `*italic*` → `<em>` with XML-escaping.
/// Anything else is escaped; markers are stripped first.
// Kept as the language-neutral entry point (tests, external callers);
// production paths use [`markdown_inline_to_xml_lang`].
#[allow(dead_code)]
pub fn markdown_inline_to_xml(s: &str) -> String {
    markdown_inline_to_xml_lang(s, "")
}

/// [`markdown_inline_to_xml`] with book typography: for German targets the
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
            let stripped = lt
                .trim_start_matches('#')
                .trim();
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
    let lower = inner.to_lowercase();
    lower.contains("<img")
        || lower.contains("<figure")
        || lower.contains("<hr")
        || lower.contains("<svg")
        || lower.contains("<image")
        || lower.contains("<audio")
        || lower.contains("<video")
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
        let mut k = j;
        let mut in_q = None::<u8>;
        while k < b.len() {
            let c = b[k];
            if let Some(q) = in_q {
                if c == q {
                    in_q = None;
                }
            } else if c == b'"' || c == b'\'' {
                in_q = Some(c);
            } else if c == b'>' {
                break;
            }
            k += 1;
        }
        if k >= b.len() {
            break;
        }
        let open_end = k + 1;
        let attrs = xhtml[j..k].to_string();
        let close_tag = format!("</{}>", tag);
        let rest_lower = xhtml[open_end..].to_ascii_lowercase();
        let Some(rel) = rest_lower.find(&close_tag) else {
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
            .or_else(|| {
                containers
                    .last()
                    .map(|c| c.attrs.clone())
            })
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
            let skip = if first == Some(b'"') || first == Some(b'\'') {
                let q = first.unwrap() as char;
                match rest[1..].find(q) {
                    Some(e) => 1 + e + 1,
                    None => rest.len(),
                }
            } else {
                rest.find([' ', '\t', '\n'])
                    .unwrap_or(rest.len())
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

/// Replace `<dc:language>` content; leaves the rest of the OPF byte-identical.
pub fn set_opf_language(opf: &str, lang: &str) -> String {
    let (Some(s), Some(e)) = (opf.find("<dc:language"), opf.find("</dc:language>")) else {
        return opf.to_string();
    };
    let Some(gt) = opf[s..].find('>') else {
        return opf.to_string();
    };
    let content_start = s + gt + 1;
    format!("{}{lang}{}", &opf[..content_start], &opf[e..])
}

fn file_stem(href: &str) -> &str {
    href.rsplit('/').next().unwrap_or(href)
}

/// Update nav.xhtml link texts to translated titles, never touching hrefs.
/// `titles` maps archive-relative href (or its file stem) -> translated title.
fn lookup_title<'a>(titles: &'a BTreeMap<String, String>, key: &str) -> Option<&'a String> {
    if let Some(t) = titles.get(key) {
        return Some(t);
    }
    if let Some(t) = titles.get(file_stem(key)) {
        return Some(t);
    }
    // Archive-relative keys (OEBPS/Text/ch1.xhtml) vs nav-relative hrefs
    // (Text/ch1.xhtml): compare by file stem on both sides.
    let want = file_stem(key);
    titles
        .iter()
        .find(|(k, _)| file_stem(k) == want)
        .map(|(_, v)| v)
}

pub fn update_nav_xhtml(nav: &str, titles: &BTreeMap<String, String>) -> String {
    let mut out = String::with_capacity(nav.len());
    let mut rest = nav;
    while let Some(a_pos) = rest.find("<a") {
        out.push_str(&rest[..a_pos]);
        let tag_end = rest[a_pos..].find('>').map(|p| a_pos + p);
        let Some(te) = tag_end else {
            out.push_str(&rest[a_pos..]);
            rest = "";
            break;
        };
        let open_tag = &rest[a_pos..=te];
        let href = anchor_href(open_tag).unwrap_or_default();
        let key = href.split('#').next().unwrap_or("").to_string();
        let after_open = &rest[te + 1..];
        let Some(close_rel) = after_open.find("</a>") else {
            out.push_str(&rest[a_pos..]);
            rest = "";
            break;
        };
        let title = lookup_title(titles, &key).cloned();
        out.push_str(open_tag);
        match title {
            Some(t) => out.push_str(&escape_xml(t.trim())),
            None => out.push_str(&after_open[..close_rel]),
        }
        out.push_str("</a>");
        rest = &after_open[close_rel + 4..];
    }
    out.push_str(rest);
    out
}

fn anchor_href(open_tag: &str) -> Option<String> {
    let pos = open_tag.find("href")?;
    let mut rest = open_tag[pos + 4..].trim_start_matches([' ', '\t', '\n', '=']);
    rest = rest.trim_start_matches([' ', '\t', '\n', '=']);
    let q = rest.as_bytes().first()?;
    if *q == b'"' || *q == b'\'' {
        let end = rest[1..].find(*q as char)?;
        Some(rest[1..1 + end].to_string())
    } else {
        let end = rest.find([' ', '\t', '\n', '>'])
            .unwrap_or(rest.len());
        Some(rest[..end].to_string())
    }
}

/// Update NCX `<text>` labels for `<content src="...">`, never touching src.
pub fn update_ncx(ncx: &str, titles: &BTreeMap<String, String>) -> String {
    let mut out = String::with_capacity(ncx.len());
    let mut rest = ncx;
    while let Some(pos) = rest.find("<content") {
        let seg = &rest[..pos];
        let tag_end = rest[pos..].find('>').map(|p| pos + p);
        let Some(te) = tag_end else {
            out.push_str(&update_last_text_label(seg, None));
            out.push_str(&rest[pos..]);
            rest = "";
            break;
        };
        let tag = &rest[pos..=te];
        let src = content_src(tag).unwrap_or_default();
        let key = src.split('#').next().unwrap_or("").to_string();
        let title = lookup_title(titles, &key).cloned();
        // Standard NCX order carries the label BEFORE its content tag.
        out.push_str(&update_last_text_label(seg, title.as_deref()));
        out.push_str(tag);
        let after = &rest[te + 1..];
        // A trailing <text> belongs to this navPoint only when no further
        // <content> comes first; otherwise it is the next point's label.
        let next_content = after.find("<content").unwrap_or(after.len());
        if let Some(tpos) = after.find("<text>")
            && tpos < next_content
            && let Some(cpos) = after[tpos..].find("</text>").map(|p| tpos + p)
        {
            out.push_str(&after[..tpos + 6]);
            match title {
                Some(t) => out.push_str(&escape_xml(t.trim())),
                None => out.push_str(&after[tpos + 6..cpos]),
            }
            out.push_str("</text>");
            rest = &after[cpos + 7..];
            continue;
        }
        rest = after;
    }
    out.push_str(&update_last_text_label(rest, None));
    out
}

/// Replace the last `<text>…</text>` label in `seg` (the navLabel order:
/// label precedes its `<content>` tag). `None` leaves `seg` untouched.
fn update_last_text_label(seg: &str, title: Option<&str>) -> String {
    let Some(t) = title else {
        return seg.to_string();
    };
    let Some(tpos) = seg.rfind("<text>") else {
        return seg.to_string();
    };
    let Some(cpos) = seg[tpos..].find("</text>").map(|p| tpos + p) else {
        return seg.to_string();
    };
    format!(
        "{}{}{}",
        &seg[..tpos + 6],
        escape_xml(t.trim()),
        &seg[cpos..]
    )
}

fn content_src(tag: &str) -> Option<String> {
    let pos = tag.find("src")?;
    let mut rest = tag[pos + 3..].trim_start_matches([' ', '\t', '\n', '=']);
    rest = rest.trim_start_matches([' ', '\t', '\n', '=']);
    let q = rest.as_bytes().first()?;
    if *q == b'"' || *q == b'\'' {
        let end = rest[1..].find(*q as char)?;
        Some(rest[1..1 + end].to_string())
    } else {
        let end = rest.find([' ', '\t', '\n', '>'])
            .unwrap_or(rest.len());
        Some(rest[..end].to_string())
    }
}

/// Manifest item with the EPUB `cover-image` property still present.
pub fn opf_has_cover_image(opf: &str) -> bool {
    opf.contains("cover-image")
}

/// Archive-relative OPF path from `META-INF/container.xml` (first rootfile).
pub fn container_opf_path(container_xml: &str) -> Option<String> {
    let attr = "full-path=\"";
    let s = container_xml.find(attr)? + attr.len();
    let rest = &container_xml[s..];
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

/// One OPF manifest entry (href as written in the OPF, relative to the OPF dir).
pub struct OpfManifestItem {
    pub href: String,
    pub properties: String,
    pub media_type: String,
}

/// Minimal OPF manifest scan: sufficient to locate nav / NCX / cover entries.
/// Attribute order is not assumed; both quote styles are accepted.
pub fn opf_manifest_items(opf: &str) -> Vec<OpfManifestItem> {
    let mut out = Vec::new();
    let mut rest = opf;
    while let Some(s) = rest.find("<item") {
        let after = &rest[s..];
        let is_item = after
            .get(5..6)
            .is_some_and(|c| c == " " || c == "\t" || c == "\n" || c == "\r" || c == "/");
        if !is_item {
            rest = &after[5..];
            continue;
        }
        let end = match after.find('>') {
            Some(e) => e,
            None => break,
        };
        let tag = &after[..end];
        let grab = |name: &str| -> String {
            for q in ["\"", "'"] {
                let key = format!("{name}={q}");
                if let Some(p) = tag.find(&key) {
                    let v = &tag[p + key.len()..];
                    if let Some(e) = v.find(q) {
                        return v[..e].to_string();
                    }
                }
            }
            String::new()
        };
        let href = grab("href");
        if !href.is_empty() {
            out.push(OpfManifestItem {
                href,
                properties: grab("properties"),
                media_type: grab("media-type"),
            });
        }
        rest = &after[end + 1..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_bold_italic_escaped() {
        let xml = markdown_inline_to_xml("a **fett** und *kursiv* <x>");
        assert!(xml.contains("<strong>fett</strong>"), "{xml}");
        assert!(xml.contains("<em>kursiv</em>"), "{xml}");
        assert!(xml.contains("&lt;x&gt;"), "{xml}");
    }

    #[test]
    fn markers_stripped() {
        let xml = markdown_inline_to_xml("text [REVIEW NEEDED] done");
        assert!(!xml.contains("REVIEW"), "{xml}");
        let xml = markdown_inline_to_xml("text [ÜBERPRÜFUNG ERFORDERLICH] done");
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
        let out = patch_xhtml(orig, &["Er sagte \"Hallo\" -- ok, siehe https://a--b.de/x".into()], "de");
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
        assert!(out.contains("<title>Kapitel „Eins“ — Anfang</title>"), "{out}");
        assert!(out.contains("<p id=\"keep\">"), "{out}");
        let out_en = set_xhtml_title(xml, "Chapter \"One\" -- start", "en");
        assert!(out_en.contains("<title>Chapter &quot;One&quot; -- start</title>"), "{out_en}");
    }

    #[test]
    fn set_xhtml_title_missing_element_leaves_xml_alone() {
        let xml = "<html><body><p>x</p></body></html>";
        assert_eq!(set_xhtml_title(xml, "Neu", "de"), xml);
    }
}
