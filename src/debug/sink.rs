//! One file sink for every debug output: append with 5 MiB rotation, 0600 on
//! Unix, and silent best-effort failure handling.
//!
//! Both debug systems write through this: the human-readable wire log
//! ([`super::wire`]) and the curated bus feed plus snapshot ([`super::writer`]).
//! Keeping rotation naming generic (`<file>.1`) preserves each file's existing
//! convention: `debug.log.1` and `debug-bus.jsonl.1`.

use std::path::{Path, PathBuf};

/// Rotate once a debug file passes this size (5 MiB).
pub(crate) const MAX_BYTES: u64 = 5 * 1024 * 1024;

/// Append one line to `path`, creating parent directories, rotating to
/// `<path>.1` past [`MAX_BYTES`] and keeping the file 0600 on Unix.
/// Best-effort and silent: debug output must never break the caller.
pub(crate) fn append_line(path: &Path, line: &str) {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
        && std::fs::create_dir_all(parent).is_err()
    {
        return;
    }
    rotate_if_needed(path);
    let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    else {
        return;
    };
    use std::io::Write as _;
    let _ = writeln!(file, "{line}");
    let _ = file.flush();
    restrict(path);
}

/// Atomically replace `path` with `contents` via a temp file (0600 on Unix).
pub(crate) fn write_atomic_0600(path: &Path, contents: &str) {
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, contents).is_err() {
        return;
    }
    restrict(&tmp);
    let _ = std::fs::rename(&tmp, path);
}

fn rotate_if_needed(path: &Path) {
    let Ok(meta) = std::fs::metadata(path) else {
        return;
    };
    if meta.len() <= MAX_BYTES {
        return;
    }
    let rotated = rotated_path(path);
    let _ = std::fs::remove_file(&rotated);
    let _ = std::fs::rename(path, rotated);
}

fn rotated_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".1");
    PathBuf::from(name)
}

fn restrict(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    let _ = path;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("shoya-sink-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn rotation_kicks_in_above_five_mib_and_keeps_the_suffix() {
        let dir = scratch("rotate");
        // The bus feed's double extension must survive: `<name>.1`, not a
        // replaced extension.
        let path = dir.join("debug-bus.jsonl");
        std::fs::write(&path, vec![b'x'; (MAX_BYTES + 1) as usize]).unwrap();
        append_line(&path, "next line");
        assert!(dir.join("debug-bus.jsonl.1").exists());
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "next line\n",
            "a fresh file starts after rotation"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn append_creates_parents_and_appends() {
        let dir = scratch("append");
        let path = dir.join("nested").join("debug.log");
        append_line(&path, "one");
        append_line(&path, "two");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "one\ntwo\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_atomic_replaces_contents() {
        let dir = scratch("atomic");
        let path = dir.join("debug-snapshot.json");
        std::fs::write(&path, "old").unwrap();
        write_atomic_0600(&path, "new");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
