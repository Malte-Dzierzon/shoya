//! Drives the per-chapter / per-chunk pipeline and emits the UI `AppEvent` stream.
//! Image-only chapters skip agents; prose runs translate → audit → review. Approved
//! Target-language text is appended app-side; exhausted retries are committed
//! with a review-needed marker so the chapter can finish.

use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crate::agents::audit;
use crate::agents::audit::{
    audit_character_pronoun_rules, normalize_japanese_punctuation_residue,
    strip_copied_continuity_for_language,
};
use crate::agents::audit_judge;
use crate::agents::aimd::AimdLimiter;
use crate::agents::chunk::{Chunk, chunk_chapter};
use crate::agents::coherence;
use crate::agents::continuity;
use crate::agents::entity_candidates;
use crate::agents::prepass;
use crate::agents::prompts::with_style_bible_block;
use crate::agents::prompts::{build_orchestrator_metadata_msg, orchestrator_system_for_source};
use crate::agents::reference_scope;
use crate::agents::review_gate;
use crate::agents::reviewer::review_chunk;
use crate::agents::tools::{WorkspaceTools, orchestrator_tools};
use crate::agents::translator::{
    TranslatorInput, TranslatorStreamError, translate_chunk_streaming,
};
use crate::cleanse;
use crate::llm::client::{ClientSet, LlmClient};
use crate::llm::tool_loop::run_tool_loop;
use crate::llm::{ChatRequest, Message, Tool, Usage};
use crate::model::{
    AgentModel, AgentRole, AppConfig, AppEvent, ChapterStatus, ChunkState, ContinuityNote, EventTx,
    GlossaryTerm, LogLevel, ModelSet, ReviewVerdict, ReviewerOut, ServiceTier, SourceLanguage,
    TargetLanguage, ThoughtProcess, ThoughtProcessField, TokenUsage, TranslatorOut, UsageStats,
};
use crate::workspace::{Workspace, characters, data_block, glossary, translation, volume, volume_bible};

/// Shared, cheap-to-clone run control toggled by the UI (p pause / s stop) and
/// polled by the pipeline between chunks. 0 = running, 1 = paused, 2 = stopped.
#[derive(Clone)]
pub struct RunControl(Arc<AtomicU8>);

impl RunControl {
    pub fn new() -> Self {
        Self(Arc::new(AtomicU8::new(0)))
    }
    pub fn stop(&self) {
        self.0.store(2, Ordering::Relaxed);
    }
    /// Pause↔resume toggle (no effect once stopped).
    pub fn toggle_pause(&self) {
        let _ = self
            .0
            .compare_exchange(0, 1, Ordering::Relaxed, Ordering::Relaxed)
            .or_else(|_| {
                self.0
                    .compare_exchange(1, 0, Ordering::Relaxed, Ordering::Relaxed)
            });
    }
    pub fn is_paused(&self) -> bool {
        self.0.load(Ordering::Relaxed) == 1
    }
    pub fn is_stopped(&self) -> bool {
        self.0.load(Ordering::Relaxed) == 2
    }
}

impl Default for RunControl {
    fn default() -> Self {
        Self::new()
    }
}

/// Queue shared by the UI and pipeline. Items are `(vol, chapter)` because chapter
/// numbers repeat across volumes.
///
/// `running` is kept out of `pending`; UI mutations only touch `pending`, so the
/// active chapter cannot be reordered or removed.
#[derive(Clone, Default)]
pub struct ChapterQueue(Arc<Mutex<QueueInner>>);

#[derive(Default)]
struct QueueInner {
    pending: VecDeque<(u32, u32)>,
    running: Option<(u32, u32)>,
}

impl ChapterQueue {
    pub fn new(items: Vec<(u32, u32)>) -> Self {
        Self(Arc::new(Mutex::new(QueueInner {
            pending: items.into_iter().collect(),
            running: None,
        })))
    }

    pub fn seed(&self, items: Vec<(u32, u32)>) {
        let mut g = self.0.lock().unwrap();
        for it in items {
            if g.running == Some(it) || g.pending.contains(&it) {
                continue;
            }
            g.pending.push_back(it);
        }
    }

    pub fn next(&self) -> Option<(u32, u32)> {
        let mut g = self.0.lock().unwrap();
        g.running = g.pending.pop_front();
        g.running
    }

    /// Pop the next item for `vol`, leaving other volumes queued.
    pub fn next_for(&self, vol: u32) -> Option<(u32, u32)> {
        let mut g = self.0.lock().unwrap();
        match g.pending.iter().position(|(v, _)| *v == vol) {
            Some(pos) => {
                let it = g.pending.remove(pos);
                g.running = it;
                it
            }
            None => {
                g.running = None;
                None
            }
        }
    }

    pub fn push_back(&self, vol: u32, ch: u32) -> bool {
        let mut g = self.0.lock().unwrap();
        let it = (vol, ch);
        if g.running == Some(it) || g.pending.contains(&it) {
            return false;
        }
        g.pending.push_back(it);
        true
    }

    /// Move a pending item by identity, never by UI position.
    pub fn move_item_up(&self, vol: u32, ch: u32) {
        let mut g = self.0.lock().unwrap();
        if let Some(pos) = g.pending.iter().position(|&it| it == (vol, ch))
            && pos > 0
        {
            g.pending.swap(pos, pos - 1);
        }
    }

    pub fn move_item_down(&self, vol: u32, ch: u32) {
        let mut g = self.0.lock().unwrap();
        if let Some(pos) = g.pending.iter().position(|&it| it == (vol, ch))
            && pos + 1 < g.pending.len()
        {
            g.pending.swap(pos, pos + 1);
        }
    }

    pub fn sort_by_number(&self) {
        let mut g = self.0.lock().unwrap();
        g.pending.make_contiguous().sort_unstable();
    }

    pub fn remove_item(&self, vol: u32, ch: u32) -> bool {
        let mut g = self.0.lock().unwrap();
        if let Some(pos) = g.pending.iter().position(|&it| it == (vol, ch)) {
            g.pending.remove(pos);
            true
        } else {
            false
        }
    }

    pub fn snapshot(&self) -> QueueSnapshot {
        let g = self.0.lock().unwrap();
        (g.running, g.pending.iter().copied().collect())
    }
}

pub type QueueSnapshot = (Option<(u32, u32)>, Vec<(u32, u32)>);

/// Why the chapter-level watchdog tripped.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum LoopReason {
    /// The chapter made no pipeline progress for `loop_stall_secs`.
    Stall,
}

impl LoopReason {
    fn describe(self) -> &'static str {
        match self {
            LoopReason::Stall => "no progress for too long",
        }
    }
}

// Repetition-detector tuning. A degenerate loop repeats a short unit many times;
// these thresholds are high enough that ordinary prose (even with a refrain) does
// not trip, while a model spinning on the same phrase does. Literary source
// repetition (e.g. ごめん×17) is measured up front and allowed in the stream.
// Single-char units are excluded from the phrase scanner (Thai shouts elongate
// one glyph), so a separate mono-run cap catches ดดดด… / aaaa… spam.
const REP_WINDOW: usize = 400; // chars of streamed tail examined
const REP_MIN_UNIT: usize = 4; // shortest repeating unit considered in the stream
const REP_SOURCE_MIN_UNIT: usize = 2; // JP literary beats are often 2–3 chars
const REP_MIN_REPEATS: usize = 8; // consecutive copies of the unit to call it a loop
const REP_MIN_TOTAL: usize = 48; // don't judge until this much text has streamed
const REP_MIN_LINE_LEN: usize = 3; // ignore repeated blank/tiny lines
const REP_CHECK_EVERY: usize = 48; // re-run the (bounded) scan every N new chars
const REP_SOURCE_SLACK: usize = 3; // allow a few extra target-language copies
const REP_SOURCE_MAX_UNIT: usize = 40; // cap source unit scan
const REP_MONO_MAX: usize = 96; // same base char beyond this is spam (shouts stay ≤80)
const STALL_EXTERNAL_WAIT_GRACE: u32 = 2; // active model calls get one extra window

/// Longest consecutive signaled-unit run anywhere in `text`. Used as the per-chunk
/// budget so faithful echoes of SOURCE_JP repetition are not treated as loops.
fn source_repetition_budget(text: &str) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    if n < REP_SOURCE_MIN_UNIT * 2 {
        return line_repetition_run(text);
    }
    let max_unit = (n / 2).min(REP_SOURCE_MAX_UNIT);
    let mut best = 0usize;
    let mut p = REP_SOURCE_MIN_UNIT;
    while p <= max_unit {
        let mut i = 0;
        while i + p * 2 <= n {
            let unit = &chars[i..i + p];
            if !repeating_unit_has_signal(unit) {
                i += 1;
                continue;
            }
            let mut run = 1;
            while i + (run + 1) * p <= n && &chars[i + run * p..i + (run + 1) * p] == unit {
                run += 1;
            }
            best = best.max(run);
            i += if run > 1 { run * p } else { 1 };
        }
        p += 1;
    }
    best.max(line_repetition_run(text))
}

fn line_repetition_run(text: &str) -> usize {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.is_empty() {
        return 0;
    }
    let mut best = 1usize;
    let mut run = 1usize;
    for pair in lines.windows(2) {
        if pair[0].chars().count() >= REP_MIN_LINE_LEN && pair[0] == pair[1] {
            run += 1;
            best = best.max(run);
        } else {
            run = 1;
        }
    }
    best
}

/// How many consecutive copies of a short unit (or identical line) sit at the
/// streamed tail. Pure + bounded (last [`REP_WINDOW`] chars).
fn stream_tail_repetition_run(text: &str) -> usize {
    let trimmed = text.trim_end();
    if trimmed.chars().count() < REP_MIN_TOTAL {
        return 0;
    }

    let window: Vec<char> = {
        let mut rev: Vec<char> = trimmed.chars().rev().take(REP_WINDOW).collect();
        rev.reverse();
        rev
    };
    let n = window.len();
    let max_unit = n / 2;
    let mut best = 0usize;
    let mut p = REP_MIN_UNIT;
    while p <= max_unit {
        let unit = &window[n - p..];
        if repeating_unit_has_signal(unit) {
            let mut run = 1;
            while run * p + p <= n && &window[n - (run + 1) * p..n - run * p] == unit {
                run += 1;
            }
            best = best.max(run);
        }
        p += 1;
    }

    let lines: Vec<&str> = trimmed
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.len() >= 2 {
        let last = lines[lines.len() - 1];
        if last.chars().count() >= REP_MIN_LINE_LEN {
            let mut run = 1usize;
            for line in lines.iter().rev().skip(1) {
                if *line == last {
                    run += 1;
                } else {
                    break;
                }
            }
            best = best.max(run);
        }
    }
    best
}

/// Trailing run of one base character (combining marks ignored). Catches mono
/// spam the phrase scanner skips because single-glyph units have no "signal".
fn trailing_mono_run(text: &str) -> usize {
    let chars: Vec<char> = text.trim_end().chars().collect();
    let mut i = chars.len();
    while i > 0 && is_combining_mark(chars[i - 1]) {
        i -= 1;
    }
    if i == 0 {
        return 0;
    }
    let base = chars[i - 1];
    if base.is_whitespace() {
        return 0;
    }
    let mut run = 0usize;
    while i > 0 {
        let ch = chars[i - 1];
        if is_combining_mark(ch) {
            i -= 1;
            continue;
        }
        if ch != base {
            break;
        }
        run += 1;
        i -= 1;
    }
    run
}

/// True when the streamed tail looks like a model loop — not a faithful echo of
/// intentional SOURCE_JP repetition (budgeted via [`source_repetition_budget`]).
fn looks_like_degenerate_repetition(text: &str, source_budget: usize) -> bool {
    if trailing_mono_run(text) > REP_MONO_MAX {
        return true;
    }
    let run = stream_tail_repetition_run(text);
    run >= REP_MIN_REPEATS && run > source_budget.saturating_add(REP_SOURCE_SLACK)
}

fn repeating_unit_has_signal(unit: &[char]) -> bool {
    let mut distinct = Vec::new();
    for &ch in unit {
        if ch.is_whitespace() || is_combining_mark(ch) {
            continue;
        }
        if !distinct.contains(&ch) {
            distinct.push(ch);
            if distinct.len() >= 2 {
                return true;
            }
        }
    }
    false
}

fn is_combining_mark(ch: char) -> bool {
    matches!(
        ch as u32,
        0x0300..=0x036F
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            | 0x20D0..=0x20FF
            | 0xFE20..=0xFE2F
            | 0x0E31
            | 0x0E34..=0x0E3A
            | 0x0E47..=0x0E4E
    )
}

/// Detects quiet pipeline stalls and repeated Translator streams. Active model-call
/// stalls and repeated streamed output are handled inside the active chunk first;
/// chapter-level recovery is reserved for stalls outside a tracked chunk attempt.
struct Watchdog {
    /// Master switch (`loop_stall_secs > 0`). When off, neither arm trips.
    enabled: bool,
    /// Stall window; `None` disables only the time arm (repetition still runs).
    stall: Option<Duration>,
    /// Last time the pipeline reported progress (a step or a streamed delta).
    last_progress: Mutex<Instant>,
    /// Active external model calls. These can be legitimately quiet for a while.
    external_waits: AtomicU32,
    /// Rolling tail of the current chunk's streamed Thai (bounded).
    repeat_buf: Mutex<String>,
    /// Chars accumulated since the last repetition scan (throttle).
    since_check: Mutex<usize>,
    /// Set once the repetition detector fires; cleared per chunk/chapter.
    repetition: AtomicBool,
    /// Max consecutive SOURCE_JP unit run for this chunk (literary-repeat budget).
    source_budget: AtomicUsize,
}

impl Watchdog {
    fn new(cfg: &AppConfig) -> Self {
        let enabled = cfg.loop_stall_secs > 0;
        let stall = enabled.then(|| Duration::from_secs(cfg.loop_stall_secs));
        Self {
            enabled,
            stall,
            last_progress: Mutex::new(Instant::now()),
            external_waits: AtomicU32::new(0),
            repeat_buf: Mutex::new(String::new()),
            since_check: Mutex::new(0),
            repetition: AtomicBool::new(false),
            source_budget: AtomicUsize::new(0),
        }
    }

    /// Construct with an explicit stall window, watchdog enabled (tests use a
    /// sub-second value so the stall arm trips without a real multi-second wait).
    #[cfg(test)]
    fn with_stall(stall: Option<Duration>) -> Self {
        Self {
            enabled: true,
            stall,
            last_progress: Mutex::new(Instant::now()),
            external_waits: AtomicU32::new(0),
            repeat_buf: Mutex::new(String::new()),
            since_check: Mutex::new(0),
            repetition: AtomicBool::new(false),
            source_budget: AtomicUsize::new(0),
        }
    }

    /// Record pipeline progress (resets the stall timer).
    fn ping(&self) {
        *self.last_progress.lock().unwrap() = Instant::now();
    }

    fn external_wait(&self) -> WatchdogExternalWait<'_> {
        self.external_waits.fetch_add(1, Ordering::Relaxed);
        self.ping();
        WatchdogExternalWait { wd: self }
    }

    /// Feed a streamed Translator delta: counts as progress and feeds the
    /// repetition detector (a loop streams plenty, so it must not look like a stall).
    fn feed_stream(&self, delta: &str) {
        self.ping();
        if !self.enabled || self.repetition.load(Ordering::Relaxed) {
            return;
        }
        let mut buf = self.repeat_buf.lock().unwrap();
        buf.push_str(delta);
        // Keep only the tail we examine, on a char boundary.
        let cap = REP_WINDOW * 2;
        if buf.chars().count() > cap {
            let keep: String = buf
                .chars()
                .rev()
                .take(cap)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            *buf = keep;
        }
        let mut since = self.since_check.lock().unwrap();
        *since += delta.chars().count();
        if *since >= REP_CHECK_EVERY {
            *since = 0;
            let budget = self.source_budget.load(Ordering::Relaxed);
            if looks_like_degenerate_repetition(&buf, budget) {
                self.repetition.store(true, Ordering::Relaxed);
            }
        }
    }

    /// Reset the per-chunk repetition state (new chunk, same chapter).
    fn reset_chunk(&self) {
        self.repeat_buf.lock().unwrap().clear();
        *self.since_check.lock().unwrap() = 0;
        self.repetition.store(false, Ordering::Relaxed);
        self.source_budget.store(0, Ordering::Relaxed);
        self.ping();
    }

    /// Begin a translator attempt: clear stream state and budget literary repeats
    /// already present in SOURCE_JP so faithful echoes do not trip the loop arm.
    fn begin_chunk(&self, source_jp: &str) {
        self.reset_chunk();
        self.source_budget
            .store(source_repetition_budget(source_jp), Ordering::Relaxed);
    }

    /// Reset everything for a fresh chapter attempt.
    fn reset_chapter(&self) {
        self.reset_chunk();
    }

    fn repetition_triggered(&self) -> bool {
        self.repetition.load(Ordering::Relaxed)
    }

    /// Resolve as soon as the active chunk's stream looks like a repetition loop.
    async fn watch_repetition(&self, ctl: &RunControl) {
        if !self.enabled {
            std::future::pending::<()>().await;
        }
        loop {
            tokio::time::sleep(Duration::from_millis(50)).await;
            if ctl.is_paused() || ctl.is_stopped() {
                continue;
            }
            if self.repetition_triggered() {
                return;
            }
        }
    }

    async fn watch_active_call_stall(&self, ctl: &RunControl) -> LoopReason {
        self.watch_stall(ctl, true).await
    }

    /// Resolve as soon as the chapter stalls outside an active model call. Polls a
    /// few times a second; treats a paused/stopped run as progress so it does not
    /// falsely read as a stall.
    async fn watch(&self, ctl: &RunControl) -> LoopReason {
        self.watch_stall(ctl, false).await
    }

    async fn watch_stall(&self, ctl: &RunControl, include_external_waits: bool) -> LoopReason {
        if !self.enabled {
            std::future::pending::<()>().await;
        }
        let poll = self
            .stall
            .map(|s| (s / 4).clamp(Duration::from_millis(100), Duration::from_millis(500)))
            .unwrap_or(Duration::from_millis(250));
        loop {
            tokio::time::sleep(poll).await;
            if ctl.is_paused() || ctl.is_stopped() {
                self.ping();
                continue;
            }
            if let Some(stall) = self.stall {
                let idle = self.last_progress.lock().unwrap().elapsed();
                let external_waiting = self.external_waits.load(Ordering::Relaxed) > 0;
                let deadline = if external_waiting && include_external_waits {
                    stall.saturating_mul(STALL_EXTERNAL_WAIT_GRACE)
                } else if external_waiting {
                    continue;
                } else {
                    stall
                };
                if idle >= deadline {
                    return LoopReason::Stall;
                }
            }
        }
    }
}

struct WatchdogExternalWait<'a> {
    wd: &'a Watchdog,
}

impl Drop for WatchdogExternalWait<'_> {
    fn drop(&mut self) {
        self.wd.external_waits.fetch_sub(1, Ordering::Relaxed);
        self.wd.ping();
    }
}

/// One volume's slice of an auto project-translate run: the volume number, its
/// optional label (for the `VolumeStarted` UI event), and the chapter queue.
#[derive(Clone, Debug)]
pub struct VolumePlan {
    pub vol: u32,
    pub label: Option<String>,
    pub chapters: Vec<u32>,
}

/// Running per-run chapter tallies, summed across every volume of a project run.
#[derive(Default)]
struct Totals {
    done: u32,
    failed: u32,
    need_review: u32,
}

/// How a volume's chapter loop ended.
enum Halt {
    /// All chapters processed; the run may continue to the next volume.
    Completed,
    /// The user stopped the run, or a chapter looped past its re-translate limit.
    /// Either way the whole run halts.
    Stopped,
}

/// How a chapter finished: ran to completion, completed with ≥1 chunk committed
/// unreviewed (flagged for a human), the user stopped the run, or it looped past
/// its re-translate limit (which aborts the whole run).
enum Outcome {
    Completed,
    NeedsReview,
    Stopped,
    Aborted { reason: String },
}

/// How a single chunk resolved: committed after approval, committed unreviewed
/// after exhausting its review attempts (the resilient path), or aborted without
/// writing when rate limits exhausted their retry budget.
enum ChunkOutcome {
    Committed,
    NeedsReview,
    Aborted { reason: String },
}

enum TranslatorAttemptRun {
    Finished(Box<Result<(TranslatorOut, Usage, bool), TranslatorStreamError>>),
    Repeated(Option<Box<(TranslatorOut, Usage, bool)>>),
    Stalled(LoopReason),
}

enum BufferedTranslatorEvent {
    Stream(String),
    Thought {
        field: ThoughtProcessField,
        delta: String,
    },
}

#[derive(Clone)]
enum TranslatorEventSink {
    Live {
        tx: EventTx,
        chapter: u32,
        chunk: usize,
        attempt: u32,
    },
    Buffered(Arc<Mutex<Vec<BufferedTranslatorEvent>>>),
}

impl TranslatorEventSink {
    fn stream(&self, delta: &str) {
        match self {
            Self::Live {
                tx, chapter, chunk, ..
            } => tx.send(AppEvent::StreamDelta {
                chapter: *chapter,
                chunk: *chunk,
                role: AgentRole::Translator,
                delta: delta.to_string(),
            }),
            Self::Buffered(events) => events
                .lock()
                .unwrap()
                .push(BufferedTranslatorEvent::Stream(delta.to_string())),
        }
    }

    fn thought(&self, field: ThoughtProcessField, delta: &str) {
        match self {
            Self::Live {
                tx,
                chapter,
                chunk,
                attempt,
            } => tx.send(AppEvent::ThoughtProcessDelta {
                chapter: *chapter,
                chunk: *chunk,
                attempt: *attempt,
                field,
                delta: delta.to_string(),
            }),
            Self::Buffered(events) => {
                events
                    .lock()
                    .unwrap()
                    .push(BufferedTranslatorEvent::Thought {
                        field,
                        delta: delta.to_string(),
                    })
            }
        }
    }
}

struct LookaheadCompletion {
    run: TranslatorAttemptRun,
    events: Vec<BufferedTranslatorEvent>,
}

struct PreparedLookahead {
    input: TranslatorInput,
    chapter: u32,
    chunk: usize,
    owner: LookaheadOwner,
}

impl Drop for PreparedLookahead {
    fn drop(&mut self) {
        self.owner.abort();
    }
}

struct OwnedLookaheadTask {
    handle: tokio::task::JoinHandle<LookaheadCompletion>,
    model: AgentModel,
    chapter: u32,
    chunk: usize,
}

#[derive(Clone, Default)]
struct LookaheadOwner(Arc<Mutex<Option<OwnedLookaheadTask>>>);

impl LookaheadOwner {
    fn install(&self, task: OwnedLookaheadTask) {
        let replaced = self.0.lock().unwrap().replace(task);
        debug_assert!(replaced.is_none(), "only one lookahead task may be owned");
        if let Some(previous) = replaced {
            previous.handle.abort();
        }
    }

    fn take(&self) -> Option<OwnedLookaheadTask> {
        self.0.lock().unwrap().take()
    }

    fn abort(&self) {
        if let Some(task) = self.0.lock().unwrap().as_ref() {
            task.handle.abort();
        }
    }
}

async fn await_owned_lookahead(
    owner: &LookaheadOwner,
) -> Option<Result<LookaheadCompletion, tokio::task::JoinError>> {
    std::future::poll_fn(|cx| {
        let mut slot = owner.0.lock().unwrap();
        let Some(task) = slot.as_mut() else {
            return std::task::Poll::Ready(None);
        };
        match std::future::Future::poll(std::pin::Pin::new(&mut task.handle), cx) {
            std::task::Poll::Ready(result) => std::task::Poll::Ready(Some(result)),
            std::task::Poll::Pending => std::task::Poll::Pending,
        }
    })
    .await
}

const LOOKAHEAD_PRESSURE_FAILURE_LIMIT: u8 = 2;

struct LookaheadState {
    enabled: bool,
    pressure_failures: u8,
}

impl LookaheadState {
    fn new(cfg: &AppConfig) -> Self {
        Self {
            enabled: cfg.parallel_lookahead,
            pressure_failures: 0,
        }
    }

