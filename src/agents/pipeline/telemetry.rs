//! M1 chunk telemetry: one JSONL record per chunk attempt (sidecar writer).
//!
//! Additive observability only: queue wait, TTFT, generation duration, tok/s,
//! token usage, guard/repair durations, review verdict, retry causes, AIMD slot
//! samples and 429/5xx/stall counts. The pipeline never blocks on telemetry —
//! records travel over a bounded channel and overflow is dropped + counted.
//!
//! The writer appends to a single `telemetry.jsonl` under the volume dir
//! (`O_APPEND` + flush per record, one owner task, no shared lock). This is
//! append-only logging, not a full-file replace, so `atomic_write`
//! (temp→flush→rename) does not apply: existing lines are never rewritten and
//! each line is self-contained.
//!
//! shortcut: transport-internal retries inside `RetryPolicy::drive_while` are
//! not per-attempt attributed here; only pool/worker-observable attempts and
//! error kinds are counted. Attribute transport retries at the M2 dispatcher,
//! which will own the retry budget.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde::{Deserialize, Serialize};

use crate::agents::audit::{FindingCounts, FindingKind};
use crate::llm::Usage;

/// Schema version for the JSONL record. Bump on any field change.
/// U15 (additive within v4): `findings_*` per-kind QA counters below,
/// `#[serde(default)]` so pre-U15 lines parse as zero and old readers
/// ignore the new fields — no version bump, same as the cached-token
/// fields that landed in v4.
pub(super) const SCHEMA_VERSION: u32 = 4;

/// Bounded telemetry channel depth. Small: chunks are few, LLM calls are slow.
const CHANNEL_CAP: usize = 256;

/// One chunk attempt's observable signals. Field names are the M1 contract.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct ChunkTelemetry {
    pub(super) schema_version: u32,
    /// Wall-clock emit time (unix ms). Durations use monotonic `Instant`
    /// deltas captured by the span; this is only the record timestamp.
    pub(super) ts_unix_ms: u64,
    /// Run id (unix nanos at writer start) so lines from resumed runs stay separable.
    pub(super) run_id: u64,
    pub(super) chapter: u32,
    pub(super) chunk: usize,
    /// Translator model id for this chunk (M8 per-model learning). `None` on
    /// pre-v3 lines, which still parse via the serde default.
    #[serde(default)]
    pub(super) model: Option<String>,
    /// Translator calls for this chunk (initial attempts + guard repairs).
    pub(super) attempts: u32,
    pub(super) queue_wait_ms: u64,
    /// First streamed delta of the first streaming attempt, if any streamed.
    pub(super) ttft_ms: Option<u64>,
    /// Summed translator-call walls (initial + repair).
    pub(super) gen_duration_ms: u64,
    pub(super) prompt_tokens: u32,
    pub(super) completion_tokens: u32,
    pub(super) total_tokens: u32,
    /// Prompt tokens served from the provider cache, folded from
    /// [`Usage::cached_tokens`] on every `add_usage`/`set_usage` (B3 5.9).
    /// Additive within schema v4 (serde default on older lines).
    #[serde(default)]
    pub(super) cached_tokens: u32,
    /// `cached_tokens / prompt_tokens` for this chunk, derived on drop;
    /// `0.0` when no prompt tokens were metered. Never stored pre-v4.
    #[serde(default)]
    pub(super) cache_hit_rate: f64,
    /// Hex fingerprint of the translator request's static system prefix
    /// (see `llm::metering`), when the span was tagged from its input.
    #[serde(default)]
    pub(super) prompt_prefix_hash: Option<String>,
    /// TM prompt version (language pack + schema hash) for the chunk's
    /// translator input, paired with `prompt_prefix_hash`.
    #[serde(default)]
    pub(super) prompt_version: Option<String>,
    /// Narrative start kind of the chunk (5.7, C2): `structural_break` /
    /// `pov_change` / `speaker_change` / `location_change`; `None` for a
    /// plain continuation (and on pre-C2 lines). Additive within schema v4.
    #[serde(default)]
    pub(super) scene_start: Option<String>,
    pub(super) toks_per_sec: f64,
    pub(super) guard_ms: u64,
    pub(super) repair_ms: u64,
    /// `approve`/`reject` when an LLM reviewer ran, `bypassed` when M5
    /// selective review skipped the call on a clean draft, else `None`.
    pub(super) review_verdict: Option<String>,
    /// M5 risk score (0 = clean) for the selective-review bypass decision.
    #[serde(default)]
    pub(super) risk_score: Option<u8>,
    /// M5 risk factors that fired; empty exactly when the draft was clean.
    #[serde(default)]
    pub(super) risk_factors: Vec<String>,
    /// U15: findings by QA layer counted at this chunk's assessments
    /// (accumulates across attempts/assessments of the chunk). A guard
    /// PASS is `Mechanical` only — never a semantic verdict.
    #[serde(default)]
    pub(super) findings_mechanical: u32,
    #[serde(default)]
    pub(super) findings_heuristic_semantic: u32,
    #[serde(default)]
    pub(super) findings_llm_semantic: u32,
    /// Retries beyond the first translator call (`retry_causes.len()`).
    pub(super) retry_count: u32,
    pub(super) retry_causes: Vec<String>,
    /// Admission-slot sample at worker start (semaphore permits mirror AIMD).
    pub(super) aimd_slots: Option<usize>,
    pub(super) count_429: u32,
    pub(super) count_5xx: u32,
    pub(super) count_stall: u32,
    /// `committed` | `needs_review` | `aborted` | `error` | `unknown`.
    pub(super) outcome: String,
    /// Channel-overflow drops seen by this handle so far (writer never blocks).
    pub(super) dropped: u64,
}

