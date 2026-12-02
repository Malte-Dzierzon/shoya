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

#[cfg(test)]
mod queue_tests {
    use super::ChapterQueue;

    #[test]
    fn drains_in_order_then_empties() {
        let q = ChapterQueue::new(vec![(1, 1), (1, 2), (1, 3)]);
        assert_eq!(q.next(), Some((1, 1)));
        assert_eq!(q.next(), Some((1, 2)));
        assert_eq!(q.next(), Some((1, 3)));
        assert_eq!(q.next(), None);
        let (running, pending) = q.snapshot();
        assert_eq!(running, None);
        assert!(pending.is_empty());
    }

    #[test]
    fn enqueue_while_running_is_picked_up_at_next_pop() {
        let q = ChapterQueue::new(vec![(1, 1)]);
        assert_eq!(q.next(), Some((1, 1)));
        assert!(q.push_back(1, 5));
        assert_eq!(q.next(), Some((1, 5)));
        assert_eq!(q.next(), None);
    }

    #[test]
    fn push_back_dedupes_against_running_and_pending() {
        let q = ChapterQueue::new(vec![(1, 2)]);
        assert_eq!(q.next(), Some((1, 2)));
        assert!(
            !q.push_back(1, 2),
            "re-adding the running chapter is a no-op"
        );
        assert!(q.push_back(1, 4));
        assert!(!q.push_back(1, 4), "re-adding a pending chapter is a no-op");
        let (_, pending) = q.snapshot();
        assert_eq!(pending, vec![(1, 4)]);
    }

    #[test]
    fn reorder_and_sort_touch_only_pending() {
        let q = ChapterQueue::new(vec![(1, 5), (1, 3), (1, 4)]);
        assert_eq!(q.next(), Some((1, 5)));
        q.move_item_down(1, 3);
        assert_eq!(q.snapshot().1, vec![(1, 4), (1, 3)]);
        q.move_item_up(1, 3);
        assert_eq!(q.snapshot().1, vec![(1, 3), (1, 4)]);
        q.push_back(1, 1);
        q.sort_by_number();
        let (running, pending) = q.snapshot();
        assert_eq!(running, Some((1, 5)), "the head is never reordered/sorted");
        assert_eq!(pending, vec![(1, 1), (1, 3), (1, 4)]);
    }

    #[test]
    fn move_and_remove_are_identity_addressed_and_safe() {
        let q = ChapterQueue::new(vec![(1, 1), (1, 2)]);
        q.move_item_up(1, 1);
        q.move_item_down(1, 2);
        q.move_item_up(9, 9);
        assert_eq!(q.snapshot().1, vec![(1, 1), (1, 2)]);
        assert!(q.remove_item(1, 1));
        assert!(!q.remove_item(1, 9), "removing an absent item is a no-op");
        assert_eq!(q.snapshot().1, vec![(1, 2)]);
    }

    #[test]
    fn reorder_targets_by_identity_across_a_concurrent_pop() {
        let q = ChapterQueue::new(vec![(1, 2), (1, 3), (1, 4), (1, 5)]);
        assert_eq!(q.next(), Some((1, 2)));
        assert_eq!(q.next(), Some((1, 3)));
        q.move_item_up(1, 5);
        assert_eq!(q.snapshot().1, vec![(1, 5), (1, 4)]);
    }

    #[test]
    fn next_for_scopes_to_a_volume_and_advances_when_drained() {
        let q = ChapterQueue::new(vec![(1, 1), (2, 7), (1, 2)]);
        assert_eq!(q.next_for(1), Some((1, 1)));
        assert_eq!(q.next_for(1), Some((1, 2)));
        assert_eq!(q.next_for(1), None);
        assert_eq!(q.next_for(2), Some((2, 7)));
        assert_eq!(q.next_for(2), None);
    }

