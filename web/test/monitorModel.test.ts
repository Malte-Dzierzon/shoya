import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  cacheSummary,
  callContext,
  chunkPercent,
  filterLogLines,
  formatCount,
  formatMs,
  parseLogLine,
  logLineLevel,
  pendingFromProgress,
  pipelineFlow,
  stageModelLabel,
  toCallRows,
} from "../src/monitorModel.ts";
import type { PipelineFlowStep } from "../src/monitorModel.ts";
import type { ActiveCallView, DebugSnapshot } from "../src/api.ts";

function call(overrides: Partial<ActiveCallView> = {}): ActiveCallView {
  return {
    id: "call-1",
    provider: "opencode-go",
    model: "some-model",
    agent: "translator",
    chapter: 3,
    chunk: 1,
    attempt: 2,
    stream: true,
    elapsed_ms: 1200,
    ttft_ms: 300,
    stream_chars: 12345,
    est_tokens_per_sec: 12.5,
    ...overrides,
  };
}

function snapshot(overrides: Partial<DebugSnapshot> = {}): DebugSnapshot {
  return {
    version: 1,
    pid: 4242,
    generated_ms: 1_700_000_000_000,
    run_active: true,
    active_calls: [call()],
    dropped_lines: 0,
    cache: null,
    ...overrides,
  };
}

describe("callContext", () => {
  it("labels chapter, 1-based chunk, and attempt", () => {
    assert.equal(callContext(call()), "ch3 c2 a2");
  });

  it("falls back to a dash when nothing is known", () => {
    assert.equal(callContext(call({ chapter: null, chunk: null, attempt: null })), "-");
  });

  it("omits unknown parts without shifting the known ones", () => {
    assert.equal(callContext(call({ chunk: null, attempt: null })), "ch3");
    assert.equal(callContext(call({ chapter: null })), "c2 a2");
  });
});

describe("formatMs", () => {
  it("formats sub-second, seconds, and minutes compactly", () => {
    assert.equal(formatMs(0), "0 ms");
    assert.equal(formatMs(850), "850 ms");
    assert.equal(formatMs(1200), "1.2 s");
    assert.equal(formatMs(59_500), "59.5 s");
    assert.equal(formatMs(65_000), "1m 5s");
    assert.equal(formatMs(600_000), "10m 0s");
  });
});

describe("formatCount", () => {
  it("groups thousands and rounds fractions", () => {
    assert.equal(formatCount(0), "0");
    assert.equal(formatCount(999), "999");
    assert.equal(formatCount(12345), "12,345");
    assert.equal(formatCount(1_234_567.6), "1,234,568");
  });
});

describe("toCallRows", () => {
  it("maps a streaming call with ~-prefixed tok/s estimate", () => {
    const [row] = toCallRows(snapshot());
    assert.deepEqual(row, {
      id: "call-1",
      phase: "translator",
      provider: "opencode-go",
      model: "some-model",
      context: "ch3 c2 a2",
      elapsed: "1.2 s",
      ttft: "300 ms",
      streamChars: "12,345",
      estTokS: "~12.5",
      streaming: true,
    });
  });

  it("shows a dash for missing TTFT and exact tok/s when not streaming", () => {
    const [row] = toCallRows(snapshot({ active_calls: [call({ ttft_ms: null, stream: false })] }));
    assert.equal(row.ttft, "-");
    assert.equal(row.estTokS, "12.5");
    assert.equal(row.streaming, false);
  });

  it("returns no rows for an idle snapshot", () => {
    assert.deepEqual(toCallRows(snapshot({ active_calls: [], run_active: false })), []);
  });
});

describe("cacheSummary", () => {
  it("is null before the first metered call", () => {
    assert.equal(cacheSummary(snapshot()), null);
  });

  it("formats token totals and the hit rate", () => {
    const summary = cacheSummary(
      snapshot({
        cache: { prompt_tokens: 10000, cached_tokens: 2500, cache_hit_rate: 0.25, prefixes: [] },
      }),
    );
    assert.deepEqual(summary, {
      promptTokens: "10,000",
      cachedTokens: "2,500",
      hitRate: "25.0 %",
      hitRateFraction: 0.25,
    });
  });
});

describe("chunkPercent / pendingFromProgress", () => {
  it("rounds chunk percent and guards zero totals", () => {
    assert.equal(chunkPercent(1, 3), 33);
    assert.equal(chunkPercent(0, 0), 0);
  });

  it("derives pending without going negative", () => {
    assert.equal(pendingFromProgress({ done: 3, total: 10, needs_review: 2 }), 5);
    assert.equal(pendingFromProgress({ done: 10, total: 10, needs_review: 2 }), 0);
  });
});

