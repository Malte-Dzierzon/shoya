import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  chapterLabel,
  cleanBannerText,
  cleanPoint,
  diagnosisBullets,
  displayLines,
  filterQaChapters,
  qaStatus,
  segmentLine,
} from "../src/qaModel.ts";
import type { QaChapterView } from "../src/api.ts";

describe("displayLines", () => {
  const text = [
    "Prose one.",
    "<!-- honya:chunk 1 -->",
    "Prose two <!-- honya:review-needed --> tail",
    "",
    "> ⚠️ **[REVIEW NEEDED]** chunk 2 — auto",
    "> diagnosis line",
    "",
    "Prose three.",
  ].join("\n");

  it("strips markers and drops banner blocks when hidden", () => {
    assert.deepEqual(displayLines(text, false), ["Prose one.", "Prose two  tail", "Prose three."]);
  });

  it("keeps everything when markers are shown", () => {
    assert.equal(displayLines(text, true).length, 8);
  });

  it("falls back to one empty line", () => {
    assert.deepEqual(displayLines("", false), [""]);
  });
});

describe("cleanPoint / cleanBannerText", () => {
  it("strips quote, glyph, bold and review tag", () => {
    assert.equal(cleanPoint("> ⚠️ **[REVIEW NEEDED]**"), "");
    assert.equal(cleanBannerText("> ⚠️ **[REVIEW NEEDED]** text"), "[REVIEW NEEDED] text");
  });

  it("removes chunk prefix and DE/EN auto-fail boilerplate", () => {
    assert.equal(cleanPoint("chunk 3 — wrong tense"), "wrong tense");
    assert.equal(
      cleanPoint("Chunk 1 — automatische Übersetzung nach 5 Versuchen nicht freigegeben (manuell prüfen)"),
      "",
    );
    assert.equal(
      cleanPoint("automatic translation not approved after 3 attempts (needs manual review)"),
      "",
    );
  });

  it("removes Thai boilerplate", () => {
    assert.equal(cleanPoint("แปลอัตโนมัติ (ตรวจเอง) / เหตุผลจากผู้ตรวจ: tense"), "tense");
  });
});

describe("diagnosisBullets", () => {
  it("merges banner lines with sidecar reasons, deduplicated", () => {
    const translated = "> ⚠️ **[REVIEW NEEDED]**\n> tense slips in dialogue\n> tense slips in dialogue";
    const bullets = diagnosisBullets(translated, { reasons: ["tense slips in dialogue", "name order"] });
    assert.deepEqual(bullets, ["tense slips in dialogue", "name order"]);
  });
});

describe("segmentLine highlighting", () => {
  it("highlights Latin stems and genitives with tooltips", () => {
    const segs = segmentLine("Taros sword and Taro fell.", [["Taro", "太郎"]]);
    const hits = segs.filter((s) => s.tip !== undefined);
    assert.deepEqual(
      hits.map((s) => s.text),
      ["Taros", "Taro"],
    );
    assert.equal(hits[0].tip, "太郎");
  });

  it("matches CJK terms exactly (substring, no stem suffix)", () => {
    const segs = segmentLine("太郎は行く。太郎x", [["太郎", "Taro"]]);
    const hits = segs.filter((s) => s.tip !== undefined).map((s) => s.text);
    assert.deepEqual(hits, ["太郎", "太郎"]);
  });

  it("applies fallback terms only to plain gaps", () => {
    const segs = segmentLine("Taro meets Hanako", [["Taro", "太郎"]], [["Hanako", "花子"]]);
    const hits = segs.filter((s) => s.tip !== undefined);
    assert.deepEqual(
      hits.map((s) => [s.text, s.tip]),
      [
        ["Taro", "太郎"],
        ["Hanako", "花子"],
      ],
    );
  });

  it("returns the line untouched without terms", () => {
    assert.deepEqual(segmentLine("plain", []), [{ text: "plain" }]);
  });
});

function qaChapter(overrides: Partial<QaChapterView> = {}): QaChapterView {
  return {
    project_id: "demo",
    project_title: "Demo",
    dir: "/tmp/demo",
    volume: 2,
    chapter: 7,
    title: "The Long Road Homeward Bound Again And Again Forever",
    status: "done",
    kind: "prose",
    has_flags: false,
    ...overrides,
  };
}

describe("qaStatus / filter / label", () => {
  it("flags win over raw status", () => {
    assert.equal(qaStatus(qaChapter({ has_flags: true })), "needs_review");
    assert.equal(qaStatus(qaChapter()), "done");
  });

  it("needs-review-only filter keeps flagged chapters", () => {
    const list = [qaChapter({ chapter: 1, has_flags: true }), qaChapter({ chapter: 2 })];
    assert.equal(filterQaChapters(list, true).length, 1);
    assert.equal(filterQaChapters(list, false).length, 2);
  });

  it("labels title-first (picker is context-scoped), padded numbers, truncated title", () => {
    assert.equal(chapterLabel(qaChapter()), "Vol 02 · ch 007 — The Long Road Homeward Bound Again And A…");
    assert.equal(chapterLabel(qaChapter({ title: "" })), "demo · Vol 02 · ch 007");
  });
});
