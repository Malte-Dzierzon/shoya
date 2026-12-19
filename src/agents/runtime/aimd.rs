//! AIMD concurrency limiter for the parallel chunk pool: halve admission
//! immediately on provider pressure (HTTP 429 / stream stall), regrow +1
//! every 4th clean chunk, or once per [`REGROWTH_WINDOW_MS`] after at
//! least 2 clean chunks since the last pressure event (whichever path
//! earns a slot first). Atomics only — shared via `Arc`, no lock needed
//! for the slot policy; the semaphore reconciliation below takes a short
//! synchronous mutex (never held across an await) so concurrent
//! shrink/grow reconciliations cannot double-forget or double-add.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

/// Wall-clock window after a pressure event before the time-based
/// regrowth path may earn a slot back (with >= 2 clean chunks). At
/// ~25 s per serial call the streak-only policy needed ~100 s per
/// regained slot at `slots == 1`; this path regrows after ~2 clean
/// completions once the window has elapsed since the pressure anchor.
pub const REGROWTH_WINDOW_MS: u64 = 45_000;

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// Additive-increase / multiplicative-decrease slot limiter. `max` is the
/// configured worker ceiling; `slots` starts at `max`.
pub struct AimdLimiter {
    pub slots: AtomicUsize,
    pub max: usize,
    pub clean_streak: AtomicUsize,
    /// Wall-clock ms of the last pressure event; re-anchored at every
    /// growth so the time-based path paces one slot per window.
    /// 0 = no pressure seen yet.
    last_pressure_at_ms: AtomicU64,
    /// Total permits currently handed out to the admission semaphore
    /// (`available + held`); starts at `max` because the semaphore is
    /// constructed with `max` permits alongside this limiter. Invariant:
    /// `permits_total <= max` at all times — growth only ever adds up to
    /// the current `slots` target, never an unconditional +1.
    permits_total: AtomicUsize,
    /// Serializes semaphore reconciliation (short, synchronous).
    sync_lock: std::sync::Mutex<()>,
}

impl AimdLimiter {
    pub fn new(max_workers: usize) -> Self {
        let max = max_workers.max(1);
        Self {
            slots: AtomicUsize::new(max),
            max,
            clean_streak: AtomicUsize::new(0),
            last_pressure_at_ms: AtomicU64::new(0),
            permits_total: AtomicUsize::new(max),
            sync_lock: std::sync::Mutex::new(()),
        }
    }

    pub fn slots(&self) -> usize {
        self.slots.load(Ordering::Relaxed)
    }

    /// Total permits in the admission semaphore (`available + held`).
    /// Always `<= max`; while permits are held by running workers it may
    /// lag above `slots()` until a later reconciliation forgets the
    /// surplus — it never exceeds the worker ceiling.
    pub fn permits_total(&self) -> usize {
        self.permits_total.load(Ordering::Relaxed)
    }

    /// Reconcile the admission semaphore with the current slot target.
    ///
    /// - Shrink (`total > slots`): forget free permits down toward
    ///   `slots`. Permits held by running workers cannot be revoked, so
    ///   the surplus stays as `permits_total - slots` and the next
    ///   reconciliation (every chunk completion calls one) removes it as
    ///   permits free up.
    /// - Grow (`total < slots`): add exactly `slots - total` permits —
    ///   never an unconditional +1 — so a shrink that could not forget
    ///   held permits can never push the total over `max`.
    ///
    /// Invariant after every call: `permits_total <= max`, hence
    /// `available_permits <= max`, and when the pool is idle
    /// `available_permits == slots()`.
    pub fn sync_semaphore(&self, sem: &std::sync::Arc<tokio::sync::Semaphore>) {
        let _guard = self
            .sync_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let target = self.slots().min(self.max).max(1);
        let mut total = self.permits_total.load(Ordering::Relaxed);
        while total > target {
            match sem.clone().try_acquire_owned() {
                Ok(permit) => {
                    permit.forget();
                    total -= 1;
                }
                Err(_) => break,
            }
        }
        if total < target {
            sem.add_permits(target - total);
            total = target;
        }
        self.permits_total.store(total, Ordering::Relaxed);
    }

    /// [`Self::on_pressure`] plus semaphore reconciliation.
    pub fn on_pressure_sync(
        &self,
        sem: &std::sync::Arc<tokio::sync::Semaphore>,
    ) -> Option<(usize, usize)> {
        let changed = self.on_pressure();
        self.sync_semaphore(sem);
        changed
    }

