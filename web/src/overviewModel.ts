// Pure Overview derivations (Streamlit `views/overview.py` card math).
// Kept free of Solid/DOM so it runs under `node --test`.
import type { ChapterCounts, ProgressView, ProjectSummary } from "./api.ts";

/** Whole-percent progress, 0 when there are no chapters yet. */
export function progressPercent(progress: ProgressView): number {
  return progress.total > 0 ? Math.round((progress.done / progress.total) * 100) : 0;
}

/** Fraction for the progress bar (clamped by the bar itself). */
export function progressFraction(progress: ProgressView): number {
  return progress.total > 0 ? progress.done / progress.total : 0;
}

/** `source → target` direction label from the summary DTO. */
export function directionLabel(project: Pick<ProjectSummary, "source_language" | "target_language">): string {
  return `${project.source_language} → ${project.target_language}`;
}

/** Pending bucket: every non-complete chapter that is not NeedsReview. */
export function pendingCount(counts: ChapterCounts): number {
  return counts.pending + counts.active + counts.partial;
}

/** Streamlit progress caption (`x/y chapters · pct%` / `No chapters yet`). */
export function progressCaption(progress: ProgressView): string {
  return progress.total > 0
    ? `${progress.done}/${progress.total} chapters · ${progressPercent(progress)}%`
    : "No chapters yet";
}
