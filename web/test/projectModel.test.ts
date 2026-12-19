import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  PAGE_SIZE,
  filterChapters,
  matchesChapter,
  pageSlice,
  projectStatus,
  totalSkipped,
  volumeLabel,
  volumeStripes,
} from "../src/projectModel.ts";
import type { ChapterCounts, ChapterView, VolumeOverview } from "../src/api.ts";

function counts(overrides: Partial<ChapterCounts> = {}): ChapterCounts {
  return { total: 10, done: 3, needs_review: 1, failed: 0, pending: 4, active: 1, partial: 1, ...overrides };
}

function chapter(overrides: Partial<ChapterView> = {}): ChapterView {
  return {
    number: 7,
    title: "The Long Road",
    kind: "prose",
    status: "pending",
    source_segments: 12,
    total_chunks: 2,
    committed_chunks: 0,
    skipped_chunks: 0,
    has_translated: false,
    ...overrides,
  };
}

describe("projectStatus precedence", () => {
  it("running beats everything", () => {
    assert.equal(projectStatus(true, counts({ needs_review: 5, done: 10 })), "running");
  });

  it("needs_review beats done", () => {
    assert.equal(projectStatus(false, counts({ total: 4, done: 4 })), "needs_review");
  });

  it("done only when all chapters done and none need review", () => {
    assert.equal(projectStatus(false, counts({ total: 4, done: 4, needs_review: 0 })), "done");
    assert.equal(projectStatus(false, counts({ total: 0, done: 0, needs_review: 0 })), "idle");
  });
});

describe("volumeStripes", () => {
  it("pending includes partial; skipped counts non-prose", () => {
    const vol: VolumeOverview = {
      number: 1,
      dir: "vol1",
      counts: counts(),
      chapters: [chapter(), chapter({ number: 8, kind: "image" }), chapter({ number: 9, kind: "empty" })],
    };
    assert.deepEqual(volumeStripes(vol), { active: 1, done: 3, needsReview: 1, pending: 5, skipped: 2 });
    assert.equal(totalSkipped([vol]), 2);
  });
});

describe("matchesChapter", () => {
  it("pending filter includes partial", () => {
    assert.equal(matchesChapter(chapter({ status: "partial" }), "pending", ""), true);
    assert.equal(matchesChapter(chapter({ status: "done" }), "pending", ""), false);
  });

  it("searches padded number and title case-insensitively", () => {
    assert.equal(matchesChapter(chapter({ number: 7 }), "all", "007"), true);
    assert.equal(matchesChapter(chapter({ number: 123 }), "all", "12"), true);
    assert.equal(matchesChapter(chapter(), "all", "long road"), true);
    assert.equal(matchesChapter(chapter(), "all", "missing"), false);
  });

  it("combines filter and search", () => {
    const list = [chapter({ status: "done", title: "Alpha" }), chapter({ status: "pending", title: "Alpha" })];
    assert.equal(filterChapters(list, "done", "alpha").length, 1);
  });
});

describe("pageSlice", () => {
  it("uses 50 per page and clamps", () => {
    const items = Array.from({ length: 120 }, (_, i) => i);
    assert.equal(PAGE_SIZE, 50);
    assert.equal(pageSlice(items, 1).pageItems.length, 50);
    assert.equal(pageSlice(items, 3).pageItems.length, 20);
    assert.equal(pageSlice(items, 99).page, 3);
    assert.equal(pageSlice([], 5).pages, 1);
  });
});

describe("volumeLabel", () => {
  it("formats Vol NN with optional label", () => {
    assert.equal(volumeLabel({ number: 3, label: "Arrival" }), "Vol 03 — Arrival");
    assert.equal(volumeLabel({ number: 12 }), "Vol 12");
  });
});