    fn note_provider_pressure(&mut self, tx: &EventTx) {
        self.pressure_failures = self.pressure_failures.saturating_add(1);
        if self.pressure_failures >= LOOKAHEAD_PRESSURE_FAILURE_LIMIT && self.enabled {
            self.enabled = false;
            tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: "parallel lookahead disabled for this run after repeated provider pressure"
                    .to_string(),
            });
        }
    }
}

enum ReviewerAttemptRun {
    Finished(crate::llm::client::Result<(ReviewerOut, Usage)>),
    Stalled(LoopReason),
}

/// Everything one pipeline run needs: the per-provider clients, the project
/// workspace, the model set, the runtime config, the UI event channel, and the
/// shared pause/stop control. Each agent routes to the client for its configured
/// provider via [`ClientSet::for_agent`].
#[derive(Clone)]
pub struct PipelineCtx {
    pub clients: ClientSet,
    pub ws: Workspace,
    pub models: ModelSet,
    pub cfg: AppConfig,
    pub target_language: TargetLanguage,
    /// Detected language of the raw chapters (PROJECT.md, Auto when unknown).
    pub source_language: SourceLanguage,
    pub tx: EventTx,
    pub ctl: RunControl,
    /// The live chapter queue this run drains. Shared with the UI so chapters can be
    /// enqueued / reordered while the run is in flight (see [`ChapterQueue`]).
    pub queue: ChapterQueue,
}

impl PipelineCtx {
    /// The System One handle for this run: the decisions backend paired with the
    /// settings governing it, or `None` when no judgement is available.
    fn system_one(&self) -> Option<crate::llm::decisions::SystemOneHandle> {
        crate::llm::decisions::SystemOneHandle::new(self.clients.decisions(), &self.cfg.system_one)
    }

    /// Resolve the live client for an agent's configured provider, or an error
    /// naming the missing provider (the run preflight normally catches this).
    fn client_for(&self, agent: &AgentModel) -> anyhow::Result<Arc<dyn LlmClient>> {
        self.clients.for_agent(agent).ok_or_else(|| {
            anyhow::anyhow!(
                "no API key configured for {} (model {})",
                agent.provider.label(),
                agent.model
            )
        })
    }

    /// Derive the 1-based volume number from the workspace's `Vol_NN` directory
    /// name so the Orchestrator tool executor can rebuild a fresh `Workspace`.
    fn vol_number(&self) -> u32 {
        self.ws
            .vol_dir
            .file_name()
            .and_then(|s| s.to_str())
            .and_then(|name| name.strip_prefix("Vol_"))
            .and_then(|digits| digits.trim_start_matches('0').parse::<u32>().ok())
            .unwrap_or(1)
    }

    /// A clone of this context re-pointed at volume `vol` (same project root,
    /// shared client / config / event channel / run control). Used by the auto
    /// project-translate run to step through volumes with one set of controls.
    fn with_volume(&self, vol: u32) -> PipelineCtx {
        PipelineCtx {
            clients: self.clients.clone(),
            ws: Workspace::new(self.ws.root.clone(), vol),
            models: self.models.clone(),
            cfg: self.cfg.clone(),
            target_language: self.target_language,
            source_language: self.source_language,
            tx: self.tx.clone(),
            ctl: self.ctl.clone(),
            queue: self.queue.clone(),
        }
    }
}

/// Current volume bible text for system prompts (`""` when no bible exists
/// yet). Static for the whole volume, so every call in it shares the same
/// KV-cache-stable prefix.
fn bible_for(ctx: &PipelineCtx) -> String {
    volume_bible::volume_bible_text(&ctx.ws, ctx.vol_number())
}

/// TEIL 1 hook: build `Vol_NN/volume_bible.md` once per volume before its
/// chapters run (LLM-written, orchestrator-driven). Best-effort — on any
/// failure translation proceeds with an empty bible and behaves exactly as
/// before; volumes with <2 chapters or a pre-existing bible are no-ops
/// inside `ensure_volume_bible`.
async fn ensure_bible_before_volume(ctx: &PipelineCtx) {
    let vol = ctx.vol_number();
    let client = match ctx.client_for(&ctx.models.orchestrator) {
        Ok(client) => client,
        Err(e) => {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!("volume {vol}: bible check skipped: {e}"),
            });
            return;
        }
    };
    match volume_bible::ensure_volume_bible(&ctx.ws, vol, &ctx.models, client.as_ref()).await {
        Ok(true) => ctx.tx.send(AppEvent::Log {
            level: LogLevel::Info,
            msg: format!("volume {vol}: volume bible created"),
        }),
        Ok(false) => {}
        Err(e) => ctx.tx.send(AppEvent::Log {
            level: LogLevel::Warn,
            msg: format!("volume {vol}: bible build failed, continuing without: {e:#}"),
        }),
    }
}

/// Run the pipeline across `chapters` of one volume (in the given order),
/// emitting the full `AppEvent` sequence. A per-chapter failure is reported as
/// `ChapterFailed` but does NOT abort the run; `PipelineFinished` always fires at
/// the end.
pub async fn run_pipeline(ctx: PipelineCtx, chapters: Vec<u32>) -> anyhow::Result<()> {
    let wd = Watchdog::new(&ctx.cfg);
    let mut acc = Acc::default();
    let mut totals = Totals::default();
    let mut lookahead = LookaheadState::new(&ctx.cfg);
    let vol = ctx.vol_number();
    ctx.queue
        .seed(chapters.into_iter().map(|c| (vol, c)).collect());
    ensure_bible_before_volume(&ctx).await;
    maybe_run_prepass(&ctx, &mut acc).await;
    let halt = run_volume_chapters(&ctx, None, &wd, &mut acc, &mut totals, &mut lookahead).await;
    ctx.tx.send(AppEvent::PipelineFinished {
        chapters_done: totals.done,
        chapters_failed: totals.failed,
        chapters_need_review: totals.need_review,
        stopped: matches!(halt, Halt::Stopped),
        run: acc.run,
    });
    Ok(())
}

/// Run the auto project-translate: every volume's queued chapters in `plan` order,
/// under one shared run control / watchdog / cost accumulator, emitting a single
/// `PipelineFinished` at the very end. A `VolumeStarted` precedes each volume so
/// the UI re-points its running volume (chapter numbers repeat across volumes).
/// Stop and a loop-abort halt the whole project, not just the current volume.
pub async fn run_project_pipeline(ctx: PipelineCtx, plan: Vec<VolumePlan>) -> anyhow::Result<()> {
    let wd = Watchdog::new(&ctx.cfg);
    let mut acc = Acc::default();
    let mut totals = Totals::default();
    let mut stopped = false;
    let mut lookahead = LookaheadState::new(&ctx.cfg);

    for vp in &plan {
        if ctx.ctl.is_stopped() {
            stopped = true;
            break;
        }
        let vctx = ctx.with_volume(vp.vol);
        vctx.queue
            .seed(vp.chapters.iter().map(|&c| (vp.vol, c)).collect());
        vctx.tx.send(AppEvent::VolumeStarted {
            vol: vp.vol,
            label: vp.label.clone(),
        });
        vctx.tx.send(AppEvent::Log {
            level: LogLevel::Info,
            msg: format!(
                "translating Vol.{:02} · {} chapter(s)",
                vp.vol,
                vp.chapters.len()
            ),
        });
        ensure_bible_before_volume(&vctx).await;
        maybe_run_prepass(&vctx, &mut acc).await;
        let halt = run_volume_chapters(
            &vctx,
            Some(vp.vol),
            &wd,
            &mut acc,
            &mut totals,
            &mut lookahead,
        )
        .await;
        if matches!(halt, Halt::Stopped) {
            stopped = true;
            break;
        }
    }

    // Catch live-added chapters in volumes the plan already passed or never listed.
    while !stopped && !ctx.ctl.is_stopped() {
        let (_, pending) = ctx.queue.snapshot();
        let Some(&(vol, _)) = pending.first() else {
            break;
        };
        let vctx = ctx.with_volume(vol);
        vctx.tx.send(AppEvent::VolumeStarted { vol, label: None });
        ensure_bible_before_volume(&vctx).await;
        maybe_run_prepass(&vctx, &mut acc).await;
        let halt =
            run_volume_chapters(&vctx, Some(vol), &wd, &mut acc, &mut totals, &mut lookahead).await;
        if matches!(halt, Halt::Stopped) {
            stopped = true;
            break;
        }
    }

    ctx.tx.send(AppEvent::PipelineFinished {
        chapters_done: totals.done,
        chapters_failed: totals.failed,
        chapters_need_review: totals.need_review,
        stopped,
        run: acc.run,
    });
    Ok(())
}

/// Run the per-volume pre-extraction pass once, seeding CHARACTERS.md / GLOSSARY.md
/// and a few style exemplars before chunk 1 so early chapters get the same context
/// depth as late ones. Idempotent via `VolumeData.prepass_done`; best-effort (a
/// failure logs and the run proceeds). Its spend folds into the run total only — it
/// is not a chapter's cost.
async fn maybe_run_prepass(ctx: &PipelineCtx, acc: &mut Acc) {
    if !ctx.cfg.prepass_extract || ctx.ctl.is_stopped() {
        return;
    }
    if volume::load(&ctx.ws).prepass_done {
        return;
    }
    let vol = ctx.vol_number();
    ctx.tx.send(AppEvent::PrepassStarted { vol });
    ctx.tx.send(AppEvent::Log {
        level: LogLevel::Info,
        msg: "pre-scan: extracting characters & terms before translating".to_string(),
    });
    let prepass_client = match ctx.client_for(&ctx.models.translator) {
        Ok(c) => c,
        Err(e) => {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!("prepass skipped: {e}"),
            });
            return;
        }
    };
    let system_one = ctx.system_one();
    match prepass::run_prepass(
        prepass_client.as_ref(),
        &ctx.models.translator,
        &ctx.ws,
        ctx.target_language,
        system_one.as_ref(),
    )
    .await
    {
        Ok(Some(seeded)) => {
            acc.run.add(&stats_from_usage(&seeded.usage));
            note_served_tier(ctx, acc, &ctx.models.translator, &seeded.usage);
            ctx.tx.send(AppEvent::UsageUpdate {
                run: acc.run,
                chapter: acc.chapter,
            });
            let _ = volume::set_prepass_done(&ctx.ws, true);
            ctx.tx.send(AppEvent::PrepassFinished {
                vol,
                characters: seeded.characters,
                terms: seeded.terms,
                examples: seeded.examples,
            });
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Info,
                msg: format!(
                    "pre-scan: seeded {} character(s), {} term(s), {} style example(s)",
                    seeded.characters, seeded.terms, seeded.examples
                ),
            });
        }
        // No raw to sample (empty volume): leave prepass_done false, nothing to do.
        Ok(None) => {
            ctx.tx.send(AppEvent::PrepassFinished {
                vol,
                characters: 0,
                terms: 0,
                examples: 0,
            });
        }
        Err(e) => {
            ctx.tx.send(AppEvent::PrepassFailed {
                vol,
                reason: e.to_string(),
            });
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!("pre-scan skipped: {e}"),
            });
        }
    }
}

/// Drive one volume's chapter queue, folding tallies into `totals` and cost into
/// `acc`. Returns [`Halt::Stopped`] if the user stopped the run or a chapter
/// looped past its re-translate limit (both halt the whole run); otherwise
/// [`Halt::Completed`]. Does NOT emit `PipelineFinished` — the caller owns that so
/// a project run emits exactly one across all volumes.
async fn run_volume_chapters(
    ctx: &PipelineCtx,
    vol_scope: Option<u32>,
    wd: &Watchdog,
    acc: &mut Acc,
    totals: &mut Totals,
    lookahead: &mut LookaheadState,
) -> Halt {
    // Chapter-overlapping pre-sync: chapter N warms N+1 while it drains; the
    // handle parks here and folds into the run total when N+1 starts.
    let mut next_presync: Option<tokio::task::JoinHandle<PresyncOutcome>> = None;
    loop {
        if ctx.ctl.is_stopped() {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: "run stopped before chapter".to_string(),
            });
            if let Some(handle) = next_presync.take() {
                handle.abort();
            }
            return Halt::Stopped;
        }
        let chapter = match vol_scope {
            Some(vol) => match ctx.queue.next_for(vol) {
                Some((_, c)) => c,
                None => {
                    // Nobody left to warm: fold a finished warm-up if the
                    // queue moved under us, else drop a still-running one.
                    if let Some(handle) = next_presync.take() {
                        if handle.is_finished() {
                            if let Ok(outcome) = handle.await {
                                fold_presync_outcome(ctx, acc, outcome);
                            }
                        } else {
                            handle.abort();
                        }
                    }
                    return Halt::Completed;
                }
            },
            None => match ctx.queue.next() {
                Some((_, c)) => c,
                None => {
                    if let Some(handle) = next_presync.take() {
                        if handle.is_finished() {
                            if let Ok(outcome) = handle.await {
                                fold_presync_outcome(ctx, acc, outcome);
                            }
                        } else {
                            handle.abort();
                        }
                    }
                    return Halt::Completed;
                }
            },
        };
        // The previous chapter warmed this one in the background while it
        // drained — fold that spend now, before this chapter spends anything.
        // Block only when the warm-up is still in flight (slower than a whole
        // chapter drain); a queue move under us still folds, it just notes it.
        if let Some(handle) = next_presync.take() {
            match handle.await {
                Ok(outcome) => {
                    if outcome.chapter != chapter {
                        ctx.tx.send(AppEvent::Log {
                            level: LogLevel::Warn,
                            msg: format!(
                                "chapter {chapter}: background pre-sync warmed chapter {}, folding its spend here",
                                outcome.chapter
                            ),
                        });
                    }
                    fold_presync_outcome(ctx, acc, outcome);
                }
                Err(e) => {
                    ctx.tx.send(AppEvent::Log {
                        level: LogLevel::Warn,
                        msg: format!(
                            "chapter {chapter}: background pre-sync lost ({e}); foreground pre-sync covers it"
                        ),
                    });
                }
            }
        }
        ctx.tx.send(AppEvent::ChapterStarted { chapter });
        ctx.tx.send(AppEvent::ChapterStateChanged {
            chapter,
            state: ChapterStatus::Chunking,
        });

        let outcome = process_chapter_watched(ctx, chapter, acc, wd, lookahead, &mut next_presync).await;

        // Persist this chapter's spend to VOLUME.md (cumulative lifetime accounting)
        // however it ended, then reset the per-chapter sub-total for the next one.
        // A loop-retranslate's wasted spend stays folded in: it was really spent.
        if !acc.chapter.is_zero() {
            if let Err(e) = volume::add_chapter_usage(&ctx.ws, chapter, &acc.chapter) {
                ctx.tx.send(AppEvent::Log {
                    level: LogLevel::Warn,
                    msg: format!("could not persist usage for chapter {chapter}: {e}"),
                });
            }
            ctx.tx.send(AppEvent::ChapterUsage {
                chapter,
                delta: acc.chapter,
            });
        }
        acc.chapter = UsageStats::default();

        match outcome {
            Ok(Outcome::Completed) => {
                totals.done += 1;
                ctx.tx.send(AppEvent::ChapterStateChanged {
                    chapter,
                    state: ChapterStatus::Done,
                });
                ctx.tx.send(AppEvent::ChapterCompleted { chapter });
            }
            Ok(Outcome::NeedsReview) => {
                // The chapter is fully written, but ≥1 chunk was committed without
                // passing review. It "completed" (counts toward `done`) yet stays
                // flagged `NeedsReview` instead of `Done` so a human can fix it.
                totals.done += 1;
                totals.need_review += 1;
                ctx.tx.send(AppEvent::ChapterStateChanged {
                    chapter,
                    state: ChapterStatus::NeedsReview,
                });
                ctx.tx.send(AppEvent::Log {
                    level: LogLevel::Warn,
                    msg: format!("chapter {chapter} completed with chunk(s) needing manual review"),
                });
            }
            Ok(Outcome::Stopped) => {
                ctx.tx.send(AppEvent::Log {
                    level: LogLevel::Warn,
                    msg: format!("run stopped during chapter {chapter}"),
                });
                if let Some(handle) = next_presync.take() {
                    handle.abort();
                }
                return Halt::Stopped;
            }
            Ok(Outcome::Aborted { reason }) => {
                // A chapter looped past its re-translate limit. Mark it Failed and
                // halt the entire run (the user chose abort-on-loop semantics).
                totals.failed += 1;
                ctx.tx.send(AppEvent::ChapterStateChanged {
                    chapter,
                    state: ChapterStatus::Failed,
                });
                ctx.tx.send(AppEvent::ChapterFailed {
                    chapter,
                    reason: reason.clone(),
                });
                // Durable Vol backlog (best-effort): toasts and logs are
                // ephemeral, the failure reason must survive them.
                if let Err(e) = crate::workspace::backlog::append(&ctx.ws, chapter, &reason) {
                    ctx.tx.send(AppEvent::Log {
                        level: LogLevel::Warn,
                        msg: format!("backlog write failed: {e}"),
                    });
                }
                ctx.tx.send(AppEvent::Error {
                    context: format!("chapter {chapter}"),
                    msg: reason,
                });
                // Stop so a project run does not advance to the next volume.
                ctx.ctl.stop();
                if let Some(handle) = next_presync.take() {
                    handle.abort();
                }
                return Halt::Stopped;
            }
            Err(e) => {
                totals.failed += 1;
                let reason = e.to_string();
                ctx.tx.send(AppEvent::ChapterStateChanged {
                    chapter,
                    state: ChapterStatus::Failed,
                });
                ctx.tx.send(AppEvent::ChapterFailed {
                    chapter,
                    reason: reason.clone(),
                });
                // Durable Vol backlog (best-effort): toasts and logs are
                // ephemeral, the failure reason must survive them.
                if let Err(e) = crate::workspace::backlog::append(&ctx.ws, chapter, &reason) {
                    ctx.tx.send(AppEvent::Log {
                        level: LogLevel::Warn,
                        msg: format!("backlog write failed: {e}"),
                    });
                }
                ctx.tx.send(AppEvent::Error {
                    context: format!("chapter {chapter}"),
                    msg: reason,
                });
            }
        }
    }
}

/// Process a chapter under the outer stall watchdog. Active model-call stalls are
/// retried inside the current chunk; if the chapter stalls outside that tracked
/// chunk work, the in-flight chapter is cancelled and re-translated whole — up to
/// `cfg.max_chapter_retranslates` times, after which the run halts.
async fn process_chapter_watched(
    ctx: &PipelineCtx,
    chapter: u32,
    acc: &mut Acc,
    wd: &Watchdog,
    lookahead: &mut LookaheadState,
    next_presync: &mut Option<tokio::task::JoinHandle<PresyncOutcome>>,
) -> anyhow::Result<Outcome> {
    let max_retranslates = ctx.cfg.max_chapter_retranslates;
    let mut retranslates = 0u32;
    loop {
        wd.reset_chapter();
        let owner = LookaheadOwner::default();
        let run = tokio::select! {
            biased;
            res = process_chapter(ctx, chapter, acc, wd, lookahead, &owner, next_presync) => ChapterRun::Finished(res),
            reason = wd.watch(&ctx.ctl) => ChapterRun::Looped(reason),
        };

        let cleanup_reason = match &run {
            ChapterRun::Finished(_) => "the chapter attempt ended",
            ChapterRun::Looped(_) => "the chapter watchdog reset the attempt",
        };
        abort_owned_lookahead(ctx, &owner, acc, lookahead, cleanup_reason).await;

        match run {
            ChapterRun::Finished(res) => return res,
            ChapterRun::Looped(reason) => {
                if retranslates >= max_retranslates {
                    let msg = format!(
                        "chapter {chapter} stalled ({}) after {retranslates} re-translation(s) — aborting run",
                        reason.describe()
                    );
                    ctx.tx.send(AppEvent::Log {
                        level: LogLevel::Error,
                        msg: msg.clone(),
                    });
                    return Ok(Outcome::Aborted { reason: msg });
                }
                retranslates += 1;
                ctx.tx.send(AppEvent::ChapterLooping {
                    chapter,
                    reason: reason.describe().to_string(),
                    attempt: retranslates,
                    max: max_retranslates,
                });
                ctx.tx.send(AppEvent::Log {
                    level: LogLevel::Warn,
                    msg: format!(
                        "chapter {chapter} {} — re-queueing unfinished chunks ({retranslates}/{max_retranslates})",
                        reason.describe()
                    ),
                });
                // Chunk-isolated stall recovery: keep already-committed chunks on
                // disk (process_chapter resumes via clean_committed) and only
                // re-queue the unfinished chunk indices instead of wiping the
                // whole chapter.
                ctx.tx.send(AppEvent::ChapterStateChanged {
                    chapter,
                    state: ChapterStatus::Chunking,
                });
            }
        }
    }
}

/// Result of one watchdog-guarded chapter attempt.
enum ChapterRun {
    /// `process_chapter` ran to its own conclusion (the watchdog never tripped).
    Finished(anyhow::Result<Outcome>),
    /// The watchdog tripped; the attempt was cancelled.
    Looped(LoopReason),
}

/// Process one chapter end to end. Image-only chapters short-circuit (the image
/// markdown is copied straight to `translated/`); prose chapters are chunked and
/// each chunk is translated + reviewed + committed.
/// 45 lines — no rewrite when nothing changed.
async fn maybe_refine_style(ctx: &PipelineCtx, acc: &mut Acc, chapter: u32) {
    if chapter == 0 || !chapter.is_multiple_of(6) {
        return;
    }
    if ctx.ctl.is_stopped() {
        return;
    }
    let body = data_block::read_body(&ctx.ws.style_md());
    if body.lines().count() >= 45 {
        return;
    }
    let recent = continuity::last_translated_sentences_from_text(
        &translation::read_translated_blocking(&ctx.ws, chapter),
        6,
    );
    if recent.is_empty() {
        return;
    }
    let client = match ctx.client_for(&ctx.models.orchestrator) {
        Ok(client) => client,
        Err(e) => {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!("chapter {chapter}: style refinement skipped ({e})"),
            });
            return;
        }
    };
    let user = format!(
        "Chapter {chapter} just finished. Propose up to 3 NEW style rules for STYLE.md \
         (target-language voice, recurring terms, tone) based on this tail of the chapter:\n\
         {}\n\
         Reply with one rule per line, each starting with `- `, or exactly `NO_CHANGE` \
         when nothing is worth persisting.",
        recent.join("\n")
    );
    let req = ChatRequest {
        model: ctx.models.orchestrator.model.clone(),
        messages: vec![
            Message::system("You curate a translation style guide. Be terse. Never invent plot."),
            Message::user(user),
        ],
        temperature: Some(0.2),
        max_tokens: Some(300),
        ..ChatRequest::default()
    };
    let res = client.chat(&req).await;
    match res {
        Ok(res) => {
            if let Some(usage) = &res.usage {
                acc.fold(usage);
            }
            let text = res
                .choices
                .first()
                .and_then(|c| c.message.content.clone())
                .unwrap_or_default();
            let mut added = 0;
            for line in text.lines().map(str::trim).filter(|l| l.starts_with("- ")) {
                if added >= 3 {
                    break;
                }
                let rule = line.trim_start_matches("- ").trim();
                if rule.is_empty() || body.contains(rule) {
                    continue;
                }
                if crate::workspace::style::append_note(&ctx.ws, rule).is_ok() {
                    added += 1;
                }
            }
            if added > 0 {
                ctx.tx.send(AppEvent::Log {
                    level: LogLevel::Info,
                    msg: format!("chapter {chapter}: style refinement added {added} rule(s)"),
                });
            }
        }
        Err(e) => {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!("chapter {chapter}: style refinement skipped ({e})"),
            });
        }
    }
}

