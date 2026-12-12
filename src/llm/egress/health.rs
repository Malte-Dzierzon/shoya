use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

use tokio::time::Instant;

use crate::llm::client::HOLD_MAX_SECS as SCHEDULER_HOLD_MAX_SECS;
use crate::llm::client::network_hold_backoff;
pub struct EndpointHealth {
    fail_count: AtomicU32,
    cool_until: tokio::sync::Mutex<Instant>,
    count_429: AtomicU64,
    count_5xx: AtomicU64,
    count_stall: AtomicU64,
    last_retry_after: AtomicU64,
}

impl EndpointHealth {
    pub fn new() -> Self {
        Self {
            fail_count: AtomicU32::new(0),
            cool_until: tokio::sync::Mutex::new(Instant::now()),
            count_429: AtomicU64::new(0),
            count_5xx: AtomicU64::new(0),
            count_stall: AtomicU64::new(0),
            last_retry_after: AtomicU64::new(0),
        }
    }
    pub fn is_cooling_down(&self) -> bool {
        self.cool_until
            .try_lock()
            .map(|d| *d > Instant::now())
            .unwrap_or(false)
    }
    pub fn note_success(&self) {
        self.fail_count.store(0, Ordering::Relaxed);
        self.last_retry_after.store(0, Ordering::Relaxed);
    }
    pub fn note_rate_limited(&self, retry_after: u64, cap: Duration) -> Duration {
        self.count_429.fetch_add(1, Ordering::Relaxed);
        self.last_retry_after
            .fetch_max(retry_after.min(SCHEDULER_HOLD_MAX_SECS), Ordering::Relaxed);
        let wait = self.hold_for(Some(retry_after), cap);
        self.set_cooldown(wait);
        wait
    }
    pub fn note_5xx(&self, cap: Duration) -> Duration {
        self.count_5xx.fetch_add(1, Ordering::Relaxed);
        let wait = self.hold_for(None, cap);
        self.set_cooldown(wait);
        wait
    }
    pub fn note_stall(&self, cap: Duration) -> Duration {
        self.count_stall.fetch_add(1, Ordering::Relaxed);
        let wait = self.hold_for(None, cap);
        self.set_cooldown(wait);
        wait
    }
    pub fn note_transport_error(&self, cap: Duration) -> Duration {
        let wait = self.hold_for(None, cap);
        self.set_cooldown(wait);
        wait
    }
    pub fn count_429(&self) -> u64 {
        self.count_429.load(Ordering::Relaxed)
    }
    pub fn count_5xx(&self) -> u64 {
        self.count_5xx.load(Ordering::Relaxed)
    }
    pub fn count_stall(&self) -> u64 {
        self.count_stall.load(Ordering::Relaxed)
    }
    pub fn last_retry_after(&self) -> u64 {
        self.last_retry_after.load(Ordering::Relaxed)
    }
    pub fn failures(&self) -> u32 {
        self.fail_count.load(Ordering::Relaxed)
    }
    fn hold_for(&self, hint: Option<u64>, cap: Duration) -> Duration {
        let failures = self
            .fail_count
            .fetch_add(1, Ordering::Relaxed)
            .saturating_add(1);
        let ceiling = cap.min(Duration::from_secs(SCHEDULER_HOLD_MAX_SECS));
        network_hold_backoff(failures, hint).min(ceiling)
    }
    fn set_cooldown(&self, wait: Duration) {
        if let Ok(mut guard) = self.cool_until.try_lock() {
            let next = Instant::now() + wait;
            if next > *guard {
                *guard = next;
            }
        }
    }
}
impl Default for EndpointHealth {
    fn default() -> Self {
        Self::new()
    }
}
