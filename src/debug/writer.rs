//! File sink for the debug bus: JSONL feed appends (5 MiB rotation, 0600 via
//! [`crate::debug::sink`]) plus an atomically rewritten snapshot for the
//! second-terminal monitor, plus the per-run human-readable session log. One
//! background thread; any file failure only disables file output, never the
//! producer.

use crate::debug::bus::{Recorder, SNAPSHOT_INTERVAL, WriterMsg};
use crate::debug::session::SessionLog;
use crate::debug::sink;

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
                sink::append_line(&paths.0, &line);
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

fn write_snapshot(path: std::path::PathBuf, rec: &Recorder) {
    let snap = rec.snapshot();
    let Ok(json) = serde_json::to_string(&snap) else {
        return;
    };
    sink::write_atomic_0600(&path, &json);
}
