// Pure QA derivations — port of `web_ui/views/qa.py` helpers
// (`_display_lines`, `_clean_point`, `highlight_line_html` segmentation).
// No Solid/DOM here; rendering stays in the view.
import type { QaChapterView } from "./api.ts";

export const REVIEW_BANNER_RE = /^\s*>\s*⚠\uFE0F?\s*\*\*\[[^\]]+\]\*\*/;
const MARKER_RE = /<!--\s*honya:(?:chunk|chunks-total|review-needed)\b.*?-->/g;
const QUOTE_RE = /^\s*>/;

const THAI_SENTENCE_RE = /แปลอัตโนมัติ[^\n/]*(\([^)]*\)[^\n/]*)?/g;
const THAI_REASON_RE = /เหตุผลจากผู้ตรวจ\s*:?/g;
const REVIEW_TAG_RE = /\[?(REVIEW NEEDED|ÜBERPRÜFUNG ERFORDERLICH)\]?/g;
const BANNER_CHUNK_PREFIX_RE = /^\s*chunk\s+\d+\s*[—–\-–]\s*/i;
const BANNER_DETAIL_RES = [
  /automatische Übersetzung nach \d+ Versuchen nicht freigegeben\s*(\(manuell prüfen\))?/gi,
  /automatic translation not approved after \d+ attempts\s*(\(needs manual review\))?/gi,
];
const CHUNK_NO_RE = /chunk\s+(\d+)/i;

/**
 * Lines for the reading view (`_display_lines` mirror): marker comments
 * are stripped (marker-only lines dropped) and review-banner blocks are
 * removed entirely, unless markers are shown.
 */
export function displayLines(text: string, showMarkers: boolean): string[] {
  const lines = text.split(/\r?\n/);
  const all = lines.length === 0 ? [""] : lines;
  if (showMarkers) return all;
  const out: string[] = [];
  let i = 0;
  while (i < all.length) {
    if (REVIEW_BANNER_RE.test(all[i])) {
      while (out.length > 0 && !out[out.length - 1].trim()) out.pop();
      i += 1;
      while (i < all.length && (QUOTE_RE.test(all[i]) || !all[i].trim())) i += 1;
      continue;
    }
    let line = all[i];
    if (MARKER_RE.test(line)) {
      MARKER_RE.lastIndex = 0;
      const stripped = line.replace(MARKER_RE, "").trim();
      MARKER_RE.lastIndex = 0;
      if (!stripped) {
        i += 1;
        continue;
      }
      line = line.replace(MARKER_RE, "");
      MARKER_RE.lastIndex = 0;
    }
    out.push(line);
    i += 1;
  }
  return out.length > 0 ? out : [""];
}

/** Readable banner text (`_clean_banner_text` mirror). */
export function cleanBannerText(line: string): string {
  const s = line
    .replace(/^\s*>+\s*/, "")
    .replaceAll("⚠", "")
    .replaceAll("\uFE0F", "")
    .replaceAll("**", "")
    .trim();
  return s.replace(/\s+/g, " ");
}

/** Review-banner blocks: banner line + following `>`/blank lines. */
export function reviewBannerBlocks(text: string): string[][] {
  const blocks: string[][] = [];
  const lines = (text || "").split(/\r?\n/);
  let i = 0;
  while (i < lines.length) {
    if (REVIEW_BANNER_RE.test(lines[i])) {
      const blk = [lines[i]];
      i += 1;
      while (i < lines.length && (QUOTE_RE.test(lines[i]) || !lines[i].trim())) {
        blk.push(lines[i]);
        i += 1;
      }
      blocks.push(blk);
    } else {
      i += 1;
    }
  }
  return blocks;
}

/** One banner/sidecar line -> display bullet (`_clean_point` mirror). */
export function cleanPoint(line: string): string {
  let s = line.replace(/^\s*>+\s*/, "").replaceAll("⚠", "").replaceAll("\uFE0F", "").replaceAll("**", "");
  s = s.replace(THAI_SENTENCE_RE, "").replace(THAI_REASON_RE, "");
  s = s.replace(REVIEW_TAG_RE, "").replace(BANNER_CHUNK_PREFIX_RE, "");
  for (const rx of BANNER_DETAIL_RES) s = s.replace(rx, "");
  s = s.replace(/\s+/g, " ").replace(/^[\s/—–-]+|[\s/—–-]+$/g, "").trim();
  return s === "" || s === "⚠" || s === "⚠️" ? "" : s;
}

/** `Chunk N` label for a banner block (`_banner_chunk_label` mirror). */
export function bannerChunkLabel(title: string, fallbackIndex: number): string {
  const m = CHUNK_NO_RE.exec(title || "");
  return m ? `Chunk ${m[1]}` : `Chunk ${fallbackIndex + 1}`;
}

function flattenStrings(value: unknown, out: string[]): void {
  if (typeof value === "string") out.push(value);
  else if (Array.isArray(value)) for (const item of value) flattenStrings(item, out);
  else if (value && typeof value === "object") {
    for (const item of Object.values(value)) flattenStrings(item, out);
  }
}

