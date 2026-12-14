//! Stream watchdog: repetition detection and stall arms (from `pipeline.rs`; unchanged).

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use super::RunControl;
use crate::model::AppConfig;
/// Why the chapter-level watchdog tripped.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum LoopReason {
    /// The chapter made no pipeline progress for `loop_stall_secs`.
    Stall,
}

impl LoopReason {
    pub(super) fn describe(self) -> &'static str {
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
pub fn source_repetition_budget(text: &str) -> usize {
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

pub(super) fn line_repetition_run(text: &str) -> usize {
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
pub(super) fn stream_tail_repetition_run(text: &str) -> usize {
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
pub(super) fn trailing_mono_run(text: &str) -> usize {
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
pub fn looks_like_degenerate_repetition(text: &str, source_budget: usize) -> bool {
    if trailing_mono_run(text) > REP_MONO_MAX {
        return true;
    }
    let run = stream_tail_repetition_run(text);
    run >= REP_MIN_REPEATS && run > source_budget.saturating_add(REP_SOURCE_SLACK)
}

pub(super) fn repeating_unit_has_signal(unit: &[char]) -> bool {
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

pub(super) fn is_combining_mark(ch: char) -> bool {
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
pub struct Watchdog {
    /// Master switch (`loop_stall_secs > 0`). When off, neither arm trips.
    enabled: bool,
    /// Stall window; `None` disables only the time arm (repetition still runs).
    stall: Option<Duration>,
    /// Last time the pipeline reported progress (a step or a streamed delta).
    last_progress: Mutex<Instant>,
    /// First streamed delta of the current translator attempt (M1 TTFT source).
    /// Set on the first `feed_stream` after each `begin_chunk`, read promptly
    /// by the owning worker; never held across `.await` (sync clone only).
    first_feed: Mutex<Option<Instant>>,
    /// M1 telemetry handle for this run (set once per volume by the chapter
    /// driver; `None` in tests and when the writer could not start).
    telemetry: Mutex<Option<super::telemetry::TelemetryHandle>>,
    /// Active external model calls. These can be legitimately quiet for a while.
    external_waits: AtomicU32,
    /// Rolling tail of the current chunk's streamed Thai (bounded).
    repeat_buf: Mutex<String>,
    /// Chars accumulated since the last repetition scan (throttle).
    since_check: Mutex<usize>,
    /// Set once the repetition detector fires; cleared per chunk/chapter.
    pub(super) repetition: AtomicBool,
    /// Max consecutive SOURCE_JP unit run for this chunk (literary-repeat budget).
    source_budget: AtomicUsize,
}

impl Watchdog {
    // M10 lock discipline (proof): every `Mutex` below is a `std::sync::Mutex`
    // held only for a short synchronous critical section — the guard is always
    // dropped before any `.await` (sleep/poll) point, so no await ever runs
    // while a std lock is held. Poisoning recovers via `into_inner`: each lock
    // guards plain re-readable state (`Instant`, `String`, counters, `Option`),
    // and a panic mid-section only leaves that one piece stale, which the next
    // `ping`/`reset` refreshes. Never a hang, never a crash.
    pub(super) fn new(cfg: &AppConfig) -> Self {
        let enabled = cfg.loop_stall_secs > 0;
        let stall = enabled.then(|| Duration::from_secs(cfg.loop_stall_secs));
        Self {
            enabled,
            stall,
            last_progress: Mutex::new(Instant::now()),
            first_feed: Mutex::new(None),
            telemetry: Mutex::new(None),
            external_waits: AtomicU32::new(0),
            repeat_buf: Mutex::new(String::new()),
            since_check: Mutex::new(0),
            repetition: AtomicBool::new(false),
            source_budget: AtomicUsize::new(0),
        }
    }

    /// Fresh watchdog with this watchdog's stall configuration (and
    /// telemetry handle): the concurrent-chapter driver gives every chapter
    /// task its own stall tracker derived from the volume watchdog, instead
    /// of rebuilding one from `cfg` (which would drop injected windows).
    pub(super) fn new_like(&self) -> Self {
        Self {
            enabled: self.enabled,
            stall: self.stall,
            last_progress: Mutex::new(Instant::now()),
            first_feed: Mutex::new(None),
            telemetry: Mutex::new(self.telemetry()),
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
    pub(super) fn with_stall(stall: Option<Duration>) -> Self {
        Self {
            enabled: true,
            stall,
            last_progress: Mutex::new(Instant::now()),
            first_feed: Mutex::new(None),
            telemetry: Mutex::new(None),
            external_waits: AtomicU32::new(0),
            repeat_buf: Mutex::new(String::new()),
            since_check: Mutex::new(0),
            repetition: AtomicBool::new(false),
            source_budget: AtomicUsize::new(0),
        }
    }

    /// M1 telemetry handle for this watchdog's run, if one was installed.
    pub(super) fn telemetry(&self) -> Option<super::telemetry::TelemetryHandle> {
        self.telemetry
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Install (or replace, per volume) the M1 telemetry handle.
    pub(super) fn set_telemetry(&self, handle: super::telemetry::TelemetryHandle) {
        *self.telemetry.lock().unwrap_or_else(|e| e.into_inner()) = Some(handle);
    }

    /// First streamed delta of the current attempt, if any delta arrived.
    pub(super) fn first_feed(&self) -> Option<Instant> {
        *self.first_feed.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Record pipeline progress (resets the stall timer).
    pub(super) fn ping(&self) {
        *self.last_progress.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
    }

    pub(super) fn external_wait(&self) -> WatchdogExternalWait<'_> {
        self.external_waits.fetch_add(1, Ordering::Relaxed);
        self.ping();
        WatchdogExternalWait { wd: self }
    }

    /// Feed a streamed Translator delta: counts as progress and feeds the
    /// repetition detector (a loop streams plenty, so it must not look like a stall).
    pub(super) fn feed_stream(&self, delta: &str) {
        self.ping();
        {
            let mut first = self.first_feed.lock().unwrap_or_else(|e| e.into_inner());
            if first.is_none() {
                *first = Some(Instant::now());
            }
        }
        if !self.enabled || self.repetition.load(Ordering::Relaxed) {
            return;
        }
        let mut buf = self.repeat_buf.lock().unwrap_or_else(|e| e.into_inner());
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
        let mut since = self.since_check.lock().unwrap_or_else(|e| e.into_inner());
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
    pub(super) fn reset_chunk(&self) {
        self.repeat_buf
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        *self.since_check.lock().unwrap_or_else(|e| e.into_inner()) = 0;
        *self.first_feed.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.repetition.store(false, Ordering::Relaxed);
        self.source_budget.store(0, Ordering::Relaxed);
        self.ping();
    }

    /// Begin a translator attempt: clear stream state and budget literary repeats
    /// already present in SOURCE_JP so faithful echoes do not trip the loop arm.
    pub(super) fn begin_chunk(&self, source_jp: &str) {
        self.reset_chunk();
        self.source_budget
            .store(source_repetition_budget(source_jp), Ordering::Relaxed);
    }

    /// Reset everything for a fresh chapter attempt.
    pub(super) fn reset_chapter(&self) {
        self.reset_chunk();
    }

    pub(super) fn repetition_triggered(&self) -> bool {
        self.repetition.load(Ordering::Relaxed)
    }

    /// Resolve as soon as the active chunk's stream looks like a repetition loop.
    pub(super) async fn watch_repetition(&self, ctl: &RunControl) {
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

    pub(super) async fn watch_active_call_stall(&self, ctl: &RunControl) -> LoopReason {
        self.watch_stall(ctl, true).await
    }

    /// Resolve as soon as the chapter stalls outside an active model call. Polls a
    /// few times a second; treats a paused/stopped run as progress so it does not
    /// falsely read as a stall.
    pub(super) async fn watch(&self, ctl: &RunControl) -> LoopReason {
        self.watch_stall(ctl, false).await
    }

    pub(super) async fn watch_stall(
        &self,
        ctl: &RunControl,
        include_external_waits: bool,
    ) -> LoopReason {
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
                let idle = self
                    .last_progress
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .elapsed();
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

pub struct WatchdogExternalWait<'a> {
    wd: &'a Watchdog,
}

impl Drop for WatchdogExternalWait<'_> {
    fn drop(&mut self) {
        self.wd.external_waits.fetch_sub(1, Ordering::Relaxed);
        self.wd.ping();
    }
}
