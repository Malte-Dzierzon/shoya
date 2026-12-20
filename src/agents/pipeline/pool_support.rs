//! Parallel-pool support extracted from `pool.rs` (keeps it under the
//! module-size limit): AIMD pressure classification, the admission-permit
//! acquire, the active-attempt RAII count, and the W11 long-quota park —
//! a worker whose 429 stated a reset past the hold ceiling releases both
//! permits, waits the window out permit-free, then re-acquires and
//! replays the same attempt. `pool.rs` re-exports the pressure items so
//! existing `super::pool::` paths (commit/worker/tests) keep working.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use super::PipelineCtx;
use super::telemetry::ChunkSpan;
use super::watchdog::Watchdog;
use crate::agents::translator::TranslatorStreamError;
use crate::llm::client::{
    LlmClient, MAX_QUOTA_PARKS, ProviderGuard, scheduler_for, translation_guard,
};
use crate::model::{AppEvent, LogLevel};

/// Classify one translator failure for M1: always counts 429/5xx, and records
/// a retry cause only when the pipeline retries on it (`is_retry`).
pub(super) fn note_translator_error(
    span: &mut ChunkSpan,
    e: &TranslatorStreamError,
    is_retry: bool,
) {
    if e.is_rate_limited() {
        span.add_429();
        if is_retry {
            span.add_retry_cause("rate_limited");
        }
    } else if matches!(e.api_status(), Some(s) if (500..600).contains(&s)) {
        span.add_5xx();
        if is_retry {
            span.add_retry_cause("api_5xx");
        }
    } else if e.is_length_truncation() {
        if is_retry {
            span.add_retry_cause("length_truncation");
        }
    } else if e.is_content_policy_block() {
        if is_retry {
            span.add_retry_cause("content_policy");
        }
    } else if e.is_infra_hold() {
        if is_retry {
            span.add_retry_cause("infra_hold");
        }
    } else if is_retry {
        span.add_retry_cause("translator_error");
    }
}

/// AIMD pressure signal, set at the error source (never re-parsed from the
/// human-readable abort text).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PressureKind {
    RateLimited429,
    Stall,
}

impl PressureKind {
    pub(super) fn label(self) -> &'static str {
        match self {
            PressureKind::RateLimited429 => "429",
            PressureKind::Stall => "stall",
        }
    }
}

pub(super) fn pressure_of(e: &TranslatorStreamError) -> PressureKind {
    if e.is_rate_limited() {
        PressureKind::RateLimited429
    } else {
        PressureKind::Stall
    }
}

/// RAII count of translator attempts currently inside
/// `run_translator_attempt` (streaming or waiting on the transport). The
/// dispatcher stall guard defers while any attempt is active: the stream
/// feed pings the per-attempt watchdog, whose active-call stall arm is
/// authoritative for a quiet stream — the dispatcher only trips when no
/// attempt is active and nothing completed for the whole guard window.
/// A quota park also holds this guard: the provider-stated window is
/// legitimate waiting, not a stuck pool (stop still lands via the sliced
/// `ctl` check in [`wait_permit_free`]).
pub(super) struct ActiveAttemptGuard(Arc<AtomicUsize>);

impl ActiveAttemptGuard {
    pub(super) fn new(counter: &Arc<AtomicUsize>) -> Self {
        counter.fetch_add(1, Ordering::Relaxed);
        Self(counter.clone())
    }
}

impl Drop for ActiveAttemptGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Wait for the admission permit while the dispatch stagger elapses
/// concurrently: the worker proceeds at max(stagger, queue wait)
/// instead of paying both serially. With a free permit the stagger
/// still fully elapses before the caller continues (behavior unchanged);
/// under contention the queue wait overlaps the stagger instead of
/// adding to it. `join!` keeps the acquire queued the whole time, so
/// no fair-queue place is lost.
pub(super) async fn acquire_after_stagger(
    semaphore: Arc<tokio::sync::Semaphore>,
    stagger_ms: u64,
) -> Result<tokio::sync::OwnedSemaphorePermit, tokio::sync::AcquireError> {
    let (_staggered, permit) = tokio::join!(
        tokio::time::sleep(Duration::from_millis(stagger_ms)),
        semaphore.acquire_owned()
    );
    permit
}

/// Quota-park wait for one translator failure, if any: the failure's own
/// long window ([`LlmError::quota_wait_secs`](crate::llm::client::LlmError::quota_wait_secs)),
/// widened to the scheduler's shared deadline when a concurrent worker
/// noted a later one. `None` keeps the pool's existing classification.
pub(super) fn park_wait_for(
    e: &TranslatorStreamError,
    client: &dyn LlmClient,
    parks_used: u32,
    has_partial: bool,
) -> Option<Duration> {
    let quota = e.llm_error().quota_wait_secs()?;
    let remaining = scheduler_for(&client.scheduler_key()).quota_remaining();
    quota_park_plan(parks_used, has_partial, Some(quota), remaining)
}

/// Pure quota-park decision: park permit-free for the provider-stated
/// window (or the scheduler's later shared deadline) unless a partial
/// stream already escaped (a replay would drop it), the fault carries
/// no long window, or this chunk already used its park budget
/// ([`MAX_QUOTA_PARKS`]) — then the fault surfaces through the existing
/// classification.
fn quota_park_plan(
    parks_used: u32,
    has_partial: bool,
    quota_secs: Option<u64>,
    scheduler_remaining: Duration,
) -> Option<Duration> {
    let quota = quota_secs?;
    if has_partial || parks_used >= MAX_QUOTA_PARKS {
        return None;
    }
    Some(Duration::from_secs(quota).max(scheduler_remaining))
}

