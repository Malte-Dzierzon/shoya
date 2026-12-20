//! Central per-provider scheduler (M6): per-endpoint in-flight cap,
//! `Retry-After` gate and translation-over-background priority.
//!
//! Independent pipeline workers each ran their own [`RetryPolicy`] backoff, so
//! a burst of 429s retried in lockstep (retry storm). This module is the single
//! place where provider pressure is coordinated:
//! - one [`ProviderScheduler`] per endpoint (`base_url`), shared via a global
//!   registry keyed by endpoint string;
//! - a `not_until` gate fed by every observed `RateLimited{retry_after}` — all
//!   workers (and retries inside the transports) wait on the same deadline;
//! - an in-flight semaphore cap (default effectively unlimited, so no behavior
//!   change when limits are unset);
//! - priority lanes: [`Lane::Translation`] preempts [`Lane::Background`]
//!   (presync / orchestrator metadata / bible prescan starve, never the reverse).
//!
//! Transports honor the gate on every attempt and feed `Retry-After` back;
//! the pipeline holds a lane guard around each LLM call. M2 reads
//! [`pressure_delay_ms_capped`] to feed the dispatch stagger/AIMD.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// Backoff ceiling for one scheduler hold: the shared hold ceiling from
/// `retry` (one hold step stays bounded, and every gate agrees on it).
pub const SCHEDULER_HOLD_MAX_SECS: u64 = super::retry::HOLD_MAX_SECS;

/// Default in-flight permits when no limit is configured: effectively
/// unlimited, so enabling the scheduler alone changes no admission behavior —
/// only the `Retry-After` gate and lane priority apply.
const DEFAULT_INFLIGHT: usize = 1024;

/// Which lane an LLM call belongs to. Chunk translation preempts everything
/// else; presync, per-chunk orchestrator metadata and the bible prescan run
/// as background.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lane {
    Translation,
    Background,
}

/// Central per-endpoint scheduler. Atomics + a `std` deadline mutex whose
/// guard is never held across `.await` (copy the deadline, drop the guard,
/// then sleep; the registry lock is dropped before any await either).
pub struct ProviderScheduler {
    sem: Arc<Semaphore>,
    not_until: std::sync::Mutex<Instant>,
    quota_until: std::sync::Mutex<Instant>,
    quota_secs: AtomicU64,
    last_retry_after: AtomicU64,
    translation_waiters: AtomicUsize,
    translation_active: AtomicUsize,
}

impl ProviderScheduler {
    /// New scheduler with an optional in-flight cap.
    /// `None` means effectively unlimited (`DEFAULT_INFLIGHT`).
    pub fn new(max_inflight: Option<usize>) -> Self {
        let permits = max_inflight.unwrap_or(DEFAULT_INFLIGHT).max(1);
        Self {
            sem: Arc::new(Semaphore::new(permits)),
            not_until: std::sync::Mutex::new(Instant::now()),
            quota_until: std::sync::Mutex::new(Instant::now()),
            quota_secs: AtomicU64::new(0),
            last_retry_after: AtomicU64::new(0),
            translation_waiters: AtomicUsize::new(0),
            translation_active: AtomicUsize::new(0),
        }
    }

    /// Last `Retry-After` hint observed (seconds, capped), while its gate
    /// window is still open. Feeds M2 stagger; once the deadline passes the
    /// hint is stale (workers are flowing again) and reads as 0 instead of
    /// pinning the process to the largest hint ever seen.
    pub fn retry_after_secs(&self) -> u64 {
        let hint = self.last_retry_after.load(Ordering::Relaxed);
        if hint == 0 {
            return 0;
        }
        let expired = *self.not_until.lock().unwrap_or_else(|e| e.into_inner()) <= Instant::now();
        if expired {
            self.last_retry_after.store(0, Ordering::Relaxed);
            0
        } else {
            hint
        }
    }