    /// [`Self::on_clean_chunk`] plus semaphore reconciliation (also when
    /// the streak earned no slot, so a pending shrink keeps retrying as
    /// permits free up).
    pub fn on_clean_chunk_sync(
        &self,
        sem: &std::sync::Arc<tokio::sync::Semaphore>,
    ) -> Option<(usize, usize)> {
        let changed = self.on_clean_chunk();
        self.sync_semaphore(sem);
        changed
    }

    /// One chunk completed without provider pressure. Growth paths:
    /// every 4th consecutive clean chunk earns a slot back (up to `max`),
    /// and a clean chunk with `streak >= 2` earns one once
    /// [`REGROWTH_WINDOW_MS`] has elapsed since the pressure anchor
    /// (the anchor is reset at that growth). Returns `(old, new)` when
    /// slots grew. CAS loop: concurrent growers never lose an update.
    pub fn on_clean_chunk(&self) -> Option<(usize, usize)> {
        self.on_clean_chunk_at(now_ms())
    }

    /// [`Self::on_clean_chunk`] with an explicit clock (deterministic tests).
    fn on_clean_chunk_at(&self, now: u64) -> Option<(usize, usize)> {
        let streak = self.clean_streak.fetch_add(1, Ordering::Relaxed) + 1;
        let last_pressure = self.last_pressure_at_ms.load(Ordering::Relaxed);
        let time_based = last_pressure != 0
            && streak >= 2
            && now.saturating_sub(last_pressure) >= REGROWTH_WINDOW_MS;
        if !time_based && !streak.is_multiple_of(4) {
            return None;
        }
        let grown = self.try_grow_one()?;
        self.last_pressure_at_ms.store(now, Ordering::Relaxed);
        if time_based {
            // Fresh proof for the next slot: count cleans from here.
            self.clean_streak.store(0, Ordering::Relaxed);
        }
        Some(grown)
    }