/// Cloneable sender side. `None` (no handle) means telemetry is off.
#[derive(Debug, Clone)]
pub(super) struct TelemetryHandle {
    tx: tokio::sync::mpsc::Sender<String>,
    dropped: Arc<AtomicUsize>,
    run_id: u64,
}

impl TelemetryHandle {
    /// Start the background append writer for `path`. Returns the handle;
    /// the writer task ends when every handle clone is dropped.
    pub(super) fn start(path: PathBuf) -> Self {
        let run_id = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        let (tx, rx) = tokio::sync::mpsc::channel::<String>(CHANNEL_CAP);
        tokio::spawn(writer_loop(path, rx));
        Self {
            tx,
            dropped: Arc::new(AtomicUsize::new(0)),
            run_id,
        }
    }

    pub(super) fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed) as u64
    }

    /// Serialize + enqueue one record. Never blocks, never fails the caller:
    /// a full/closed channel counts a drop instead.
    pub(super) fn emit(&self, rec: &ChunkTelemetry) {
        let Ok(line) = serde_json::to_string(rec) else {
            return;
        };
        if self.tx.try_send(line).is_err() {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// Background writer: the sole owner of the file handle. Ends when all
/// senders are dropped or on the first IO error (later sends then count as
/// drops via the closed channel).
async fn writer_loop(path: PathBuf, mut rx: tokio::sync::mpsc::Receiver<String>) {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        // Best-effort: a missing volume dir must not fail the pipeline.
        let _ = tokio::fs::create_dir_all(parent).await;
    }
    let open = tokio::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .await;
    let Ok(mut file) = open else { return };
    use tokio::io::AsyncWriteExt;
    while let Some(line) = rx.recv().await {
        if file.write_all(line.as_bytes()).await.is_err() {
            return;
        }
        if file.write_all(b"\n").await.is_err() {
            return;
        }
        // Per-record flush: each line is durable on its own; a crash loses at
        // most the in-flight line, never corrupts earlier ones.
        if file.flush().await.is_err() {
            return;
        }
    }
}

/// Per-chunk span: mutated at each pipeline phase, emitted exactly once on
/// drop (sync `try_send`, so `Drop` never blocks and works on every early
/// return path without touching each return site).
pub(super) struct ChunkSpan {
    rec: ChunkTelemetry,
    handle: Option<TelemetryHandle>,
}

impl ChunkSpan {
    pub(super) fn new(chapter: u32, chunk: usize, handle: Option<TelemetryHandle>) -> Self {
        let run_id = handle.as_ref().map(|h| h.run_id).unwrap_or(0);
        Self {
            rec: ChunkTelemetry {
                schema_version: SCHEMA_VERSION,
                ts_unix_ms: 0,
                run_id,
                chapter,
                chunk,
                model: None,
                attempts: 0,
                queue_wait_ms: 0,
                ttft_ms: None,
                gen_duration_ms: 0,
                prompt_tokens: 0,
                completion_tokens: 0,
                total_tokens: 0,
                cached_tokens: 0,
                cache_hit_rate: 0.0,
                prompt_prefix_hash: None,
                prompt_version: None,
                toks_per_sec: 0.0,
                guard_ms: 0,
                repair_ms: 0,
                review_verdict: None,
                risk_score: None,
                risk_factors: Vec::new(),
                findings_mechanical: 0,
                findings_heuristic_semantic: 0,
                findings_llm_semantic: 0,
                retry_count: 0,
                retry_causes: Vec::new(),
                aimd_slots: None,
                count_429: 0,
                count_5xx: 0,
                count_stall: 0,
                outcome: "unknown".to_string(),
                scene_start: None,
                dropped: 0,
            },
            handle,
        }
    }

    pub(super) fn set_queue_wait(&mut self, ms: u64) {
        self.rec.queue_wait_ms = ms;
    }

    pub(super) fn set_aimd_slots(&mut self, slots: usize) {
        self.rec.aimd_slots = Some(slots);
    }

    /// Attribute this chunk to its translator model (M8 per-model learning).
    pub(super) fn set_model(&mut self, model: &str) {
        if !model.trim().is_empty() {
            self.rec.model = Some(model.to_string());
        }
    }

    /// Record the chunk's narrative start kind (5.7, C2) from its
    /// `ChunkStart` metadata. Observational only — the label never alters
    /// the request, mirroring `set_cache_tags`.
    pub(super) fn set_scene_start(&mut self, start: crate::agents::chunk::ChunkStart) {
        self.rec.scene_start = start.label().map(str::to_string);
    }

    /// Tag this chunk with its translator prefix fingerprint + prompt
    /// version (B3 5.9), computed from the exact input about to be sent.
    /// Observational only: the fingerprint never alters the request.
    pub(super) fn set_cache_tags(
        &mut self,
        input: &crate::agents::runtime::translator::TranslatorInput,
    ) {
        let (fingerprint, version) = crate::agents::runtime::translator::input_cache_tags(input);
        self.set_prefix_fingerprint(&fingerprint);
        self.rec.prompt_version = Some(version);
    }

    pub(super) fn set_prefix_fingerprint(
        &mut self,
        fingerprint: &crate::llm::metering::PrefixFingerprint,
    ) {
        self.rec.prompt_prefix_hash = Some(fingerprint.hex());
    }

    /// One translator call finished (success or failure — usage only folds on
    /// success paths via `add_usage`).
    pub(super) fn add_attempt(&mut self, gen_ms: u64, ttft_ms: Option<u64>) {
        self.rec.attempts = self.rec.attempts.saturating_add(1);
        self.rec.gen_duration_ms = self.rec.gen_duration_ms.saturating_add(gen_ms);
        if self.rec.ttft_ms.is_none() {
            self.rec.ttft_ms = ttft_ms;
        }
    }

    pub(super) fn add_usage(&mut self, usage: &Usage) {
        self.rec.prompt_tokens = self.rec.prompt_tokens.saturating_add(usage.prompt_tokens);
        self.rec.completion_tokens = self
            .rec
            .completion_tokens
            .saturating_add(usage.completion_tokens);
        self.rec.total_tokens = self.rec.total_tokens.saturating_add(usage.total_tokens);
        self.rec.cached_tokens = self.rec.cached_tokens.saturating_add(usage.cached_tokens());
    }

    /// Replace the aggregated totals (for paths that already fold usage into a
    /// result struct and hand it over at the end).
    pub(super) fn set_usage(&mut self, usage: &Usage) {
        self.rec.prompt_tokens = usage.prompt_tokens;
        self.rec.completion_tokens = usage.completion_tokens;
        self.rec.total_tokens = usage.total_tokens;
        self.rec.cached_tokens = usage.cached_tokens();
    }

    pub(super) fn add_guard_ms(&mut self, ms: u64) {
        self.rec.guard_ms = self.rec.guard_ms.saturating_add(ms);
    }

    /// Count `n` findings of one QA layer (U15) into this chunk's record.
    pub(super) fn add_findings(&mut self, kind: FindingKind, n: u32) {
        match kind {
            FindingKind::Mechanical => {
                self.rec.findings_mechanical = self.rec.findings_mechanical.saturating_add(n)
            }
            FindingKind::HeuristicSemantic => {
                self.rec.findings_heuristic_semantic =
                    self.rec.findings_heuristic_semantic.saturating_add(n)
            }
            FindingKind::LlmSemantic => {
                self.rec.findings_llm_semantic = self.rec.findings_llm_semantic.saturating_add(n)
            }
        }
    }

    /// Fold one assessment's per-kind tally (U15) into this chunk's record.
    pub(super) fn add_finding_counts(&mut self, counts: FindingCounts) {
        for kind in FindingKind::ALL {
            self.add_findings(kind, counts.count(kind));
        }
    }

    pub(super) fn add_repair_ms(&mut self, ms: u64) {
        self.rec.repair_ms = self.rec.repair_ms.saturating_add(ms);
    }

    pub(super) fn add_retry_cause(&mut self, cause: &str) {
        self.rec.retry_causes.push(cause.to_string());
        self.rec.retry_count = self.rec.retry_causes.len() as u32;
    }

    pub(super) fn add_429(&mut self) {
        self.rec.count_429 = self.rec.count_429.saturating_add(1);
    }

    pub(super) fn add_5xx(&mut self) {
        self.rec.count_5xx = self.rec.count_5xx.saturating_add(1);
    }

    pub(super) fn add_stall(&mut self) {
        self.rec.count_stall = self.rec.count_stall.saturating_add(1);
    }

    pub(super) fn set_review(&mut self, verdict: Option<String>) {
        self.rec.review_verdict = verdict;
    }

    /// Record the M5 risk decision (score + factors) for calibration.
    pub(super) fn set_risk(&mut self, score: u8, factors: &[String]) {
        self.rec.risk_score = Some(score);
        self.rec.risk_factors = factors.to_vec();
    }

    pub(super) fn set_outcome(&mut self, outcome: &str) {
        self.rec.outcome = outcome.to_string();
    }
}

impl Drop for ChunkSpan {
    fn drop(&mut self) {
        let Some(handle) = self.handle.take() else {
            return;
        };
        self.rec.ts_unix_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let secs = self.rec.gen_duration_ms as f64 / 1000.0;
        if secs > 0.0 {
            self.rec.toks_per_sec = self.rec.completion_tokens as f64 / secs;
        }
        if self.rec.prompt_tokens > 0 {
            self.rec.cache_hit_rate = self.rec.cached_tokens as f64 / self.rec.prompt_tokens as f64;
        }
        self.rec.dropped = handle.dropped();
        handle.emit(&self.rec);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir(tag: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!(
                "telemetry-test-{tag}-{}_{}",
                std::process::id(),
                stamp
            ))
    }

    #[tokio::test]
    async fn record_schema_round_trip() {
        let dir = test_dir("schema");
        let path = dir.join("telemetry.jsonl");
        let handle = TelemetryHandle::start(path.clone());
        {
            let mut span = ChunkSpan::new(1, 0, Some(handle.clone()));
            span.set_queue_wait(12);
            span.set_aimd_slots(4);
            span.set_model("google/gemini-3-flash");
            span.add_attempt(1500, Some(320));
            let usage = Usage {
                prompt_tokens: 100,
                completion_tokens: 50,
                total_tokens: 150,
                ..Usage::default()
            };
            span.add_usage(&usage);
            span.add_guard_ms(1);
            span.add_repair_ms(400);
            span.set_review(Some("approve".to_string()));
            span.add_retry_cause("guard_repair");
            span.add_429();
            span.add_findings(FindingKind::Mechanical, 3);
            span.add_findings(FindingKind::LlmSemantic, 2);
            let mut tally = FindingCounts::default();
            tally.add_finding(FindingKind::HeuristicSemantic);
            span.add_finding_counts(tally);
            span.set_outcome("committed");
        }
        drop(handle);
        // Give the writer a moment to flush, then read back the golden line.
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        let text = std::fs::read_to_string(&path).expect("telemetry file written");
        let rec: ChunkTelemetry =
            serde_json::from_str(text.lines().next().expect("one line")).expect("valid JSON");
        assert_eq!(rec.schema_version, SCHEMA_VERSION);
        assert_eq!((rec.chapter, rec.chunk), (1, 0));
        assert_eq!(rec.attempts, 1);
        assert_eq!(rec.queue_wait_ms, 12);
        assert_eq!(rec.ttft_ms, Some(320));
        assert_eq!(rec.gen_duration_ms, 1500);
        assert_eq!(
            (rec.prompt_tokens, rec.completion_tokens, rec.total_tokens),
            (100, 50, 150)
        );
        assert!((rec.toks_per_sec - 50.0 / 1.5).abs() < 0.01);
        assert_eq!(rec.guard_ms, 1);
        assert_eq!(rec.repair_ms, 400);
        assert_eq!(rec.review_verdict.as_deref(), Some("approve"));
        assert_eq!(rec.retry_count, 1);
        assert_eq!(rec.retry_causes, vec!["guard_repair".to_string()]);
        assert_eq!(rec.aimd_slots, Some(4));
        assert_eq!(rec.model.as_deref(), Some("google/gemini-3-flash"));
        assert_eq!(rec.count_429, 1);
        assert_eq!(rec.findings_mechanical, 3, "U15 per-kind counters");
        assert_eq!(rec.findings_heuristic_semantic, 1);
        assert_eq!(rec.findings_llm_semantic, 2);
        assert_eq!(rec.outcome, "committed");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn full_buffer_never_stalls_pipeline() {
        // Tiny channel (capacity 1) + no receiver progress: try_send must drop,
        // never block. We emulate via a handle whose writer already exited.
        let dir = test_dir("backpressure");
        let path = dir.join("telemetry.jsonl");
        let handle = TelemetryHandle::start(path.clone());
        // Drop the writer by dropping all but one sender, then close the
        // channel from the receiver side is not possible — instead flood past
        // capacity and assert try_send accounting works without awaiting.
        let flood_start = std::time::Instant::now();
        for _ in 0..(CHANNEL_CAP + 50) {
            let rec = ChunkTelemetry {
                schema_version: SCHEMA_VERSION,
                ts_unix_ms: 0,
                run_id: handle.run_id,
                chapter: 1,
                chunk: 0,
                attempts: 1,
                queue_wait_ms: 0,
                ttft_ms: None,
                gen_duration_ms: 10,
                prompt_tokens: 0,
                completion_tokens: 0,
                total_tokens: 0,
                cached_tokens: 0,
                cache_hit_rate: 0.0,
                prompt_prefix_hash: None,
                prompt_version: None,
                scene_start: None,
                toks_per_sec: 0.0,
                guard_ms: 0,
                repair_ms: 0,
                review_verdict: None,
                risk_score: None,
                risk_factors: Vec::new(),
                retry_count: 0,
                retry_causes: Vec::new(),
                aimd_slots: None,
                count_429: 0,
                count_5xx: 0,
                count_stall: 0,
                outcome: "committed".to_string(),
                dropped: 0,
                model: None,
                findings_mechanical: 0,
                findings_heuristic_semantic: 0,
                findings_llm_semantic: 0,
            };
            handle.emit(&rec);
        }
        assert!(
            flood_start.elapsed() < std::time::Duration::from_secs(5),
            "emit must never block the pipeline"
        );
        drop(handle);
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn retry_counts_reconcile_with_usage() {
        // Fixture: 2 attempts (1 stall + 1 success), usage only on success.
        // Record must show attempts=2, one stall cause, totals from Usage.
        let dir = test_dir("reconcile");
        let path = dir.join("telemetry.jsonl");
        let handle = TelemetryHandle::start(path.clone());
        {
            let mut span = ChunkSpan::new(2, 3, Some(handle.clone()));
            span.add_attempt(900, None);
            span.add_stall();
            span.add_retry_cause("stall");
            span.add_attempt(1200, Some(210));
            let usage = Usage {
                prompt_tokens: 200,
                completion_tokens: 120,
                total_tokens: 320,
                ..Usage::default()
            };
            span.add_usage(&usage);
            span.set_outcome("committed");
        }
        drop(handle);
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        let text = std::fs::read_to_string(&path).expect("telemetry file written");
        let rec: ChunkTelemetry =
            serde_json::from_str(text.lines().next().expect("one line")).expect("valid JSON");
        assert_eq!(rec.attempts, 2);
        assert_eq!(rec.retry_count, 1);
        assert_eq!(rec.count_stall, 1);
        assert_eq!(rec.total_tokens, 320);
        assert_eq!(rec.ttft_ms, Some(210), "first streaming attempt wins");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn v2_lines_without_model_still_parse() {
        // Pre-M8 records carry no `model`: they must keep parsing (as
        // unattributed) so history replay can mix old and new lines.
        let line = r#"{"schema_version":2,"ts_unix_ms":1,"run_id":7,"chapter":1,"chunk":0,"attempts":1,"queue_wait_ms":0,"ttft_ms":null,"gen_duration_ms":10,"prompt_tokens":4000,"completion_tokens":2500,"total_tokens":6500,"toks_per_sec":250.0,"guard_ms":0,"repair_ms":0,"review_verdict":null,"retry_count":0,"retry_causes":[],"aimd_slots":null,"count_429":0,"count_5xx":0,"count_stall":0,"outcome":"committed","dropped":0}"#;
        let rec: ChunkTelemetry = serde_json::from_str(line).expect("v2 line parses");
        assert_eq!(rec.model, None);
        assert_eq!((rec.prompt_tokens, rec.completion_tokens), (4000, 2500));
    }

    #[test]
    fn scene_start_label_round_trips_and_defaults() {
        // Pre-C2 lines carry no `scene_start`: they parse as a plain
        // continuation, and a narrative break records its stable label.
        let line = r#"{"schema_version":4,"ts_unix_ms":1,"run_id":7,"chapter":1,"chunk":0,"attempts":1,"queue_wait_ms":0,"ttft_ms":null,"gen_duration_ms":10,"prompt_tokens":4000,"completion_tokens":2500,"total_tokens":6500,"toks_per_sec":250.0,"guard_ms":0,"repair_ms":0,"review_verdict":null,"retry_count":0,"retry_causes":[],"aimd_slots":null,"count_429":0,"count_5xx":0,"count_stall":0,"outcome":"committed","dropped":0}"#;
        let rec: ChunkTelemetry = serde_json::from_str(line).expect("pre-C2 line parses");
        assert_eq!(rec.scene_start, None);
        let mut span = ChunkSpan::new(1, 2, None);
        span.set_scene_start(crate::agents::chunk::ChunkStart::NarrativeBreak(
            crate::agents::chunk::NarrativeSignal::PovChange,
        ));
        assert_eq!(span.rec.scene_start.as_deref(), Some("pov_change"));
        span.set_scene_start(crate::agents::chunk::ChunkStart::Continuation);
        assert_eq!(span.rec.scene_start, None);
    }

    #[test]
    fn pre_u15_v4_line_defaults_finding_counts_to_zero() {
        let line = r#"{"schema_version":4,"ts_unix_ms":1,"run_id":7,"chapter":1,"chunk":0,"attempts":1,"queue_wait_ms":0,"ttft_ms":null,"gen_duration_ms":10,"prompt_tokens":4000,"completion_tokens":2500,"total_tokens":6500,"toks_per_sec":250.0,"guard_ms":0,"repair_ms":0,"review_verdict":null,"retry_count":0,"retry_causes":[],"aimd_slots":null,"count_429":0,"count_5xx":0,"count_stall":0,"outcome":"committed","dropped":0}"#;
        let rec: ChunkTelemetry = serde_json::from_str(line).expect("pre-U15 line parses");
        assert_eq!(rec.findings_mechanical, 0);
        assert_eq!(rec.findings_heuristic_semantic, 0);
        assert_eq!(rec.findings_llm_semantic, 0);
    }
    #[tokio::test]
    async fn metered_run_records_cache_fields() {
        // Repro (B3 5.9): a metered translator call must leave cache stats in
        // the telemetry record — cached tokens, hit rate, prefix hash — and
        // the same prefix must be visible in the global meter snapshot.
        let dir = test_dir("cache");
        let path = dir.join("telemetry.jsonl");
        let req = crate::llm::ChatRequest::new(
            "m",
            vec![
                crate::llm::Message::system("style-b3-cache-repro"),
                crate::llm::Message::user("chunk"),
            ],
        );
        let usage = Usage {
            prompt_tokens: 1000,
            completion_tokens: 100,
            total_tokens: 1100,
            prompt_tokens_details: Some(crate::llm::PromptTokensDetails { cached_tokens: 800 }),
            ..Usage::default()
        };
        crate::llm::metering::record_response(&req, Some(&usage));
        let fp = crate::llm::metering::prefix_fingerprint(&req.messages);
        let handle = TelemetryHandle::start(path.clone());
        {
            let mut span = ChunkSpan::new(1, 0, Some(handle.clone()));
            span.set_prefix_fingerprint(&fp);
            span.add_attempt(100, None);
            span.add_usage(&usage);
            span.set_outcome("committed");
        }
        drop(handle);
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        let text = std::fs::read_to_string(&path).expect("telemetry file written");
        let rec: ChunkTelemetry =
            serde_json::from_str(text.lines().next().expect("one line")).expect("valid JSON");
        assert_eq!(rec.cached_tokens, 800);
        assert!((rec.cache_hit_rate - 0.8).abs() < 1e-9);
        assert_eq!(rec.prompt_prefix_hash.as_deref(), Some(fp.hex().as_str()));
        assert!(
            crate::llm::metering::global_snapshot()
                .iter()
                .any(|(hex, stats)| hex == &fp.hex() && stats.cached_tokens >= 800)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