    /// Record a `RateLimited{retry_after}`: raise the shared gate (capped) so
    /// concurrent workers back off together instead of storming. A hint past
    /// the hold ceiling additionally records the full quota window (see
    /// [`Self::note_quota_window`]) — the gate step stays capped, the window
    /// does not. Returns the capped seconds actually applied.
    pub fn note_rate_limited(&self, retry_after: u64) -> u64 {
        let capped = retry_after.min(SCHEDULER_HOLD_MAX_SECS);
        self.last_retry_after.fetch_max(capped, Ordering::Relaxed);
        // Gate bump under the deadline lock (guard held only for the
        // compare/assign, never across `.await`): a contended note blocks
        // briefly and always lands — no `try_lock` loss.
        let mut guard = self.not_until.lock().unwrap_or_else(|e| e.into_inner());
        let next = Instant::now() + Duration::from_secs(capped);
        if next > *guard {
            *guard = next;
        }
        if retry_after > SCHEDULER_HOLD_MAX_SECS {
            self.note_quota_window(retry_after);
        }
        capped
    }

    /// Source-aware 429 intake: classify first, then either ride the gate or
    /// stay out of its way. A `Hold` route whose effective hint passes the
    /// hold ceiling additionally records the full uncapped quota window, so
    /// permit-free quota parks can wait it out (the gate step itself stays
    /// capped at [`SCHEDULER_HOLD_MAX_SECS`]).
    ///
    /// - FreeTier/`Unknown` → `Hold`: the gate is raised by `min(reset, 60s)`
    ///   (see [`capped_wait`](super::rate_source::capped_wait)) so concurrent
    ///   workers back off together; returns the applied route.
    /// - `UpstreamSharedPool` → `Failover`: the gate is left untouched on
    ///   purpose, so the failover attempt the caller is about to make on the
    ///   same endpoint is not blocked by the very 429 it is escaping.
    ///   No permit crosses an await here — pure counter/mutex work.
    pub fn note_rate_limited_with_source(
        &self,
        source: super::rate_source::LimitSource,
        reset_after_secs: Option<u64>,
        retry_after: u64,
    ) -> super::rate_source::RateRoute {
        let route = super::rate_source::route_for(source, reset_after_secs, retry_after);
        if let super::rate_source::RateRoute::Hold { wait_secs } = route {
            self.note_rate_limited(wait_secs);
            // Effective hint before the cap, same precedence as `route_for`.
            let effective = reset_after_secs.unwrap_or(retry_after);
            if effective > SCHEDULER_HOLD_MAX_SECS {
                self.note_quota_window(effective);
            }
        }
        route
    }

    /// Record a long quota window uncapped: the shared deadline only ever
    /// moves out, and `quota_secs` follows the note that set it. Short
    /// hints never call this — they ride the capped gate alone.
    fn note_quota_window(&self, secs: u64) {
        let mut guard = self.quota_until.lock().unwrap_or_else(|e| e.into_inner());
        let next = Instant::now() + Duration::from_secs(secs);
        if next > *guard {
            *guard = next;
            self.quota_secs.store(secs, Ordering::Relaxed);
        }
    }

