//! The `<!-- honya:data ... honya:data -->` block: each metadata file carries a
//! machine-owned JSON payload in a trailing HTML comment that is the source of
//! truth; the Markdown body above it is a derived view re-rendered on each write.
//! Reads are intentionally tolerant — missing file/block yield `T::default()`
//! so a partial file never crashes the pipeline. A present-but-corrupt block
//! also yields the default (callers keep their signatures), but leaves a
//! debug-log trace naming the file, so corrupt != missing in diagnosis.

use std::io::Write;
use std::path::Path;

use serde::Serialize;
use serde::de::DeserializeOwned;

const BLOCK_OPEN: &str = "<!-- honya:data";
const BLOCK_CLOSE: &str = "honya:data -->";

/// Deserialize the data block's JSON, or `T::default()` on missing file/block/bad JSON.
pub fn read_data_block<T: DeserializeOwned + Default>(path: &Path) -> T {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(_) => return T::default(),
    };
    data_from_text::<T>(&text, path)
}

/// Choke-point trace for a present-but-corrupt payload: the tolerant default
/// is returned either way, but a corrupt `GLOSSARY.md` must not be
/// indistinguishable from a missing one in the debug log.
fn warn_corrupt(path: &Path, err: &serde_json::Error) {
    crate::llm::debug_log::append(&format!(
        "data_block: corrupt JSON in {} ({err}); returning default",
        path.display()
    ));
}

fn data_from_text<T: DeserializeOwned + Default>(text: &str, path: &Path) -> T {
    match extract_json(text) {
        Some(json) => match serde_json::from_str::<T>(json) {
            Ok(v) => v,
            Err(e) => {
                warn_corrupt(path, &e);
                T::default()
            }
        },
        None => T::default(),
    }
}

/// Read the trimmed Markdown body (everything before the `honya:data` block);
/// missing file yields `""`, no-block file returns its whole trimmed contents.
pub fn read_body(path: &Path) -> String {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(_) => return String::new(),
    };
    body_from_text(&text)
}

fn body_from_text(text: &str) -> String {
    match text.find(BLOCK_OPEN) {
        Some(i) => text[..i].trim().to_string(),
        None => text.trim().to_string(),
    }
}

/// Read body and data block with a single file read: `(body, data)`, each
/// with the tolerant defaults of [`read_body`]/[`read_data_block`].
pub fn read_parts<T: DeserializeOwned + Default>(path: &Path) -> (String, T) {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(_) => return (String::new(), T::default()),
    };
    (body_from_text(&text), data_from_text::<T>(&text, path))
}

/// Read a sidecar JSON file, or `T::default()` on missing/bad content.
/// Present-but-corrupt content leaves a debug-log trace (see [`warn_corrupt`]).
pub fn read_json_or_default<T: DeserializeOwned + Default>(path: &Path) -> T {
    match std::fs::read_to_string(path) {
        Ok(text) if !text.trim().is_empty() => match serde_json::from_str::<T>(&text) {
            Ok(v) => v,
            Err(e) => {
                warn_corrupt(path, &e);
                T::default()
            }
        },
        _ => T::default(),
    }
}

/// Serialize `value` as pretty JSON and write it atomically, propagating
/// serialization failures as `InvalidData` instead of writing a fallback.
pub fn atomic_write_json<T: Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    let json = serde_json::to_string_pretty(value)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    atomic_write(path, &json)
}

/// Slice out the raw JSON between the block delimiters, if present.
fn extract_json(text: &str) -> Option<&str> {
    let open = text.find(BLOCK_OPEN)?;
    let after_open = open + BLOCK_OPEN.len();
    let rest = &text[after_open..];
    let close_rel = rest.find(BLOCK_CLOSE)?;
    let json = rest[..close_rel].trim();
    if json.is_empty() { None } else { Some(json) }
}

