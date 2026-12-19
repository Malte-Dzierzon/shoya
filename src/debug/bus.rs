//! File-backed debug bus feeding the second-terminal `sha debug` monitor.
//!
//! The running app records curated events, every LLM API call (via a
//! [`crate::debug::calls::DebugClient`] wrapper on the leaf transports) and orchestrator tool
//! executions here. A standalone `shoya debug-monitor` process in another
//! terminal tails the feed plus a periodically rewritten snapshot — no
//! sockets, no shared memory, no changes to the app event channel.
//!
//! Transport: `<config dir>/debug-bus.jsonl` (append-only, rotated past
//! 5 MiB like `debug.log`) and `<config dir>/debug-snapshot.json` (atomic
//! temp→rename, rewritten twice a second). Both are 0600 on Unix. Prompt
//! bodies, responses and full tool arguments are never recorded — only
//! counts, previews (capped), timings and already user-visible log lines.
//! `SHOYA_DEBUG=0` disables the producer (`HONYA_DEBUG=0` is the deprecated
//! fallback); the monitor then idles.

use std::collections::{HashMap, VecDeque};
use std::sync::{
    Arc, LazyLock, Mutex,
    atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::debug::calls::{CallMeta, LlmCall, ToolCall};
use crate::llm::{StreamDelta, Usage};

/// Append feed filename under the config dir.
pub const FEED_FILE: &str = "debug-bus.jsonl";
/// Atomically rewritten snapshot filename under the config dir.
pub const SNAPSHOT_FILE: &str = "debug-snapshot.json";
/// In-memory ring cap for the feed (tests + `--here` readers, never unbounded).
const FEED_MEM_CAP: usize = 256;
/// Preview cap for tool args / result details / error strings.
const PREVIEW_CAP: usize = 200;
/// Snapshot rewrite cadence.
pub(crate) const SNAPSHOT_INTERVAL: Duration = Duration::from_millis(500);
/// Bounded producer→writer channel (mirrors the telemetry drop-not-block rule).
const CHANNEL_CAP: usize = 1024;

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Wall clock for snapshot staleness checks (shared with the monitor).
pub fn snapshot_now_ms() -> u64 {
    now_ms()
}

pub(crate) fn preview(text: &str) -> String {
    let one_line: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.chars().count() <= PREVIEW_CAP {
        return one_line;
    }
    let cut: String = one_line.chars().take(PREVIEW_CAP).collect();
    format!("{cut}…")
}

/// Where an LLM call comes from. Travels beside the request in
/// [`CallMeta`] (a task-local), never on the wire, so the transport wrapper
/// can attribute every call.
#[derive(Debug, Clone, Default, Serialize)]
pub struct DebugScope {
    pub agent: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chapter: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chunk: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attempt: Option<u32>,
}

impl DebugScope {
    pub fn new(agent: impl Into<String>) -> Self {
        Self {
            agent: agent.into(),
            chapter: None,
            chunk: None,
            attempt: None,
        }
    }

    pub fn with_chapter(mut self, chapter: u32) -> Self {
        self.chapter = Some(chapter);
        self
    }

    pub fn with_chunk(mut self, chunk: usize, attempt: u32) -> Self {
        self.chunk = Some(chunk);
        self.attempt = Some(attempt);
        self
    }
}

/// One line of the JSONL feed. Errors carry truncated display strings only.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DebugRecord {
    LlmStarted {
        id: String,
        ts_ms: u64,
        provider: String,
        model: String,
        agent: String,
        chapter: Option<u32>,
        chunk: Option<usize>,
        attempt: Option<u32>,
        stream: bool,
    },
    LlmFinished {
        id: String,
        ts_ms: u64,
        provider: String,
        model: String,
        agent: String,
        chapter: Option<u32>,
        chunk: Option<usize>,
        attempt: Option<u32>,
        ok: bool,
        duration_ms: u64,
        ttft_ms: Option<u64>,
        prompt_tokens: u32,
        #[serde(default)]
        cached_tokens: u32,
        completion_tokens: u32,
        total_tokens: u32,
        tokens_per_sec: f64,
        cost_usd: f64,
        error: Option<String>,
    },
    ToolStarted {
        id: String,
        ts_ms: u64,
        name: String,
        context: String,
        args_preview: String,
    },
    ToolFinished {
        id: String,
        ts_ms: u64,
        name: String,
        context: String,
        ok: bool,
        duration_ms: u64,
        detail: String,
    },
    Log {
        ts_ms: u64,
        level: String,
        msg: String,
    },
    /// Lexical TM fuzzy suggestions surfaced for one translator chunk.
    /// Counts/scores only — no source or payload text crosses into the
    /// debug feed (no side channel around the 0600 TM file).
    TmSuggestions {
        ts_ms: u64,
        agent: String,
        chapter: Option<u32>,
        chunk: Option<usize>,
        attempt: Option<u32>,
        candidates: usize,
        best_permille: u32,
    },
}

