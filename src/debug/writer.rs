//! File sink for the debug bus: JSONL feed appends (5 MiB rotation, 0600 via
//! [`crate::debug::sink`]) plus an atomically rewritten snapshot for the
//! second-terminal monitor, plus the per-run human-readable session log. One
//! background thread; any file failure only disables file output, never the
//! producer.

use crate::debug::bus::{Recorder, WriterMsg};
use crate::debug::session::SessionLog;
use crate::debug::sink;

pub(crate) fn writer_loop(
    rec: Recorder,
    rx: std::sync::mpsc::Receiver<WriterMsg>,
    snapshot_interval: std::time::Duration,
) {
    let paths = rec.feed_paths();
    if let Some(parent) = paths.0.parent()
        && !parent.as_os_str().is_empty()
    {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut session: Option<SessionLog> = None;
    loop {
        match rx.recv_timeout(snapshot_interval) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::debug::bus::{DebugRecord, DebugSnapshot, FEED_FILE, SNAPSHOT_FILE};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    fn test_recorder(tag: &str) -> (Recorder, std::path::PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("shoya-debugwriter-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        (
            Recorder::with_paths(dir.join(FEED_FILE), dir.join(SNAPSHOT_FILE)),
            dir,
        )
    }

    fn spawn_writer(rec: Recorder) -> (mpsc::SyncSender<WriterMsg>, std::thread::JoinHandle<()>) {
        let (tx, rx) = mpsc::sync_channel::<WriterMsg>(16);
        let handle = std::thread::spawn(move || writer_loop(rec, rx, Duration::from_millis(10)));
        (tx, handle)
    }

    fn log_line(msg: &str) -> String {
        serde_json::to_string(&DebugRecord::Log {
            ts_ms: 1,
            level: "info".to_string(),
            msg: msg.to_string(),
        })
        .unwrap()
    }

    fn wait_until(what: &str, mut cond: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if cond() {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("timed out waiting for {what}");
    }

    fn read(path: &std::path::Path) -> String {
        std::fs::read_to_string(path).unwrap_or_default()
    }

    #[test]
    fn writer_loop_appends_feed_and_writes_snapshot_on_interval() {
        let (rec, dir) = test_recorder("snapshot");
        let (tx, handle) = spawn_writer(rec);
        tx.send(WriterMsg::FeedLine(log_line("snapshot-interval-marker")))
            .unwrap();
        let feed = dir.join(FEED_FILE);
        wait_until("feed append", || {
            read(&feed).contains("snapshot-interval-marker")
        });
        let snapshot_path = dir.join(SNAPSHOT_FILE);
        wait_until("snapshot write", || {
            serde_json::from_str::<DebugSnapshot>(&read(&snapshot_path)).is_ok()
        });
        let snap: DebugSnapshot = serde_json::from_str(&read(&snapshot_path)).unwrap();
        assert_eq!(snap.pid, std::process::id());
        assert_eq!(snap.dropped_lines, 0);
        drop(tx);
        handle.join().unwrap();
    }

    #[test]
    fn writer_loop_buffers_session_lines_between_begin_and_end() {
        let (rec, dir) = test_recorder("session");
        let (tx, handle) = spawn_writer(rec);
        let session_path = dir.join("session-test.log");
        let feed = dir.join(FEED_FILE);
        tx.send(WriterMsg::FeedLine(log_line("before-session-marker")))
            .unwrap();
        tx.send(WriterMsg::SessionBegin {
            path: session_path.clone(),
            label: "test-run".to_string(),
        })
        .unwrap();
        tx.send(WriterMsg::FeedLine(log_line("inside-session-marker-1")))
            .unwrap();
        tx.send(WriterMsg::FeedLine(log_line("inside-session-marker-2")))
            .unwrap();
        // Feed appends flush per line; session lines stay in the SessionLog
        // BufWriter until SessionEnd closes (and flushes) it. The feed line
        // for marker-2 becoming visible proves marker-1 was already pushed.
        wait_until("session feed append", || {
            read(&feed).contains("inside-session-marker-2")
        });
        let buffered = read(&session_path);
        assert!(
            !buffered.contains("inside-session-marker-1"),
            "session line must stay buffered before SessionEnd: {buffered}"
        );
        tx.send(WriterMsg::SessionEnd).unwrap();
        tx.send(WriterMsg::FeedLine(log_line("after-session-marker")))
            .unwrap();
        drop(tx);
        handle.join().unwrap();

        let feed_text = read(&feed);
        for marker in [
            "before-session-marker",
            "inside-session-marker-1",
            "inside-session-marker-2",
            "after-session-marker",
        ] {
            assert!(
                feed_text.contains(marker),
                "feed missing {marker}: {feed_text}"
            );
        }
        let session_text = read(&session_path);
        assert!(session_text.contains("test-run"), "{session_text}");
        assert!(
            session_text.contains("inside-session-marker-1"),
            "{session_text}"
        );
        assert!(
            session_text.contains("inside-session-marker-2"),
            "{session_text}"
        );
        assert!(session_text.contains("session end"), "{session_text}");
        assert!(
            !session_text.contains("before-session-marker"),
            "{session_text}"
        );
        assert!(
            !session_text.contains("after-session-marker"),
            "{session_text}"
        );
    }
}
