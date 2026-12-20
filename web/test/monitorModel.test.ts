import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  cacheSummary,
  callContext,
  chunkPercent,
  filterLogLines,
  filterStructuredLogRows,
  finishedContext,
  formatCost,
  formatCount,
  formatMs,
  parseLogLine,
  logLineLevel,
  hasStructuredLogs,
  logSourceLabel,
  pipelineFlow,
  producerLogLevel,
  pendingFromProgress,
  startedAtLabel,
  stageModelLabel,
  toCallRows,
  toCallStatRows,
  toFinishedRows,
  toStructuredLogRows,
  toToolRows,
} from "../src/monitorModel.ts";
import type { PipelineFlowStep } from "../src/monitorModel.ts";
import type { ActiveCallView, CallStatsView, DebugSnapshot, RecentFinishedView, StageStatusView } from "../src/api.ts";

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

function stageEvidence(kind: string, overrides: Partial<StageStatusView> = {}): StageStatusView {
  return {
    kind,
    active: 0,
    last_started_ms: 1000,
    last_finished_ms: 2000,
    last_duration_ms: 1000,
    last_chapter: 3,
    last_vol: 2,
    ...overrides,
  };
}

function finished(overrides: Partial<RecentFinishedView> = {}): RecentFinishedView {
  return {
    id: "fin-1",
    ts_ms: 1_700_000_100_000,
    provider: "opencode-go",
    model: "some-model",
    agent: "translator",
    vol: 2,
    chapter: 3,
    chunk: 1,
    attempt: 1,
    ok: true,
    duration_ms: 12_300,
    ttft_ms: 450,
    think_ms: null,
    prompt_tokens: 4000,
    cached_tokens: 1000,
    completion_tokens: 2000,
    total_tokens: 6000,
    tokens_per_sec: 162.6,
    cost_usd: 0.001234,
    error: null,
    ...overrides,
  };
}

function callStats(overrides: Partial<CallStatsView> = {}): CallStatsView {
  return {
    agent: "translator",
    model: "some-model",
    calls: 10,
    failures: 0,
    prompt_tokens: 40000,
    completion_tokens: 20000,
    total_tokens: 60000,
    duration_ms: 123000,
    avg_duration_ms: 12300,
    avg_ttft_ms: 450,
    tokens_per_sec: 162.6,
    cost_usd: 0.01234,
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
    stages,
    stageEvidence: [] as StageStatusView[],
    hasEvidence: false,
    presyncActive: false,
  };

  const states = (steps: PipelineFlowStep[]) => steps.map((s) => `${s.key}:${s.state}`);

  it("stays all-unknown without a producer snapshot (no DONE in idle)", () => {
    const steps = pipelineFlow(base);
    assert.deepEqual(states(steps), [
      "prepass:unknown",
      "presync:unknown",
      "translation:unknown",
      "review:unknown",
      "commit:unknown",
    ]);
    for (const step of steps) assert.match(step.detail, /no producer snapshot/);
  });

  it("marks absent kinds unknown while a producer is alive, never done", () => {
    const steps = pipelineFlow({ ...base, hasEvidence: true });
    assert.deepEqual(states(steps), [
      "prepass:unknown",
      "presync:unknown",
      "translation:unknown",
      "review:unknown",
      "commit:unknown",
    ]);
    for (const step of steps) assert.match(step.detail, /not run this session/);
  });

  it("derives states and details from finished/active stage pairs", () => {
    const steps = pipelineFlow({
      ...base,
      hasEvidence: true,
      stageEvidence: [
        stageEvidence("prepass", { last_duration_ms: 3000, last_chapter: null }),
        stageEvidence("presync", { last_duration_ms: 5000 }),
        stageEvidence("chunk", { active: 1, last_started_ms: 3000, last_finished_ms: 2000 }),
        stageEvidence("chapter", { last_duration_ms: 65000 }),
      ],
    });
    assert.deepEqual(states(steps), [
      "prepass:done",
      "presync:done",
      "translation:active",
      "review:unknown",
      "commit:done",
    ]);
    assert.match(steps[0].detail, /orch-1 · vol 2 · last 3\.0 s/);
    assert.match(steps[1].detail, /orch-1 · vol 2 · ch 3 · last 5\.0 s/);
    assert.match(steps[2].detail, /tr-1 · in flight/);
    assert.equal(steps[4].detail, "vol 2 · ch 3 · last 1m 5s");
  });

  it("does not invent a review outcome from other stages finishing", () => {
    const steps = pipelineFlow({
      ...base,
      hasEvidence: true,
      stageEvidence: [stageEvidence("chunk"), stageEvidence("chapter")],
    });
    assert.deepEqual(states(steps), [
      "prepass:unknown",
      "presync:unknown",
      "translation:done",
      "review:unknown",
      "commit:done",
    ]);
  });

  it("forces presync active from the presync_active flag alone", () => {
    const steps = pipelineFlow({ ...base, hasEvidence: true, presyncActive: true });
    assert.equal(steps[1].state, "active");
    assert.match(steps[1].detail, /in flight/);
  });

  it("treats a started-but-unfinished pair as active even with active=0", () => {
    const steps = pipelineFlow({
      ...base,
      hasEvidence: true,
      stageEvidence: [stageEvidence("chunk", { active: 0, last_started_ms: 9000, last_finished_ms: 2000 })],
    });
    assert.equal(steps[2].state, "active");
  });
});

