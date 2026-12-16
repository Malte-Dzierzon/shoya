//! File sink for the debug bus: JSONL feed appends (5 MiB rotation, 0600)
//! plus an atomically rewritten snapshot for the second-terminal monitor,
//! plus the per-run human-readable session log. One background thread; any
//! file failure only disables file output, never the producer.

use crate::debug::bus::{FEED_MAX_BYTES, Recorder, SNAPSHOT_INTERVAL, WriterMsg};
use crate::debug::session::SessionLog;

pub(crate) fn writer_loop(rec: Recorder, rx: std::sync::mpsc::Receiver<WriterMsg>) {
    let paths = rec.feed_paths();
    if let Some(parent) = paths.0.parent()
        && !parent.as_os_str().is_empty()
    {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut session: Option<SessionLog> = None;
    loop {
        match rx.recv_timeout(SNAPSHOT_INTERVAL) {
            Ok(WriterMsg::FeedLine(line)) => {
                append_line(&paths.0, &line);
                if let Some(s) = session.as_mut() {
                    s.push_line(&line);
                }
            }
            Ok(WriterMsg::SessionBegin { path, label }) => {
                session = SessionLog::open(&path, &label);
            }
            Ok(WriterMsg::SessionEnd) => {
                if let Some(s) = session.take() {
                    s.close();
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                write_snapshot(paths.1.clone(), &rec)
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
        }
    }
}

fn append_line(path: &std::path::Path, line: &str) {
    use std::io::Write;
    rotate_if_needed(path);
    let mut opts = std::fs::OpenOptions::new();
    let mut file = match opts.create(true).append(true).open(path) {
        Ok(f) => f,
        Err(_) => return,
    };
    let _ = writeln!(file, "{line}");
    let _ = file.flush();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
}

fn rotate_if_needed(path: &std::path::Path) {
    let Ok(meta) = std::fs::metadata(path) else {
        return;
    };
    if meta.len() <= FEED_MAX_BYTES {
        return;
    }
    let rotated = path.with_extension("jsonl.1");
    let _ = std::fs::rename(path, rotated);
}

fn write_snapshot(path: std::path::PathBuf, rec: &Recorder) {
    let snap = rec.snapshot();
    let Ok(json) = serde_json::to_string(&snap) else {
        return;
    };
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, json).is_err() {
        return;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    let _ = std::fs::rename(&tmp, &path);
}