/// Atomically write `rendered_body` followed by the comment-wrapped pretty JSON
/// `data` block (creating the parent dir if needed).
pub fn write_with_data<T: Serialize>(
    path: &Path,
    rendered_body: &str,
    data: &T,
) -> std::io::Result<()> {
    let json = serde_json::to_string_pretty(data)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;

    let mut out = String::with_capacity(rendered_body.len() + json.len() + 64);
    out.push_str(rendered_body.trim_end());
    out.push_str("\n\n");
    out.push_str(BLOCK_OPEN);
    out.push('\n');
    out.push_str(&json);
    out.push('\n');
    out.push_str(BLOCK_CLOSE);
    out.push('\n');

    atomic_write(path, &out)
}

/// Replace the Markdown body, leaving the data block exactly as it was.
///
/// For the files whose body is the point rather than a rendered view of the
/// JSON — STYLE.md is free-form prose the agents append to. Without this a
/// caller has to find the delimiter itself, which is how `style.rs` came to
/// carry its own copy of `"<!-- honya:data"` and splice around it by hand.
pub fn write_body(path: &Path, body: &str) -> std::io::Result<()> {
    let existing = std::fs::read_to_string(path).unwrap_or_default();
    let out = match existing.find(BLOCK_OPEN) {
        Some(i) => format!("{}\n\n{}", body.trim_end(), existing[i..].trim_start()),
        None => format!("{}\n", body.trim_end()),
    };
    atomic_write(path, &out)
}

/// Atomic write via temp sibling + replace. Windows falls back to remove-then-rename
/// because `fs::rename` cannot overwrite an existing destination there.
pub fn atomic_write(path: &Path, contents: &str) -> std::io::Result<()> {
    atomic_write_with(path, |f| {
        f.write_all(contents.as_bytes())?;
        f.flush()
    })
}

/// Atomic write via a closure filling the temp file: creates the parent,
/// flushes + syncs before the rename, syncs the parent dir (best-effort,
/// Unix) after it, and removes the temp file when the closure or the
/// replace fails. ZIP exporters build their archive inside the closure.
pub(crate) fn atomic_write_with<T>(
    path: &Path,
    fill: impl FnOnce(&mut std::fs::File) -> std::io::Result<T>,
) -> std::io::Result<T> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = temp_sibling(path);
    let filled = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        let out = fill(&mut f)?;
        f.flush()?;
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
pub(crate) fn replace_through(tmp: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::rename(tmp, dst)
}