/**
 * Diagnosis bullets for the case card: banner blocks (cleaned) merged
 * with the sidecar reasons JSON, deduplicated, order preserved.
 */
export function diagnosisBullets(translated: string | null, reasons: unknown): string[] {
  const bullets: string[] = [];
  const seen = new Set<string>();
  const push = (raw: string) => {
    const cleaned = cleanPoint(raw);
    if (cleaned && !seen.has(cleaned)) {
      seen.add(cleaned);
      bullets.push(cleaned);
    }
  };
  for (const block of reviewBannerBlocks(translated ?? "")) {
    for (const line of block) push(line);
  }
  const sidecar: string[] = [];
  flattenStrings(reasons, sidecar);
  for (const line of sidecar) push(line);
  return bullets;
}

// ------------------------------------------------------------ highlighting ---

export interface Segment {
  text: string;
  /** Tooltip for lexicon hits; undefined for plain text. */
  tip?: string;
}

const LATIN_RE = /[A-Za-zÀ-ÖØ-öø-ÿ]/;

function escapeRegExp(value: string): string {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

/** Regex source for one term: Latin terms match stems + genitive `'s`. */
export function stemAlternative(term: string): string {
  return LATIN_RE.test(term) ? `(?<!\\w)${escapeRegExp(term)}\\w*(?:'s)?` : escapeRegExp(term);
}

function compileTerms(terms: [string, string][]): { re: RegExp; tips: [string, string][] } | undefined {
  const usable = terms.filter(([t]) => t);
  if (usable.length === 0) return undefined;
  const tips: [string, string][] = usable.map(([t, tip]) => [t.toLowerCase(), tip]);
  // Longest term first, so the first prefix hit wins (stem match).
  tips.sort((a, b) => b[0].length - a[0].length);
  const alt = usable.map(([t]) => `(?:${stemAlternative(t)})`).join("|");
  try {
    return { re: new RegExp(alt, "gi"), tips };
  } catch {
    return undefined;
  }
}

function segmentWith(line: string, compiled: { re: RegExp; tips: [string, string][] }): Segment[] {
  const out: Segment[] = [];
  let pos = 0;
  compiled.re.lastIndex = 0;
  let m: RegExpExecArray | null;
  while ((m = compiled.re.exec(line)) !== null) {
    if (!m[0]) {
      compiled.re.lastIndex += 1;
      continue;
    }
    if (m.index > pos) out.push({ text: line.slice(pos, m.index) });
    const word = m[0];
    const low = word.toLowerCase();
    const hit = compiled.tips.find(([term]) => low.startsWith(term));
    out.push({ text: word, tip: hit?.[1] });
    pos = m.index + m[0].length;
  }
  if (pos < line.length) out.push({ text: line.slice(pos) });
  return out.length > 0 ? out : [{ text: line }];
}

/**
 * Split a line into plain/highlighted segments (`highlight_line_html`
 * segmentation mirror). Fallback terms only highlight gaps left plain
 * by the primary pass.
 */
export function segmentLine(
  line: string,
  terms: [string, string][],
  fallbackTerms: [string, string][] = [],
): Segment[] {
  if (!line) return [{ text: "" }];
  const primary = compileTerms(terms);
  const fallback = fallbackTerms.length > 0 ? compileTerms(fallbackTerms) : undefined;
  if (!primary) return fallback ? segmentWith(line, fallback) : [{ text: line }];
  const segments = segmentWith(line, primary);
  if (!fallback) return segments;
  const out: Segment[] = [];
  for (const seg of segments) {
    if (seg.tip !== undefined) out.push(seg);
    else out.push(...segmentWith(seg.text, fallback));
  }
  return out;
}

// ------------------------------------------------------------------ list ---

/** Badge precedence for QA rows: flags -> needs_review, else raw status. */
export function qaStatus(chapter: QaChapterView): string {
  return chapter.has_flags ? "needs_review" : chapter.status;
}

/** NeedsReview-only filter (default view) or all chapters. */
export function filterQaChapters(chapters: QaChapterView[], needsReviewOnly: boolean): QaChapterView[] {
  return needsReviewOnly ? chapters.filter((ch) => ch.has_flags) : chapters;
}

/** Picker label: `Vol NN · ch NNN — Title…` (title truncated); the
 *  project id stays only as the no-title fallback — the picker is
 *  scoped to the context project (shown in the context bar), so a
 *  leading slug used to push the title past the select's truncation. */
export function chapterLabel(chapter: QaChapterView): string {
  const vol = String(chapter.volume).padStart(2, "0");
  const num = String(chapter.chapter).padStart(3, "0");
  const title = chapter.title || "";
  const shown = title.length > 40 ? `${title.slice(0, 40)}…` : title;
  return shown
    ? `Vol ${vol} · ch ${num} — ${shown}`
    : `${chapter.project_id} · Vol ${vol} · ch ${num}`;
}
