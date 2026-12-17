//! Project, volume and chapter domain types (from model.rs; unchanged).

use std::path::PathBuf;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use super::models::ModelSet;
use super::settings::{SourceLanguage, TargetLanguage};
use super::types::UsageStats;

/// Projects that predate the `target_language` field were always Thai; keeps
/// old shelves and PROJECT.md files scanning exactly as before.
fn legacy_thai_language() -> TargetLanguage {
    TargetLanguage::Thai
}

/// Projects without the `literary_profile` field predate U13 and are
/// literary; keeps old PROJECT.md files scanning exactly as before.
fn default_literary_profile() -> bool {
    true
}

/// One imported light-novel project = one directory under the working root.
/// Mirrors: project/{PROJECT.md,CHARACTERS.md,GLOSSARY.md,STYLE.md,/images,/Vol_NN/...}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Project {
    /// Stable slug = directory name, e.g. "re-zero".
    pub id: String,
    /// Absolute path to the project directory.
    pub dir: PathBuf,
    /// Display title from PROJECT.md (falls back to id).
    pub title: String,
    /// Target-language title, empty until set.
    #[serde(default, alias = "title_th")]
    pub translated_title: String,
    /// Language this project is translated into. Older projects default to Thai.
    #[serde(default = "legacy_thai_language")]
    pub target_language: TargetLanguage,
    /// Language the raw chapters are written in. Older projects default to Japanese.
    #[serde(default)]
    pub source_language: SourceLanguage,
    /// Domain profile (U13): `true` keeps the literary framing (roster,
    /// POV carry, curator); `false` is generic text (no schema forcing,
    /// no roster files). Legacy projects default to literary.
    #[serde(default = "default_literary_profile")]
    pub literary_profile: bool,
    #[serde(default)]
    pub created: Option<DateTime<Utc>>,
    #[serde(default)]
    pub touched: Option<DateTime<Utc>>,
    /// Volumes discovered on disk (Vol_01, Vol_02, ...), ascending.
    #[serde(default)]
    pub volumes: Vec<Volume>,
    /// Per-project model overrides (None => use AppConfig defaults).
    #[serde(default)]
    pub models: Option<ModelSet>,
}

/// One volume directory: Vol_NN/{VOLUME.md,/raw/ch_NNN.md,/translated/ch_NNN.md}.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Volume {
    /// 1-based volume number (Vol_01 => 1).
    pub number: u32,
    /// Absolute path to the volume directory.
    pub dir: PathBuf,
    /// Optional volume label from VOLUME.md, e.g. "黎明".
    #[serde(default)]
    pub label: Option<String>,
    /// Chapters in reading order (spine order), ascending by `number`.
    #[serde(default)]
    pub chapters: Vec<Chapter>,
}

/// One chapter unit. `number` maps to ch_{number:03}.md in raw/ and translated/.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Chapter {
    /// 1-based chapter number within the volume.
    pub number: u32,
    /// Display title (from EPUB TOC), e.g. "第三章 影の中で".
    pub title: String,
    /// Prose vs illustration-only vs front/back matter.
    pub kind: ChapterKind,
    /// Lifecycle status (derived from disk state + live pipeline events).
    pub status: ChapterStatus,
    /// Source sentence/segment count for display (best-effort).
    #[serde(default)]
    pub source_segments: u32,
    /// Chunk count once chunked (0 until Chunking completes).
    #[serde(default)]
    pub total_chunks: u32,
    /// Chunks fully committed to translated/ch_NNN.md.
    #[serde(default)]
    pub committed_chunks: u32,
    /// Chunks committed flagged-for-review with *no* usable translation — the
    /// Translator never produced acceptable Thai, so the chunk was skipped after
    /// max attempts and only its marker/banner landed. A `NeedsReview` chapter
    /// with `skipped_chunks > 0` is partially translated (content is missing),
    /// not merely unreviewed.
    #[serde(default)]
    pub skipped_chunks: u32,
    /// Last time this chapter's status changed.
    #[serde(default)]
    pub last_run: Option<DateTime<Utc>>,
    /// Cumulative lifetime usage (tokens / cost / tool calls) charged to this
    /// chapter across every run. Loaded from VOLUME.md's data block on scan.
    #[serde(default)]
    pub usage: UsageStats,
    /// Archive-relative spine hrefs this chapter was segmented from
    /// (e.g. `OEBPS/Text/ch01.xhtml`). Vec because one logical chapter can
    /// absorb multiple spine docs. Empty for old projects / non-EPUB imports.
    #[serde(default)]
    pub spine_hrefs: Vec<String>,
}

impl Chapter {
    /// A flagged chapter that is also missing translated content: it reached
    /// `NeedsReview` because one or more chunks were skipped (committed empty)
    /// rather than merely committed unreviewed. Drives the "partial" indicator.
    pub fn is_partial_review(&self) -> bool {
        self.status == ChapterStatus::NeedsReview && self.skipped_chunks > 0
    }

    /// Chunks that carry translated text (committed total minus skipped-empty chunks).
    pub fn translated_chunks(&self) -> u32 {
        self.committed_chunks.saturating_sub(self.skipped_chunks)
    }
}