async fn process_chapter(
    ctx: &PipelineCtx,
    chapter: u32,
    acc: &mut Acc,
    wd: &Watchdog,
    lookahead: &mut LookaheadState,
    owner: &LookaheadOwner,
    next_presync: &mut Option<tokio::task::JoinHandle<PresyncOutcome>>,
) -> anyhow::Result<Outcome> {
    let raw_path = ctx.ws.raw(chapter);
    let raw = tokio::fs::read_to_string(&raw_path)
        .await
        .map_err(|e| anyhow::anyhow!("read {}: {e}", raw_path.display()))?;
    if raw.trim().is_empty() {
        anyhow::bail!("chapter {chapter} has no raw source");
    }

    // Image-only chapters skip the agents entirely.
    if cleanse::is_image_only(&raw) {
        translation::write_image_only(&ctx.ws, chapter, &raw)?;
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Info,
            msg: format!("chapter {chapter}: image-only, copied straight to translated/"),
        });
        return Ok(Outcome::Completed);
    }

    let chunks = chunk_chapter(
        &raw,
        ctx.cfg.chunk_target_tokens,
        ctx.cfg.chunk_hard_cap_tokens,
    );
    if chunks.is_empty() {
        // No translatable prose after chunking — treat as image-only passthrough.
        translation::write_image_only(&ctx.ws, chapter, &raw)?;
        return Ok(Outcome::Completed);
    }

    let est_total: usize = chunks.iter().map(|c| c.est_tokens).sum();
    ctx.tx.send(AppEvent::ChapterChunked {
        chapter,
        total_chunks: chunks.len(),
        est_tokens_total: est_total,
    });

    let total = chunks.len();

    // Record the expected total up front so a stop/crash mid-chapter leaves a
    // file `scan::derive_status` can recognize as Partial instead of Done.
    if let Err(e) = translation::record_total_chunks(&ctx.ws, chapter, total as u32).await {
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Warn,
            msg: format!("chapter {chapter}: could not record chunk total: {e}"),
        });
    }

    // Resume support: translated files are append-only, chunk-marked logs. If a
    // previous run failed after committing chunk N, a re-run should start at the
    // next missing marker instead of re-spending tokens on chunks already on disk.
    let existing_translation = translation::read_translated(&ctx.ws, chapter).await;
    let mut committed = translation::committed_chunk_indices_in(&existing_translation);
    let needs_review = translation::review_needed_chunk_indices_in(&existing_translation);
    let mut clean_committed: BTreeSet<u32> =
        committed.difference(&needs_review).copied().collect();
    let skipped = chunks
        .iter()
        .filter(|chunk| clean_committed.contains(&(chunk.index as u32)))
        .count();
    if skipped > 0 {
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Info,
            msg: format!(
                "chapter {chapter}: resuming from translated file · skipping {skipped}/{total} committed chunk(s)"
            ),
        });
    }

    if !needs_review.is_empty() {
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Info,
            msg: format!(
                "chapter {chapter}: rechecking {} review-needed chunk(s)",
                needs_review.len()
            ),
        });
    }

    // Chapter pre-sync (parallel phase 1): seed the chapter's names/terms into
    // GLOSSARY/CHARACTERS before the chunk phase, so workers translate against
    // warm files. Skipped on full resume hits.
    if ctx.cfg.orchestrator_mode == crate::model::OrchestratorMode::ChapterPreSync
        && skipped < total
    {
        run_chapter_presync(ctx, acc, chapter, &raw).await;
    }

    // Parallel phases 2-4: the worker pool translates every pending chunk and
    // commits in index order. Afterwards the serial loop below only sees
    // already-committed chunks and skips them, so each chunk is translated
    // exactly once. `Always` keeps the legacy serial reviewer path.
    // OVERLAP: fire chapter N+1's pre-sync once, now that N's own seed is in
    // and the long pool drain starts — it runs on a cloned ctx beside N.
    if next_presync.is_none() {
        *next_presync = spawn_next_chapter_presync(ctx, chapter);
    }
    if ctx.cfg.review_mode != crate::model::ReviewMode::Always && !ctx.ctl.is_stopped() {
        let drained = process_chapter_parallel(
            ctx, chapter, &chunks, acc, wd, &existing_translation, &clean_committed, total,
        )
        .await?;
        if drained {
            let on_disk = translation::read_translated(&ctx.ws, chapter).await;
            committed = translation::committed_chunk_indices_in(&on_disk);
            clean_committed = committed.clone();
        }
    }
    // First-person narrator carried chunk-to-chunk within this chapter so a POV
    // section that spans a chunk boundary keeps the right "I". Reset per chapter.
    let mut pov_carry: Option<String> = None;
    // The previous chunk's source, in reading order, so a character referred to only
    // by pronoun in this chunk stays in the injected roster (see build_reference_ctx).
    let mut prev_chunk_text: Option<&str> = None;
    let mut prepared: Option<PreparedLookahead> = None;
    for (position, chunk) in chunks.iter().enumerate() {
        if clean_committed.contains(&(chunk.index as u32)) {
            if let Some(draft) = prepared.take() {
                discard_prepared_lookahead(
                    ctx,
                    draft,
                    acc,
                    lookahead,
                    "the target chunk was already committed",
                )
                .await;
            }
            prev_chunk_text = Some(chunk.text.as_str());
            continue;
        }

        // Honor pause/stop between chunks ("current chunk finishes, then halts").
        if (ctx.ctl.is_paused() || ctx.ctl.is_stopped())
            && let Some(draft) = prepared.take()
        {
            let reason = if ctx.ctl.is_stopped() {
                "the run stopped"
            } else {
                "the run paused"
            };
            discard_prepared_lookahead(ctx, draft, acc, lookahead, reason).await;
        }
        if !gate(ctx, chapter).await {
            // Leave the interrupted chapter showing its true resting state — a
            // stop mid-chapter must not linger as Translating/Paused (or read
            // back as Done on the next scan).
            let on_disk = translation::read_translated(&ctx.ws, chapter).await;
            let state = if translation::committed_chunk_indices_in(&on_disk).is_empty() {
                ChapterStatus::Pending
            } else {
                ChapterStatus::Partial
            };
            ctx.tx
                .send(AppEvent::ChapterStateChanged { chapter, state });
            return Ok(Outcome::Stopped);
        }
        ctx.tx.send(AppEvent::ChunkStarted {
            chapter,
            chunk: chunk.index,
            total,
            est_tokens: chunk.est_tokens,
        });
        // Fresh repetition state per chunk so one chunk's tail can't trip on the
        // next chunk's start.
        wd.reset_chunk();
        let next_chunk = chunks
            .get(position + 1)
            .filter(|next| !clean_committed.contains(&(next.index as u32)));
        let next_next_text = chunks.get(position + 2).map(|c| c.text.as_str());
        match process_chunk_with_lookahead(
            ctx,
            chapter,
            chunk,
            acc,
            wd,
            &mut pov_carry,
            prev_chunk_text,
            prepared.take(),
            next_chunk,
            next_next_text,
            lookahead,
            &mut prepared,
            owner,
        )
        .await?
        {
            ChunkOutcome::Committed | ChunkOutcome::NeedsReview => {}
            ChunkOutcome::Aborted { reason } => {
                let on_disk = translation::read_translated(&ctx.ws, chapter).await;
                let state = if translation::committed_chunk_indices_in(&on_disk).is_empty() {
                    ChapterStatus::Pending
                } else {
                    ChapterStatus::Partial
                };
                ctx.tx
                    .send(AppEvent::ChapterStateChanged { chapter, state });
                return Ok(Outcome::Aborted { reason });
            }
        }
        prev_chunk_text = Some(chunk.text.as_str());
    }

    if let Some(draft) = prepared.take() {
        discard_prepared_lookahead(ctx, draft, acc, lookahead, "the chapter scope ended").await;
    }

    // Whole-chapter coherence sweep: catch cross-chunk drift the per-chunk reviewer
    // can't see. Findings land as continuity notes (surfaced in the QA inbox), never
    // auto-applied. Best-effort — never fails the chapter.
    if ctx.cfg.coherence_check {
        run_coherence_sweep(ctx, chapter, &raw, acc, wd).await;
    }

    // Style refinement (parallel phase 5): every 6th chapter, at most 3 rules,
    // STYLE.md capped at 45 lines, never rewritten without a change.
    maybe_refine_style(ctx, acc, chapter).await;

    let any_needs_review = translation::read_translated(&ctx.ws, chapter)
        .await
        .contains(translation::REVIEW_NEEDED_MARKER);

    // All chunks are written either way; the run loop maps the outcome to the
    // chapter's final status (Done vs NeedsReview).
    ctx.tx.send(AppEvent::ChapterStateChanged {
        chapter,
        state: ChapterStatus::Appended,
    });
    if any_needs_review {
        Ok(Outcome::NeedsReview)
    } else {
        Ok(Outcome::Completed)
    }
}

/// Block while paused; return `false` if the run is (or becomes) stopped so the
/// caller aborts. Emits `PipelinePaused`/`PipelineResumed` and flips the active
/// chapter to `Paused` so the UI reflects the held state.
async fn gate(ctx: &PipelineCtx, chapter: u32) -> bool {
    if ctx.ctl.is_stopped() {
        return false;
    }
    if ctx.ctl.is_paused() {
        ctx.tx.send(AppEvent::PipelinePaused);
        ctx.tx.send(AppEvent::ChapterStateChanged {
            chapter,
            state: ChapterStatus::Paused,
        });
        while ctx.ctl.is_paused() {
            tokio::time::sleep(Duration::from_millis(120)).await;
        }
        if ctx.ctl.is_stopped() {
            return false;
        }
        ctx.tx.send(AppEvent::PipelineResumed);
    }
    true
}

const MAX_GLOSSARY_IN_CTX: usize = 80;
const MAX_CHARACTERS_IN_CTX: usize = 40;
const MAX_PROTECTED_TERMS_FOR_ORCH: usize = 40;
const ORCHESTRATOR_MAX_TOOL_ROUNDS: usize = 32;
/// Pre-sync budget: at most 2 tool rounds within 45 s, then a clean abort
/// (no chapter reset) so the per-chunk turns catch up. The pre-sync is a
/// best-effort seed, never worth stalling the chapter. Round 1 batches the
/// upsert_glossary/upsert_character calls; round 2 is the optional recap
/// update; then the loop hard-breaks.
const PRESYNC_MAX_TOOL_ROUNDS: usize = 2;
const PRESYNC_TIMEOUT_SECS: u64 = 45;

/// Per-chunk metadata budget: same 2-round shape as the pre-sync — round 1
/// batches upsert_glossary/upsert_character calls, round 2 optionally
/// advances the volume recap via update_volume_recap, then hard break.
const CHAPTER_METADATA_MAX_TOOL_ROUNDS: usize = 2;

/// Tool rounds the pre-sync may spend. Capped well below the orchestrator
/// budget — the seed turn only files glossary/characters.
fn presync_tool_rounds() -> usize {
    PRESYNC_MAX_TOOL_ROUNDS.min(ORCHESTRATOR_MAX_TOOL_ROUNDS)
}

/// Tool rounds the per-chunk metadata turn may spend: round 1 batches the
/// upserts, round 2 optionally advances the recap, then hard break.
fn metadata_tool_rounds() -> usize {
    CHAPTER_METADATA_MAX_TOOL_ROUNDS.min(ORCHESTRATOR_MAX_TOOL_ROUNDS)
}

fn glossary_terms_for_chunk(ws: &Workspace, chunk_text: &str, max: usize) -> Vec<GlossaryTerm> {
    let mut terms = glossary_matches(ws, chunk_text);
    terms.truncate(max);
    terms
}

/// Case-insensitive term test with English inflection tolerance: the chunk
/// matches when it contains the term or the term with an `s`/`es`/`ed`/`ing`
/// ending (plus the silent-`e` drop for `ing`/`ed`). `to_lowercase` is the
/// casefold available in Rust std. Japanese terms are unaffected — kana and
/// kanji have no case and never take these endings.
fn term_in_chunk(chunk_text_lower: &str, term: &str) -> bool {
    let needle = term.to_lowercase();
    let needle = needle.trim();
    if needle.is_empty() {
        return false;
    }
    if chunk_text_lower.contains(needle) {
        return true;
    }
    // ASCII-only fast path: inflection suffixes only exist on Latin terms.
    if !needle.is_ascii() || needle.len() < 3 {
        return false;
    }
    // Plain `s` keeps the silent `e` (`makes`); `ed`/`ing` drop it (`making`).
    for ending in ["s", "es"] {
        let mut cand = String::with_capacity(needle.len() + 2);
        cand.push_str(needle);
        cand.push_str(ending);
        if chunk_text_lower.contains(&cand) {
            return true;
        }
    }
    if let Some(stem) = needle.strip_suffix('e') {
        for ending in ["ed", "ing"] {
            let mut cand = String::with_capacity(needle.len() + 3);
            cand.push_str(stem);
            cand.push_str(ending);
            if chunk_text_lower.contains(&cand) {
                return true;
            }
        }
    }
    false
}

/// Every term the chunk literally uses, untruncated — the cheap, exact recall
/// pass. Trimming it to the cap is a separate decision.
fn glossary_matches(ws: &Workspace, chunk_text: &str) -> Vec<GlossaryTerm> {
    let mut terms = glossary::load(ws);
    // Keep only terms the chunk actually uses, so the injected glossary tracks
    // the chunk rather than the whole, ever-growing volume.
    let chunk_lower = chunk_text.to_lowercase();
    terms.retain(|t| term_in_chunk(&chunk_lower, t.jp_term.trim()));
    // Longest match wins: a longer phrase already covering a text span
    // suppresses its shorter substrings (`Miss Justice` beats `Justice`).
    entity_candidates::longest_match_filter(terms, |t| t.jp_term.trim(), &chunk_lower)
}

fn characters_for_chunk(
    ws: &Workspace,
    chunk_text: &str,
    prev_chunk_text: Option<&str>,
    max: usize,
) -> Vec<crate::model::Character> {
    let (mut named, _) = character_matches(ws, chunk_text, prev_chunk_text);
    named.truncate(max);
    named
}

/// Split the roster into those the text names and those it does not. The second
/// half is what a passage carrying someone by pronoun or title looks like to a
/// string test, and is what `reference_scope` is asked about.
fn character_matches(
    ws: &Workspace,
    chunk_text: &str,
    prev_chunk_text: Option<&str>,
) -> (Vec<crate::model::Character>, Vec<crate::model::Character>) {
    let mentions = |c: &crate::model::Character, text: &str| {
        let text_lower = text.to_lowercase();
        let hit = |form: &str| term_in_chunk(&text_lower, form.trim());
        hit(&c.jp_name)
            || c.aliases.iter().any(|a| hit(a))
            || c.also_called.iter().any(|a| hit(&a.jp))
    };
    characters::load(ws).into_iter().partition(|c| {
        mentions(c, chunk_text) || prev_chunk_text.is_some_and(|prev| mentions(c, prev))
    })
}

/// The reference bundle with the two gaps in the string test closed where a
/// judgement is available: characters the passage only implies are added, and an
/// overflowing term list is ordered by relevance before the cap cuts it.
///
/// This sits before the Translator call, so it is a round trip on the critical
/// path — hence the guards: nothing missing and nothing overflowing means no
/// call, and a `None` answer leaves the string test exactly in charge.
async fn build_scoped_reference_ctx(
    ws: &Workspace,
    chunk_text: &str,
    prev_chunk_text: Option<&str>,
    target_language: TargetLanguage,
    system_one: Option<&crate::llm::decisions::SystemOneHandle>,
    tx: Option<&EventTx>,
) -> (String, Usage) {
    let mut scope_usage = Usage::default();
    let mut terms = glossary_matches(ws, chunk_text);
    let (mut named, absent) = character_matches(ws, chunk_text, prev_chunk_text);

    let room_for_more = named.len() < MAX_CHARACTERS_IN_CTX;
    let overflowing = terms.len() > MAX_GLOSSARY_IN_CTX;
    if let Some(out) = reference_scope::scope(
        system_one,
        chunk_text,
        if room_for_more {
            absent.as_slice()
        } else {
            &[]
        },
        if overflowing { terms.as_slice() } else { &[] },
    )
    .await
    {
        scope_usage.add(&out.usage);
        if let Some(tx) = tx {
            tx.send(AppEvent::Log {
                level: LogLevel::Info,
                msg: out.summary.clone(),
            });
        }
        if overflowing && !out.term_order.is_empty() {
            terms = out
                .term_order
                .iter()
                .filter_map(|&j| terms.get(j).cloned())
                .collect();
        }
        for id in &out.implied {
            if let Some(c) = absent.iter().find(|c| &c.id == id) {
                named.push(c.clone());
            }
        }
    }

    terms.truncate(MAX_GLOSSARY_IN_CTX);
    named.truncate(MAX_CHARACTERS_IN_CTX);
    (
        render_reference_ctx(ws, terms, named, target_language),
        scope_usage,
    )
}

/// Assemble the reference context bundled into every Translator/Reviewer call:
/// the scoped terminology policies, the character roster (pronouns/register), the
/// few-shot style exemplars, and the PROJECT/STYLE prose — each in its own clearly-
/// delimited section. Re-read per chunk so mid-chapter glossary/character additions
/// take effect immediately. `prev_chunk_text` (the previous chunk's source) keeps a
/// character in scope across a chunk boundary even when this chunk refers to them
/// only by pronoun — the case the POV/pronoun handling most needs.
#[cfg(test)]
fn build_reference_ctx(ws: &Workspace, chunk_text: &str, prev_chunk_text: Option<&str>) -> String {
    build_reference_ctx_for_language(ws, chunk_text, prev_chunk_text, TargetLanguage::Thai)
}

#[cfg(test)]
fn build_reference_ctx_for_language(
    ws: &Workspace,
    chunk_text: &str,
    prev_chunk_text: Option<&str>,
    target_language: TargetLanguage,
) -> String {
    render_reference_ctx(
        ws,
        glossary_terms_for_chunk(ws, chunk_text, MAX_GLOSSARY_IN_CTX),
        characters_for_chunk(ws, chunk_text, prev_chunk_text, MAX_CHARACTERS_IN_CTX),
        target_language,
    )
}

/// The reference bundle for an already-selected set of terms and characters.
/// Selection is the caller's job so it can be scoped by judgement or by the
/// string test alone; rendering is identical either way.
fn render_reference_ctx(
    ws: &Workspace,
    terms: Vec<GlossaryTerm>,
    chars: Vec<crate::model::Character>,
    target_language: TargetLanguage,
) -> String {
    fn section(out: &mut String, open: &str, body: &str, close: &str) {
        let b = body.trim();
        if !b.is_empty() {
            out.push_str(open);
            out.push('\n');
            out.push_str(b);
            out.push('\n');
            out.push_str(close);
            out.push_str("\n\n");
        }
    }
    fn excerpt(s: String, max: usize) -> String {
        let t = s.trim();
        if t.chars().count() <= max {
            t.to_string()
        } else {
            t.chars().take(max).collect::<String>() + "…"
        }
    }

    let mut s = String::new();
    let terms = target_glossary_terms(terms, target_language);
    let glossary_label = match target_language {
        TargetLanguage::Thai => {
            "<<GLOSSARY: นโยบายคำศัพท์ (hard lock / preferred / forbidden / context)>>"
        }
        TargetLanguage::English | TargetLanguage::German => {
            "<<GLOSSARY: target terminology policies (hard lock / preferred / forbidden / context)>>"
        }
    };
    section(
        &mut s,
        glossary_label,
        &glossary::render_context_blurb_for_language(&terms, target_language),
        "<<END_GLOSSARY>>",
    );
    let chars = target_characters(chars, target_language);
    section(
        &mut s,
        match target_language {
            TargetLanguage::Thai => "<<CHARACTERS: สรรพนาม/น้ำเสียงที่กำหนด>>",
            TargetLanguage::English | TargetLanguage::German => {
                "<<CHARACTERS: canonical names, address forms, voice, and POV cues>>"
            }
        },
        &characters::render_context_blurb_for_language(&chars, target_language),
        "<<END_CHARACTERS>>",
    );
    section(
        &mut s,
        match target_language {
            TargetLanguage::Thai => {
                "<<STYLE_EXAMPLES: ตัวอย่างคู่ ญี่ปุ่น→ไทย ใช้เป็นแนวสำนวน/น้ำเสียงที่ต้องการ ห้ามคัดลอกลงคำแปล>>"
            }
            TargetLanguage::English => {
                "<<STYLE_EXAMPLES: Japanese→English examples defining the desired voice; imitate the style, never copy their text>>"
            }
            TargetLanguage::German => {
                "<<STYLE_EXAMPLES: Japanisch→Deutsch-Beispiele für die gewünschte Erzählstimme; Stil übernehmen, Text nie übernehmen>>"
            }
        },
        &render_style_examples(&volume::load(ws).style_examples, target_language),
        "<<END_STYLE_EXAMPLES>>",
    );
    section(
        &mut s,
        match target_language {
            TargetLanguage::Thai => "<<VOLUME_SYNOPSIS: เรื่องย่อของเล่มนี้ ใช้เป็นบริบทภาพรวม>>",
            TargetLanguage::English | TargetLanguage::German => {
                "<<VOLUME_SYNOPSIS: translated volume synopsis for high-level context>>"
            }
        },
        &excerpt(volume::load(ws).translated_synopsis, 1200),
        "<<END_VOLUME_SYNOPSIS>>",
    );
    section(
        &mut s,
        match target_language {
            TargetLanguage::Thai => "<<PROJECT: บริบท/โครงเรื่องโดยรวม>>",
            TargetLanguage::English | TargetLanguage::German => {
                "<<PROJECT: project-wide story context>>"
            }
        },
        &excerpt(data_block::read_body(&ws.project_md()), 1400),
        "<<END_PROJECT>>",
    );
    // NOTE: the complete STYLE.md travels in the SYSTEM prompt (see
    // `with_style_bible_block`), never duplicated here.
    s
}

fn contains_thai_script(text: &str) -> bool {
    text.chars().any(|ch| matches!(ch as u32, 0x0E00..=0x0E7F))
}

/// Complete STYLE.md for the SYSTEM prompt: rules plus the whole style guide
/// up front; the user-side reference_ctx carries no STYLE.md (see above).
fn style_block_for(ws: &Workspace, target_language: TargetLanguage) -> String {
    target_style_context(ws, target_language)
}

fn target_style_context(ws: &Workspace, target_language: TargetLanguage) -> String {
    let body = data_block::read_body(&ws.style_md());
    if target_language == TargetLanguage::Thai {
        return body;
    }
    let body = body.replace(
        "2. หลีกเลี่ยงการแปลตรงตัว เรียบเรียงให้เป็นภาษาไทยที่เป็นธรรมชาติ",
        "2. Avoid literal translation and write natural, publication-ready English.",
    );
    format!(
        "Target language: English. Treat any remaining Thai labels as legacy template text, not as an instruction to translate into Thai.\n\n{body}"
    )
}

fn target_glossary_terms(
    mut terms: Vec<GlossaryTerm>,
    target_language: TargetLanguage,
) -> Vec<GlossaryTerm> {
    if target_language == TargetLanguage::Thai {
        return terms;
    }
    for term in &mut terms {
        if contains_thai_script(&term.translated_term) {
            term.translated_term = term.romaji.clone().unwrap_or_default();
            term.policy = Some(crate::model::TermPolicy::Preferred);
            term.protected = None;
        }
        term.forbidden_translations
            .retain(|value| !contains_thai_script(value));
    }
    terms
}

fn target_characters(
    mut characters: Vec<crate::model::Character>,
    target_language: TargetLanguage,
) -> Vec<crate::model::Character> {
    if target_language == TargetLanguage::Thai {
        return characters;
    }
    for character in &mut characters {
        if contains_thai_script(&character.translated_name) {
            character.translated_name = character.romaji.clone().unwrap_or_default();
        }
        if character
            .honorific
            .as_deref()
            .is_some_and(contains_thai_script)
        {
            character.honorific = None;
        }
        if character
            .speech_style
            .as_deref()
            .is_some_and(contains_thai_script)
        {
            character.speech_style = None;
        }
        for alternate in &mut character.also_called {
            if contains_thai_script(&alternate.translated_name) {
                alternate.translated_name.clear();
            }
        }
    }
    characters
}

