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
  key: "presync" | "translation" | "review" | "commit";
  label: string;
  detail: string;
  state: PipelineFlowState;
}

export interface PipelineFlowInput {
  running: boolean;
  stages: { role: string; model: string }[];
  current: { chapter: number | null; chunk_done: number; chunk_total: number };
  volumeProgress: { done: number; total: number; needs_review: number } | null;
  /** Agent names with a call in flight right now (debug-bus snapshot). */
  activeAgents: readonly string[];
}

/**
 * The four pipeline stations as a visual flow, derived ONLY from fields
 * the snapshot already carries (stage list, current chapter/chunks,
 * volume progress, in-flight call agents). A state with no evidence in
 * those fields is `unknown` — e.g. review outcome for the current
 * chapter is not in the snapshot, and an idle shelf with no run has no
 * derivable station states at all.
 */
export function pipelineFlow(input: PipelineFlowInput): PipelineFlowStep[] {
  const agents = input.activeAgents.map((a) => a.toLowerCase());
  const agentActive = (...names: string[]): boolean =>
    names.some((name) => agents.some((agent) => agent.includes(name)));
  const modelOf = (role: string): string => {
    const stage = input.stages.find((s) => s.role === role);
    return stage ? stageModelLabel(role, stage.model) : "—";
  };
  const { running, current, volumeProgress } = input;
  const chunkStarted = current.chapter !== null;
  const chunkComplete = current.chunk_total > 0 && current.chunk_done >= current.chunk_total;
  const volumeDone = volumeProgress?.done ?? 0;
  const needsReview = volumeProgress?.needs_review ?? 0;
  const chunkLabel = chunkStarted
    ? `ch ${current.chapter} · ${current.chunk_done}/${current.chunk_total} chunks`
    : "no active chapter";

  const presync: PipelineFlowStep = {
    key: "presync",
    label: "Presync / window scan",
    detail: agentActive("orchestrator")
      ? `${modelOf("orchestrator")} · in flight`
      : chunkStarted || volumeDone > 0
        ? `${modelOf("orchestrator")} · presync done`
        : modelOf("orchestrator"),
    state: agentActive("orchestrator")
      ? "active"
      : chunkStarted || volumeDone > 0
        ? "done"
        : running
          ? "waiting"
          : "unknown",
  };

  const translation: PipelineFlowStep = {
    key: "translation",
    label: "Chunk translation",
    detail: agentActive("translator")
      ? `${modelOf("translator")} · in flight`
      : `${modelOf("translator")} · ${chunkLabel}`,
    state: agentActive("translator")
      ? "active"
      : chunkComplete
        ? "done"
        : running && chunkStarted
          ? "active"
          : running
            ? "waiting"
            : volumeDone > 0
              ? "done"
              : "unknown",
  };

  const review: PipelineFlowStep = {
    key: "review",
    label: "Review / guard",
    detail: agentActive("reviewer", "repair")
      ? `${modelOf("reviewer")} · in flight`
      : volumeDone > 0
        ? `${modelOf("reviewer")} · ${volumeDone} done · ${needsReview} needs review`
        : `${modelOf("reviewer")} · outcome not in snapshot`,
    state: agentActive("reviewer", "repair")
      ? "active"
      : volumeDone > 0
        ? "done"
        : running && !chunkComplete
          ? "waiting"
          : "unknown",
  };

  const commit: PipelineFlowStep = {
    key: "commit",
    label: "Commit",
    detail:
      current.chunk_done > 0
        ? `${current.chunk_done}/${current.chunk_total} chunks committed`
        : volumeDone > 0
          ? `${volumeDone} chapters committed`
          : "no committed chunks in snapshot",
    state: chunkComplete
      ? "done"
      : current.chunk_done > 0 && running
        ? "active"
        : current.chunk_done > 0 || volumeDone > 0
          ? "done"
          : running
            ? "waiting"
            : "unknown",
  };

  return [presync, translation, review, commit];
}

export type LogLineLevel = "error" | "warn" | "info";

/** Display level for a log line (same substrings as the problems filter). */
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
