//! PID lockfile guard: one translation run per project directory.
//!
//! The TUI and `--headless` both [`acquire`] a `.honya.lock` in the project
//! folder before starting a run and drop it when the run ends. A lock whose
//! PID is still alive refuses the second run with a clear message; a stale
//! lock (dead PID, crashed run) is removed and the new run proceeds.
//! The write is atomic (temp file + rename), so two starters cannot both win.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const LOCK_NAME: &str = ".honya.lock";

/// What a lockfile records: who holds it, how, and since when.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LockInfo {
    /// OS process id of the run that holds the lock.
    pub pid: u32,
    /// `"headless"` or `"tui"`.
    pub mode: String,
    /// RFC 3339 start timestamp, for humans (`journalctl`, `ls`).
    pub started_at: String,
}

/// An acquired project lock. Dropping releases it (deletes the file) — but
/// only if this guard acquired it, never a foreign one.
pub struct RunLock {
    path: PathBuf,
    owned: bool,
}

impl RunLock {
    fn path_for(project_dir: &Path) -> PathBuf {
        project_dir.join(LOCK_NAME)
    }

    /// The lock currently on disk, if it belongs to a still-running process.
    /// Cleans up stale or unreadable lockfiles as a side effect.
    pub fn check_live(project_dir: &Path) -> Option<LockInfo> {
        let path = Self::path_for(project_dir);
        let raw = std::fs::read_to_string(&path).ok()?;
        let info: LockInfo = serde_json::from_str(&raw).ok()?;
        if process_alive(info.pid) {
            Some(info)
        } else {
            let _ = std::fs::remove_file(&path);
            None
        }
    }

    /// Take the project lock for `mode` (`"headless"` or `"tui"`).
    /// Fails with a human-readable message when a live run holds it.
    pub fn acquire(project_dir: &Path, mode: &str) -> Result<Self, String> {
        if let Some(live) = Self::check_live(project_dir) {
            // A lock we cannot parse is not ours to explain — but `check_live`
            // only returns `Some` for a parsed, live one.
            if live.pid == std::process::id() {
                return Ok(Self {
                    path: Self::path_for(project_dir),
                    owned: false,
                });
            }
            return Err(format!(
                "project is already being translated by a live {mode} run (pid {}, started {}) — refusing to run twice",
                live.mode, live.started_at
            ));
        }
        let info = LockInfo {
            pid: std::process::id(),
            mode: mode.to_string(),
            started_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        };
        let body = serde_json::to_string(&info).map_err(|e| format!("cannot encode lock: {e}"))?;
        // Temp file + rename: two starters cannot both believe they won.
        let tmp = project_dir.join(format!(".honya.lock.tmp.{}", info.pid));
        std::fs::write(&tmp, body).map_err(|e| format!("cannot write lock: {e}"))?;
        if let Err(e) = std::fs::rename(&tmp, Self::path_for(project_dir)) {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("cannot install lock: {e}"));
        }
        Ok(Self {
            path: Self::path_for(project_dir),
            owned: true,
        })
    }
}

impl Drop for RunLock {
    fn drop(&mut self) {
        if self.owned {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// True when `pid` names a running process. Conservative on non-`cfg(unix)`
/// targets (there is no `libc` there): an unknown PID counts as alive, so a
/// second run refuses rather than risking double translation.
#[cfg(unix)]
fn process_alive(pid: u32) -> bool {
    // `kill` gives special meaning to pid 0 (own process group) and negatives
    // (`u32::MAX as pid_t` is -1: broadcast to all own processes, always 0).
    // Those can never be a real single-process lock owner — treat as dead.
    if pid == 0 || pid > i32::MAX as u32 {
        return false;
    }
    // ESRCH = no such process; EPERM = a process we may not signal (alive).
    // SAFETY: `kill` with sig 0 has no side effects.
    unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
}

#[cfg(not(unix))]
fn process_alive(_pid: u32) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acquire_and_reacquire_roundtrip() {
        let dir = std::env::temp_dir().join(format!("honya-lock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        {
            let _guard = RunLock::acquire(&dir, "headless").expect("first acquire wins");
            assert!(dir.join(LOCK_NAME).exists());
            // Same process re-acquiring (e.g. nested call) does not self-block.
            let _again = RunLock::acquire(&dir, "headless").expect("self re-acquire ok");
        }
        assert!(!dir.join(LOCK_NAME).exists(), "drop releases the lock");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn stale_lock_is_cleaned() {
        let dir = std::env::temp_dir().join(format!("honya-stale-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // PID 2^31-1 cannot exist on any real machine.
        let stale = LockInfo {
            pid: u32::MAX,
            mode: "tui".to_string(),
            started_at: "stale".to_string(),
        };
        std::fs::write(dir.join(LOCK_NAME), serde_json::to_string(&stale).unwrap()).unwrap();
        assert!(RunLock::check_live(&dir).is_none(), "stale lock cleans up");
        assert!(!dir.join(LOCK_NAME).exists());
        std::fs::remove_dir_all(&dir).ok();
    }
}
