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
    /// when slots grew.
    pub fn on_clean_chunk(&self) -> Option<(usize, usize)> {
        let streak = self.clean_streak.fetch_add(1, Ordering::Relaxed) + 1;
        if !streak.is_multiple_of(4) {
            return None;
        }
        let old = self.slots.load(Ordering::Relaxed);
        if old >= self.max {
            return None;
        }
        let new = old + 1;
        self.slots.store(new, Ordering::Relaxed);
        Some((old, new))
    }

    /// Provider pressure: halve slots immediately (min 1) and reset the
    /// clean streak so regrowth waits for 4 fresh clean completions.
    /// Returns `(old, new)` when slots changed.
    pub fn on_pressure(&self) -> Option<(usize, usize)> {
        self.clean_streak.store(0, Ordering::Relaxed);
        let old = self.slots.load(Ordering::Relaxed);
        if old <= 1 {
            return None;
        }
        let new = (old / 2).max(1);
        self.slots.store(new, Ordering::Relaxed);
        Some((old, new))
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
}
