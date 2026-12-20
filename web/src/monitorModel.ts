// Pure snapshot -> view-model mapping for the Monitor view. Kept free of
// Solid/DOM so it runs under `node --test` (see test/monitorModel.test.ts).
import type { ActiveCallView, CallStatsView, DebugSnapshot, RecentFinishedView, RecentLogView, StageStatusView } from "./api.ts";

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
  /** Raw 0..1 hit rate for the progress bar. */
  hitRateFraction: number;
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
    hitRateFraction: snapshot.cache.cache_hit_rate,
  };
}

/** USD cost with enough decimals for per-call prices (`$0.001234`). */
export function formatCost(costUsd: number): string {
  if (costUsd >= 1) return `$${costUsd.toFixed(2)}`;
  if (costUsd >= 0.01) return `$${costUsd.toFixed(4)}`;
  return `$${costUsd.toFixed(6)}`;
}

/** `HH:MM:SS` for an RFC3339 `started_at`, undefined when unparsable. */
export function startedAtLabel(startedAt: string | undefined): string | undefined {
  if (!startedAt) return undefined;
  const time = new Date(startedAt).getTime();
  if (Number.isNaN(time)) return undefined;
  return new Date(time).toLocaleTimeString("en-GB", { hour12: false });
}

export interface FinishedRow {
  id: string;
  ok: boolean;
  phase: string;
  model: string;
  provider: string;
  context: string;
  duration: string;
  ttft: string;
  tokS: string;
  tokens: string;
  cost: string;
  error: string | null;
}

/** `v2 ch3 c2 a1` label for a finished call; `-` when nothing is known. */
export function finishedContext(call: RecentFinishedView): string {
  const parts: string[] = [];
  if (call.vol != null) parts.push(`v${call.vol}`);
  if (call.chapter !== null) parts.push(`ch${call.chapter}`);
  if (call.chunk !== null) parts.push(`c${call.chunk + 1}`);
  if (call.attempt !== null) parts.push(`a${call.attempt}`);
  return parts.length > 0 ? parts.join(" ") : "-";
}

/** Snapshot `recent_finished` ring (oldest first) as newest-first rows. */
export function toFinishedRows(snapshot: DebugSnapshot): FinishedRow[] {
  const ring = snapshot.recent_finished ?? [];
  return ring
    .slice()
    .reverse()
    .map((call) => ({
      id: call.id,
      ok: call.ok,
      phase: call.agent || "-",
      model: call.model || "-",
      provider: call.provider || "-",
      context: finishedContext(call),
      duration: formatMs(call.duration_ms),
      ttft: call.ttft_ms === null ? "-" : formatMs(call.ttft_ms),
      tokS: call.tokens_per_sec.toFixed(1),
      tokens: formatCount(call.total_tokens),
      cost: formatCost(call.cost_usd),
      error: call.error,
    }));
}

export interface CallStatRow {
  agent: string;
  model: string;
  calls: string;
  failures: string;
  hasFailures: boolean;
  avgDuration: string;
  avgTtft: string;
  tokS: string;
  cost: string;
}

/** Per-(agent, model) session aggregates, busiest first. */
export function toCallStatRows(snapshot: DebugSnapshot): CallStatRow[] {
  const stats: CallStatsView[] = (snapshot.call_stats ?? []).slice();
  stats.sort((a, b) => b.calls - a.calls || a.agent.localeCompare(b.agent) || a.model.localeCompare(b.model));
  return stats.map((s) => ({
    agent: s.agent || "-",
    model: s.model || "-",
    calls: formatCount(s.calls),
    failures: formatCount(s.failures),
    hasFailures: s.failures > 0,
    avgDuration: formatMs(s.avg_duration_ms),
    avgTtft: s.avg_ttft_ms === null ? "-" : formatMs(s.avg_ttft_ms),
    tokS: s.tokens_per_sec.toFixed(1),
    cost: formatCost(s.cost_usd),
  }));
}

export interface ToolRow {
  name: string;
  context: string;
  elapsed: string;
}

export function toToolRows(snapshot: DebugSnapshot): ToolRow[] {
  return (snapshot.active_tools ?? []).map((tool) => ({
    name: tool.name || "-",
    context: tool.context || "-",
    elapsed: formatMs(tool.elapsed_ms),
  }));
}

// ------------------------------------------------------- parity (Streamlit) ---

export type LogFilter = "all" | "pipeline" | "problems";

/** Committed-chunk percent for the current-chapter card. */
export function chunkPercent(done: number, total: number): number {
  return total > 0 ? Math.round((done / total) * 100) : 0;
}

