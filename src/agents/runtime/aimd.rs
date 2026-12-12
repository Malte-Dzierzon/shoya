//! AIMD concurrency limiter for the parallel chunk pool: halve admission
//! immediately on provider pressure (HTTP 429 / stream stall), regrow +1
//! every 4th clean chunk. Atomics only — shared via `Arc`, no lock needed.

use std::sync::atomic::{AtomicUsize, Ordering};

/// Additive-increase / multiplicative-decrease slot limiter. `max` is the
/// configured worker ceiling; `slots` starts at `max`.
pub struct AimdLimiter {
    pub slots: AtomicUsize,
    pub max: usize,
    pub clean_streak: AtomicUsize,
}

impl AimdLimiter {
    pub fn new(max_workers: usize) -> Self {
        let max = max_workers.max(1);
        Self {
            slots: AtomicUsize::new(max),
            max,
            clean_streak: AtomicUsize::new(0),
        }
    }

    pub fn slots(&self) -> usize {
        self.slots.load(Ordering::Relaxed)
    }

    /// One chunk completed without provider pressure. Every 4th consecutive
    /// clean chunk earns a slot back (up to `max`). Returns `(old, new)`
    /// when slots grew. CAS loop: concurrent growers never lose an update.
    pub fn on_clean_chunk(&self) -> Option<(usize, usize)> {
        let streak = self.clean_streak.fetch_add(1, Ordering::Relaxed) + 1;
        if !streak.is_multiple_of(4) {
            return None;
        }
        loop {
            let old = self.slots.load(Ordering::Relaxed);
            if old >= self.max {
                return None;
            }
            let new = old + 1;
            match self.slots.compare_exchange_weak(
                old,
                new,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => return Some((old, new)),
                Err(actual) => {
                    if actual >= self.max {
                        return None;
                    }
                    continue;
                }
            }
        }
    }

    /// Provider pressure: halve slots immediately (min 1) and reset the
    /// clean streak so regrowth waits for 4 fresh clean completions.
    /// Returns `(old, new)` when slots changed. CAS loop: concurrent
    /// pressures serialize instead of all storing from the same `old`.
    pub fn on_pressure(&self) -> Option<(usize, usize)> {
        self.clean_streak.store(0, Ordering::Relaxed);
        loop {
            let old = self.slots.load(Ordering::Relaxed);
            if old <= 1 {
                return None;
            }
            let new = (old / 2).max(1);
            match self.slots.compare_exchange_weak(
                old,
                new,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => return Some((old, new)),
                Err(actual) => {
                    if actual <= 1 {
                        return None;
                    }
                    continue;
                }
            }
        }
    }

