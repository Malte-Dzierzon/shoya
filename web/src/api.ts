// API client: fetch wrappers for the read-only slice-0 endpoints + the SSE
// monitor subscription. Types mirror the Rust DTOs in `src/web/` and the
// debug-bus snapshot shape in `src/debug/bus.rs` (same JSON the snapshot
// file carries) — no invented fields.

export interface ChapterCounts {
  total: number;
  done: number;
  needs_review: number;
  failed: number;
  pending: number;
  active: number;
  partial: number;
}

export interface ProgressView {
  status: string;
  done: number;
  total: number;
}

export interface ProjectSummary {
  id: string;
  title: string;
  translated_title?: string;
  source_language: string;
  target_language: string;
  dir: string;
  volume_count: number;
  progress: ProgressView;
  counts: ChapterCounts;
}

export interface ChapterView {
  number: number;
  title: string;
  kind: string;
  status: string;
  source_segments: number;
  total_chunks: number;
  committed_chunks: number;
  skipped_chunks: number;
}

export interface VolumeOverview {
  number: number;
  label?: string;
  dir: string;
  counts: ChapterCounts;
  chapters: ChapterView[];
}

export interface ProjectOverview extends ProjectSummary {
  volumes: VolumeOverview[];
}

export interface ActiveCallView {
  id: string;
  provider: string;
  model: string;
  agent: string;
  chapter: number | null;
  chunk: number | null;
  attempt: number | null;
  stream: boolean;
  elapsed_ms: number;
  ttft_ms: number | null;
  stream_chars: number;
  est_tokens_per_sec: number;
}

export interface CachePrefixView {
  prefix_hash: string;
  requests: number;
  prompt_tokens: number;
  cached_tokens: number;
  cache_hit_rate: number;
}

export interface CacheStatsView {
  prompt_tokens: number;
  cached_tokens: number;
  cache_hit_rate: number;
  prefixes: CachePrefixView[];
}

export interface DebugSnapshot {
  version: number;
  pid: number;
  generated_ms: number;
  run_active: boolean;
  active_calls: ActiveCallView[];
  dropped_lines: number;
  cache: CacheStatsView | null;
}

async function req<T>(path: string, init?: RequestInit): Promise<T> {
  const res = await fetch(path, { headers: { "content-type": "application/json" }, ...init });
  if (!res.ok) {
    const body: unknown = await res.json().catch(() => ({}));
    const msg = body && typeof body === "object" && "error" in body && typeof body.error === "string"
      ? body.error
      : `${res.status} ${path}`;
    throw new Error(msg);
  }
  return res.json() as Promise<T>;
}

export const api = {
  projects: async (): Promise<ProjectSummary[]> => (await req<{ projects: ProjectSummary[] }>("/api/projects")).projects,
  overview: (id: string): Promise<ProjectOverview> => req<ProjectOverview>(`/api/projects/${encodeURIComponent(id)}/overview`),
};

export interface MonitorHandlers {
  onSnapshot: (snapshot: DebugSnapshot) => void;
  onOpen?: () => void;
  onError?: () => void;
}

/** Subscribe to the SSE monitor stream; returns an unsubscribe function. */
export function subscribeMonitor(handlers: MonitorHandlers): () => void {
  const src = new EventSource("/api/monitor");
  const onSnapshot = (e: Event) => {
    try {
      const data = JSON.parse((e as MessageEvent).data as string) as DebugSnapshot;
      handlers.onSnapshot(data);
    } catch {
      // A malformed frame must not kill the live view; the next snapshot
      // (server polls every 500 ms) replaces it.
    }
  };
  src.addEventListener("snapshot", onSnapshot);
  if (handlers.onOpen) src.onopen = handlers.onOpen;
  if (handlers.onError) src.onerror = handlers.onError;
  return () => {
    src.removeEventListener("snapshot", onSnapshot);
    src.close();
  };
}