impl Volume {
    /// Lifetime usage for the volume = sum of every chapter's usage.
    pub fn usage_total(&self) -> UsageStats {
        let mut t = UsageStats::default();
        for c in &self.chapters {
            t.add(&c.usage);
        }
        t
    }
}

impl Project {
    /// Lifetime usage for the project = sum of every volume's usage.
    pub fn usage_total(&self) -> UsageStats {
        let mut t = UsageStats::default();
        for v in &self.volumes {
            t.add(&v.usage_total());
        }
        t
    }

    /// Live translation progress across every volume, counting only prose chapters
    /// (image-only / empty pages need no agent work, so they never gate "done").
    /// Draft until the first prose chapter completes or a run is active; Done once
    /// every prose chapter is complete.
    pub fn translation_progress(&self) -> TranslationProgress {
        let mut total = 0u32;
        let mut done = 0u32;
        let mut active = false;
        for v in &self.volumes {
            for c in &v.chapters {
                if c.kind != ChapterKind::Prose {
                    continue;
                }
                total += 1;
                if c.status.is_complete() {
                    done += 1;
                } else if c.status.is_active() || c.status == ChapterStatus::Paused {
                    active = true;
                }
            }
        }
        let status = if total == 0 {
            ProjectStatus::Draft
        } else if done == total {
            ProjectStatus::Done
        } else if done > 0 || active {
            ProjectStatus::InProgress
        } else {
            ProjectStatus::Draft
        };
        TranslationProgress {
            status,
            done,
            total,
        }
    }
}

/// What sort of content a chapter holds — decides whether agents run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChapterKind {
    /// Translatable prose.
    Prose,
    /// Illustration-only page: image links copied straight to translated/, agents skipped.
    ImageOnly,
    /// Blank/front-matter/back-matter with no translatable text.
    Empty,
}

/// Chapter lifecycle (chapter granularity; chunk granularity is `ChunkState`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChapterStatus {
    Pending,     // queued, untouched
    Chunking,    // slicing raw md into chunks
    Translating, // active chunk at Translator
    Reviewing,   // active chunk at Reviewer
    Appended,    // all chunks approved + written
    Done,        // metadata finalized (recap etc.)
    NeedsReview, // completed, but ≥1 chunk was committed without passing review
    Failed,      // a chunk hit max retries / hard error
    Paused,      // run paused with this chapter mid-flight
    Partial,     // some chunks on disk but not all — run stopped/failed mid-chapter
}

impl ChapterStatus {
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            ChapterStatus::Done | ChapterStatus::NeedsReview | ChapterStatus::Failed
        )
    }
    pub fn is_active(self) -> bool {
        matches!(
            self,
            ChapterStatus::Chunking | ChapterStatus::Translating | ChapterStatus::Reviewing
        )
    }
    /// Completed with translated output written — clean (`Done`) or flagged
    /// (`NeedsReview`), but not `Failed`. Drives project-level progress.
    pub fn is_complete(self) -> bool {
        matches!(self, ChapterStatus::Done | ChapterStatus::NeedsReview)
    }
}

/// Project-wide translation progress, derived live from chapter statuses across
/// every volume. Surfaced as the STYLE.md / PROJECT.md status line and the
/// Project tab Context panel — replaces the old hardcoded "draft" stub.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectStatus {
    /// Imported, but no prose chapter has been translated yet.
    Draft,
    /// Some prose chapters are translated (or a run is in flight), but not all.
    InProgress,
    /// Every translatable (prose) chapter is complete.
    Done,
}

impl ProjectStatus {
    /// Bilingual label for the Markdown status line (matches the Thai-localized files).
    pub fn label_th(self) -> &'static str {
        match self {
            ProjectStatus::Draft => "ฉบับร่าง (draft)",
            ProjectStatus::InProgress => "กำลังแปล (in progress)",
            ProjectStatus::Done => "เสร็จสมบูรณ์ (done)",
        }
    }
    /// Terse English label for the Context panel.
    pub fn label_en(self) -> &'static str {
        match self {
            ProjectStatus::Draft => "draft",
            ProjectStatus::InProgress => "in progress",
            ProjectStatus::Done => "done",
        }
    }
    /// Machine value persisted to the STYLE.md data block.
    pub fn slug(self) -> &'static str {
        match self {
            ProjectStatus::Draft => "draft",
            ProjectStatus::InProgress => "in_progress",
            ProjectStatus::Done => "done",
        }
    }
}

/// Snapshot of translation progress: status + completed/total translatable chapters.
#[derive(Debug, Clone, Copy)]
pub struct TranslationProgress {
    pub status: ProjectStatus,
    /// Prose chapters complete (`Done` or `NeedsReview`).
    pub done: u32,
    /// Translatable (prose) chapters total.
    pub total: u32,
}

/// Per-chunk sub-state (the inner loop the Translate screen renders as rows).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChunkState {
    Queued,
    Translating,
    Reviewing,
    Rejected, // transient: feedback received, about to retry
    Approved,
    Committed,   // appended to ch_NNN.md
    NeedsReview, // committed unreviewed after exhausting attempts (flagged in-file)
}
