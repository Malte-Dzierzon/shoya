//! SSE monitor stream: server-side polling of the debug-bus snapshot.
//!
//! The running app (TUI/headless) rewrites `<config dir>/debug-snapshot.json`
//! twice a second (see [`crate::debug::bus`]); this handler polls that file
//! every [`POLL_INTERVAL`] and pushes each changed snapshot to the browser
//! as a `snapshot` SSE event — the frontend never polls. The same file
//! feeds the second-terminal monitor, so both views agree. When no
//! producer has written a snapshot, a constant empty snapshot is emitted
//! once (the dedupe below collapses repeats, keep-alive comments hold the
//! connection open). There is deliberately no total stream timeout
//! (AGENT.md §2.3).

use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::{
    extract::State,
    response::{
        Sse,
        sse::{Event, KeepAlive},
    },
};
use futures::Stream;
use tokio::sync::mpsc;

use crate::debug::bus::{DebugSnapshot, SNAPSHOT_FILE};
use crate::web::WebState;

/// Server-side snapshot poll cadence (matches the producer rewrite rate).
pub const POLL_INTERVAL: Duration = Duration::from_millis(500);

/// Idle keep-alive comment cadence so proxies/clients see a live stream.
const KEEP_ALIVE_INTERVAL: Duration = Duration::from_secs(15);

/// The snapshot served when the producer file is absent or unreadable.
/// `generated_ms: 0` marks "no producer yet" and keeps dedupe stable.
pub fn empty_snapshot() -> DebugSnapshot {
    DebugSnapshot {
        version: 1,
        pid: 0,
        generated_ms: 0,
        run_active: false,
        active_calls: Vec::new(),
        dropped_lines: 0,
        cache: None,
        call_stats: Vec::new(),
        presync_active: false,
        stages: Vec::new(),
        recent_finished: Vec::new(),
        recent_logs: Vec::new(),
        active_tools: Vec::new(),
    }
}

pub fn snapshot_path(config_dir: &Path) -> PathBuf {
    config_dir.join(SNAPSHOT_FILE)
}

/// Read and parse the current snapshot file; any failure (missing file,
/// torn read mid-rewrite, bad JSON) yields [`empty_snapshot`].
pub async fn load_snapshot(config_dir: &Path) -> DebugSnapshot {
    match tokio::fs::read(snapshot_path(config_dir)).await {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|_| empty_snapshot()),
        Err(_) => empty_snapshot(),
    }
}

/// `GET /api/monitor` — SSE stream of debug-bus snapshots (`event: snapshot`,
/// data = the [`DebugSnapshot`] JSON, identical shape to the snapshot file).
pub async fn monitor_sse(
    State(state): State<WebState>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let (tx, rx) = mpsc::channel::<Result<Event, Infallible>>(16);
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(POLL_INTERVAL);
        let mut last: Option<String> = None;
        loop {
            interval.tick().await;
            let snapshot = load_snapshot(&state.config_dir).await;
            let Ok(data) = serde_json::to_string(&snapshot) else {
                continue;
            };
            if last.as_deref() == Some(data.as_str()) {
                continue;
            }
            last = Some(data.clone());
            let event = Event::default().event("snapshot").data(data);
            if tx.send(Ok(event)).await.is_err() {
                break; // client disconnected
            }
        }
    });
    let stream = futures::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    });
    Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(KEEP_ALIVE_INTERVAL)
            .text("keep-alive"),
    )
}