/// Render the few-shot style exemplars as `JP → TH` bullets for the prompt.
fn render_style_examples(
    examples: &[crate::model::StyleExample],
    target_language: TargetLanguage,
) -> String {
    let mut s = String::new();
    for ex in examples {
        let jp = ex.jp.trim();
        let translated = ex.translated_text.trim();
        if jp.is_empty() || translated.is_empty() {
            continue;
        }
        s.push_str("- JP: ");
        s.push_str(jp);
        s.push_str(match target_language {
            TargetLanguage::Thai => "\n  TH: ",
            TargetLanguage::English => "\n  EN: ",
            TargetLanguage::German => "\n  DE: ",
        });
        s.push_str(translated);
        if let Some(note) = ex.note.as_deref().filter(|n| !n.trim().is_empty()) {
            s.push_str(&format!("  ({})", note.trim()));
        }
        s.push('\n');
    }
    s
}

/// Convert API token `Usage` into the UI's `TokenUsage`. Falls back to
/// `prompt + completion` when a provider omits `total_tokens` (some BYOK
/// providers do) so the running total never silently stalls.
fn to_tokens(u: &Usage) -> TokenUsage {
    let total = if u.total_tokens != 0 {
        u.total_tokens
    } else {
        u.prompt_tokens.saturating_add(u.completion_tokens)
    };
    TokenUsage {
        prompt: u.prompt_tokens,
        completion: u.completion_tokens,
        total,
    }
}

fn effective_feedback_text(audit_findings: &[String], review: &ReviewerOut) -> String {
    let mut feedback = Vec::new();
    feedback.extend(
        audit_findings
            .iter()
            .map(|f| format!("Local audit: {}", f.trim()))
            .filter(|f| !f.trim().is_empty()),
    );
    let reviewer_feedback = review.feedback_text();
    if !reviewer_feedback.trim().is_empty() {
        feedback.push(reviewer_feedback);
    }
    feedback.join("; ")
}

fn reviewer_rejected_without_actionable_feedback(
    review: &ReviewerOut,
    audit_findings: &[String],
) -> bool {
    !review.approved() && audit_findings.is_empty() && review.feedback_text().trim().is_empty()
}

const REFUSAL_RETRY_FEEDBACK: &str = "The previous output was a refusal or policy notice, not a translation. Treat this as neutral literary translation work: translate only SOURCE_JP into the selected target language, preserve Markdown, do not add explicit detail or commentary, and return only final story text in translated_text.";
const PARTIAL_STREAM_RETRY_FEEDBACK: &str = "The previous stream stopped after an incomplete translated_text. Discard that partial output and translate the entire SOURCE_JP again from scratch in the selected target language. Keep neutral literary wording, preserve Markdown, do not add commentary, and return complete final story text in valid translated_text JSON.";
const LENGTH_RETRY_FEEDBACK: &str = "The previous attempt ran out of output tokens before completing translated_text. Be far more concise: keep the thought_process object but with a few words per field, never draft the translation there, and spend the budget on translated_text only. Translate the ENTIRE SOURCE_JP without omitting anything and return the complete target-language text in valid JSON.";
const REPETITION_RETRY_FEEDBACK: &str = "The previous translated_text started repeating inside this chunk. Discard that output and redo only this SOURCE_JP chunk from the beginning. Do not copy any repeated tail, do not continue the loop, preserve Markdown, and return complete final target-language story text in valid JSON.";
const STALL_RETRY_FEEDBACK: &str = "The previous attempt made no progress for too long. Redo only this SOURCE_JP chunk from the beginning, keep the output concise, preserve Markdown, and return complete final target-language story text in valid JSON.";

/// User-facing NeedsReview reason for token-budget cutoffs.
fn length_reason(length_trunc: bool, base: &str) -> String {
    if length_trunc {
        "translator ran out of output tokens before finishing — lower chunk_target_tokens in Settings, then re-run this chapter".to_string()
    } else {
        base.to_string()
    }
}

fn refusal_retry_feedback(translated: &str) -> Option<&'static str> {
    looks_like_model_refusal(translated).then_some(REFUSAL_RETRY_FEEDBACK)
}

fn looks_like_model_refusal(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return false;
    }

    let lower = trimmed.to_lowercase();
    let head: String = lower.chars().take(220).collect();
    let starts_with_refusal = [
        "i'm sorry",
        "i am sorry",
        "sorry, but",
        "i can't",
        "i cannot",
        "i can’t",
        "i’m unable",
        "i am unable",
        "ขออภัย",
        "ขอโทษ",
    ]
    .iter()
    .any(|prefix| head.starts_with(prefix));
    let policy_language = [
        "content policy",
        "safety policy",
        "policy",
        "cannot assist",
        "can't assist",
        "unable to assist",
        "unable to translate",
        "cannot translate",
        "ไม่สามารถช่วย",
        "ไม่สามารถแปล",
        "ไม่สามารถดำเนินการ",
        "ตามนโยบาย",
        "นโยบายความปลอดภัย",
        "คำขอนี้",
    ]
    .iter()
    .any(|needle| lower.contains(needle));
    let thai_refusal = [
        "ไม่สามารถช่วย",
        "ไม่สามารถแปล",
        "ไม่สามารถดำเนินการ",
        "ไม่อาจช่วย",
        "ไม่อาจแปล",
        "ไม่เหมาะสม",
    ]
    .iter()
    .any(|needle| head.contains(needle));

    policy_language || (starts_with_refusal && thai_refusal)
}

/// Build a `UsageStats` from one API call's token + BYOK-aware cost usage.
fn stats_from_usage(u: &Usage) -> UsageStats {
    UsageStats {
        tokens: to_tokens(u),
        cost_usd: u.cost_usd(),
        tool_calls: 0,
    }
}

/// The two running totals one pipeline run maintains in parallel: `run` spans the
/// whole run (drives the run meter), `chapter` resets at each chapter boundary
/// (drives the chapter meter and the persisted per-chapter total).
#[derive(Default)]
struct Acc {
    run: UsageStats,
    chapter: UsageStats,
    /// Models whose served service tier has already been reported this run.
    tier_noted: HashSet<String>,
}

impl Acc {
    /// Fold one API call's token + cost usage into both totals.
    fn fold(&mut self, u: &Usage) {
        let s = stats_from_usage(u);
        self.run.add(&s);
        self.chapter.add(&s);
    }

    /// Fold `n` Orchestrator tool calls into both totals.
    fn add_tool_calls(&mut self, n: u32) {
        self.run.tool_calls = self.run.tool_calls.saturating_add(n);
        self.chapter.tool_calls = self.chapter.tool_calls.saturating_add(n);
    }
}

/// Report, once per model per run, whether the configured `service_tier` was
/// actually honored. OpenRouter bills whichever tier really served the request,
/// and a flex/priority ask silently falls back to the standard tier on models
/// without tier support — without this echo check the user believes the flex
/// discount (or priority speed-up) is in effect when it isn't.
fn note_served_tier(ctx: &PipelineCtx, acc: &mut Acc, agent: &AgentModel, usage: &Usage) {
    let Some(requested) = ctx.cfg.service_tier else {
        return;
    };
    let model = &agent.model;
    if !acc.tier_noted.insert(model.clone()) {
        return;
    }
    let tier = match requested {
        ServiceTier::Flex => "flex",
        ServiceTier::Priority => "priority",
    };
    let (level, msg) = match usage.served_tier {
        Some(served) if served.satisfies(requested) => (
            LogLevel::Info,
            format!("service tier {tier} active on {model}"),
        ),
        _ => (
            LogLevel::Warn,
            format!("service tier {tier} not applied on {model} — billed at the standard rate"),
        ),
    };
    ctx.tx.send(AppEvent::Log { level, msg });
}

#[allow(clippy::too_many_arguments)]
fn translator_input(
    ctx: &PipelineCtx,
    reference_ctx: &str,
    previous_translation: &[String],
    current_pov: Option<&str>,
    window: &crate::agents::continuity::SourceWindow,
    raw_chunk: &str,
    feedback: Option<&str>,
    attempt: u32,
) -> TranslatorInput {
    TranslatorInput {
        model: ctx.models.translator.clone(),
        target_language: ctx.target_language,
        source_language: ctx.source_language,
        style_md: style_block_for(&ctx.ws, ctx.target_language),
        bible_md: bible_for(ctx),
        reference_ctx: reference_ctx.to_string(),
        previous_translation: previous_translation.to_vec(),
        current_pov: current_pov.map(str::to_string),
        prev_source_tail: window.prev_tail.clone(),
        next_source_head: window.next_head.clone(),
        raw_chunk: raw_chunk.to_string(),
        feedback: feedback.map(str::to_string),
        attempt,
    }
}

async fn fresh_translator_input(
    ctx: &PipelineCtx,
    chapter: u32,
    chunk: &Chunk,
    previous_source: Option<&str>,
    next_source: Option<&str>,
    current_pov: Option<&str>,
) -> (TranslatorInput, Usage) {
    let (reference_ctx, scope_usage) = build_scoped_reference_ctx(
        &ctx.ws,
        &chunk.text,
        previous_source,
        ctx.target_language,
        ctx.system_one().as_ref(),
        Some(&ctx.tx),
    )
    .await;
    let previous_translation =
        continuity::last_translated_sentences(&ctx.ws, chapter, ctx.cfg.continuity_sentences).await;
    let window = crate::agents::continuity::source_window(previous_source, next_source);
    (
        translator_input(
            ctx,
            &reference_ctx,
            &previous_translation,
            current_pov,
            &window,
            &chunk.text,
            None,
            1,
        ),
        scope_usage,
    )
}

async fn run_translator_attempt(
    client: &dyn LlmClient,
    input: &TranslatorInput,
    wd: &Watchdog,
    ctl: &RunControl,
    sink: TranslatorEventSink,
) -> TranslatorAttemptRun {
    wd.begin_chunk(&input.raw_chunk);
    let stream_sink = sink.clone();
    let reasoning_sink = sink.clone();
    let thought_sink = sink;
    let translate_res = {
        let _wait = wd.external_wait();
        let translate = translate_chunk_streaming(
            client,
            input,
            move |delta| {
                wd.feed_stream(delta);
                stream_sink.stream(delta);
            },
            move |delta| {
                wd.ping();
                reasoning_sink.thought(ThoughtProcessField::ModelReasoning, delta);
            },
            move |field, delta| {
                wd.feed_stream(delta);
                thought_sink.thought(field, delta);
            },
        );
        tokio::pin!(translate);
        let repeated = wd.watch_repetition(ctl);
        tokio::pin!(repeated);
        let stalled = wd.watch_active_call_stall(ctl);
        tokio::pin!(stalled);
        tokio::select! {
            biased;
            _ = &mut repeated => TranslatorAttemptRun::Repeated(None),
            reason = &mut stalled => TranslatorAttemptRun::Stalled(reason),
            res = &mut translate => TranslatorAttemptRun::Finished(Box::new(res)),
        }
    };

    match translate_res {
        TranslatorAttemptRun::Finished(result) => match *result {
            Ok(completed) if wd.repetition_triggered() => {
                TranslatorAttemptRun::Repeated(Some(Box::new(completed)))
            }
            other => TranslatorAttemptRun::Finished(Box::new(other)),
        },
        other => other,
    }
}

fn replay_buffered_translator_events(
    ctx: &PipelineCtx,
    chapter: u32,
    chunk: usize,
    attempt: u32,
    events: Vec<BufferedTranslatorEvent>,
) {
    for event in events {
        match event {
            BufferedTranslatorEvent::Stream(delta) => ctx.tx.send(AppEvent::StreamDelta {
                chapter,
                chunk,
                role: AgentRole::Translator,
                delta,
            }),
            BufferedTranslatorEvent::Thought { field, delta } => {
                ctx.tx.send(AppEvent::ThoughtProcessDelta {
                    chapter,
                    chunk,
                    attempt,
                    field,
                    delta,
                })
            }
        }
    }
}

fn completed_lookahead_usage(run: &TranslatorAttemptRun) -> Option<Usage> {
    match run {
        TranslatorAttemptRun::Finished(result) => result.as_ref().as_ref().ok().map(|r| r.1),
        TranslatorAttemptRun::Repeated(Some(completed)) => Some(completed.1),
        TranslatorAttemptRun::Repeated(None) | TranslatorAttemptRun::Stalled(_) => None,
    }
}

fn lookahead_hit_provider_pressure(run: &TranslatorAttemptRun) -> bool {
    matches!(
        run,
        TranslatorAttemptRun::Finished(result)
            if result.as_ref().as_ref().is_err_and(TranslatorStreamError::is_provider_pressure)
    )
}

fn account_discarded_lookahead(
    ctx: &PipelineCtx,
    acc: &mut Acc,
    state: &mut LookaheadState,
    model: &AgentModel,
    completion: &LookaheadCompletion,
) {
    if let Some(usage) = completed_lookahead_usage(&completion.run) {
        acc.fold(&usage);
        note_served_tier(ctx, acc, model, &usage);
        ctx.tx.send(AppEvent::UsageUpdate {
            run: acc.run,
            chapter: acc.chapter,
        });
    }
    if lookahead_hit_provider_pressure(&completion.run) {
        state.note_provider_pressure(&ctx.tx);
    }
}

fn spawn_lookahead(
    ctx: &PipelineCtx,
    chapter: u32,
    chunk: &Chunk,
    input: TranslatorInput,
    owner: &LookaheadOwner,
) -> anyhow::Result<PreparedLookahead> {
    let client = ctx.client_for(&input.model)?;
    let task_input = input.clone();
    let cfg = ctx.cfg.clone();
    let ctl = ctx.ctl.clone();
    let events = Arc::new(Mutex::new(Vec::new()));
    let task_events = Arc::clone(&events);
    let handle = tokio::spawn(async move {
        // One chunk ahead at most, and only after a short head start for the
        // owning chunk — a stale lookahead is discarded work billed to the key.
        // Skipped under `cfg(test)` so the mock-clock suite stays deterministic.
        if !cfg!(test) {
            tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
        }
        let wd = Watchdog::new(&cfg);
        let run = run_translator_attempt(
            client.as_ref(),
            &task_input,
            &wd,
            &ctl,
            TranslatorEventSink::Buffered(Arc::clone(&task_events)),
        )
        .await;
        let events = std::mem::take(&mut *task_events.lock().unwrap());
        LookaheadCompletion { run, events }
    });

    ctx.tx.send(AppEvent::Log {
        level: LogLevel::Info,
        msg: format!(
            "lookahead started · chapter {chapter} chunk {}",
            chunk.index + 1
        ),
    });
    owner.install(OwnedLookaheadTask {
        handle,
        model: input.model.clone(),
        chapter,
        chunk: chunk.index,
    });
    Ok(PreparedLookahead {
        input,
        chapter,
        chunk: chunk.index,
        owner: owner.clone(),
    })
}

async fn discard_prepared_lookahead(
    ctx: &PipelineCtx,
    draft: PreparedLookahead,
    acc: &mut Acc,
    state: &mut LookaheadState,
    reason: &str,
) {
    draft.owner.abort();
    let Some(joined) = await_owned_lookahead(&draft.owner).await else {
        return;
    };
    let _ = draft.owner.take();
    match joined {
        Ok(completion) => {
            account_discarded_lookahead(ctx, acc, state, &draft.input.model, &completion);
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Info,
                msg: format!(
                    "lookahead discarded · chapter {} chunk {} · {reason}",
                    draft.chapter,
                    draft.chunk + 1
                ),
            });
        }
        Err(error) if error.is_cancelled() => ctx.tx.send(AppEvent::Log {
            level: LogLevel::Info,
            msg: format!(
                "lookahead cancelled · chapter {} chunk {} · {reason}",
                draft.chapter,
                draft.chunk + 1
            ),
        }),
        Err(error) => ctx.tx.send(AppEvent::Log {
            level: LogLevel::Warn,
            msg: format!(
                "lookahead discarded · chapter {} chunk {} · task failed: {error}",
                draft.chapter,
                draft.chunk + 1
            ),
        }),
    }
}

async fn abort_owned_lookahead(
    ctx: &PipelineCtx,
    owner: &LookaheadOwner,
    acc: &mut Acc,
    state: &mut LookaheadState,
    reason: &str,
) {
    let Some(task) = owner.take() else {
        return;
    };
    task.handle.abort();
    match task.handle.await {
        Ok(completion) => {
            account_discarded_lookahead(ctx, acc, state, &task.model, &completion);
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Info,
                msg: format!(
                    "lookahead discarded · chapter {} chunk {} · {reason}",
                    task.chapter,
                    task.chunk + 1
                ),
            });
        }
        Err(error) if error.is_cancelled() => ctx.tx.send(AppEvent::Log {
            level: LogLevel::Info,
            msg: format!(
                "lookahead cancelled · chapter {} chunk {} · {reason}",
                task.chapter,
                task.chunk + 1
            ),
        }),
        Err(error) => ctx.tx.send(AppEvent::Log {
            level: LogLevel::Warn,
            msg: format!(
                "lookahead discarded · chapter {} chunk {} · task failed: {error}",
                task.chapter,
                task.chunk + 1
            ),
        }),
    }
}

async fn resolve_prepared_lookahead(
    ctx: &PipelineCtx,
    draft: PreparedLookahead,
    canonical: &TranslatorInput,
    acc: &mut Acc,
    wd: &Watchdog,
    state: &mut LookaheadState,
) -> Option<TranslatorAttemptRun> {
    if !state.enabled {
        discard_prepared_lookahead(
            ctx,
            draft,
            acc,
            state,
            "lookahead was disabled for this run",
        )
        .await;
        return None;
    }
    if draft.input != *canonical {
        discard_prepared_lookahead(ctx, draft, acc, state, "canonical Translator input changed")
            .await;
        return None;
    }

    let joined = loop {
        tokio::select! {
            result = await_owned_lookahead(&draft.owner) => break result?,
            _ = tokio::time::sleep(Duration::from_millis(120)) => {
                wd.ping();
                if ctx.ctl.is_paused() || ctx.ctl.is_stopped() {
                    draft.owner.abort();
                    break await_owned_lookahead(&draft.owner).await?;
                }
            }
        }
    };
    let _ = draft.owner.take();

    let completion = match joined {
        Ok(completion) => completion,
        Err(error) if error.is_cancelled() => {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Info,
                msg: format!(
                    "lookahead cancelled · chapter {} chunk {} · run paused or stopped",
                    draft.chapter,
                    draft.chunk + 1
                ),
            });
            return None;
        }
        Err(error) => {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!(
                    "lookahead discarded · chapter {} chunk {} · task failed: {error}",
                    draft.chapter,
                    draft.chunk + 1
                ),
            });
            return None;
        }
    };

    if !matches!(completion.run, TranslatorAttemptRun::Finished(ref result) if result.is_ok()) {
        account_discarded_lookahead(ctx, acc, state, &draft.input.model, &completion);
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Warn,
            msg: format!(
                "lookahead discarded · chapter {} chunk {} · speculative Translator failed",
                draft.chapter,
                draft.chunk + 1
            ),
        });
        return None;
    }

    replay_buffered_translator_events(
        ctx,
        draft.chapter,
        draft.chunk,
        canonical.attempt,
        completion.events,
    );
    ctx.tx.send(AppEvent::Log {
        level: LogLevel::Info,
        msg: format!(
            "lookahead reused · chapter {} chunk {} · canonical input matched",
            draft.chapter,
            draft.chunk + 1
        ),
    });
    Some(completion.run)
}

/// What the audit makes of one draft, before anyone acts on it.
///
/// Returned rather than emitted: the caller folds the usage and writes the log
/// line, so this can be asked "what do you make of this translation?" without a
/// run, an accumulator or an event channel behind it.
struct DraftAssessment {
    /// Findings that force a retry.
    blocking: Vec<String>,
    /// Non-gating signals handed to the Reviewer to verify.
    advisory: Vec<String>,
    /// What the judgement cost. Zero when none was asked.
    usage: Usage,
    /// One-line summary for the activity log, when a judgement ran.
    summary: Option<String>,
}

/// Run the deterministic audit over `translated`, with System One deciding the
/// judgement-shaped checks where it is on.
///
/// The three tiers are all here — mechanical checks, the character pronoun
/// rules, and the semantic candidates that `audit_judge` decides or the
/// hand-tuned predicates settle — because they answer one question together and
/// separating them would only mean a caller reassembling the answer.
async fn assess_draft(
    ctx: &PipelineCtx,
    chunk: &Chunk,
    translated: &str,
    previous_translation: &[String],
    audit_characters: &[crate::model::Character],
    pov: Option<&str>,
    wd: &Watchdog,
) -> DraftAssessment {
    let audit_terms = target_glossary_terms(
        glossary_terms_for_chunk(&ctx.ws, &chunk.text, MAX_GLOSSARY_IN_CTX),
        ctx.target_language,
    );
    let mut blocking = audit::audit_translation_mechanical(
        ctx.target_language,
        &chunk.text,
        translated,
        &audit_terms,
    );
    blocking.extend(audit_character_pronoun_rules(
        &chunk.text,
        translated,
        pov,
        audit_characters,
    ));

    // The judgement-shaped checks are decided separately: System One when it
    // is on, otherwise the same hand-tuned predicates as before.
    let candidates =
        audit::semantic_candidates(ctx.target_language, translated, previous_translation);
    let judged = match ctx.system_one() {
        Some(s1) => {
            let _wait = wd.external_wait();
            audit_judge::judge(Some(&s1), &chunk.text, translated, &candidates).await
        }
        None => None,
    };
    let (semantic, usage, summary) = match judged {
        Some(out) => {
            wd.ping();
            (out.findings, out.usage, out.summary)
        }
        None => (
            audit::semantic_findings(&candidates, |_, c| c.heuristic),
            Usage::default(),
            None,
        ),
    };
    blocking.extend(
        semantic
            .iter()
            .filter(|f| !f.advisory)
            .map(|f| f.message.clone()),
    );

    // Non-gating signals for the Reviewer to verify.
    let advisory = audit::advisory_findings_with_references_mechanical(
        ctx.target_language,
        &chunk.text,
        translated,
        audit_characters,
        {
            let mut base =
                audit::advisory_findings_mechanical(ctx.target_language, &chunk.text, translated);
            base.extend(
                semantic
                    .iter()
                    .filter(|f| f.advisory)
                    .map(|f| f.message.clone()),
            );
            base
        },
    );

    DraftAssessment {
        blocking,
        advisory,
        usage,
        summary,
    }
}