    #[test]
    fn seed_appends_without_duplicating() {
        let q = ChapterQueue::new(vec![(1, 1)]);
        q.seed(vec![(1, 1), (1, 2), (1, 3)]);
        assert_eq!(q.snapshot().1, vec![(1, 1), (1, 2), (1, 3)]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Character, GlossaryTerm, ReviewMode};

    #[test]
    fn strip_translation_markers_removes_wrapped_review_banner() {
        let text = "<!-- honya:chunk 0 -->\n\
            <!-- honya:review-needed -->\n\
            > ⚠️ **[REVIEW NEEDED]** chunk 1 — แปลไม่ผ่าน\n\
            >\n\
            > เหตุผลจากผู้ตรวจ: ประโยคแรกยังผิด\n\
            > บริบทต่อท้ายที่ห้ามส่งกลับเข้าโมเดล\n\
            \n\
            เนื้อหาไทย\n\
            \n\
            <!-- honya:chunk 1 -->\n\
            คำแปลสอง\n";

        let stripped = strip_translation_markers(text);

        assert!(!stripped.contains("[REVIEW NEEDED]"));
        assert!(!stripped.contains("เหตุผลจากผู้ตรวจ"));
        assert!(!stripped.contains("บริบทต่อท้าย"));
        assert!(stripped.contains("เนื้อหาไทย"));
        assert!(stripped.contains("คำแปลสอง"));
    }

    #[test]
    fn combine_review_feedback_wraps_first_rejection() {
        let out = combine_review_feedback(&[], "fix tone");
        assert!(out.contains("retry #2"));
        assert!(out.contains("[ข้อที่ต้องแก้ล่าสุด]"));
        assert!(out.contains("fix tone"));
        assert!(out.contains("non-issue"));
        assert!(out.contains("SOURCE_JP/REFERENCE"));
    }

    #[test]
    fn combine_review_feedback_prioritizes_latest_and_caps_history() {
        let past = vec![
            "round 1".into(),
            "round 2".into(),
            "round 3".into(),
            "round 4".into(),
        ];
        let out = combine_review_feedback(&past, "still off");
        assert!(out.contains("retry #6"));
        assert!(out.contains("still off"));
        assert!(out.contains("round 2"));
        assert!(out.contains("round 4"));
        assert!(!out.contains("round 1"));
        assert!(out.find("still off") < out.find("round 2"));
        assert!(out.contains("ถูกตีกลับหลายรอบ"));
    }

    #[test]
    fn generic_retry_feedback_preserves_pending_review_context() {
        assert_eq!(
            retry_feedback_preserving_reviews(&[], LENGTH_RETRY_FEEDBACK),
            LENGTH_RETRY_FEEDBACK
        );

        let past = vec![
            "round 1".into(),
            "round 2".into(),
            "round 3".into(),
            "Reviewer says use คุณอากุริ".into(),
        ];
        let out = retry_feedback_preserving_reviews(&past, REPETITION_RETRY_FEEDBACK);

        assert!(out.contains("started repeating inside this chunk"));
        assert!(out.contains("Reviewer says use คุณอากุริ"));
        assert!(out.contains("round 2"));
        assert!(!out.contains("round 1"));
        assert!(out.contains("ไม่ผิด"));
        assert!(out.contains("non-issue"));
    }

    #[test]
    fn empty_reviewer_reject_is_not_actionable_without_audit_feedback() {
        let empty_reject = ReviewerOut {
            status: ReviewVerdict::Reject,
            feedback: Vec::new(),
        };
        assert!(reviewer_rejected_without_actionable_feedback(
            &empty_reject,
            &[]
        ));
        assert!(!reviewer_rejected_without_actionable_feedback(
            &empty_reject,
            &["Local audit: fix punctuation".to_string()]
        ));

        let whitespace_reject = ReviewerOut {
            status: ReviewVerdict::Reject,
            feedback: vec![String::new(), "   ".to_string()],
        };
        assert!(reviewer_rejected_without_actionable_feedback(
            &whitespace_reject,
            &[]
        ));

        let actionable_reject = ReviewerOut {
            status: ReviewVerdict::Reject,
            feedback: vec!["fix honorific".to_string()],
        };
        assert!(!reviewer_rejected_without_actionable_feedback(
            &actionable_reject,
            &[]
        ));
    }

    /// A repeated sentence-initial name is a candidate even when it never
    /// appears mid-sentence — the live Klein case.
    #[test]
    fn sentence_initial_repeat_is_a_candidate() {
        let cands = proper_noun_candidates("Klein opened the door. Klein stepped inside.");
        assert!(cands.iter().any(|c| c == "Klein"), "got {cands:?}");
    }

    /// Standard stopwords stay ignored no matter how often they open a
    /// sentence — including the adverbial openers After/Suddenly.
    #[test]
    fn repeated_sentence_initial_stopwords_stay_ignored() {
        let cands = proper_noun_candidates(
            "The door opened. The room was dark. The lamp flickered. The floor creaked. The night deepened.",
        );
        assert!(
            !cands.iter().any(|c| c.eq_ignore_ascii_case("the")),
            "got {cands:?}"
        );
        let cands = proper_noun_candidates(
            "After the storm came. After the silence broke. Suddenly the bell rang. Suddenly the crowd moved.",
        );
        assert!(
            !cands
                .iter()
                .any(|c| c.eq_ignore_ascii_case("after") || c.eq_ignore_ascii_case("suddenly")),
            "got {cands:?}"
        );
    }

    /// A twice-mentioned bare given name is covered once the full entry
    /// carries it as an alias — and stays uncovered without the alias, so the
    /// metadata turn still fires for genuinely new names.
    #[test]
    fn repeated_bare_given_name_covered_only_by_alias() {
        let text = "Klein opened the door. Klein stepped inside.";
        assert!(
            proper_noun_candidates(text).iter().any(|c| c == "Klein"),
            "precondition: bare Klein must be a candidate"
        );

        let (base, ws) = temp_ws("klein_alias");
        crate::workspace::characters::upsert(
            &ws,
            crate::model::Character {
                id: "klein-moretti".to_string(),
                jp_name: "Klein Moretti".to_string(),
                translated_name: "Klein Moretti".to_string(),
                aliases: vec!["Klein".to_string()],
                ..Default::default()
            },
        )
        .unwrap();
        assert!(
            chunk_proper_nouns_covered(&ws, text),
            "alias Klein must cover the bare name"
        );
        let _ = std::fs::remove_dir_all(&base);

        let (base, ws) = temp_ws("klein_no_alias");
        crate::workspace::characters::upsert(
            &ws,
            crate::model::Character {
                id: "klein-moretti".to_string(),
                jp_name: "Klein Moretti".to_string(),
                translated_name: "Klein Moretti".to_string(),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(
            !chunk_proper_nouns_covered(&ws, text),
            "bare Klein without alias must stay uncovered"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    fn temp_ws(tag: &str) -> (std::path::PathBuf, Workspace) {
        let base = std::env::temp_dir().join(format!("honya_ctx_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let ws = Workspace::new(base.clone(), 1);
        (base, ws)
    }

    /// A context with no clients at all, to make the point that assessing a
    /// draft asks nobody anything.
    fn audit_only_ctx(
        ws: &Workspace,
    ) -> (PipelineCtx, tokio::sync::mpsc::UnboundedReceiver<AppEvent>) {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        (
            PipelineCtx {
                clients: ClientSet::default(),
                ws: ws.clone(),
                models: ModelSet::default(),
                cfg: AppConfig::default(),
                target_language: TargetLanguage::Thai,
                source_language: SourceLanguage::Auto,
                tx: EventTx(tx),
                ctl: RunControl::new(),
                queue: ChapterQueue::default(),
            },
            rx,
        )
    }

    fn chunk_of(text: &str) -> Chunk {
        Chunk {
            index: 0,
            text: text.to_string(),
            est_tokens: 8,
        }
    }

    /// The audit had no seam of its own: the only way to ask what it made of a
    /// draft was to run a chunk through the whole pipeline and read the verdict
    /// back out of the event stream as a string.
    #[tokio::test]
    async fn a_draft_can_be_assessed_without_a_run() {
        let (dir, ws) = temp_ws("assess_draft");
        let (ctx, _rx) = audit_only_ctx(&ws);
        let wd = Watchdog::new(&ctx.cfg);

        let clean = assess_draft(
            &ctx,
            &chunk_of("猫が窓辺で眠っている。"),
            "แมวกำลังนอนอยู่ริมหน้าต่าง",
            &[],
            &[],
            None,
            &wd,
        )
        .await;
        assert!(
            clean.blocking.is_empty(),
            "a clean draft blocks nothing: {:?}",
            clean.blocking
        );

        // Raw markup carried through from the source is a mechanical catch.
        let residue = assess_draft(
            &ctx,
            &chunk_of("猫が窓辺で眠っている。"),
            "แมวกำลังนอน&nbsp;<b>อยู่</b>",
            &[],
            &[],
            None,
            &wd,
        )
        .await;
        assert!(
            !residue.blocking.is_empty(),
            "markup left in the target text must force a retry"
        );

        // With no System One configured the heuristics decide, so the
        // assessment costs nothing and has nothing to say to the log.
        assert_eq!(residue.usage.total_tokens, 0);
        assert!(residue.summary.is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn term(jp: &str, translated: &str) -> GlossaryTerm {
        GlossaryTerm {
            jp_term: jp.into(),
            translated_term: translated.into(),
            romaji: None,
            category: None,
            gloss: None,
            policy: None,
            forbidden_translations: Vec::new(),
            context_rule: None,
            protected: None,
            do_not_translate: None,
            first_seen_chapter: None,
        }
    }

    fn character(id: &str, jp: &str, translated: &str) -> Character {
        Character {
            id: id.into(),
            jp_name: jp.into(),
            translated_name: translated.into(),
            romaji: None,
            gender: None,
            honorific: None,
            speech_style: None,
            relationships: Vec::new(),
            aliases: Vec::new(),
            also_called: Vec::new(),
            notes: None,
            first_seen_chapter: None,
        }
    }

    #[test]
    fn coherence_character_resolution_keeps_canonical_translated_name() {
        let (base, ws) = temp_ws("coherence_character_name");
        characters::upsert(&ws, character("ai", "清水愛", "ชิมิซุ ไอ")).unwrap();

        let issue = coherence::CoherenceIssue {
            severity: "warning".into(),
            note: "context form drift".into(),
            resolve_kind: "character".into(),
            resolve_jp: "清水愛".into(),
            resolve_canonical_translation: "คุณไอ".into(),
        };
        let msg = reconcile_coherence_issue(&ws, &issue).unwrap();

        let chars = characters::load(&ws);
        assert_eq!(chars.len(), 1);
        assert_eq!(chars[0].translated_name, "ชิมิซุ ไอ");
        assert!(
            msg.contains("unchanged"),
            "coherence should report without mutating: {msg}"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[derive(Default)]
    struct CountingClient {
        schemas: std::sync::Mutex<Vec<Option<String>>>,
    }

    impl CountingClient {
        fn schema_calls(&self, name: &str) -> usize {
            self.schemas
                .lock()
                .unwrap()
                .iter()
                .filter(|schema| schema.as_deref() == Some(name))
                .count()
        }
    }

    struct AuditRetryClient {
        schemas: std::sync::Mutex<Vec<Option<String>>>,
        translations: std::sync::Mutex<Vec<String>>,
    }

    impl AuditRetryClient {
        fn new(translations: Vec<&str>) -> Self {
            Self {
                schemas: std::sync::Mutex::new(Vec::new()),
                translations: std::sync::Mutex::new(
                    translations.into_iter().map(str::to_string).collect(),
                ),
            }
        }

        fn schema_calls(&self, name: &str) -> usize {
            self.schemas
                .lock()
                .unwrap()
                .iter()
                .filter(|schema| schema.as_deref() == Some(name))
                .count()
        }
    }

    #[async_trait::async_trait]
    impl crate::llm::client::LlmClient for AuditRetryClient {
        async fn chat(
            &self,
            req: &crate::llm::ChatRequest,
        ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
            let schema_name = match &req.response_format {
                Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                    Some(json_schema.name.clone())
                }
                _ => None,
            };
            self.schemas.lock().unwrap().push(schema_name.clone());

            let content = match schema_name.as_deref() {
                Some("translation_result") => {
                    let next = self.translations.lock().unwrap().remove(0);
                    serde_json::json!({
                        "thought_process": {
                            "scene_analysis": "(test)",
                            "glossary_check": "(test)"
                        },
                        "translated_text": next,
                        "new_characters": [],
                        "new_terms": [],
                        "continuity_notes": []
                    })
                    .to_string()
                }
                Some("review_result") => serde_json::json!({
                    "status": "approve",
                    "feedback": []
                })
                .to_string(),
                _ => "(test orchestrator: no tools)".to_string(),
            };

            Ok(crate::llm::ChatResponse {
                id: Some("audit-retry-client".to_string()),
                model: Some("honya/test".to_string()),
                choices: vec![crate::llm::Choice {
                    index: 0,
                    message: crate::llm::ResponseMessage {
                        role: Some("assistant".to_string()),
                        content: Some(content),
                        tool_calls: None,
                    },
                    finish_reason: Some("stop".to_string()),
                }],
                usage: Some(crate::llm::Usage {
                    prompt_tokens: 1,
                    completion_tokens: 1,
                    total_tokens: 2,
                    cost: 0.0,
                    cost_details: None,
                    ..Default::default()
                }),
                service_tier: None,
            })
        }
    }

    struct ReviewRetryContextClient {
        schemas: std::sync::Mutex<Vec<Option<String>>>,
        translations: std::sync::Mutex<Vec<String>>,
        translator_prompts: std::sync::Mutex<Vec<String>>,
        reviewer_responses: std::sync::Mutex<std::collections::VecDeque<Option<Vec<String>>>>,
    }

    impl ReviewRetryContextClient {
        fn new(translations: Vec<&str>) -> Self {
            Self::with_review_responses(translations, vec![Some(vec!["Reviewer says use คุณอากุริ"])])
        }

        fn with_review_responses(
            translations: Vec<&str>,
            reviewer_responses: Vec<Option<Vec<&str>>>,
        ) -> Self {
            Self {
                schemas: std::sync::Mutex::new(Vec::new()),
                translations: std::sync::Mutex::new(
                    translations.into_iter().map(str::to_string).collect(),
                ),
                translator_prompts: std::sync::Mutex::new(Vec::new()),
                reviewer_responses: std::sync::Mutex::new(
                    reviewer_responses
                        .into_iter()
                        .map(|response| {
                            response
                                .map(|feedback| feedback.into_iter().map(str::to_string).collect())
                        })
                        .collect(),
                ),
            }
        }

        fn schema_calls(&self, name: &str) -> usize {
            self.schemas
                .lock()
                .unwrap()
                .iter()
                .filter(|schema| schema.as_deref() == Some(name))
                .count()
        }

        fn translator_prompt(&self, index: usize) -> String {
            self.translator_prompts.lock().unwrap()[index].clone()
        }
    }

    #[async_trait::async_trait]
    impl crate::llm::client::LlmClient for ReviewRetryContextClient {
        async fn chat(
            &self,
            req: &crate::llm::ChatRequest,
        ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
            let schema_name = match &req.response_format {
                Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                    Some(json_schema.name.clone())
                }
                _ => None,
            };
            self.schemas.lock().unwrap().push(schema_name.clone());

            let content = match schema_name.as_deref() {
                Some("translation_result") => {
                    let prompt = req
                        .messages
                        .iter()
                        .filter_map(|message| message.content.as_deref())
                        .collect::<Vec<_>>()
                        .join("\n--- message ---\n");
                    self.translator_prompts.lock().unwrap().push(prompt);

                    let next = self.translations.lock().unwrap().remove(0);
                    serde_json::json!({
                        "thought_process": {
                            "scene_analysis": "(test)",
                            "glossary_check": "(test)"
                        },
                        "translated_text": next,
                        "pov": "",
                        "new_characters": [],
                        "new_terms": [],
                        "continuity_notes": []
                    })
                    .to_string()
                }
                Some("review_result") => {
                    let next = self
                        .reviewer_responses
                        .lock()
                        .unwrap()
                        .pop_front()
                        .unwrap_or(None);
                    match next {
                        Some(feedback) => serde_json::json!({
                            "status": "reject",
                            "feedback": feedback
                        })
                        .to_string(),
                        None => serde_json::json!({
                            "status": "approve",
                            "feedback": []
                        })
                        .to_string(),
                    }
                }
                _ => "(test orchestrator: no tools)".to_string(),
            };

            Ok(crate::llm::ChatResponse {
                id: Some("review-retry-context-client".to_string()),
                model: Some("honya/test".to_string()),
                choices: vec![crate::llm::Choice {
                    index: 0,
                    message: crate::llm::ResponseMessage {
                        role: Some("assistant".to_string()),
                        content: Some(content),
                        tool_calls: None,
                    },
                    finish_reason: Some("stop".to_string()),
                }],
                usage: Some(crate::llm::Usage {
                    prompt_tokens: 1,
                    completion_tokens: 1,
                    total_tokens: 2,
                    cost: 0.0,
                    cost_details: None,
                    ..Default::default()
                }),
                service_tier: None,
            })
        }
    }

    fn mock_translate_preserving_blocks(req: &crate::llm::ChatRequest) -> String {
        let source = req
            .messages
            .iter()
            .filter_map(|m| m.content.as_deref())
            .find_map(|c| {
                let (_, after) = c.split_once("<<SOURCE_JP>>\n")?;
                let (body, _) = after.split_once("\n<<END_SOURCE_JP>>")?;
                Some(body)
            });
        let Some(source) = source else {
            return "ข้อความแปลต่อ".to_string();
        };
        let mut blocks = Vec::new();
        let mut cur = Vec::new();
        for line in source.split('\n') {
            if line.trim().is_empty() {
                if !cur.is_empty() {
                    blocks.push(cur.join("\n"));
                    cur.clear();
                }
            } else {
                cur.push(line);
            }
        }
        if !cur.is_empty() {
            blocks.push(cur.join("\n"));
        }
        if blocks.is_empty() {
            return "ข้อความแปลต่อ".to_string();
        }
        blocks
            .into_iter()
            .map(|block| {
                let trimmed = block.trim_start();
                if trimmed == "---" {
                    "---".to_string()
                } else if trimmed.starts_with('#') {
                    let hashes: String = trimmed.chars().take_while(|c| *c == '#').collect();
                    format!("{hashes} หัวข้อจำลอง")
                } else {
                    "ข้อความแปลต่อ".to_string()
                }
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    #[async_trait::async_trait]
    impl crate::llm::client::LlmClient for CountingClient {
        async fn chat(
            &self,
            req: &crate::llm::ChatRequest,
        ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
            let schema_name = match &req.response_format {
                Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                    Some(json_schema.name.clone())
                }
                _ => None,
            };
            self.schemas.lock().unwrap().push(schema_name.clone());

            let content = match schema_name.as_deref() {
                Some("translation_result") => serde_json::json!({
                    "thought_process": {
                        "scene_analysis": "(test)",
                        "glossary_check": "(test)"
                    },
                    "translated_text": mock_translate_preserving_blocks(req),
                    "new_characters": [],
                    "new_terms": [],
                    "continuity_notes": []
                })
                .to_string(),
                Some("review_result") => serde_json::json!({
                    "status": "approve",
                    "feedback": []
                })
                .to_string(),
                _ => "(test orchestrator: no tools)".to_string(),
            };

            Ok(crate::llm::ChatResponse {
                id: Some("counting-client".to_string()),
                model: Some("honya/test".to_string()),
                choices: vec![crate::llm::Choice {
                    index: 0,
                    message: crate::llm::ResponseMessage {
                        role: Some("assistant".to_string()),
                        content: Some(content),
                        tool_calls: None,
                    },
                    finish_reason: Some("stop".to_string()),
                }],
                usage: Some(crate::llm::Usage {
                    prompt_tokens: 1,
                    completion_tokens: 1,
                    total_tokens: 2,
                    cost: 0.0,
                    cost_details: None,
                    ..Default::default()
                }),
                service_tier: None,
            })
        }
    }

    #[derive(Clone, Copy)]
    enum MetadataMutation {
        None,
        RelevantGlossary,
        IrrelevantGlossary,
    }

    struct LookaheadTestClient {
        ws: Workspace,
        mutation: MetadataMutation,
        translator_calls: AtomicU32,
        reviewer_calls: AtomicU32,
        orchestrator_calls: AtomicU32,
        orchestrator_active: AtomicBool,
        overlapped: AtomicBool,
    }

    impl LookaheadTestClient {
        fn new(ws: Workspace, mutation: MetadataMutation) -> Self {
            Self {
                ws,
                mutation,
                translator_calls: AtomicU32::new(0),
                reviewer_calls: AtomicU32::new(0),
                orchestrator_calls: AtomicU32::new(0),
                orchestrator_active: AtomicBool::new(false),
                overlapped: AtomicBool::new(false),
            }
        }

        fn response(content: String, usage: Usage) -> crate::llm::ChatResponse {
            crate::llm::ChatResponse {
                id: Some("lookahead-test".to_string()),
                model: Some("honya/test".to_string()),
                choices: vec![crate::llm::Choice {
                    index: 0,
                    message: crate::llm::ResponseMessage {
                        role: Some("assistant".to_string()),
                        content: Some(content),
                        tool_calls: None,
                    },
                    finish_reason: Some("stop".to_string()),
                }],
                usage: Some(usage),
                service_tier: None,
            }
        }
    }

    #[async_trait::async_trait]
    impl crate::llm::client::LlmClient for LookaheadTestClient {
        async fn chat(
            &self,
            req: &crate::llm::ChatRequest,
        ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
            let schema = match &req.response_format {
                Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                    Some(json_schema.name.as_str())
                }
                _ => None,
            };
            match schema {
                Some("translation_result") => {
                    self.translator_calls.fetch_add(1, Ordering::Relaxed);
                    let prompt = req
                        .messages
                        .iter()
                        .filter_map(|message| message.content.as_deref())
                        .collect::<Vec<_>>()
                        .join("\n");
                    if self.orchestrator_active.load(Ordering::Relaxed) {
                        self.overlapped.store(true, Ordering::Relaxed);
                    }
                    if prompt.contains("魔剣") {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                        if self.orchestrator_active.load(Ordering::Relaxed) {
                            self.overlapped.store(true, Ordering::Relaxed);
                        }
                    }
                    let source_jp = prompt
                        .split("<<SOURCE_JP>>")
                        .nth(1)
                        .unwrap_or("")
                        .split("<<END_SOURCE_JP>>")
                        .next()
                        .unwrap_or("");
                    // Match on the translated chunk only: the source window
                    // carries neighbouring chunks for pronoun flow.
                    let translated = if !source_jp.contains("魔剣") {
                        "ข้อความแปลแรก"
                    } else if prompt.contains("ดาบมาร") {
                        "เขาชักดาบมารออกมา"
                    } else {
                        "ร่างเก่าที่ห้ามแสดง"
                    };
                    Ok(Self::response(
                        serde_json::json!({
                            "thought_process": {
                                "scene_analysis": "วิเคราะห์",
                                "glossary_check": "ตรวจศัพท์"
                            },
                            "translated_text": translated,
                            "pov": "",
                            "new_characters": [],
                            "new_terms": [],
                            "continuity_notes": []
                        })
                        .to_string(),
                        Usage {
                            prompt_tokens: 4,
                            completion_tokens: 6,
                            total_tokens: 10,
                            ..Usage::default()
                        },
                    ))
                }
                Some("review_result") => {
                    self.reviewer_calls.fetch_add(1, Ordering::Relaxed);
                    Ok(Self::response(
                        serde_json::json!({
                            "status": "approve",
                            "feedback": []
                        })
                        .to_string(),
                        Usage {
                            prompt_tokens: 1,
                            completion_tokens: 1,
                            total_tokens: 2,
                            ..Usage::default()
                        },
                    ))
                }
                _ => {
                    let call = self.orchestrator_calls.fetch_add(1, Ordering::Relaxed);
                    self.orchestrator_active.store(true, Ordering::Relaxed);
                    if call == 0 {
                        match self.mutation {
                            MetadataMutation::None => {}
                            MetadataMutation::RelevantGlossary => {
                                glossary::upsert(&self.ws, term("魔剣", "ดาบมาร")).unwrap();
                            }
                            MetadataMutation::IrrelevantGlossary => {
                                glossary::upsert(&self.ws, term("聖剣", "ดาบศักดิ์สิทธิ์")).unwrap();
                            }
                        }
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    self.orchestrator_active.store(false, Ordering::Relaxed);
                    Ok(Self::response(
                        "metadata complete".to_string(),
                        Usage {
                            prompt_tokens: 1,
                            completion_tokens: 2,
                            total_tokens: 3,
                            ..Usage::default()
                        },
                    ))
                }
            }
        }
    }

    struct TwoChunkRun {
        translated: String,
        events: Vec<AppEvent>,
        translator_calls: u32,
        reviewer_calls: u32,
        orchestrator_calls: u32,
        usage: UsageStats,
        overlapped: bool,
    }

    async fn run_two_chunks(
        tag: &str,
        parallel_lookahead: bool,
        mutation: MetadataMutation,
    ) -> TwoChunkRun {
        let (base, ws) = temp_ws(tag);
        let client = Arc::new(LookaheadTestClient::new(ws.clone(), mutation));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let cfg = AppConfig {
            max_attempts: 1,
            parallel_lookahead,
            prepass_extract: false,
            coherence_check: false,
            ..AppConfig::default()
        };
        let ctx = PipelineCtx {
            clients: ClientSet::single(client.clone() as Arc<dyn LlmClient>),
            ws: ws.clone(),
            models: ModelSet::default(),
            cfg: cfg.clone(),
            target_language: TargetLanguage::Thai,
            source_language: SourceLanguage::Auto,
            tx: EventTx(tx),
            ctl: RunControl::new(),
            queue: ChapterQueue::default(),
        };
        let chunks = [
            Chunk {
                index: 0,
                // Unknown katakana name: the metadata turn must run so the
                // Orchestrator can index it (see the prefilter).
                text: "彼はナイトホークを抜いた。".to_string(),
                est_tokens: 8,
            },
            Chunk {
                index: 1,
                text: "彼は魔剣を抜いた。".to_string(),
                est_tokens: 9,
            },
        ];
        let wd = Watchdog::new(&cfg);
        let mut acc = Acc::default();
        let mut state = LookaheadState::new(&cfg);
        let owner = LookaheadOwner::default();
        let mut prepared = None;
        let mut pov = None;

        process_chunk_with_lookahead(
            &ctx,
            1,
            &chunks[0],
            &mut acc,
            &wd,
            &mut pov,
            None,
            None,
            Some(&chunks[1]),
            None,
            &mut state,
            &mut prepared,
            &owner,
        )
        .await
        .unwrap();
        process_chunk_with_lookahead(
            &ctx,
            1,
            &chunks[1],
            &mut acc,
            &wd,
            &mut pov,
            Some(&chunks[0].text),
            prepared.take(),
            None,
            None,
            &mut state,
            &mut prepared,
            &owner,
        )
        .await
        .unwrap();
        abort_owned_lookahead(&ctx, &owner, &mut acc, &mut state, "test cleanup").await;

        let translated = translation::read_translated(&ws, 1).await;
        let mut events = Vec::new();
        while let Ok(event) = rx.try_recv() {
            events.push(event);
        }
        let result = TwoChunkRun {
            translated,
            events,
            translator_calls: client.translator_calls.load(Ordering::Relaxed),
            reviewer_calls: client.reviewer_calls.load(Ordering::Relaxed),
            orchestrator_calls: client.orchestrator_calls.load(Ordering::Relaxed),
            usage: acc.run,
            overlapped: client.overlapped.load(Ordering::Relaxed),
        };
        let _ = std::fs::remove_dir_all(&base);
        result
    }

    fn non_log_event_trace(events: &[AppEvent]) -> Vec<String> {
        events
            .iter()
            .filter(|event| !matches!(event, AppEvent::Log { .. }))
            .map(|event| format!("{event:?}"))
            .collect()
    }

    #[tokio::test]
    async fn lookahead_matches_sequential_output_and_authoritative_events() {
        let sequential =
            run_two_chunks("lookahead_parity_off", false, MetadataMutation::None).await;
        let parallel = run_two_chunks("lookahead_parity_on", true, MetadataMutation::None).await;

        assert_eq!(parallel.translated, sequential.translated);
        assert_eq!(
            non_log_event_trace(&parallel.events),
            non_log_event_trace(&sequential.events)
        );
        assert_eq!(parallel.usage.tokens.total, sequential.usage.tokens.total);
        assert_eq!(parallel.usage.tool_calls, sequential.usage.tool_calls);
        assert_eq!(parallel.usage.cost_usd, sequential.usage.cost_usd);
        assert_eq!(parallel.translator_calls, 2);
        assert!(
            parallel.overlapped,
            "next Translator should overlap metadata"
        );
        assert!(parallel.events.iter().any(|event| matches!(
            event,
            AppEvent::Log { msg, .. } if msg.contains("lookahead reused")
        )));
    }

    #[tokio::test]
    async fn relevant_metadata_invalidates_and_hides_completed_draft() {
        let run = run_two_chunks(
            "lookahead_relevant_metadata",
            true,
            MetadataMutation::RelevantGlossary,
        )
        .await;

        assert_eq!(run.translator_calls, 3, "stale draft must be replaced");
        assert_eq!(run.reviewer_calls, 2);
        // Chunk 1 names nothing new, so its metadata turn is skipped.
        assert_eq!(run.orchestrator_calls, 1);
        assert_eq!(
            run.usage.tokens.total, 37,
            "discarded completed usage counts"
        );
        assert!(run.translated.contains("เขาชักดาบมารออกมา"));
        assert!(!run.translated.contains("ร่างเก่าที่ห้ามแสดง"));
        assert!(!run.events.iter().any(|event| match event {
            AppEvent::StreamDelta { delta, .. } => delta.contains("ร่างเก่าที่ห้ามแสดง"),
            AppEvent::TranslatorReturned {
                translated_preview, ..
            } => translated_preview.contains("ร่างเก่าที่ห้ามแสดง"),
            _ => false,
        }));
        assert!(run.events.iter().any(|event| matches!(
            event,
            AppEvent::Log { msg, .. } if msg.contains("canonical Translator input changed")
        )));
    }

    #[tokio::test]
    async fn irrelevant_metadata_keeps_exact_draft_and_replays_once() {
        let run = run_two_chunks(
            "lookahead_irrelevant_metadata",
            true,
            MetadataMutation::IrrelevantGlossary,
        )
        .await;

        assert_eq!(run.translator_calls, 2);
        assert_eq!(run.usage.tokens.total, 27);
        assert!(run.translated.contains("ร่างเก่าที่ห้ามแสดง"));
        let stream_events = run
            .events
            .iter()
            .filter(|event| {
                matches!(
                    event,
                    AppEvent::StreamDelta { chunk: 1, delta, .. }
                        if delta.contains("ร่างเก่าที่ห้ามแสดง")
                )
            })
            .count();
        assert_eq!(
            stream_events, 1,
            "promoted stream must not duplicate preview"
        );
        assert!(run.events.iter().any(|event| matches!(
            event,
            AppEvent::TranslatorReturned {
                chunk: 1,
                translated_preview,
                ..
            } if translated_preview.is_empty()
        )));
    }

    #[tokio::test]
    async fn canonical_input_tracks_prompt_relevant_workspace_metadata_only() {
        let (base, ws) = temp_ws("lookahead_canonical_metadata");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let ctx = PipelineCtx {
            clients: ClientSet::default(),
            ws: ws.clone(),
            models: ModelSet::default(),
            cfg: AppConfig::default(),
            target_language: TargetLanguage::Thai,
            source_language: SourceLanguage::Auto,
            tx: EventTx(tx),
            ctl: RunControl::new(),
            queue: ChapterQueue::default(),
        };
        let chunk = Chunk {
            index: 1,
            text: "アリスは魔剣を抜いた。".to_string(),
            est_tokens: 10,
        };

        let baseline = fresh_translator_input(&ctx, 1, &chunk, None, None, None).await.0;
        glossary::upsert(&ws, term("聖剣", "ดาบศักดิ์สิทธิ์")).unwrap();
        let irrelevant_term = fresh_translator_input(&ctx, 1, &chunk, None, None, None).await.0;
        assert_eq!(baseline, irrelevant_term);

        glossary::upsert(&ws, term("魔剣", "ดาบมาร")).unwrap();
        let glossary_changed = fresh_translator_input(&ctx, 1, &chunk, None, None, None).await.0;
        assert_ne!(irrelevant_term, glossary_changed);

        characters::upsert(&ws, character("alice", "アリス", "อลิซ")).unwrap();
        let character_changed = fresh_translator_input(&ctx, 1, &chunk, None, None, None).await.0;
        assert_ne!(glossary_changed, character_changed);

        crate::workspace::style::append_note(&ws, "Use clipped action prose.").unwrap();
        let style_changed = fresh_translator_input(&ctx, 1, &chunk, None, None, None).await.0;
        assert_ne!(character_changed, style_changed);

        volume::set_synopsis(&ws, "剣の物語", "เรื่องราวของดาบ").unwrap();
        let synopsis_changed = fresh_translator_input(&ctx, 1, &chunk, None, None, None).await.0;
        assert_ne!(style_changed, synopsis_changed);

        volume::set_recap(&ws, "metadata not injected into Translator reference").unwrap();
        let recap_changed = fresh_translator_input(&ctx, 1, &chunk, None, None, None).await.0;
        assert_eq!(synopsis_changed, recap_changed);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[derive(Clone, Copy)]
    enum SpeculativeMode {
        RateLimited,
        Refusal,
        Repetition,
        Panic,
    }

    struct SpeculativeFailureClient {
        mode: SpeculativeMode,
        translator_calls: AtomicU32,
    }

    #[async_trait::async_trait]
    impl LlmClient for SpeculativeFailureClient {
        async fn chat(
            &self,
            req: &crate::llm::ChatRequest,
        ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
            let schema = match &req.response_format {
                Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                    Some(json_schema.name.as_str())
                }
                _ => None,
            };
            match schema {
                Some("translation_result") => {
                    let call = self.translator_calls.fetch_add(1, Ordering::Relaxed) + 1;
                    let speculative_failure = match self.mode {
                        SpeculativeMode::RateLimited => call == 2 || call == 4,
                        _ => call == 2,
                    };
                    if speculative_failure {
                        match self.mode {
                            SpeculativeMode::RateLimited => {
                                return Err(crate::llm::client::LlmError::RateLimited {
                                    retry_after: 0,
                                    message: "test pressure".to_string(),
                                });
                            }
                            SpeculativeMode::Panic => panic!("speculative task panic"),
                            SpeculativeMode::Refusal | SpeculativeMode::Repetition => {}
                        }
                    }
                    let translated = if speculative_failure {
                        match self.mode {
                            SpeculativeMode::Refusal => {
                                "I'm sorry, but I cannot translate this due to content policy."
                                    .to_string()
                            }
                            SpeculativeMode::Repetition => "ก็ได้ครับ".repeat(20),
                            SpeculativeMode::RateLimited | SpeculativeMode::Panic => unreachable!(),
                        }
                    } else {
                        "ข้อความแปลที่สะอาด".to_string()
                    };
                    Ok(LookaheadTestClient::response(
                        serde_json::json!({
                            "thought_process": {
                                "scene_analysis": "วิเคราะห์",
                                "glossary_check": "ตรวจศัพท์"
                            },
                            "translated_text": translated,
                            "pov": "",
                            "new_characters": [],
                            "new_terms": [],
                            "continuity_notes": []
                        })
                        .to_string(),
                        Usage {
                            prompt_tokens: 4,
                            completion_tokens: 6,
                            total_tokens: 10,
                            ..Usage::default()
                        },
                    ))
                }
                Some("review_result") => Ok(LookaheadTestClient::response(
                    serde_json::json!({"status": "approve", "feedback": []}).to_string(),
                    Usage {
                        prompt_tokens: 1,
                        completion_tokens: 1,
                        total_tokens: 2,
                        ..Usage::default()
                    },
                )),
                _ => {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    Ok(LookaheadTestClient::response(
                        "metadata complete".to_string(),
                        Usage {
                            prompt_tokens: 1,
                            completion_tokens: 2,
                            total_tokens: 3,
                            ..Usage::default()
                        },
                    ))
                }
            }
        }
    }

    struct FailureRun {
        events: Vec<AppEvent>,
        translated: String,
        translator_calls: u32,
        usage: UsageStats,
        lookahead_enabled: bool,
    }

    async fn run_speculative_mode(
        tag: &str,
        mode: SpeculativeMode,
        chunk_count: usize,
        max_attempts: u32,
    ) -> FailureRun {
        let (base, ws) = temp_ws(tag);
        let client = Arc::new(SpeculativeFailureClient {
            mode,
            translator_calls: AtomicU32::new(0),
        });
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let cfg = AppConfig {
            max_attempts,
            parallel_lookahead: true,
            prepass_extract: false,
            coherence_check: false,
            ..AppConfig::default()
        };
        let ctx = PipelineCtx {
            clients: ClientSet::single(client.clone() as Arc<dyn LlmClient>),
            ws: ws.clone(),
            models: ModelSet::default(),
            cfg: cfg.clone(),
            target_language: TargetLanguage::Thai,
            source_language: SourceLanguage::Auto,
            tx: EventTx(tx),
            ctl: RunControl::new(),
            queue: ChapterQueue::default(),
        };
        let chunks: Vec<Chunk> = (0..chunk_count)
            .map(|index| Chunk {
                index,
                text: format!("これは第{}の文です。", index + 1),
                est_tokens: 8,
            })
            .collect();
        let wd = Watchdog::new(&cfg);
        let owner = LookaheadOwner::default();
        let mut state = LookaheadState::new(&cfg);
        let mut acc = Acc::default();
        let mut prepared = None;
        let mut pov = None;

        for (index, chunk) in chunks.iter().enumerate() {
            let mut next_prepared = None;
            process_chunk_with_lookahead(
                &ctx,
                1,
                chunk,
                &mut acc,
                &wd,
                &mut pov,
                index
                    .checked_sub(1)
                    .map(|previous| chunks[previous].text.as_str()),
                prepared.take(),
                chunks.get(index + 1),
                chunks.get(index + 2).map(|next| next.text.as_str()),
                &mut state,
                &mut next_prepared,
                &owner,
            )
            .await
            .unwrap();
            prepared = next_prepared;
        }
        if let Some(draft) = prepared.take() {
            discard_prepared_lookahead(&ctx, draft, &mut acc, &mut state, "test cleanup").await;
        }
        abort_owned_lookahead(&ctx, &owner, &mut acc, &mut state, "test cleanup").await;

        let translated = translation::read_translated(&ws, 1).await;
        let mut events = Vec::new();
        while let Ok(event) = rx.try_recv() {
            events.push(event);
        }
        let result = FailureRun {
            events,
            translated,
            translator_calls: client.translator_calls.load(Ordering::Relaxed),
            usage: acc.run,
            lookahead_enabled: state.enabled,
        };
        let _ = std::fs::remove_dir_all(&base);
        result
    }

    #[tokio::test]
    async fn repeated_rate_limits_disable_lookahead_and_fall_back() {
        let run =
            run_speculative_mode("lookahead_rate_limit", SpeculativeMode::RateLimited, 3, 1).await;

        assert_eq!(run.translator_calls, 5);
        assert!(!run.lookahead_enabled);
        // Three metadata turns are skipped by the prefilter (no discoveries,
        // nothing new to index), so 9 usage tokens never happen.
        assert_eq!(run.usage.tokens.total, 36);
        assert!(run.events.iter().any(|event| matches!(
            event,
            AppEvent::Log { msg, .. } if msg.contains("disabled for this run")
        )));
    }

    struct AlwaysRateLimitedClient;

    #[async_trait::async_trait]
    impl LlmClient for AlwaysRateLimitedClient {
        async fn chat(
            &self,
            _req: &crate::llm::ChatRequest,
        ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
            Err(crate::llm::client::LlmError::RateLimited {
                retry_after: 0,
                message: "persistent limit".to_string(),
            })
        }

        async fn chat_stream(
            &self,
            req: &crate::llm::ChatRequest,
            _on_delta: &mut (dyn for<'a> FnMut(crate::llm::StreamDelta<'a>) + Send),
        ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
            self.chat(req).await
        }
    }

    #[tokio::test]
    async fn exhausted_rate_limits_abort_without_saving_chunk() {
        let (base, ws) = temp_ws("rate_limit_abort");
        let client = Arc::new(AlwaysRateLimitedClient);
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let cfg = AppConfig {
            max_attempts: 3,
            parallel_lookahead: false,
            prepass_extract: false,
            coherence_check: false,
            ..AppConfig::default()
        };
        let ctx = PipelineCtx {
            clients: ClientSet::single(client as Arc<dyn LlmClient>),
            ws: ws.clone(),
            models: ModelSet::default(),
            cfg: cfg.clone(),
            target_language: TargetLanguage::Thai,
            source_language: SourceLanguage::Auto,
            tx: EventTx(tx),
            ctl: RunControl::new(),
            queue: ChapterQueue::default(),
        };
        let chunk = Chunk {
            index: 0,
            text: "これはテストです。".to_string(),
            est_tokens: 8,
        };
        let wd = Watchdog::new(&cfg);
        let owner = LookaheadOwner::default();
        let mut state = LookaheadState::new(&cfg);
        let mut acc = Acc::default();
        let mut next_prepared = None;

        let outcome = process_chunk_with_lookahead(
            &ctx,
            1,
            &chunk,
            &mut acc,
            &wd,
            &mut None,
            None,
            None,
            None,
            None,
            &mut state,
            &mut next_prepared,
            &owner,
        )
        .await
        .expect("process_chunk");

        match outcome {
            ChunkOutcome::Aborted { reason } => {
                assert!(reason.contains("rate limited"));
                assert!(reason.contains("aborting run"));
            }
            ChunkOutcome::Committed | ChunkOutcome::NeedsReview => {
                panic!("rate-limit exhaustion must abort without committing")
            }
        }

        let translated = translation::read_translated(&ws, 1).await;
        assert!(
            translated.trim().is_empty(),
            "must not save a NeedsReview stub: {translated}"
        );
        assert!(!translated.contains(translation::REVIEW_NEEDED_MARKER));

        let mut events = Vec::new();
        while let Ok(event) = rx.try_recv() {
            events.push(event);
        }
        assert!(events.iter().any(|event| matches!(
            event,
            AppEvent::Log { level: LogLevel::Error, msg, .. } if msg.contains("rate limited")
        )));
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, AppEvent::ChunkNeedsReview { .. }))
        );
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, AppEvent::ChunkCommitted { .. }))
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn promoted_refusal_uses_the_authoritative_retry_loop() {
        let run = run_speculative_mode("lookahead_refusal", SpeculativeMode::Refusal, 2, 2).await;

        assert_eq!(run.translator_calls, 3);
        assert!(run.lookahead_enabled);
        assert!(!run.translated.contains("content policy"));
        assert!(run.events.iter().any(|event| matches!(
            event,
            AppEvent::ChunkRetry { feedback, .. }
                if feedback.contains("previous output was a refusal")
        )));
    }

    #[tokio::test]
    async fn speculative_repetition_is_discarded_before_preview_or_review() {
        let run =
            run_speculative_mode("lookahead_repetition", SpeculativeMode::Repetition, 2, 1).await;

        assert_eq!(run.translator_calls, 3);
        // Both metadata turns are skipped by the prefilter (no discoveries),
        // so 6 usage tokens never happen.
        assert_eq!(run.usage.tokens.total, 34);
        assert!(!run.events.iter().any(|event| matches!(
            event,
            AppEvent::StreamDelta { delta, .. } if delta.contains("ก็ได้ครับก็ได้ครับ")
        )));
    }

    #[tokio::test]
    async fn speculative_task_panic_falls_back_without_failing_the_chunk() {
        let run = run_speculative_mode("lookahead_panic", SpeculativeMode::Panic, 2, 1).await;

        assert_eq!(run.translator_calls, 3);
        assert!(run.translated.contains("ข้อความแปลที่สะอาด"));
        assert!(run.events.iter().any(|event| matches!(
            event,
            AppEvent::Log { msg, .. } if msg.contains("task failed")
        )));
    }

    struct CancellationGuard(Arc<AtomicBool>);

    impl Drop for CancellationGuard {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }

    struct HangingLookaheadClient {
        translator_calls: AtomicU32,
        speculative_started: Arc<AtomicBool>,
        speculative_cancelled: Arc<AtomicBool>,
    }

    #[async_trait::async_trait]
    impl LlmClient for HangingLookaheadClient {
        async fn chat(
            &self,
            req: &crate::llm::ChatRequest,
        ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
            let schema = match &req.response_format {
                Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                    Some(json_schema.name.as_str())
                }
                _ => None,
            };
            match schema {
                Some("translation_result") => {
                    let call = self.translator_calls.fetch_add(1, Ordering::Relaxed) + 1;
                    if call == 2 {
                        self.speculative_started.store(true, Ordering::Relaxed);
                        let _guard = CancellationGuard(Arc::clone(&self.speculative_cancelled));
                        std::future::pending::<()>().await;
                        unreachable!();
                    }
                    Ok(LookaheadTestClient::response(
                        serde_json::json!({
                            "thought_process": {
                                "scene_analysis": "วิเคราะห์",
                                "glossary_check": "ตรวจศัพท์"
                            },
                            "translated_text": "ข้อความแปลแรก",
                            "pov": "",
                            "new_characters": [],
                            "new_terms": [],
                            "continuity_notes": []
                        })
                        .to_string(),
                        Usage {
                            prompt_tokens: 4,
                            completion_tokens: 6,
                            total_tokens: 10,
                            ..Usage::default()
                        },
                    ))
                }
                Some("review_result") => Ok(LookaheadTestClient::response(
                    serde_json::json!({"status": "approve", "feedback": []}).to_string(),
                    Usage {
                        prompt_tokens: 1,
                        completion_tokens: 1,
                        total_tokens: 2,
                        ..Usage::default()
                    },
                )),
                _ => {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                    Ok(LookaheadTestClient::response(
                        "metadata complete".to_string(),
                        Usage {
                            prompt_tokens: 1,
                            completion_tokens: 2,
                            total_tokens: 3,
                            ..Usage::default()
                        },
                    ))
                }
            }
        }
    }

    #[derive(Clone, Copy)]
    enum CancellationKind {
        Pause,
        Stop,
        WatchdogReset,
    }

    async fn assert_lookahead_cancellation(kind: CancellationKind) {
        let tag = match kind {
            CancellationKind::Pause => "lookahead_cancel_pause",
            CancellationKind::Stop => "lookahead_cancel_stop",
            CancellationKind::WatchdogReset => "lookahead_cancel_watchdog",
        };
        let (base, ws) = temp_ws(tag);
        let started = Arc::new(AtomicBool::new(false));
        let cancelled = Arc::new(AtomicBool::new(false));
        let client = Arc::new(HangingLookaheadClient {
            translator_calls: AtomicU32::new(0),
            speculative_started: Arc::clone(&started),
            speculative_cancelled: Arc::clone(&cancelled),
        });
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let cfg = AppConfig {
            max_attempts: 1,
            parallel_lookahead: true,
            prepass_extract: false,
            coherence_check: false,
            ..AppConfig::default()
        };
        let ctx = PipelineCtx {
            clients: ClientSet::single(client as Arc<dyn LlmClient>),
            ws,
            models: ModelSet::default(),
            cfg: cfg.clone(),
            target_language: TargetLanguage::Thai,
            source_language: SourceLanguage::Auto,
            tx: EventTx(tx),
            ctl: RunControl::new(),
            queue: ChapterQueue::default(),
        };
        let first = Chunk {
            index: 0,
            text: "最初の文。".to_string(),
            est_tokens: 5,
        };
        let second = Chunk {
            index: 1,
            text: "次の文。".to_string(),
            est_tokens: 5,
        };
        let wd = Watchdog::new(&cfg);
        let owner = LookaheadOwner::default();
        let mut state = LookaheadState::new(&cfg);
        let mut acc = Acc::default();
        let mut prepared = None;
        process_chunk_with_lookahead(
            &ctx,
            1,
            &first,
            &mut acc,
            &wd,
            &mut None,
            None,
            None,
            Some(&second),
            None,
            &mut state,
            &mut prepared,
            &owner,
        )
        .await
        .unwrap();

        for _ in 0..50 {
            if started.load(Ordering::Relaxed) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        assert!(started.load(Ordering::Relaxed));

        match kind {
            CancellationKind::Pause => {
                ctx.ctl.toggle_pause();
                discard_prepared_lookahead(
                    &ctx,
                    prepared.take().unwrap(),
                    &mut acc,
                    &mut state,
                    "the run paused",
                )
                .await;
            }
            CancellationKind::Stop => {
                ctx.ctl.stop();
                discard_prepared_lookahead(
                    &ctx,
                    prepared.take().unwrap(),
                    &mut acc,
                    &mut state,
                    "the run stopped",
                )
                .await;
            }
            CancellationKind::WatchdogReset => {
                abort_owned_lookahead(
                    &ctx,
                    &owner,
                    &mut acc,
                    &mut state,
                    "the chapter watchdog reset the attempt",
                )
                .await;
                drop(prepared.take());
            }
        }

        assert!(cancelled.load(Ordering::Relaxed), "task future was dropped");
        assert!(owner.take().is_none(), "JoinHandle owner must be empty");
        let mut saw_cancelled = false;
        while let Ok(event) = rx.try_recv() {
            if matches!(event, AppEvent::Log { msg, .. } if msg.contains("lookahead cancelled")) {
                saw_cancelled = true;
            }
        }
        assert!(saw_cancelled);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn pause_stop_and_watchdog_reset_abort_and_await_lookahead() {
        assert_lookahead_cancellation(CancellationKind::Pause).await;
        assert_lookahead_cancellation(CancellationKind::Stop).await;
        assert_lookahead_cancellation(CancellationKind::WatchdogReset).await;
    }

    struct PartialLookaheadClient {
        translator_calls: AtomicU32,
    }

    impl PartialLookaheadClient {
        fn schema(req: &crate::llm::ChatRequest) -> Option<&str> {
            match &req.response_format {
                Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                    Some(json_schema.name.as_str())
                }
                _ => None,
            }
        }
    }

    #[async_trait::async_trait]
    impl LlmClient for PartialLookaheadClient {
        async fn chat(
            &self,
            req: &crate::llm::ChatRequest,
        ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
            match Self::schema(req) {
                Some("translation_result") => {
                    self.translator_calls.fetch_add(1, Ordering::Relaxed);
                    Ok(LookaheadTestClient::response(
                        serde_json::json!({
                            "thought_process": {
                                "scene_analysis": "วิเคราะห์",
                                "glossary_check": "ตรวจศัพท์"
                            },
                            "translated_text": "ข้อความสมบูรณ์",
                            "pov": "",
                            "new_characters": [],
                            "new_terms": [],
                            "continuity_notes": []
                        })
                        .to_string(),
                        Usage {
                            prompt_tokens: 4,
                            completion_tokens: 6,
                            total_tokens: 10,
                            ..Usage::default()
                        },
                    ))
                }
                Some("review_result") => Ok(LookaheadTestClient::response(
                    serde_json::json!({"status": "approve", "feedback": []}).to_string(),
                    Usage {
                        prompt_tokens: 1,
                        completion_tokens: 1,
                        total_tokens: 2,
                        ..Usage::default()
                    },
                )),
                _ => {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    Ok(LookaheadTestClient::response(
                        "metadata complete".to_string(),
                        Usage {
                            prompt_tokens: 1,
                            completion_tokens: 2,
                            total_tokens: 3,
                            ..Usage::default()
                        },
                    ))
                }
            }
        }

        async fn chat_stream(
            &self,
            req: &crate::llm::ChatRequest,
            on_delta: &mut (dyn for<'a> FnMut(crate::llm::StreamDelta<'a>) + Send),
        ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
            if Self::schema(req) == Some("translation_result")
                && self.translator_calls.load(Ordering::Relaxed) == 1
            {
                self.translator_calls.fetch_add(1, Ordering::Relaxed);
                on_delta(crate::llm::StreamDelta::Content(
                    r#"{"thought_process":{"scene_analysis":"","glossary_check":""},"translated_text":"ร่างบางส่วน"#,
                ));
                return Err(crate::llm::client::LlmError::Api {
                    status: 0,
                    message: "stream interrupted".to_string(),
                });
            }

            let response = self.chat(req).await?;
            if let Some(content) = response
                .choices
                .first()
                .and_then(|choice| choice.message.content.as_deref())
            {
                on_delta(crate::llm::StreamDelta::Content(content));
            }
            Ok(response)
        }
    }

    #[tokio::test]
    async fn partial_speculative_stream_is_hidden_and_rerun_sequentially() {
        let (base, ws) = temp_ws("lookahead_partial_stream");
        let client = Arc::new(PartialLookaheadClient {
            translator_calls: AtomicU32::new(0),
        });
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let cfg = AppConfig {
            max_attempts: 1,
            parallel_lookahead: true,
            prepass_extract: false,
            coherence_check: false,
            ..AppConfig::default()
        };
        let ctx = PipelineCtx {
            clients: ClientSet::single(client.clone() as Arc<dyn LlmClient>),
            ws: ws.clone(),
            models: ModelSet::default(),
            cfg: cfg.clone(),
            target_language: TargetLanguage::Thai,
            source_language: SourceLanguage::Auto,
            tx: EventTx(tx),
            ctl: RunControl::new(),
            queue: ChapterQueue::default(),
        };
        let chunks = [
            Chunk {
                index: 0,
                text: "最初の文。".to_string(),
                est_tokens: 5,
            },
            Chunk {
                index: 1,
                text: "次の文。".to_string(),
                est_tokens: 5,
            },
        ];
        let wd = Watchdog::new(&cfg);
        let owner = LookaheadOwner::default();
        let mut state = LookaheadState::new(&cfg);
        let mut acc = Acc::default();
        let mut prepared = None;
        let mut pov = None;
        process_chunk_with_lookahead(
            &ctx,
            1,
            &chunks[0],
            &mut acc,
            &wd,
            &mut pov,
            None,
            None,
            Some(&chunks[1]),
            None,
            &mut state,
            &mut prepared,
            &owner,
        )
        .await
        .unwrap();
        process_chunk_with_lookahead(
            &ctx,
            1,
            &chunks[1],
            &mut acc,
            &wd,
            &mut pov,
            Some(&chunks[0].text),
            prepared.take(),
            None,
            None,
            &mut state,
            &mut prepared,
            &owner,
        )
        .await
        .unwrap();

        assert_eq!(client.translator_calls.load(Ordering::Relaxed), 3);
        let translated = translation::read_translated(&ws, 1).await;
        assert!(translated.contains("ข้อความสมบูรณ์"));
        assert!(!translated.contains("ร่างบางส่วน"));
        while let Ok(event) = rx.try_recv() {
            assert!(!matches!(
                event,
                AppEvent::StreamDelta { delta, .. } if delta.contains("ร่างบางส่วน")
            ));
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[derive(Default)]
    struct BenchmarkClient {
        translator_prompts: Mutex<Vec<String>>,
    }

    #[async_trait::async_trait]
    impl LlmClient for BenchmarkClient {
        async fn chat(
            &self,
            req: &crate::llm::ChatRequest,
        ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
            let schema = match &req.response_format {
                Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                    Some(json_schema.name.as_str())
                }
                _ => None,
            };
            match schema {
                Some("translation_result") => {
                    self.translator_prompts.lock().unwrap().push(
                        req.messages
                            .iter()
                            .filter_map(|message| message.content.as_deref())
                            .collect::<Vec<_>>()
                            .join("\n"),
                    );
                    tokio::time::sleep(Duration::from_millis(30)).await;
                    Ok(LookaheadTestClient::response(
                        serde_json::json!({
                            "thought_process": {
                                "scene_analysis": "วิเคราะห์",
                                "glossary_check": "ตรวจศัพท์"
                            },
                            "translated_text": "ข้อความแปลสำหรับวัดเวลา",
                            "pov": "",
                            "new_characters": [],
                            "new_terms": [],
                            "continuity_notes": []
                        })
                        .to_string(),
                        Usage {
                            prompt_tokens: 4,
                            completion_tokens: 6,
                            total_tokens: 10,
                            ..Usage::default()
                        },
                    ))
                }
                Some("review_result") => {
                    tokio::time::sleep(Duration::from_millis(2)).await;
                    Ok(LookaheadTestClient::response(
                        serde_json::json!({"status": "approve", "feedback": []}).to_string(),
                        Usage {
                            prompt_tokens: 1,
                            completion_tokens: 1,
                            total_tokens: 2,
                            ..Usage::default()
                        },
                    ))
                }
                _ => {
                    tokio::time::sleep(Duration::from_millis(30)).await;
                    Ok(LookaheadTestClient::response(
                        "metadata complete".to_string(),
                        Usage {
                            prompt_tokens: 1,
                            completion_tokens: 2,
                            total_tokens: 3,
                            ..Usage::default()
                        },
                    ))
                }
            }
        }
    }

    struct BenchmarkRun {
        elapsed: Duration,
        prompts: Vec<String>,
        translated: String,
    }

    async fn benchmark_run(tag: &str, parallel_lookahead: bool) -> BenchmarkRun {
        let (base, ws) = temp_ws(tag);
        let client = Arc::new(BenchmarkClient::default());
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let cfg = AppConfig {
            max_attempts: 1,
            parallel_lookahead,
            prepass_extract: false,
            coherence_check: false,
            ..AppConfig::default()
        };
        let ctx = PipelineCtx {
            clients: ClientSet::single(client.clone() as Arc<dyn LlmClient>),
            ws: ws.clone(),
            models: ModelSet::default(),
            cfg: cfg.clone(),
            target_language: TargetLanguage::Thai,
            source_language: SourceLanguage::Auto,
            tx: EventTx(tx),
            ctl: RunControl::new(),
            queue: ChapterQueue::default(),
        };
        let chunks: Vec<Chunk> = (0..5)
            .map(|index| Chunk {
                index,
                text: format!("ベンチマーク用の第{}文。", index + 1),
                est_tokens: 8,
            })
            .collect();
        let wd = Watchdog::new(&cfg);
        let owner = LookaheadOwner::default();
        let mut state = LookaheadState::new(&cfg);
        let mut acc = Acc::default();
        let mut prepared = None;
        let mut pov = None;
        let started = Instant::now();
        for (index, chunk) in chunks.iter().enumerate() {
            let mut next_prepared = None;
            process_chunk_with_lookahead(
                &ctx,
                1,
                chunk,
                &mut acc,
                &wd,
                &mut pov,
                index
                    .checked_sub(1)
                    .map(|previous| chunks[previous].text.as_str()),
                prepared.take(),
                chunks.get(index + 1),
                chunks.get(index + 2).map(|next| next.text.as_str()),
                &mut state,
                &mut next_prepared,
                &owner,
            )
            .await
            .unwrap();
            prepared = next_prepared;
        }
        let elapsed = started.elapsed();
        abort_owned_lookahead(&ctx, &owner, &mut acc, &mut state, "benchmark cleanup").await;
        let translated = translation::read_translated(&ws, 1).await;
        let prompts = client.translator_prompts.lock().unwrap().clone();
        let _ = std::fs::remove_dir_all(&base);
        BenchmarkRun {
            elapsed,
            prompts,
            translated,
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn delayed_client_lookahead_median_improves_at_least_twenty_percent() {
        let mut sequential_times = Vec::new();
        let mut parallel_times = Vec::new();
        for run in 0..5 {
            let sequential = benchmark_run(&format!("benchmark_seq_{run}"), false).await;
            let parallel = benchmark_run(&format!("benchmark_parallel_{run}"), true).await;
            assert_eq!(parallel.prompts, sequential.prompts);
            assert_eq!(parallel.translated, sequential.translated);
            sequential_times.push(sequential.elapsed);
            parallel_times.push(parallel.elapsed);
        }
        sequential_times.sort_unstable();
        parallel_times.sort_unstable();
        let sequential_median = sequential_times[sequential_times.len() / 2];
        let parallel_median = parallel_times[parallel_times.len() / 2];

        assert!(
            parallel_median.as_nanos() * 100 <= sequential_median.as_nanos() * 80,
            "median lookahead time {parallel_median:?} must improve at least 20% over {sequential_median:?}"
        );
    }

    #[tokio::test]
    async fn local_audit_forces_retry_even_if_reviewer_approves() {
        let (base, ws) = temp_ws("audit_retry");
        let raw = "一文目。\n\n---\n\n二文目。";
        translation::write_raw(&ws, 1, raw).unwrap();

        let client = std::sync::Arc::new(AuditRetryClient::new(vec![
            "<div>一文目。</div>\n\n二文目。",
            "ประโยคแรก\n\n---\n\nประโยคที่สอง",
        ]));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let ctx = PipelineCtx {
            clients: ClientSet::single(
                client.clone() as std::sync::Arc<dyn crate::llm::client::LlmClient>
            ),
            ws: ws.clone(),
            models: crate::model::ModelSet::default(),
            cfg: crate::model::AppConfig {
                max_attempts: 2,
                ..crate::model::AppConfig::default()
            },
            target_language: TargetLanguage::Thai,
            source_language: SourceLanguage::Auto,
            tx: crate::model::EventTx(tx),
            ctl: RunControl::new(),
            queue: ChapterQueue::new(vec![]),
        };
        let mut acc = Acc::default();
        let chunk = Chunk {
            index: 0,
            text: raw.to_string(),
            est_tokens: 1,
        };

        let wd = Watchdog::new(&ctx.cfg);
        match process_chunk(&ctx, 1, &chunk, &mut acc, &wd, &mut None, None)
            .await
            .expect("process_chunk")
        {
            ChunkOutcome::Committed => {}
            ChunkOutcome::NeedsReview | ChunkOutcome::Aborted { .. } => {
                panic!("clean retry should be approved")
            }
        }

        assert_eq!(
            client.schema_calls("translation_result"),
            2,
            "audit findings should route back to the Translator"
        );
        assert_eq!(
            client.schema_calls("review_result"),
            2,
            "both attempts still pass through the Reviewer"
        );

        let translated = translation::read_translated(&ws, 1).await;
        assert!(translated.contains("ประโยคแรก"));
        assert!(!translated.contains("<div>"));

        let mut saw_audit_feedback = false;
        while let Ok(ev) = rx.try_recv() {
            if let AppEvent::ChunkRetry { feedback, .. } = ev
                && feedback.contains("Local audit")
            {
                saw_audit_feedback = true;
            }
        }
        assert!(
            saw_audit_feedback,
            "retry feedback should include local audit findings"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn punctuation_residue_is_normalized_before_audit_retry() {
        let (base, ws) = temp_ws("punctuation_residue");
        let raw = "彼女は小さく（本当に小さく）頷いた。";
        translation::write_raw(&ws, 1, raw).unwrap();

        let client =
            std::sync::Arc::new(AuditRetryClient::new(vec!["เธอพยักหน้า（เบาจริง ๆ）อย่างลังเล"]));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let ctx = PipelineCtx {
            clients: ClientSet::single(
                client.clone() as std::sync::Arc<dyn crate::llm::client::LlmClient>
            ),
            ws: ws.clone(),
            models: crate::model::ModelSet::default(),
            cfg: crate::model::AppConfig {
                max_attempts: 1,
                ..crate::model::AppConfig::default()
            },
            target_language: TargetLanguage::Thai,
            source_language: SourceLanguage::Auto,
            tx: crate::model::EventTx(tx),
            ctl: RunControl::new(),
            queue: ChapterQueue::new(vec![]),
        };
        let mut acc = Acc::default();
        let chunk = Chunk {
            index: 0,
            text: raw.to_string(),
            est_tokens: 1,
        };

        let wd = Watchdog::new(&ctx.cfg);
        match process_chunk(&ctx, 1, &chunk, &mut acc, &wd, &mut None, None)
            .await
            .expect("process_chunk")
        {
            ChunkOutcome::Committed => {}
            ChunkOutcome::NeedsReview | ChunkOutcome::Aborted { .. } => {
                panic!("normalized punctuation should be approved")
            }
        }

        assert_eq!(client.schema_calls("translation_result"), 1);
        assert_eq!(client.schema_calls("review_result"), 1);

        let translated = translation::read_translated(&ws, 1).await;
        assert!(translated.contains("(เบาจริง ๆ)"));
        assert!(!translated.contains('（'));
        assert!(!translated.contains('）'));

        while let Ok(ev) = rx.try_recv() {
            if let AppEvent::ChunkRetry { feedback, .. } = ev {
                assert!(
                    !feedback.contains("Japanese punctuation"),
                    "normalization should not spend a retry on punctuation residue: {feedback}"
                );
            }
        }

        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn repeated_stream_retries_only_the_active_chunk() {
        let (base, ws) = temp_ws("chunk_repeat_retry");
        let looped = "ก็ได้ครับ".repeat(20);
        let client = std::sync::Arc::new(AuditRetryClient::new(vec![&looped, "ข้อความแปลที่สะอาด"]));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let ctx = PipelineCtx {
            clients: ClientSet::single(
                client.clone() as std::sync::Arc<dyn crate::llm::client::LlmClient>
            ),
            ws: ws.clone(),
            models: crate::model::ModelSet::default(),
            cfg: crate::model::AppConfig {
                max_attempts: 2,
                ..crate::model::AppConfig::default()
            },
            target_language: TargetLanguage::Thai,
            source_language: SourceLanguage::Auto,
            tx: crate::model::EventTx(tx),
            ctl: RunControl::new(),
            queue: ChapterQueue::new(vec![]),
        };
        let chunk = Chunk {
            index: 0,
            text: "これは短い文です。".to_string(),
            est_tokens: 1,
        };
        let wd = Watchdog::new(&ctx.cfg);
        let mut acc = Acc::default();

        match process_chunk(&ctx, 1, &chunk, &mut acc, &wd, &mut None, None)
            .await
            .expect("process_chunk")
        {
            ChunkOutcome::Committed => {}
            ChunkOutcome::NeedsReview | ChunkOutcome::Aborted { .. } => {
                panic!("clean retry should be approved")
            }
        }

        assert_eq!(
            client.schema_calls("translation_result"),
            2,
            "the repeated stream should spend one chunk retry"
        );
        assert_eq!(
            client.schema_calls("review_result"),
            1,
            "the repeated attempt should not reach the Reviewer"
        );

        let translated = translation::read_translated(&ws, 1).await;
        assert!(translated.contains("ข้อความแปลที่สะอาด"));
        assert!(!translated.contains(&looped));

        let mut saw_chunk_retry = false;
        let mut saw_chapter_loop = false;
        while let Ok(ev) = rx.try_recv() {
            match ev {
                AppEvent::ChunkRetry { feedback, .. }
                    if feedback.contains("started repeating inside this chunk") =>
                {
                    saw_chunk_retry = true;
                }
                AppEvent::ChapterLooping { .. } => saw_chapter_loop = true,
                _ => {}
            }
        }
        assert!(
            saw_chunk_retry,
            "repetition should surface as a chunk retry"
        );
        assert!(
            !saw_chapter_loop,
            "repetition must not wipe and retranslate the whole chapter"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn translator_retry_keeps_review_feedback_after_generic_retry() {
        let (base, ws) = temp_ws("review_feedback_after_repeat");
        let looped = "ก็ได้ครับ".repeat(20);
        let client = std::sync::Arc::new(ReviewRetryContextClient::new(vec![
            "อากุริยิ้ม",
            &looped,
            "คุณอากุริยิ้ม",
        ]));
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let ctx = PipelineCtx {
            clients: ClientSet::single(
                client.clone() as std::sync::Arc<dyn crate::llm::client::LlmClient>
            ),
            ws: ws.clone(),
            models: crate::model::ModelSet::default(),
            cfg: crate::model::AppConfig {
                max_attempts: 3,
                ..crate::model::AppConfig::default()
            },
            target_language: TargetLanguage::Thai,
            source_language: SourceLanguage::Auto,
            tx: crate::model::EventTx(tx),
            ctl: RunControl::new(),
            queue: ChapterQueue::new(vec![]),
        };
        let chunk = Chunk {
            index: 0,
            text: "亜玖璃さんは笑った。".to_string(),
            est_tokens: 1,
        };
        let wd = Watchdog::new(&ctx.cfg);
        let mut acc = Acc::default();

        match process_chunk(&ctx, 1, &chunk, &mut acc, &wd, &mut None, None)
            .await
            .expect("process_chunk")
        {
            ChunkOutcome::Committed => {}
            ChunkOutcome::NeedsReview | ChunkOutcome::Aborted { .. } => {
                panic!("final retry should be approved")
            }
        }

        assert_eq!(client.schema_calls("translation_result"), 3);
        assert_eq!(client.schema_calls("review_result"), 2);

        let third_prompt = client.translator_prompt(2);
        assert!(third_prompt.contains("started repeating inside this chunk"));
        assert!(third_prompt.contains("Reviewer says use คุณอากุริ"));
        assert!(third_prompt.contains("<<REVIEWER_FEEDBACK: RETRY 3"));

        let translated = translation::read_translated(&ws, 1).await;
        assert!(translated.contains("คุณอากุริยิ้ม"));

        let _ = std::fs::remove_dir_all(&base);
    }

    /// Canned System One backend. Answers every key the gate can ask for, so it
    /// works whether or not a reference bundle made the glossary axis appear.
    struct FakeGate {
        approve: bool,
        confidence: f64,
        calls: std::sync::atomic::AtomicUsize,
    }

    impl FakeGate {
        fn new(approve: bool, confidence: f64) -> Self {
            Self {
                approve,
                confidence,
                calls: std::sync::atomic::AtomicUsize::new(0),
            }
        }
        fn calls(&self) -> usize {
            self.calls.load(std::sync::atomic::Ordering::Relaxed)
        }
    }

    #[async_trait::async_trait]
    impl crate::llm::decisions::DecisionsBackend for FakeGate {
        async fn decide(
            &self,
            _req: &crate::llm::decisions::DecisionsRequest,
        ) -> crate::llm::client::Result<crate::llm::decisions::DecisionsResponse> {
            use crate::llm::decisions::{Answer, DecisionsResponse, DecisionsUsage};
            self.calls
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let mut answers = std::collections::BTreeMap::new();
            answers.insert(
                "verdict".to_string(),
                Answer::Choice {
                    choice: if self.approve { "approve" } else { "revise" }.to_string(),
                    confidence: Some(self.confidence),
                },
            );
            answers.insert("completeness".to_string(), Answer::Noul { noul: 0.99 });
            answers.insert("glossary".to_string(), Answer::Noul { noul: 0.99 });
            answers.insert("residue".to_string(), Answer::Noul { noul: 0.01 });
            for k in ["accuracy", "fluency"] {
                answers.insert(
                    k.to_string(),
                    Answer::Score {
                        score: 1.95,
                        confidence: Some(0.95),
                    },
                );
            }
            Ok(DecisionsResponse {
                model: "typesafe/jev-1.13".to_string(),
                answers,
                usage: DecisionsUsage {
                    input_tokens: 400,
                    output_tokens: 60,
                    cost: Some(0.000018),
                },
            })
        }
    }

    fn gate_cfg(mode: crate::model::ReviewGateMode) -> crate::model::AppConfig {
        crate::model::AppConfig {
            max_attempts: 2,
            system_one: crate::model::SystemOne {
                enabled: true,
                review_gate: mode,
                ..crate::model::SystemOne::default()
            },
            ..crate::model::AppConfig::default()
        }
    }

    /// The whole point of the gate: a confident clean pass costs no reviewer call.
    #[tokio::test]
    async fn review_gate_approval_skips_the_reviewer_call() {
        let (base, ws) = temp_ws("review_gate_approves");
        // `None` is an approve in this mock; `Some(..)` would be a reject.
        let client = std::sync::Arc::new(ReviewRetryContextClient::with_review_responses(
            vec!["คุณอากุริยิ้ม"],
            vec![None],
        ));
        let gate = std::sync::Arc::new(FakeGate::new(true, 0.97));
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let ctx = PipelineCtx {
            clients: ClientSet::single(
                client.clone() as std::sync::Arc<dyn crate::llm::client::LlmClient>
            )
            .with_decisions(
                gate.clone() as std::sync::Arc<dyn crate::llm::decisions::DecisionsBackend>
            ),
            ws: ws.clone(),
            models: crate::model::ModelSet::default(),
            cfg: gate_cfg(crate::model::ReviewGateMode::Gate),
            target_language: TargetLanguage::Thai,
            source_language: SourceLanguage::Auto,
            tx: crate::model::EventTx(tx),
            ctl: RunControl::new(),
            queue: ChapterQueue::new(vec![]),
        };
        let chunk = Chunk {
            index: 0,
            text: "亜玖璃さんは笑った。".to_string(),
            est_tokens: 1,
        };
        let wd = Watchdog::new(&ctx.cfg);
        let mut acc = Acc::default();

        let outcome = process_chunk(&ctx, 1, &chunk, &mut acc, &wd, &mut None, None)
            .await
            .expect("process_chunk");
        assert!(matches!(outcome, ChunkOutcome::Committed));

        assert_eq!(gate.calls(), 1, "the gate should screen the chunk once");
        assert_eq!(
            client.schema_calls("review_result"),
            0,
            "a confident clean gate pass must skip the LLM reviewer entirely"
        );
        assert_eq!(client.schema_calls("translation_result"), 1);
        assert!(
            translation::read_translated(&ws, 1)
                .await
                .contains("คุณอากุริยิ้ม")
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    /// A gate that is not confident must change nothing about today's behaviour.
    #[tokio::test]
    async fn review_gate_deferral_falls_through_to_the_reviewer() {
        let (base, ws) = temp_ws("review_gate_defers");
        // `None` is an approve in this mock; `Some(..)` would be a reject.
        let client = std::sync::Arc::new(ReviewRetryContextClient::with_review_responses(
            vec!["คุณอากุริยิ้ม"],
            vec![None],
        ));
        let gate = std::sync::Arc::new(FakeGate::new(true, 0.20));
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let ctx = PipelineCtx {
            clients: ClientSet::single(
                client.clone() as std::sync::Arc<dyn crate::llm::client::LlmClient>
            )
            .with_decisions(
                gate.clone() as std::sync::Arc<dyn crate::llm::decisions::DecisionsBackend>
            ),
            ws: ws.clone(),
            models: crate::model::ModelSet::default(),
            cfg: gate_cfg(crate::model::ReviewGateMode::Gate),
            target_language: TargetLanguage::Thai,
            source_language: SourceLanguage::Auto,
            tx: crate::model::EventTx(tx),
            ctl: RunControl::new(),
            queue: ChapterQueue::new(vec![]),
        };
        let chunk = Chunk {
            index: 0,
            text: "亜玖璃さんは笑った。".to_string(),
            est_tokens: 1,
        };
        let wd = Watchdog::new(&ctx.cfg);
        let mut acc = Acc::default();

        let outcome = process_chunk(&ctx, 1, &chunk, &mut acc, &wd, &mut None, None)
            .await
            .expect("process_chunk");
        assert!(matches!(outcome, ChunkOutcome::Committed));

        assert_eq!(gate.calls(), 1);
        assert_eq!(
            client.schema_calls("review_result"),
            1,
            "a low-confidence gate result must still get a real review"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn empty_reviewer_reject_retries_reviewer_not_translator() {
        let (base, ws) = temp_ws("empty_reviewer_reject");
        let client = std::sync::Arc::new(ReviewRetryContextClient::with_review_responses(
            vec!["คุณอากุริยิ้ม"],
            vec![Some(vec![]), None],
        ));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let ctx = PipelineCtx {
            clients: ClientSet::single(
                client.clone() as std::sync::Arc<dyn crate::llm::client::LlmClient>
            ),
            ws: ws.clone(),
            models: crate::model::ModelSet::default(),
            cfg: crate::model::AppConfig {
                max_attempts: 2,
                ..crate::model::AppConfig::default()
            },
            target_language: TargetLanguage::Thai,
            source_language: SourceLanguage::Auto,
            tx: crate::model::EventTx(tx),
            ctl: RunControl::new(),
            queue: ChapterQueue::new(vec![]),
        };
        let chunk = Chunk {
            index: 0,
            text: "亜玖璃さんは笑った。".to_string(),
            est_tokens: 1,
        };
        let wd = Watchdog::new(&ctx.cfg);
        let mut acc = Acc::default();

        match process_chunk(&ctx, 1, &chunk, &mut acc, &wd, &mut None, None)
            .await
            .expect("process_chunk")
        {
            ChunkOutcome::Committed => {}
            ChunkOutcome::NeedsReview | ChunkOutcome::Aborted { .. } => {
                panic!("reviewer retry should approve")
            }
        }

        assert_eq!(client.schema_calls("translation_result"), 1);
        assert_eq!(client.schema_calls("review_result"), 2);

        let translated = translation::read_translated(&ws, 1).await;
        assert!(translated.contains("คุณอากุริยิ้ม"));

        let mut saw_empty_reject_retry = false;
        while let Ok(ev) = rx.try_recv() {
            if let AppEvent::ChunkRetry { feedback, .. } = ev
                && feedback.contains("rejected without feedback")
            {
                saw_empty_reject_retry = true;
            }
        }
        assert!(
            saw_empty_reject_retry,
            "empty reviewer reject should be retried as a reviewer problem"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn pipeline_resumes_from_committed_chunk_markers() {
        let (base, ws) = temp_ws("resume");
        // Eight distinct ~300-token paragraphs: above the short-chapter
        // rule (≤2200 tokens or ≤6 paragraphs stays whole) so resume spans
        // several chunks.
        let raw = format!(
            "# 第一章\n\n{}",
            (1..=8)
                .map(|i| format!("第{i}文目。{}", "つづきのぶんしょうです。".repeat(25)))
                .collect::<Vec<_>>()
                .join("\n\n")
        );
        let cfg = crate::model::AppConfig {
            chunk_target_tokens: 4,
            chunk_hard_cap_tokens: 8,
            ..crate::model::AppConfig::default()
        };
        let chunks = chunk_chapter(&raw, cfg.chunk_target_tokens, cfg.chunk_hard_cap_tokens);
        assert!(
            chunks.len() >= 3,
            "test raw should create multiple chunks: {chunks:?}"
        );

        translation::write_raw(&ws, 1, &raw).unwrap();
        translation::append_chunk(&ws, 1, 0, "ข้อความเดิม")
            .await
            .unwrap();
        translation::append_chunk_needs_review(
            &ws,
            1,
            1,
            "คำแปลที่ต้องตรวจ",
            3,
            TargetLanguage::German,
        )
        .await
        .unwrap();

        let client = std::sync::Arc::new(CountingClient::default());
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let ctx = PipelineCtx {
            clients: ClientSet::single(
                client.clone() as std::sync::Arc<dyn crate::llm::client::LlmClient>
            ),
            ws: ws.clone(),
            models: crate::model::ModelSet::default(),
            cfg,
            target_language: TargetLanguage::Thai,
            source_language: SourceLanguage::Auto,
            tx: crate::model::EventTx(tx),
            ctl: RunControl::new(),
            queue: ChapterQueue::new(vec![]),
        };

        run_pipeline(ctx, vec![1]).await.expect("run_pipeline");

        assert_eq!(
            client.schema_calls("translation_result"),
            chunks.len() - 1,
            "only the clean existing marker should be skipped; review-needed chunks rerun"
        );
        let translated = translation::read_translated(&ws, 1).await;
        assert!(translated.contains("ข้อความเดิม"));
        assert!(
            !translated.contains(translation::REVIEW_NEEDED_MARKER),
            "approved retranslation should remove stale review-needed markers"
        );
        assert!(translation::review_needed_chunk_indices_in(&translated).is_empty());
        let committed = translation::committed_chunk_indices_in(&translated);
        assert_eq!(
            committed.len(),
            chunks.len(),
            "all chunks should be present after resume"
        );

        let mut saw_resume_log = false;
        let mut saw_recheck_log = false;
        while let Ok(ev) = rx.try_recv() {
            if let AppEvent::Log { msg, .. } = ev {
                if msg.contains("resuming from translated file") {
                    saw_resume_log = true;
                }
                if msg.contains("rechecking") {
                    saw_recheck_log = true;
                }
            }
        }
        assert!(saw_resume_log, "resume should be visible in the run log");
        assert!(
            saw_recheck_log,
            "review-needed chunks should be visibly rerun"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    /// Delegates to `CountingClient` but stamps a served tier onto the usage,
    /// mimicking the OpenRouter `service_tier` response echo.
    struct TierEchoClient {
        inner: CountingClient,
        tier: Option<crate::llm::ServedTier>,
    }

    #[async_trait::async_trait]
    impl crate::llm::client::LlmClient for TierEchoClient {
        async fn chat(
            &self,
            req: &crate::llm::ChatRequest,
        ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
            let mut resp = self.inner.chat(req).await?;
            if let Some(u) = resp.usage.as_mut() {
                u.served_tier = self.tier;
            }
            Ok(resp)
        }
    }

    async fn run_with_tier_echo(
        tag: &str,
        served: Option<crate::llm::ServedTier>,
    ) -> Vec<(LogLevel, String)> {
        let (base, ws) = temp_ws(tag);
        // Eight distinct paragraphs (~2800 tokens): above the short-chapter
        // rule so the run spans several chunks. No katakana names, so the
        // orchestrator prefilter still skips its turn.
        let raw: String = (1..=8)
            .map(|i| format!("第{i}文目。{}", "つづきのぶんしょうです。".repeat(25)))
            .collect::<Vec<_>>()
            .join("\n\n");
        translation::write_raw(&ws, 1, &raw).unwrap();

        let cfg = crate::model::AppConfig {
            chunk_target_tokens: 4,
            chunk_hard_cap_tokens: 8,
            service_tier: Some(ServiceTier::Flex),
            // Tier matching is asserted on the serial translator+reviewer
            // turns, so pin the Always review mode here.
            review_mode: crate::model::ReviewMode::Always,
            ..crate::model::AppConfig::default()
        };
        let chunks = chunk_chapter(&raw, cfg.chunk_target_tokens, cfg.chunk_hard_cap_tokens);
        assert!(
            chunks.len() >= 2,
            "need several chunks to prove per-model dedup"
        );

        let client = std::sync::Arc::new(TierEchoClient {
            inner: CountingClient::default(),
            tier: served,
        });
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let ctx = PipelineCtx {
            clients: ClientSet::single(client as std::sync::Arc<dyn crate::llm::client::LlmClient>),
            ws,
            models: crate::model::ModelSet::default(),
            cfg,
            target_language: TargetLanguage::Thai,
            source_language: SourceLanguage::Auto,
            tx: crate::model::EventTx(tx),
            ctl: RunControl::new(),
            queue: ChapterQueue::new(vec![]),
        };
        run_pipeline(ctx, vec![1]).await.expect("run_pipeline");

        let mut tier_logs = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            if let AppEvent::Log { level, msg } = ev
                && msg.starts_with("service tier")
            {
                tier_logs.push((level, msg));
            }
        }
        let _ = std::fs::remove_dir_all(&base);
        tier_logs
    }

    #[tokio::test]
    async fn service_tier_fallback_warns_once_per_model() {
        let logs = run_with_tier_echo("tier_fallback", None).await;
        // One notice per called model (translator/reviewer — the Orchestrator
        // turn is skipped by the prefilter, so it never logs), not per chunk.
        assert_eq!(logs.len(), 2, "{logs:?}");
        assert!(
            logs.iter()
                .all(|(level, msg)| matches!(level, LogLevel::Warn)
                    && msg.contains("flex not applied")
                    && msg.contains("standard rate")),
            "{logs:?}"
        );
    }

    #[tokio::test]
    async fn service_tier_match_confirms_once_per_model() {
        let logs = run_with_tier_echo("tier_match", Some(crate::llm::ServedTier::Flex)).await;
        // Translator + reviewer only; the Orchestrator turn is skipped by the
        // prefilter and logs nothing.
        assert_eq!(logs.len(), 2, "{logs:?}");
        assert!(
            logs.iter()
                .all(|(level, msg)| matches!(level, LogLevel::Info) && msg.contains("flex active")),
            "{logs:?}"
        );
    }

    /// The reference context injected per chunk must scope to terms/characters the
    /// chunk actually uses — otherwise it balloons with the whole accumulated
    /// roster as a volume progresses.
    #[test]
    fn orchestrator_prefilter_skips_fully_indexed_chunks() {
        let (base, ws) = temp_ws("orch_prefilter");
        glossary::upsert(&ws, term("Nighthawk", "Nachtschwinge")).unwrap();
        characters::upsert(&ws, character("klein", "Klein", "Klein")).unwrap();

        // Every name-like token already indexed -> covered.
        assert!(chunk_proper_nouns_covered(&ws, "Klein met the Nighthawks."));
        // One unknown proper noun -> orchestrator turn stays necessary.
        assert!(!chunk_proper_nouns_covered(
            &ws,
            "Klein met the Nighthawks and Lyra."
        ));
        // No name-like tokens at all -> nothing to record.
        assert!(chunk_proper_nouns_covered(&ws, "the rain kept falling."));
        // Katakana names route through the same cover check.
        assert!(!chunk_proper_nouns_covered(&ws, "アリスが笑った。"));

        let _ = std::fs::remove_dir_all(&base);
    }

    /// Sentence-initial English function words are capitalization noise, not
    /// new names: they must not trigger an Orchestrator turn on their own.
    #[test]
    fn orchestrator_prefilter_ignores_sentence_initial_stopwords() {
        let (base, ws) = temp_ws("orch_stopwords");
        // No roster at all: pure function-word sentences need no turn.
        assert!(chunk_proper_nouns_covered(&ws, "The rain kept falling."));
        assert!(chunk_proper_nouns_covered(&ws, "He walked home. She smiled."));
        // A mid-sentence capitalized new name still triggers.
        assert!(!chunk_proper_nouns_covered(&ws, "He met Lyra by the river."));
        assert!(!chunk_proper_nouns_covered(&ws, "Then Klein drew his sword."));
        // A stopword that is genuinely on the roster stays covered either way.
        glossary::upsert(&ws, term("They", "Sie")).unwrap();
        assert!(chunk_proper_nouns_covered(&ws, "They marched at dawn."));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn reference_ctx_scopes_to_chunk() {
        let (base, ws) = temp_ws("ref");
        glossary::upsert(&ws, term("聖剣", "ดาบศักดิ์สิทธิ์")).unwrap();
        glossary::upsert(&ws, term("王都", "ราชธานี")).unwrap();
        characters::upsert(
            &ws,
            Character {
                id: "subaru".into(),
                jp_name: "スバル".into(),
                translated_name: "สบารุ".into(),
                romaji: None,
                gender: None,
                honorific: None,
                speech_style: None,
                relationships: Vec::new(),
                aliases: Vec::new(),
                also_called: Vec::new(),
                notes: None,
                first_seen_chapter: None,
            },
        )
        .unwrap();

        // The chunk references 聖剣 and スバル, but never 王都.
        let ctx = build_reference_ctx(&ws, "スバルは聖剣を抜いた。", None);
        assert!(
            ctx.contains("聖剣"),
            "in-chunk term must be injected:\n{ctx}"
        );
        assert!(
            ctx.contains("スバル"),
            "in-chunk character must be injected"
        );
        assert!(
            !ctx.contains("王都") && !ctx.contains("ราชธานี"),
            "absent term must NOT balloon the context:\n{ctx}"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    /// English term matching is case-insensitive and tolerates inflections, so a
    /// glossary entry for "sword" also fires on "Swords", "swords" or "drawing".
    #[test]
    fn reference_ctx_matches_case_and_inflections() {
        let (base, ws) = temp_ws("ref_infl");
        glossary::upsert(&ws, term("sword", "Schwert")).unwrap();

        for chunk in [
            "He drew his SWORD.",
            "The swords clashed.",
            "The sword's hilt broke.",
        ] {
            let ctx = build_reference_ctx(&ws, chunk, None);
            assert!(
                ctx.contains("sword"),
                "inflected/cased mention must inject the term ({chunk}):\n{ctx}"
            );
        }
        let ctx = build_reference_ctx(&ws, "He drew his knife.", None);
        assert!(
            !ctx.contains("sword"),
            "unrelated chunk must not inject the term:\n{ctx}"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn streaming_flush_commits_contiguous_prefix_only() {
        use std::collections::BTreeMap;
        let mut buf: BTreeMap<usize, &str> = BTreeMap::from([(0, "a"), (2, "c"), (3, "d")]);
        let mut next = 0usize;
        let first = pop_contiguous_ready(&mut buf, &mut next);
        assert_eq!(first, vec!["a"]);
        assert_eq!(next, 1);
        assert!(buf.contains_key(&2));
        buf.insert(1, "b");
        let second = pop_contiguous_ready(&mut buf, &mut next);
        assert_eq!(second, vec!["b", "c", "d"]);
        assert_eq!(next, 4);
        assert!(buf.is_empty());
    }

    #[test]
    fn zero_call_commit_skips_presync_and_empty_discoveries() {
        use crate::model::OrchestratorMode;
        assert!(should_skip_orchestrator_turn(OrchestratorMode::PerChunk, false));
        assert!(should_skip_orchestrator_turn(
            OrchestratorMode::ChapterPreSync,
            true
        ));
        assert!(should_skip_orchestrator_turn(
            OrchestratorMode::ChapterPreSync,
            false
        ));
        assert!(!should_skip_orchestrator_turn(
            OrchestratorMode::PerChunk,
            true
        ));
    }

    #[test]
    fn term_in_chunk_covers_case_and_inflections() {
        assert!(term_in_chunk(&"he drew his SWORD".to_lowercase(), "sword"));
        assert!(term_in_chunk(&"they walked home".to_lowercase(), "walk"));
        assert!(term_in_chunk(&"he makes bread".to_lowercase(), "make"));
        assert!(term_in_chunk(&"she is making tea".to_lowercase(), "make"));
        assert!(term_in_chunk(&"the boxes are full".to_lowercase(), "box"));
        // Spec probes: genitive and plural of known names.
        assert!(term_in_chunk(&"klein's decision".to_lowercase(), "klein"));
        assert!(term_in_chunk(&"klein’s decision".to_lowercase(), "klein"));
        assert!(term_in_chunk(
            &"the nighthawks gather".to_lowercase(),
            "nighthawk"
        ));
        assert!(!term_in_chunk(&"he drew his knife".to_lowercase(), "sword"));
        // Short needles stay plain substrings (as before): "ox" fires on "oxen".
        assert!(term_in_chunk(&"oxen graze".to_lowercase(), "ox"));
        assert!(term_in_chunk(&"スバルは立った".to_lowercase(), "スバル"));
    }

    /// A chunk that uses only a character's alias (bare given name) must still pull
    /// in the one canonical entry, so the agents don't see them as a new person.
    #[test]
    fn reference_ctx_matches_alias() {
        let (base, ws) = temp_ws("ref_alias");
        let yuu = Character {
            id: "yuu".into(),
            jp_name: "有月勇".into(),
            translated_name: "อาริทสึกิ ยู".into(),
            romaji: Some("Aritsuki Yuu".into()),
            gender: None,
            honorific: None,
            speech_style: None,
            relationships: Vec::new(),
            aliases: vec!["勇".into()],
            also_called: Vec::new(),
            notes: None,
            first_seen_chapter: None,
        };
        // Persist the canonical entry with its alias.
        characters::upsert(&ws, yuu).unwrap();

        // The chunk only ever says 勇, never the full 有月勇.
        let ctx = build_reference_ctx(&ws, "勇は立ち上がった。", None);
        assert!(
            ctx.contains("อาริทสึกิ ยู"),
            "alias match must inject the canonical character:\n{ctx}"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    /// Carry-forward: a character present only in the PREVIOUS chunk (referred to in
    /// this chunk by pronoun only) must stay in the injected roster, so POV/pronoun
    /// guidance doesn't silently drop across a chunk boundary.
    #[test]
    fn reference_ctx_carries_previous_chunk_character() {
        let (base, ws) = temp_ws("ref_carry");
        characters::upsert(
            &ws,
            Character {
                id: "hikari".into(),
                jp_name: "ひかり".into(),
                translated_name: "ฮิคาริ".into(),
                romaji: None,
                gender: None,
                honorific: None,
                speech_style: Some("สรรพนามตัวเอง: ฉัน".into()),
                relationships: Vec::new(),
                aliases: Vec::new(),
                also_called: Vec::new(),
                notes: None,
                first_seen_chapter: None,
            },
        )
        .unwrap();

        // The current chunk never names ひかり; only the previous chunk did.
        let without = build_reference_ctx(&ws, "そして彼女は歩き出した。", None);
        assert!(
            !without.contains("ฮิคาริ"),
            "no carry → not injected:\n{without}"
        );

        let with = build_reference_ctx(
            &ws,
            "そして彼女は歩き出した。",
            Some("ひかりは振り返った。"),
        );
        assert!(
            with.contains("ฮิคาริ"),
            "previous-chunk character carried into scope:\n{with}"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    /// Answers every presence Noul with `present`, so the scoped bundle can be
    /// compared against the string test on the same roster.
    struct FakePresence {
        present: bool,
        calls: std::sync::atomic::AtomicUsize,
    }

    #[async_trait::async_trait]
    impl crate::llm::decisions::DecisionsBackend for FakePresence {
        async fn decide(
            &self,
            req: &crate::llm::decisions::DecisionsRequest,
        ) -> crate::llm::client::Result<crate::llm::decisions::DecisionsResponse> {
            use crate::llm::decisions::{Answer, DecisionsResponse, DecisionsUsage};
            self.calls
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Ok(DecisionsResponse {
                model: "typesafe/jev-1.13".to_string(),
                answers: req
                    .questions
                    .keys()
                    .map(|k| {
                        (
                            k.clone(),
                            Answer::Noul {
                                noul: if self.present { 0.95 } else { 0.02 },
                            },
                        )
                    })
                    .collect(),
                usage: DecisionsUsage::default(),
            })
        }
    }

    fn presence_handle(
        present: bool,
    ) -> (
        crate::llm::decisions::SystemOneHandle,
        std::sync::Arc<FakePresence>,
    ) {
        let backend = std::sync::Arc::new(FakePresence {
            present,
            calls: std::sync::atomic::AtomicUsize::new(0),
        });
        let handle = crate::llm::decisions::SystemOneHandle {
            backend: backend.clone(),
            config: crate::model::SystemOne {
                enabled: true,
                reference_scope: true,
                ..crate::model::SystemOne::default()
            },
        };
        (handle, backend)
    }

    /// The gap `contains` cannot close: the chunk carries ひかり only as 彼女,
    /// and there is no previous chunk to fall back on.
    #[tokio::test]
    async fn scoped_ctx_injects_a_character_the_chunk_only_implies() {
        let (base, ws) = temp_ws("ref_scope_implied");
        std::fs::create_dir_all(&ws.vol_dir).unwrap();
        characters::upsert(
            &ws,
            crate::model::Character {
                id: "hikari".into(),
                jp_name: "ひかり".into(),
                translated_name: "ฮิคาริ".into(),
                romaji: None,
                gender: Some("female".into()),
                honorific: None,
                speech_style: Some("สรรพนามตัวเอง: ฉัน".into()),
                relationships: Vec::new(),
                aliases: Vec::new(),
                also_called: Vec::new(),
                notes: None,
                first_seen_chapter: None,
            },
        )
        .unwrap();

        let chunk = "そして彼女は歩き出した。";
        assert!(
            !build_reference_ctx(&ws, chunk, None).contains("ฮิคาริ"),
            "precondition: the string test cannot see a pronoun reference"
        );

        let (handle, backend) = presence_handle(true);
        let scoped =
            build_scoped_reference_ctx(&ws, chunk, None, TargetLanguage::Thai, Some(&handle), None)
                .await
                .0;
        assert!(
            scoped.contains("ฮิคาริ"),
            "implied character must reach the Translator:\n{scoped}"
        );
        assert_eq!(backend.calls.load(std::sync::atomic::Ordering::Relaxed), 1);

        // A "not present" answer leaves the bundle exactly as the string test had it.
        let (handle, _) = presence_handle(false);
        let scoped =
            build_scoped_reference_ctx(&ws, chunk, None, TargetLanguage::Thai, Some(&handle), None)
                .await
                .0;
        assert!(!scoped.contains("ฮิคาริ"));

        // No handle at all: the string test is in charge, byte for byte.
        let unscoped =
            build_scoped_reference_ctx(&ws, chunk, None, TargetLanguage::Thai, None, None)
                .await
                .0;
        assert_eq!(unscoped, build_reference_ctx(&ws, chunk, None));

        let _ = std::fs::remove_dir_all(&base);
    }

    /// Everyone on the roster is already named in the chunk, so there is nothing
    /// to add and nothing overflowing — the judgement is not worth a round trip.
    #[tokio::test]
    async fn scoped_ctx_skips_the_call_when_it_could_not_change_anything() {
        let (base, ws) = temp_ws("ref_scope_skip");
        std::fs::create_dir_all(&ws.vol_dir).unwrap();
        characters::upsert(
            &ws,
            crate::model::Character {
                id: "hikari".into(),
                jp_name: "ひかり".into(),
                translated_name: "ฮิคาริ".into(),
                romaji: None,
                gender: None,
                honorific: None,
                speech_style: None,
                relationships: Vec::new(),
                aliases: Vec::new(),
                also_called: Vec::new(),
                notes: None,
                first_seen_chapter: None,
            },
        )
        .unwrap();

        let (handle, backend) = presence_handle(true);
        let (scoped, _) = build_scoped_reference_ctx(
            &ws,
            "ひかりは振り返った。",
            None,
            TargetLanguage::Thai,
            Some(&handle),
            None,
        )
        .await;
        assert!(scoped.contains("ฮิคาริ"));
        assert_eq!(
            backend.calls.load(std::sync::atomic::Ordering::Relaxed),
            0,
            "no absent roster member and no overflow means no call"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    /// Volume style exemplars are injected as a few-shot block into every chunk's
    /// reference context.
    #[test]
    fn reference_ctx_injects_style_examples() {
        use crate::model::StyleExample;
        let (base, ws) = temp_ws("ref_style");
        std::fs::create_dir_all(&ws.vol_dir).unwrap();
        volume::add_style_examples(
            &ws,
            vec![StyleExample {
                jp: "彼は笑った。".into(),
                translated_text: "เขาหัวเราะออกมา".into(),
                note: Some("น้ำเสียงสบาย ๆ".into()),
            }],
        )
        .unwrap();

        let ctx = build_reference_ctx(&ws, "無関係なテキスト", None);
        assert!(
            ctx.contains("STYLE_EXAMPLES"),
            "exemplar section present:\n{ctx}"
        );
        assert!(
            ctx.contains("เขาหัวเราะออกมา"),
            "exemplar Thai injected:\n{ctx}"
        );
        // KV-Ordnung: the full STYLE.md lives in the system prompt, never in
        // the user-side reference context.
        for marker in ["<<STYLE>>", "<<STYLE:", "<<END_STYLE>>"] {
            assert!(!ctx.contains(marker), "no {marker} in user ctx:\n{ctx}");
        }

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn english_target_neutralizes_stale_thai_reference_values() {
        let mut locked = term("聖剣", "ดาบศักดิ์สิทธิ์");
        locked.romaji = Some("Seiken".to_string());
        locked.policy = Some(crate::model::TermPolicy::HardLocked);
        locked.forbidden_translations = vec!["ดาบเทพ".to_string()];
        let terms = target_glossary_terms(vec![locked], TargetLanguage::English);
        assert_eq!(terms[0].translated_term, "Seiken");
        assert_eq!(terms[0].policy, Some(crate::model::TermPolicy::Preferred));
        assert!(terms[0].forbidden_translations.is_empty());

        let mut character = character("amana", "天野", "อามาโนะ");
        character.romaji = Some("Amano".to_string());
        character.speech_style = Some("ใช้สรรพนาม ผม".to_string());
        let characters = target_characters(vec![character], TargetLanguage::English);
        assert_eq!(characters[0].translated_name, "Amano");
        assert!(characters[0].speech_style.is_none());

        let (base, ws) = temp_ws("english_style_override");
        std::fs::write(
            ws.style_md(),
            "# Style\n2. หลีกเลี่ยงการแปลตรงตัว เรียบเรียงให้เป็นภาษาไทยที่เป็นธรรมชาติ\n",
        )
        .unwrap();
        let style = target_style_context(&ws, TargetLanguage::English);
        assert!(style.contains("publication-ready English"));
        assert!(!style.contains("เรียบเรียงให้เป็นภาษาไทย"));
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A client whose translator always succeeds but whose reviewer always errors
    /// (a transient hard failure), to exercise the resilience path.
    struct ReviewerErrorClient;

    #[async_trait::async_trait]
    impl crate::llm::client::LlmClient for ReviewerErrorClient {
        async fn chat(
            &self,
            req: &crate::llm::ChatRequest,
        ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
            let schema_name = match &req.response_format {
                Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                    Some(json_schema.name.as_str())
                }
                _ => None,
            };
            // The reviewer hard-errors every time (e.g. transport / empty choices).
            if schema_name == Some("review_result") {
                return Err(crate::llm::client::LlmError::EmptyChoices);
            }
            let content = match schema_name {
                Some("translation_result") => serde_json::json!({
                    "thought_process": {"scene_analysis": "(t)", "glossary_check": "(t)"},
                    "translated_text": "ข้อความแปลภาษาไทย",
                    "new_characters": [],
                    "new_terms": [],
                    "continuity_notes": []
                })
                .to_string(),
                _ => "(orchestrator: no tools)".to_string(),
            };
            Ok(crate::llm::ChatResponse {
                id: Some("reviewer-error-client".to_string()),
                model: Some("honya/test".to_string()),
                choices: vec![crate::llm::Choice {
                    index: 0,
                    message: crate::llm::ResponseMessage {
                        role: Some("assistant".to_string()),
                        content: Some(content),
                        tool_calls: None,
                    },
                    finish_reason: Some("stop".to_string()),
                }],
                usage: Some(crate::llm::Usage {
                    prompt_tokens: 1,
                    completion_tokens: 1,
                    total_tokens: 2,
                    cost: 0.0,
                    cost_details: None,
                    ..Default::default()
                }),
                service_tier: None,
            })
        }
    }

    /// Regression: a single-chunk chapter whose only chunk hits a transient hard
    /// Reviewer error must NOT fail the whole chapter. The translation we already
    /// produced is committed flagged `NeedsReview` so the chapter completes (and
    /// the Thai is on disk) instead of showing ✗ Failed.
    #[tokio::test]
    async fn reviewer_hard_error_degrades_to_needs_review_not_failed() {
        let (base, ws) = temp_ws("reviewer_err");
        let raw = "# 第一章\n\nこれは短い章です。";
        translation::write_raw(&ws, 1, raw).unwrap();
        // Sanity: this raw really is a single chunk.
        let cfg = crate::model::AppConfig::default();
        assert_eq!(
            chunk_chapter(raw, cfg.chunk_target_tokens, cfg.chunk_hard_cap_tokens).len(),
            1,
            "test fixture must produce exactly one chunk"
        );
        // The reviewer-error path only runs in the serial review loop.
        let cfg = crate::model::AppConfig {
            review_mode: crate::model::ReviewMode::Always,
            ..cfg
        };

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let ctx = PipelineCtx {
            clients: ClientSet::single(std::sync::Arc::new(ReviewerErrorClient)
                as std::sync::Arc<dyn crate::llm::client::LlmClient>),
            ws: ws.clone(),
            models: crate::model::ModelSet::default(),
            cfg,
            target_language: TargetLanguage::Thai,
            source_language: SourceLanguage::Auto,
            tx: crate::model::EventTx(tx),
            ctl: RunControl::new(),
            queue: ChapterQueue::new(vec![]),
        };
        run_pipeline(ctx, vec![1]).await.expect("run_pipeline");

        let mut saw_failed = false;
        let mut final_state = None;
        let mut finished = None;
        let mut retries = 0u32;
        while let Ok(ev) = rx.try_recv() {
            match ev {
                AppEvent::ChapterFailed { .. } => saw_failed = true,
                AppEvent::ChapterStateChanged { state, .. } => final_state = Some(state),
                AppEvent::ChunkRetry { .. } => retries += 1,
                AppEvent::PipelineFinished {
                    chapters_done,
                    chapters_failed,
                    chapters_need_review,
                    ..
                } => finished = Some((chapters_done, chapters_failed, chapters_need_review)),
                _ => {}
            }
        }

        assert!(
            !saw_failed,
            "a transient reviewer error must not fail the chapter"
        );
        assert_eq!(
            final_state,
            Some(ChapterStatus::NeedsReview),
            "chapter should complete flagged NeedsReview"
        );
        assert_eq!(
            finished,
            Some((1, 0, 1)),
            "1 done (completed), 0 failed, 1 needs review"
        );
        assert!(
            retries >= 1,
            "the reviewer error should be retried before degrading (got {retries})"
        );

        // The translation we produced is on disk, flagged for manual review.
        let translated = translation::read_translated(&ws, 1).await;
        assert!(
            translated.contains("ข้อความแปลภาษาไทย"),
            "the produced translation must be committed, not discarded"
        );
        assert!(
            translated.contains(translation::REVIEW_NEEDED_MARKER),
            "the committed chunk must carry the review-needed marker"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    struct EnglishPipelineClient {
        saw_english_prompt: Arc<AtomicBool>,
    }

    #[async_trait::async_trait]
    impl crate::llm::client::LlmClient for EnglishPipelineClient {
        async fn chat(
            &self,
            req: &crate::llm::ChatRequest,
        ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
            if req
                .messages
                .first()
                .and_then(|m| m.content.as_deref())
                .is_some_and(|s| s.contains("Japanese-to-English"))
            {
                self.saw_english_prompt.store(true, Ordering::Relaxed);
            }
            let schema_name = match &req.response_format {
                Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                    Some(json_schema.name.as_str())
                }
                _ => None,
            };
            let content = match schema_name {
                Some("translation_result") => serde_json::json!({
                    "thought_process": {"scene_analysis": "", "glossary_check": ""},
                    "translated_text": "She laughed.",
                    "pov": "third-person",
                    "new_characters": [],
                    "new_terms": [],
                    "continuity_notes": []
                })
                .to_string(),
                Some("review_result") => {
                    serde_json::json!({"status": "approve", "feedback": []}).to_string()
                }
                _ => "metadata complete".to_string(),
            };
            Ok(crate::llm::ChatResponse {
                id: Some("english-pipeline".to_string()),
                model: Some("honya/test".to_string()),
                choices: vec![crate::llm::Choice {
                    index: 0,
                    message: crate::llm::ResponseMessage {
                        role: Some("assistant".to_string()),
                        content: Some(content),
                        tool_calls: None,
                    },
                    finish_reason: Some("stop".to_string()),
                }],
                usage: Some(crate::llm::Usage {
                    prompt_tokens: 1,
                    completion_tokens: 1,
                    total_tokens: 2,
                    ..Default::default()
                }),
                service_tier: None,
            })
        }
    }

    #[tokio::test]
    async fn english_pipeline_uses_english_prompts_and_commits_english() {
        let (base, ws) = temp_ws("english_pipeline");
        translation::write_raw(&ws, 1, "彼女は笑った。").unwrap();
        let saw_english_prompt = Arc::new(AtomicBool::new(false));
        let client = EnglishPipelineClient {
            saw_english_prompt: Arc::clone(&saw_english_prompt),
        };
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let ctx = PipelineCtx {
            clients: ClientSet::single(Arc::new(client) as Arc<dyn LlmClient>),
            ws: ws.clone(),
            models: ModelSet::default(),
            cfg: AppConfig {
                prepass_extract: false,
                coherence_check: false,
                // The English-prompt signal fires on the serial reviewer call,
                // so this legacy-path test pins the Always review mode.
                review_mode: ReviewMode::Always,
                ..AppConfig::default()
            },
            target_language: TargetLanguage::English,
            source_language: SourceLanguage::Auto,
            tx: EventTx(tx),
            ctl: RunControl::new(),
            queue: ChapterQueue::new(vec![]),
        };

        run_pipeline(ctx, vec![1]).await.unwrap();

        assert!(saw_english_prompt.load(Ordering::Relaxed));
        let translated = translation::read_translated(&ws, 1).await;
        assert!(translated.contains("She laughed."));
        assert!(!translated.contains(translation::REVIEW_NEEDED_MARKER));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn synopsis_injected_into_context_and_round_trips() {
        let (base, ws) = temp_ws("syn");
        volume::set_synopsis(&ws, "原文のあらすじ", "เรื่องย่อสำหรับบริบท").unwrap();

        // Round-trips both fields on disk.
        let loaded = volume::load(&ws);
        assert_eq!(loaded.synopsis_raw, "原文のあらすじ");
        assert_eq!(loaded.translated_synopsis, "เรื่องย่อสำหรับบริบท");

        // The Thai synopsis is injected into every chunk's reference context.
        let ctx = build_reference_ctx(&ws, "無関係なテキスト", None);
        assert!(
            ctx.contains("VOLUME_SYNOPSIS") && ctx.contains("เรื่องย่อสำหรับบริบท"),
            "synopsis must be injected as context:\n{ctx}"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn repetition_detector_flags_char_cycle() {
        let looped = "ก็ได้ครับ".repeat(20);
        assert!(
            looks_like_degenerate_repetition(&looped, 0),
            "a phrase repeated 20× must read as a loop"
        );
    }

    #[test]
    fn repetition_detector_allows_faithful_source_echo() {
        // Literary beat: SOURCE_JP itself repeats a short apology many times.
        // The Thai echo must not be treated as a model loop.
        let source = "ごめん".repeat(17);
        let translated = "ขอโทษ ".repeat(17);
        let budget = source_repetition_budget(&source);
        assert!(
            budget >= 17,
            "source budget should count the JP literary run, got {budget}"
        );
        assert!(
            !looks_like_degenerate_repetition(&translated, budget),
            "faithful echo of SOURCE_JP repetition must not trip"
        );
        assert!(
            looks_like_degenerate_repetition(&translated, 0),
            "the same Thai without a source budget must still look like a loop"
        );
    }

    #[test]
    fn repetition_detector_still_flags_runaway_beyond_source() {
        let source = "ごめん".repeat(8);
        let runaway = "ขอโทษ ".repeat(20);
        let budget = source_repetition_budget(&source);
        assert!(
            looks_like_degenerate_repetition(&runaway, budget),
            "a stream that far exceeds the source run must still trip"
        );
    }

    #[test]
    fn watchdog_begin_chunk_budgets_source_repetition() {
        let wd = Watchdog::with_stall(Some(Duration::from_secs(30)));
        wd.begin_chunk(&"ごめん".repeat(17));
        for _ in 0..20 {
            wd.feed_stream("ขอโทษ ");
        }
        assert!(
            !wd.repetition_triggered(),
            "watchdog must honor the SOURCE_JP repetition budget"
        );

        wd.begin_chunk("これは短い文です。");
        for _ in 0..20 {
            wd.feed_stream("ก็ได้ครับ");
        }
        assert!(
            wd.repetition_triggered(),
            "ordinary source must still trip on a streamed loop"
        );
    }

    #[test]
    fn repetition_detector_flags_repeated_lines() {
        let looped = "เขาเดินเข้ามาในห้อง\n".repeat(8);
        assert!(
            looks_like_degenerate_repetition(&looped, 0),
            "the same line repeated 8× must read as a loop"
        );
    }

    #[test]
    fn repetition_detector_passes_normal_prose() {
        let prose = "เช้าวันนั้นแสงแดดสาดส่องเข้ามาทางหน้าต่าง เธอลุกขึ้นจากเตียงอย่างเชื่องช้า \
            แล้วเดินไปชงกาแฟสักแก้ว กลิ่นหอมอบอวลไปทั่วทั้งห้องครัวเล็ก ๆ ของเธอ \
            เสียงนกร้องดังมาจากต้นไม้ใหญ่หน้าบ้าน วันใหม่ได้เริ่มต้นขึ้นอีกครั้ง";
        assert!(
            !looks_like_degenerate_repetition(prose, 0),
            "ordinary varied prose must not read as a loop"
        );
    }

    #[test]
    fn repetition_detector_allows_elongated_thai_shout() {
        let shout = format!("โว้ย{}\nเธอสูดหายใจแล้วพูดต่อ", "ย".repeat(80));
        assert!(
            !looks_like_degenerate_repetition(&shout, 0),
            "an elongated single Thai character followed by another line is not a loop"
        );
    }

    #[test]
    fn repetition_detector_allows_streaming_elongated_tail() {
        let shout = format!("โว้ย{}", "ย".repeat(80));
        assert!(
            !looks_like_degenerate_repetition(&shout, 0),
            "a stretched single-character tail should not trip before the next line arrives"
        );
    }

    #[test]
    fn repetition_detector_flags_mono_char_spam() {
        let spam = "ด".repeat(200);
        assert!(
            looks_like_degenerate_repetition(&spam, 0),
            "a mono-character stream past REP_MONO_MAX must read as a loop"
        );
        let with_prefix = format!("เอลด์ตะโกนว่า{}", "ด".repeat(200));
        assert!(
            looks_like_degenerate_repetition(&with_prefix, 0),
            "mono spam after a short prefix must still trip"
        );
    }

    #[test]
    fn watchdog_feed_stream_trips_on_mono_char_spam() {
        let wd = Watchdog::with_stall(Some(Duration::from_secs(30)));
        wd.begin_chunk("これは短い文です。");
        // Stream in chunks smaller than REP_CHECK_EVERY so the throttle must
        // eventually scan — mirrors real token deltas of a stuck model.
        for _ in 0..8 {
            wd.feed_stream(&"ด".repeat(20));
        }
        assert!(
            wd.repetition_triggered(),
            "watchdog must abandon ดดดด… spam mid-stream instead of waiting for a stall"
        );
    }

    #[test]
    fn repetition_detector_ignores_short_text() {
        assert!(
            !looks_like_degenerate_repetition("สั้น", 0),
            "too little text to judge must not trip"
        );
    }

    #[tokio::test]
    async fn disabled_watchdog_never_trips() {
        // loop_stall_secs = 0 is the global off-switch: neither arm may fire.
        let cfg = crate::model::AppConfig {
            loop_stall_secs: 0,
            ..crate::model::AppConfig::default()
        };
        let wd = Watchdog::new(&cfg);
        for _ in 0..40 {
            wd.feed_stream("ก็ได้ครับ");
        }
        assert!(
            !wd.repetition.load(Ordering::Relaxed),
            "repetition arm must stay off when the watchdog is disabled"
        );
        let ctl = RunControl::new();
        assert!(
            tokio::time::timeout(Duration::from_millis(300), wd.watch(&ctl))
                .await
                .is_err(),
            "a disabled watchdog must never trip"
        );
    }

    #[tokio::test]
    async fn stall_watchdog_trips_plain_idle_work_at_configured_window() {
        let wd = Watchdog::with_stall(Some(Duration::from_millis(120)));
        let ctl = RunControl::new();

        let reason = tokio::time::timeout(Duration::from_millis(260), wd.watch(&ctl))
            .await
            .expect("plain idle work should trip");

        assert_eq!(reason, LoopReason::Stall);
    }

    #[tokio::test]
    async fn stall_watchdog_graces_active_external_call_once() {
        let wd = Watchdog::with_stall(Some(Duration::from_millis(120)));
        let ctl = RunControl::new();
        let _wait = wd.external_wait();

        assert!(
            tokio::time::timeout(Duration::from_millis(170), wd.watch_active_call_stall(&ctl))
                .await
                .is_err(),
            "an active model call should not trip during the first quiet window"
        );

        let reason =
            tokio::time::timeout(Duration::from_millis(180), wd.watch_active_call_stall(&ctl))
                .await
                .expect("a still-silent model call should trip after the grace window");
        assert_eq!(reason, LoopReason::Stall);
    }

    #[tokio::test]
    async fn chapter_watchdog_ignores_active_external_call() {
        let wd = Watchdog::with_stall(Some(Duration::from_millis(80)));
        let ctl = RunControl::new();
        let _wait = wd.external_wait();

        assert!(
            tokio::time::timeout(Duration::from_millis(260), wd.watch(&ctl))
                .await
                .is_err(),
            "chapter-level recovery must not race ahead of chunk-level call recovery"
        );
    }

    /// A Translator whose every call hangs far longer than the watchdog's stall
    /// window — used to exercise the active-call stall arm.
    struct HangingClient;

    #[async_trait::async_trait]
    impl crate::llm::client::LlmClient for HangingClient {
        async fn chat(
            &self,
            _req: &crate::llm::ChatRequest,
        ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
            // Far longer than the test's stall window; the watchdog cancels it.
            tokio::time::sleep(Duration::from_secs(30)).await;
            Err(crate::llm::client::LlmError::EmptyChoices)
        }
    }

    #[tokio::test]
    async fn watchdog_retries_stuck_chunk_before_chapter_retranslate() {
        let (base, ws) = temp_ws("watchdog_chunk_stall");
        translation::write_raw(&ws, 1, "# 第一章\n\nこれは短い章です。").unwrap();

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let ctx = PipelineCtx {
            clients: ClientSet::single(std::sync::Arc::new(HangingClient)
                as std::sync::Arc<dyn crate::llm::client::LlmClient>),
            ws: ws.clone(),
            models: crate::model::ModelSet::default(),
            cfg: crate::model::AppConfig {
                max_attempts: 2,
                max_chapter_retranslates: 1,
                coherence_check: false,
                // The stuck-chunk retranslate is serial machinery: pin Always.
                review_mode: crate::model::ReviewMode::Always,
                ..crate::model::AppConfig::default()
            },
            target_language: TargetLanguage::Thai,
            source_language: SourceLanguage::Auto,
            tx: crate::model::EventTx(tx),
            ctl: RunControl::new(),
            queue: ChapterQueue::new(vec![(1, 1)]),
        };
        // A sub-second stall so the stall arm fires without a real multi-second wait.
        let wd = Watchdog::with_stall(Some(Duration::from_millis(100)));
        let mut acc = Acc::default();
        let mut totals = Totals::default();
        let mut lookahead = LookaheadState::new(&ctx.cfg);

        let halt =
            run_volume_chapters(&ctx, None, &wd, &mut acc, &mut totals, &mut lookahead).await;

        assert!(
            matches!(halt, Halt::Completed),
            "a stuck model call should resolve at chunk scope, not halt the run"
        );
        assert_eq!(
            totals.failed, 0,
            "chunk-level stalls must not fail the chapter"
        );
        assert_eq!(
            totals.need_review, 1,
            "the unresolved chunk should be committed for review"
        );
        assert!(
            !ctx.ctl.is_stopped(),
            "chunk-level stall recovery must not stop the run control"
        );

        let mut chunk_retries = 0u32;
        let mut saw_needs_review = false;
        let mut saw_chapter_loop = false;
        while let Ok(ev) = rx.try_recv() {
            match ev {
                AppEvent::ChunkRetry {
                    attempt,
                    max,
                    feedback,
                    ..
                } if feedback.contains("made no progress") => {
                    chunk_retries += 1;
                    assert_eq!((attempt, max), (1, 2));
                }
                AppEvent::ChunkNeedsReview { reason, .. }
                    if reason.contains("translator stalled") =>
                {
                    saw_needs_review = true;
                }
                AppEvent::ChapterLooping { .. } => saw_chapter_loop = true,
                _ => {}
            }
        }
        assert_eq!(chunk_retries, 1, "first stall should retry the chunk once");
        assert!(
            saw_needs_review,
            "final stalled chunk should be visible as NeedsReview"
        );
        assert!(
            !saw_chapter_loop,
            "active-call stalls must not retranslate the whole chapter first"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn project_pipeline_runs_every_volume() {
        let base = std::env::temp_dir().join(format!("honya_proj_run_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        // Two volumes, one prose chapter each.
        let ws1 = Workspace::new(base.clone(), 1);
        let ws2 = Workspace::new(base.clone(), 2);
        translation::write_raw(&ws1, 1, "# 第一章\n\n短い章です。").unwrap();
        translation::write_raw(&ws2, 1, "# 第一章\n\n別の短い章です。").unwrap();

        let client = std::sync::Arc::new(CountingClient::default());
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let ctx = PipelineCtx {
            clients: ClientSet::single(
                client.clone() as std::sync::Arc<dyn crate::llm::client::LlmClient>
            ),
            ws: ws1.clone(),
            models: crate::model::ModelSet::default(),
            cfg: crate::model::AppConfig::default(),
            target_language: TargetLanguage::Thai,
            source_language: SourceLanguage::Auto,
            tx: crate::model::EventTx(tx),
            ctl: RunControl::new(),
            queue: ChapterQueue::new(vec![]),
        };
        let plan = vec![
            VolumePlan {
                vol: 1,
                label: Some("一巻".to_string()),
                chapters: vec![1],
            },
            VolumePlan {
                vol: 2,
                label: None,
                chapters: vec![1],
            },
        ];

        run_project_pipeline(ctx, plan).await.expect("project run");

        let mut vols_started = Vec::new();
        let mut finished = None;
        while let Ok(ev) = rx.try_recv() {
            match ev {
                AppEvent::VolumeStarted { vol, .. } => vols_started.push(vol),
                AppEvent::PipelineFinished {
                    chapters_done,
                    stopped,
                    ..
                } => finished = Some((chapters_done, stopped)),
                _ => {}
            }
        }
        assert_eq!(
            vols_started,
            vec![1, 2],
            "each volume must announce its start"
        );
        assert_eq!(
            finished,
            Some((2, false)),
            "both volumes' chapters complete under one PipelineFinished"
        );
        // Both volumes were actually written.
        assert!(
            translation::read_translated(&ws1, 1)
                .await
                .contains("ข้อความแปลต่อ")
        );
        assert!(
            translation::read_translated(&ws2, 1)
                .await
                .contains("ข้อความแปลต่อ")
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn live_enqueue_is_drained_in_the_same_run() {
        let base = std::env::temp_dir().join(format!("honya_liveadd_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let ws = Workspace::new(base.clone(), 1);
        // Anti-frag rule: a fixture must exceed both 2200 tokens and 6
        // paragraphs to span multiple chunks. Distinct paragraphs keep the
        // repetition guard quiet.
        let paras_a: Vec<String> = (1..=8)
            .map(|i| format!("第{i}段落。{}", "短い章の本文がここに続きます。".repeat(20)))
            .collect();
        let raw_ch1 = format!(
            "# 第一章\n\n## 第一節\n\n{}\n\n## 第二節\n\n{}",
            paras_a[..4].join("\n\n"),
            paras_a[4..].join("\n\n")
        );
        let paras_b: Vec<String> = (1..=8)
            .map(|i| format!("第{i}段落。{}", "別の短い章の本文がここに続きます。".repeat(20)))
            .collect();
        let raw_ch2 = format!(
            "# 第二章\n\n## 続編\n\n{}\n\n## 結末\n\n{}",
            paras_b[..4].join("\n\n"),
            paras_b[4..].join("\n\n")
        );
        translation::write_raw(&ws, 1, &raw_ch1).unwrap();
        translation::write_raw(&ws, 2, &raw_ch2).unwrap();

        let cfg = crate::model::AppConfig {
            chunk_target_tokens: 6,
            chunk_hard_cap_tokens: 12,
            ..crate::model::AppConfig::default()
        };
        let chunks_ch1 = chunk_chapter(&raw_ch1, cfg.chunk_target_tokens, cfg.chunk_hard_cap_tokens);
        assert!(
            chunks_ch1.len() >= 2,
            "fixture must span multiple chunks to exercise streaming ordered commit: {chunks_ch1:?}"
        );

        let client = std::sync::Arc::new(CountingClient::default());
        let queue = ChapterQueue::new(vec![]);
        assert!(queue.push_back(1, 2));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let ctx = PipelineCtx {
            clients: ClientSet::single(
                client.clone() as std::sync::Arc<dyn crate::llm::client::LlmClient>
            ),
            ws: ws.clone(),
            models: crate::model::ModelSet::default(),
            cfg,
            target_language: TargetLanguage::Thai,
            source_language: SourceLanguage::Auto,
            tx: crate::model::EventTx(tx),
            ctl: RunControl::new(),
            queue: queue.clone(),
        };

        run_pipeline(ctx, vec![1]).await.expect("run_pipeline");

        let mut completed = Vec::new();
        let mut finished = 0u32;
        let mut done_count = None;
        while let Ok(ev) = rx.try_recv() {
            match ev {
                AppEvent::ChapterCompleted { chapter } => completed.push(chapter),
                AppEvent::PipelineFinished { chapters_done, .. } => {
                    finished += 1;
                    done_count = Some(chapters_done);
                }
                _ => {}
            }
        }
        completed.sort_unstable();
        assert_eq!(completed, vec![1, 2], "the live-added chapter must run too");
        assert_eq!(
            finished, 1,
            "exactly one PipelineFinished for the whole run"
        );
        assert_eq!(done_count, Some(2));
        assert!(
            queue.snapshot().1.is_empty(),
            "the queue drains fully by the end of the run"
        );

        for ch in [1, 2] {
            let translated = translation::read_translated(&ws, ch).await;
            assert!(
                translated.contains("## หัวข้อจำลอง"),
                "ch {ch} must preserve Markdown headings: {translated}"
            );
            assert!(
                !translated.contains(translation::REVIEW_NEEDED_MARKER),
                "ch {ch} must pass audit/guard without false-positive NeedsReview: {translated}"
            );
            let p0 = translated
                .find("<!-- honya:chunk 0 -->")
                .expect("chunk 0 marker");
            let p1 = translated
                .find("<!-- honya:chunk 1 -->")
                .expect("chunk 1 marker");
            assert!(p0 < p1, "ch {ch} chunks must commit in streaming order");
        }

        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn cross_volume_enqueue_runs_in_its_own_volume() {
        let base = std::env::temp_dir().join(format!("honya_xvol_add_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let ws1 = Workspace::new(base.clone(), 1);
        let ws2 = Workspace::new(base.clone(), 2);
        translation::write_raw(&ws1, 1, "# 第一章\n\n短い章です。").unwrap();
        translation::write_raw(&ws2, 1, "# 第一章\n\n別の短い章です。").unwrap();
        translation::write_raw(&ws2, 2, "# 第二章\n\nさらに別の章です。").unwrap();

        let client = std::sync::Arc::new(CountingClient::default());
        let queue = ChapterQueue::new(vec![]);
        assert!(queue.push_back(2, 2));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let ctx = PipelineCtx {
            clients: ClientSet::single(
                client.clone() as std::sync::Arc<dyn crate::llm::client::LlmClient>
            ),
            ws: ws1.clone(),
            models: crate::model::ModelSet::default(),
            cfg: crate::model::AppConfig::default(),
            target_language: TargetLanguage::Thai,
            source_language: SourceLanguage::Auto,
            tx: crate::model::EventTx(tx),
            ctl: RunControl::new(),
            queue: queue.clone(),
        };
        let plan = vec![
            VolumePlan {
                vol: 1,
                label: None,
                chapters: vec![1],
            },
            VolumePlan {
                vol: 2,
                label: None,
                chapters: vec![1],
            },
        ];

        run_project_pipeline(ctx, plan).await.expect("project run");

        let mut finished = None;
        while let Ok(ev) = rx.try_recv() {
            if let AppEvent::PipelineFinished { chapters_done, .. } = ev {
                finished = Some(chapters_done);
            }
        }
        assert_eq!(
            finished,
            Some(3),
            "Vol.1 ch1 + Vol.2 ch1 + the live-added Vol.2 ch2 all complete in one run"
        );
        assert!(
            translation::read_translated(&ws2, 2)
                .await
                .contains("ข้อความแปลต่อ"),
            "the cross-volume add was translated under its own volume"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn enqueue_to_a_volume_absent_from_the_plan_is_swept() {
        let base = std::env::temp_dir().join(format!("honya_sweep_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let ws1 = Workspace::new(base.clone(), 1);
        let ws3 = Workspace::new(base.clone(), 3);
        translation::write_raw(&ws1, 1, "# 第一章\n\n短い章です。").unwrap();
        translation::write_raw(&ws3, 1, "# 第一章\n\n三巻の章です。").unwrap();

        let client = std::sync::Arc::new(CountingClient::default());
        let queue = ChapterQueue::new(vec![]);
        assert!(queue.push_back(3, 1));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let ctx = PipelineCtx {
            clients: ClientSet::single(
                client.clone() as std::sync::Arc<dyn crate::llm::client::LlmClient>
            ),
            ws: ws1.clone(),
            models: crate::model::ModelSet::default(),
            cfg: crate::model::AppConfig::default(),
            target_language: TargetLanguage::Thai,
            source_language: SourceLanguage::Auto,
            tx: crate::model::EventTx(tx),
            ctl: RunControl::new(),
            queue: queue.clone(),
        };
        let plan = vec![VolumePlan {
            vol: 1,
            label: None,
            chapters: vec![1],
        }];

        run_project_pipeline(ctx, plan).await.expect("project run");

        let mut vols_started = Vec::new();
        let mut finished = None;
        while let Ok(ev) = rx.try_recv() {
            match ev {
                AppEvent::VolumeStarted { vol, .. } => vols_started.push(vol),
                AppEvent::PipelineFinished { chapters_done, .. } => finished = Some(chapters_done),
                _ => {}
            }
        }
        assert_eq!(
            finished,
            Some(2),
            "both Vol.1 ch1 and the swept Vol.3 ch1 ran"
        );
        assert_eq!(
            vols_started,
            vec![1, 3],
            "the sweep announces Vol.3 after the plan's Vol.1"
        );
        assert!(
            translation::read_translated(&ws3, 1)
                .await
                .contains("ข้อความแปลต่อ"),
            "the orphan was translated under Vol.3's workspace, not lost"
        );
        assert!(
            queue.snapshot().1.is_empty(),
            "nothing is left stranded in the queue"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn parallel_guard_passes_clean_and_catches_blocks() {
        let base = std::env::temp_dir().join("honya_guard_test");
        let _ = std::fs::remove_dir_all(&base);
        let ws = Workspace::new(base.clone(), 1);
        let thai = "เขายิ้มอย่างเงียบๆ";
        let src = "彼は静かに微笑んだ。";
        assert!(guard_parallel_translation(&ws, TargetLanguage::Thai, src, thai).is_empty());
        let leftover = format!("{thai} <<SOURCE_JP>>");
        assert!(!guard_parallel_translation(&ws, TargetLanguage::Thai, src, &leftover).is_empty());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The stem guard fails a translation that drops a glossary stem but passes
    /// an inflected form of the same stem.
    #[test]
    fn parallel_guard_reports_missing_glossary_stem() {
        let (base, ws) = temp_ws("stem_guard");
        let mut locked = term("夜鷹", "Nachtschwinge");
        locked.protected = Some(true);
        glossary::upsert(&ws, locked).unwrap();
        let src = "夜鷹が空を舞った。";
        let dropped =
            guard_parallel_translation(&ws, TargetLanguage::German, src, "Ein Vogel tanzte am Himmel.");
        assert!(
            dropped.iter().any(|e| e.contains("Nachtschwinge")),
            "a dropped stem must fail with the term list: {dropped:?}"
        );
        let inflected = guard_parallel_translation(
            &ws,
            TargetLanguage::German,
            src,
            "Die Nachtschwingen tanzten am Himmel.",
        );
        assert!(
            !inflected.iter().any(|e| e.contains("Nachtschwinge")),
            "an inflected stem must pass: {inflected:?}"
        );
        // ß/ss spelling swaps satisfy the stem as well.
        let mut road = term("街道", "Straße");
        road.protected = Some(true);
        glossary::upsert(&ws, road).unwrap();
        let src_road = "街道を歩いた。";
        let swapped =
            guard_parallel_translation(&ws, TargetLanguage::German, src_road, "Er ging die Strasse entlang.");
        assert!(
            !swapped.iter().any(|e| e.contains("Straße")),
            "a ß/ss swap must pass: {swapped:?}"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    /// Minimal translator mock for the pool: canned Thai text for
    /// `translation_result`, plain prose otherwise.
    struct PoolMockClient {
        translator_calls: AtomicU32,
        first: String,
        second: String,
    }

    impl PoolMockClient {
        fn response(text: &str) -> crate::llm::ChatResponse {
            crate::llm::ChatResponse {
                id: Some("pool-mock".to_string()),
                model: Some("honya/test".to_string()),
                choices: vec![crate::llm::Choice {
                    index: 0,
                    message: crate::llm::ResponseMessage {
                        role: Some("assistant".to_string()),
                        content: Some(text.to_string()),
                        tool_calls: None,
                    },
                    finish_reason: Some("stop".to_string()),
                }],
                usage: Some(crate::llm::Usage::default()),
                service_tier: None,
            }
        }
    }

    #[async_trait::async_trait]
    impl crate::llm::client::LlmClient for PoolMockClient {
        async fn chat(
            &self,
            req: &crate::llm::ChatRequest,
        ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
            let schema = match &req.response_format {
                Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                    Some(json_schema.name.as_str())
                }
                _ => None,
            };
            match schema {
                Some("translation_result") => {
                    let n = self.translator_calls.fetch_add(1, Ordering::SeqCst);
                    let pick = if n == 0 { &self.first } else { &self.second };
                    let body = serde_json::json!({
                        "translated_text": pick,
                        "thought_process": "pool",
                        "pov": "",
                        "new_characters": [],
                        "new_terms": [],
                        "continuity_notes": []
                    });
                    Ok(Self::response(&body.to_string()))
                }
                _ => Ok(Self::response("metadata complete")),
            }
        }
    }

    #[tokio::test]
    async fn parallel_pool_commits_two_chunks_in_order() {
        let (base, ws) = temp_ws("pool_order");
        let first = "เขายิ้มอย่างเงียบๆ".to_string();
        let second = "เธอพยักหน้าเบาๆ".to_string();
        let client = Arc::new(PoolMockClient {
            translator_calls: AtomicU32::new(0),
            first: first.clone(),
            second: second.clone(),
        });
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let cfg = AppConfig {
            max_attempts: 1,
            review_mode: ReviewMode::GuardFallback,
            parallel_workers: 2,
            worker_stagger_ms: 0,
            prepass_extract: false,
            coherence_check: false,
            ..AppConfig::default()
        };
        let ctx = PipelineCtx {
            clients: ClientSet::single(client.clone() as Arc<dyn LlmClient>),
            ws: ws.clone(),
            models: ModelSet::default(),
            cfg: cfg.clone(),
            target_language: TargetLanguage::Thai,
            source_language: SourceLanguage::Auto,
            tx: EventTx(tx),
            ctl: RunControl::new(),
            queue: ChapterQueue::default(),
        };
        let chunks = vec![
            Chunk { index: 0, text: "彼は静かに微笑んだ。".to_string(), est_tokens: 8 },
            Chunk { index: 1, text: "彼女は小さくうなずいた。".to_string(), est_tokens: 8 },
        ];
        let mut acc = Acc::default();
        let wd = Watchdog::new(&cfg);
        let empty: BTreeSet<u32> = BTreeSet::new();
        let done = process_chapter_parallel(&ctx, 1, &chunks, &mut acc, &wd, "", &empty, 2)
            .await
            .unwrap();
        assert!(done, "pool commits all pending chunks");
        let text = translation::read_translated(&ws, 1).await;
        let pos_first = text.find(&first).expect("first chunk text committed");
        let pos_second = text.find(&second).expect("second chunk text committed");
        assert!(pos_first < pos_second, "commit order follows chunk index");
        assert_eq!(client.translator_calls.load(Ordering::SeqCst), 2);
        let _ = std::fs::remove_dir_all(&base);
        let _ = rx.try_recv();
    }

    /// Style section labels follow the target language: German runs get a
    /// German label, English keeps its own, Thai stays for legacy volumes.
    #[test]
    fn reference_ctx_style_label_follows_target_language() {
        use crate::model::StyleExample;
        let (base, ws) = temp_ws("ref_style_label");
        std::fs::create_dir_all(&ws.vol_dir).unwrap();
        volume::add_style_examples(
            &ws,
            vec![StyleExample {
                jp: "彼は笑った。".into(),
                translated_text: "Er lachte.".into(),
                note: None,
            }],
        )
        .unwrap();

        let de =
            build_reference_ctx_for_language(&ws, "無関係なテキスト", None, TargetLanguage::German);
        assert!(de.contains("STYLE_EXAMPLES"), "section present:\n{de}");
        assert!(
            de.contains("Japanisch→Deutsch"),
            "German label for German runs:\n{de}"
        );
        assert!(
            !contains_thai_script(&de),
            "no Thai residue in the German section:\n{de}"
        );

        let en =
            build_reference_ctx_for_language(&ws, "無関係なテキスト", None, TargetLanguage::English);
        assert!(
            en.contains("Japanese→English examples"),
            "English label kept for English runs:\n{en}"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    /// The exact paragraph-count check fires before any fuzzy bound: a
    /// dropped paragraph is an omission, never a ratio judgement call.
    #[test]
    fn parallel_guard_catches_dropped_paragraph() {
        let (_base, ws) = temp_ws("guard_paras");
        let source = "夜鷹が暗い夜空を高く舞っていた。\n\n彼女は丘の上で立ち止まっていた。\n\n遠くで鐘の音が響いていた。";
        let full = "Die Nachtschwinge tanzte hoch am dunklen Himmel.\n\nSie blieb auf dem Hügel stehen.\n\nFern läutete eine Glocke.";
        let dropped = "Die Nachtschwinge tanzte hoch am dunklen Himmel.\n\nSie blieb auf dem Hügel stehen.";
        assert!(
            !guard_parallel_translation(&ws, TargetLanguage::German, source, full)
                .iter()
                .any(|e| e.contains("paragraph count")),
            "matching paragraphs pass the exact check"
        );
        assert!(
            guard_parallel_translation(&ws, TargetLanguage::German, source, dropped)
                .iter()
                .any(|e| e.contains("paragraph count")),
            "a dropped paragraph must fail, not fuzzy-match through"
        );
    }

    #[test]
    fn compound_stems_accept_german_compounds_but_not_false_friends() {
        // Direct stem-guard checks (default policy is Preferred, so stems bind).
        let falcon = term("nightfalcon", "Nachtfalke");
        // Valid compounds of the FULL stem pass — including a hyphenated form
        // whose head word only survives as a fragment token.
        assert!(
            missing_glossary_stems(
                "das Nachtfalkenmitglied erschien",
                std::slice::from_ref(&falcon),
            )
            .is_empty(),
            "compound member keeps the stem"
        );
        assert!(
            missing_glossary_stems(
                "der Nachtfalken-Hauptmann grüßte",
                std::slice::from_ref(&falcon),
            )
            .is_empty(),
            "hyphenated compound keeps the stem"
        );
        // A bare head word or a mere prefix word still fails.
        assert!(
            !missing_glossary_stems("der Falke kreiste", std::slice::from_ref(&falcon))
                .is_empty(),
            "bare head word misses the stem"
        );
        assert!(
            !missing_glossary_stems(
                "der Nachtfalter flog vorbei",
                std::slice::from_ref(&falcon),
            )
            .is_empty(),
            "prefix lookalike misses the stem"
        );
        assert!(
            !missing_glossary_stems("nichts davon hier", &[falcon]).is_empty(),
            "absent term still misses"
        );

        // Fugen-s compounds of an e-stem pass ("hilfsbereit", "Hilfs-Bereitschaft"
        // for "Hilfe") while a lookalike without the stem fails.
        let help = term("help", "Hilfe");
        assert!(
            missing_glossary_stems("er war hilfsbereit", std::slice::from_ref(&help))
                .is_empty(),
            "Fugen-s compound keeps the stem"
        );
        assert!(
            missing_glossary_stems(
                "die Hilfs-Bereitschaft war groß",
                &[help],
            )
            .is_empty(),
            "hyphenated Fugen-s fragment keeps the stem"
        );
        let situation = term("situation", "Lage");
        assert!(
            !missing_glossary_stems("die Lagune war still", &[situation])
                .is_empty(),
            "Lagune is not Lage: e-drop needs Fugen-s"
        );
    }

    #[test]
    fn guard_enforces_compound_stems_for_german_only() {
        let (dir, ws) = temp_ws("guard_compound");
        // The guard only checks terms the chunk actually uses, so the JP side
        // must appear in the source text.
        let mut locked = term("ナイトファルコン", "Nachtfalke");
        locked.policy = Some(crate::model::TermPolicy::HardLocked);
        glossary::upsert(&ws, locked).unwrap();
        let source = "ナイトファルコンが現れた。";
        // A Locked compound rendering passes the German stem guard ...
        assert!(
            guard_parallel_translation(&ws, TargetLanguage::German, source, "das Nachtfalkenmitglied erschien")
                .iter()
                .all(|e| !e.contains("missing glossary stem")),
            "Locked compound must satisfy the stem guard"
        );
        // ... a true miss still fails ...
        assert!(
            guard_parallel_translation(&ws, TargetLanguage::German, source, "der Falke erschien")
                .iter()
                .any(|e| e.contains("missing glossary stem")),
            "Locked true miss must still fail"
        );
        // ... and a non-German target never runs the stem guard at all.
        assert!(
            guard_parallel_translation(&ws, TargetLanguage::Thai, source, "เหยี่ยวปรากฏตัว")
                .iter()
                .all(|e| !e.contains("missing glossary stem")),
            "stem guard is German-only"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Minimal orchestrator mock for the pre-sync overlap test: never emits a
    /// tool call, so the bundled call completes after exactly one chat round
    /// with fixed usage.
    struct NoToolOrchestrator {
        calls: AtomicU32,
    }

    impl NoToolOrchestrator {
        fn response() -> crate::llm::ChatResponse {
            crate::llm::ChatResponse {
                id: Some("no-tool-orchestrator".to_string()),
                model: Some("honya/test".to_string()),
                choices: vec![crate::llm::Choice {
                    index: 0,
                    message: crate::llm::ResponseMessage {
                        role: Some("assistant".to_string()),
                        content: Some("(test orchestrator: no tools)".to_string()),
                        tool_calls: None,
                    },
                    finish_reason: Some("stop".to_string()),
                }],
                usage: Some(crate::llm::Usage {
                    prompt_tokens: 4,
                    completion_tokens: 2,
                    total_tokens: 6,
                    cost: 0.0,
                    cost_details: None,
                    ..Default::default()
                }),
                service_tier: None,
            }
        }
    }

    #[async_trait::async_trait]
    impl crate::llm::client::LlmClient for NoToolOrchestrator {
        async fn chat(
            &self,
            _req: &crate::llm::ChatRequest,
        ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(Self::response())
        }
    }

    #[tokio::test]
    async fn background_presync_warms_next_chapter_without_touching_live_acc() {
        // N runs while N+1's pre-sync happens beside it: covered names mean
        // 0 calls, so the join must be immediate and N's acc stays zero.
        let (dir, ws) = temp_ws("presync_overlap_covered");
        let raw_next = "これはてすとです。";
        std::fs::create_dir_all(ws.raw(2).parent().unwrap()).unwrap();
        std::fs::write(ws.raw(1), "これはてすとです。").unwrap();
        std::fs::write(ws.raw(2), raw_next).unwrap();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let ctx = PipelineCtx {
            clients: ClientSet::default(),
            ws: ws.clone(),
            models: ModelSet::default(),
            cfg: AppConfig {
                orchestrator_mode: crate::model::OrchestratorMode::ChapterPreSync,
                ..AppConfig::default()
            },
            target_language: TargetLanguage::German,
            source_language: SourceLanguage::Auto,
            tx: EventTx(tx),
            ctl: RunControl::new(),
            queue: ChapterQueue::default(),
        };
        // Simulate chapter 1 running: pop it so the snapshot's head is next.
        ctx.queue.seed(vec![(1, 1), (1, 2)]);
        assert_eq!(ctx.queue.next_for(1), Some((1, 1)));
        let mut live_acc = Acc::default();
        let handle = spawn_next_chapter_presync(&ctx, 1)
            .expect("chapter 2 waits in the same volume");
        let outcome = handle.await.expect("background pre-sync joins");
        assert_eq!(outcome.chapter, 2, "overlap targets the next chapter");
        assert!(!outcome.spent, "covered names cost 0 calls");
        assert!(live_acc.run.is_zero(), "N's live acc is untouched");
        // Folding at N+1 start is a no-op for a 0-call outcome.
        fold_presync_outcome(&ctx, &mut live_acc, outcome);
        assert!(live_acc.run.is_zero());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn background_presync_spend_folds_when_next_chapter_starts() {
        // Uncovered names spend exactly 1 bundled mock call in the background;
        // nothing folds into N's acc until N+1 starts and folds the outcome.
        let (dir, ws) = temp_ws("presync_overlap_spent");
        std::fs::create_dir_all(ws.raw(2).parent().unwrap()).unwrap();
        std::fs::write(ws.raw(1), "これはてすとです。").unwrap();
        std::fs::write(ws.raw(2), "アリステアが現れた。").unwrap();
        let client = std::sync::Arc::new(NoToolOrchestrator {
            calls: AtomicU32::new(0),
        });
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let ctx = PipelineCtx {
            clients: ClientSet::single(client.clone() as std::sync::Arc<dyn crate::llm::client::LlmClient>),
            ws: ws.clone(),
            models: ModelSet::default(),
            cfg: AppConfig {
                orchestrator_mode: crate::model::OrchestratorMode::ChapterPreSync,
                ..AppConfig::default()
            },
            target_language: TargetLanguage::German,
            source_language: SourceLanguage::Auto,
            tx: EventTx(tx),
            ctl: RunControl::new(),
            queue: ChapterQueue::default(),
        };
        ctx.queue.seed(vec![(1, 1), (1, 2)]);
        assert_eq!(ctx.queue.next_for(1), Some((1, 1)));
        let mut live_acc = Acc::default();
        let handle = spawn_next_chapter_presync(&ctx, 1)
            .expect("chapter 2 waits in the same volume");
        // The outcome is ready before chapter 2 starts; N's acc is still zero.
        let outcome = handle.await.expect("background pre-sync joins");
        assert!(live_acc.run.is_zero(), "nothing folds into N's live acc");
        assert_eq!(outcome.chapter, 2);
        assert!(outcome.spent, "uncovered names spend the bundled call");
        assert!(outcome.usage.total_tokens > 0);
        // Chapter 2 starts: fold the spend into the run total, never the chapter meter.
        fold_presync_outcome(&ctx, &mut live_acc, outcome);
        assert!(live_acc.run.tokens.total > 0, "N+1 start folds the background spend");
        assert!(live_acc.chapter.is_zero(), "chapter meter stays clean");
        assert_eq!(client.calls.load(std::sync::atomic::Ordering::SeqCst), 1, "exactly 1 background orchestrator call");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn background_presync_spawns_only_for_a_real_next_chapter() {
        let (dir, ws) = temp_ws("presync_overlap_none");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let ctx = PipelineCtx {
            clients: ClientSet::default(),
            ws: ws.clone(),
            models: ModelSet::default(),
            cfg: AppConfig {
                orchestrator_mode: crate::model::OrchestratorMode::ChapterPreSync,
                ..AppConfig::default()
            },
            target_language: TargetLanguage::German,
            source_language: SourceLanguage::Auto,
            tx: EventTx(tx),
            ctl: RunControl::new(),
            queue: ChapterQueue::default(),
        };
        // No next chapter queued: no spawn.
        ctx.queue.seed(vec![(1, 1)]);
        assert_eq!(ctx.queue.next_for(1), Some((1, 1)));
        assert!(spawn_next_chapter_presync(&ctx, 1).is_none());
        // A next chapter in ANOTHER volume is not this run's N+1.
        ctx.queue.seed(vec![(2, 5)]);
        assert!(spawn_next_chapter_presync(&ctx, 1).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Counting mock for the repair/commit tests: the translator serves the
    /// bad draft first and the repaired text after; every other schema counts
    /// as a non-translator (metadata) call and gets benign prose.
    struct RepairMockClient {
        translator_calls: AtomicU32,
        other_calls: AtomicU32,
        bad: String,
        good: String,
    }

    impl RepairMockClient {
        fn response(text: &str) -> crate::llm::ChatResponse {
            crate::llm::ChatResponse {
                id: Some("repair-mock".to_string()),
                model: Some("honya/test".to_string()),
                choices: vec![crate::llm::Choice {
                    index: 0,
                    message: crate::llm::ResponseMessage {
                        role: Some("assistant".to_string()),
                        content: Some(text.to_string()),
                        tool_calls: None,
                    },
                    finish_reason: Some("stop".to_string()),
                }],
                usage: Some(crate::llm::Usage::default()),
                service_tier: None,
            }
        }
    }

    #[async_trait::async_trait]
    impl crate::llm::client::LlmClient for RepairMockClient {
        async fn chat(
            &self,
            req: &crate::llm::ChatRequest,
        ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
            let schema = match &req.response_format {
                Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                    Some(json_schema.name.as_str())
                }
                _ => None,
            };
            match schema {
                Some("translation_result") => {
                    let n = self.translator_calls.fetch_add(1, Ordering::SeqCst);
                    let pick = if n == 0 { &self.bad } else { &self.good };
                    let body = serde_json::json!({
                        "translated_text": pick,
                        "thought_process": {
                            "scene_analysis": "repair-mock",
                            "glossary_check": "repair-mock"
                        },
                        "pov": "",
                        "new_characters": [],
                        "new_terms": [],
                        "continuity_notes": []
                    });
                    Ok(Self::response(&body.to_string()))
                }
                _ => {
                    self.other_calls.fetch_add(1, Ordering::SeqCst);
                    Ok(Self::response("metadata complete"))
                }
            }
        }
    }

    /// A clean chunk passes with no reviewer call anywhere: the first attempt
    /// clears the guard, so there is no repair and no metadata turn.
    #[tokio::test]
    async fn parallel_worker_passes_clean_without_reviewer_call() {
        let (base, ws) = temp_ws("worker_clean");
        let client = Arc::new(RepairMockClient {
            translator_calls: AtomicU32::new(0),
            other_calls: AtomicU32::new(0),
            bad: "unused".to_string(),
            good: "Die Nachtschwinge tanzte hoch am dunklen Himmel.".to_string(),
        });
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let cfg = AppConfig {
            review_mode: ReviewMode::GuardFallback,
            ..AppConfig::default()
        };
        let ctx = PipelineCtx {
            clients: ClientSet::single(client.clone() as Arc<dyn LlmClient>),
            ws: ws.clone(),
            models: ModelSet::default(),
            cfg: cfg.clone(),
            target_language: TargetLanguage::German,
            source_language: SourceLanguage::Auto,
            tx: EventTx(tx),
            ctl: RunControl::new(),
            queue: ChapterQueue::default(),
        };
        let chunk = Chunk {
            index: 0,
            text: "夜鷹が暗い夜空を高く舞っていた。".to_string(),
            est_tokens: 20,
        };
        let snapshot =
            std::sync::Arc::new(tokio::sync::RwLock::new(ParallelSnapshot::default()));
        let semaphore = std::sync::Arc::new(tokio::sync::Semaphore::new(1));
        let res =
            translate_chunk_parallel_worker(ctx, 1, chunk, None, None, snapshot, 0, semaphore)
                .await;
        assert!(res.aborted.is_none(), "worker aborted: {:?}", res.aborted);
        assert!(
            res.guard_errors.is_empty(),
            "clean chunk clears the guard: {:?}",
            res.guard_errors
        );
        assert_eq!(
            client.translator_calls.load(Ordering::SeqCst),
            1,
            "no repair attempt on a clean chunk"
        );
        assert_eq!(
            client.other_calls.load(Ordering::SeqCst),
            0,
            "no reviewer call on the parallel path"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Dropped paragraph + missing glossary stem → exactly one targeted
    /// repair carrying the concrete error list, and the repair passes.
    #[tokio::test]
    async fn parallel_worker_repairs_once_on_guard_fail() {
        let (base, ws) = temp_ws("worker_repair");
        let mut locked = term("夜鷹", "Nachtschwinge");
        locked.protected = Some(true);
        glossary::upsert(&ws, locked).unwrap();
        let client = Arc::new(RepairMockClient {
            translator_calls: AtomicU32::new(0),
            other_calls: AtomicU32::new(0),
            bad: "Ein Vogel flog hoch durch die dunkle Nacht.\n\nSie stand allein auf dem Hügel.".to_string(),
            good: "Die Nachtschwingen tanzten hoch am dunklen Himmel.\n\nSie stand allein auf dem Hügel.\n\nFern läutete eine Glocke.".to_string(),
        });
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let cfg = AppConfig {
            review_mode: ReviewMode::GuardFallback,
            ..AppConfig::default()
        };
        let ctx = PipelineCtx {
            clients: ClientSet::single(client.clone() as Arc<dyn LlmClient>),
            ws: ws.clone(),
            models: ModelSet::default(),
            cfg: cfg.clone(),
            target_language: TargetLanguage::German,
            source_language: SourceLanguage::Auto,
            tx: EventTx(tx),
            ctl: RunControl::new(),
            queue: ChapterQueue::default(),
        };
        let chunk = Chunk {
            index: 0,
            text: "夜鷹が暗い夜空を高く舞い、冷たい夜風が薄い雲を静かに運んでいった。\n\n彼女は丘の上に一人で立ち止まり、瞬く星々の海を静かに見上げていた。\n\n遠くの街から低い鐘の音が静かに響き渡り、窓の灯りが一つずつ瞬き始めた。".to_string(),
            est_tokens: 60,
        };
        let snapshot =
            std::sync::Arc::new(tokio::sync::RwLock::new(ParallelSnapshot::default()));
        let semaphore = std::sync::Arc::new(tokio::sync::Semaphore::new(1));
        let res =
            translate_chunk_parallel_worker(ctx, 1, chunk, None, None, snapshot, 0, semaphore)
                .await;
        assert!(res.aborted.is_none(), "worker aborted: {:?}", res.aborted);
        assert!(
            res.guard_errors.is_empty(),
            "repair clears paragraph + stem errors: {:?}",
            res.guard_errors
        );
        assert_eq!(
            client.translator_calls.load(Ordering::SeqCst),
            2,
            "exactly one targeted repair, not a re-review loop"
        );
        assert_eq!(
            client.other_calls.load(Ordering::SeqCst),
            0,
            "no reviewer call on the parallel path"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn phase3_presync_capped_at_two_rounds() {
        assert_eq!(presync_tool_rounds(), 2);
        assert_eq!(PRESYNC_TIMEOUT_SECS, 45);
        assert!(
            presync_tool_rounds() < ORCHESTRATOR_MAX_TOOL_ROUNDS,
            "pre-sync stays well below the orchestrator budget"
        );
    }

    #[test]
    fn phase3_metadata_turn_capped_at_two_rounds() {
        assert_eq!(metadata_tool_rounds(), 2);
        assert!(
            metadata_tool_rounds() <= 2,
            "metadata turn: round 1 batches upserts, round 2 optionally advances the recap"
        );
        assert!(
            metadata_tool_rounds() < ORCHESTRATOR_MAX_TOOL_ROUNDS,
            "metadata turn stays well below the orchestrator budget"
        );
    }

    /// A model that never stops calling tools must hit the hard break after
    /// exactly 2 chat rounds on both capped loops (round counter on the loop).
    #[tokio::test]
    async fn phase3_chapter_tool_loops_hard_break_after_two_rounds() {
        use crate::llm::tool_loop::ToolExecutor;
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct AlwaysToolClient {
            calls: AtomicUsize,
        }

        #[async_trait::async_trait]
        impl crate::llm::client::LlmClient for AlwaysToolClient {
            async fn chat(
                &self,
                _req: &crate::llm::ChatRequest,
            ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                Ok(crate::llm::ChatResponse {
                    id: None,
                    model: None,
                    service_tier: None,
                    usage: None,
                    choices: vec![crate::llm::Choice {
                        index: 0,
                        finish_reason: Some("tool_calls".to_string()),
                        message: crate::llm::ResponseMessage {
                            role: Some("assistant".to_string()),
                            content: None,
                            tool_calls: Some(vec![crate::llm::ToolCall {
                                id: "call_1".to_string(),
                                kind: "function".to_string(),
                                function: crate::llm::FunctionCall {
                                    name: "upsert_glossary_term".to_string(),
                                    arguments: "{}".to_string(),
                                },
                            }]),
                        },
                    }],
                })
            }
        }

        struct NoopTools;
        #[async_trait::async_trait]
        impl ToolExecutor for NoopTools {
            async fn execute(&self, _name: &str, _args: &str) -> anyhow::Result<String> {
                Ok("{\"ok\":true}".to_string())
            }
        }

        for rounds in [presync_tool_rounds(), metadata_tool_rounds()] {
            assert!(rounds <= 2, "loop budget is at most 2 rounds");
            let client = AlwaysToolClient {
                calls: AtomicUsize::new(0),
            };
            let err = match run_tool_loop(&client, ChatRequest::default(), &NoopTools, rounds).await
            {
                Ok(_) => panic!("never-settling tool caller must hit the hard break"),
                Err(e) => e,
            };
            assert_eq!(
                client.calls.load(Ordering::SeqCst),
                2,
                "hard break after exactly 2 tool rounds"
            );
            assert!(
                format!("{err:?}").contains("exceeded 2 rounds"),
                "hard-break error names the 2-round cap: {err:?}"
            );
        }
    }

    #[test]
    fn phase3_stopword_prefilter_needs_repeat_or_speech_verb() {
        let once = proper_noun_candidates("Klein walked away.");
        assert!(
            !once.iter().any(|c| c == "Klein"),
            "single sentence-initial Klein is noise: {once:?}"
        );
        let repeated = proper_noun_candidates("Klein walked away. Klein returned.");
        assert!(
            repeated.iter().any(|c| c == "Klein"),
            "repeated Klein is a name: {repeated:?}"
        );
        let said = proper_noun_candidates("Klein said hello.");
        assert!(
            said.iter().any(|c| c == "Klein"),
            "speech-verb-adjacent Klein is a name: {said:?}"
        );
        let the = proper_noun_candidates("The dog ran.");
        assert!(
            !the.iter().any(|c| c == "The"),
            "sentence-initial The is never a name: {the:?}"
        );
        let mid = proper_noun_candidates("Er traf Klein gestern.");
        assert!(
            mid.iter().any(|c| c == "Klein"),
            "mid-sentence German nouns still count: {mid:?}"
        );
        let kana = proper_noun_candidates("ヒカリは静かに微笑んだ。");
        assert!(
            kana.iter().any(|c| c == "ヒカリ"),
            "katakana behavior unchanged: {kana:?}"
        );
    }

    #[test]
    fn phase3_aimd_slots() {
        // Slot policy lives in `crate::agents::aimd` (unit-tested there);
        // here pin the pipeline wiring: start at the configured worker
        // ceiling, halve on provider pressure, regrow on clean streaks.
        use crate::agents::aimd::AimdLimiter;
        let limiter = AimdLimiter::new(8);
        assert_eq!(limiter.slots(), 8, "starts at parallel_workers");
        assert_eq!(limiter.on_pressure(), Some((8, 4)));
        assert_eq!(limiter.slots(), 4);
        for _ in 0..3 {
            assert_eq!(limiter.on_clean_chunk(), None);
        }
        assert_eq!(limiter.on_clean_chunk(), Some((4, 5)));
        assert_eq!(
            aimd_pressure_kind("translator rate-limited: rate limited (retry after 2s): x"),
            Some("429")
        );
        assert_eq!(
            aimd_pressure_kind("translator rate-limited: stream stalled: no chunk for 5s after 0 bytes (status 200); headers: -"),
            Some("stall")
        );
        assert_eq!(aimd_pressure_kind("translator failed: boom"), None);
        assert_eq!(aimd_pressure_kind("worker semaphore closed"), None);
    }

    #[test]
    fn phase3_span_repair_marks_failing_paragraph() {
        let draft = "Erste Zeile hier.\n\nZweite Zeile mit <b>Tag</b> drin.\n\nDritte Zeile hier.";
        let errors = vec![
            "remove HTML tag `<b>` from translated_text; keep Markdown only".to_string(),
        ];
        assert_eq!(
            span_repair_target("eins\n\nzwei\n\ndrei", draft, &errors),
            Some(1)
        );
        let paras = paragraph_blocks(draft);
        assert_eq!(paras.len(), 3);
        let msg = crate::agents::prompts::build_span_repair_user_for_draft(
            &paras,
            1,
            &errors.join("\n"),
        );
        assert!(msg.contains("<<PARA 2/3 — FIX ONLY THIS PARA>>"), "{msg}");
        assert_eq!(msg.matches("FIX ONLY THIS PARA").count(), 1);
        assert!(msg.contains("Erste Zeile hier."), "context kept: {msg}");
        assert!(msg.contains("Dritte Zeile hier."), "context kept: {msg}");
        // Chunk-wide errors keep the full-draft repair.
        let wide = vec![
            "length ratio 0.50 outside 0.85-1.45: extend the translation".to_string(),
        ];
        assert_eq!(span_repair_target("eins\n\nzwei", draft, &wide), None);
        // Single-paragraph drafts need no span.
        assert_eq!(span_repair_target("eins", "solo", &errors), None);
        // Markers in two paragraphs: full draft.
        let split_draft = "eins zwei\n\nx\n\ndrei vier";
        let split = vec![
            "remove `eins` from translated_text".to_string(),
            "remove `drei` from translated_text".to_string(),
        ];
        assert_eq!(
            span_repair_target("a\n\nb\n\nc", split_draft, &split),
            None
        );
        // Missing-stem errors resolve through the source paragraph.
        let src = "夜鷹が飛んだ。\n\n彼女は丘に立った。";
        let dst = "Die Nachtschwinge flog.\n\nSie stand auf dem Hügel.";
        let stem = vec![
            "missing glossary stem(s) in translated_text (inflected forms are fine): `夜鷹` → `Nachtschwinge`; use the listed rendering(s)".to_string(),
        ];
        assert_eq!(span_repair_target(src, dst, &stem), Some(0));
    }

    #[test]
    fn dialogue_span_plan_builds_source_neighbour_window() {
        let src = "夜鷹が飛んだ。\n\n彼女は丘に立った。\n\n風が吹いた。";
        let dst = "Die Nachtschwinge flog.\n\nSie stand auf dem Hügel.\n\nDer Wind wehte.";
        let violations = vec![audit::SpanViolation {
            p_idx: 1,
            message: "speaker uses Sie where du was established".to_string(),
        }];
        let plan = dialogue_span_plan(src, dst, &violations).unwrap();
        assert_eq!(plan.p_idx, 1);
        assert_eq!(
            plan.paras,
            vec![
                "夜鷹が飛んだ。".to_string(),
                "彼女は丘に立った。".to_string(),
                "Sie stand auf dem Hügel.".to_string(),
            ]
        );
        assert_eq!(plan.failing, 2);
        assert!(plan.finding.contains("du was established"));
        // First paragraph has no p_idx-1 neighbour.
        let first = dialogue_span_plan(
            src,
            dst,
            &[audit::SpanViolation {
                p_idx: 0,
                message: "x".to_string(),
            }],
        )
        .unwrap();
        assert_eq!(first.paras.len(), 2);
        assert_eq!(first.failing, 1);
        // Violations across paragraphs keep the full-draft fallback.
        let split = dialogue_span_plan(
            src,
            dst,
            &[
                audit::SpanViolation {
                    p_idx: 0,
                    message: "a".to_string(),
                },
                audit::SpanViolation {
                    p_idx: 2,
                    message: "b".to_string(),
                },
            ],
        );
        assert!(split.is_none());
        // Out-of-range p_idx cannot build a window.
        let oob = dialogue_span_plan(
            src,
            dst,
            &[audit::SpanViolation {
                p_idx: 9,
                message: "c".to_string(),
            }],
        );
        assert!(oob.is_none());
    }

    #[test]
    fn splice_paragraph_replaces_only_target_paragraph() {
        let draft = "Erste Zeile.\n\nZweite Zeile.\n\nDritte Zeile.";
        let out = splice_paragraph(draft, 1, "NEUE zweite Zeile.").unwrap();
        assert_eq!(out, "Erste Zeile.\n\nNEUE zweite Zeile.\n\nDritte Zeile.");
        // Uneven separators survive byte-identical around the splice.
        let gappy = "Erste Zeile.\n\n\nZweite Zeile.\n\nDritte Zeile.\n";
        let gap_out = splice_paragraph(gappy, 1, "NEU.").unwrap();
        assert_eq!(gap_out, "Erste Zeile.\n\n\nNEU.\n\nDritte Zeile.\n");
        assert!(splice_paragraph(draft, 3, "x").is_none());
    }

    #[test]
    fn splice_span_repair_picks_fixed_window_tail() {
        let draft = "Eins.\n\nZwei.\n\nDrei.";
        // Full window echo: last block is the fixed draft paragraph.
        let window = "eins-src\n\nzwei-src\n\nZwei FIXIERT.";
        let out = splice_span_repair(draft, window, 1, 3).unwrap();
        assert_eq!(out, "Eins.\n\nZwei FIXIERT.\n\nDrei.");
        // Single-block reply is the fixed paragraph itself.
        let single = splice_span_repair(draft, "Zwei FIXIERT.", 1, 3).unwrap();
        assert_eq!(single, "Eins.\n\nZwei FIXIERT.\n\nDrei.");
        // Wrong block count is not a splice.
        assert!(splice_span_repair(draft, "a\n\nb", 1, 3).is_none());
    }

    #[test]
    fn paragraph_block_ranges_match_paragraph_blocks() {
        let text = "Erste.\n\n\nZweite mit\nUmbruch.\n\nDritte.";
        let blocks = paragraph_blocks(text);
        let ranges = paragraph_block_ranges(text);
        assert_eq!(blocks.len(), ranges.len());
        for (block, (s, e)) in blocks.iter().zip(ranges.iter()) {
            assert_eq!(*block, &text[*s..*e]);
        }
    }

    /// Fast path: an approved chunk with no discoveries commits with zero
    /// metadata LLM calls — even when an uncovered proper noun is present,
    /// which the old prefilter-only gating would have spent a turn on.
    #[tokio::test]
    async fn parallel_commit_skips_metadata_turn_without_discoveries() {
        let (base, ws) = temp_ws("commit_fast");
        let client = Arc::new(RepairMockClient {
            translator_calls: AtomicU32::new(0),
            other_calls: AtomicU32::new(0),
            bad: "unused".to_string(),
            good: "unused".to_string(),
        });
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let cfg = AppConfig::default();
        let ctx = PipelineCtx {
            clients: ClientSet::single(client.clone() as Arc<dyn LlmClient>),
            ws: ws.clone(),
            models: ModelSet::default(),
            cfg: cfg.clone(),
            target_language: TargetLanguage::German,
            source_language: SourceLanguage::Auto,
            tx: EventTx(tx),
            ctl: RunControl::new(),
            queue: ChapterQueue::default(),
        };
        let mut acc = Acc::default();
        let wd = Watchdog::new(&cfg);
        let res = ParallelChunkResult {
            chunk: Chunk {
                index: 0,
                text: "ヒカリは静かに微笑んだ。".to_string(),
                est_tokens: 12,
            },
            out: Some(TranslatorOut {
                thought_process: ThoughtProcess::default(),
                translated_text: "Hikari lächelte still.".to_string(),
                pov: String::new(),
                new_characters: Vec::new(),
                new_terms: Vec::new(),
                continuity_notes: Vec::new(),
            }),
            usage: Usage::default(),
            translator_model: ctx.models.translator.clone(),
            guard_errors: Vec::new(),
            aborted: None,
        };
        let outcome = commit_parallel_chunk(&ctx, &mut acc, 1, &res, &wd)
            .await
            .unwrap();
        assert!(
            matches!(outcome, ChunkOutcome::Committed),
            "clean chunk commits"
        );
        assert_eq!(
            client.other_calls.load(Ordering::SeqCst),
            0,
            "zero metadata LLM calls on the fast path"
        );
        let text = translation::read_translated(&ws, 1).await;
        assert!(
            text.contains("Hikari lächelte still."),
            "approved text committed verbatim:\n{text}"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Explicit need: a reported glossary term still runs the metadata turn.
    #[tokio::test]
    async fn parallel_commit_runs_metadata_turn_on_explicit_need() {
        let (base, ws) = temp_ws("commit_meta");
        std::fs::create_dir_all(&ws.vol_dir).unwrap();
        let client = Arc::new(RepairMockClient {
            translator_calls: AtomicU32::new(0),
            other_calls: AtomicU32::new(0),
            bad: "unused".to_string(),
            good: "unused".to_string(),
        });
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        // Explicit need must turn under PerChunk; ChapterPreSync skips the
        // per-chunk turn (zero-call path, covered by should_skip test).
        let cfg = AppConfig {
            orchestrator_mode: crate::model::OrchestratorMode::PerChunk,
            ..AppConfig::default()
        };
        let ctx = PipelineCtx {
            clients: ClientSet::single(client.clone() as Arc<dyn LlmClient>),
            ws: ws.clone(),
            models: ModelSet::default(),
            cfg: cfg.clone(),
            target_language: TargetLanguage::German,
            source_language: SourceLanguage::Auto,
            tx: EventTx(tx),
            ctl: RunControl::new(),
            queue: ChapterQueue::default(),
        };
        let mut acc = Acc::default();
        let wd = Watchdog::new(&cfg);
        let res = ParallelChunkResult {
            chunk: Chunk {
                index: 0,
                text: "夜鷹が暗い夜空を高く舞っていた。".to_string(),
                est_tokens: 20,
            },
            out: Some(TranslatorOut {
                thought_process: ThoughtProcess::default(),
                translated_text: "Die Nachtschwinge tanzte hoch am dunklen Himmel.".to_string(),
                pov: String::new(),
                new_characters: Vec::new(),
                new_terms: vec![crate::model::NewTerm {
                    jp_term: "夜鷹".to_string(),
                    translated_term: "Nachtschwinge".to_string(),
                    category: "creature".to_string(),
                    gloss: "night bird".to_string(),
                    policy: None,
                    forbidden_translations: Vec::new(),
                    context_rule: None,
                    do_not_translate: None,
                }],
                continuity_notes: Vec::new(),
            }),
            usage: Usage::default(),
            translator_model: ctx.models.translator.clone(),
            guard_errors: Vec::new(),
            aborted: None,
        };
        let outcome = commit_parallel_chunk(&ctx, &mut acc, 1, &res, &wd)
            .await
            .unwrap();
        assert!(
            matches!(outcome, ChunkOutcome::Committed),
            "approved chunk commits"
        );
        assert_eq!(
            client.other_calls.load(Ordering::SeqCst),
            1,
            "exactly one metadata turn on explicit need"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    // Benchmark harness, not a product path: one sleep-per-call mock, a
    // 4-chunk chapter, parallel wall-clock versus a serial loop over the same
    // worker + guard path.
    #[tokio::test]
    async fn bench_parallel_chapter_pipeline() {
        const C0: &str = "The fog over Greycastle had teeth that night. He counted the lamps along the embankment and found one dark where the nightraven perched, wings folded like a mourning coat. The watchman lifted his lantern toward the black water and waited for an answer that never came.";
        const C1: &str = "He woke to the bell of the sunken chapel and followed the sound down the stair. The steps were slick with river water, and halfway down he met Alistair carrying a caged nightraven under his cloak. The stranger pressed a finger to his lips and pointed at the drowned door.";
        const C2: &str = "The farlight on the altar burned bluer whenever the bells stopped. He shielded his eyes and read the names etched into the stone, each one a keeper who had vanished in Veyra. The flame leaned toward him as if it knew his name. He bowed his head and spoke the old vow under his breath.";
        const C3: &str = "He crossed the courtyard with the caged bird hissing softly at his side. The nightraven stared at the moon through the bars and rattled them with its beak. The keeper of the gate stepped aside and let him pass without a word.";
        const T0: &str = "Der Nebel über Greycastle hatte in jener Nacht Zähne. Er zählte die Lampen am Uferdamm und fand eine erloschen, dort wo der Nachtschwinge saß, die Flügel gefaltet wie ein Trauermantel. Der Wächter hob seine Laterne zum schwarzen Wasser und wartete auf eine Antwort, die niemals kam. Kommen Sie näher, flüsterte er, und sehen Sie selbst.";
        const T1: &str = "Er wachte zur Glocke der versunkenen Kapelle auf und folgte dem Klang die Treppe hinab. Die Stufen waren glitschig vom Flusswasser, und auf halbem Weg traf er Alistair, der einen eingesperrten Nachtschwingen unter seinem Mantel trug. Der Fremde legte einen Finger an die Lippen und deutete auf die ertrunkene Tür. Folgen Sie mir, sagte er leise, und schweigen Sie.";
        const T2_VARIANT: &str = "Das ferne Leuchten auf dem Altar brannte blauer, wann immer die Glocken schwiegen. Er schützte seine Augen und las die Namen, die in den Stein gemeißelt waren, jeder ein Hüter, der in Veyra verschwunden war. Die Flamme neigte sich ihm zu, als kennte sie seinen Namen. Bleiben Sie stehen, raunte der Priester, und rühren Sie sich nicht.";
        const T2_FIXED: &str = "Das Fernlicht auf dem Altar brannte blauer, wann immer die Glocken schwiegen. Er schützte seine Augen und las die Namen, die in den Stein gemeißelt waren, jeder ein Hüter, der in Veyra verschwunden war. Die Flamme neigte sich ihm zu, als kennte sie seinen Namen. Bleiben Sie stehen, raunte der Priester, und rühren Sie sich nicht.";
        const T3: &str = "Er durchquerte den Hof, den eingesperrten Vogel leise zischend an seiner Seite. Der Nachtschwinge starrte durch die Gitterstäbe zum Mond und rüttelte mit dem Schnabel daran. Der Torhüter trat beiseite und ließ ihn ohne ein Wort passieren. Beeilen Sie sich, sagte er, die Nacht wartet auf niemanden.";

        struct BenchSleepClient {
            schemas: std::sync::Mutex<Vec<Option<String>>>,
            attempts: std::sync::Mutex<std::collections::HashMap<String, usize>>,
        }
        impl BenchSleepClient {
            fn new() -> Self {
                Self {
                    schemas: std::sync::Mutex::new(Vec::new()),
                    attempts: std::sync::Mutex::new(std::collections::HashMap::new()),
                }
            }
            fn schema_calls(&self, name: &str) -> usize {
                self.schemas
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|s| s.as_deref() == Some(name))
                    .count()
            }
            fn other_calls(&self) -> usize {
                self.schemas.lock().unwrap().iter().filter(|s| s.is_none()).count()
            }
            fn translation_for(&self, body: &str) -> &'static str {
                // Only the raw block is `<<SOURCE_JP>>` + newline; labels and
                // notes use the bare marker, so anchor on that.
                let raw = body
                    .split("<<SOURCE_JP>>\n")
                    .nth(1)
                    .and_then(|tail| tail.split("\n<<END_SOURCE_JP>>").next())
                    .unwrap_or("")
                    .trim();
                let key = if raw == C0 {
                    "c0"
                } else if raw == C1 {
                    "c1"
                } else if raw == C2 {
                    "farlight"
                } else if raw == C3 {
                    "c3"
                } else {
                    panic!("bench: translator request for unknown chunk: {body:?}");
                };
                let mut attempts = self.attempts.lock().unwrap();
                let n = attempts.entry(key.to_string()).or_insert(0);
                *n += 1;
                match (key, *n) {
                    ("farlight", 1) => T2_VARIANT,
                    ("farlight", _) => T2_FIXED,
                    ("c0", _) => T0,
                    ("c1", _) => T1,
                    ("c3", _) => T3,
                    _ => unreachable!(),
                }
            }
        }
        #[async_trait::async_trait]
        impl crate::llm::client::LlmClient for BenchSleepClient {
            async fn chat(
                &self,
                req: &crate::llm::ChatRequest,
            ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
                tokio::time::sleep(std::time::Duration::from_millis(1000)).await;
                let schema_name = match &req.response_format {
                    Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                        Some(json_schema.name.clone())
                    }
                    _ => None,
                };
                self.schemas.lock().unwrap().push(schema_name.clone());
                let content = match schema_name.as_deref() {
                    Some("translation_result") => {
                        let body = req
                            .messages
                            .iter()
                            .filter_map(|m| m.content.as_deref())
                            .collect::<Vec<_>>()
                            .join("\n");
                        let text = self.translation_for(&body);
                        serde_json::json!({
                            "thought_process": {
                                "scene_analysis": "(bench)",
                                "glossary_check": "(bench)"
                            },
                            "translated_text": text,
                            "new_characters": [],
                            "new_terms": [],
                            "continuity_notes": []
                        })
                        .to_string()
                    }
                    Some("review_result") => {
                        serde_json::json!({ "status": "approve", "feedback": [] }).to_string()
                    }
                    _ => "(test orchestrator: no tools)".to_string(),
                };
                Ok(crate::llm::ChatResponse {
                    id: Some("bench-sleep-client".to_string()),
                    model: Some("honya/test".to_string()),
                    choices: vec![crate::llm::Choice {
                        index: 0,
                        message: crate::llm::ResponseMessage {
                            role: Some("assistant".to_string()),
                            content: Some(content),
                            tool_calls: None,
                        },
                        finish_reason: Some("stop".to_string()),
                    }],
                    usage: Some(crate::llm::Usage {
                        prompt_tokens: 1,
                        completion_tokens: 1,
                        total_tokens: 2,
                        cost: 0.0,
                        cost_details: None,
                        ..Default::default()
                    }),
                    service_tier: None,
                })
            }
        }

        let (base, ws) = temp_ws("bench_parallel");
        let mut locked = term("nightraven", "Nachtschwinge");
        locked.policy = Some(crate::model::TermPolicy::HardLocked);
        glossary::upsert(&ws, locked).unwrap();
        let mut preferred = term("farlight", "Fernlicht");
        preferred.policy = Some(crate::model::TermPolicy::Preferred);
        glossary::upsert(&ws, preferred).unwrap();

        let cfg = crate::model::AppConfig {
            parallel_workers: 3,
            review_mode: ReviewMode::GuardFallback,
            orchestrator_mode: crate::model::OrchestratorMode::ChapterPreSync,
            chunk_target_tokens: 1400,
            chunk_hard_cap_tokens: 1900,
            continuity_sentences: 3,
            worker_stagger_ms: 0,
            ..Default::default()
        };
        assert_eq!(cfg.parallel_workers_clamped(), 3);

        let probe = format!("{C0}\n{C1}");
        let naive_before = probe
            .split_whitespace()
            .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()))
            .filter(|w| w.chars().next().is_some_and(|c| c.is_uppercase()))
            .count();
        let candidates = proper_noun_candidates(&probe);
        println!("prefilter: capitalized tokens before={naive_before} candidates after={} ({candidates:?})", candidates.len());
        assert!(candidates.iter().any(|c| c == "Greycastle"), "mid-text name kept: {candidates:?}");
        assert!(candidates.iter().any(|c| c == "Alistair"), "new proper noun kept: {candidates:?}");
        assert!(
            !candidates.iter().any(|c| c == "The" || c == "He"),
            "sentence-initial stopwords dropped: {candidates:?}"
        );

        let client = std::sync::Arc::new(BenchSleepClient::new());
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let ctx = PipelineCtx {
            clients: ClientSet::single(
                client.clone() as std::sync::Arc<dyn crate::llm::client::LlmClient>
            ),
            ws: ws.clone(),
            models: ModelSet::default(),
            cfg: cfg.clone(),
            target_language: TargetLanguage::German,
            source_language: SourceLanguage::English,
            tx: EventTx(tx),
            ctl: RunControl::new(),
            queue: ChapterQueue::default(),
        };

        let texts = [C0, C1, C2, C3];
        let chunks: Vec<Chunk> = texts
            .iter()
            .enumerate()
            .map(|(index, text)| Chunk {
                index,
                text: text.to_string(),
                est_tokens: text.len() / 4,
            })
            .collect();
        let raw = texts.join("\n\n");

        let mut acc = Acc::default();
        run_chapter_presync(&ctx, &mut acc, 1, &raw).await;
        assert_eq!(
            client.other_calls(),
            1,
            "chapter pre-sync fires exactly one orchestrator call (Alistair is uncovered)"
        );

        let wd = Watchdog::new(&ctx.cfg);
        let start_parallel = std::time::Instant::now();
        let ok = process_chapter_parallel(
            &ctx,
            1,
            &chunks,
            &mut acc,
            &wd,
            "",
            &std::collections::BTreeSet::new(),
            chunks.len(),
        )
        .await
        .unwrap();
        let wall_parallel = start_parallel.elapsed();
        assert!(ok, "parallel chapter run completes");

        let mut parallel_retries = 0;
        let mut parallel_stem_repairs = 0;
        while let Ok(ev) = rx.try_recv() {
            if let AppEvent::ChunkRetry { feedback, .. } = ev {
                parallel_retries += 1;
                if feedback.contains("missing glossary stem") {
                    parallel_stem_repairs += 1;
                }
            }
        }
        assert_eq!(parallel_retries, 1, "exactly one repair loop");
        assert_eq!(parallel_stem_repairs, 1, "the repair is the targeted Preferred stem fix");
        assert_eq!(client.schema_calls("translation_result"), 5, "4 chunks + 1 repair");
        assert_eq!(client.schema_calls("review_result"), 0, "guard path never calls the reviewer");
        assert_eq!(client.other_calls(), 1, "no metadata-commit turn on clean chunks");
        let committed = std::fs::read_to_string(ctx.ws.translated(1)).unwrap();
        assert!(committed.contains("Fernlicht"), "repaired rendering landed in the chapter");
        assert!(committed.contains("Nachtschwingen"), "inflected Locked term landed as-is");

        let _ = std::fs::remove_file(ctx.ws.translated(1));
        let client2 = std::sync::Arc::new(BenchSleepClient::new());
        let (tx2, mut rx2) = tokio::sync::mpsc::unbounded_channel();
        let ctx2 = PipelineCtx {
            clients: ClientSet::single(
                client2.clone() as std::sync::Arc<dyn crate::llm::client::LlmClient>
            ),
            ws: ws.clone(),
            models: ModelSet::default(),
            cfg: cfg.clone(),
            target_language: TargetLanguage::German,
            source_language: SourceLanguage::English,
            tx: EventTx(tx2),
            ctl: RunControl::new(),
            queue: ChapterQueue::default(),
        };
        let mut acc2 = Acc::default();
        let wd2 = Watchdog::new(&ctx2.cfg);
        let snapshot = std::sync::Arc::new(tokio::sync::RwLock::new(ParallelSnapshot {
            previous_translation:
                crate::agents::continuity::last_translated_sentences_from_text(
                    "",
                    ctx2.cfg.continuity_sentences,
                ),
        }));
        let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(1));
        let start_seq = std::time::Instant::now();
        for (pos, chunk) in chunks.iter().enumerate() {
            let prev = if pos > 0 {
                Some(chunks[pos - 1].text.clone())
            } else {
                None
            };
            let next = chunks.get(pos + 1).map(|c| c.text.clone());
            let res = translate_chunk_parallel_worker(
                ctx2.clone(),
                1,
                chunk.clone(),
                prev,
                next,
                snapshot.clone(),
                0,
                sem.clone(),
            )
            .await;
            assert!(res.aborted.is_none(), "sequential worker must not abort");
            let outcome = commit_parallel_chunk(&ctx2, &mut acc2, 1, &res, &wd2).await.unwrap();
            assert!(matches!(outcome, ChunkOutcome::Committed), "sequential chunk commits");
        }
        let wall_seq = start_seq.elapsed();
        let mut seq_retries = 0;
        while let Ok(ev) = rx2.try_recv() {
            if let AppEvent::ChunkRetry { .. } = ev {
                seq_retries += 1;
            }
        }
        assert_eq!(seq_retries, 1, "serial loop hits the same single repair");
        assert_eq!(client2.schema_calls("translation_result"), 5, "same 4+1 translator calls");
        assert_eq!(client2.schema_calls("review_result"), 0, "no reviewer on the serial path either");
        assert_eq!(client2.other_calls(), 0, "no orchestrator calls on the serial path");

        let par_ms = wall_parallel.as_millis();
        let seq_ms = wall_seq.as_millis();
        let speedup = seq_ms as f64 / par_ms.max(1) as f64;
        println!("bench_parallel_chapter_pipeline: 4 chunks, 1000 ms/call, workers=3");
        println!("wall_parallel_ms={par_ms} wall_sequential_ms={seq_ms} speedup={speedup:.2}x");
        println!(
            "calls parallel: translator=5 reviewer=0 orchestrator_pre_sync=1 metadata_commit=0"
        );
        println!("calls sequential: translator=5 reviewer=0 orchestrator=0 metadata_commit=0");
        println!("prefilter: before={naive_before} after={} stem_guard_repairs={parallel_stem_repairs}", candidates.len());
        assert!(wall_parallel < wall_seq, "parallel must beat the serial loop");

        let _ = std::fs::remove_dir_all(&base);
    }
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