    /// Remaining provider-stated quota window, uncapped; `0` once it has
    /// passed (the stored hint clears with the deadline, like
    /// [`Self::retry_after_secs`]). Pool workers park permit-free for this
    /// long instead of polling inside a permit.
    pub fn quota_remaining(&self) -> Duration {
        let deadline = *self.quota_until.lock().unwrap_or_else(|e| e.into_inner());
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            self.quota_secs.store(0, Ordering::Relaxed);
        }
        remaining
    }

    /// [`Self::quota_remaining`] in whole seconds.
    pub fn quota_wait_secs(&self) -> u64 {
        self.quota_remaining().as_secs()
    }

    /// Wait until the `Retry-After` gate passes. Lane-agnostic: used inside
    /// transports before every attempt (including retries).
    pub async fn wait_retry_gate(&self) {
        loop {
            // Copy the deadline under the lock; the guard drops at the end
            // of this statement, before the sleep — never held across `.await`.
            let deadline = *self.not_until.lock().unwrap_or_else(|e| e.into_inner());
            let now = Instant::now();
            if deadline <= now {
                return;
            }
            tokio::time::sleep(deadline - now).await;
        }
    }

    /// Acquire one scheduling slot on `lane`, honoring priority + gate +
    /// in-flight cap. The returned guard releases the slot (and the
    /// translation-active count) on drop.
    pub async fn acquire(self: &Arc<Self>, lane: Lane) -> ProviderGuard {
        // Background yields to translation: while a translation is waiting or
        // running, background waits (translation starves background, not vice
        // versa). Polled so a finished translation always releases waiters.
        let mut waiter = None;
        if lane == Lane::Background {
            while self.translation_waiters.load(Ordering::Relaxed) > 0
                || self.translation_active.load(Ordering::Relaxed) > 0
            {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        } else {
            self.translation_waiters.fetch_add(1, Ordering::Relaxed);
            // RAII: cancelling the acquire while parked in the gate/semaphore
            // wait below drops this guard and releases the waiter count, so a
            // cancelled translation can never starve the background lane.
            waiter = Some(TranslationWaiterGuard {
                sched: Arc::clone(self),
                armed: true,
            });
        }
        // Gate first (shared deadline), then the in-flight semaphore.
        self.wait_retry_gate().await;
        let permit = self.sem.clone().acquire_owned().await.ok();
        if lane == Lane::Translation {
            if let Some(mut guard) = waiter.take() {
                guard.release();
            }
            self.translation_active.fetch_add(1, Ordering::Relaxed);
        }
        ProviderGuard {
            scheduler: Some(Arc::clone(self)),
            _permit: permit,
            active_token: lane == Lane::Translation,
        }
    }

    /// [`Self::acquire`] bounded by `timeout`: `None` when the slot was not
    /// granted within the budget (background lane parked behind running
    /// translation, or the `Retry-After` gate still shut — the gate can be
    /// re-extended by concurrent 429 notes, so the cap wraps the whole
    /// acquire, not one wait step). Cancellation is safe: dropping the
    /// inner acquire releases the translation-waiter count via its RAII
    /// guard, so a timed-out acquire never leaks lane state. Translation
    /// callers keep the unbounded [`Self::acquire`] — their guard is the
    /// working bound itself, not a background wait.
    pub async fn acquire_timeout(
        self: &Arc<Self>,
        lane: Lane,
        timeout: Duration,
    ) -> Option<ProviderGuard> {
        tokio::time::timeout(timeout, self.acquire(lane)).await.ok()
    }
}

/// RAII counter for one parked translation acquire: dropping releases the
/// `translation_waiters` increment unless `release` already consumed it on
/// the success path (waiter → active handoff).
struct TranslationWaiterGuard {
    sched: Arc<ProviderScheduler>,
    armed: bool,
}

impl TranslationWaiterGuard {
    fn release(&mut self) {
        if self.armed {
            self.armed = false;
            self.sched
                .translation_waiters
                .fetch_sub(1, Ordering::Relaxed);
        }
    }
}

impl Drop for TranslationWaiterGuard {
    fn drop(&mut self) {
        self.release();
    }
}

/// Held scheduling slot. Dropping releases the semaphore permit and, for
/// translation guards, the translation-active count so background resumes.
pub struct ProviderGuard {
    scheduler: Option<Arc<ProviderScheduler>>,
    _permit: Option<OwnedSemaphorePermit>,
    active_token: bool,
}

impl Drop for ProviderGuard {
    fn drop(&mut self) {
        if self.active_token
            && let Some(sched) = self.scheduler.as_ref()
        {
            sched.translation_active.fetch_sub(1, Ordering::Relaxed);
        }
    }
}

fn registry() -> &'static std::sync::Mutex<HashMap<String, Arc<ProviderScheduler>>> {
    static REG: std::sync::OnceLock<std::sync::Mutex<HashMap<String, Arc<ProviderScheduler>>>> =
        std::sync::OnceLock::new();
    REG.get_or_init(|| std::sync::Mutex::new(HashMap::new()))
}

