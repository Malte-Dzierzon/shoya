//! Status/progress/recovery helpers (moved verbatim from `app/mod.rs`; behavior unchanged).

use std::collections::HashMap;
use std::path::PathBuf;

use crate::model::{AppConfig, ChapterStatus, LogLevel, Project, RunHistoryStatus};
use crate::workspace::Workspace;

/// Title from the first user message, with the scope hint stripped.
/// Render a refine session's transcript as readable markdown for `/export`.
pub(crate) fn refine_session_to_markdown(s: &crate::workspace::refine_session::RefineSession) -> String {
    use crate::llm::Role;
    let title = if s.title.trim().is_empty() {
        s.id.as_str()
    } else {
        s.title.as_str()
    };
    let mut out = format!(
        "# Refine — {title}\n\n*model: {} · {} · {} messages*\n\n",
        s.model,
        s.updated.format("%Y-%m-%d %H:%M"),
        s.messages.len()
    );
    for m in &s.messages {
        let body = m.content.as_deref().unwrap_or("").trim();
        match m.role {
            Role::User => {
                out.push_str("## 🧑 User\n\n");
                out.push_str(body);
                out.push_str("\n\n");
            }
            Role::Assistant => {
                out.push_str("## 🤖 Assistant\n\n");
                if !body.is_empty() {
                    out.push_str(body);
                    out.push_str("\n\n");
                }
                for tc in m.tool_calls.iter().flatten() {
                    out.push_str(&format!("- 🔧 `{}`\n", tc.function.name));
                }
                if m.tool_calls.is_some() {
                    out.push('\n');
                }
            }
            Role::Tool => {
                let clipped: String = body.chars().take(400).collect();
                out.push_str("> ");
                out.push_str(&clipped.replace('\n', "\n> "));
                out.push_str("\n\n");
            }
            Role::System => {}
        }
    }
    out
}

pub(crate) fn refine_session_title(messages: &[crate::llm::Message]) -> String {
    for m in messages {
        if matches!(m.role, crate::llm::Role::User)
            && let Some(content) = &m.content
        {
            let head = content
                .split_once("\n\n(In scope:")
                .map(|(h, _)| h)
                .unwrap_or(content);
            let line = head.lines().next().unwrap_or("").trim();
            if !line.is_empty() {
                return line.chars().take(48).collect();
            }
        }
    }
    "(untitled)".to_string()
}

// Wire strings are relay protocol values, not display copy.
/// One-line System One summary for the activity log: the gate mode plus the
/// judgements actually armed, or `off` when the master switch is down.
pub(crate) fn describe_system_one(s: &crate::model::SystemOne) -> String {
    if !s.enabled {
        return "off".to_string();
    }
    let mut parts = vec![format!("gate {}", s.review_gate.label())];
    parts.extend(
        crate::model::SystemOneFeature::ALL
            .into_iter()
            .filter(|f| s.feature(*f))
            .map(|f| f.label().to_ascii_lowercase()),
    );
    parts.join(" · ")
}

pub(crate) fn remote_chapter_status(s: ChapterStatus) -> &'static str {
    match s {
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

pub(crate) fn remote_chunk_state(s: crate::model::ChunkState) -> &'static str {
    use crate::model::ChunkState as C;
    match s {
        C::Queued => "queued",
        C::Translating => "translating",
        C::Reviewing => "reviewing",
        C::Rejected => "rejected",
        C::Approved => "approved",
        C::Committed => "committed",
        C::NeedsReview => "needs_review",
    }
}

pub(crate) fn remote_agent_role(r: crate::model::AgentRole) -> &'static str {
    use crate::model::AgentRole as R;
    match r {
        R::Orchestrator => "orchestrator",
        R::Translator => "translator",
        R::Reviewer => "reviewer",
    }
}

pub(crate) fn remote_term_policy(p: crate::model::TermPolicy) -> &'static str {
    use crate::model::TermPolicy as P;
    match p {
        P::HardLocked => "hard_locked",
        P::Preferred => "preferred",
        P::Forbidden => "forbidden",
        P::ContextDependent => "context_dependent",
    }
}

