//! Vol-level backlog for failed chapters: a durable, human-readable record of
//! what errored during a run, replacing scattered notes. The QA inbox surfaces
//! these entries with their reason; the chapter's translated file stays clean.

use crate::workspace::Workspace;
use std::collections::BTreeMap;
use std::path::PathBuf;

fn backlog_path(ws: &Workspace) -> PathBuf {
    ws.vol_dir.join("backlog.json")
}

/// One failed chapter (or chunk, via `item`) with the run's error text.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct BacklogEntry {
    pub chapter: u32,
    /// `"chapter"` today; reserved for `"chunk N"`.
    pub item: String,
    pub reason: String,
}

fn load_map(ws: &Workspace) -> BTreeMap<String, BacklogEntry> {
    let path = backlog_path(ws);
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    if text.trim().is_empty() {
        return BTreeMap::new();
    }
    serde_json::from_str(&text).unwrap_or_default()
}

/// Record a failure; latest entry per chapter wins so re-runs don't pile up.
pub fn append(ws: &Workspace, chapter: u32, reason: &str) -> std::io::Result<()> {
    let mut map = load_map(ws);
    map.insert(
        chapter.to_string(),
        BacklogEntry {
            chapter,
            item: "chapter".to_string(),
            reason: reason.to_string(),
        },
    );
    std::fs::create_dir_all(&ws.vol_dir)?;
    std::fs::write(
        backlog_path(ws),
        serde_json::to_string_pretty(&map).unwrap(),
    )
}

/// All entries, ordered by chapter.
pub fn read(ws: &Workspace) -> Vec<BacklogEntry> {
    let mut out: Vec<BacklogEntry> = load_map(ws).into_values().collect();
    out.sort_by_key(|e| e.chapter);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backlog_round_trips_and_latest_reason_wins() {
        let base = std::env::temp_dir().join(format!("honya_backlog_{}", std::process::id()));
        let ws = Workspace::new(base.clone(), 1);
        assert!(read(&ws).is_empty());
        append(&ws, 7, "boom").unwrap();
        append(&ws, 3, "first").unwrap();
        append(&ws, 3, "second").unwrap();
        let entries = read(&ws);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].chapter, 3);
        assert_eq!(entries[0].reason, "second");
        assert_eq!(entries[1].chapter, 7);
        let _ = std::fs::remove_dir_all(&base);
    }
}
