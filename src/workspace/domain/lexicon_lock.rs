//! Per-file serialization for lexicon writes (GLOSSARY.md / CHARACTERS.md).
//!
//! Every lexicon mutation is a load→modify→save cycle over the whole file.
//! Parallel chapter tasks (presync, NeedsReview sync, Curator, style refine)
//! run those cycles concurrently; without serialization the last writer wins
//! and the neighbour chapter's entries silently vanish (B4 lost update).
//!
//! [`lock_for`] hands out the one `Mutex` per lexicon file (per workspace,
//! keyed by canonical path). Callers bind the returned `Arc` and lock it for
//! the duration of the cycle:
//!
//! ```ignore
//! let lock = lexicon_lock::lock_for(&ws.glossary_md());
//! let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
//! ```
//!
//! Scope discipline: the guard is held only over sync file IO inside one
//! upsert/replace/remove cycle — never across an `.await` (the store
//! functions are synchronous) and never over pipeline/LLM work, so this
//! serializes lexicon files only, not the pipeline. The guard is not
//! reentrant: a locked section must not call back into a lexicon write on
//! the same file (use the `*_inner` helpers instead).
//!
//! This serializes threads within one process. Two `shoya` processes on the
//! same workspace are not covered (no cross-process lock); their writes are
//! atomic per file, so the worst case there remains last-writer-wins.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

static LOCKS: LazyLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// The lock serializing writes to `path` (same canonical file → same lock,
/// across `Workspace` instances). Hold the returned `Arc` in a binding and
/// lock it; see the module docs.
pub(crate) fn lock_for(path: &Path) -> Arc<Mutex<()>> {
    let key = registry_key(path);
    let mut locks = LOCKS.lock().unwrap_or_else(|e| e.into_inner());
    locks
        .entry(key)
        .or_insert_with(|| Arc::new(Mutex::new(())))
        .clone()
}

fn registry_key(path: &Path) -> PathBuf {
    if let Ok(canonical) = std::fs::canonicalize(path) {
        return canonical;
    }
    // File not created yet: canonicalize the parent so `root/GLOSSARY.md`
    // and a symlinked spelling of `root` still land on the same lock.
    if let (Some(parent), Some(file_name)) = (path.parent(), path.file_name())
        && let Ok(canonical) = std::fs::canonicalize(parent)
    {
        return canonical.join(file_name);
    }
    path.to_path_buf()
}
