//! Chapter flow: volume loop, chapter runner and gate (from pipeline.rs; unchanged).

mod chapter;
mod volume;

pub(super) use chapter::gate;
#[cfg(test)]
pub(super) use chapter::{
    StallRetryNext, clean_committed_after_pool_abort, stall_retranslate_next,
};
pub(super) use volume::PREPASS_MAX_ATTEMPTS;
pub(super) use volume::{ensure_bible_before_volume, maybe_run_prepass, run_volume_chapters};

#[cfg(test)]
mod tests {
    use super::chapter::{PartialNext, partial_next_action};
    use super::volume::{ahead_presync_target, window_allows_refill};

    #[test]
    fn b7_refill_counts_buffered_chapters_against_window() {
        // Empty pipeline: refill allowed up to the window.
        assert!(window_allows_refill(0, 0, 3));
        assert!(window_allows_refill(2, 0, 3));
        // Full window: inflight alone blocks.
        assert!(!window_allows_refill(3, 0, 3));
        // The B7 bug: finished chapters moved to the reorder buffer must
        // NOT free slots — with 1 inflight + 2 buffered and window 3, no
        // refill may spawn a fourth chapter ahead of the commit.
        assert!(!window_allows_refill(1, 2, 3));
        assert!(!window_allows_refill(0, 3, 3));
        // One committed chapter frees exactly one slot again.
        assert!(window_allows_refill(1, 1, 3));
        assert!(window_allows_refill(0, 0, 1));
        assert!(!window_allows_refill(0, 1, 1));
    }

    #[test]
    fn c_ahead_presync_targets_first_pending_behind_window() {
        // Scoped run: first pending chapter of the volume is the target.
        assert_eq!(ahead_presync_target(&[(1, 3), (1, 4)], Some(1)), Some(3));
        assert_eq!(ahead_presync_target(&[(2, 9), (1, 3)], Some(1)), Some(3));
        assert_eq!(ahead_presync_target(&[(2, 9)], Some(1)), None);
        // Unscoped run: queue head regardless of volume.
        assert_eq!(ahead_presync_target(&[(2, 9), (1, 3)], None), Some(9));
        assert_eq!(ahead_presync_target(&[], Some(1)), None);
    }

    #[test]
    fn q1_pool_partial_retries_only_on_progress_and_never_when_stopped() {
        // Progress, not stopped: retry the remainder through the pool.
        assert_eq!(partial_next_action(false, 0, 1), PartialNext::RetryPool);
        assert_eq!(partial_next_action(false, 2, 5), PartialNext::RetryPool);
        // No progress, not stopped (dispatcher stall): explicit chapter
        // abort — never a silent fall-through to the serial reviewer loop.
        assert_eq!(partial_next_action(false, 0, 0), PartialNext::AbortChapter);
        assert_eq!(partial_next_action(false, 3, 3), PartialNext::AbortChapter);
        // Stopped wins over both progress and no-progress.
        assert_eq!(partial_next_action(true, 0, 2), PartialNext::Stopped);
        assert_eq!(partial_next_action(true, 2, 2), PartialNext::Stopped);
    }
}
