//! Volume-scan scope (Item 91): which chapters the volume-first scan
//! covers, and which of them still need scanning.
//!
//! The queue is seeded in `PipelineCtx` before every volume-scan
//! anchor (`run_pipeline` / `run_project_pipeline` call
//! `queue.seed(...)` before `maybe_run_prepass`), so the scan scope is
//! the queued chapters of the current volume — only their windows are
//! planned, extracted and charged. A complete-volume queue therefore
//! keeps the previous full behaviour; a single late chapter no longer
//! pays for windows from chapter 1. An empty queue (no seeded scope
//! known: direct unit-test callers of the scan hook) falls back to
//! the full volume, the pre-Item-91 behaviour.
//!
//! Coverage is derived, not booked twice: a chapter is covered when
//! every window of its current text has its salted hash in the S3
//! window done-cache persisted in VOLUME.md (the same hashes the
//! extraction path skips before any budget or call). The ahead-of-
//! window chapter presync writes into that same cache, so one source
//! of truth serves volume scan, chapter presync and resume alike.

use std::collections::HashSet;

use super::super::PipelineCtx;

/// Chapters queued for `ctx`'s volume (running + pending), ascending,
/// deduplicated. Snapshot order is queue order; the scope only needs
/// membership, so it is normalized to chapter order.
pub(super) fn queue_chapters_for_volume(ctx: &PipelineCtx) -> Vec<u32> {
    let vol = ctx.vol_number();
    let (running, pending) = ctx.queue.snapshot();
    let mut chapters: Vec<u32> = running
        .into_iter()
        .chain(pending)
        .filter(|(v, _)| *v == vol)
        .map(|(_, c)| c)
        .collect();
    chapters.sort_unstable();
    chapters.dedup();
    chapters
}

/// Scan scope over the volume's raw chapters: with a seeded queue,
/// exactly the queued chapters that have a raw text; with no queue
/// knowledge (empty), every raw chapter (full-volume fallback).
pub(super) fn scope_chapters(queue: &[u32], all_raw: &[u32]) -> Vec<u32> {
    if queue.is_empty() {
        return all_raw.to_vec();
    }
    let queued: HashSet<u32> = queue.iter().copied().collect();
    let mut scope: Vec<u32> = all_raw
        .iter()
        .copied()
        .filter(|chapter| queued.contains(chapter))
        .collect();
    scope.sort_unstable();
    scope.dedup();
    scope
}

/// Scope chapters whose every window is already in the persisted S3
/// done set (`done`), checked with the per-chapter window system the
/// chapter-presync path salts with — the same hashes that path (and
/// an earlier volume scan over a homogeneous scope) persisted. A
/// system/model/text change reopens the chapter (safe miss), never
/// a false covered.
pub(super) fn covered_chapters(
    ctx: &PipelineCtx,
    texts: &[(u32, String)],
    done: &HashSet<String>,
) -> HashSet<u32> {
    texts
        .iter()
        .filter(|(_, text)| {
            let code = ctx.source_language.resolve_for_text(text);
            let system =
                super::window_scan::window_system_prompt(&code, ctx.target_language.label());
            super::window_scan::chapter_fully_cached(text, &ctx.models.orchestrator, &system, done)
        })
        .map(|(chapter, _)| *chapter)
        .collect()
}

/// Contiguous covered prefix ("horizon"): the largest chapter `H`
/// such that every existing chapter up to `H` is covered. `None` when
/// the first existing chapter is not covered (or there are none).
/// Purely derived for logging/tests — the scan decision itself is
/// per-chapter (see `covered_chapters` above), so a gap in
/// the prefix never hides uncovered queue chapters behind it.
pub(in crate::agents::pipeline) fn horizon_prefix(
    all_sorted: &[u32],
    covered: &HashSet<u32>,
) -> Option<u32> {
    let mut horizon = None;
    for &chapter in all_sorted {
        if covered.contains(&chapter) {
            horizon = Some(chapter);
        } else {
            break;
        }
    }
    horizon
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scope_is_queue_intersected_with_raw_chapters() {
        assert_eq!(scope_chapters(&[50], &[1, 40, 50, 51]), vec![50]);
        assert_eq!(scope_chapters(&[3, 1], &[1, 2, 3]), vec![1, 3]);
        assert_eq!(scope_chapters(&[9], &[1, 2, 3]), Vec::<u32>::new());
        assert_eq!(scope_chapters(&[1, 1, 2], &[1, 2]), vec![1, 2]);
    }

    #[test]
    fn scope_without_queue_falls_back_to_full_volume() {
        assert_eq!(scope_chapters(&[], &[1, 40, 50]), vec![1, 40, 50]);
        assert_eq!(scope_chapters(&[], &[]), Vec::<u32>::new());
    }

    #[test]
    fn horizon_is_the_contiguous_covered_prefix() {
        let all: Vec<u32> = (1..=25).collect();
        let covered: HashSet<u32> = (1..=20).collect();
        assert_eq!(horizon_prefix(&all, &covered), Some(20));
        // A gap stops the prefix even when later chapters are covered.
        let mut gapped = covered.clone();
        gapped.remove(&9);
        assert_eq!(horizon_prefix(&all, &gapped), Some(8));
        assert_eq!(horizon_prefix(&all, &HashSet::new()), None);
        // Non-contiguous raw numbering: only existing chapters count.
        assert_eq!(
            horizon_prefix(&[40, 50], &[40, 50].into_iter().collect()),
            Some(50)
        );
    }
}
