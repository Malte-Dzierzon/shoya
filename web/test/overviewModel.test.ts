import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  directionLabel,
  pendingCount,
  progressCaption,
  progressFraction,
  progressPercent,
} from "../src/overviewModel.ts";
import type { ChapterCounts, ProgressView } from "../src/api.ts";

function progress(overrides: Partial<ProgressView> = {}): ProgressView {
  return { status: "in_progress", done: 3, total: 10, ...overrides };
}

function counts(overrides: Partial<ChapterCounts> = {}): ChapterCounts {
  return { total: 10, done: 3, needs_review: 2, failed: 0, pending: 4, active: 1, partial: 0, ...overrides };
}

describe("progressPercent", () => {
  it("rounds to whole percent", () => {
    assert.equal(progressPercent(progress({ done: 1, total: 3 })), 33);
    assert.equal(progressPercent(progress({ done: 2, total: 3 })), 67);
  });

  it("is 0 without chapters", () => {
    assert.equal(progressPercent(progress({ done: 0, total: 0 })), 0);
    assert.equal(progressFraction(progress({ done: 0, total: 0 })), 0);
  });
});

describe("progressCaption", () => {
  it("matches the Streamlit caption shape", () => {
    assert.equal(progressCaption(progress()), "3/10 chapters · 30%");
    assert.equal(progressCaption(progress({ done: 0, total: 0 })), "No chapters yet");
  });
});

describe("pendingCount", () => {
  it("sums pending + active + partial (not done/needs_review)", () => {
    assert.equal(pendingCount(counts()), 5);
    assert.equal(pendingCount(counts({ pending: 0, active: 0, partial: 2 })), 2);
  });
});

describe("directionLabel", () => {
  it("joins source and target with an arrow", () => {
    assert.equal(directionLabel({ source_language: "Japanese", target_language: "de" }), "Japanese → de");
  });
});