pub(crate) fn remote_log_level(l: LogLevel) -> &'static str {
    match l {
        LogLevel::Trace => "trace",
        LogLevel::Info => "info",
        LogLevel::Warn => "warn",
        LogLevel::Error => "error",
    }
}

/// Whole-project recovery progress. Completeness comes from chunk markers on disk,
/// not scanned status, because partial translated files can scan as done.
pub(crate) fn project_prose_progress(project: &Project, cfg: &AppConfig) -> (usize, usize) {
    let mut done = 0;
    let mut total = 0;
    for v in &project.volumes {
        let ws = Workspace::new(project.dir.clone(), v.number);
        for c in &v.chapters {
            if c.kind != crate::model::ChapterKind::Prose {
                continue;
            }
            total += 1;
            if chapter_complete_on_disk(&ws, c.number, cfg) {
                done += 1;
            }
        }
    }
    (done, total)
}

/// True when every source chunk has a translated marker on disk. This mirrors the
/// pipeline's resume accounting and avoids trusting partial translated files.
pub(crate) fn chapter_complete_on_disk(ws: &Workspace, chapter: u32, cfg: &AppConfig) -> bool {
    let raw = std::fs::read_to_string(ws.raw(chapter)).unwrap_or_default();
    if raw.trim().is_empty() {
        return true;
    }
    let translated = std::fs::read_to_string(ws.translated(chapter)).unwrap_or_default();
    // Image-only chapters are written directly to translated/ during import.
    if crate::cleanse::is_image_only(&raw) {
        return !translated.trim().is_empty();
    }
    let chunks = crate::agents::chunk::chunk_chapter(
        &raw,
        cfg.chunk_target_tokens,
        cfg.chunk_hard_cap_tokens,
    );
    if chunks.is_empty() {
        return !translated.trim().is_empty();
    }
    let committed = crate::workspace::translation::committed_chunk_indices_in(&translated);
    chunks.iter().all(|c| committed.contains(&(c.index as u32)))
}

pub(crate) fn done_recovery_chapters(
    project: &Project,
    cp: &crate::workspace::session::SessionCheckpoint,
) -> usize {
    project
        .volumes
        .iter()
        .find(|v| v.number == cp.vol)
        .map(|v| {
            cp.chapters
                .iter()
                .filter(|&&num| {
                    v.chapters.iter().any(|ch| {
                        ch.number == num
                            && matches!(ch.status, ChapterStatus::Done | ChapterStatus::NeedsReview)
                    })
                })
                .count()
        })
        .unwrap_or(0)
}

pub(crate) fn need_review_recovery_chapters(
    project: &Project,
    cp: &crate::workspace::session::SessionCheckpoint,
) -> usize {
    project
        .volumes
        .iter()
        .find(|v| v.number == cp.vol)
        .map(|v| {
            cp.chapters
                .iter()
                .filter(|&&num| {
                    v.chapters.iter().any(|ch| {
                        ch.number == num && matches!(ch.status, ChapterStatus::NeedsReview)
                    })
                })
                .count()
        })
        .unwrap_or(0)
}

/// One-paragraph body for the startup recovery prompt. Flowing prose (no hard
/// newlines) so the modal wraps it cleanly.
pub(crate) fn recovery_body(
    cp: &crate::workspace::session::SessionCheckpoint,
    done: usize,
    total: usize,
) -> String {
    let progress = if done > 0 {
        format!("{done}/{total} chapter(s) already finished")
    } else {
        format!("{total} chapter(s) queued")
    };
    let scope = if cp.whole_project {
        "whole project".to_string()
    } else {
        format!("Vol.{:02}", cp.vol)
    };
    format!(
        "honya didn't shut down cleanly during a translation run — «{}» {scope} · {progress}. Resume picks up from the last committed chunk (finished chunks are skipped, so no tokens are re-spent). Discard forgets this run; Esc keeps it for next launch.",
        cp.project_title
    )
}

pub(crate) fn run_history_status(
    chapters_done: u32,
    chapters_failed: u32,
    chapters_need_review: u32,
    stopped: bool,
) -> RunHistoryStatus {
    if stopped {
        RunHistoryStatus::Stopped
    } else if chapters_failed > 0 && chapters_done == 0 {
        RunHistoryStatus::Failed
    } else if chapters_failed > 0 {
        RunHistoryStatus::Partial
    } else if chapters_need_review > 0 {
        RunHistoryStatus::NeedsReview
    } else {
        RunHistoryStatus::Completed
    }
}

