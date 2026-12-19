//! Read-only project DTOs and handlers over the canonical Rust scan.
//!
//! Counting semantics deliberately reuse the domain derivations instead of
//! mirroring the Python shelf scan: progress comes from
//! [`Project::translation_progress`] (prose chapters, `Done` +
//! `NeedsReview` complete — the same done/total the Streamlit overview
//! shows), counts bucket every chapter by its scanned
//! [`ChapterStatus`].

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use serde::Serialize;

use crate::model::{Chapter, ChapterKind, ChapterStatus, Project};
use crate::web::WebState;
use crate::workspace::scan;

/// Per-status chapter buckets over all chapters (every kind). The buckets
/// always sum to `total`.
#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct ChapterCounts {
    pub total: u32,
    /// `Done` + `Appended` — translated output written, no review flag.
    pub done: u32,
    pub needs_review: u32,
    pub failed: u32,
    pub pending: u32,
    /// `Chunking` / `Translating` / `Reviewing` / `Paused`.
    pub active: u32,
    /// `Partial` — some chunks on disk, run stopped mid-chapter.
    pub partial: u32,
}

impl ChapterCounts {
    fn add_chapter(&mut self, chapter: &Chapter) {
        self.total += 1;
        match chapter.status {
            ChapterStatus::Done | ChapterStatus::Appended => self.done += 1,
            ChapterStatus::NeedsReview => self.needs_review += 1,
            ChapterStatus::Failed => self.failed += 1,
            ChapterStatus::Pending => self.pending += 1,
            ChapterStatus::Chunking
            | ChapterStatus::Translating
            | ChapterStatus::Reviewing
            | ChapterStatus::Paused => self.active += 1,
            ChapterStatus::Partial => self.partial += 1,
        }
    }

    fn of_project(project: &Project) -> Self {
        let mut counts = Self::default();
        for volume in &project.volumes {
            for chapter in &volume.chapters {
                counts.add_chapter(chapter);
            }
        }
        counts
    }
}

/// Prose-only translation progress (canonical domain derivation).
#[derive(Debug, Clone, Serialize)]
pub struct ProgressView {
    /// `draft` | `in_progress` | `done` ([`crate::model::ProjectStatus::slug`]).
    pub status: &'static str,
    pub done: u32,
    pub total: u32,
}

/// One project row for the list endpoint / overview header.
#[derive(Debug, Clone, Serialize)]
pub struct ProjectSummary {
    /// Directory name (stable slug).
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub translated_title: String,
    /// Source-language display label (`Auto`, `Japanese`, …).
    pub source_language: String,
    /// Target-language code (`de`, `en`, …).
    pub target_language: String,
    pub dir: String,
    pub volume_count: usize,
    pub progress: ProgressView,
    pub counts: ChapterCounts,
    /// Live-run state (lockfile/session), read fresh per request.
    pub run: crate::web::guard::RunView,
    /// Full `PROJECT.md` body above the data block (synopsis editor).
    pub bio_body: String,
    /// Display excerpt: scaffold lines removed, cut at a word boundary.
    pub bio_excerpt: String,
}

/// One chapter row in the overview detail.
#[derive(Debug, Clone, Serialize)]
pub struct ChapterView {
    pub number: u32,
    pub title: String,
    /// `prose` | `image_only` | `empty`.
    pub kind: &'static str,
    /// Snake-case [`ChapterStatus`] (`pending`, `done`, `needs_review`, …).
    pub status: &'static str,
    pub source_segments: u32,
    pub total_chunks: u32,
    pub committed_chunks: u32,
    pub skipped_chunks: u32,
    /// Translated output exists on disk (committed chunks or a translated file).
    pub has_translated: bool,
}

/// One volume with its chapters and bucket counts.
#[derive(Debug, Clone, Serialize)]
pub struct VolumeOverview {
    pub number: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub dir: String,
    pub counts: ChapterCounts,
    pub chapters: Vec<ChapterView>,
}

/// Full read-only overview for one project.
#[derive(Debug, Clone, Serialize)]
pub struct ProjectOverview {
    #[serde(flatten)]
    pub summary: ProjectSummary,
    pub volumes: Vec<VolumeOverview>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProjectList {
    pub projects: Vec<ProjectSummary>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ErrorBody {
    pub error: String,
}

fn kind_str(kind: ChapterKind) -> &'static str {
    match kind {
        ChapterKind::Prose => "prose",
        ChapterKind::ImageOnly => "image_only",
        ChapterKind::Empty => "empty",
    }
}

fn status_str(status: ChapterStatus) -> &'static str {
    match status {
        ChapterStatus::Pending => "pending",
        ChapterStatus::Chunking => "chunking",
        ChapterStatus::Translating => "translating",
        ChapterStatus::Reviewing => "reviewing",
        ChapterStatus::Appended => "appended",
        ChapterStatus::Done => "done",
        ChapterStatus::NeedsReview => "needs_review",
        ChapterStatus::Failed => "failed",
        ChapterStatus::Paused => "paused",
        ChapterStatus::Partial => "partial",
    }
}

fn target_code(project: &Project) -> String {
    serde_json::to_value(project.target_language)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_else(|| project.target_language.label().to_string())
}

/// Scaffold lines the importer writes into `PROJECT.md` — never a synopsis.
/// Mirrors `clean_bio_body`'s skip list in the Streamlit reference.
const BIO_SKIP_PREFIXES: &[&str] = &[
    "- **Translated title:**",
    "- **Created:**",
    "- **Status:**",
    "- **Translation language:**",
    "- **CHARACTERS.md**",
    "- **GLOSSARY.md**",
    "- **STYLE.md**",
    "- `CHARACTERS.md`",
    "- `GLOSSARY.md`",
    "- `STYLE.md`",
];