/// Shared scheduler for `endpoint` (per-endpoint token bucket / in-flight
/// cap home). Default caps are unlimited; the `Retry-After` gate and lane
/// priority always apply. The registry lock is never held across `.await`.
pub fn scheduler_for(endpoint: &str) -> Arc<ProviderScheduler> {
    let mut map = registry().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(s) = map.get(endpoint) {
        return Arc::clone(s);
    }
    let s = Arc::new(ProviderScheduler::new(None));
    map.insert(endpoint.to_string(), Arc::clone(&s));
    s
}

/// Highest last `Retry-After` (ms) across schedulers, capped at `ceiling_ms`.
/// M2 feeds this into the dispatch stagger alongside the per-abort parse, so
/// a centrally observed hint spreads the next spawns even when the abort
/// string path misses it.
pub fn pressure_delay_ms_capped(ceiling_ms: u64) -> u64 {
    if ceiling_ms == 0 {
        return 0;
    }
    let map = registry().lock().unwrap_or_else(|e| e.into_inner());
    let max_secs = map
        .values()
        .map(|s| s.retry_after_secs())
        .max()
        .unwrap_or(0);
    max_secs.saturating_mul(1000).min(ceiling_ms)
}

/// Acquire a translation-lane slot for `client`'s endpoint.
pub async fn translation_guard(client: &dyn crate::llm::client::LlmClient) -> ProviderGuard {
    scheduler_for(&client.scheduler_key())
        .acquire(Lane::Translation)
        .await
}