/// Load the glossary as a `jp_term → Thai` map (keys trimmed), for diffing what a
/// run added / changed.
pub(crate) fn glossary_map(ws: &Workspace) -> HashMap<String, String> {
    crate::workspace::glossary::load(ws)
        .into_iter()
        .map(|t| (t.jp_term.trim().to_string(), t.translated_term))
        .collect()
}

/// Diff two glossary snapshots by jp_term: `(added, changed)` jp_terms (sorted,
/// capped). "Added" = a term absent before; "changed" = a term whose translation differs.
pub(crate) fn glossary_delta(
    before: &HashMap<String, String>,
    after: &HashMap<String, String>,
) -> (Vec<String>, Vec<String>) {
    const CAP: usize = 100;
    let mut added = Vec::new();
    let mut changed = Vec::new();
    for (jp, translated) in after {
        match before.get(jp) {
            None => added.push(jp.clone()),
            Some(prev) if prev != translated => changed.push(jp.clone()),
            _ => {}
        }
    }
    added.sort();
    changed.sort();
    added.truncate(CAP);
    changed.truncate(CAP);
    (added, changed)
}

pub(crate) fn chapter_list_preview(chapters: &[u32]) -> String {
    let mut chapters = chapters.to_vec();
    chapters.sort_unstable();
    chapters.dedup();
    let shown: Vec<String> = chapters
        .iter()
        .take(5)
        .map(|chapter| format!("ch {chapter:03}"))
        .collect();
    if chapters.len() > shown.len() {
        format!(
            "{} +{} more",
            shown.join(", "),
            chapters.len() - shown.len()
        )
    } else {
        shown.join(", ")
    }
}

pub(crate) fn chapter_ids_list_preview(ids: &[(u32, u32)]) -> String {
    let mut ids = ids.to_vec();
    ids.sort_unstable();
    ids.dedup();
    let shown: Vec<String> = ids
        .iter()
        .take(5)
        .map(|(vol, ch)| format!("Vol.{vol:02} ch {ch:03}"))
        .collect();
    if ids.len() > shown.len() {
        format!("{} +{} more", shown.join(", "), ids.len() - shown.len())
    } else {
        shown.join(", ")
    }
}

/// The working root we scan for projects / importable source files. Falls back to `.`.
pub(crate) fn working_root() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// Compact chapter-status tag for the Reader jump picker labels.
pub(crate) fn status_tag(status: ChapterStatus) -> &'static str {
    match status {
        ChapterStatus::Pending => "·",
        ChapterStatus::Chunking | ChapterStatus::Translating | ChapterStatus::Reviewing => "…",
        ChapterStatus::Appended | ChapterStatus::Done => "done",
        ChapterStatus::NeedsReview => "review",
        ChapterStatus::Failed => "failed",
        ChapterStatus::Paused => "paused",
        ChapterStatus::Partial => "partial",
    }
}

/// Filesystem-safe slug: ASCII lowered, punctuation collapsed, CJK/Thai preserved.
pub fn slugify(title: &str) -> String {
    let mut out = String::with_capacity(title.len());
    let mut prev_dash = false;
    for ch in title.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if ch.is_ascii() {
            if !prev_dash && !out.is_empty() {
                out.push('-');
                prev_dash = true;
            }
        } else {
            out.push(ch);
            prev_dash = false;
        }
    }
    // Windows path components cannot end with '.' or ' '.
    let trimmed = out
        .trim_matches('-')
        .trim_end_matches(['.', ' '])
        .to_string();
    if trimmed.is_empty() {
        return "project".to_string();
    }
    // Avoid Windows device basenames, case-insensitive and before any extension.
    const RESERVED: &[&str] = &[
        "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
        "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
    ];
    let stem = trimmed
        .split('.')
        .next()
        .unwrap_or(&trimmed)
        .to_ascii_lowercase();
    if RESERVED.contains(&stem.as_str()) {
        format!("_{trimmed}")
    } else {
        trimmed
    }
}