describe("formatCost / startedAtLabel", () => {
  it("scales decimals to the magnitude", () => {
    assert.equal(formatCost(0), "$0.000000");
    assert.equal(formatCost(0.001234), "$0.001234");
    assert.equal(formatCost(0.01234), "$0.0123");
    assert.equal(formatCost(1.5), "$1.50");
  });

  it("formats an RFC3339 start to HH:MM:SS and rejects junk", () => {
    assert.match(startedAtLabel("2026-12-19T19:13:53.999Z") ?? "", /^\d{2}:\d{2}:\d{2}$/);
    assert.equal(startedAtLabel(undefined), undefined);
    assert.equal(startedAtLabel("not-a-date"), undefined);
  });
});

describe("toFinishedRows", () => {
  it("shows the ring newest-first with exact numbers and ok/error split", () => {
    const rows = toFinishedRows(
      snapshot({
        recent_finished: [
          finished({ id: "ok-1" }),
          finished({ id: "bad-1", ok: false, ttft_ms: null, error: "provider timeout" }),
        ],
      }),
    );
    assert.deepEqual(rows.map((r) => r.id), ["bad-1", "ok-1"]);
    assert.equal(rows[0].ok, false);
    assert.equal(rows[0].error, "provider timeout");
    assert.equal(rows[0].ttft, "-");
    assert.equal(rows[1].ok, true);
    assert.equal(rows[1].duration, "12.3 s");
    assert.equal(rows[1].ttft, "450 ms");
    assert.equal(rows[1].tokS, "162.6");
    assert.equal(rows[1].tokens, "6,000");
    assert.equal(rows[1].cost, "$0.001234");
    assert.equal(rows[1].context, "v2 ch3 c2 a1");
  });

  it("is empty before the first finished call", () => {
    assert.deepEqual(toFinishedRows(snapshot()), []);
    assert.equal(finishedContext(finished({ vol: undefined, chapter: null, chunk: null, attempt: null })), "-");
  });
});

describe("toCallStatRows / toToolRows", () => {
  it("sorts aggregates busiest-first and flags failures", () => {
    const rows = toCallStatRows(
      snapshot({
        call_stats: [
          callStats({ agent: "reviewer", model: "rev-1", calls: 4, failures: 1, avg_ttft_ms: null }),
          callStats(),
        ],
      }),
    );
    assert.equal(rows[0].agent, "translator");
    assert.equal(rows[0].calls, "10");
    assert.equal(rows[0].hasFailures, false);
    assert.equal(rows[0].avgDuration, "12.3 s");
    assert.equal(rows[0].avgTtft, "450 ms");
    assert.equal(rows[0].tokS, "162.6");
    assert.equal(rows[0].cost, "$0.0123");
    assert.equal(rows[1].hasFailures, true);
    assert.equal(rows[1].avgTtft, "-");
  });

  it("formats active tool elapsed times", () => {
    const rows = toToolRows(snapshot({ active_tools: [{ name: "tm_lookup", context: "ch3", elapsed_ms: 250 }] }));
    assert.deepEqual(rows, [{ name: "tm_lookup", context: "ch3", elapsed: "250 ms" }]);
    assert.deepEqual(toToolRows(snapshot()), []);
  });
});

describe("structured log rows", () => {
  const rows = () =>
    toStructuredLogRows([
      { ts_ms: 1_700_000_000_000, level: "info", msg: "the word error in prose stays info" },
      { ts_ms: 1_700_000_001_000, level: "warn", msg: "chunk 3 retrying" },
      { ts_ms: 1_700_000_002_000, level: "error", msg: "provider failed" },
    ]);

  it("takes the level from the producer, not substring heuristics", () => {
    assert.equal(producerLogLevel("WARN"), "warn");
    assert.equal(producerLogLevel("error"), "error");
    const parsed = rows();
    assert.deepEqual(parsed.map((r) => r.level), ["info", "warn", "error"]);
    assert.match(parsed[0].stamp ?? "", /^\d{2}:\d{2}:\d{2}$/);
    assert.equal(parsed[0].source, null);
    assert.equal(parsed[0].text, "the word error in prose stays info");
  });

  it("filters problems by producer level and pipeline by text", () => {
    assert.deepEqual(filterStructuredLogRows(rows(), "problems").map((r) => r.level), ["warn", "error"]);
    assert.deepEqual(filterStructuredLogRows(rows(), "pipeline").map((r) => r.text), ["chunk 3 retrying"]);
    assert.equal(filterStructuredLogRows(rows(), "all").length, 3);
  });

  it("detects the structured lane and labels its source honestly", () => {
    const log = { ts_ms: 1_700_000_000_000, level: "warn", msg: "quota window 60s — parked quota-waiting" };
    assert.equal(hasStructuredLogs(snapshot({ recent_logs: [log] })), true);
    assert.equal(hasStructuredLogs(snapshot({ recent_logs: [] })), false);
    assert.equal(hasStructuredLogs(snapshot({ generated_ms: 0, recent_logs: [log] })), false);
    assert.equal(hasStructuredLogs(undefined), false);
    assert.match(logSourceLabel(true), /producer/);
    assert.match(logSourceLabel(false), /debug\.log \+ runner/);
    assert.match(logSourceLabel(false), /no producer snapshot/);
  });
});