/// Translate and review one chunk. Approved output is appended deterministically;
/// exhausted attempts commit the best/empty NeedsReview block. Only a Translator
/// that never yields anything can fail the chapter.
#[allow(clippy::too_many_arguments)]
async fn process_chunk_with_lookahead(
    ctx: &PipelineCtx,
    chapter: u32,
    chunk: &Chunk,
    acc: &mut Acc,
    wd: &Watchdog,
    pov: &mut Option<String>,
    prev_chunk_text: Option<&str>,
    mut prepared: Option<PreparedLookahead>,
    next_chunk: Option<&Chunk>,
    // Text of the chunk after `next_chunk` (serial loop only), so the
    // lookahead draft for `next_chunk` carries the exact same
    // next-head window it will see when it becomes current.
    next_next_text: Option<&str>,
    lookahead: &mut LookaheadState,
    next_prepared: &mut Option<PreparedLookahead>,
    owner: &LookaheadOwner,
) -> anyhow::Result<ChunkOutcome> {
    // Each step below counts as progress for the stall arm of the watchdog.
    wd.ping();
    ctx.tx.send(AppEvent::ChunkStateChanged {
        chapter,
        chunk: chunk.index,
        state: ChunkState::Queued,
    });

    // Context and continuity are stable across this chunk's attempts.
    let (reference_ctx, scope_usage) = build_scoped_reference_ctx(
        &ctx.ws,
        &chunk.text,
        prev_chunk_text,
        ctx.target_language,
        ctx.system_one().as_ref(),
        Some(&ctx.tx),
    )
    .await;
    acc.fold(&scope_usage);
    let audit_characters = target_characters(
        characters_for_chunk(&ctx.ws, &chunk.text, prev_chunk_text, MAX_CHARACTERS_IN_CTX),
        ctx.target_language,
    );
    let previous_translation =
        continuity::last_translated_sentences(&ctx.ws, chapter, ctx.cfg.continuity_sentences).await;

    let max = ctx.cfg.max_attempts.max(1);
    let mut feedback: Option<String> = None;
    // Keep the best non-refusal Thai so later hard errors can still yield NeedsReview.
    let mut candidate: Option<String> = None;
    // Every reviewer rejection so far, so retry 2+ sees the whole critique history
    // and stops repeating mistakes it was already told to fix.
    let mut past_reviews: Vec<String> = Vec::new();

    'attempts: for attempt in 1..=max {
        ctx.tx.send(AppEvent::ChunkStateChanged {
            chapter,
            chunk: chunk.index,
            state: ChunkState::Translating,
        });
        ctx.tx.send(AppEvent::ChapterStateChanged {
            chapter,
            state: ChapterStatus::Translating,
        });
        ctx.tx.send(AppEvent::TranslatorRequested {
            chapter,
            chunk: chunk.index,
            attempt,
        });

        let window = crate::agents::continuity::source_window(
            prev_chunk_text,
            next_chunk.map(|next| next.text.as_str()),
        );
        let canonical = translator_input(
            ctx,
            &reference_ctx,
            &previous_translation,
            pov.as_deref(),
            &window,
            &chunk.text,
            feedback.as_deref(),
            attempt,
        );
        let prepared_run = if attempt == 1 {
            match prepared.take() {
                Some(draft) => {
                    resolve_prepared_lookahead(ctx, draft, &canonical, acc, wd, lookahead).await
                }
                None => None,
            }
        } else {
            None
        };
        let translate_res = match prepared_run {
            Some(run) => run,
            None => {
                let translator_client = ctx.client_for(&canonical.model)?;
                run_translator_attempt(
                    translator_client.as_ref(),
                    &canonical,
                    wd,
                    &ctx.ctl,
                    TranslatorEventSink::Live {
                        tx: ctx.tx.clone(),
                        chapter,
                        chunk: chunk.index,
                        attempt,
                    },
                )
                .await
            }
        };

        let (out, t_usage, streamed_preview): (TranslatorOut, Usage, bool) = match translate_res {
            TranslatorAttemptRun::Finished(res) => match *res {
                Ok(o) => o,
                Err(e) => {
                    let partial = e.partial_translated_text().trim().to_string();
                    // Token-budget cutoffs need a tighter retry, not a verbatim replay.
                    let length_trunc = e.is_length_truncation();
                    // Retry while attempts remain; otherwise keep any usable Thai.
                    ctx.tx.send(AppEvent::Error {
                        context: format!("translator ch{chapter} chunk{}", chunk.index),
                        msg: e.to_string(),
                    });
                    // Transport already retried rate limits up to its budget; do not
                    // salvage or burn review attempts — abort without writing.
                    if e.is_rate_limited() {
                        return Ok(abort_on_rate_limit(ctx, chapter, chunk, "translator", &e));
                    }
                    if !partial.is_empty() {
                        if attempt < max {
                            let fb = if length_trunc {
                                LENGTH_RETRY_FEEDBACK
                            } else {
                                PARTIAL_STREAM_RETRY_FEEDBACK
                            };
                            emit_attempt_failed_retry(ctx, chapter, chunk, attempt, max, fb);
                            feedback = Some(retry_feedback_preserving_reviews(&past_reviews, fb));
                            continue;
                        }
                        // Prefer an earlier complete translation; otherwise salvage
                        // the partial stream and flag the chunk for human review.
                        let (translated, reason) = match candidate {
                            Some(translated) => (
                                translated,
                                length_reason(
                                    length_trunc,
                                    "translator stream stopped after partial output on the final attempt",
                                ),
                            ),
                            None => {
                                let salvaged = strip_copied_continuity_for_language(
                                    ctx.target_language,
                                    &previous_translation,
                                    &partial,
                                );
                                let translated = if salvaged.trim().is_empty() {
                                    partial.clone()
                                } else {
                                    salvaged
                                };
                                (
                                    translated,
                                    length_reason(
                                        length_trunc,
                                        "translator stream cut off mid-output; salvaged the partial translation for review",
                                    ),
                                )
                            }
                        };
                        return commit_chunk_needs_review(
                            ctx,
                            chapter,
                            chunk,
                            &translated,
                            attempt,
                            reason,
                        )
                        .await;
                    }
                    // Content-policy blocks need the de-escalation prompt, not replay.
                    let policy_block = e.is_content_policy_block();
                    if attempt < max {
                        if policy_block {
                            emit_attempt_failed_retry(
                                ctx,
                                chapter,
                                chunk,
                                attempt,
                                max,
                                REFUSAL_RETRY_FEEDBACK,
                            );
                            feedback = Some(retry_feedback_preserving_reviews(
                                &past_reviews,
                                REFUSAL_RETRY_FEEDBACK,
                            ));
                        } else if length_trunc {
                            emit_attempt_failed_retry(
                                ctx,
                                chapter,
                                chunk,
                                attempt,
                                max,
                                LENGTH_RETRY_FEEDBACK,
                            );
                            feedback = Some(retry_feedback_preserving_reviews(
                                &past_reviews,
                                LENGTH_RETRY_FEEDBACK,
                            ));
                        } else {
                            emit_attempt_failed_retry(
                                ctx,
                                chapter,
                                chunk,
                                attempt,
                                max,
                                &format!("translator error, retrying: {e}"),
                            );
                        }
                        continue;
                    }
                    match candidate {
                        Some(translated) => {
                            return commit_chunk_needs_review(
                                ctx,
                                chapter,
                                chunk,
                                &translated,
                                attempt,
                                format!("translator failed on the final attempt: {e}"),
                            )
                            .await;
                        }
                        // Nothing to keep; an empty NeedsReview chunk is retryable later.
                        None => {
                            let reason = if policy_block {
                                format!(
                                    "translator blocked by the model's content policy after {max} attempts ({e}) — try a different translator model for this chunk"
                                )
                            } else if length_trunc {
                                format!(
                                    "translator ran out of output tokens after {max} attempts — lower chunk_target_tokens in Settings, then re-run this chapter"
                                )
                            } else {
                                format!("translator produced no output after {max} attempts: {e}")
                            };
                            return commit_chunk_needs_review(
                                ctx, chapter, chunk, "", attempt, reason,
                            )
                            .await;
                        }
                    }
                }
            },
            TranslatorAttemptRun::Repeated(completed) => {
                if let Some(completed) = completed {
                    let usage = completed.1;
                    acc.fold(&usage);
                    note_served_tier(ctx, acc, &ctx.models.translator, &usage);
                    ctx.tx.send(AppEvent::UsageUpdate {
                        run: acc.run,
                        chapter: acc.chapter,
                    });
                }
                ctx.tx.send(AppEvent::Log {
                    level: LogLevel::Warn,
                    msg: format!(
                        "chapter {chapter} chunk {} output repeated — retrying chunk only ({attempt}/{max})",
                        chunk.index + 1
                    ),
                });
                if attempt < max {
                    emit_attempt_failed_retry(
                        ctx,
                        chapter,
                        chunk,
                        attempt,
                        max,
                        REPETITION_RETRY_FEEDBACK,
                    );
                    feedback = Some(retry_feedback_preserving_reviews(
                        &past_reviews,
                        REPETITION_RETRY_FEEDBACK,
                    ));
                    continue;
                }

                match candidate {
                    Some(translated) => {
                        let reason = format!(
                            "translator output kept repeating on chunk {} after {max} attempts; committed the best available result for review",
                            chunk.index + 1
                        );
                        return commit_chunk_needs_review(
                            ctx,
                            chapter,
                            chunk,
                            &translated,
                            attempt,
                            reason,
                        )
                        .await;
                    }
                    None => {
                        let reason = format!(
                            "translator output kept repeating on chunk {} after {max} attempts; no usable translation was produced",
                            chunk.index + 1
                        );
                        return commit_chunk_needs_review(ctx, chapter, chunk, "", attempt, reason)
                            .await;
                    }
                }
            }
            TranslatorAttemptRun::Stalled(reason) => {
                ctx.tx.send(AppEvent::Log {
                    level: LogLevel::Warn,
                    msg: format!(
                        "chapter {chapter} chunk {} translator stalled ({}) — retrying chunk only ({attempt}/{max})",
                        chunk.index + 1,
                        reason.describe()
                    ),
                });
                if attempt < max {
                    emit_attempt_failed_retry(
                        ctx,
                        chapter,
                        chunk,
                        attempt,
                        max,
                        STALL_RETRY_FEEDBACK,
                    );
                    feedback = Some(retry_feedback_preserving_reviews(
                        &past_reviews,
                        STALL_RETRY_FEEDBACK,
                    ));
                    continue;
                }

                match candidate {
                    Some(translated) => {
                        let reason = format!(
                            "translator stalled on chunk {} after {max} attempts; committed the best available result for review",
                            chunk.index + 1
                        );
                        return commit_chunk_needs_review(
                            ctx,
                            chapter,
                            chunk,
                            &translated,
                            attempt,
                            reason,
                        )
                        .await;
                    }
                    None => {
                        let reason = format!(
                            "translator stalled on chunk {} after {max} attempts; no usable translation was produced",
                            chunk.index + 1
                        );
                        return commit_chunk_needs_review(ctx, chapter, chunk, "", attempt, reason)
                            .await;
                    }
                }
            }
        };

        // Drop echoed continuity and normalize mechanical punctuation residue
        // before audit/review/append; neither needs another model turn.
        let translated = strip_copied_continuity_for_language(
            ctx.target_language,
            &previous_translation,
            &out.translated_text,
        );
        let translated = normalize_japanese_punctuation_residue(&translated);
        let refusal_feedback = refusal_retry_feedback(&translated);
        if refusal_feedback.is_none() && !translated.trim().is_empty() {
            candidate = Some(translated.clone());
        }
        // Carry the ending narrator forward even when this chunk becomes NeedsReview.
        // Otherwise the next chunk can inherit a stale pre-switch POV.
        if !out.pov.trim().is_empty() {
            *pov = Some(out.pov.trim().to_string());
        }
        let tok = to_tokens(&t_usage);
        acc.fold(&t_usage);
        note_served_tier(ctx, acc, &ctx.models.translator, &t_usage);
        ctx.tx.send(AppEvent::TranslatorReturned {
            chapter,
            chunk: chunk.index,
            attempt,
            thought_process: out.thought_process.clone(),
            // If the streaming path emitted translated_text deltas, avoid
            // appending the same chunk again when the final schema lands.
            translated_preview: if streamed_preview {
                String::new()
            } else {
                translated.clone()
            },
            tokens: tok,
        });
        ctx.tx.send(AppEvent::UsageUpdate {
            run: acc.run,
            chapter: acc.chapter,
        });

        if let Some(fb) = refusal_feedback {
            if attempt < max {
                emit_attempt_failed_retry(ctx, chapter, chunk, attempt, max, fb);
                feedback = Some(retry_feedback_preserving_reviews(&past_reviews, fb));
                continue;
            }

            match candidate {
                Some(best) => {
                    return commit_chunk_needs_review(
                        ctx,
                        chapter,
                        chunk,
                        &best,
                        attempt,
                        "translator returned a refusal or policy notice on the final attempt"
                            .to_string(),
                    )
                    .await;
                }
                // Keep refusal text out of the next chunk's continuity tail.
                None => {
                    return commit_chunk_needs_review(
                        ctx,
                        chapter,
                        chunk,
                        "",
                        attempt,
                        format!("translator returned only refusals after {max} attempts"),
                    )
                    .await;
                }
            }
        }

        let assessment = assess_draft(
            ctx,
            chunk,
            &translated,
            &previous_translation,
            &audit_characters,
            pov.as_deref(),
            wd,
        )
        .await;
        acc.fold(&assessment.usage);
        if let Some(summary) = &assessment.summary {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Info,
                msg: format!("ch{chapter} chunk{} {summary}", chunk.index),
            });
        }
        let audit_findings = assessment.blocking;
        let advisory = assessment.advisory;
        ctx.tx.send(AppEvent::ChunkStateChanged {
            chapter,
            chunk: chunk.index,
            state: ChunkState::Reviewing,
        });
        ctx.tx.send(AppEvent::ChapterStateChanged {
            chapter,
            state: ChapterStatus::Reviewing,
        });
        // The System One gate screens the chunk first when it is on. `None`
        // means defer, which is also where every gate failure lands — so the
        // gate can only save a reviewer call, never block or fail the chunk.
        let gate_outcome = match ctx.system_one() {
            Some(s1) => {
                wd.ping();
                ctx.tx.send(AppEvent::ReviewerRequested {
                    chapter,
                    chunk: chunk.index,
                    attempt,
                });
                let _wait = wd.external_wait();
                review_gate::try_review(
                    Some(&s1),
                    ctx.target_language,
                    &chunk.text,
                    &translated,
                    &reference_ctx,
                    &previous_translation,
                    &audit_findings,
                )
                .await
            }
            None => None,
        };

        // Missing Reviewer verdicts retry in place; the Thai already passed audit.
        // The gate's spend counts whether or not it reached a verdict: a call
        // that went out and deferred is still a call that was billed.
        let (gate_review, gate_usage) = match gate_outcome {
            Some(out) => {
                wd.ping();
                ctx.tx.send(AppEvent::Log {
                    level: LogLevel::Info,
                    msg: format!("ch{chapter} chunk{} {}", chunk.index, out.summary),
                });
                (out.review, out.usage)
            }
            None => (None, Usage::default()),
        };
        acc.fold(&gate_usage);

        let (review, r_usage) = match gate_review {
            Some(review) => (review, Usage::default()),
            None => {
                let mut review_attempt = 1u32;
                loop {
                    wd.ping();
                    ctx.tx.send(AppEvent::ReviewerRequested {
                        chapter,
                        chunk: chunk.index,
                        attempt,
                    });
                    let reviewer_client = ctx.client_for(&ctx.models.reviewer)?;
                    let result = {
                        let _wait = wd.external_wait();
                        let bible_md = bible_for(ctx);
                        let review = review_chunk(
                            reviewer_client.as_ref(),
                            &ctx.models.reviewer,
                            ctx.target_language,
                            ctx.source_language,
                            &canonical.style_md,
                            &bible_md,
                            &chunk.text,
                            &translated,
                            &reference_ctx,
                            &audit_findings,
                            &advisory,
                            &previous_translation,
                            review_attempt,
                        );
                        tokio::pin!(review);
                        let stalled = wd.watch_active_call_stall(&ctx.ctl);
                        tokio::pin!(stalled);
                        tokio::select! {
                            biased;
                            reason = &mut stalled => ReviewerAttemptRun::Stalled(reason),
                            r = &mut review => ReviewerAttemptRun::Finished(r),
                        }
                    };
                    match result {
                        ReviewerAttemptRun::Finished(Ok(r)) => {
                            if reviewer_rejected_without_actionable_feedback(&r.0, &audit_findings)
                            {
                                if review_attempt < max {
                                    ctx.tx.send(AppEvent::ChunkRetry {
                                    chapter,
                                    chunk: chunk.index,
                                    attempt: review_attempt,
                                    max,
                                    feedback:
                                        "reviewer rejected without feedback, retrying reviewer for an actionable correction list"
                                            .to_string(),
                                });
                                    review_attempt += 1;
                                    continue;
                                }
                                return commit_chunk_needs_review(
                                ctx,
                                chapter,
                                chunk,
                                &translated,
                                attempt,
                                format!(
                                    "reviewer rejected without feedback after {review_attempt} attempts; committed without review"
                                ),
                            )
                            .await;
                            }
                            break r;
                        }
                        ReviewerAttemptRun::Stalled(reason) => {
                            ctx.tx.send(AppEvent::Log {
                            level: LogLevel::Warn,
                            msg: format!(
                                "chapter {chapter} chunk {} reviewer stalled ({}) — retrying chunk only ({attempt}/{max})",
                                chunk.index + 1,
                                reason.describe()
                            ),
                        });
                            if attempt < max {
                                emit_attempt_failed_retry(
                                    ctx,
                                    chapter,
                                    chunk,
                                    attempt,
                                    max,
                                    STALL_RETRY_FEEDBACK,
                                );
                                feedback = Some(retry_feedback_preserving_reviews(
                                    &past_reviews,
                                    STALL_RETRY_FEEDBACK,
                                ));
                                continue 'attempts;
                            }
                            return commit_chunk_needs_review(
                            ctx,
                            chapter,
                            chunk,
                            &translated,
                            attempt,
                            format!(
                                "reviewer stalled on chunk {} after {max} attempts; committed without review",
                                chunk.index + 1
                            ),
                        )
                        .await;
                        }
                        ReviewerAttemptRun::Finished(Err(e)) => {
                            ctx.tx.send(AppEvent::Error {
                                context: format!("reviewer ch{chapter} chunk{}", chunk.index),
                                msg: e.to_string(),
                            });
                            if e.is_rate_limited() {
                                return Ok(abort_on_rate_limit(
                                    ctx, chapter, chunk, "reviewer", &e,
                                ));
                            }
                            if review_attempt < max {
                                ctx.tx.send(AppEvent::ChunkRetry {
                                    chapter,
                                    chunk: chunk.index,
                                    attempt: review_attempt,
                                    max,
                                    feedback: format!(
                                        "reviewer returned no verdict, retrying reviewer: {e}"
                                    ),
                                });
                                review_attempt += 1;
                                continue;
                            }
                            return commit_chunk_needs_review(
                            ctx,
                            chapter,
                            chunk,
                            &translated,
                            attempt,
                            format!(
                                "reviewer returned no verdict after {review_attempt} attempts; committed without review: {e}"
                            ),
                        )
                        .await;
                        }
                    }
                }
            }
        };
        wd.ping();
        acc.fold(&r_usage);
        note_served_tier(ctx, acc, &ctx.models.reviewer, &r_usage);
        ctx.tx.send(AppEvent::UsageUpdate {
            run: acc.run,
            chapter: acc.chapter,
        });

        let approved = review.approved() && audit_findings.is_empty();
        let fb_text = effective_feedback_text(&audit_findings, &review);
        ctx.tx.send(AppEvent::ReviewerReturned {
            chapter,
            chunk: chunk.index,
            attempt,
            verdict: if approved {
                ReviewVerdict::Approve
            } else {
                ReviewVerdict::Reject
            },
            feedback: if fb_text.is_empty() {
                None
            } else {
                Some(fb_text.clone())
            },
        });

        if approved {
            ctx.tx.send(AppEvent::ChunkStateChanged {
                chapter,
                chunk: chunk.index,
                state: ChunkState::Approved,
            });

            let bytes =
                translation::append_chunk(&ctx.ws, chapter, chunk.index as u32, &translated)
                    .await
                    .map_err(|e| anyhow::anyhow!("append chunk {} failed: {e}", chunk.index))?;

            ctx.tx.send(AppEvent::ChunkCommitted {
                chapter,
                chunk: chunk.index,
                bytes_written: bytes,
            });
            ctx.tx.send(AppEvent::ChunkStateChanged {
                chapter,
                chunk: chunk.index,
                state: ChunkState::Committed,
            });

            let mut spawned_lookahead = None;
            if lookahead.enabled
                && let Some(next) = next_chunk
            {
                let (input, scope_usage) = fresh_translator_input(
                    ctx,
                    chapter,
                    next,
                    Some(&chunk.text),
                    next_next_text,
                    pov.as_deref(),
                )
                .await;
                acc.fold(&scope_usage);
                match spawn_lookahead(ctx, chapter, next, input, owner) {
                    Ok(draft) => spawned_lookahead = Some(draft),
                    Err(error) => ctx.tx.send(AppEvent::Log {
                        level: LogLevel::Warn,
                        msg: format!(
                            "lookahead skipped · chapter {chapter} chunk {} · {error}",
                            next.index + 1
                        ),
                    }),
                }
            }

            // Metadata turns can exceed the stall window without streaming; ping
            // while they run so the watchdog only trips on a wedged turn.
            let orch = {
                let turn = run_orchestrator_metadata_turn(ctx, chapter, &out, &chunk.text);
                tokio::pin!(turn);
                loop {
                    tokio::select! {
                        biased;
                        r = &mut turn => break r,
                        _ = tokio::time::sleep(Duration::from_millis(120)) => {
                            wd.ping();
                            if (ctx.ctl.is_paused() || ctx.ctl.is_stopped())
                                && let Some(draft) = spawned_lookahead.take()
                            {
                                let reason = if ctx.ctl.is_stopped() {
                                    "the run stopped"
                                } else {
                                    "the run paused"
                                };
                                discard_prepared_lookahead(
                                    ctx,
                                    draft,
                                    acc,
                                    lookahead,
                                    reason,
                                )
                                .await;
                            }
                        },
                    }
                }
            };
            match orch {
                Ok((o_usage, n_tool_calls)) => {
                    acc.fold(&o_usage);
                    // A prefilter-skipped turn bills nothing: no tier note.
                    if o_usage.total_tokens > 0 {
                        note_served_tier(ctx, acc, &ctx.models.orchestrator, &o_usage);
                    }
                    acc.add_tool_calls(n_tool_calls as u32);
                    ctx.tx.send(AppEvent::UsageUpdate {
                        run: acc.run,
                        chapter: acc.chapter,
                    });
                }
                // Rate-limit exhaustion aborts the run; other metadata failures
                // stay best-effort so an approved chunk is never rolled back.
                Err(e) if error_is_rate_limited(&e) => {
                    return Ok(abort_on_rate_limit(ctx, chapter, chunk, "orchestrator", &e));
                }
                Err(e) => {
                    ctx.tx.send(AppEvent::Error {
                        context: format!("orchestrator ch{chapter} chunk{}", chunk.index),
                        msg: e.to_string(),
                    });
                }
            }

            *next_prepared = spawned_lookahead;

            return Ok(ChunkOutcome::Committed);
        }

        if attempt < max {
            emit_attempt_failed_retry(ctx, chapter, chunk, attempt, max, &fb_text);
            feedback = Some(combine_review_feedback(&past_reviews, &fb_text));
            past_reviews.push(fb_text);
        } else {
            let reason = if fb_text.is_empty() {
                "reviewer rejected after max attempts".to_string()
            } else {
                fb_text
            };
            // Register-hint rejections still carry translator discoveries:
            // persist them instead of dropping the chunk's new names.
            sync_lexicon_for_needs_review(ctx, acc, chapter, &out, &chunk.text, &translated).await;
            return commit_chunk_needs_review(ctx, chapter, chunk, &translated, max, reason).await;
        }
    }

    // Unreachable: the loop returns on approve, on the final rejection, and on a
    // terminal Translator/Reviewer error.
    anyhow::bail!(
        "chunk {} exhausted attempts without resolution",
        chunk.index
    )
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
async fn process_chunk(
    ctx: &PipelineCtx,
    chapter: u32,
    chunk: &Chunk,
    acc: &mut Acc,
    wd: &Watchdog,
    pov: &mut Option<String>,
    prev_chunk_text: Option<&str>,
) -> anyhow::Result<ChunkOutcome> {
    let mut lookahead = LookaheadState {
        enabled: false,
        pressure_failures: 0,
    };
    let mut next_prepared = None;
    let owner = LookaheadOwner::default();
    process_chunk_with_lookahead(
        ctx,
        chapter,
        chunk,
        acc,
        wd,
        pov,
        prev_chunk_text,
        None,
        None,
        None,
        &mut lookahead,
        &mut next_prepared,
        &owner,
    )
    .await
}

const REVIEW_FEEDBACK_HISTORY_LIMIT: usize = 3;

/// Package reviewer rejections as a retry contract. The latest verdict comes
/// first; recent history is capped so long retry loops do not drown the fix.
fn combine_review_feedback(past: &[String], latest: &str) -> String {
    let retry_no = past.len() + 2;
    let mut s = format!(
        "รอบถัดไปคือ retry #{retry_no}: คำแปลก่อนหน้าถูก Reviewer ตีกลับ ต้องแก้ทุกข้อด้านล่างก่อนส่ง JSON ใหม่\n\
         ห้ามแก้แบบเดาสุ่มหรือ rewrite จนเกิดข้อผิดพลาดใหม่ ให้แก้จุดที่ถูกตีกลับและรักษาส่วนที่ถูกต้องไว้\n\
         ตรวจ feedback กับ SOURCE_JP/REFERENCE ก่อนแก้: ถ้า feedback ระบุว่าจุดหนึ่งไม่ผิด ถูกแล้ว ใช้ได้ ไม่มีปัญหา หรือพอรับได้ ให้ถือจุดนั้นเป็น non-issue และแก้เฉพาะข้อ actionable ที่เหลือ\n\n\
         [ข้อที่ต้องแก้ล่าสุด]\n{}\n",
        latest.trim()
    );

    if retry_no >= 4 {
        s.push_str(
            "\nคำเตือน: ชังก์นี้ถูกตีกลับหลายรอบแล้ว ก่อนตอบให้ทำ self-check กับ SOURCE_JP ทีละบรรทัด โดยเฉพาะชื่อ สรรพนาม POV ผู้พูด คำศัพท์ และประโยคท้ายชังก์\n",
        );
    }

    if !past.is_empty() {
        s.push_str("\n[ประวัติ feedback ล่าสุด ห้ามทำผิดซ้ำ]\n");
        let start = past.len().saturating_sub(REVIEW_FEEDBACK_HISTORY_LIMIT);
        for (idx, fb) in past.iter().enumerate().skip(start) {
            s.push_str(&format!("[รอบที่ {}]\n{}\n\n", idx + 1, fb.trim()));
        }
    }
    s
}