/// Live counters for one in-flight LLM call (atomics: deltas update lock-free).
pub(crate) struct CallLive {
    pub(crate) provider: String,
    pub(crate) model: String,
    pub(crate) agent: String,
    pub(crate) chapter: Option<u32>,
    pub(crate) chunk: Option<usize>,
    pub(crate) attempt: Option<u32>,
    pub(crate) stream: bool,
    pub(crate) started: Instant,
    pub(crate) start_ms: u64,
    pub(crate) content_chars: AtomicU64,
    pub(crate) reasoning_chars: AtomicU64,
    pub(crate) first_delta: Mutex<Option<Instant>>,
}

impl CallLive {
    /// Account one streamed delta (content feeds the tok/s estimate).
    pub(crate) fn add_delta(&self, delta: &StreamDelta<'_>) {
        match delta {
            StreamDelta::Content(text) => {
                self.content_chars
                    .fetch_add(text.chars().count() as u64, Ordering::Relaxed);
                self.note_first();
            }
            StreamDelta::Reasoning(text) => {
                self.reasoning_chars
                    .fetch_add(text.chars().count() as u64, Ordering::Relaxed);
                self.note_first();
            }
        }
    }

    fn note_first(&self) {
        if let Ok(mut slot) = self.first_delta.lock()
            && slot.is_none()
        {
            *slot = Some(Instant::now());
        }
    }
}

/// Serializable view of one in-flight call for the snapshot.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActiveCallView {
    pub id: String,
    pub provider: String,
    pub model: String,
    pub agent: String,
    pub chapter: Option<u32>,
    pub chunk: Option<usize>,
    pub attempt: Option<u32>,
    /// True while the transport streams deltas (throughput stays estimated).
    pub stream: bool,
    pub elapsed_ms: u64,
    pub ttft_ms: Option<u64>,
    /// Streamed content chars so far (live throughput proxy, not tokens).
    pub stream_chars: u64,
    /// Estimated completion tok/s from content chars (`chars / 4`), `~`-marked
    /// in the UI. Exact tok/s arrives on the finish record.
    pub est_tokens_per_sec: f64,
}

/// Per-prefix cache counters for the snapshot (B3 5.9), mirrored from
/// [`crate::llm::metering::PrefixStats`] plus its derived hit rate.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachePrefixView {
    pub prefix_hash: String,
    pub requests: u64,
    pub prompt_tokens: u64,
    pub cached_tokens: u64,
    pub cache_hit_rate: f64,
}

/// Aggregated cache stats for the snapshot: run totals over all prefixes
/// plus the per-prefix breakdown. `None` until the first metered call.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CacheStatsView {
    pub prompt_tokens: u64,
    pub cached_tokens: u64,
    pub cache_hit_rate: f64,
    pub prefixes: Vec<CachePrefixView>,
}

fn cache_stats_view() -> Option<CacheStatsView> {
    let snapshot = crate::llm::metering::global_snapshot();
    if snapshot.is_empty() {
        return None;
    }
    let mut prompt_tokens = 0u64;
    let mut cached_tokens = 0u64;
    let mut prefixes = Vec::with_capacity(snapshot.len());
    for (prefix_hash, stats) in snapshot {
        prompt_tokens = prompt_tokens.saturating_add(stats.prompt_tokens);
        cached_tokens = cached_tokens.saturating_add(stats.cached_tokens);
        prefixes.push(CachePrefixView {
            prefix_hash,
            requests: stats.requests,
            prompt_tokens: stats.prompt_tokens,
            cached_tokens: stats.cached_tokens,
            cache_hit_rate: stats.cache_hit_rate(),
        });
    }
    Some(CacheStatsView {
        prompt_tokens,
        cached_tokens,
        cache_hit_rate: if prompt_tokens == 0 {
            0.0
        } else {
            cached_tokens as f64 / prompt_tokens as f64
        },
        prefixes,
    })
}

