//! Group spine documents into logical chapters.
//!
//! A real chapter spans several spine docs: an `m###` title-header image page,
//! mid-chapter full-page illustrations, and continuation text. `segment` combines
//! a leading run of image-only pages (cover/inserts/title) into one block, starts
//! each chapter at a header-image or TOC anchor while absorbing the following
//! illustrations + continuation, and combines a trailing image run (colophon).
//! Pure + sync (operates on cleansed markdown), so it's testable without fs/zip.
mod split;
mod toc_class;
#[allow(unused_imports)] // test-only names also resolve here
pub use self::split::{DocInput, LogicalChapter, LogicalKind, segment_with_roles_for_source};
#[cfg(test)]
pub use self::split::{segment, segment_with_roles};
#[cfg(test)]
pub use self::toc_class::classify;
#[allow(unused_imports)] // test-only names also resolve here
pub use self::toc_class::{DocClass, DocRole};
#[allow(unused_imports)] // used only under cfg(test)
#[cfg(test)]
use self::toc_class::{
    classify_with_role, is_structural_toc_title, is_structural_toc_title_for_source,
};
#[allow(unused_imports)] // used only under cfg(test)
use crate::cleanse;
#[cfg(test)]
mod tests {
    use super::*;

    const IMG: &str = "![Illustration](../../images/";

    fn img(name: &str) -> String {
        format!("{IMG}{name})")
    }

    fn doc(path: &str, md: String) -> DocInput {
        DocInput {
            archive_path: path.to_string(),
            markdown: md,
            toc_title: None,
            internal_link_count: 0,
            body_class: None,
        }
    }

    fn doc_titled(path: &str, md: String, title: &str) -> DocInput {
        let mut d = doc(path, md);
        d.toc_title = Some(title.to_string());
        d
    }

    fn header_doc(path: &str, img_name: &str, prose: &str, title: &str) -> DocInput {
        doc_titled(path, format!("{}\n\n{prose}", img(img_name)), title)
    }

    fn toc_doc(path: &str) -> DocInput {
        let mut d = doc(path, "目次\n\nプロローグ\n第一章".to_string());
        d.body_class = Some("p-toc".to_string());
        d.internal_link_count = 14;
        d
    }

    #[test]
    fn classify_image_only() {
        assert_eq!(classify(&doc("p1", img("cover.png"))), DocClass::ImageOnly);
    }

    #[test]
    fn classify_header_image() {
        let d = header_doc("p2", "m005.png", "ある日のこと。", "第一章");
        assert_eq!(classify(&d), DocClass::ChapterHeaderImage);
    }

    #[test]
    fn structural_toc_title_covers_chinese_and_english_chrome() {
        for title in ["封面", "扉页", "目录", "版权", "广告"] {
            assert!(is_structural_toc_title(title), "{title} is spine chrome");
        }
        assert!(is_structural_toc_title("Table of Contents"));
        assert!(is_structural_toc_title("copyright"));
        assert!(!is_structural_toc_title("后记"));
        assert!(!is_structural_toc_title("Prologue"));
    }

    #[test]
    fn japanese_chrome_labels_only_apply_to_japanese_source() {
        use crate::model::SourceLanguage;
        // A Japanese contents label is chrome for a Japanese book, but an
        // English book that happens to contain "目次" prose is not the ToC.
        assert!(is_structural_toc_title_for_source(
            "目次",
            SourceLanguage::Japanese
        ));
        assert!(!is_structural_toc_title_for_source(
            "目次",
            SourceLanguage::English
        ));
        // Shared chrome still matches everywhere.
        for title in ["Cover", "copyright"] {
            assert!(is_structural_toc_title_for_source(
                title,
                SourceLanguage::English
            ));
        }
    }

    #[test]
    fn classify_plain_prose() {
        assert_eq!(
            classify(&doc("p3", "ただの本文。".to_string())),
            DocClass::Prose
        );
    }

    #[test]
    fn classify_nav_toc_by_class() {
        assert_eq!(classify(&toc_doc("p-toc")), DocClass::NavToc);
    }

    #[test]
    fn classify_nav_toc_by_link_count() {
        let mut d = doc("toc", "Contents\n\nA\nB\nC".to_string());
        d.internal_link_count = 12; // no class hint, links dominate
        assert_eq!(classify(&d), DocClass::NavToc);
    }

    #[test]
    fn classify_prose_with_few_links_is_not_toc() {
        let mut d = doc("p", "とても長い本文がここにある。".repeat(20));
        d.internal_link_count = 2;
        assert_eq!(classify(&d), DocClass::Prose);
    }

    #[test]
    fn classify_empty() {
        assert_eq!(classify(&doc("e", "   \n\n".to_string())), DocClass::Empty);
    }

