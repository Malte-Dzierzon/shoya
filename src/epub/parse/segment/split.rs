//! segment/split — split from segment.rs.
use super::toc_class::{DocClass, DocRole, chapter_toc_title_for_source, classify_with_role};
use crate::cleanse;

/// One spine document's contribution to segmentation, in reading order.
#[derive(Debug, Clone)]
pub struct DocInput {
    pub archive_path: String,
    pub markdown: String,
    /// `Some` iff the path is a TOC content target.
    pub toc_title: Option<String>,
    /// `<a href="*.xhtml…">` link count in the source HTML (nav signal).
    pub internal_link_count: usize,
    /// First `<body class="…">` value, if any.
    pub body_class: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogicalKind {
    ImageOnly,
    Prose,
}

/// An emitted logical chapter, ready to write to `ch_NNN.md` (title not yet prepended).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogicalChapter {
    pub title: Option<String>,
    pub kind: LogicalKind,
    pub body: String,
    /// Archive-relative spine hrefs absorbed into this chapter, in order.
    pub spine_hrefs: Vec<String>,
}

fn open_prose(doc: &DocInput) -> LogicalChapter {
    LogicalChapter {
        title: doc.toc_title.clone(),
        kind: LogicalKind::Prose,
        body: doc.markdown.clone(),
        spine_hrefs: vec![doc.archive_path.clone()],
    }
}

fn absorb(chapter: &mut LogicalChapter, doc: &DocInput) {
    chapter.body.push_str("\n\n");
    chapter.body.push_str(&doc.markdown);
    chapter.spine_hrefs.push(doc.archive_path.clone());
}

/// Close the open chapter; a prose chapter holding only an image (header image,
/// no prose) downgrades to image-only so the pipeline skips it.
fn flush(cur: &mut Option<LogicalChapter>, out: &mut Vec<LogicalChapter>) {
    if let Some(mut ch) = cur.take() {
        ch.body = ch.body.trim().to_string();
        if ch.kind == LogicalKind::Prose && cleanse::is_image_only(&ch.body) {
            ch.kind = LogicalKind::ImageOnly;
        }
        out.push(ch);
    }
}

fn combined_image_block(docs: &[&DocInput]) -> LogicalChapter {
    let body = docs
        .iter()
        .map(|d| d.markdown.trim())
        .collect::<Vec<_>>()
        .join("\n\n");
    LogicalChapter {
        title: None,
        kind: LogicalKind::ImageOnly,
        body: body.trim().to_string(),
        spine_hrefs: docs.iter().map(|d| d.archive_path.clone()).collect(),
    }
}

/// TOC labels that name spine chrome (cover / title door / TOC / colophon), not
/// chapters. Kadokawa nav lists these alongside real chapter entries; an
/// image-only page targeting one of these must stay front/back matter. The
/// Japanese list covers the usual domestic imprints; Chinese and English lists
/// cover Simplified-Chinese and Western EPUBs (segmentation otherwise falls
/// back to the generic link-density/prose heuristics above).
/// Group spine docs (reading order) into logical chapters, heuristics only.
#[cfg(test)]
pub fn segment(docs: &[DocInput]) -> Vec<LogicalChapter> {
    segment_with_roles(docs, &[])
}

/// [`segment`], with a per-document role supplied by the caller. `roles` is
/// indexed alongside `docs`; a `None` entry (or a short slice) falls back to the
/// heuristics for that document, so a partial answer is still useful.
#[cfg(test)]
pub fn segment_with_roles(docs: &[DocInput], roles: &[Option<DocRole>]) -> Vec<LogicalChapter> {
    segment_with_roles_for_source(docs, roles, crate::model::SourceLanguage::Japanese)
}