describe("filterLogLines", () => {
  const lines = [
    "pipeline: chunk 3/12 committed",
    "WARN retrying chunk",
    "error: provider failed",
    "chapter done",
  ];

  it("all passes through", () => {
    assert.deepEqual(filterLogLines(lines, "all"), lines);
  });

  it("pipeline keeps pipeline/chunk lines", () => {
    assert.deepEqual(filterLogLines(lines, "pipeline"), [lines[0], lines[1]]);
  });

  it("problems keeps warn/error/failed lines", () => {
    assert.deepEqual(filterLogLines(lines, "problems"), [lines[1], lines[2]]);
  });
});

describe("stageModelLabel", () => {
  it("labels auto repair via the reviewer", () => {
    assert.equal(stageModelLabel("repair", "auto"), "auto (reviewer)");
    assert.equal(stageModelLabel("repair", ""), "auto (reviewer)");
    assert.equal(stageModelLabel("translator", "m1"), "m1");
  });
});

describe("logLineLevel", () => {
  it("classifies error/warn/info from the same substrings as the filter", () => {
    assert.equal(logLineLevel("error: provider failed"), "error");
    assert.equal(logLineLevel("chunk FAILED after retries"), "error");
    assert.equal(logLineLevel("WARN retrying chunk"), "warn");
    assert.equal(logLineLevel("pipeline: chunk 3/12 committed"), "info");
  });
});

describe("parseLogLine", () => {
  it("peels a bracketed stamp and a source prefix off the message", () => {
    assert.deepEqual(parseLogLine("[2026-12-19 19:13:53.999] data_block: corrupt JSON in session file"), {
      level: "info",
      stamp: "2026-12-19 19:13:53.999",
      source: "data_block",
      text: "corrupt JSON in session file",
    });
  });

  it("keeps plain lines whole and does not treat a level word as source", () => {
    assert.deepEqual(parseLogLine("chapter done"), { level: "info", stamp: null, source: null, text: "chapter done" });
    assert.deepEqual(parseLogLine("error: provider failed"), {
      level: "error",
      stamp: null,
      source: null,
      text: "error: provider failed",
    });
  });

  it("classifies the level from the full line", () => {
    assert.equal(parseLogLine("[ts] pipeline: WARN retrying chunk").level, "warn");
    assert.equal(parseLogLine("[ts] pipeline: WARN retrying chunk").source, "pipeline");
  });
});

describe("pipelineFlow", () => {
  const stages = [
    { role: "orchestrator", model: "orch-1" },
    { role: "translator", model: "tr-1" },
    { role: "reviewer", model: "rev-1" },
    { role: "repair", model: "auto" },
  ];
  const base = {
    running: false,
    stages,
    current: { chapter: null, chunk_done: 0, chunk_total: 0 },
    volumeProgress: null,
    activeAgents: [] as string[],
  };

  const states = (steps: PipelineFlowStep[]) => steps.map((s) => `${s.key}:${s.state}`);

  it("marks an idle shelf honestly unknown instead of faking progress", () => {
    assert.deepEqual(states(pipelineFlow(base)), [
      "presync:unknown",
      "translation:unknown",
      "review:unknown",
      "commit:unknown",
    ]);
  });

  it("reflects in-flight agents and a half-committed chapter", () => {
    const steps = pipelineFlow({
      ...base,
      running: true,
      current: { chapter: 7, chunk_done: 3, chunk_total: 12 },
      volumeProgress: { done: 2, total: 10, needs_review: 1 },
      activeAgents: ["reviewer"],
    });
    assert.deepEqual(states(steps), [
      "presync:done",
      "translation:active",
      "review:active",
      "commit:active",
    ]);
    assert.match(steps[3].detail, /3\/12 chunks committed/);
    const details = steps.map((s) => s.detail);
    assert.equal(new Set(details).size, details.length, `step details must differ: ${details.join(" | ")}`);
    assert.match(details[0], /presync done/);
    assert.match(details[1], /ch 7 · 3\/12 chunks/);
  });

  it("does not invent a review outcome for a just-completed chapter", () => {
    const steps = pipelineFlow({
      ...base,
      running: true,
      current: { chapter: 7, chunk_done: 12, chunk_total: 12 },
      volumeProgress: { done: 0, total: 10, needs_review: 0 },
      activeAgents: [],
    });
    assert.deepEqual(states(steps), [
      "presync:done",
      "translation:done",
      "review:unknown",
      "commit:done",
    ]);
  });

  it("marks stations waiting while a run starts without a chapter", () => {
    const steps = pipelineFlow({ ...base, running: true });
    assert.deepEqual(states(steps), [
      "presync:waiting",
      "translation:waiting",
      "review:waiting",
      "commit:waiting",
    ]);
  });
});