/// `(full_body, excerpt)`: body above the data block, excerpt with scaffold
/// lines dropped and a clean 280-char cut at a word boundary.
pub(crate) fn bio_of(project_dir: &std::path::Path) -> (String, String) {
    let body = crate::workspace::io::data_block::read_body(&project_dir.join("PROJECT.md"));
    let cleaned: Vec<&str> = body
        .lines()
        .filter(|line| {
            let stripped = line.trim();
            !BIO_SKIP_PREFIXES.iter().any(|p| stripped.starts_with(p))
                && !stripped.contains("No synopsis yet")
        })
        .collect();
    let paras: Vec<&str> = cleaned
        .iter()
        .map(|l| l.trim())
        .filter(|l| {
            !l.is_empty() && !l.starts_with('#') && !l.contains('|') && l.chars().any(|c| c != '-')
        })
        .collect();
    let joined = paras.join(" ");
    let excerpt = if joined.chars().count() > 280 {
        let cut: String = joined.chars().take(279).collect();
        match cut.rfind(' ') {
            Some(idx) if idx > 0 => format!("{}…", &cut[..idx]),
            _ => format!("{cut}…"),
        }
    } else {
        joined
    };
    (body, excerpt)
}

pub(crate) fn summary_of(project: &Project) -> ProjectSummary {
    let progress = project.translation_progress();
    let (bio_body, bio_excerpt) = bio_of(&project.dir);
    ProjectSummary {
        id: project.id.clone(),
        title: project.title.clone(),
        translated_title: project.translated_title.clone(),
        source_language: project.source_language.label().to_string(),
        target_language: target_code(project),
        dir: project.dir.display().to_string(),
        volume_count: project.volumes.len(),
        progress: ProgressView {
            status: progress.status.slug(),
            done: progress.done,
            total: progress.total,
        },
        counts: ChapterCounts::of_project(project),
        run: crate::web::guard::live_run(&project.dir),
        bio_body,
        bio_excerpt,
    }
}

pub(crate) fn overview_of(project: Project) -> ProjectOverview {
    let summary = summary_of(&project);
    let volumes = project
        .volumes
        .iter()
        .map(|volume| {
            let mut counts = ChapterCounts::default();
            let chapters = volume
                .chapters
                .iter()
                .map(|chapter| {
                    counts.add_chapter(chapter);
                    ChapterView {
                        number: chapter.number,
                        title: chapter.title.clone(),
                        kind: kind_str(chapter.kind),
                        status: status_str(chapter.status),
                        source_segments: chapter.source_segments,
                        total_chunks: chapter.total_chunks,
                        committed_chunks: chapter.committed_chunks,
                        skipped_chunks: chapter.skipped_chunks,
                        has_translated: chapter.committed_chunks > 0
                            || volume
                                .dir
                                .join("translated")
                                .join(format!("ch_{:03}.md", chapter.number))
                                .is_file(),
                    }
                })
                .collect();
            VolumeOverview {
                number: volume.number,
                label: volume.label.clone(),
                dir: volume.dir.display().to_string(),
                counts,
                chapters,
            }
        })
        .collect();
    ProjectOverview { summary, volumes }
}

/// Scan the shelf off the async runtime (sync `std::fs` walk); a panicked
/// scan degrades to an empty shelf rather than dropping the handler.
pub(crate) async fn scan_shelf(shelf: std::path::PathBuf) -> Vec<Project> {
    match tokio::task::spawn_blocking(move || scan::scan_projects(&shelf)).await {
        Ok(projects) => projects,
        Err(err) => {
            eprintln!("shoya web: shelf scan failed: {err}");
            Vec::new()
        }
    }
}

/// `GET /api/projects` — every project under the shelf root, ascending id.
pub async fn list_projects(State(state): State<WebState>) -> Json<ProjectList> {
    let projects = scan_shelf(state.shelf_path()).await;
    Json(ProjectList {
        projects: projects.iter().map(summary_of).collect(),
    })
}

/// `GET /api/projects/{id}/overview` — progress + per-volume chapter rows.
/// The id is matched against scanned projects (never joined into a path),
/// so unknown or hostile ids simply 404.
pub async fn project_overview(
    State(state): State<WebState>,
    Path(id): Path<String>,
) -> Result<Json<ProjectOverview>, (StatusCode, Json<ErrorBody>)> {
    let projects = scan_shelf(state.shelf_path()).await;
    match projects.into_iter().find(|project| project.id == id) {
        Some(project) => Ok(Json(overview_of(project))),
        None => Err((
            StatusCode::NOT_FOUND,
            Json(ErrorBody {
                error: format!("project not found: {id}"),
            }),
        )),
    }
}

/// Fresh scan + lookup by stable id; `None` for unknown/hostile ids
/// (never joined into a path). Shared by every project-scoped handler.
pub(crate) async fn find_project(state: &WebState, id: &str) -> Option<Project> {
    scan_shelf(state.shelf_path())
        .await
        .into_iter()
        .find(|project| project.id == id)
}

/// First cover image under `<project>/images/` (extension order mirrors
/// Streamlit `find_cover`: png, jpg, jpeg, webp; alphabetical first hit).
pub(crate) fn find_cover(project_dir: &std::path::Path) -> Option<std::path::PathBuf> {
    for ext in ["png", "jpg", "jpeg", "webp"] {
        let mut hits: Vec<std::path::PathBuf> = match std::fs::read_dir(project_dir.join("images"))
        {
            Ok(entries) => entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case(ext))
                })
                .collect(),
            Err(_) => Vec::new(),
        };
        if !hits.is_empty() {
            hits.sort();
            return hits.into_iter().next();
        }
    }
    None
}