/// Acquire a background-lane slot for `client`'s endpoint (yields to
/// in-flight translation), bounded by `timeout` (`cfg.timeout()` at the
/// call sites): `None` when translation held the lane past the budget —
/// the caller then takes its existing log-and-skip path instead of
/// parking behind a whole chapter of chunk work.
pub async fn background_guard_timeout(
    client: &dyn crate::llm::client::LlmClient,
    timeout: Duration,
) -> Option<ProviderGuard> {
    scheduler_for(&client.scheduler_key())
        .acquire_timeout(Lane::Background, timeout)
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn burst_backs_off_per_provider_no_storm() {
        // Direct instances (never the global registry): parallel pipeline
        // tests share the registry, so a test-noted gate here would leak into
        // M2 stagger reads elsewhere and flake the suite.
        let sched = Arc::new(ProviderScheduler::new(None));
        sched.note_rate_limited(1);
        let t0 = Instant::now();
        let mut set = tokio::task::JoinSet::new();
        for _ in 0..8 {
            let s = Arc::clone(&sched);
            set.spawn(async move {
                s.wait_retry_gate().await;
            });
        }
        while set.join_next().await.is_some() {}
        let elapsed = t0.elapsed();
        assert!(
            elapsed >= Duration::from_millis(800),
            "burst did not back off together: {elapsed:?}"
        );
        // Per-provider isolation: another endpoint is not gated.
        let other = ProviderScheduler::new(None);
        let t1 = Instant::now();
        other.wait_retry_gate().await;
        assert!(
            t1.elapsed() < Duration::from_millis(300),
            "unrelated provider gated: {:?}",
            t1.elapsed()
        );
    }

    #[tokio::test]
    async fn translation_starves_background_not_vice_versa() {
        let sched = Arc::new(ProviderScheduler::new(Some(4)));
        let _tguard = sched.acquire(Lane::Translation).await;
        let bg = tokio::time::timeout(Duration::from_millis(120), sched.acquire(Lane::Background));
        tokio::pin!(bg);
        let pending = tokio::time::timeout(Duration::from_millis(80), &mut bg).await;
        assert!(
            pending.is_err(),
            "background slipped past active translation"
        );
        drop(_tguard);
        let _guard = tokio::time::timeout(Duration::from_secs(2), bg)
            .await
            .expect("background acquire timed out")
            .expect("background acquire failed");
    }

    #[tokio::test]
    async fn background_acquire_times_out_while_translation_active() {
        let sched = Arc::new(ProviderScheduler::new(Some(4)));
        let _tguard = sched.acquire(Lane::Translation).await;
        // Translation held permanently: the capped background acquire
        // gives up at its budget instead of polling forever (a whole
        // chapter drain behind the lane).
        let started = Instant::now();
        let none = sched
            .acquire_timeout(Lane::Background, Duration::from_millis(120))
            .await;
        assert!(none.is_none(), "background acquire must give up at its cap");
        let elapsed = started.elapsed();
        assert!(
            elapsed >= Duration::from_millis(100) && elapsed < Duration::from_secs(2),
            "cap did not trip at ~120ms: {elapsed:?}"
        );
        // The Retry-After gate is inside the same cap: a shut gate (here
        // re-extendable by concurrent 429 notes) cannot park the caller
        // past the budget either.
        let gated = Arc::new(ProviderScheduler::new(None));
        gated.note_rate_limited(60);
        let none = gated
            .acquire_timeout(Lane::Background, Duration::from_millis(120))
            .await;
        assert!(
            none.is_none(),
            "gated background acquire must give up at its cap"
        );
        // Normal case unchanged: a free lane grants immediately.
        drop(_tguard);
        let guard = sched
            .acquire_timeout(Lane::Background, Duration::from_secs(2))
            .await;
        assert!(guard.is_some(), "free background lane must grant at once");
    }

    #[test]
    fn max_backoff_respected() {
        let sched = ProviderScheduler::new(None);
        let applied = sched.note_rate_limited(3600);
        assert_eq!(applied, SCHEDULER_HOLD_MAX_SECS);
        assert_eq!(sched.retry_after_secs(), SCHEDULER_HOLD_MAX_SECS);
    }

    #[tokio::test]
    async fn freetier_429_feeds_the_gate_upstream_does_not() {
        use super::super::rate_source::{LimitSource, RateRoute};
        let sched = Arc::new(ProviderScheduler::new(None));
        // FreeTier with a reset: gate raised by min(reset, 60).
        let route = sched.note_rate_limited_with_source(LimitSource::FreeTierPerMinute, Some(2), 1);
        assert_eq!(route, RateRoute::Hold { wait_secs: 2 });
        assert_eq!(sched.retry_after_secs(), 2);
        // A reset past the ceiling: min, not a hard cut.
        let route =
            sched.note_rate_limited_with_source(LimitSource::FreeTierPerMinute, Some(3600), 1);
        assert_eq!(route, RateRoute::Hold { wait_secs: 60 });
        // Upstream: failover, gate untouched — the next attempt on this
        // endpoint (the failover target) must not wait.
        let fresh = Arc::new(ProviderScheduler::new(None));
        let route = fresh.note_rate_limited_with_source(LimitSource::UpstreamSharedPool, None, 1);
        assert_eq!(route, RateRoute::Failover);
        assert_eq!(fresh.retry_after_secs(), 0);
        fresh.wait_retry_gate().await;
    }

    #[tokio::test]
    async fn retry_after_hint_expires_with_its_gate_window() {
        let sched = ProviderScheduler::new(None);
        sched.note_rate_limited(1);
        assert_eq!(
            sched.retry_after_secs(),
            1,
            "hint live while the gate is shut"
        );
        sched.wait_retry_gate().await;
        assert_eq!(
            sched.retry_after_secs(),
            0,
            "hint stale once the gate opens"
        );
    }

    #[tokio::test]
    async fn cancelled_translation_acquire_does_not_leak_waiter() {
        let sched = Arc::new(ProviderScheduler::new(None));
        // Gate shut for a minute: the acquire parks inside the gate wait.
        sched.note_rate_limited(60);
        let s = Arc::clone(&sched);
        let task = tokio::spawn(async move { s.acquire(Lane::Translation).await });
        for _ in 0..200 {
            if sched.translation_waiters.load(Ordering::Relaxed) > 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(sched.translation_waiters.load(Ordering::Relaxed), 1);
        task.abort();
        let _ = task.await;
        assert_eq!(
            sched.translation_waiters.load(Ordering::Relaxed),
            0,
            "cancelled acquire leaked translation_waiters (background lane would starve)"
        );
    }
    #[tokio::test]
    async fn scheduler_semaphore_cap_blocks_until_guard_drop() {
        // `Some(2)` cap: the third Background acquire parks on the semaphore
        // (no translation active, gate open — the semaphore is the only
        // blocker). Proven like `translation_starves_background...`: a
        // pinned pending acquire a short timeout cannot complete, then
        // completes once a guard drops. `available_permits` pins the
        // exhausted state itself with no timing at all.
        let sched = Arc::new(ProviderScheduler::new(Some(2)));
        let _g1 = sched.acquire(Lane::Background).await;
        let _g2 = sched.acquire(Lane::Background).await;
        assert_eq!(sched.sem.available_permits(), 0, "cap of 2 exhausted");
        let pending = sched.acquire(Lane::Background);
        tokio::pin!(pending);
        let blocked = tokio::time::timeout(Duration::from_millis(80), &mut pending).await;
        assert!(blocked.is_err(), "third acquire slipped past the cap");
        drop(_g1);
        let _g3 = tokio::time::timeout(Duration::from_secs(2), pending)
            .await
            .expect("acquire must proceed after a guard drop");
        assert_eq!(sched.sem.available_permits(), 0, "freed permit re-taken");
        drop(_g3);
        drop(_g2);
        assert_eq!(sched.sem.available_permits(), 2, "all permits returned");
    }

    #[tokio::test]
    async fn scheduler_zero_cap_clamps_to_one() {
        // `new(Some(0))`: the `.max(1)` clamp in `new` must yield exactly
        // one permit — never a permanently shut semaphore.
        let sched = Arc::new(ProviderScheduler::new(Some(0)));
        assert_eq!(sched.sem.available_permits(), 1, "Some(0) clamps to one");
        let _g1 = tokio::time::timeout(Duration::from_secs(2), sched.acquire(Lane::Background))
            .await
            .expect("the clamped permit must grant");
        let none = sched
            .acquire_timeout(Lane::Background, Duration::from_millis(120))
            .await;
        assert!(none.is_none(), "second acquire must block at one permit");
        drop(_g1);
        let _g2 = tokio::time::timeout(Duration::from_secs(2), sched.acquire(Lane::Background))
            .await
            .expect("permit must grant again after drop");
    }

    #[test]
    fn scheduler_for_same_endpoint_shares_instance() {
        // The registry is process-global: unique endpoint strings per run
        // (pid + sequence) keep this test independent of every other test
        // that touches `scheduler_for` in the full suite.
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let endpoint = format!(
            "https://p32-sched-registry-{}-{n}.example/v1",
            std::process::id()
        );
        let a = scheduler_for(&endpoint);
        let b = scheduler_for(&endpoint);
        assert!(
            Arc::ptr_eq(&a, &b),
            "same endpoint must resolve to the same scheduler instance"
        );
        let other = scheduler_for(&format!("{endpoint}-other"));
        assert!(
            !Arc::ptr_eq(&a, &other),
            "distinct endpoints must not share an instance"
        );
    }

    #[test]
    fn note_rate_limited_gate_bump_survives_contention() {
        // `not_until` is a `std::sync::Mutex`: a note issued while another
        // thread holds the deadline lock blocks briefly and then lands
        // its bump — it can no longer silently lose the gate the way the
        // old tokio `try_lock` bump could. Deterministic, no sleeps:
        // channels order holder → noter → release, and `lock()`
        // serialization makes the bump land in every interleaving.
        use std::sync::mpsc;
        let sched = Arc::new(ProviderScheduler::new(None));
        let (locked_tx, locked_rx) = mpsc::channel::<()>();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let holder = {
            let sched = Arc::clone(&sched);
            std::thread::spawn(move || {
                let _guard = sched.not_until.lock().unwrap_or_else(|e| e.into_inner());
                locked_tx.send(()).expect("main thread listening");
                release_rx.recv().expect("release signal");
            })
        };
        locked_rx.recv().expect("holder took the lock");
        let noter = {
            let sched = Arc::clone(&sched);
            std::thread::spawn(move || sched.note_rate_limited(5))
        };
        release_tx.send(()).expect("holder listening");
        assert_eq!(noter.join().expect("noter thread"), 5);
        holder.join().expect("holder thread");
        // Bump landed despite the contention: hint live, gate ~5s out.
        // (Lower bound 3s tolerates scheduling stalls between the note
        // landing and the read below; an un-bumped gate would read in
        // the past, so the bound still discriminates.)
        assert_eq!(sched.retry_after_secs(), 5);
        let deadline = *sched.not_until.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        assert!(
            deadline > now + Duration::from_secs(3) && deadline <= now + Duration::from_secs(5),
            "gate bump must survive contention: deadline {deadline:?} vs now {now:?}"
        );
    }

    /// W11: a hint past the hold ceiling records the full uncapped quota
    /// window while the shared gate step stays capped — the window is what
    /// permit-free parks wait out, the gate is what short holds ride.
    #[test]
    fn long_window_recorded_uncapped_while_gate_stays_capped() {
        use super::super::rate_source::{LimitSource, RateRoute};
        let sched = ProviderScheduler::new(None);
        // Direct note (google path): 3600s hint, gate capped at 60.
        assert_eq!(sched.note_rate_limited(3600), SCHEDULER_HOLD_MAX_SECS);
        assert_eq!(sched.retry_after_secs(), SCHEDULER_HOLD_MAX_SECS);
        let remaining = sched.quota_remaining();
        assert!(
            remaining > Duration::from_secs(3590) && remaining <= Duration::from_secs(3600),
            "full window recorded uncapped: {remaining:?}"
        );
        assert!(
            (3590..=3600).contains(&sched.quota_wait_secs()),
            "whole-seconds view of the same uncapped window"
        );
        // Source-aware note (openrouter path): parsed reset wins, same cap.
        let sched = ProviderScheduler::new(None);
        let route =
            sched.note_rate_limited_with_source(LimitSource::FreeTierPerMinute, Some(7200), 1);
        assert_eq!(route, RateRoute::Hold { wait_secs: 60 });
        assert!(
            sched.quota_remaining() > Duration::from_secs(7190),
            "reset window recorded uncapped"
        );
    }

    /// W11: short hints and failover 429s never open a quota window — only
    /// `Hold` routes past the ceiling do.
    #[test]
    fn short_and_failover_record_no_quota_window() {
        use super::super::rate_source::{LimitSource, RateRoute};
        let sched = ProviderScheduler::new(None);
        sched.note_rate_limited(SCHEDULER_HOLD_MAX_SECS);
        assert_eq!(
            sched.quota_remaining(),
            Duration::ZERO,
            "at-ceiling hint stays a hold"
        );
        let route =
            sched.note_rate_limited_with_source(LimitSource::UpstreamSharedPool, Some(7200), 7200);
        assert_eq!(route, RateRoute::Failover);
        assert_eq!(
            sched.quota_remaining(),
            Duration::ZERO,
            "failover must not gate the very attempt escaping it"
        );
        let route = sched.note_rate_limited_with_source(LimitSource::Unknown, Some(30), 1);
        assert_eq!(route, RateRoute::Hold { wait_secs: 30 });
        assert_eq!(sched.quota_remaining(), Duration::ZERO);
    }

    /// W11: an expired window reads as zero and clears the stored hint —
    /// the deadline is moved into the past directly (same-module test), so
    /// no real window is slept through.
    #[test]
    fn quota_window_expires_and_clears() {
        let sched = ProviderScheduler::new(None);
        sched.note_quota_window(3600);
        assert!(sched.quota_remaining() > Duration::from_secs(3590));
        {
            let mut guard = sched.quota_until.lock().unwrap_or_else(|e| e.into_inner());
            *guard = Instant::now() - Duration::from_secs(1);
        }
        assert_eq!(sched.quota_remaining(), Duration::ZERO);
        assert_eq!(sched.quota_wait_secs(), 0);
        assert_eq!(
            sched.quota_secs.load(Ordering::Relaxed),
            0,
            "stale hint cleared"
        );
        // A later note after expiry is recorded fresh, not maxed against
        // the dead deadline.
        sched.note_quota_window(120);
        assert!(sched.quota_remaining() > Duration::from_secs(110));
    }
}