    #[test]
    fn reference_spine_groups_into_logical_chapters() {
        let docs = vec![
            doc("p-cover", img("cover.png")),
            doc("p-fm1", img("k001.png")),
            doc("p-fm2", img("k002-004.png")),
            doc("p-title", img("p001.png")),
            toc_doc("p-toc-001"),
            header_doc("p-001", "m003.png", "プロローグ本文。", "プロローグ"),
            header_doc("p-002", "m005.png", "第一章の本文。", "第一章"),
            doc("p-003", img("p012.png")), // mid-chapter illustration
            doc("p-004", "第一章の続きの本文。".to_string()), // continuation
            header_doc("p-005", "m022.png", "思い出その一。", "思い出1"),
            doc("p-colophon", img("ok.png")),
        ];

        let out = segment(&docs);
        // front block, プロローグ, 第一章, 思い出1, colophon
        assert_eq!(out.len(), 5, "logical chapter count: {:#?}", out);

        assert_eq!(out[0].kind, LogicalKind::ImageOnly);
        assert!(out[0].title.is_none());
        for name in ["cover.png", "k001.png", "k002-004.png", "p001.png"] {
            assert!(
                out[0].body.contains(name),
                "front missing {name}: {}",
                out[0].body
            );
        }

        assert_eq!(out[1].title.as_deref(), Some("プロローグ"));

        // 第一章 is ONE chapter that absorbed the mid illustration + continuation, in order.
        assert_eq!(out[2].kind, LogicalKind::Prose);
        assert_eq!(out[2].title.as_deref(), Some("第一章"));
        let body = &out[2].body;
        let pos_header = body.find("m005.png").expect("header image present");
        let pos_mid = body.find("p012.png").expect("mid illustration absorbed");
        let pos_cont = body.find("続きの本文").expect("continuation absorbed");
        assert!(
            pos_header < pos_mid && pos_mid < pos_cont,
            "order preserved: {body}"
        );

        assert_eq!(out[3].title.as_deref(), Some("思い出1"));

        // Colophon stays its own trailing block, not glued onto 思い出1.
        assert_eq!(out[4].kind, LogicalKind::ImageOnly);
        assert!(out[4].body.contains("ok.png"));
        assert!(!out[3].body.contains("ok.png"));
    }