/// Wait out a long quota window with no permits held (the caller drops
/// its admission permit and lane guard first). Sliced at 1s so a stop
/// lands promptly and the chapter watchdog inside `wd` sees progress;
/// `false` when the run was stopped mid-wait. The log line makes the
/// park bus/`AppEvent`-visible as quota-waiting, not queueing.
pub(super) async fn wait_permit_free(
    ctx: &PipelineCtx,
    wd: &Watchdog,
    active_attempts: &Arc<AtomicUsize>,
    chapter: u32,
    chunk_idx: usize,
    wait: Duration,
    parks_used: u32,
) -> bool {
    ctx.tx.send(AppEvent::Log {
        level: LogLevel::Warn,
        msg: format!(
            "ch{chapter} chunk{chunk_idx}: quota window {}s — permit released, parked quota-waiting ({parks_used}/{MAX_QUOTA_PARKS})",
            wait.as_secs()
        ),
    });
    let _park_active = ActiveAttemptGuard::new(active_attempts);
    let mut waited = Duration::ZERO;
    while waited < wait {
        let step = (wait - waited).min(Duration::from_secs(1));
        tokio::time::sleep(step).await;
        waited += step;
        wd.ping();
        if ctx.ctl.is_stopped() {
            return false;
        }
    }
    true
}

/// Re-acquire the admission permit (stagger included) and the
/// translation lane after a quota park. `None` when the semaphore is
/// closed — the caller aborts the chunk with its existing message.
pub(super) async fn reacquire_after_park(
    semaphore: &Arc<tokio::sync::Semaphore>,
    stagger_ms: u64,
    client: &dyn LlmClient,
) -> Option<(tokio::sync::OwnedSemaphorePermit, ProviderGuard)> {
    let permit = acquire_after_stagger(semaphore.clone(), stagger_ms)
        .await
        .ok()?;
    let lane = translation_guard(client).await;
    Some((permit, lane))
}

#[cfg(test)]
mod stagger_tests {
    use super::acquire_after_stagger;
    use std::time::Duration;

    #[tokio::test]
    async fn free_permit_still_elapses_the_stagger() {
        let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(1));
        let start = std::time::Instant::now();
        let _permit = acquire_after_stagger(sem, 60).await.expect("permit");
        let elapsed = start.elapsed();
        assert!(
            elapsed >= Duration::from_millis(50),
            "stagger must elapse even with a free permit: {elapsed:?}"
        );
    }

    #[tokio::test]
    async fn contended_permit_overlaps_the_stagger() {
        let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(0));
        let releaser = sem.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(150)).await;
            releaser.add_permits(1);
        });
        let start = std::time::Instant::now();
        let _permit = acquire_after_stagger(sem, 150).await.expect("permit");
        let elapsed = start.elapsed();
        // max(150, 150) ≈ 150 ms; the old serial stagger-then-acquire
        // would take >= 300 ms.
        assert!(
            elapsed >= Duration::from_millis(130),
            "permit arrives only at ~150 ms: {elapsed:?}"
        );
        assert!(
            elapsed < Duration::from_millis(260),
            "stagger and queue wait must overlap, not sum: {elapsed:?}"
        );
    }

    #[tokio::test]
    async fn zero_stagger_acquires_without_delay() {
        let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(1));
        let start = std::time::Instant::now();
        let _permit = acquire_after_stagger(sem, 0).await.expect("permit");
        assert!(
            start.elapsed() < Duration::from_millis(100),
            "zero stagger must not delay a free permit"
        );
    }
}

#[cfg(test)]
mod quota_park_tests {
    use super::quota_park_plan;
    use crate::llm::client::MAX_QUOTA_PARKS;
    use std::time::Duration;

    /// W11: a long quota window parks for the full stated window — the
    /// worker releases its permits instead of polling 60s steps inside
    /// them — and a later shared scheduler deadline wins over the
    /// worker's own hint.
    #[test]
    fn long_window_parks_full_and_shared_deadline_wins() {
        assert_eq!(
            quota_park_plan(0, false, Some(13_378), Duration::from_secs(5)),
            Some(Duration::from_secs(13_378))
        );
        assert_eq!(
            quota_park_plan(0, false, Some(61), Duration::from_secs(7_200)),
            Some(Duration::from_secs(7_200)),
            "concurrent worker noted a later deadline"
        );
    }

    /// W11 converse: no long window (short 429), an escaped partial
    /// stream, and an exhausted park budget all keep the existing
    /// classification — no park, no permit release.
    #[test]
    fn short_partial_or_spent_budget_never_parks() {
        assert_eq!(
            quota_park_plan(0, false, None, Duration::from_secs(7_200)),
            None
        );
        assert_eq!(quota_park_plan(0, true, Some(3_600), Duration::ZERO), None);
        assert_eq!(
            quota_park_plan(MAX_QUOTA_PARKS, false, Some(3_600), Duration::ZERO),
            None,
            "budget spent: surface via the existing abort path"
        );
        assert_eq!(
            quota_park_plan(MAX_QUOTA_PARKS - 1, false, Some(3_600), Duration::ZERO),
            Some(Duration::from_secs(3_600))
        );
    }
}