/** Pending = total − done − needs_review (never negative). */
export function pendingFromProgress(progress: { done: number; total: number; needs_review: number }): number {
  return Math.max(0, progress.total - progress.done - progress.needs_review);
}

/**
 * Streamlit log filter (`_filter_lines`): pipeline/chunk progress lines,
 * or warning/error lines. Matching is substring-based on the raw lines.
 */
export function filterLogLines(lines: string[], mode: LogFilter): string[] {
  if (mode === "all") return lines;
  if (mode === "pipeline") {
    return lines.filter((line) => {
      const lower = line.toLowerCase();
      return lower.includes("pipeline") || lower.includes("chunk");
    });
  }
  return lines.filter((line) => {
    const upper = line.toUpperCase();
    return upper.includes("WARN") || upper.includes("ERROR") || upper.includes("FAILED");
  });
}

/** Repair runs through the reviewer when it has no own model (`auto`). */
export function stageModelLabel(role: string, model: string): string {
  if (role === "repair" && (!model || model === "auto")) return "auto (reviewer)";
  return model || "—";
}

// ------------------------------------------------------- pipeline flow ---

export type PipelineFlowState = "done" | "active" | "waiting" | "unknown";

export interface PipelineFlowStep {
  key: "prepass" | "presync" | "translation" | "review" | "commit";
  label: string;
  detail: string;
  state: PipelineFlowState;
}

export interface PipelineFlowInput {
  /** Configured stage models from the monitor DTO (labels only). */
  stages: { role: string; model: string }[];
  /** Producer stage evidence from the SSE snapshot (`stages[]`); absent
   * kinds never ran in the producer process. */
  stageEvidence: readonly StageStatusView[];
  /** True when a producer snapshot exists (`generated_ms > 0`); without
   * one there is no stage evidence at all and every station is unknown. */
  hasEvidence: boolean;
  /** Snapshot `presync_active` flag (own signal, not folded into
   * `run_active`); forces the presync station active while set. */
  presyncActive: boolean;
}

interface StationSpec {
  key: PipelineFlowStep["key"];
  label: string;
  /** Stage-evidence kind backing this station. */
  kind: string;
  /** Configured-model role for the detail line; null = evidence only. */
  modelRole: string | null;
}

const STATIONS: StationSpec[] = [
  // Per-volume pre-extraction runs on the orchestrator lane before the
  // volume's chapters (producer `prepass` phase evidence).
  { key: "prepass", label: "Prepass", kind: "prepass", modelRole: "orchestrator" },
  { key: "presync", label: "Presync / window scan", kind: "presync", modelRole: "orchestrator" },
  { key: "translation", label: "Chunk translation", kind: "chunk", modelRole: "translator" },
  { key: "review", label: "Review / guard", kind: "review", modelRole: "reviewer" },
  // No commit phase exists in the producer; the chapter phase closes on
  // completion, so its finish pair is the commit evidence.
  { key: "commit", label: "Commit", kind: "chapter", modelRole: null },
];

/**
 * The five pipeline stations from producer stage evidence only
 * (`stages[]` PhaseStarted/Finished pairs + the `presync_active` flag).
 * File/volume state from the monitor DTO never promotes a station:
 * absent kinds are `unknown` (never ran this session), and without a
 * producer snapshot every station stays unknown — an idle shelf shows
 * no DONE. Done/active details carry `last_duration_ms`/`last_chapter`
 * when the producer recorded them.
 */
export function pipelineFlow(input: PipelineFlowInput): PipelineFlowStep[] {
  const modelOf = (role: string): string => {
    const stage = input.stages.find((s) => s.role === role);
    return stage ? stageModelLabel(role, stage.model) : "—";
  };
  const byKind = new Map(input.stageEvidence.map((e) => [e.kind, e]));

  const step = (spec: StationSpec): PipelineFlowStep => {
    const head = spec.modelRole ? `${modelOf(spec.modelRole)} · ` : "";
    if (!input.hasEvidence) {
      return { key: spec.key, label: spec.label, state: "unknown", detail: `${head}no producer snapshot` };
    }
    const ev = byKind.get(spec.kind);
    const flagActive = spec.key === "presync" && input.presyncActive;
    if (!ev && !flagActive) {
      return { key: spec.key, label: spec.label, state: "unknown", detail: `${head}not run this session` };
    }
    const started = ev?.last_started_ms ?? null;
    const finished = ev?.last_finished_ms ?? null;
    const open = (ev?.active ?? 0) > 0 || (started !== null && (finished === null || started > finished));
    if (flagActive || open) {
      return { key: spec.key, label: spec.label, state: "active", detail: `${head}in flight` };
    }
    if (finished !== null) {
      const parts: string[] = [];
      if (ev?.last_vol != null) parts.push(`vol ${ev.last_vol}`);
      if (ev?.last_chapter != null) parts.push(`ch ${ev.last_chapter}`);
      if (ev?.last_duration_ms != null) parts.push(`last ${formatMs(ev.last_duration_ms)}`);
      return { key: spec.key, label: spec.label, state: "done", detail: parts.length > 0 ? `${head}${parts.join(" · ")}` : `${head}done` };
    }
    return { key: spec.key, label: spec.label, state: "unknown", detail: `${head}not run this session` };
  };

  return STATIONS.map(step);
}

