//! Refine chat persistence under `<root>/.shoya/refine/<id>.json`.
//! The App is the sole writer for sessions and App writes are atomic. Refine
//! sub-agents also keep atomic checkpoint files under `.shoya/refine/subagents/`
//! so interrupted delegated work can resume with its tool context intact.
//! Sessions written before the branding rename still live in
//! `<root>/.honya/refine/`: reads fall back there, writes never go back.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::llm::Message;
use crate::workspace::io::data_block;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RefineSession {
    pub id: String,
    #[serde(default)]
    pub title: String,
    pub created: DateTime<Utc>,
    pub updated: DateTime<Utc>,
    #[serde(default)]
    pub model: String,
    /// Chat messages excluding the system turn.
    #[serde(default)]
    pub messages: Vec<Message>,
    #[serde(default)]
    pub plan: Vec<crate::model::PlanStep>,
}

impl RefineSession {
    pub fn new(id: String, model: String) -> Self {
        let now = Utc::now();
        Self {
            id,
            title: String::new(),
            created: now,
            updated: now,
            model,
            messages: Vec::new(),
            plan: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct SessionMeta {
    pub id: String,
    pub title: String,
    pub updated: DateTime<Utc>,
    pub message_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubagentCheckpoint {
    pub id: String,
    pub task: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    /// The role the child ran under, so resuming restores its capabilities
    /// rather than silently widening them. Checkpoints written before roles
    /// existed deserialize to "" and resume as `general`, which is what they
    /// had.
    #[serde(default)]
    pub role: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<serde_json::Value>,
    pub messages: Vec<Message>,
    #[serde(default)]
    pub tool_call_count: usize,
    #[serde(default)]
    pub max_rounds: usize,
    #[serde(default)]
    pub depth: usize,
    pub created: DateTime<Utc>,
    pub updated: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct SubagentCheckpointMeta {
    pub id: String,
    pub task: String,
    pub scope: Option<String>,
    pub role: String,
    pub model: String,
    pub updated: DateTime<Utc>,
    pub tool_call_count: usize,
    pub message_count: usize,
    pub depth: usize,
}

const REFINE_DIR: &str = "refine";

/// Where new sessions and checkpoints are written.
fn sessions_dir(root: &Path) -> PathBuf {
    root.join(".shoya").join(REFINE_DIR)
}

/// Pre-rename location; read-only fallback so owner data stays untouched.
fn legacy_sessions_dir(root: &Path) -> PathBuf {
    root.join(".honya").join(REFINE_DIR)
}

fn subagents_dir(root: &Path) -> PathBuf {
    sessions_dir(root).join("subagents")
}

fn legacy_subagents_dir(root: &Path) -> PathBuf {
    legacy_sessions_dir(root).join("subagents")
}

fn session_path(root: &Path, id: &str) -> PathBuf {
    sessions_dir(root).join(format!("{id}.json"))
}

fn subagent_path(root: &Path, id: &str) -> PathBuf {
    subagents_dir(root).join(format!("{}.json", filesystem_id(id)))
}

/// Read the first existing file: the current directory wins over the legacy one.
fn read_current_or_legacy(current: &Path, legacy: &Path) -> Option<String> {
    std::fs::read_to_string(current)
        .or_else(|_| std::fs::read_to_string(legacy))
        .ok()
}

pub fn new_id() -> String {
    Utc::now().format("%Y%m%d-%H%M%S-%3f").to_string()
}

/// Raw JSON texts of `*.json` files in `dir`, best-effort (unreadable dir →
/// empty); shared read skeleton of the session/subagent listers.
fn read_json_texts(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !super::require_json(&path) {
            continue;
        }
        if let Ok(text) = std::fs::read_to_string(&path) {
            out.push(text);
        }
    }
    out
}

fn filesystem_id(id: &str) -> String {
    id.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

pub fn list(root: &Path) -> Vec<SessionMeta> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for text in read_json_texts(&sessions_dir(root))
        .into_iter()
        .chain(read_json_texts(&legacy_sessions_dir(root)))
    {
        let Ok(session) = serde_json::from_str::<RefineSession>(&text) else {
            continue;
        };
        if !seen.insert(session.id.clone()) {
            continue;
        }
        out.push(SessionMeta {
            id: session.id,
            title: session.title,
            updated: session.updated,
            message_count: session.messages.len(),
        });
    }
    out.sort_by_key(|m| std::cmp::Reverse(m.updated));
    out
}

pub fn load(root: &Path, id: &str) -> Option<RefineSession> {
    let name = format!("{id}.json");
    let text = read_current_or_legacy(
        &sessions_dir(root).join(&name),
        &legacy_sessions_dir(root).join(&name),
    )?;
    serde_json::from_str(&text).ok()
}

pub fn save(root: &Path, session: &RefineSession) -> std::io::Result<()> {
    data_block::atomic_write_json(&session_path(root, &session.id), session)
}

pub fn delete(root: &Path, id: &str) -> std::io::Result<()> {
    let name = format!("{id}.json");
    for path in [
        sessions_dir(root).join(&name),
        legacy_sessions_dir(root).join(&name),
    ] {
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

pub fn list_subagents(root: &Path) -> Vec<SubagentCheckpointMeta> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for text in read_json_texts(&subagents_dir(root))
        .into_iter()
        .chain(read_json_texts(&legacy_subagents_dir(root)))
    {
        let Ok(cp) = serde_json::from_str::<SubagentCheckpoint>(&text) else {
            continue;
        };
        if !seen.insert(cp.id.clone()) {
            continue;
        }
        out.push(SubagentCheckpointMeta {
            id: cp.id,
            task: cp.task,
            scope: cp.scope,
            role: cp.role,
            model: cp.model,
            updated: cp.updated,
            tool_call_count: cp.tool_call_count,
            message_count: cp.messages.len(),
            depth: cp.depth,
        });
    }
    out.sort_by_key(|m| std::cmp::Reverse(m.updated));
    out
}

pub fn load_subagent(root: &Path, id: &str) -> Option<SubagentCheckpoint> {
    let name = format!("{}.json", filesystem_id(id));
    let text = read_current_or_legacy(
        &subagents_dir(root).join(&name),
        &legacy_subagents_dir(root).join(&name),
    )?;
    serde_json::from_str(&text).ok()
}

pub fn find_subagent(
    root: &Path,
    task: &str,
    scope: Option<&str>,
    model: &str,
) -> Option<SubagentCheckpoint> {
    list_subagents(root)
        .into_iter()
        .find(|m| {
            m.task == task
                && m.model == model
                && m.scope.as_deref().map(str::trim).filter(|s| !s.is_empty())
                    == scope.map(str::trim).filter(|s| !s.is_empty())
        })
        .and_then(|m| load_subagent(root, &m.id))
}

pub fn save_subagent(root: &Path, checkpoint: &SubagentCheckpoint) -> std::io::Result<()> {
    data_block::atomic_write_json(&subagent_path(root, &checkpoint.id), checkpoint)
}

pub fn delete_subagent(root: &Path, id: &str) -> std::io::Result<()> {
    let name = format!("{}.json", filesystem_id(id));
    for path in [
        subagents_dir(root).join(&name),
        legacy_subagents_dir(root).join(&name),
    ] {
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::Message;

    fn temp_root(tag: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!(
            "shoya_session_{tag}_{}_{}",
            std::process::id(),
            stamp
        ));
        std::fs::create_dir_all(&base).unwrap();
        base
    }

    #[test]
    fn save_load_list_delete_round_trip() {
        let root = temp_root("rt");
        let mut a = RefineSession::new("a-id".to_string(), "m".to_string());
        a.title = "first".to_string();
        a.messages.push(Message::user("hi"));
        save(&root, &a).unwrap();

        assert!(
            sessions_dir(&root).join("a-id.json").is_file(),
            "new sessions land under .shoya/refine"
        );

        let b = RefineSession::new("b-id".to_string(), "m".to_string());
        save(&root, &b).unwrap();

        let listed = list(&root);
        assert_eq!(listed.len(), 2);

        let loaded = load(&root, "a-id").unwrap();
        assert_eq!(loaded.title, "first");
        assert_eq!(loaded.messages.len(), 1);

        delete(&root, "a-id").unwrap();
        assert!(load(&root, "a-id").is_none());
        assert_eq!(list(&root).len(), 1);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn legacy_honya_refine_is_read_but_new_writes_go_to_shoya() {
        let root = temp_root("legacy");
        let legacy = legacy_sessions_dir(&root);
        std::fs::create_dir_all(legacy.join("subagents")).unwrap();

        let mut old = RefineSession::new("old-id".to_string(), "m".to_string());
        old.title = "from legacy".to_string();
        std::fs::write(
            legacy.join("old-id.json"),
            serde_json::to_string_pretty(&old).unwrap(),
        )
        .unwrap();

        let checkpoint = SubagentCheckpoint {
            id: "call_1".to_string(),
            task: "t".to_string(),
            scope: None,
            role: String::new(),
            model: "m".to_string(),
            reasoning: None,
            messages: Vec::new(),
            tool_call_count: 0,
            max_rounds: 0,
            depth: 0,
            created: Utc::now(),
            updated: Utc::now(),
        };
        std::fs::write(
            legacy.join("subagents").join("call_1.json"),
            serde_json::to_string_pretty(&checkpoint).unwrap(),
        )
        .unwrap();

        let listed = list(&root);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, "old-id");
        assert_eq!(load(&root, "old-id").unwrap().title, "from legacy");
        assert_eq!(list_subagents(&root).len(), 1);
        assert!(load_subagent(&root, "call_1").is_some());

        let mut fresh = RefineSession::new("new-id".to_string(), "m".to_string());
        fresh.title = "new".to_string();
        save(&root, &fresh).unwrap();
        assert!(sessions_dir(&root).join("new-id.json").is_file());
        assert!(
            legacy.join("old-id.json").is_file(),
            "reading legacy data never migrates or deletes it"
        );
        assert_eq!(list(&root).len(), 2);

        let _ = std::fs::remove_dir_all(&root);
    }
}