    /// Source-aware pressure: free-tier (and unclassified) 429s halve the
    /// slots exactly like [`Self::on_pressure`], which stays as the legacy
    /// wrapper; an upstream-shared-pool 429 is not our lane's congestion —
    /// traffic fails over instead — so slots and the clean streak are left
    /// untouched (`None`). Atomics only: no permit crosses an await (there
    /// is no await here at all).
    pub fn on_pressure_with_source(
        &self,
        source: crate::llm::client::LimitSource,
    ) -> Option<(usize, usize)> {
        if matches!(
            source,
            crate::llm::client::LimitSource::UpstreamSharedPool
        ) {
            return None;
        }
        self.on_pressure()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_at_max() {
        let l = AimdLimiter::new(6);
        assert_eq!(l.slots(), 6);
        assert!(l.max >= 1);
    }

    #[test]
    fn halves_on_pressure_with_floor_one() {
        let l = AimdLimiter::new(8);
        assert_eq!(l.on_pressure(), Some((8, 4)));
        assert_eq!(l.on_pressure(), Some((4, 2)));
        assert_eq!(l.on_pressure(), Some((2, 1)));
        assert_eq!(l.on_pressure(), None);
        assert_eq!(l.slots(), 1);
    }

    #[test]
    fn upstream_pressure_keeps_slots_for_failover() {
        use crate::llm::client::LimitSource;
        let l = AimdLimiter::new(8);
        assert_eq!(
            l.on_pressure_with_source(LimitSource::UpstreamSharedPool),
            None
        );
        assert_eq!(l.slots(), 8, "failover pressure must not shrink the lane");
        // Free-tier (and unknown) halve exactly like the legacy call.
        assert_eq!(
            l.on_pressure_with_source(LimitSource::FreeTierPerMinute),
            Some((8, 4))
        );
        assert_eq!(l.on_pressure_with_source(LimitSource::Unknown), Some((4, 2)));
    }

    #[test]
    fn regrows_one_slot_every_fourth_clean_chunk() {
        let l = AimdLimiter::new(4);
        assert_eq!(l.on_pressure(), Some((4, 2)));
        assert_eq!(l.on_clean_chunk(), None);
        assert_eq!(l.on_clean_chunk(), None);
        assert_eq!(l.on_clean_chunk(), None);
        assert_eq!(l.on_clean_chunk(), Some((2, 3)));
        assert_eq!(l.slots(), 3);
    }

    #[test]
    fn pressure_resets_the_clean_streak() {
        let l = AimdLimiter::new(4);
        assert_eq!(l.on_pressure(), Some((4, 2)));
        l.on_clean_chunk();
        l.on_clean_chunk();
        l.on_clean_chunk();
        // Streak was 3; pressure resets it, so the next 3 cleans earn nothing.
        assert_eq!(l.on_pressure(), Some((2, 1)));
        assert_eq!(l.on_clean_chunk(), None);
        assert_eq!(l.on_clean_chunk(), None);
        assert_eq!(l.on_clean_chunk(), None);
        assert_eq!(l.slots(), 1);
    }

    #[test]
    fn never_exceeds_max() {
        let l = AimdLimiter::new(2);
        for _ in 0..12 {
            l.on_clean_chunk();
        }
        assert_eq!(l.slots(), 2);
    }

    #[test]
    fn no_lost_update_under_contention() {
        use std::sync::{Arc, Barrier};
        // 8 threads race a single pressure each from 8: load/store would
        // all read 8 and all store 4 (lost update). CAS serializes to 1.
        let limiter = Arc::new(AimdLimiter::new(8));
        let barrier = Arc::new(Barrier::new(8));
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let limiter = limiter.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    let _ = limiter.on_pressure();
                })
            })
            .collect();
        for handle in handles {
            let _ = handle.join();
        }
        // Drain any remainder sequentially; CAS must have made progress.
        while limiter.on_pressure().is_some() {}
        assert_eq!(limiter.slots(), 1, "contention must not lose halvings");
    }

    #[test]
    fn concurrent_growth_never_exceeds_max() {
        use std::sync::{Arc, Barrier};
        let limiter = Arc::new(AimdLimiter::new(4));
        assert_eq!(limiter.on_pressure(), Some((4, 2)));
        let barrier = Arc::new(Barrier::new(8));
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let limiter = limiter.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    for _ in 0..8 {
                        let _ = limiter.on_clean_chunk();
                    }
                })
            })
            .collect();
        for handle in handles {
            let _ = handle.join();
        }
        assert!(
            limiter.slots() <= 4,
            "growth must stay capped: {}",
            limiter.slots()
        );
    }

    #[test]
    fn soak_with_mocked_429s_shrink_then_recover() {
        // Mocked 429 sequence: 3 pressures shrink 8->4->2->1, then clean
        // streaks regrow +1 per 4 cleans back toward max.
        let limiter = AimdLimiter::new(8);
        assert_eq!(limiter.on_pressure(), Some((8, 4)));
        assert_eq!(limiter.on_pressure(), Some((4, 2)));
        assert_eq!(limiter.on_pressure(), Some((2, 1)));
        assert_eq!(limiter.on_pressure(), None);
        assert_eq!(limiter.slots(), 1);
        for _ in 0..4 {
            let _ = limiter.on_clean_chunk();
        }
        assert_eq!(limiter.slots(), 2);
        for _ in 0..8 {
            let _ = limiter.on_clean_chunk();
        }
        assert_eq!(limiter.slots(), 4);
    }
}
