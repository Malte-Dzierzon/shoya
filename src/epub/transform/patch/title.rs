//! patch/title — split from patch.rs.
use super::inline::escape_xml;
use std::collections::BTreeMap;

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
        let end = rest.find([' ', '\t', '\n', '>']).unwrap_or(rest.len());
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
        let end = rest.find([' ', '\t', '\n', '>']).unwrap_or(rest.len());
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
mod tranche_one_tests {
    use super::*;
    use std::collections::BTreeMap;

    fn titles(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn opf_language_is_replaced_in_place() {
        let opf = "<package><metadata><dc:language>en</dc:language></metadata></package>";
        assert!(set_opf_language(opf, "de").contains("<dc:language>de</dc:language>"));
        assert_eq!(set_opf_language("<package/>", "de"), "<package/>");
    }

    #[test]
    fn nav_links_take_translated_titles_hrefs_untouched() {
        let nav = "<nav><ol><li><a href=\"Text/ch1.xhtml\">Old</a></li><li><a href=\"other.xhtml\">Keep</a></li></ol></nav>";
        let out = update_nav_xhtml(nav, &titles(&[("OEBPS/Text/ch1.xhtml", "Neu & <f>")]));
        assert!(out.contains("<a href=\"Text/ch1.xhtml\">Neu &amp; &lt;f&gt;</a>"), "{out}");
        assert!(out.contains("<a href=\"other.xhtml\">Keep</a>"), "{out}");
    }

    #[test]
    fn ncx_labels_update_without_touching_src() {
        let ncx = "<navMap><navPoint id=\"n1\"><navLabel><text>Old</text></navLabel><content src=\"Text/ch1.xhtml\"/></navPoint></navMap>";
        let out = update_ncx(ncx, &titles(&[("Text/ch1.xhtml", "Neu")]));
        assert!(out.contains("<text>Neu</text>"), "{out}");
        assert!(out.contains("<content src=\"Text/ch1.xhtml\"/>"), "{out}");
        let missing = update_ncx(ncx, &titles(&[]));
        assert!(missing.contains("<text>Old</text>"), "{missing}");
    }

    #[test]
    fn cover_and_container_probes() {
        assert!(opf_has_cover_image("<item properties=\"cover-image\"/>"));
        assert!(!opf_has_cover_image("<item properties=\"nav\"/>"));
        let container = "<?xml version=\"1.0\"?><container><rootfiles><rootfile full-path=\"OEBPS/content.opf\"/></rootfiles></container>";
        assert_eq!(container_opf_path(container).as_deref(), Some("OEBPS/content.opf"));
        assert_eq!(container_opf_path("<container/>"), None);
    }

    #[test]
    fn manifest_scan_handles_both_quote_styles() {
        let opf = "<manifest><item id=\"a\" href=\"x.xhtml\" media-type=\"application/xhtml+xml\"/><item properties='nav' href='n.xhtml' media-type='application/xhtml+xml'/></manifest>";
        let items = opf_manifest_items(opf);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].href, "x.xhtml");
        assert_eq!(items[1].properties, "nav");
        assert!(opf_manifest_items("no items here").is_empty());
    }
}
