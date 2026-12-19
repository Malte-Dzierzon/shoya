//! Gather one volume's translated chapters and metadata for export renderers.
//! `translation::export_prose` strips chunk markers/review banners; leading
//! headings become chapter titles, and non-fatal gaps become warnings.

use std::collections::BTreeSet;
use std::path::PathBuf;

use crate::model::{
    Chapter, ChapterKind, ChapterStatus, DEFAULT_EXPORT_LABELS, ExportLabels, LanguageCode,
    TargetLanguage, export_labels_for,
};
use crate::workspace::{Workspace, translation, volume};

use super::blocks;

/// One volume gathered for export.
#[derive(Debug, Clone)]
pub struct ExportBook {
    pub project_title: String,
    pub project_id: String,
    pub volume_number: u32,
    pub volume_label: Option<String>,
    pub translated_synopsis: String,
    /// BCP-47 language of the output.
    pub language: String,
    pub chapters: Vec<ExportChapter>,
    /// Absolute path to the project's shared `images/` directory (image source).
    pub images_dir: PathBuf,
    /// Every image basename actually present on disk and referenced by a chapter,
    /// sorted; the set every renderer embeds / manifests.
    pub images: Vec<String>,
    /// Human-readable, non-fatal notes (skipped/NeedsReview chapters, missing images).
    pub warnings: Vec<String>,
    /// Chapter labels (`ch_NNN “title”`) whose status is `NeedsReview`;
    /// the typed EPUB gate reads this field, never the warning text.
    pub needs_review_chapters: Vec<String>,
}

/// One chapter's cleaned body for export.
#[derive(Debug, Clone)]
pub struct ExportChapter {
    pub number: u32,
    /// Display title — the translated heading when present, else the scan title.
    pub title: String,
    /// Cleaned Markdown body (markers + QA banner stripped, leading title removed).
    pub markdown: String,
    /// Spine hrefs this chapter was segmented from (per-volume map).
    /// Empty for old projects — export falls back to the template builder.
    pub spine_hrefs: Vec<String>,
}

/// Generated export labels for this book's language: the target
/// profile's words (U5), or the default English wording when the code
/// is generic or unparseable (the pre-U5 else-branch behaviour).
impl ExportBook {
    pub(crate) fn export_labels(&self) -> ExportLabels {
        LanguageCode::new(&self.language)
            .map(|code| export_labels_for(&code))
            .unwrap_or(DEFAULT_EXPORT_LABELS)
    }

    pub fn display_title(&self) -> String {
        format!(
            "{} — {} {:02}",
            self.project_title,
            self.export_labels().volume,
            self.volume_number
        )
    }

    pub fn synopsis_heading(&self) -> &'static str {
        self.export_labels().synopsis
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn gather_for_language(
    ws: &Workspace,
    project_title: &str,
    project_id: &str,
    vol: u32,
    vol_label: Option<String>,
    chapters: &[Chapter],
    target_language: TargetLanguage,
) -> ExportBook {
    let vol_data = volume::load(ws);
    let images_dir = ws.images_dir();

    let mut out_chapters = Vec::new();
    let mut warnings = Vec::new();
    let mut needs_review_chapters: Vec<String> = Vec::new();
    let mut all_images: BTreeSet<String> = BTreeSet::new();

    for ch in chapters {
        let raw = translation::read_translated(ws, ch.number).await;
        let cleaned = translation::export_prose(&raw);
        let label = format!("ch_{:03} “{}”", ch.number, ch.title);

        if cleaned.trim().is_empty() {
            // Empty/front-matter chapters are allowed to stay blank.
            if ch.kind != ChapterKind::Empty {
                warnings.push(format!("{label} — no translation (skipped)"));
            }
            continue;
        }

        match ch.status {
            ChapterStatus::NeedsReview => {
                needs_review_chapters.push(label.clone());
                warnings.push(format!(
                    "{label} — still NeedsReview; run consistency scan / repair before EPUB export"
                ));
            }
            ChapterStatus::Failed => warnings.push(format!("{label} — failed run (partial)")),
            ChapterStatus::Pending => warnings.push(format!("{label} — still Pending (partial)")),
            ChapterStatus::Partial => {
                warnings.push(format!("{label} — translation incomplete (partial)"))
            }
            _ => {}
        }

        let (heading_title, body) = blocks::split_leading_title(&cleaned);
        let title = heading_title
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| ch.title.clone());

        // Only embed files that still exist on disk.
        for file in blocks::referenced_images(&body) {
            if images_dir.join(&file).is_file() {
                all_images.insert(file);
            } else {
                warnings.push(format!("{label} — image not found: {file}"));
            }
        }

        out_chapters.push(ExportChapter {
            number: ch.number,
            title,
            markdown: body,
            spine_hrefs: ch.spine_hrefs.clone(),
        });
    }