fn retry_feedback_preserving_reviews(past_reviews: &[String], retry_reason: &str) -> String {
    let reason = retry_reason.trim();
    if past_reviews.is_empty() {
        return reason.to_string();
    }

    let mut s = format!(
        "รอบถัดไปต้องแก้ปัญหารอบล่าสุดและยังต้องทำตาม Reviewer feedback ที่ค้างอยู่ก่อนส่ง JSON ใหม่\n\n\
         [ปัญหารอบล่าสุด]\n{reason}\n\n\
         [Reviewer feedback ที่ยังต้องแก้ ห้ามทำผิดซ้ำ]\n\
         ตรวจ feedback กับ SOURCE_JP/REFERENCE ก่อนแก้: ส่วนที่บอกว่าไม่ผิด ถูกแล้ว ใช้ได้ ไม่มีปัญหา หรือพอรับได้ เป็น non-issue ไม่ต้องเปลี่ยนตามจุดนั้น\n"
    );
    let start = past_reviews
        .len()
        .saturating_sub(REVIEW_FEEDBACK_HISTORY_LIMIT);
    for (idx, fb) in past_reviews.iter().enumerate().skip(start) {
        s.push_str(&format!("[รอบที่ {}]\n{}\n\n", idx + 1, fb.trim()));
    }
    s
}

/// Emit the per-attempt "rejected, will retry" event pair the UI renders when an
/// attempt fails — either a reviewer rejection or a transient hard error — and at
/// least one more attempt remains.
fn emit_attempt_failed_retry(
    ctx: &PipelineCtx,
    chapter: u32,
    chunk: &Chunk,
    attempt: u32,
    max: u32,
    feedback: &str,
) {
    ctx.tx.send(AppEvent::ChunkStateChanged {
        chapter,
        chunk: chunk.index,
        state: ChunkState::Rejected,
    });
    ctx.tx.send(AppEvent::ChunkRetry {
        chapter,
        chunk: chunk.index,
        attempt,
        max,
        feedback: feedback.to_string(),
    });
}

/// Abort the run when an agent exhausted its rate-limit retry budget. Translator
/// and Reviewer paths call this *before* writing; Orchestrator may have already
/// committed the approved chunk and only stops further work.
fn abort_on_rate_limit(
    ctx: &PipelineCtx,
    chapter: u32,
    chunk: &Chunk,
    agent: &str,
    err: &impl std::fmt::Display,
) -> ChunkOutcome {
    let reason = format!(
        "{agent} rate limited on chapter {chapter} chunk {} after retries — aborting run: {err}",
        chunk.index + 1
    );
    ctx.tx.send(AppEvent::Log {
        level: LogLevel::Error,
        msg: reason.clone(),
    });
    ChunkOutcome::Aborted { reason }
}

fn error_is_rate_limited(err: &anyhow::Error) -> bool {
    err.chain().any(|cause| {
        cause
            .downcast_ref::<crate::llm::client::LlmError>()
            .is_some_and(crate::llm::client::LlmError::is_rate_limited)
            || cause.to_string().contains("rate limited")
    })
}

/// Commit a chunk's best-available translation flagged for manual review, emitting
/// the same event sequence whether we got here by exhausting review rejections or
/// by hitting a transient Translator/Reviewer error we couldn't recover from. The
/// `[REVIEW NEEDED]` banner lets a human find and fix this one spot later; the
/// Orchestrator metadata turn is deliberately SKIPPED so an unreviewed translation
/// can't pollute the glossary/character roster.
async fn commit_chunk_needs_review(
    ctx: &PipelineCtx,
    chapter: u32,
    chunk: &Chunk,
    translated: &str,
    attempts: u32,
    reason: String,
) -> anyhow::Result<ChunkOutcome> {
    let bytes = translation::append_chunk_needs_review(
        &ctx.ws,
        chapter,
        chunk.index as u32,
        translated,
        attempts,
        ctx.target_language,
    )
    .await
    .map_err(|e| anyhow::anyhow!("append needs-review chunk {} failed: {e}", chunk.index))?;

    // The banner in the chapter file stays reason-free; the detail goes to the
    // sidecar (QA/Reader) and the Activity Log (ChunkNeedsReview below).
    if let Err(e) = translation::write_review_reason(&ctx.ws, chapter, chunk.index as u32, &reason)
    {
        ctx.tx.send(crate::model::AppEvent::Log {
            level: crate::model::LogLevel::Warn,
            msg: format!("review-reason sidecar write failed: {e}"),
        });
    }

    ctx.tx.send(AppEvent::ChunkStateChanged {
        chapter,
        chunk: chunk.index,
        state: ChunkState::NeedsReview,
    });
    // Count it as committed (it IS on disk) so the chapter's chunk progress reads
    // as fully written.
    ctx.tx.send(AppEvent::ChunkCommitted {
        chapter,
        chunk: chunk.index,
        bytes_written: bytes,
    });
    ctx.tx.send(AppEvent::ChunkNeedsReview {
        chapter,
        chunk: chunk.index,
        attempts,
        reason,
        salvaged: !translated.trim().is_empty(),
    });

    Ok(ChunkOutcome::NeedsReview)
}

fn controlled_terms_for_orchestrator(ws: &Workspace, out: &TranslatorOut) -> Vec<GlossaryTerm> {
    if out.new_terms.is_empty() {
        return Vec::new();
    }

    let mut terms: Vec<GlossaryTerm> = glossary::load(ws)
        .into_iter()
        .filter(glossary::blocks_automatic_update)
        .collect();

    // Prioritize controlled terms that resemble this chunk's reported discoveries,
    // then include a bounded fallback list so the Orchestrator can still reason
    // about nearby terminology without ballooning the prompt.
    terms.sort_by_key(|t| !controlled_term_matches_discovery(t, out));
    terms.truncate(MAX_PROTECTED_TERMS_FOR_ORCH);
    terms
}

fn controlled_term_matches_discovery(term: &GlossaryTerm, out: &TranslatorOut) -> bool {
    let jp = term.jp_term.trim();
    let translated = term.translated_term.trim();
    out.new_terms.iter().any(|new| {
        let new_jp = new.jp_term.trim();
        let new_translation = new.translated_term.trim();
        (!jp.is_empty() && !new_jp.is_empty() && (jp.contains(new_jp) || new_jp.contains(jp)))
            || (!translated.is_empty()
                && !new_translation.is_empty()
                && (translated.contains(new_translation) || new_translation.contains(translated)))
    })
}

/// Run the Orchestrator metadata turn for a just-approved chunk: a single tool
/// loop that lets the Orchestrator persist new characters / terms / continuity
/// notes and advance the volume recap through the backend tools.
/// Name candidates in a raw chunk: Latin words starting uppercase (plus
/// apostrophe/genitive tails) and katakana runs. Used to skip an Orchestrator
/// metadata turn when the chunk surfaced nothing new.
fn proper_noun_candidates(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    // Katakana runs: the proper-noun signal in Japanese-source text. CJK
    // scripts have no case, so a shared "alphabetic" run would glue a whole
    // sentence together — scan katakana separately.
    let mut cur = String::new();
    for ch in text.chars() {
        if ('\u{30A1}'..='\u{30F6}').contains(&ch) || ch == '\u{30FC}' {
            cur.push(ch);
        } else if cur.chars().count() >= 2 {
            out.push(std::mem::take(&mut cur));
        } else {
            cur.clear();
        }
    }
    if cur.chars().count() >= 2 {
        out.push(cur);
    }
    // Capitalized Latin words (names in English/German-source text, including
    // genitives like "Klein's"). A sentence-initial capitalized word is only a
    // name candidate when it repeats in the chapter text or sits directly next
    // to a speech verb ("Klein said") — a lone sentence-initial "The"/"Klein"
    // is capitalization noise, not a name. Mid-sentence capitalized tokens
    // still count as before, and katakana runs above are untouched.
    let mut span_start: Option<usize> = None;
    let mut spans: Vec<(usize, &str)> = Vec::new();
    for (i, ch) in text.char_indices() {
        let keep = ch.is_ascii_alphanumeric() || ch == '\'' || ch == '\u{2019}' || ch == '-';
        if keep {
            if span_start.is_none() {
                span_start = Some(i);
            }
        } else if let Some(s) = span_start.take() {
            spans.push((s, &text[s..i]));
        }
    }
    if let Some(s) = span_start {
        spans.push((s, &text[s..]));
    }
    let mut freq: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for (_, token) in &spans {
        let token = token.trim_matches(|c| c == '\'' || c == '\u{2019}' || c == '-');
        *freq.entry(token).or_insert(0) += 1;
    }
    for (idx, (start, token)) in spans.iter().enumerate() {
        let token = token.trim_matches(|c| c == '\'' || c == '\u{2019}' || c == '-');
        if token.len() < 2
            || !token
                .chars()
                .next()
                .is_some_and(|first| first.is_ascii_uppercase())
        {
            continue;
        }
        if !is_sentence_initial(text, *start) {
            out.push(token.to_string());
            continue;
        }
        if is_sentence_noise(token) {
            continue;
        }
        // shortcut: a repeated or speech-verb-adjacent sentence starter is a
        // speaker name; a one-off starter is capitalization noise.
        let repeated = freq.get(token).is_some_and(|&n| n >= 2);
        let next_to_speech = (idx > 0
            && spans
                .get(idx - 1)
                .is_some_and(|(_, t)| is_speech_verb(t.trim_matches(|c| c == '\'' || c == '\u{2019}' || c == '-'))))
            || spans
                .get(idx + 1)
                .is_some_and(|(_, t)| is_speech_verb(t.trim_matches(|c| c == '\'' || c == '\u{2019}' || c == '-')));

        if repeated || next_to_speech {
            out.push(token.to_string());
        }
    }
    // Title-led phrases (`Miss Justice`, `Mr. Hanged Man`) are one
    // candidate; the bare trailing word must not seed the Orchestrator alone.
    out.extend(entity_candidates::title_collocations(text));
    entity_candidates::suppress_bare_title_words(text, &mut out);
    out
}

/// True when the token at `token_start` opens a sentence: start of text or
/// right after a sentence-terminal mark. Closing quotes/brackets and
/// whitespace are skipped looking back, so `." He` still counts as fresh.
fn is_sentence_initial(text: &str, token_start: usize) -> bool {
    for ch in text[..token_start].chars().rev() {
        if ch.is_whitespace()
            || matches!(
                ch,
                '"' | '\''
                    | '\u{2018}'
                    | '\u{2019}'
                    | '\u{201C}'
                    | '\u{201D}'
                    | '\u{00AB}'
                    | '\u{00BB}'
                    | '('
                    | ')'
                    | '['
                    | ']'
                    | '「'
                    | '『'
            )
        {
            continue;
        }
        return matches!(ch, '.' | '!' | '?' | '\u{2026}' | '。' | '？' | '！' | ':');
    }
    true
}

/// Closed-class English words that capitalize at a sentence start but never
/// name anyone: articles, pronouns, demonstratives and the like. Deliberately
/// excludes name-shaped words ("Will", "Mark", "Rose", ...) even where they
/// double as verbs or nouns. Compared case-insensitively after stripping an
/// English genitive tail ("He's" counts as "he").
fn is_sentence_noise(token: &str) -> bool {
    let lower = token.to_lowercase();
    let base = lower
        .strip_suffix("'s")
        .or_else(|| lower.strip_suffix("’s"))
        .unwrap_or(&lower);
    matches!(
        base,
        "a" | "an"
            | "the" | "i"
            | "you"
            | "he"
            | "she"
            | "it"
            | "we"
            | "they" | "me"
            | "him"
            | "her"
            | "us"
            | "them" | "my"
            | "your"
            | "his"
            | "its"
            | "our"
            | "their" | "mine"
            | "yours"
            | "hers"
            | "ours"
            | "theirs" | "this"
            | "that"
            | "these"
            | "those" | "who"
            | "whom"
            | "whose"
            | "which"
            | "what" | "and"
            | "but"
            | "or"
            | "nor"
            | "so"
            | "yet"
            | "for" | "if" | "after" | "before"
            | "then"
            | "than"
            | "when"
            | "where"
            | "while" | "because"
            | "since"
            | "until"
            | "although"
            | "though" | "however"
            | "therefore"
            | "thus"
            | "hence" | "also"
            | "just"
            | "even"
            | "still"
            | "already" | "now"
            | "here"
            | "there" | "well"
            | "yes"
            | "no" | "not"
            | "never"
            | "always"
            | "often"
            | "sometimes"
            | "usually" | "suddenly" | "today"
            | "tonight"
            | "yesterday"
            | "tomorrow" | "once"
            | "meanwhile"
            | "moreover"
            | "furthermore" | "instead"
            | "otherwise" | "indeed"
            | "perhaps"
            | "maybe" | "oh"
            | "ah"
            | "hey"
            | "hello"
            | "hi"
            | "please"
    )
}

/// Dialogue verbs: a sentence-initial capitalized word directly next to one
/// is a speaker name ("Klein said"), not capitalization noise.
fn is_speech_verb(token: &str) -> bool {
    matches!(
        token.to_lowercase().as_str(),
        "said"
            | "asked"
            | "replied"
            | "whispered"
            | "shouted"
            | "sagte"
            | "fragte"
            | "flüsterte"
            | "antwortete"
    )
}
/// True when every proper-noun candidate in the chunk already matches a known
/// glossary term or character (case-insensitive, inflection-tolerant), so an
/// Orchestrator turn would only restate the index.
fn chunk_proper_nouns_covered(ws: &Workspace, text: &str) -> bool {
    let candidates = proper_noun_candidates(text);
    if candidates.is_empty() {
        return true;
    }
    let mut known: Vec<String> = Vec::new();
    for t in glossary::load(ws) {
        known.push(t.jp_term.clone());
    }
    for c in characters::load(ws) {
        known.push(c.jp_name.clone());
        known.extend(c.aliases.iter().cloned());
    }
    let known: Vec<String> = known
        .iter()
        .map(|k| k.trim().to_lowercase())
        .filter(|k| !k.is_empty())
        .collect();
    candidates.iter().all(|cand| {
        let cand_lower = cand.to_lowercase();
        known.iter().any(|k| term_in_chunk(&cand_lower, k))
    })
}

/// Chapter pre-sync (parallel phase 1): a local proper-noun prefilter over the
/// whole chapter decides before any call is spent. All names already indexed
/// means 0 calls; otherwise exactly 1 bundled Orchestrator call seeds the
/// chapter's characters/terms, its tools running sequentially to keep file
/// writes ordered. Glossary/character files land on disk before the chunk
/// phase. Best-effort: a failed seed only logs, the per-chunk turns catch up.
/// Outcome of one chapter pre-sync. `spent` is false when the local prefilter
/// already covered every name (0 calls) or the seed was skipped/failed.
struct PresyncOutcome {
    chapter: u32,
    spent: bool,
    usage: Usage,
}

async fn run_chapter_presync(ctx: &PipelineCtx, acc: &mut Acc, chapter: u32, raw: &str) {
    let outcome = run_chapter_presync_inner(ctx, chapter, raw).await;
    fold_presync_outcome(ctx, acc, outcome);
}

/// Fold a finished pre-sync into the run total. Pre-sync spend is the run's
/// cost, never a chapter meter's (like the prepass): only `run` grows, so a
/// background pre-sync folds the same whether its chapter still matches.
fn fold_presync_outcome(ctx: &PipelineCtx, acc: &mut Acc, outcome: PresyncOutcome) {
    if !outcome.spent {
        return;
    }
    acc.run.add(&stats_from_usage(&outcome.usage));
    note_served_tier(ctx, acc, &ctx.models.orchestrator, &outcome.usage);
    ctx.tx.send(AppEvent::UsageUpdate {
        run: acc.run,
        chapter: acc.chapter,
    });
}

/// While chapter N drains its pool, warm chapter N+1 in the background
/// (prefilter + ChapterPreSync) on a cloned ctx — never N's live `&mut Acc`.
/// N+1's foreground prefilter then usually finds 0 calls, and the bundled
/// call's usage folds into `acc` when N+1 starts. Spawned once at drain start:
/// the pool join dominates the chapter's wall time, so a finer threshold
/// would save little. Returns `None` when there is no next chapter to warm.
fn spawn_next_chapter_presync(
    ctx: &PipelineCtx,
    current: u32,
) -> Option<tokio::task::JoinHandle<PresyncOutcome>> {
    if ctx.cfg.orchestrator_mode != crate::model::OrchestratorMode::ChapterPreSync
        || ctx.ctl.is_stopped()
    {
        return None;
    }
    let vol = ctx.vol_number();
    let (_, pending) = ctx.queue.snapshot();
    let next = pending
        .into_iter()
        .find(|(v, c)| *v == vol && *c != current)
        .map(|(_, c)| c)?;
    let task_ctx = ctx.clone();
    Some(tokio::spawn(async move {
        let idle = || PresyncOutcome {
            chapter: next,
            spent: false,
            usage: Usage::default(),
        };
        if task_ctx.ctl.is_stopped() {
            return idle();
        }
        let raw_path = task_ctx.ws.raw(next);
        let raw = match tokio::fs::read_to_string(&raw_path).await {
            Ok(raw) => raw,
            Err(e) => {
                task_ctx.tx.send(AppEvent::Log {
                    level: LogLevel::Warn,
                    msg: format!("chapter {next}: background pre-sync skipped: {e}"),
                });
                return idle();
            }
        };
        if raw.trim().is_empty() || cleanse::is_image_only(&raw) {
            return idle();
        }
        run_chapter_presync_inner(&task_ctx, next, &raw).await
    }))
}

async fn run_chapter_presync_inner(
    ctx: &PipelineCtx,
    chapter: u32,
    raw: &str,
) -> PresyncOutcome {
    let idle = || PresyncOutcome {
        chapter,
        spent: false,
        usage: Usage::default(),
    };
    if ctx.ctl.is_stopped() {
        return idle();
    }
    if chunk_proper_nouns_covered(&ctx.ws, raw) {
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Info,
            msg: format!("chapter {chapter}: pre-sync: all names already indexed - 0 calls"),
        });
        return idle();
    }
    let orch_client = match ctx.client_for(&ctx.models.orchestrator) {
        Ok(c) => c,
        Err(e) => {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!("chapter {chapter}: pre-sync skipped: {e}"),
            });
            return idle();
        }
    };
    const PRESYNC_SOURCE_CAP: usize = 8000;
    let excerpt: String = raw.chars().take(PRESYNC_SOURCE_CAP).collect();
    let truncated = raw.chars().count() > PRESYNC_SOURCE_CAP;
    let user = format!(
        "Chapter {chapter} - pre-translation seeding. Read the source below and persist any NEW characters or terminology via your tools BEFORE translation begins. Existing roster: trust GLOSSARY.md / CHARACTERS.md on disk. If everything is already indexed, stop without calling tools.{}\n<<CHAPTER_SOURCE_JP>>\n{excerpt}\n<<END_CHAPTER_SOURCE_JP>>",
        if truncated { " (source truncated to head excerpt)" } else { "" },
    );
    let tools: Vec<Tool> = match serde_json::from_value(orchestrator_tools()) {
        Ok(t) => t,
        Err(e) => {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!("chapter {chapter}: pre-sync skipped: {e}"),
            });
            return idle();
        }
    };
    let req = ChatRequest {
        model: ctx.models.orchestrator.model.clone(),
        messages: vec![
            Message::system(with_style_bible_block(
                &orchestrator_system_for_source(ctx.target_language, ctx.source_language),
                &style_block_for(&ctx.ws, ctx.target_language),
                &bible_for(ctx),
            )),
            Message::user(user),
        ],
        temperature: Some(0.2),
        tools: Some(tools),
        reasoning: ctx.models.orchestrator.reasoning_param(),
        ..ChatRequest::default()
    };
    let executor = WorkspaceTools::new(
        ctx.ws.root.clone(),
        ctx.vol_number(),
        ctx.tx.clone(),
        chapter,
        ctx.system_one(),
    );
    // Cap: 2 rounds / 45 s. Round 1 batches upserts, round 2 optionally
    // advances the recap, then hard break. A capped pre-sync aborts cleanly
    // (no chapter reset) and the per-chunk turns catch up.
    let capped = tokio::time::timeout(
        std::time::Duration::from_secs(PRESYNC_TIMEOUT_SECS),
        run_tool_loop(orch_client.as_ref(), req, &executor, presync_tool_rounds()),
    )
    .await;
    match capped {
        Ok(Ok(outcome)) => {
            let mut usage = outcome.usage;
            usage.add(&executor.take_judgement_usage());
            let tool_calls = outcome.tool_calls;
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Info,
                msg: format!(
                    "chapter {chapter}: pre-sync: 1 bundled call, {tool_calls} tool call(s)"
                ),
            });
            PresyncOutcome {
                chapter,
                spent: true,
                usage,
            }
        }
        Ok(Err(e)) => {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!("chapter {chapter}: pre-sync failed ({e}); per-chunk turns catch up"),
            });
            idle()
        }
        Err(_) => {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!(
                    "chapter {chapter}: pre-sync: capped after 2 rounds/45s, continuing to translation"
                ),
            });
            idle()
        }
    }
}

/// Best-effort lexicon sync for needs-review chunks. A chunk rejected over a
/// light register hint (Sie/Du mix) still carries a usable translation with
/// the translator's discoveries, so the bundled metadata turn still runs and
/// new names reach CHARACTERS.md/GLOSSARY.md. Empty/aborted chunks skip the
/// turn entirely so no LLM call is wasted. Failures never fail the chunk —
/// its needs-review outcome stands either way.
async fn sync_lexicon_for_needs_review(
    ctx: &PipelineCtx,
    acc: &mut Acc,
    chapter: u32,
    out: &TranslatorOut,
    chunk_text: &str,
    translated: &str,
) {
    if translated.trim().is_empty() {
        return;
    }
    match run_orchestrator_metadata_turn(ctx, chapter, out, chunk_text).await {
        Ok((o_usage, _)) => {
            acc.fold(&o_usage);
        }
        Err(e) => {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!("lexicon sync skipped for needs-review ch{chapter} chunk: {e}"),
            });
        }
    }
}