/// `segment_with_roles`, with the source language of the book. Only the
/// Japanese chrome-label filter is source-gated (English books never carry
/// Japanese chrome labels); link-density/prose heuristics are script-agnostic.
pub fn segment_with_roles_for_source(
    docs: &[DocInput],
    roles: &[Option<DocRole>],
    source: crate::model::SourceLanguage,
) -> Vec<LogicalChapter> {
    let n = docs.len();
    let role_of = |i: usize| roles.get(i).copied().flatten();
    let classes: Vec<DocClass> = docs
        .iter()
        .enumerate()
        .map(|(i, d)| classify_with_role(d, role_of(i)))
        .collect();

    // Kadokawa often puts the chapter title on its own image-only spine page
    // (`m###.png`) that the nav points at, with prose in the following file(s).
    // Those image pages must count as start signals — otherwise one stray
    // ChapterHeaderImage makes `has_any_start_signal` true and every untitled
    // prose page gets absorbed into a single giant chapter.
    let has_any_start_signal = classes.contains(&DocClass::ChapterHeaderImage)
        || docs.iter().zip(&classes).any(|(d, c)| {
            chapter_toc_title_for_source(d, source).is_some()
                && !matches!(c, DocClass::NavToc | DocClass::Empty)
        });

    let is_start = |i: usize| -> bool {
        // A judged role settles the boundary outright; front/back matter and a
        // continuation are all "not a start", which is what the hardcoded
        // chrome-label list was approximating.
        if let Some(role) = role_of(i) {
            return role == DocRole::ChapterStart
                && !matches!(classes[i], DocClass::NavToc | DocClass::Empty);
        }
        match classes[i] {
            DocClass::NavToc | DocClass::Empty => false,
            // Image-only TOC targets (chapter title plates) open a chapter so
            // the following prose is absorbed under that title.
            DocClass::ImageOnly => chapter_toc_title_for_source(&docs[i], source).is_some(),
            DocClass::ChapterHeaderImage => true,
            DocClass::Prose => {
                chapter_toc_title_for_source(&docs[i], source).is_some() || !has_any_start_signal
            }
        }
    };

    let mut out: Vec<LogicalChapter> = Vec::new();

    // Front matter: leading run of image-only/empty pages → one combined block.
    let mut i = 0;
    let mut front: Vec<&DocInput> = Vec::new();
    while i < n && matches!(classes[i], DocClass::ImageOnly | DocClass::Empty) && !is_start(i) {
        if classes[i] == DocClass::ImageOnly {
            front.push(&docs[i]);
        }
        i += 1;
    }
    if !front.is_empty() {
        out.push(combined_image_block(&front));
    }

    // Back matter: maximal trailing run of image-only pages (colophon), but do
    // not steal a trailing image-only chapter title plate.
    let mut back_start = n;
    while back_start > i
        && classes[back_start - 1] == DocClass::ImageOnly
        && !is_start(back_start - 1)
    {
        back_start -= 1;
    }

    // Body: docs[i..back_start] grouped into chapters.
    let mut cur: Option<LogicalChapter> = None;
    let mut j = i;
    while j < back_start {
        match classes[j] {
            DocClass::NavToc | DocClass::Empty => {}
            _ if is_start(j) => {
                flush(&mut cur, &mut out);
                cur = Some(open_prose(&docs[j]));
            }
            DocClass::ImageOnly => match cur.as_mut() {
                Some(ch) => absorb(ch, &docs[j]),
                None => out.push(combined_image_block(&[&docs[j]])),
            },
            _ => match cur.as_mut() {
                Some(ch) => absorb(ch, &docs[j]),
                None => cur = Some(open_prose(&docs[j])),
            },
        }
        j += 1;
    }
    flush(&mut cur, &mut out);

    if back_start < n {
        let back: Vec<&DocInput> = (back_start..n)
            .filter(|&k| classes[k] == DocClass::ImageOnly)
            .map(|k| &docs[k])
            .collect();
        if !back.is_empty() {
            out.push(combined_image_block(&back));
        }
    }

    out
}