    #[test]
    fn nav_toc_produces_no_chapter() {
        let docs = vec![
            toc_doc("p-toc"),
            header_doc("p-001", "m003.png", "本文。", "第一章"),
        ];
        let out = segment(&docs);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].title.as_deref(), Some("第一章"));
    }

    #[test]
    fn front_block_is_image_only() {
        let docs = vec![doc("c", img("cover.png")), doc("k", img("k001.png"))];
        let out = segment(&docs);
        assert_eq!(out.len(), 1);
        assert!(
            cleanse::is_image_only(&out[0].body),
            "combined front stays image-only"
        );
    }

    #[test]
    fn fallback_one_chapter_per_prose_doc_absorbing_images() {
        // No m### headers, no toc_title: each prose doc starts a chapter, images absorbed.
        let docs = vec![
            doc("p1", "第一話の本文。".to_string()),
            doc("p2", img("ill1.png")),
            doc("p3", "第二話の本文。".to_string()),
        ];
        let out = segment(&docs);
        assert_eq!(out.len(), 2, "{:#?}", out);
        assert!(out[0].body.contains("第一話") && out[0].body.contains("ill1.png"));
        assert!(out[1].body.contains("第二話"));
    }

    #[test]
    fn header_only_chapter_downgrades_to_image_only() {
        // p1 (image, no prose) joins front matter; p2 is the prose chapter.
        let docs = vec![
            doc_titled("p1", img("m003.png"), "扉"),
            header_doc("p2", "m005.png", "本文。", "第一章"),
        ];
        let out = segment(&docs);
        assert_eq!(out.len(), 2, "{:#?}", out);
        assert_eq!(out[0].kind, LogicalKind::ImageOnly);
        assert_eq!(out[1].kind, LogicalKind::Prose);
    }

    #[test]
    fn kadokawa_image_only_toc_plates_start_chapters() {
        // Real Kadokawa spines often put the m### title plate on its own XHTML
        // page (image-only) that nav points at; prose lives in the next file(s).
        // Those plates must open chapters — otherwise everything collapses.
        let docs = vec![
            doc("p-cover", img("cover.png")),
            doc_titled("p-titlepage", img("p001.png"), "扉"),
            toc_doc("p-toc"),
            doc_titled("p-001", img("m003.png"), "プロローグ"),
            doc("p-002", "プロローグの本文が続く。".to_string()),
            doc_titled("p-003", img("m005.png"), "一章『潮の匂いが届かない』"),
            doc("p-004", img("illust.png")),
            doc("p-005", "一章の続きの本文。".to_string()),
            doc_titled("p-006", img("m022.png"), "二章『放課後の共犯』"),
            doc("p-007", "二章の本文。".to_string()),
            doc("p-colophon", img("ok.png")),
        ];

        let out = segment(&docs);
        assert_eq!(out.len(), 5, "logical chapter count: {:#?}", out);

        assert_eq!(out[0].kind, LogicalKind::ImageOnly);
        assert!(out[0].body.contains("cover.png"));
        assert!(out[0].body.contains("p001.png"));

        assert_eq!(out[1].kind, LogicalKind::Prose);
        assert_eq!(out[1].title.as_deref(), Some("プロローグ"));
        assert!(out[1].body.contains("m003.png"));
        assert!(out[1].body.contains("プロローグの本文"));

        assert_eq!(out[2].kind, LogicalKind::Prose);
        assert_eq!(out[2].title.as_deref(), Some("一章『潮の匂いが届かない』"));
        assert!(out[2].body.contains("m005.png"));
        assert!(out[2].body.contains("illust.png"));
        assert!(out[2].body.contains("一章の続き"));

        assert_eq!(out[3].kind, LogicalKind::Prose);
        assert_eq!(out[3].title.as_deref(), Some("二章『放課後の共犯』"));
        assert!(out[3].body.contains("二章の本文"));

        assert_eq!(out[4].kind, LogicalKind::ImageOnly);
        assert!(out[4].body.contains("ok.png"));
    }

    #[test]
    fn structural_toc_image_does_not_block_fallback_split() {
        // Cover/扉 TOC labels must not count as chapter-start signals, or a
        // book with only those TOC hits would merge all prose into one chapter.
        let docs = vec![
            doc_titled("cover", img("cover.png"), "表紙"),
            doc("p1", "第一話の本文。".to_string()),
            doc("p2", "第二話の本文。".to_string()),
        ];
        let out = segment(&docs);
        assert_eq!(out.len(), 3, "{:#?}", out);
        assert_eq!(out[0].kind, LogicalKind::ImageOnly);
        assert!(out[1].body.contains("第一話"));
        assert!(out[2].body.contains("第二話"));
    }

    #[test]
    fn all_images_collapse_to_single_block() {
        let docs = vec![
            doc("a", img("a.png")),
            doc("b", img("b.png")),
            doc("c", img("c.png")),
        ];
        let out = segment(&docs);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].kind, LogicalKind::ImageOnly);
    }

    #[test]
    fn rendered_prose_chapter_keeps_title_as_first_line() {
        // run_import prepends `# {title}` ABOVE the leading image so scan.rs's
        // first_md_heading recovers it before the image-link line.
        let docs = vec![header_doc("p", "m005.png", "本文。", "第一章")];
        let out = segment(&docs);
        let ch = &out[0];
        let rendered = format!("# {}\n\n{}", ch.title.as_deref().unwrap(), ch.body);
        assert_eq!(rendered.lines().next(), Some("# 第一章"));
        assert!(rendered.contains("m005.png"));
    }

    /// A short in-spine contents list: five links, so the "eight or more"
    /// threshold misses it and its entries get swallowed into the running
    /// chapter as prose. A judged role settles it without another threshold.
    #[test]
    fn a_judged_nav_page_is_skipped_where_the_link_threshold_misses_it() {
        let mut toc = doc(
            "xhtml/p-contents.xhtml",
            "- 第一章\n- 第二章\n- 第三章\n- 第四章\n- 第五章".to_string(),
        );
        toc.internal_link_count = 5;
        let docs = vec![
            header_doc("xhtml/p-001.xhtml", "m001.png", "本文が始まる。", "第一章"),
            toc,
            doc("xhtml/p-002.xhtml", "続きの本文。".to_string()),
        ];

        let heuristic = segment(&docs);
        assert_eq!(heuristic.len(), 1);
        assert!(
            heuristic[0].body.contains("第五章"),
            "precondition: the contents list leaks into the chapter body"
        );

        let judged = segment_with_roles(
            &docs,
            &[
                Some(DocRole::ChapterStart),
                Some(DocRole::NavToc),
                Some(DocRole::Continuation),
            ],
        );
        assert_eq!(judged.len(), 1);
        assert!(!judged[0].body.contains("第五章"));
        assert!(judged[0].body.contains("続きの本文。"));
    }

    /// A role only ever replaces a guess. Image-only and empty are settled from
    /// the text itself, so no judgement can talk the segmenter out of them.
    #[test]
    fn a_role_never_overrides_the_mechanical_classes() {
        let image = doc("xhtml/p-plate.xhtml", img("i001.png"));
        assert_eq!(
            classify_with_role(&image, Some(DocRole::Continuation)),
            DocClass::ImageOnly
        );
        let empty = doc("xhtml/p-blank.xhtml", "   ".to_string());
        assert_eq!(
            classify_with_role(&empty, Some(DocRole::ChapterStart)),
            DocClass::Empty
        );
    }

    /// An empty or short `roles` slice must leave every document it does not
    /// cover on the heuristic path.
    #[test]
    fn missing_roles_fall_back_per_document() {
        let docs = vec![
            header_doc("xhtml/p-001.xhtml", "m001.png", "本文。", "第一章"),
            doc("xhtml/p-002.xhtml", "続き。".to_string()),
        ];
        assert_eq!(segment_with_roles(&docs, &[]), segment(&docs));
        assert_eq!(segment_with_roles(&docs, &[None]), segment(&docs));
    }
}