async fn run_orchestrator_metadata_turn(
    ctx: &PipelineCtx,
    chapter: u32,
    out: &TranslatorOut,
    chunk_text: &str,
) -> anyhow::Result<(Usage, usize)> {
    // Local prefilter before the paid call: no discoveries and every name-like
    // token already indexed means the turn could only restate the index.
    if out.new_characters.is_empty()
        && out.new_terms.is_empty()
        && out.continuity_notes.is_empty()
        && chunk_proper_nouns_covered(&ctx.ws, chunk_text)
    {
        return Ok((Usage::default(), 0));
    }
    let controlled_terms = target_glossary_terms(
        controlled_terms_for_orchestrator(&ctx.ws, out),
        ctx.target_language,
    );
    let user = build_orchestrator_metadata_msg(chapter, out, &controlled_terms);

    let tools: Vec<Tool> = serde_json::from_value(orchestrator_tools())
        .map_err(|e| anyhow::anyhow!("failed to build orchestrator tools: {e}"))?;

    // tools present + tool_choice unset => OpenRouter defaults to "auto".
    // Leaving tool_choice at its Default avoids coupling to its exact field type.
    let req = ChatRequest {
        model: ctx.models.orchestrator.model.clone(),
        messages: vec![
            Message::system(with_style_bible_block(
                &orchestrator_system_for_source(ctx.target_language, ctx.source_language),
                &style_block_for(&ctx.ws, ctx.target_language),
                &bible_for(ctx),
            )),
            Message::user(user),
        ],
        temperature: Some(0.2),
        tools: Some(tools),
        reasoning: ctx.models.orchestrator.reasoning_param(),
        ..ChatRequest::default()
    };

    let executor = WorkspaceTools::new(
        ctx.ws.root.clone(),
        ctx.vol_number(),
        ctx.tx.clone(),
        chapter,
        ctx.system_one(),
    );

    let orch_client = ctx.client_for(&ctx.models.orchestrator)?;
    // Cap: 2 rounds per chapter — round 1 batches upsert_glossary /
    // upsert_character calls, round 2 optionally advances the recap via
    // update_volume_recap, then the tool loop hard-breaks.
    let outcome = run_tool_loop(
        orch_client.as_ref(),
        req,
        &executor,
        metadata_tool_rounds(),
    )
    .await
    .map_err(|e| anyhow::anyhow!("orchestrator tool loop failed: {e}"))?;

    // A tool may have asked System One to align a character. That spend has no
    // accumulator of its own down there, so it rides back with the turn's.
    let mut usage = outcome.usage;
    usage.add(&executor.take_judgement_usage());
    Ok((usage, outcome.tool_calls))
}

/// Run the whole-chapter coherence sweep over the assembled Thai and persist any
/// warning/conflict findings as continuity notes (surfaced in the QA inbox).
/// Best-effort: a failed sweep logs and returns without affecting the outcome. A
/// keep-alive pings the watchdog so this non-streaming call can't read as a stall.
async fn run_coherence_sweep(
    ctx: &PipelineCtx,
    chapter: u32,
    raw: &str,
    acc: &mut Acc,
    wd: &Watchdog,
) {
    let assembled = translation::read_translated(&ctx.ws, chapter).await;
    let translated = strip_translation_markers(&assembled);
    if translated.trim().is_empty() {
        return;
    }
    // Scope the reference bundle to the whole chapter source so every character and
    // term the chapter uses is available to the auditor.
    let (reference_ctx, scope_usage) = build_scoped_reference_ctx(
        &ctx.ws,
        raw,
        None,
        ctx.target_language,
        ctx.system_one().as_ref(),
        Some(&ctx.tx),
    )
    .await;
    acc.fold(&scope_usage);

    let coherence_client = match ctx.client_for(&ctx.models.reviewer) {
        Ok(c) => c,
        Err(e) => {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!("coherence sweep skipped: {e}"),
            });
            return;
        }
    };
    wd.ping();
    let result = {
        let fut = coherence::coherence_sweep(
            coherence_client.as_ref(),
            &ctx.models.reviewer,
            &translated,
            &reference_ctx,
            ctx.target_language,
        );
        tokio::pin!(fut);
        loop {
            tokio::select! {
                biased;
                r = &mut fut => break r,
                _ = tokio::time::sleep(Duration::from_millis(500)) => wd.ping(),
            }
        }
    };
    wd.ping();

    let (out, usage, truncated) = match result {
        Ok(v) => v,
        Err(e) => {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!("coherence sweep failed for chapter {chapter}: {e}"),
            });
            return;
        }
    };
    acc.fold(&usage);
    note_served_tier(ctx, acc, &ctx.models.reviewer, &usage);
    ctx.tx.send(AppEvent::UsageUpdate {
        run: acc.run,
        chapter: acc.chapter,
    });
    if truncated {
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Info,
            msg: format!(
                "coherence sweep for chapter {chapter} examined the first {} chars (chapter exceeds the cap)",
                coherence::MAX_CHAPTER_CHARS
            ),
        });
    }

    let mut recorded = 0usize;
    for issue in &out.issues {
        // info-level notes are intentionally not persisted (the QA inbox skips them);
        // surface only actionable drift.
        let severity = issue.severity.trim().to_lowercase();
        if severity != "warning" && severity != "conflict" {
            continue;
        }
        let note_text = issue.note.trim();
        if note_text.is_empty() {
            continue;
        }
        let _ = volume::add_note(
            &ctx.ws,
            ContinuityNote {
                chapter: Some(chapter),
                severity: severity.clone(),
                kind: Some("coherence".to_string()),
                note: note_text.to_string(),
            },
        );
        ctx.tx.send(AppEvent::ContinuityFlag {
            chapter,
            severity: severity.clone(),
            kind: "coherence".to_string(),
            note: note_text.to_string(),
        });
        recorded += 1;

        // Pin a named drift only when one correct form is clear.
        if let Some(msg) = reconcile_coherence_issue(&ctx.ws, issue) {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Info,
                msg: format!("coherence sweep: chapter {chapter} {msg}"),
            });
        }
    }
    if recorded > 0 {
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Warn,
            msg: format!(
                "coherence sweep: chapter {chapter} flagged {recorded} cross-chunk issue(s) for review"
            ),
        });
    }
}

/// Pin a named drift without creating characters or overwriting protected terms.
/// Returns a short log message when a roster entry changed.
fn reconcile_coherence_issue(ws: &Workspace, issue: &coherence::CoherenceIssue) -> Option<String> {
    let sev = issue.severity.trim().to_lowercase();
    if sev != "warning" && sev != "conflict" {
        return None;
    }
    let jp = issue.resolve_jp.trim();
    let translated = issue.resolve_canonical_translation.trim();
    if jp.is_empty() || translated.is_empty() {
        return None;
    }
    match issue.resolve_kind.trim() {
        "term" => {
            let term = GlossaryTerm {
                jp_term: jp.to_string(),
                translated_term: translated.to_string(),
                romaji: None,
                category: None,
                gloss: Some("canonical rendering pinned by the coherence sweep".to_string()),
                policy: Some(crate::model::TermPolicy::Preferred),
                forbidden_translations: Vec::new(),
                context_rule: None,
                protected: None,
                do_not_translate: None,
                first_seen_chapter: None,
            };
            match glossary::upsert_from_orchestrator(ws, term) {
                Ok(glossary::GlossaryUpsertOutcome::Protected { .. }) | Err(_) => None,
                Ok(_) => Some(format!("pinned term {jp} → {translated} (preferred)")),
            }
        }
        "character" => {
            let existing = characters::get(ws, Some(jp), None)
                .into_iter()
                .find(|c| character_matches_surface(c, jp))?;
            if existing.translated_name.trim() == translated {
                return None;
            }
            Some(format!(
                "kept character {jp} → {} unchanged; suggested {translated} left as a note",
                existing.translated_name.trim()
            ))
        }
        _ => None,
    }
}

/// JP name or alias match.
fn character_matches_surface(c: &crate::model::Character, jp: &str) -> bool {
    let jp = jp.trim();
    c.jp_name.trim() == jp || c.aliases.iter().any(|a| a.trim() == jp)
}

/// Strip honya bookkeeping (chunk-index comments, the review-needed marker/banner)
/// from an assembled translated file so the coherence auditor sees only prose.
fn strip_translation_markers(text: &str) -> String {
    translation::export_prose(text)
}
// ---------------------------------------------------------------------------
// Parallel chapter translation (spec S4): worker pool with ordered commit.
// The legacy serial loop above stays for `ReviewMode::Always`; the pool below
// serves `GuardFallback` (default) and `GuardOnly`.

/// Guard bounds for the parallel single-pass path.
const PARALLEL_GUARD_MIN_RATIO: f64 = 0.85;
const PARALLEL_GUARD_MAX_RATIO: f64 = 1.45;
/// The length-ratio guard only applies to chunks with enough source text to
/// judge; one-liners vary too much for a ratio to mean anything.
const PARALLEL_GUARD_RATIO_MIN_CHARS: usize = 50;

/// Phase-stable inputs the parallel workers read through a shared lock. The
/// glossary and character files are warm (pre-sync ran) and untouched while
/// workers translate, so workers can read the rest straight from disk.
#[derive(Clone, Default)]
struct ParallelSnapshot {
    previous_translation: Vec<String>,
}

/// One worker's verdict for exactly one chunk.
struct ParallelChunkResult {
    chunk: Chunk,
    /// Approved translation (`None` when nothing usable came back).
    out: Option<TranslatorOut>,
    usage: Usage,
    translator_model: AgentModel,
    guard_errors: Vec<String>,
    /// Fatal worker-side failure (missing key, transport): aborts the chapter.
    aborted: Option<String>,
}
// PARALLEL-2
/// Deterministic post-pass over one translated chunk: mechanical audit rules,
/// length ratio, leftover prompt/file blocks, and address consistency. Returns
/// the failure list (empty means PASS). Never calls a model.
fn guard_parallel_translation(
    ws: &Workspace,
    target: TargetLanguage,
    source: &str,
    translated: &str,
) -> Vec<String> {
    let terms = glossary_terms_for_chunk(ws, source, MAX_GLOSSARY_IN_CTX);
    let mut errors = audit::audit_translation_mechanical(target, source, translated, &terms);
    if target == TargetLanguage::German {
        // The stem verdict supersedes the audit's exact-substring complaints
        // for the same terms: an inflected form must not read as a violation,
        // while a genuinely absent stem fails with the term list for repair.
        errors.retain(|e| !e.starts_with("hard-locked glossary term"));
        let missing = missing_glossary_stems(translated, &terms);
        if !missing.is_empty() {
            errors.push(format!(
                "missing glossary stem(s) in translated_text (inflected forms are fine): {}; use the listed rendering(s)",
                missing.join(", ")
            ));
        }
    }
    // Exact paragraph mapping first: one source paragraph in, one out. A
    // dropped or merged paragraph is an omission no ratio can excuse, and
    // block counting never fuzzy-matches.
    let (source_paras, translated_paras) = (
        paragraph_block_count(source),
        paragraph_block_count(translated),
    );
    if source_paras != translated_paras {
        errors.push(format!(
            "paragraph count {translated_paras} != source {source_paras}: translate every paragraph exactly once, no merging, no splitting"
        ));
    }
    for marker in ["[REVIEW NEEDED]", "<!-- honya:", "REVIEWER_FEEDBACK", "SOURCE_WINDOW"] {
        if translated.contains(marker) {
            errors.push(format!("remove leftover block `{marker}` from translated_text"));
        }
    }
    if target == TargetLanguage::German && german_address_mix(translated) {
        errors.push(
            "mixed formal/informal address (Sie vs du): pick one for the whole chunk".to_string(),
        );
    }
    // Fuzzy length ratio runs last: a chunk with an exact shape match is
    // never failed by approximate bounds alone.
    if source.chars().count() >= PARALLEL_GUARD_RATIO_MIN_CHARS {
        let ratio = translated.chars().count().max(1) as f64 / source.chars().count().max(1) as f64;
        if !(PARALLEL_GUARD_MIN_RATIO..=PARALLEL_GUARD_MAX_RATIO).contains(&ratio) {
            errors.push(format!(
                "length ratio {ratio:.2} outside 0.85-1.45: translate fully, no summary, no padding"
            ));
        }
    }
    errors
}

/// Blank-line paragraph blocks in a chunk; a lone trailing newline is not a
/// paragraph. Exact by construction — the guard's first check.
fn paragraph_block_count(text: &str) -> usize {
    let mut count = 0;
    let mut in_block = false;
    for line in text.split('\n') {
        if line.trim().is_empty() {
            in_block = false;
        } else if !in_block {
            count += 1;
            in_block = true;
        }
    }
    count
}

/// Blank-line paragraph blocks as slices (same splitting as
/// `paragraph_block_count`, trimmed and non-empty).
fn paragraph_blocks(text: &str) -> Vec<&str> {
    let mut blocks = Vec::new();
    let mut start: Option<usize> = None;
    let mut offset = 0usize;
    for line in text.split('\n') {
        if line.trim().is_empty() {
            if let Some(s) = start.take() {
                let block = text[s..offset].trim();
                if !block.is_empty() {
                    blocks.push(block);
                }
            }
        } else if start.is_none() {
            start = Some(offset);
        }
        offset += line.len() + 1;
    }
    if let Some(s) = start {
        let block = text[s..].trim();
        if !block.is_empty() {
            blocks.push(block);
        }
    }
    blocks.retain(|b| !b.is_empty());
    blocks
}

/// Every `` `literal` `` span in a guard error string, without the backticks.
fn backtick_literals(s: &str) -> Vec<&str> {
    let mut lits = Vec::new();
    let mut rest = s;
    while let Some(open) = rest.find('`') {
        let after = &rest[open + 1..];
        match after.find('`') {
            Some(close) => {
                lits.push(&after[..close]);
                rest = &after[close + 1..];
            }
            None => break,
        }
    }
    lits
}

/// Localize guard errors to a single draft paragraph for span repair.
/// Leftover-marker/tag errors name literal text: the single draft paragraph
/// containing it wins. Missing-stem errors name source terms instead: all
/// named JP terms must sit in one source paragraph whose same-index draft
/// paragraph is the span (block counts must match). Anything chunk-wide
/// (ratio, address mix, counts) or spanning paragraphs yields `None` and the
/// caller keeps the full-draft repair.
fn span_repair_target(source: &str, draft: &str, errors: &[String]) -> Option<usize> {
    let dst = paragraph_blocks(draft);
    if dst.len() < 2 || errors.is_empty() {
        return None;
    }
    let src = paragraph_blocks(source);
    let mut target: Option<usize> = None;
    for e in errors {
        let idx = if e.starts_with("missing glossary stem(s)") {
            if src.len() != dst.len() {
                return None;
            }
            let lits = backtick_literals(e);
            if lits.is_empty() {
                return None;
            }
            let mut idx: Option<usize> = None;
            // Missing entries render as "`jp` → `expected`": even positions
            // are the source-side terms.
            for lit in lits.iter().step_by(2) {
                let mut hits = src
                    .iter()
                    .enumerate()
                    .filter(|(_, b)| b.contains(lit))
                    .map(|(i, _)| i);
                match (hits.next(), hits.next()) {
                    (Some(i), None) if i < dst.len() => {
                        idx = Some(match idx {
                            Some(p) if p == i => p,
                            Some(_) => return None,
                            None => i,
                        });
                    }
                    _ => return None,
                }
            }
            idx
        } else {
            let lits = backtick_literals(e);
            if lits.is_empty() {
                return None;
            }
            let mut idx: Option<usize> = None;
            for (i, b) in dst.iter().enumerate() {
                if lits.iter().any(|lit| b.contains(lit)) {
                    idx = Some(match idx {
                        Some(_) => return None,
                        None => i,
                    });
                }
            }
            idx
        };
        match target {
            Some(p) if p == idx? => {}
            Some(_) => return None,
            None => target = Some(idx?),
        }
    }
    target
}

/// TEIL 3: narrowed span-repair plan for dialogue-register violations.
/// `paras` carries ONLY [source p_idx-1 (when it exists), source p_idx,
/// draft p_idx]; `failing` indexes the draft paragraph inside that window
/// and `p_idx` its index inside the real draft.
struct DialogueSpanPlan {
    paras: Vec<String>,
    failing: usize,
    p_idx: usize,
    finding: String,
}

/// Build the narrowed repair window for dialogue-register violations. All
/// violations must implicate ONE draft paragraph (`p_idx`); violations
/// spread over several paragraphs fall back to the full-draft repair
/// (`None`).
fn dialogue_span_plan(
    source: &str,
    draft: &str,
    violations: &[audit::SpanViolation],
) -> Option<DialogueSpanPlan> {
    let first = violations.first()?.p_idx;
    if violations.iter().any(|v| v.p_idx != first) {
        return None;
    }
    let dst = paragraph_blocks(draft);
    let draft_para = dst.get(first)?.to_string();
    let src = paragraph_blocks(source);
    let mut paras = Vec::with_capacity(3);
    if first > 0
        && let Some(prev) = src.get(first - 1) {
            paras.push(prev.to_string());
        }
    if let Some(cur) = src.get(first) {
        paras.push(cur.to_string());
    }
    let failing = paras.len();
    paras.push(draft_para);
    let finding = violations
        .iter()
        .map(|v| v.message.clone())
        .collect::<Vec<_>>()
        .join("\n");
    Some(DialogueSpanPlan {
        paras,
        failing,
        p_idx: first,
        finding,
    })
}

/// Splice a narrowed window repair back into the draft: the model returns the
/// whole window in order, so the fixed draft paragraph is the last block
/// (a single-block reply is the fixed paragraph itself). Anything else is
/// `None` — the caller keeps the original draft with its errors.
fn splice_span_repair(
    draft: &str,
    window_response: &str,
    p_idx: usize,
    expected_blocks: usize,
) -> Option<String> {
    let blocks = paragraph_blocks(window_response);
    let fixed = match blocks.as_slice() {
        [single] => single,
        many if many.len() == expected_blocks => many.last()?,
        _ => return None,
    };
    splice_paragraph(draft, p_idx, fixed)
}

/// Replace ONLY block `p_idx` (same indexing as [`paragraph_blocks`]) and
/// keep every other byte untouched, so neighbours are byte-identical.
fn splice_paragraph(text: &str, p_idx: usize, replacement: &str) -> Option<String> {
    let ranges = paragraph_block_ranges(text);
    let (s, e) = *ranges.get(p_idx)?;
    let mut out = String::with_capacity(text.len() + replacement.len());
    out.push_str(&text[..s]);
    out.push_str(replacement.trim());
    out.push_str(&text[e..]);
    Some(out)
}

/// Trimmed byte ranges of the blocks [`paragraph_blocks`] returns, so a
/// splice can replace one paragraph without touching its neighbours.
fn paragraph_block_ranges(text: &str) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut start: Option<usize> = None;
    let mut offset = 0usize;
    for line in text.split('\n') {
        if line.trim().is_empty() {
            if let Some(s) = start.take() {
                push_trimmed_range(text, &mut ranges, s, offset);
            }
        } else if start.is_none() {
            start = Some(offset);
        }
        offset += line.len() + 1;
    }
    if let Some(s) = start {
        push_trimmed_range(text, &mut ranges, s, text.len());
    }
    ranges
}

fn push_trimmed_range(text: &str, ranges: &mut Vec<(usize, usize)>, s: usize, e: usize) {
    let block = text[s..e].trim();
    if block.is_empty() {
        return;
    }
    let raw = &text[s..e];
    let leading = raw.len() - raw.trim_start().len();
    let trailing = raw.len() - raw.trim_end().len();
    ranges.push((s + leading, e - trailing));
}

/// Stem guard for the translator pass: every in-scope glossary term with a
/// target rendering must surface its stem in the translation. Matching reuses
/// `term_in_chunk` (case/genitive/plural tolerant) plus German case/plural
/// endings, so an inflected form passes. A miss fails with the term list so
/// the repair turn knows exactly what to fix.
fn missing_glossary_stems(translated: &str, terms: &[GlossaryTerm]) -> Vec<String> {
    let hay = translated.to_lowercase();
    let mut missing = Vec::new();
    for term in terms {
        if matches!(
            glossary::effective_policy(term),
            crate::model::TermPolicy::Forbidden
        ) {
            continue;
        }
        let jp = term.jp_term.trim();
        let expected = term.translated_term.trim();
        let expected = if expected.is_empty() {
            if matches!(term.do_not_translate, Some(true)) {
                jp
            } else {
                continue;
            }
        } else {
            expected
        };
        if !german_stem_hit(&hay, expected) {
            missing.push(format!("`{jp}` → `{expected}`"));
        }
    }
    missing
}

/// `term_in_chunk` plus German noun/adjective endings (`-e/-en/-em/-er/-es/-n`)
/// and the ß/ss spelling swap, so "Nachtschwingen" or "Strasse" still satisfy
/// a "Nachtschwinge"/"Straße" stem. Multi-word stems stay exact-substring.
fn german_stem_hit(hay_lower: &str, needle: &str) -> bool {
    if term_in_chunk(hay_lower, needle) {
        return true;
    }
    let stem = needle.trim().to_lowercase();
    if stem.is_empty()
        || stem.chars().any(|c| c.is_whitespace())
        || !stem.chars().all(|c| c.is_alphabetic())
    {
        return false;
    }
    if stem.contains('ß') && hay_lower.contains(&stem.replace('ß', "ss")) {
        return true;
    }
    for ending in ["e", "en", "em", "er", "es", "n", "s"] {
        let cand = format!("{stem}{ending}");
        if hay_lower.contains(&cand)
            || (cand.contains('ß') && hay_lower.contains(&cand.replace('ß', "ss")))
        {
            return true;
        }
    }
    // Valid compounds extend the full stem — "Nachtfalkenmitglied",
    // "hilfsbereit". A bare head ("Falke" for "Nachtfalke") or a mere prefix
    // word ("Nachthemd", "Lager" for "Lage") still fails.
    german_compound_hit(
        &hay_lower.replace('ß', "ss"),
        &stem.replace('ß', "ss"),
    )
}

/// Compound/hyphenated acceptance for one single-word stem (both sides
/// ß-normalized): a token must hold the FULL stem — optionally inflected or
/// e-dropped before a Fugen-s ("hilfsbereit", "Liebesbrief" for "Hilfe",
/// "Liebe") — followed by more word material. Hyphenation falls out of the
/// token split ("Nachtfalken-Hauptmann"). Short stems (<4 chars) are skipped:
/// they collide with common words ("auch" for "Au"). Umlaut plurals
/// ("Häuser") are out of scope.
fn german_compound_hit(hay: &str, stem: &str) -> bool {
    if stem.chars().count() < 4 {
        return false;
    }
    let mut inflected = Vec::with_capacity(8);
    inflected.push(stem.to_string());
    for ending in ["e", "en", "em", "er", "es", "n", "s"] {
        inflected.push(format!("{stem}{ending}"));
    }
    // Fugen-s forms never stand alone, so an exact token hit implies a
    // hyphenated compound fragment ("Hilfs-bereitschaft").
    let mut fugen = Vec::with_capacity(2);
    if let Some(dropped) = stem.strip_suffix('e').filter(|d| !d.is_empty()) {
        fugen.push(format!("{dropped}s"));
        fugen.push(format!("{dropped}es"));
    }
    hay.split(|c: char| !c.is_alphabetic()).any(|w| {
        !w.is_empty()
            && (fugen.iter().any(|b| w == b)
                || inflected
                    .iter()
                    .chain(fugen.iter())
                    .any(|b| w.len() > b.len() && w.starts_with(b.as_str())))
    })
}