/// The snapshot the monitor polls: heartbeat + whatever is in flight now.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DebugSnapshot {
    pub version: u32,
    pub pid: u32,
    pub generated_ms: u64,
    pub run_active: bool,
    pub active_calls: Vec<ActiveCallView>,
    pub dropped_lines: u64,
    #[serde(default)]
    pub cache: Option<CacheStatsView>,
}

struct ActiveTool {
    name: String,
    context: String,
    started: Instant,
}

/// Messages for the single background writer thread: feed lines plus
/// session-log lifecycle. Dropped (never blocking) when the channel is full.
pub(crate) enum WriterMsg {
    FeedLine(String),
    SessionBegin {
        path: std::path::PathBuf,
        label: String,
    },
    SessionEnd,
}

struct Inner {
    feed_mem: Mutex<VecDeque<String>>,
    active: Mutex<HashMap<String, Arc<CallLive>>>,
    tools: Mutex<HashMap<String, ActiveTool>>,
    next_id: AtomicU64,
    dropped: AtomicUsize,
    run_active: AtomicBool,
    presync_active: AtomicBool,
    feed_path: std::path::PathBuf,
    snapshot_path: std::path::PathBuf,
    writer: Mutex<Option<std::sync::mpsc::SyncSender<WriterMsg>>>,
    writer_started: AtomicBool,
}

/// Cloneable handle to the debug bus. The global instance owns the writer
/// thread; explicit instances (tests) stay fully in-memory.
#[derive(Clone)]
pub struct Recorder {
    inner: Arc<Inner>,
}

impl Recorder {
    pub fn with_paths(feed_path: std::path::PathBuf, snapshot_path: std::path::PathBuf) -> Self {
        Self {
            inner: Arc::new(Inner {
                feed_mem: Mutex::new(VecDeque::new()),
                active: Mutex::new(HashMap::new()),
                tools: Mutex::new(HashMap::new()),
                next_id: AtomicU64::new(1),
                dropped: AtomicUsize::new(0),
                run_active: AtomicBool::new(false),
                presync_active: AtomicBool::new(false),
                feed_path,
                snapshot_path,
                writer: Mutex::new(None),
                writer_started: AtomicBool::new(false),
            }),
        }
    }

    pub fn enabled(&self) -> bool {
        crate::debug::enabled()
    }

    pub(crate) fn set_run_active(&self, active: bool) {
        self.inner.run_active.store(active, Ordering::Relaxed);
    }

    pub(crate) fn set_presync_active(&self, active: bool) {
        self.inner.presync_active.store(active, Ordering::Relaxed);
    }

    pub(crate) fn feed_paths(&self) -> (std::path::PathBuf, std::path::PathBuf) {
        (
            self.inner.feed_path.clone(),
            self.inner.snapshot_path.clone(),
        )
    }

