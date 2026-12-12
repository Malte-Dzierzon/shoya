//! segment/toc_class — split from segment.rs.
use super::split::DocInput;
use crate::cleanse;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocClass {
    ImageOnly,
    /// Prose whose first visible content is an image link (the `m###` header).
    ChapterHeaderImage,
    Prose,
    /// In-spine TOC/nav page (link list) — skipped.
    NavToc,
    Empty,
}

/// Non-whitespace char count of `md` with `![alt](url)` spans removed.
fn prose_char_count(md: &str) -> usize {
    let mut count = 0usize;
    let mut rest = md;
    while let Some(open) = rest.find("![") {
        count += rest[..open].chars().filter(|c| !c.is_whitespace()).count();
        let after = &rest[open..];
        match after.find(')') {
            Some(close) => rest = &after[close + 1..],
            None => {
                rest = "";
                break;
            }
        }
    }
    count + rest.chars().filter(|c| !c.is_whitespace()).count()
}

fn starts_with_image_link(md: &str) -> bool {
    md.lines()
        .find(|l| !l.trim().is_empty())
        .map(|l| l.trim_start().starts_with("!["))
        .unwrap_or(false)
}

fn class_says_toc(body_class: Option<&str>) -> bool {
    body_class
        .map(|c| c.split_whitespace().any(|tok| tok.contains("toc")))
        .unwrap_or(false)
}

/// What a spine document is doing in the book. Supplied per document by
/// `epub::judge` when System One is on, replacing the parts of `classify` and
/// `is_start` that are guessing — the `toc` body-class and link-count thresholds,
/// and the hardcoded list of Japanese chrome labels. Everything the code can
/// settle outright (empty, image-only, spine order) stays code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocRole {
    /// Cover, title page, insert plates — chrome before the book proper.
    FrontMatter,
    /// In-spine table of contents or navigation list.
    NavToc,
    /// Opens a chapter; the pages after it belong to it.
    ChapterStart,
    /// Continues the chapter already open.
    Continuation,
    /// Afterword plates, colophon, advertisements.
    BackMatter,
}

/// Order is load-bearing: image pages settle first (never a TOC), then the
/// nav/TOC page, then a header-image start, then plain prose.
///
/// The heuristics alone, with no judged role — the composition every import
/// without System One still uses, kept here so the test suite pins it.
#[cfg(test)]
pub fn classify(doc: &DocInput) -> DocClass {
    classify_with_role(doc, None)
}

pub(crate) fn classify_with_role(doc: &DocInput, role: Option<DocRole>) -> DocClass {
    if doc.markdown.trim().is_empty() {
        return DocClass::Empty;
    }
    if cleanse::is_image_only(&doc.markdown) {
        return DocClass::ImageOnly;
    }
    // A judged role replaces the nav/TOC guess but never the mechanical tests
    // above it: an image-only page is image-only whatever anyone thinks.
    if let Some(role) = role {
        return match role {
            DocRole::NavToc => DocClass::NavToc,
            _ if starts_with_image_link(&doc.markdown) => DocClass::ChapterHeaderImage,
            _ => DocClass::Prose,
        };
    }
    // Explicit `toc` body-class, or a page dominated by internal `.xhtml` links;
    // real chapters never link to ~8+ siblings, so the threshold is conservative.
    if class_says_toc(doc.body_class.as_deref())
        || (doc.internal_link_count >= 8
            && prose_char_count(&doc.markdown) < doc.internal_link_count * 40)
    {
        return DocClass::NavToc;
    }
    if starts_with_image_link(&doc.markdown) {
        return DocClass::ChapterHeaderImage;
    }
    DocClass::Prose
}

/// TOC labels that name spine chrome (cover / title door / TOC / colophon), not
/// chapters. Kadokawa nav lists these alongside real chapter entries; an
/// image-only page targeting one of these must stay front/back matter. The
/// Japanese list covers the usual domestic imprints; Chinese and English lists
/// cover Simplified-Chinese and Western EPUBs (segmentation otherwise falls
/// back to the generic link-density/prose heuristics above).
#[cfg(test)]
pub(crate) fn is_structural_toc_title(title: &str) -> bool {
    is_structural_toc_title_for_source(title, crate::model::SourceLanguage::Japanese)
}

/// TOC labels that name spine chrome (cover / title door / TOC / colophon), not
/// chapters. Kadokawa nav lists these alongside real chapter entries; an
/// image-only page targeting one of these must stay front/back matter. The
/// Japanese list covers the usual domestic imprints; Chinese and English lists
/// cover Simplified-Chinese and Western EPUBs (segmentation otherwise falls
/// back to the generic link-density/prose heuristics above).
///
/// The Japanese chrome labels only apply to Japanese sources: an English book
/// will never carry them, and skipping the comparison keeps the non-JP path
/// free of JP-specific assumptions.
pub(crate) fn is_structural_toc_title_for_source(
    title: &str,
    source: crate::model::SourceLanguage,
) -> bool {
    let t = title.trim();
    if t.is_empty() {
        return true;
    }
    let lower = t.to_ascii_lowercase();
    let jp = source.is_japanese()
        && matches!(
            t,
            "表紙" | "カバー" | "扉" | "本扉" | "目次" | "奥付" | "奥づけ" | "コロフォン" | "広告"
        );
    jp || matches!(t, "封面" | "扉页" | "目录" | "版权" | "广告")
        || matches!(
            lower.as_str(),
            "cover"
                | "contents"
                | "toc"
                | "table of contents"
                | "colophon"
                | "titlepage"
                | "title page"
                | "copyright"
                | "advertisement"
        )
}

/// Chapter-start TOC label on a spine doc, if any (structural chrome excluded).
pub(crate) fn chapter_toc_title_for_source(
    doc: &DocInput,
    source: crate::model::SourceLanguage,
) -> Option<&str> {
    doc.toc_title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty() && !is_structural_toc_title_for_source(t, source))
}