    ExportBook {
        project_title: project_title.to_string(),
        project_id: project_id.to_string(),
        volume_number: vol,
        volume_label: vol_label,
        translated_synopsis: vol_data.translated_synopsis,
        language: target_language.code().to_string(),
        chapters: out_chapters,
        images_dir,
        images: all_images.into_iter().collect(),
        warnings,
        needs_review_chapters,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::UsageStats;

    fn chapter(number: u32, title: &str, kind: ChapterKind, status: ChapterStatus) -> Chapter {
        Chapter {
            number,
            title: title.to_string(),
            kind,
            status,
            source_segments: 0,
            total_chunks: 0,
            committed_chunks: 0,
            skipped_chunks: 0,
            last_run: None,
            usage: UsageStats::default(),
            spine_hrefs: Vec::new(),
        }
    }

    #[tokio::test]
    async fn gather_strips_banner_and_warns_on_incomplete() {
        let root = std::env::temp_dir().join(format!("shoya_gather_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let ws = Workspace::new(root.clone(), 1);
        std::fs::create_dir_all(ws.vol_dir.join("translated")).unwrap();

        std::fs::write(
            ws.translated(1),
            "<!-- honya:chunk 0 -->\n\
             <!-- honya:review-needed -->\n\
             > ⚠️ **[REVIEW NEEDED]** chunk 1 — แปลไม่ผ่าน\n\
             >\n\
             > เหตุผลจากผู้ตรวจ: เพราะเหตุผล\n\
             เนื้อหาไทยที่ดี\n",
        )
        .unwrap();
        std::fs::write(ws.translated(3), "<!-- honya:chunk 0 -->\nบทที่สาม\n").unwrap();

        let chapters = vec![
            chapter(1, "หนึ่ง", ChapterKind::Prose, ChapterStatus::NeedsReview),
            chapter(2, "สอง", ChapterKind::Prose, ChapterStatus::Pending),
            chapter(3, "สาม", ChapterKind::Prose, ChapterStatus::Done),
        ];
        let book = gather_for_language(
            &ws,
            "โปรเจกต์",
            "proj",
            1,
            None,
            &chapters,
            TargetLanguage::Thai,
        )
        .await;

        assert_eq!(book.chapters.len(), 2);
        let ch1 = &book.chapters[0];
        assert_eq!(ch1.number, 1);
        assert!(!ch1.markdown.contains("REVIEW NEEDED"));
        assert!(!ch1.markdown.contains("honya:chunk"));
        assert!(ch1.markdown.contains("เนื้อหาไทยที่ดี"));
        assert!(book.warnings.iter().any(|w| w.contains("NeedsReview")));
        assert!(
            book.needs_review_chapters
                .iter()
                .any(|c| c.contains("ch_001")),
            "typed NeedsReview field carries the chapter label: {:?}",
            book.needs_review_chapters
        );
        assert!(
            book.warnings
                .iter()
                .any(|w| w.contains("consistency") && w.contains("repair")),
            "NeedsReview warning must point at consistency scan / repair: {:?}",
            book.warnings
        );
        assert!(book.warnings.iter().any(|w| w.contains("no translation")));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn english_export_uses_english_metadata_labels() {
        let book = ExportBook {
            project_title: "Night Shadow".to_string(),
            project_id: "night-shadow".to_string(),
            volume_number: 2,
            volume_label: None,
            translated_synopsis: "Synopsis".to_string(),
            language: TargetLanguage::English.code().to_string(),
            chapters: Vec::new(),
            images_dir: PathBuf::new(),
            images: Vec::new(),
            warnings: Vec::new(),
            needs_review_chapters: Vec::new(),
        };
        assert_eq!(book.display_title(), "Night Shadow — Volume 02");
        assert_eq!(book.synopsis_heading(), "Synopsis");
    }

    /// P3.3: gather one Done chapter written on disk for `target` and
    /// return the book (temp root removed before return; the book owns
    /// its strings, only `images_dir` points back at the removed root).
    async fn gather_one_done_chapter(
        suffix: &str,
        title: &str,
        body: &str,
        target: TargetLanguage,
    ) -> ExportBook {
        let root =
            std::env::temp_dir().join(format!("shoya_gather_{suffix}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let ws = Workspace::new(root.clone(), 1);
        std::fs::create_dir_all(ws.vol_dir.join("translated")).unwrap();
        std::fs::write(ws.translated(1), body).unwrap();
        let chapters = vec![chapter(1, title, ChapterKind::Prose, ChapterStatus::Done)];
        let book = gather_for_language(&ws, "Roman", "roman", 1, None, &chapters, target).await;
        let _ = std::fs::remove_dir_all(&root);
        book
    }

    #[tokio::test]
    async fn german_gather_uses_german_labels_and_language_code() {
        let book = gather_one_done_chapter(
            "de_labels",
            "Kapitel Eins",
            "# Kapitel Eins\n\nDer Wind über dem Hafen war kalt.\n",
            TargetLanguage::German,
        )
        .await;
        assert_eq!(book.language, "de");
        assert_eq!(book.display_title(), "Roman — Band 01");
        assert_eq!(book.synopsis_heading(), "Klappentext");
        assert_eq!(book.export_labels().contents, "Inhalt");
        assert_eq!(book.chapters.len(), 1);
        assert_eq!(book.chapters[0].title, "Kapitel Eins");
        assert!(
            book.chapters[0]
                .markdown
                .contains("Der Wind über dem Hafen war kalt.")
        );
        assert!(book.warnings.is_empty(), "{:?}", book.warnings);
        assert!(book.needs_review_chapters.is_empty());
    }

    #[tokio::test]
    async fn french_gather_uses_french_labels_and_language_code() {
        let book = gather_one_done_chapter(
            "fr_labels",
            "Chapitre Un",
            "# Chapitre Un\n\nLe vent sur le port était froid.\n",
            TargetLanguage::French,
        )
        .await;
        assert_eq!(book.language, "fr");
        assert_eq!(book.display_title(), "Roman — Tome 01");
        assert_eq!(book.synopsis_heading(), "Résumé");
        assert_eq!(book.export_labels().contents, "Sommaire");
        assert_eq!(book.chapters.len(), 1);
        assert_eq!(book.chapters[0].title, "Chapitre Un");
        assert!(
            book.chapters[0]
                .markdown
                .contains("Le vent sur le port était froid.")
        );
        assert!(book.warnings.is_empty(), "{:?}", book.warnings);
        assert!(book.needs_review_chapters.is_empty());
    }

    #[tokio::test]
    async fn generic_es_gather_keeps_code_and_falls_back_to_default_labels() {
        let es = TargetLanguage::new(crate::model::LanguageCode::new("es").unwrap());
        let book = gather_one_done_chapter(
            "es_labels",
            "Capítulo Uno",
            "# Capítulo Uno\n\nEl viento sobre el puerto era frío.\n",
            es,
        )
        .await;
        assert_eq!(book.language, "es");
        assert_eq!(book.display_title(), "Roman — Volume 01");
        assert_eq!(book.synopsis_heading(), "Synopsis");
        assert_eq!(book.export_labels().contents, "Contents");
        assert_eq!(book.chapters.len(), 1);
        assert_eq!(book.chapters[0].title, "Capítulo Uno");
        assert!(
            book.chapters[0]
                .markdown
                .contains("El viento sobre el puerto era frío.")
        );
        assert!(book.warnings.is_empty(), "{:?}", book.warnings);
        assert!(book.needs_review_chapters.is_empty());
    }
}