export type LogLineLevel = "error" | "warn" | "info";

/** Display level for a raw DTO log line (fallback lane only — no producer snapshot). */
export function logLineLevel(line: string): LogLineLevel {
  const upper = line.toUpperCase();
  if (upper.includes("ERROR") || upper.includes("FAILED")) return "error";
  if (upper.includes("WARN")) return "warn";
  return "info";
}

export interface LogLineParts {
  level: LogLineLevel;
  /** Leading `[timestamp]` stamp, without brackets; null when absent. */
  stamp: string | null;
  /** Leading `source:` prefix (e.g. `data_block:`); null when absent. */
  source: string | null;
  /** Remaining message text. */
  text: string;
}

/**
 * Split a raw runner log line into level chip + muted stamp/source +
 * message for the continuous log stream. Only a leading bracketed
 * stamp and a single-word `source:` prefix are peeled off; anything
 * else stays in `text` verbatim.
 */
export function parseLogLine(line: string): LogLineParts {
  const level = logLineLevel(line);
  let rest = line;
  let stamp: string | null = null;
  let source: string | null = null;
  const stampMatch = /^\[([^\]]+)\]\s*/.exec(rest);
  if (stampMatch) {
    stamp = stampMatch[1];
    rest = rest.slice(stampMatch[0].length);
  }
  const sourceMatch = /^([A-Za-z0-9_.-]+):\s+/.exec(rest);
  if (sourceMatch && !["error", "warn", "warning", "info", "failed"].includes(sourceMatch[1].toLowerCase())) {
    source = sourceMatch[1];
    rest = rest.slice(sourceMatch[0].length);
  }
  return { level, stamp, source, text: rest };
}

/** Producer level (`info`/`warn`/`error`) mapped to the chip level. */
export function producerLogLevel(level: string): LogLineLevel {
  const lower = level.toLowerCase();
  if (lower.includes("error") || lower.includes("fail")) return "error";
  if (lower.includes("warn")) return "warn";
  return "info";
}

/**
 * Snapshot `recent_logs` ring as display rows: level from the producer
 * (never a substring guess on the text), stamp from `ts_ms`.
 */
export function toStructuredLogRows(logs: readonly RecentLogView[]): LogLineParts[] {
  return logs.map((entry) => ({
    level: producerLogLevel(entry.level),
    stamp: new Date(entry.ts_ms).toLocaleTimeString("en-GB", { hour12: false }),
    source: null,
    text: entry.msg,
  }));
}

/** Log filter over structured rows: problems = producer level, pipeline = text. */
export function filterStructuredLogRows(rows: LogLineParts[], mode: LogFilter): LogLineParts[] {
  if (mode === "all") return rows;
  if (mode === "pipeline") {
    return rows.filter((row) => {
      const lower = row.text.toLowerCase();
      return lower.includes("pipeline") || lower.includes("chunk");
    });
  }
  return rows.filter((row) => row.level !== "info");
}

/**
 * Whether the Monitor log stream can come from the producer snapshot:
 * a snapshot exists (`generated_ms > 0`) and its `recent_logs` ring is
 * non-empty. Otherwise the view falls back to the monitor-DTO text tail
 * (debug.log + `[runner]` lines), whose levels are substring guesses.
 */
export function hasStructuredLogs(snapshot: DebugSnapshot | null | undefined): boolean {
  return !!snapshot && snapshot.generated_ms > 0 && (snapshot.recent_logs?.length ?? 0) > 0;
}

/** Caption naming which lane feeds the log stream (honest source label). */
export function logSourceLabel(structured: boolean): string {
  return structured
    ? "Structured snapshot logs — levels come from the producer."
    : "Log tail (debug.log + runner) — no producer snapshot, levels guessed from the text.";
}
