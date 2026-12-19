import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { cacheSummary, callContext, formatCount, formatMs, toCallRows } from "../src/monitorModel.ts";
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
    });
  });
});