    pub(crate) fn emit(&self, rec: &DebugRecord) {
        let Ok(line) = serde_json::to_string(rec) else {
            return;
        };
        if let Ok(mut mem) = self.inner.feed_mem.lock() {
            if mem.len() >= FEED_MEM_CAP {
                mem.pop_front();
            }
            mem.push_back(line.clone());
        }
        if !self.enabled() {
            return;
        }
        let sender = self
            .inner
            .writer
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(tx) = sender
            && tx.try_send(WriterMsg::FeedLine(line)).is_err()
        {
            self.inner.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn send_writer(&self, msg: WriterMsg) {
        if !self.enabled() {
            return;
        }
        if let Ok(guard) = self.inner.writer.lock()
            && let Some(tx) = guard.as_ref()
            && tx.try_send(msg).is_err()
        {
            self.inner.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Open a per-run session log at `dir/session-<ts>-pid<PID>.log`
    /// (keeps the newest 20). No-op when the bus is disabled.
    pub fn start_session(&self, dir: &std::path::Path, label: String) {
        self.send_writer(WriterMsg::SessionBegin {
            path: dir.join(crate::debug::session::session_filename()),
            label,
        });
    }

    /// Close the current session log with a totals footer. No-op when idle.
    pub fn end_session(&self) {
        self.send_writer(WriterMsg::SessionEnd);
    }

    /// Start the single background thread: feed appends + snapshot rewrites.
    /// Idempotent; a missing config dir only disables file output, never the caller.
    pub fn start_writer(&self) {
        if !self.enabled()
            || self
                .inner
                .writer_started
                .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
        {
            return;
        }
        let (tx, rx) = std::sync::mpsc::sync_channel::<WriterMsg>(CHANNEL_CAP);
        *self.inner.writer.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
        let rec = self.clone();
        std::thread::Builder::new()
            .name("shoya-debug-bus".to_string())
            .spawn(move || crate::debug::writer::writer_loop(rec, rx, SNAPSHOT_INTERVAL))
            .ok();
    }

    fn next_id(&self, prefix: &str) -> String {
        let n = self.inner.next_id.fetch_add(1, Ordering::SeqCst);
        format!("{prefix}-{n}")
    }

    /// Track one LLM call from dispatch to completion.
    pub fn start_llm(&self, provider: &str, model: &str, meta: &CallMeta, stream: bool) -> LlmCall {
        let scope = &meta.scope;
        let id = self.next_id("llm");
        let live = Arc::new(CallLive {
            provider: provider.to_string(),
            model: model.to_string(),
            agent: if scope.agent.is_empty() {
                "unknown".to_string()
            } else {
                scope.agent.clone()
            },
            chapter: scope.chapter,
            chunk: scope.chunk,
            attempt: scope.attempt,
            stream,
            started: Instant::now(),
            start_ms: now_ms(),
            content_chars: AtomicU64::new(0),
            reasoning_chars: AtomicU64::new(0),
            first_delta: Mutex::new(None),
        });
        if let Ok(mut active) = self.inner.active.lock() {
            active.insert(id.clone(), Arc::clone(&live));
        }
        self.emit(&DebugRecord::LlmStarted {
            id: id.clone(),
            ts_ms: live.start_ms,
            provider: live.provider.clone(),
            model: live.model.clone(),
            agent: live.agent.clone(),
            chapter: live.chapter,
            chunk: live.chunk,
            attempt: live.attempt,
            stream,
        });
        LlmCall::new(self.clone(), id, live)
    }

    pub(crate) fn finish_llm(&self, call: &LlmCall, usage: Option<&Usage>, error: Option<String>) {
        if !call.mark_finished() {
            return;
        }
        if let Ok(mut active) = self.inner.active.lock() {
            active.remove(call.id());
        }
        let duration = call.live().started.elapsed();
        let duration_ms = duration.as_millis() as u64;
        let ttft_ms = call
            .live()
            .first_delta
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .map(|t| t.saturating_duration_since(call.live().started).as_millis() as u64);
        let (prompt, cached, completion, total, cost) = usage
            .map(|u| {
                (
                    u.prompt_tokens,
                    u.cached_tokens(),
                    u.completion_tokens,
                    u.total_tokens,
                    u.cost_usd(),
                )
            })
            .unwrap_or_default();
        let secs = duration.as_secs_f64();
        // Sub-millisecond completions (local judgements, cached answers)
        // have no measurable rate — report 0.0 instead of a fake 700k t/s.
        let tokens_per_sec = if duration_ms == 0 {
            0.0
        } else {
            completion as f64 / secs
        };
        self.emit(&DebugRecord::LlmFinished {
            id: call.id().to_string(),
            ts_ms: now_ms(),
            provider: call.live().provider.clone(),
            model: call.live().model.clone(),
            agent: call.live().agent.clone(),
            chapter: call.live().chapter,
            chunk: call.live().chunk,
            attempt: call.live().attempt,
            ok: error.is_none(),
            duration_ms,
            ttft_ms,
            prompt_tokens: prompt,
            cached_tokens: cached,
            completion_tokens: completion,
            total_tokens: total,
            tokens_per_sec,
            cost_usd: cost,
            error: error.map(|e| preview(&e)),
        });
    }

    /// Track one orchestrator tool execution.
    pub fn start_tool(&self, name: &str, context: String, args_preview: String) -> ToolCall {
        let id = self.next_id("tool");
        if let Ok(mut tools) = self.inner.tools.lock() {
            tools.insert(
                id.clone(),
                ActiveTool {
                    name: name.to_string(),
                    context: context.clone(),
                    started: Instant::now(),
                },
            );
        }
        self.emit(&DebugRecord::ToolStarted {
            id: id.clone(),
            ts_ms: now_ms(),
            name: name.to_string(),
            context,
            args_preview: preview(&args_preview),
        });
        ToolCall::new(self.clone(), id)
    }

    pub(crate) fn finish_tool(&self, call: &ToolCall, ok: bool, detail: String) {
        if !call.mark_finished() {
            return;
        }
        let (name, context, duration_ms) = if let Ok(mut tools) = self.inner.tools.lock() {
            tools
                .remove(call.id())
                .map(|t| (t.name, t.context, t.started.elapsed().as_millis() as u64))
                .unwrap_or_else(|| ("unknown".to_string(), String::new(), 0))
        } else {
            ("unknown".to_string(), String::new(), 0)
        };
        let detail = if context.is_empty() {
            preview(&detail)
        } else {
            preview(&format!("{context} · {detail}"))
        };
        self.emit(&DebugRecord::ToolFinished {
            id: call.id().to_string(),
            ts_ms: now_ms(),
            name,
            context,
            ok,
            duration_ms,
            detail,
        });
    }

    /// Build the current snapshot (active calls + heartbeat).
    pub fn snapshot(&self) -> DebugSnapshot {
        let active = self
            .inner
            .active
            .lock()
            .map(|m| {
                m.iter()
                    .map(|(id, c)| (id.clone(), Arc::clone(c)))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let mut calls: Vec<ActiveCallView> = active.iter().map(|(id, c)| view_of(id, c)).collect();
        calls.sort_by(|a, b| a.id.cmp(&b.id));
        DebugSnapshot {
            version: 1,
            pid: std::process::id(),
            generated_ms: now_ms(),
            run_active: self.inner.run_active.load(Ordering::Relaxed)
                || self.inner.presync_active.load(Ordering::Relaxed),
            active_calls: calls,
            dropped_lines: self.inner.dropped.load(Ordering::Relaxed) as u64,
            cache: cache_stats_view(),
        }
    }

    /// In-memory feed contents (oldest first) — tests and inline readers.
    pub fn feed_lines(&self) -> Vec<String> {
        self.inner
            .feed_mem
            .lock()
            .map(|m| m.iter().cloned().collect())
            .unwrap_or_default()
    }
}

fn view_of(id: &str, c: &Arc<CallLive>) -> ActiveCallView {
    let elapsed_ms = c.started.elapsed().as_millis() as u64;
    let chars = c.content_chars.load(Ordering::Relaxed);
    let secs = c.started.elapsed().as_secs_f64();
    ActiveCallView {
        id: id.to_string(),
        provider: c.provider.clone(),
        model: c.model.clone(),
        agent: c.agent.clone(),
        chapter: c.chapter,
        chunk: c.chunk,
        attempt: c.attempt,
        stream: c.stream,
        elapsed_ms,
        ttft_ms: c
            .first_delta
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .map(|t| t.saturating_duration_since(c.started).as_millis() as u64),
        stream_chars: chars,
        // Floor the window at 1s: sub-second bursts would otherwise flash
        // triple-digit rates that say nothing about sustained throughput.
        est_tokens_per_sec: chars as f64 / 4.0 / secs.max(1.0),
    }
}

static GLOBAL: LazyLock<Recorder> = LazyLock::new(|| {
    let dir = crate::config::config_dir();
    let rec = Recorder::with_paths(dir.join(FEED_FILE), dir.join(SNAPSHOT_FILE));
    rec.start_writer();
    rec
});

/// Process-global bus (file-backed unless `SHOYA_DEBUG=0` / `HONYA_DEBUG=0`).
pub fn global() -> &'static Recorder {
    &GLOBAL
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_recorder(tag: &str) -> Recorder {
        let dir = std::env::temp_dir().join(format!("shoya-debugbus-{tag}-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        Recorder::with_paths(dir.join(FEED_FILE), dir.join(SNAPSHOT_FILE))
    }

    #[test]
    fn records_serialize_with_stable_tags() {
        let rec = DebugRecord::ToolFinished {
            id: "tool-1".to_string(),
            ts_ms: 7,
            name: "upsert_term".to_string(),
            context: "ch 2".to_string(),
            ok: true,
            duration_ms: 3,
            detail: "ok".to_string(),
        };
        let line = serde_json::to_string(&rec).unwrap();
        assert!(line.contains("\"type\":\"tool_finished\""), "{line}");
        let back: DebugRecord = serde_json::from_str(&line).unwrap();
        assert!(matches!(back, DebugRecord::ToolFinished { .. }));
    }

    #[test]
    fn tool_guard_emits_paired_records() {
        let recorder = test_recorder("tool");
        let call = recorder.start_tool("upsert_term", "ch 2".to_string(), "{\"a\":1}".to_string());
        assert_eq!(recorder.snapshot().active_calls.len(), 0);
        call.finish(true, "upserted".to_string());
        let kinds: Vec<String> = recorder
            .feed_lines()
            .iter()
            .filter_map(|l| {
                serde_json::from_str::<serde_json::Value>(l)
                    .ok()
                    .and_then(|v| v.get("type").and_then(|t| t.as_str()).map(str::to_string))
            })
            .collect();
        assert_eq!(kinds, vec!["tool_started", "tool_finished"]);
    }
    #[test]
    fn sub_ms_finishes_report_zero_tps() {
        let recorder = test_recorder("tps");
        let call = recorder.start_llm("system-one", "jev-1.13", &CallMeta::default(), false);
        call.finish(
            Some(&crate::llm::Usage {
                prompt_tokens: 10,
                completion_tokens: 60,
                total_tokens: 70,
                ..Default::default()
            }),
            None,
        );
        let lines = recorder.feed_lines();
        let fin: DebugRecord = serde_json::from_str(&lines[lines.len() - 1]).unwrap();
        match fin {
            DebugRecord::LlmFinished {
                duration_ms,
                tokens_per_sec,
                completion_tokens,
                ..
            } => {
                assert_eq!(completion_tokens, 60);
                if duration_ms == 0 {
                    assert_eq!(
                        tokens_per_sec, 0.0,
                        "no measurable duration means no rate, not 700k t/s"
                    );
                } else {
                    assert!(
                        tokens_per_sec.is_finite() && tokens_per_sec >= 0.0,
                        "rate stays sane, got {tokens_per_sec}"
                    );
                }
            }
            other => panic!("expected an llm_finished record, got {other:?}"),
        }
    }
    #[test]
    fn snapshot_carries_cache_stats_after_metered_run() {
        // Repro (B3 5.9): after a metered call the debug snapshot (what
        // `shoya debug-monitor` polls) must carry cache stats, and a
        // pre-cache snapshot line must still parse.
        let recorder = test_recorder("cache");
        let req = crate::llm::ChatRequest::new(
            "m",
            vec![
                crate::llm::Message::system("style-b3-debug-repro"),
                crate::llm::Message::user("chunk"),
            ],
        );
        let usage = crate::llm::Usage {
            prompt_tokens: 500,
            prompt_tokens_details: Some(crate::llm::PromptTokensDetails { cached_tokens: 250 }),
            ..crate::llm::Usage::default()
        };
        crate::llm::metering::record_response(&req, Some(&usage));
        let fp = crate::llm::metering::prefix_fingerprint(&req.messages);
        let snap = recorder.snapshot();
        let cache = snap.cache.as_ref().expect("snapshot carries cache stats");
        let entry = cache
            .prefixes
            .iter()
            .find(|p| p.prefix_hash == fp.hex())
            .expect("metered prefix present");
        assert_eq!(entry.cached_tokens, 250);
        assert!((entry.cache_hit_rate - 0.5).abs() < 1e-9);
        assert!(cache.cached_tokens >= 250 && cache.prompt_tokens >= 500);
        let text = serde_json::to_string(&snap).unwrap();
        assert!(text.contains("\"cached_tokens\":250"), "{text}");
        let old = r#"{"version":1,"pid":1,"generated_ms":0,"run_active":false,"active_calls":[],"dropped_lines":0}"#;
        let parsed: DebugSnapshot = serde_json::from_str(old).expect("old snapshot parses");
        assert!(parsed.cache.is_none());
    }

    #[test]
    fn bus_dropped_counter_increments_when_writer_channel_full() {
        let rec = test_recorder("drop");
        assert!(
            rec.enabled(),
            "the drop path sits behind the writer send, which needs an enabled bus"
        );
        // In-memory recorders start no writer; install a cap-2 channel with
        // no receiver draining it so try_send deterministically fills.
        let (tx, rx) = std::sync::mpsc::sync_channel::<WriterMsg>(2);
        *rec.inner.writer.lock().unwrap() = Some(tx);
        for i in 0..5u64 {
            rec.emit(&DebugRecord::Log {
                ts_ms: i,
                level: "info".to_string(),
                msg: format!("drop-{i}"),
            });
        }
        assert_eq!(
            rec.snapshot().dropped_lines,
            3,
            "cap 2 accepts two lines; the other three drop instead of blocking"
        );
        assert_eq!(rec.feed_lines().len(), 5, "in-memory feed keeps every line");
        drop(rx);
    }
}