/// True when German text mixes formal Sie-forms with informal du-forms.
fn german_address_mix(translated: &str) -> bool {
    let mut formal = false;
    let mut informal = false;
    for word in translated.split(|c: char| !c.is_alphabetic()) {
        match word {
            "Sie" | "Ihnen" | "Ihrem" | "Ihren" | "Ihres" | "Ihrer" => formal = true,
            "du" | "dich" | "dir" | "dein" | "deine" | "deinem" | "deinen" | "deiner" | "deines"
            | "euch" | "euer" | "eure" => informal = true,
            _ => {}
        }
        if formal && informal {
            return true;
        }
    }
    false
}
// PARALLEL-3
/// Translate exactly one chunk inside the pool: build the request from the
/// shared snapshot, run a single translator pass, then the deterministic
/// guard. GuardFallback repairs once with the error list; GuardOnly and a
/// still-failing repair land as review-needed (uncertain verdicts never touch
/// the chapter text beyond the needs-review banner).
#[allow(clippy::too_many_arguments)]
async fn translate_chunk_parallel_worker(
    ctx: PipelineCtx,
    chapter: u32,
    chunk: Chunk,
    prev_text: Option<String>,
    next_text: Option<String>,
    snapshot: std::sync::Arc<tokio::sync::RwLock<ParallelSnapshot>>,
    stagger_ms: u64,
    semaphore: std::sync::Arc<tokio::sync::Semaphore>,
) -> ParallelChunkResult {
    let model = ctx.models.translator.clone();
    let mut result = ParallelChunkResult {
        chunk: chunk.clone(),
        out: None,
        usage: Usage::default(),
        translator_model: model.clone(),
        guard_errors: Vec::new(),
        aborted: None,
    };
    if !cfg!(test) && stagger_ms > 0 {
        tokio::time::sleep(std::time::Duration::from_millis(stagger_ms)).await;
    }
    let _permit = match semaphore.acquire_owned().await {
        Ok(permit) => permit,
        Err(_) => {
            result.aborted = Some("worker semaphore closed".to_string());
            return result;
        }
    };
    ctx.tx.send(AppEvent::ChunkStateChanged {
        chapter,
        chunk: chunk.index,
        state: ChunkState::Translating,
    });
    ctx.tx.send(AppEvent::ChapterStateChanged {
        chapter,
        state: ChapterStatus::Translating,
    });
    let system_one = ctx.system_one();
    let (reference_ctx, scope_usage) = build_scoped_reference_ctx(
        &ctx.ws,
        &chunk.text,
        prev_text.as_deref(),
        ctx.target_language,
        system_one.as_ref(),
        Some(&ctx.tx),
    )
    .await;
    result.usage.add(&scope_usage);
    let window = continuity::source_window(prev_text.as_deref(), next_text.as_deref());
    let previous_translation = snapshot.read().await.previous_translation.clone();
    // Transport-level failures (length cutoffs, refusals, provider 5xx)
    // retry here like the serial path does — the guard/repair flow below
    // only sees a completed draft.
    let max = ctx.cfg.max_attempts.max(1);
    let mut feedback: Option<String> = None;
    let mut attempt_no: u32 = 0;
    let client = match ctx.client_for(&model) {
        Ok(client) => client,
        Err(e) => {
            result.aborted = Some(format!("no client for translator: {e}"));
            return result;
        }
    };
    let wd = Watchdog::new(&ctx.cfg);
    let sink = TranslatorEventSink::Buffered(std::sync::Arc::new(std::sync::Mutex::new(
        Vec::new(),
    )));
    loop {
        attempt_no += 1;
        ctx.tx.send(AppEvent::TranslatorRequested {
            chapter,
            chunk: chunk.index,
            attempt: attempt_no,
        });
        let input = translator_input(
            &ctx,
            &reference_ctx,
            &previous_translation,
            None,
            &window,
            &chunk.text,
            feedback.as_deref(),
            attempt_no,
        );
        let run = run_translator_attempt(client.as_ref(), &input, &wd, &ctx.ctl, sink.clone()).await;
// PARALLEL-4
    match run {
        TranslatorAttemptRun::Finished(boxed) => match *boxed {
            Ok((out, translator_usage, _streamed)) => {
            result.usage.add(&translator_usage);
            ctx.tx.send(AppEvent::TranslatorReturned {
                chapter,
                chunk: chunk.index,
                attempt: attempt_no,
                thought_process: out.thought_process.clone(),
                translated_preview: out.translated_text.chars().take(200).collect(),
                tokens: crate::model::TokenUsage {
                    prompt: translator_usage.prompt_tokens,
                    completion: translator_usage.completion_tokens,
                    total: translator_usage.total_tokens,
                },
            });
            let mut errors = guard_parallel_translation(
                &ctx.ws,
                ctx.target_language,
                &chunk.text,
                &out.translated_text,
            );
            // TEIL 3: dialogue-register audit for German. The pipeline only
            // resolves a speaker (translator POV tag → CHARACTERS.md); the
            // addressee is untracked, so it stays `None`. Violations join the
            // GuardFallback error list; a single implicated paragraph routes
            // to the narrowed span repair below.
            let mut dialogue_span: Option<DialogueSpanPlan> = None;
            if ctx.target_language == TargetLanguage::German {
                let speaker_name = out.pov.trim();
                let speaker = if speaker_name.is_empty() {
                    None
                } else {
                    characters::get(&ctx.ws, Some(speaker_name), None)
                        .into_iter()
                        .next()
                };
                let violations = audit::audit_dialogue_register(
                    ctx.target_language,
                    &out.translated_text,
                    speaker.as_ref(),
                    None,
                );
                if !violations.is_empty() {
                    for v in &violations {
                        errors.push(format!(
                            "dialogue register (para {}): {}",
                            v.p_idx + 1,
                            v.message
                        ));
                    }
                    dialogue_span =
                        dialogue_span_plan(&chunk.text, &out.translated_text, &violations);
                }
            }
            if errors.is_empty() {
                result.out = Some(out);
                return result;
            }
            ctx.tx.send(AppEvent::ChunkRetry {
                chapter,
                chunk: chunk.index,
                attempt: attempt_no,
                max: max + 1,
                feedback: errors.join("\n"),
            });
            let draft = out.translated_text.clone();
            let findings = errors.join("\n");
            // shortcut: a single-paragraph defect repairs via a marked span
            // (failing para flagged, rest read-only context) instead of
            // resending the full draft for open repair. Dialogue-register
            // violations ship ONLY the source neighbours + the failing draft
            // paragraph (source p_idx-1 when present, source p_idx, draft
            // p_idx); anything else keeps the existing full-draft fallback.
            let (repair_user_msg, span_splice) = match dialogue_span {
                Some(plan) => {
                    let refs: Vec<&str> = plan.paras.iter().map(String::as_str).collect();
                    let msg = crate::agents::prompts::build_span_repair_user_for_draft(
                        &refs,
                        plan.failing,
                        &plan.finding,
                    );
                    (msg, Some((plan.p_idx, plan.paras.len())))
                }
                None => match span_repair_target(&chunk.text, &draft, &errors) {
                    Some(failing) => {
                        let paras = paragraph_blocks(&draft);
                        (
                            crate::agents::prompts::build_span_repair_user_for_draft(
                                &paras, failing, &findings,
                            ),
                            None,
                        )
                    }
                    None => (
                        crate::agents::prompts::build_repair_user_for_draft(&draft, &findings),
                        None,
                    ),
                },
            };
            let mut repair = translator_input(
                &ctx,
                &reference_ctx,
                &previous_translation,
                None,
                &window,
                &chunk.text,
                Some(&repair_user_msg),
                attempt_no + 1,
            );
            repair.model = ctx.models.repair_model();
            ctx.tx.send(AppEvent::TranslatorRequested {
                chapter,
                chunk: chunk.index,
                attempt: attempt_no + 1,
            });
            let repair_sink = TranslatorEventSink::Buffered(std::sync::Arc::new(
                std::sync::Mutex::new(Vec::new()),
            ));
            match run_translator_attempt(client.as_ref(), &repair, &wd, &ctx.ctl, repair_sink)
                .await
            {
                TranslatorAttemptRun::Finished(repair_boxed) => match *repair_boxed {
                    Ok((repaired, repair_usage, _)) => {
                    result.usage.add(&repair_usage);
                    // TEIL 3: a dialogue span repair splices ONLY paragraph
                    // p_idx back — neighbours stay byte-identical — then
                    // re-audits the spliced draft. Anything unparseable keeps
                    // the original draft with its errors (never chapter text).
                    if let Some((p_idx, expected)) = span_splice {
                        match splice_span_repair(&draft, &repaired.translated_text, p_idx, expected) {
                            Some(spliced) => {
                                let repair_errors = guard_parallel_translation(
                                    &ctx.ws,
                                    ctx.target_language,
                                    &chunk.text,
                                    &spliced,
                                );
                                let mut fixed = repaired;
                                fixed.translated_text = spliced;
                                result.guard_errors = repair_errors;
                                result.out = Some(fixed);
                            }
                            None => {
                                result.guard_errors = errors;
                                result.out = Some(out);
                            }
                        }
                    } else {
                    let repair_errors = guard_parallel_translation(
                        &ctx.ws,
                        ctx.target_language,
                        &chunk.text,
                        &repaired.translated_text,
                    );
                    result.guard_errors = repair_errors;
                    result.out = Some(repaired);
                    }
                    }
                    Err(e) => {
                        result.guard_errors = errors;
                        let partial = e.partial_translated_text().trim().to_string();
                        if !partial.is_empty() {
                            let salvaged = strip_copied_continuity_for_language(
                                ctx.target_language,
                                &previous_translation,
                                &partial,
                            );
                            let mut fixed = out;
                            fixed.translated_text = if salvaged.trim().is_empty() {
                                partial
                            } else {
                                salvaged
                            };
                            result.out = Some(fixed);
                        } else {
                            result.out = Some(out);
                        }
                    }
                }
                TranslatorAttemptRun::Repeated(found) => {
                    result.guard_errors = errors;
                    result.out = found.map(|boxed| boxed.0);
                    return result;
                }
                TranslatorAttemptRun::Stalled(reason) => {
                    result.guard_errors =
                        vec![format!("repair stalled: {}", reason.describe())];
                    result.out = Some(out);
                    return result;
                }
            }
            return result;
        }
        Err(e) => {
            if e.is_rate_limited() {
                result.aborted = Some(format!("translator rate-limited: {e}"));
                return result;
            }
            // Mirror the serial path: length cutoffs and refusals retry
            // with pointed feedback while attempts remain.
            if attempt_no < max {
                let fb: String = if e.is_content_policy_block() {
                    REFUSAL_RETRY_FEEDBACK.to_string()
                } else if e.is_length_truncation() {
                    LENGTH_RETRY_FEEDBACK.to_string()
                } else {
                    format!("translator error, retrying: {e}")
                };
                ctx.tx.send(AppEvent::ChunkRetry {
                    chapter,
                    chunk: chunk.index,
                    attempt: attempt_no,
                    max,
                    feedback: fb.clone(),
                });
                feedback = Some(fb);
                continue;
            }
            if e.is_provider_pressure() {
                result.aborted = Some(format!("translator rate-limited: {e}"));
            } else {
                result.guard_errors = vec![format!("translator failed: {e}")];
                let partial = e.partial_translated_text().trim();
                result.out = if partial.is_empty() {
                    None
                } else {
                    Some(TranslatorOut {
                        thought_process: ThoughtProcess::default(),
                        translated_text: partial.to_string(),
                        pov: String::new(),
                        new_characters: Vec::new(),
                        new_terms: Vec::new(),
                        continuity_notes: Vec::new(),
                    })
                };
            }
            return result;
        }
    }
        TranslatorAttemptRun::Repeated(found) => {
            result.guard_errors = vec!["repetition guard tripped".to_string()];
            result.out = found.map(|boxed| boxed.0);
            return result;
        }
        TranslatorAttemptRun::Stalled(reason) => {
            result.guard_errors = vec![format!("stall watchdog tripped: {}", reason.describe())];
            return result;
        }
    }
    }
}
// PARALLEL-5
/// Commit one pool result in index order: approved translations flow through
/// the same append + metadata turn as the serial path; anything uncertain
/// lands as needs-review (sidecar + log, never chapter text).
async fn commit_parallel_chunk(
    ctx: &PipelineCtx,
    acc: &mut Acc,
    chapter: u32,
    res: &ParallelChunkResult,
    commit_wd: &Watchdog,
) -> anyhow::Result<ChunkOutcome> {
    let chunk = &res.chunk;
    // Nothing usable came back (stall or transport failure without partial
    // text): commit an empty review shell so the gap is visible and re-runnable.
    let Some(out) = res.out.as_ref() else {
        return commit_chunk_needs_review(
            ctx,
            chapter,
            chunk,
            "",
            1,
            if res.guard_errors.is_empty() {
                "no usable translation".to_string()
            } else {
                res.guard_errors.join("\n")
            },
        )
        .await;
    };
    if !res.guard_errors.is_empty() {
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Warn,
            msg: format!(
                "chapter {chapter}: chunk {} still failing the guard after repair, kept as needs-review",
                chunk.index
            ),
        });
        // Same lexicon safety as the serial path: a guard-failed chunk with
        // usable text still contributes its translator discoveries.
        sync_lexicon_for_needs_review(ctx, acc, chapter, out, &chunk.text, &out.translated_text)
            .await;
        return commit_chunk_needs_review(
            ctx,
            chapter,
            chunk,
            &out.translated_text,
            2,
            res.guard_errors.join("\n"),
        )
        .await;
    }
    ctx.tx.send(AppEvent::ChunkStateChanged {
        chapter,
        chunk: chunk.index,
        state: ChunkState::Approved,
    });
    let bytes = translation::append_chunk(&ctx.ws, chapter, chunk.index as u32, &out.translated_text)
        .await
        .map_err(|e| anyhow::anyhow!("append chunk {} failed: {e}", chunk.index))?;
    ctx.tx.send(AppEvent::ChunkCommitted {
        chapter,
        chunk: chunk.index,
        bytes_written: bytes,
    });
    ctx.tx.send(AppEvent::ChunkStateChanged {
        chapter,
        chunk: chunk.index,
        state: ChunkState::Committed,
    });
    // Fast path + zero-call commit path (see should_skip_orchestrator_turn):
    // no discoveries, or ChapterPreSync already synced entities ahead of the
    // workers — skip the per-chunk orchestrator network roundtrip.
    if should_skip_orchestrator_turn(
        ctx.cfg.orchestrator_mode,
        !(out.new_characters.is_empty()
            && out.new_terms.is_empty()
            && out.continuity_notes.is_empty()),
    ) {
        return Ok(ChunkOutcome::Committed);
    }
    let turn = run_orchestrator_metadata_turn(ctx, chapter, out, &chunk.text);
    tokio::pin!(turn);
    let orch = loop {
        tokio::select! {
            biased;
            r = &mut turn => break r,
            _ = tokio::time::sleep(std::time::Duration::from_millis(120)) => {
                commit_wd.ping();
                if ctx.ctl.is_stopped() {
                    break Err(anyhow::anyhow!("orchestrator metadata turn stopped"));
                }
            }
        }
    };
    match orch {
        Ok((usage, _tool_calls)) => {
            acc.fold(&usage);
            note_served_tier(ctx, acc, &ctx.models.orchestrator, &usage);
            ctx.tx.send(AppEvent::UsageUpdate {
                run: acc.run,
                chapter: acc.chapter,
            });
            Ok(ChunkOutcome::Committed)
        }
        // Rate-limit exhaustion aborts the run; other metadata failures stay
        // best-effort so an approved chunk is never rolled back.
        Err(e) if error_is_rate_limited(&e) => Ok(abort_on_rate_limit(
            ctx,
            chapter,
            chunk,
            "orchestrator",
            &e,
        )),
        Err(e) => {
            ctx.tx.send(AppEvent::Error {
                context: format!("orchestrator ch{chapter} chunk{}", chunk.index),
                msg: e.to_string(),
            });
            Ok(ChunkOutcome::Committed)
        }
    }
}
// PARALLEL-6a
/// Pop contiguous ready entries starting at `*next` from a buffered pool map.
/// Pure helper so the streaming flush order is unit-testable.
fn pop_contiguous_ready<T>(buffered: &mut std::collections::BTreeMap<usize, T>, next: &mut usize) -> Vec<T> {
    let mut out = Vec::new();
    while let Some(v) = buffered.remove(next) {
        out.push(v);
        *next += 1;
    }
    out
}

/// Zero-call commit path: skip the orchestrator metadata turn when the chapter
/// was already pre-synced (or the chunk carries no discoveries).
fn should_skip_orchestrator_turn(
    mode: crate::model::OrchestratorMode,
    has_discoveries: bool,
) -> bool {
    !has_discoveries || mode == crate::model::OrchestratorMode::ChapterPreSync
}
// PARALLEL-6a
/// Join the pool with streaming ordered commit: as workers finish via
/// `join_next`, buffer in `BTreeMap` and immediately flush contiguous ready
/// indices (`next_commit_idx`) to disk instead of waiting for the tail.
/// Returns the number of chunks committed.
struct PoolDrain<'a> {
    ctx: &'a PipelineCtx,
    chapter: u32,
    set: &'a mut tokio::task::JoinSet<ParallelChunkResult>,
    workers: usize,
    total_pending: usize,
    pending_indices: &'a [usize],
    acc: &'a mut Acc,
    commit_wd: &'a Watchdog,
}

async fn join_parallel_pool(drain: PoolDrain<'_>) -> anyhow::Result<usize> {
    let PoolDrain {
        ctx,
        chapter,
        set,
        workers,
        total_pending,
        pending_indices,
        acc,
        commit_wd,
    } = drain;
    let mut done: BTreeMap<usize, ParallelChunkResult> = BTreeMap::new();
    let mut next_commit_idx = pending_indices.iter().copied().min().unwrap_or(0);
    let mut committed = 0usize;
    let stall_guard = std::time::Duration::from_secs(ctx.cfg.loop_stall_secs.max(30));
    loop {
        if set.is_empty() {
            break;
        }
        if ctx.ctl.is_stopped() {
            set.abort_all();
            break;
        }
        let joined = tokio::time::timeout(stall_guard, set.join_next()).await;
        let res = match joined {
            Err(_) => {
                ctx.tx.send(AppEvent::Log {
                    level: LogLevel::Warn,
                    msg: format!("chapter {chapter}: pool stall guard tripped, aborting leftovers"),
                });
                set.abort_all();
                break;
            }
            Ok(None) => break,
            Ok(Some(r)) => r,
        };
        match res {
            Ok(r) => {
                if let Some(reason) = r.aborted {
                    return Err(anyhow::anyhow!("{reason}"));
                }
                done.insert(r.chunk.index, r);
            }
            Err(e) if e.is_cancelled() => {}
            Err(e) => return Err(anyhow::anyhow!("pool worker panicked: {e}")),
        }
        let active = set.len().min(workers);
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Info,
            msg: format!(
                "chapter {chapter}: pool workers {active}/{workers} active, chunks {}/{total_pending} done",
                done.len(),
            ),
        });
        // Streaming flush: commit every contiguous ready index starting at
        // `next_commit_idx` so early chunks reach disk while the tail runs.
        for res in pop_contiguous_ready(&mut done, &mut next_commit_idx) {
            if !gate(ctx, chapter).await {
                ctx.tx.send(AppEvent::ChapterStateChanged {
                    chapter,
                    state: ChapterStatus::Partial,
                });
                return Ok(committed);
            }
            acc.fold(&res.usage);
            note_served_tier(ctx, acc, &res.translator_model, &res.usage);
            ctx.tx.send(AppEvent::UsageUpdate {
                run: acc.run,
                chapter: acc.chapter,
            });
            match commit_parallel_chunk(ctx, acc, chapter, &res, commit_wd).await? {
                ChunkOutcome::Committed | ChunkOutcome::NeedsReview => {}
                ChunkOutcome::Aborted { reason } => {
                    ctx.tx.send(AppEvent::ChapterStateChanged {
                        chapter,
                        state: ChapterStatus::Partial,
                    });
                    anyhow::bail!("{reason}");
                }
            }
            committed += 1;
        }
    }
    // Flush any remaining contiguous tail after the pool drained (normally
    // empty — the loop above already committed in order).
    for res in pop_contiguous_ready(&mut done, &mut next_commit_idx) {
        if !gate(ctx, chapter).await {
            ctx.tx.send(AppEvent::ChapterStateChanged {
                chapter,
                state: ChapterStatus::Partial,
            });
            return Ok(committed);
        }
        acc.fold(&res.usage);
        note_served_tier(ctx, acc, &res.translator_model, &res.usage);
        ctx.tx.send(AppEvent::UsageUpdate {
            run: acc.run,
            chapter: acc.chapter,
        });
        match commit_parallel_chunk(ctx, acc, chapter, &res, commit_wd).await? {
            ChunkOutcome::Committed | ChunkOutcome::NeedsReview => {}
            ChunkOutcome::Aborted { reason } => {
                ctx.tx.send(AppEvent::ChapterStateChanged {
                    chapter,
                    state: ChapterStatus::Partial,
                });
                anyhow::bail!("{reason}");
            }
        }
        committed += 1;
    }
    Ok(committed)
}
// PARALLEL-6a
/// AIMD slot controller for the parallel pool: start small (min(2, max)),
/// grow +1 every 3 consecutive error-free chunk completions up to `max`,
/// halve (min 1) on provider pressure (HTTP 429 / stream stall). The clean
/// streak resets on pressure, so regrowth waits out the backoff.
/// Classify an aborted worker result for AIMD: provider pressure carries the
/// `translator rate-limited` marker; the wrapped error text names HTTP 429
/// (`rate limited`) vs anything else (stall/transport backoff).
fn aimd_pressure_kind(aborted: &str) -> Option<&'static str> {
    if !aborted.contains("rate-limited") {
        return None;
    }
    Some(if aborted.contains("rate limited") {
        "429"
    } else {
        "stall"
    })
}

// PARALLEL-6b
/// Run one chapter through the pool and commit in index order. Returns true
/// when every pending chunk was committed (the serial loop then skips all).
#[allow(clippy::too_many_arguments)]
async fn process_chapter_parallel(
    ctx: &PipelineCtx,
    chapter: u32,
    chunks: &[Chunk],
    acc: &mut Acc,
    wd: &Watchdog,
    existing_translation: &str,
    clean_committed: &BTreeSet<u32>,
    total: usize,
) -> anyhow::Result<bool> {
    let workers = ctx.cfg.parallel_workers_clamped();
    let pending: Vec<(usize, &Chunk)> = chunks
        .iter()
        .enumerate()
        .filter(|(_, c)| !clean_committed.contains(&(c.index as u32)))
        .collect();
    if pending.is_empty() {
        return Ok(true);
    }
    let snapshot = std::sync::Arc::new(tokio::sync::RwLock::new(ParallelSnapshot {
        previous_translation: continuity::last_translated_sentences_from_text(
            existing_translation,
            ctx.cfg.continuity_sentences,
        ),
    }));
    let semaphore = std::sync::Arc::new(tokio::sync::Semaphore::new(
        AimdLimiter::new(workers).slots(),
    ));
    // AIMD admission: start at the configured worker ceiling, halve on
    // provider pressure, regrow +1 every 4th clean chunk. Commit order stays
    // index-ordered (`join_parallel_pool`). Atomics — no lock needed.
    let aimd = std::sync::Arc::new(AimdLimiter::new(workers));
    ctx.tx.send(AppEvent::Log {
        level: LogLevel::Info,
        msg: format!(
            "chapter {chapter}: aimd slots start {}/{}",
            aimd.slots(),
            workers
        ),
    });
    let mut set = tokio::task::JoinSet::new();
    for (slot, (pos, chunk)) in pending.iter().enumerate() {
        let prev = if *pos > 0 {
            Some(chunks[*pos - 1].text.clone())
        } else {
            None
        };
        let next = chunks.get(pos + 1).map(|c| c.text.clone());
        let fut = translate_chunk_parallel_worker(
            ctx.clone(),
            chapter,
            (*chunk).clone(),
            prev,
            next,
            snapshot.clone(),
            (slot as u64) * ctx.cfg.worker_stagger_ms,
            semaphore.clone(),
        );
        let aimd_w = aimd.clone();
        let sem_w = semaphore.clone();
        let tx = ctx.tx.clone();
        set.spawn(async move {
            let r = fut.await;
            if let Some(kind) = r.aborted.as_deref().and_then(aimd_pressure_kind) {
                if let Some((old, new)) = aimd_w.on_pressure() {
                    // Best-effort shrink: forget free permits down to the new
                    // slot count. Permits held by running workers release
                    // naturally, so any overshoot is transient and bounded.
                    for _ in new..old {
                        match sem_w.clone().try_acquire_owned() {
                            Ok(permit) => permit.forget(),
                            Err(_) => break,
                        }
                    }
                    tx.send(AppEvent::Log {
                        level: LogLevel::Warn,
                        msg: format!(
                            "chapter {chapter}: aimd backoff: {kind}, slots {old}->{new}"
                        ),
                    });
                }
            } else if let Some((old, new)) = aimd_w.on_clean_chunk() {
                sem_w.add_permits(1);
                tx.send(AppEvent::Log {
                    level: LogLevel::Info,
                    msg: format!("chapter {chapter}: aimd slots {old}->{new}"),
                });
            }
            r
        });
    }
    let total_pending = pending.len();
    let pending_indices: Vec<usize> = pending.iter().map(|(_, c)| c.index).collect();
    let commit_wd = Watchdog::new(&ctx.cfg);
    let committed = join_parallel_pool(PoolDrain {
        ctx,
        chapter,
        set: &mut set,
        workers,
        total_pending,
        pending_indices: &pending_indices,
        acc,
        commit_wd: &commit_wd,
    })
    .await?;
    if committed < total_pending || ctx.ctl.is_stopped() {
        return Ok(false);
    }
    let _ = wd;
    let _ = total;
    Ok(true)
}
// PARALLEL-6

#[cfg(test)]
mod tests;