    /// CAS-increment slots by one (never above `max`).
    fn try_grow_one(&self) -> Option<(usize, usize)> {
        loop {
            let old = self.slots.load(Ordering::Relaxed);
            if old >= self.max {
                return None;
            }
            let new = old + 1;
            match self
                .slots
                .compare_exchange_weak(old, new, Ordering::Relaxed, Ordering::Relaxed)
            {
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
        self.on_pressure_at(now_ms())
    }

    /// [`Self::on_pressure`] with an explicit clock (deterministic tests).
    fn on_pressure_at(&self, now: u64) -> Option<(usize, usize)> {
        self.clean_streak.store(0, Ordering::Relaxed);
        self.last_pressure_at_ms.store(now, Ordering::Relaxed);
        loop {
            let old = self.slots.load(Ordering::Relaxed);
            if old <= 1 {
                return None;
            }
            let new = (old / 2).max(1);
            match self
                .slots
                .compare_exchange_weak(old, new, Ordering::Relaxed, Ordering::Relaxed)
            {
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
    fn regrows_one_slot_every_fourth_clean_chunk() {
        let l = AimdLimiter::new(4);
        assert_eq!(l.on_pressure_at(100_000), Some((4, 2)));
        // All cleans inside the regrowth window: only the streak path fires.
        assert_eq!(l.on_clean_chunk_at(101_000), None);
        assert_eq!(l.on_clean_chunk_at(102_000), None);
        assert_eq!(l.on_clean_chunk_at(103_000), None);
        assert_eq!(l.on_clean_chunk_at(104_000), Some((2, 3)));
        assert_eq!(l.slots(), 3);
    }

    #[test]
    fn pressure_resets_the_clean_streak() {
        let l = AimdLimiter::new(4);
        assert_eq!(l.on_pressure_at(100_000), Some((4, 2)));
        l.on_clean_chunk_at(101_000);
        l.on_clean_chunk_at(102_000);
        l.on_clean_chunk_at(103_000);
        // Streak was 3; pressure resets it (and re-anchors the window), so
        // the next 3 cleans inside the new window earn nothing.
        assert_eq!(l.on_pressure_at(200_000), Some((2, 1)));
        assert_eq!(l.on_clean_chunk_at(201_000), None);
        assert_eq!(l.on_clean_chunk_at(202_000), None);
        assert_eq!(l.on_clean_chunk_at(203_000), None);
        assert_eq!(l.slots(), 1);
    }

    #[test]
    fn regrows_after_window_with_two_clean_chunks() {
        let l = AimdLimiter::new(2);
        assert_eq!(l.on_pressure_at(100_000), Some((2, 1)));
        // One clean chunk is not proof enough, however much time passed.
        assert_eq!(l.on_clean_chunk_at(100_000 + 10 * REGROWTH_WINDOW_MS), None);
        // Second clean with the window elapsed since pressure: +1 slot,
        // instead of waiting for a 4-chunk streak.
        assert_eq!(
            l.on_clean_chunk_at(100_000 + 10 * REGROWTH_WINDOW_MS + 1_000),
            Some((1, 2))
        );
        assert_eq!(l.slots(), 2);
    }

    #[test]
    fn time_based_regrowth_paces_one_slot_per_window() {
        let l = AimdLimiter::new(4);
        assert_eq!(l.on_pressure_at(100_000), Some((4, 2)));
        let t = 100_000 + REGROWTH_WINDOW_MS;
        assert_eq!(l.on_clean_chunk_at(t), None);
        assert_eq!(l.on_clean_chunk_at(t), Some((2, 3)));
        // The growth re-anchored the window and reset the streak: cleans
        // right after earn nothing until the next window (with >= 2 cleans)
        // or 4 fresh cleans.
        assert_eq!(l.on_clean_chunk_at(t + 1_000), None);
        assert_eq!(l.on_clean_chunk_at(t + 2_000), None);
        assert_eq!(l.on_clean_chunk_at(t + REGROWTH_WINDOW_MS), Some((3, 4)));
        assert_eq!(l.slots(), 4);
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

    #[test]
    fn pressure_with_all_permits_held_keeps_total_at_or_below_max() {
        // Druck-Zyklus pre-fix-Bug: Shrink per forget() scheitert bei
        // belegten Permits (Semaphore bleibt gross), jedes Grow addiert
        // +1 unbedingt -> total waechst ueber workers-max. Die Invariante
        // permits_total <= max (und available <= max) muss in jedem
        // Zustand gelten, auch wenn Shrink zunaechst nichts entfernen kann.
        let limiter = AimdLimiter::new(8);
        let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(8));
        // Alle Permits belegt: forget() kann nichts einsammeln.
        let held: Vec<_> = (0..8)
            .map(|_| sem.clone().try_acquire_owned().expect("permit"))
            .collect();
        assert_eq!(limiter.on_pressure_sync(&sem), Some((8, 4)));
        assert_eq!(limiter.slots(), 4);
        assert!(
            limiter.permits_total() <= 8,
            "total darf max nie ueberschreiten: {}",
            limiter.permits_total()
        );
        assert!(sem.available_permits() <= 8);
        // Grow-Versuch bei noch belegter Semaphore darf NICHT addieren.
        for _ in 0..4 {
            let _ = limiter.on_clean_chunk_sync(&sem);
        }
        assert_eq!(limiter.slots(), 5);
        assert!(
            limiter.permits_total() <= 8,
            "Grow nach gescheitertem Shrink darf total nicht ueber max treiben: {}",
            limiter.permits_total()
        );
        // Freigabe + Reconciliation zieht den Ueberschuss auf slots zurueck.
        drop(held);
        limiter.sync_semaphore(&sem);
        assert_eq!(limiter.permits_total(), 5);
        assert_eq!(sem.available_permits(), limiter.slots());
        // Weitere Zyklen bis max: available == slots, nie > max.
        for _ in 0..16 {
            let _ = limiter.on_clean_chunk_sync(&sem);
            assert!(limiter.permits_total() <= 8);
            assert!(sem.available_permits() <= 8);
        }
        assert_eq!(limiter.slots(), 8);
        assert_eq!(sem.available_permits(), 8);
    }

    #[test]
    fn repeated_pressure_cycles_converge_to_slots_when_idle() {
        let limiter = AimdLimiter::new(8);
        let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(8));
        for _ in 0..3 {
            // Halbe Belegung: Shrink kann nur freie Permits einsammeln.
            let held: Vec<_> = (0..limiter.slots())
                .map(|_| sem.clone().try_acquire_owned().expect("permit"))
                .collect();
            let _ = limiter.on_pressure_sync(&sem);
            assert!(limiter.permits_total() <= limiter.max);
            drop(held);
            limiter.sync_semaphore(&sem);
            assert_eq!(
                sem.available_permits(),
                limiter.slots(),
                "idle muss available == slots gelten"
            );
            assert!(sem.available_permits() <= limiter.max);
        }
    }
}