#[cfg(windows)]
pub(crate) fn replace_through(tmp: &Path, dst: &Path) -> std::io::Result<()> {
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
        .unwrap_or_else(|| "honya-tmp".to_string());
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp_name = format!(".{}.{}.{}.tmp", file_name, std::process::id(), seq);
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(tmp_name),
        _ => std::path::PathBuf::from(tmp_name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
    struct Block {
        items: Vec<String>,
    }

    fn temp_file(tag: &str) -> std::path::PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("honya_db_{tag}_{}_{stamp}", std::process::id()))
    }

    #[test]
    fn body_and_data_round_trip() {
        let path = temp_file("roundtrip").join("nested").join("FILE.md");
        let data = Block {
            items: vec!["猫".to_string(), "แมว".to_string()],
        };
        write_with_data(&path, "# Title\n\n| a |\n", &data).unwrap();

        assert_eq!(read_data_block::<Block>(&path), data);
        assert_eq!(read_body(&path), "# Title\n\n| a |");
        let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    /// A partial or hand-edited file must never take the pipeline down, so
    /// every unreadable shape yields the default rather than an error.
    #[test]
    fn unreadable_shapes_all_read_as_default() {
        let missing = temp_file("missing");
        assert_eq!(read_data_block::<Block>(&missing), Block::default());
        assert_eq!(read_body(&missing), "");

        let no_block = temp_file("noblock");
        std::fs::write(&no_block, "just prose\n").unwrap();
        assert_eq!(read_data_block::<Block>(&no_block), Block::default());
        assert_eq!(
            read_body(&no_block),
            "just prose",
            "a file with no block is all body"
        );

        let bad = temp_file("badjson");
        std::fs::write(&bad, "body\n\n<!-- honya:data\n{not json\nhonya:data -->\n").unwrap();
        assert_eq!(read_data_block::<Block>(&bad), Block::default());
        assert_eq!(read_body(&bad), "body");

        let empty_block = temp_file("emptyblock");
        std::fs::write(&empty_block, "body\n\n<!-- honya:data\n\nhonya:data -->\n").unwrap();
        assert_eq!(read_data_block::<Block>(&empty_block), Block::default());

        for p in [&missing, &no_block, &bad, &empty_block] {
            let _ = std::fs::remove_file(p);
        }
    }

    /// STYLE.md's case: the body is the point and the block is none of the
    /// caller's business, so rewriting one must leave the other byte-identical.
    #[test]
    fn write_body_leaves_the_data_block_alone() {
        let path = temp_file("writebody");
        let data = Block {
            items: vec!["kept".to_string()],
        };
        write_with_data(&path, "- first", &data).unwrap();

        write_body(&path, "- first\n- second").unwrap();
        assert_eq!(read_body(&path), "- first\n- second");
        assert_eq!(
            read_data_block::<Block>(&path),
            data,
            "the block survived a body rewrite"
        );

        let fresh = temp_file("writebody_fresh");
        write_body(&fresh, "- only").unwrap();
        assert_eq!(read_body(&fresh), "- only");

        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&fresh);
    }

    /// A crash between the temp write and the rename must leave the old file
    /// intact — never a torn mix — and the next write still completes.
    #[test]
    fn crash_mid_write_leaves_old_or_new_never_partial() {
        let path = temp_file("crash");
        std::fs::write(&path, "old content").unwrap();

        // Simulate the crash: temp sibling written, rename never happened.
        let tmp = temp_sibling(&path);
        std::fs::write(&tmp, "new con").unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "old content",
            "destination untouched by the crashed write"
        );

        atomic_write(&path, "new content").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new content");
        // Unique temp names (F15.2) mean the completed write does not reuse
        // the simulated crash temp; it is an orphan by design, cleaned here.
        let _ = std::fs::remove_file(&tmp);
        assert!(!tmp.exists(), "no temp litter after a completed write");
        let _ = std::fs::remove_file(&path);
    }

    /// W4-2: a present-but-corrupt block must not be indistinguishable from a
    /// missing one in the debug log — the tolerant default stays, but the choke
    /// point leaves a trace naming the file.
    #[test]
    fn corrupt_block_and_json_leave_a_debug_log_trace() {
        let stamp = format!("w4warn{}_", std::process::id());
        let bad = temp_file(&format!("{stamp}badjson"));
        let name = bad.file_name().unwrap().to_string_lossy().into_owned();
        std::fs::write(&bad, "body\n\n<!-- honya:data\n{not json\nhonya:data -->\n").unwrap();
        assert_eq!(read_data_block::<Block>(&bad), Block::default());

        let bad_json = temp_file(&format!("{stamp}badsidecar"));
        let json_name = bad_json.file_name().unwrap().to_string_lossy().into_owned();
        std::fs::write(&bad_json, "{not json").unwrap();
        assert_eq!(read_json_or_default::<Block>(&bad_json), Block::default());

        let log = std::fs::read_to_string(crate::llm::debug_log::log_path()).unwrap_or_default();
        assert!(
            log.contains(&name),
            "corrupt data block must be logged by name; log tail: {:?}",
            &log[log.len().saturating_sub(2000)..]
        );
        assert!(
            log.contains(&json_name),
            "corrupt sidecar JSON must be logged by name; log tail: {:?}",
            &log[log.len().saturating_sub(2000)..]
        );
        let _ = std::fs::remove_file(&bad);
        let _ = std::fs::remove_file(&bad_json);
    }
}
