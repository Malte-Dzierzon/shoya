// Pure Project-view derivations (Streamlit `views/project.py` math).
// Kept free of Solid/DOM so it runs under `node --test`.
import type { ChapterCounts, ChapterView, VolumeOverview } from "./api.ts";

export const PAGE_SIZE = 50;

export type ChapterFilter = "all" | "needs_review" | "pending" | "done";

/** Precedence badge: Running > NeedsReview > Done > Idle. */
export function projectStatus(running: boolean, counts: ChapterCounts): string {
  if (running) return "running";
  if (counts.needs_review > 0) return "needs_review";
  if (counts.total > 0 && counts.done === counts.total) return "done";
  return "idle";
}

export interface VolumeStripes {
  active: number;
  done: number;
  needsReview: number;
  pending: number;
  skipped: number;
}

/**
 * Volume stat strip. Skipped = non-prose chapters (Streamlit counts
 * empty/image chapters there; the Rust status has no Skipped).
 * Pending includes Partial (Streamlit treats Partial as pending).
 */
export function volumeStripes(volume: VolumeOverview): VolumeStripes {
  return {
    active: volume.counts.active,
    done: volume.counts.done,
    needsReview: volume.counts.needs_review,
    pending: volume.counts.pending + volume.counts.partial,
    skipped: volume.chapters.filter((ch) => ch.kind !== "prose").length,
  };
}

/** Skipped chapters across all volumes (non-prose kind). */
export function totalSkipped(volumes: VolumeOverview[]): number {
  return volumes.reduce((sum, vol) => sum + vol.chapters.filter((ch) => ch.kind !== "prose").length, 0);
}

function isPendingStatus(status: string): boolean {
  return status === "pending" || status === "partial";
}

/** Streamlit filter + search (number `NNN` or title, case-insensitive). */
export function matchesChapter(chapter: ChapterView, filter: ChapterFilter, query: string): boolean {
  if (filter === "needs_review" && chapter.status !== "needs_review") return false;
  if (filter === "pending" && !isPendingStatus(chapter.status)) return false;
  if (filter === "done" && chapter.status !== "done") return false;
  const q = query.trim().toLowerCase();
  if (!q) return true;
  const num = String(chapter.number).padStart(3, "0");
  return num.includes(q) || String(chapter.number).includes(q) || chapter.title.toLowerCase().includes(q);
}

export function filterChapters(chapters: ChapterView[], filter: ChapterFilter, query: string): ChapterView[] {
  return chapters.filter((ch) => matchesChapter(ch, filter, query));
}

/** One page (1-based) of a list; page clamped into range. */
export function pageSlice<T>(items: T[], page: number, size: number = PAGE_SIZE): { pageItems: T[]; page: number; pages: number } {
  const pages = Math.max(1, Math.ceil(items.length / size));
  const clamped = Math.min(Math.max(1, page), pages);
  return { pageItems: items.slice((clamped - 1) * size, clamped * size), page: clamped, pages };
}

/** `Vol 01 — Label` (label optional). */
export function volumeLabel(volume: Pick<VolumeOverview, "number" | "label">): string {
  const num = String(volume.number).padStart(2, "0");
  return volume.label ? `Vol ${num} — ${volume.label}` : `Vol ${num}`;
}
