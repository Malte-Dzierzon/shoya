//! Tiny filesystem helpers shared across modules (config, export, epub,
//! workspace). Kept here — instead of inside `workspace` — so low-level
//! modules like `config` and `llm::debug_log` can use them without pulling
//! in the workspace→llm dependency edge.

use std::io::Write;
use std::path::Path;

/// Create the parent directory of `path` when one exists.
///
/// This mirrors the `if let Some(parent) = path.parent()` shape previously
/// repeated at every call site; behavior is unchanged (errors propagate to
/// the caller, missing parents on bare file names are a no-op).
pub fn ensure_parent_dir(path: &Path) -> std::io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    Ok(())
}

/// Atomically replace `path` with `bytes`: temp sibling in the same
/// directory → write → `sync_all` → rename (→ parent-dir sync on Unix).
/// A crash or kill mid-write leaves the old destination intact, never a
/// torn file. On Unix the temp file gets `mode` (e.g. `0o600`) *before* the
/// rename, so the destination is never briefly wider than intended; `mode`
/// is ignored elsewhere. The temp file is removed on error.
pub fn atomic_write(path: &Path, bytes: &[u8], mode: u32) -> std::io::Result<()> {
    atomic_write_with(path, |file| file.write_all(bytes), Some(mode))
}

/// The one atomic-write implementation: fill a temp sibling via `fill`,
/// flush + sync it, rename it over `path`, then sync the parent dir
/// (best-effort, Unix). `mode` sets explicit Unix permissions before the
/// rename; `None` keeps the platform default (`0666 & umask`), which the
/// metadata writers rely on. The temp file is removed when `fill` or the
/// rename fails.
pub(crate) fn atomic_write_with<T>(
    path: &Path,
    fill: impl FnOnce(&mut std::fs::File) -> std::io::Result<T>,
    mode: Option<u32>,
) -> std::io::Result<T> {
    ensure_parent_dir(path)?;
    let tmp = temp_sibling(path);
    let filled = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        let out = fill(&mut f)?;
        f.flush()?;
        #[cfg(unix)]
        if let Some(mode) = mode {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(std::fs::Permissions::from_mode(mode))?;
        }
        #[cfg(not(unix))]
        let _ = mode;
        f.sync_all()?;
        Ok::<T, std::io::Error>(out)
    })();
    let out = match filled {
        Ok(out) => out,
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
    };
    match replace_through(&tmp, path) {
        Ok(()) => {
            sync_parent_dir(path);
            Ok(out)
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// Best-effort directory sync after a rename so the rename itself survives a
/// power loss (Unix only; Windows has no equivalent file handle for dirs).
fn sync_parent_dir(path: &Path) {
    #[cfg(unix)]
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
        && let Ok(dir) = std::fs::File::open(parent)
    {
        let _ = dir.sync_all();
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// Move `tmp` onto `dst`, overwriting when the platform permits it.
#[cfg(not(windows))]
fn replace_through(tmp: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::rename(tmp, dst)
}

#[cfg(windows)]
fn replace_through(tmp: &Path, dst: &Path) -> std::io::Result<()> {
    match std::fs::rename(tmp, dst) {
        Ok(()) => Ok(()),
        Err(_) => {
            let _ = std::fs::remove_file(dst);
            std::fs::rename(tmp, dst)
        }
    }
}

/// Temp sibling next to `path` (same dir so `rename` stays on one filesystem);
/// name uses pid + file name to avoid clobbering.
pub(crate) fn temp_sibling(path: &Path) -> std::path::PathBuf {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "shoya-tmp".to_string());
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp_name = format!(".{}.{}.{}.tmp", file_name, std::process::id(), seq);
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(tmp_name),
        _ => std::path::PathBuf::from(tmp_name),
    }
}

/// Last path segment of `src`, splitting on both '/' and '\\' and dropping
/// any fragment/query.
pub fn basename(src: &str) -> &str {
    let no_frag = src.split('#').next().unwrap_or(src);
    let no_query = no_frag.split('?').next().unwrap_or(no_frag);
    no_query.rsplit(['/', '\\']).next().unwrap_or(no_query)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("shoya_fs_{}_{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn basename_strips_dirs_queries_and_fragments() {
        assert_eq!(basename("https://x.test/a/b.png?z=1#2"), "b.png");
        assert_eq!(basename("OEBPS/Text/ch01.xhtml"), "ch01.xhtml");
        assert_eq!(basename("plain.txt"), "plain.txt");
        assert_eq!(basename("a\\b\\c.css"), "c.css");
    }

    #[test]
    fn ensure_parent_dir_creates_nested_and_tolerates_bare_name() {
        let dir = scratch("parent");
        ensure_parent_dir(&dir.join("a/b/c.txt")).unwrap();
        assert!(dir.join("a/b").is_dir());
        ensure_parent_dir(std::path::Path::new("bare_name.txt")).unwrap();
    }

    #[test]
    fn atomic_write_round_trips_and_overwrites() {
        let dir = scratch("atomic");
        let path = dir.join("sub/book.txt");
        atomic_write(&path, b"eins", 0o600).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"eins");
        atomic_write(&path, b"zwei", 0o600).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"zwei");
    }

    #[test]
    fn atomic_write_leaves_no_temp_siblings_behind() {
        let dir = scratch("atomic_clean");
        let path = dir.join("clean.txt");
        atomic_write(&path, b"x", 0o600).unwrap();
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().starts_with(".tmp-"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }
}
