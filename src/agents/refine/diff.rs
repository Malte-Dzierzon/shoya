//! Refine file-edit helpers (from `refine.rs`; unchanged).

use crate::workspace::{Workspace, translation, volume};

/// Diff preview clipped for transcript display.
pub(super) fn edit_diff_snippet(pairs: &[(&str, &str)]) -> String {
    let mut s = String::from("```diff\n");
    for (old, new) in pairs {
        for line in old.lines().take(8) {
            s.push_str("- ");
            s.push_str(line);
            s.push('\n');
        }
        for line in new.lines().take(8) {
            s.push_str("+ ");
            s.push_str(line);
            s.push('\n');
        }
    }
    s.push_str("```");
    s
}


/// Approval summary/diff for mutating chapter-edit tools.
pub(super) fn approval_preview(name: &str, args: &str) -> Option<(String, String)> {
    let v: serde_json::Value = serde_json::from_str(args).ok()?;
    let s = |k: &str| {
        v.get(k)
            .and_then(|x| x.as_str())
            .unwrap_or_default()
            .to_string()
    };
    let ch = || v.get("ch").and_then(|x| x.as_u64()).unwrap_or(0);
    match name {
        "edit_chapter" => {
            let (old, new) = (s("old"), s("new"));
            Some((
                format!("edit chapter {}", ch()),
                edit_diff_snippet(&[(old.as_str(), new.as_str())]),
            ))
        }
        "multi_edit_chapter" => {
            let pairs: Vec<(String, String)> = v
                .get("edits")
                .and_then(|x| x.as_array())
                .map(|a| {
                    a.iter()
                        .map(|e| {
                            (
                                e.get("old")
                                    .and_then(|x| x.as_str())
                                    .unwrap_or("")
                                    .to_string(),
                                e.get("new")
                                    .and_then(|x| x.as_str())
                                    .unwrap_or("")
                                    .to_string(),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default();
            let refs: Vec<(&str, &str)> = pairs
                .iter()
                .map(|(o, n)| (o.as_str(), n.as_str()))
                .collect();
            Some((
                format!("apply {} edit(s) to chapter {}", pairs.len(), ch()),
                edit_diff_snippet(&refs),
            ))
        }
        "replace_chapter_text" => {
            let preview: String = s("new_text").chars().take(800).collect();
            Some((
                format!("replace ALL text of chapter {}", ch()),
                format!("```\n{preview}\n```"),
            ))
        }
        "replace_across_project" => {
            if v.get("dry_run").and_then(|x| x.as_bool()).unwrap_or(false) {
                return None;
            }
            Some((
                format!(
                    "replace across project: \"{}\" → \"{}\"",
                    s("find"),
                    s("replace")
                ),
                String::new(),
            ))
        }
        _ => None,
    }
}


pub(super) enum EditError {
    NotFound,
    Ambiguous(usize),
    Other(String),
}

impl EditError {
    pub(super) fn describe(&self) -> String {
        match self {
            EditError::NotFound => "no exact match found".to_string(),
            EditError::Ambiguous(n) => {
                format!("`old` matches {n} places — make it unique or set replace_all")
            }
            EditError::Other(msg) => msg.clone(),
        }
    }
}


/// Exact edit helper: non-empty, changed `old`; unique unless `replace_all`.
pub(super) fn apply_edit(
    content: &str,
    old: &str,
    new: &str,
    replace_all: bool,
) -> Result<(String, usize), EditError> {
    if old.is_empty() {
        return Err(EditError::Other("`old` is empty".to_string()));
    }
    if old == new {
        return Err(EditError::Other(
            "`old` and `new` are identical".to_string(),
        ));
    }
    let count = content.matches(old).count();
    if count == 0 {
        return Err(EditError::NotFound);
    }
    if count > 1 && !replace_all {
        return Err(EditError::Ambiguous(count));
    }
    let updated = if replace_all {
        content.replace(old, new)
    } else {
        content.replacen(old, new, 1)
    };
    Ok((updated, if replace_all { count } else { 1 }))
}


/// Archives current chapter text so `/undo` and Reader diff can recover it.
pub(super) fn archive_chapter(ws: &Workspace, chapter: u32) -> std::io::Result<()> {
    let path = ws.translated(chapter);
    let content = match std::fs::read_to_string(&path) {
        Ok(c) if !c.trim().is_empty() => c,
        _ => return Ok(()),
    };
    let dir = ws.reruns_dir(chapter);
    std::fs::create_dir_all(&dir)?;
    let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S").to_string();
    let fname = format!("{stamp}.md");
    std::fs::write(dir.join(&fname), &content)?;
    let rel = format!("reruns/ch_{chapter:03}/{fname}");

    let review_needed = translation::review_needed_chunk_indices_in(&content).len() as u32;
    let committed = translation::committed_chunk_indices_in(&content).len() as u32;
    let total = translation::total_chunks_in(&content).unwrap_or(committed);
    let finished_at = std::fs::metadata(&path)
        .and_then(|m| m.modified())
        .map(chrono::DateTime::<chrono::Utc>::from)
        .unwrap_or_else(|_| chrono::Utc::now());

    volume::archive_prev_version(
        ws,
        chapter,
        &rel,
        volume::PriorVersion {
            finished_at,
            review_needed,
            failed: false,
            total_chunks: total,
            committed_chunks: committed,
        },
    )
}

