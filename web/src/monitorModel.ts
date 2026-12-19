// Pure snapshot -> view-model mapping for the Monitor view. Kept free of
// Solid/DOM so it runs under `node --test` (see test/monitorModel.test.ts).
import type { ActiveCallView, DebugSnapshot } from "./api.ts";

export interface CallRow {
  id: string;
  /** Agent name = pipeline phase of the call (translator, orchestrator, …). */
  phase: string;
  provider: string;
  model: string;
  /** `ch{chapter} c{chunk} a{attempt}` label, `-` when unknown (mirrors the Rust monitor's call_ctx). */
  context: string;
  elapsed: string;
  ttft: string;
  streamChars: string;
  /** `~`-prefixed estimate while streaming (exact tok/s arrives on finish). */
  estTokS: string;
  streaming: boolean;
}

export interface CacheSummary {
  promptTokens: string;
  cachedTokens: string;
  /** One decimal, e.g. `25.0 %`. */
  hitRate: string;
}

const countFormatter = new Intl.NumberFormat("en-US");

/** Grouped integer formatting for token/char counts (`12,345`). */
export function formatCount(value: number): string {
  return countFormatter.format(Math.round(value));
}

/** `850 ms` / `1.2 s` / `1m 5s` — compact durations for the live table. */
export function formatMs(ms: number): string {
  if (ms < 1000) return `${Math.round(ms)} ms`;
  if (ms < 60_000) return `${(ms / 1000).toFixed(1)} s`;
  const totalSec = Math.round(ms / 1000);
  return `${Math.floor(totalSec / 60)}m ${totalSec % 60}s`;
}

/** Chapter/chunk/attempt label; chunk is 0-based in the snapshot, shown 1-based. */
export function callContext(call: ActiveCallView): string {
  const parts: string[] = [];
  if (call.chapter !== null) parts.push(`ch${call.chapter}`);
  if (call.chunk !== null) parts.push(`c${call.chunk + 1}`);
  if (call.attempt !== null) parts.push(`a${call.attempt}`);
  return parts.length > 0 ? parts.join(" ") : "-";
}

export function toCallRow(call: ActiveCallView): CallRow {
  return {
    id: call.id,
    phase: call.agent || "-",
    provider: call.provider || "-",
    model: call.model || "-",
    context: callContext(call),
    elapsed: formatMs(call.elapsed_ms),
    ttft: call.ttft_ms === null ? "-" : formatMs(call.ttft_ms),
    streamChars: formatCount(call.stream_chars),
    estTokS: call.stream ? `~${call.est_tokens_per_sec.toFixed(1)}` : call.est_tokens_per_sec.toFixed(1),
    streaming: call.stream,
  };
}

export function toCallRows(snapshot: DebugSnapshot): CallRow[] {
  return snapshot.active_calls.map(toCallRow);
}

export function cacheSummary(snapshot: DebugSnapshot): CacheSummary | null {
  if (!snapshot.cache) return null;
  return {
    promptTokens: formatCount(snapshot.cache.prompt_tokens),
    cachedTokens: formatCount(snapshot.cache.cached_tokens),
    hitRate: `${(snapshot.cache.cache_hit_rate * 100).toFixed(1)} %`,
  };
}
