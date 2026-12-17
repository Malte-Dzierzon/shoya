//! Workspace file I/O: project scanning and scaffolding, sessions and
//! backlog, samples, refine sessions, the `honya:data` block format, and
//! translated-chapter storage.

use std::path::Path;

pub mod backlog;
pub mod consistency_scan;
pub mod data_block;
pub mod refine_session;
pub mod sample;
pub mod scaffold;
pub mod scan;
pub mod session;
pub mod translation;

/// True when `path` names a `.json` file (extension guard shared by session scans).
pub fn require_json(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()) == Some("json")
}
