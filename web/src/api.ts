// API client: fetch wrappers for the shoya web endpoints + the SSE
// monitor subscription. Types mirror the Rust DTOs in `src/web/` and
// the debug-bus snapshot shape in `src/debug/bus.rs` (same JSON the
// snapshot file carries) — no invented fields. Secret values never
// appear in these types: settings key views carry status only.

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

export interface RunView {
  running: boolean;
  pid?: number;
  via?: string;
  mode?: string;
  started_at?: string;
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
  run: RunView;
  bio_body: string;
  bio_excerpt: string;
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
  has_translated: boolean;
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

export interface MessageView {
  ok: boolean;
  message: string;
  pid?: number;
  requeued?: number;
}

export interface ActiveCallView {
  id: string;
  provider: string;
  model: string;
  agent: string;
  /** Run-context volume stamped by the producer; absent on old snapshots. */
  vol?: number | null;
  chapter: number | null;
  chunk: number | null;
  attempt: number | null;
  stream: boolean;
  elapsed_ms: number;
  ttft_ms: number | null;
  stream_chars: number;
  reasoning_chars?: number;
  est_tokens_per_sec: number;
}

export interface ActiveToolView {
  name: string;
  context: string;
  elapsed_ms: number;
}

export interface CallStatsView {
  agent: string;
  model: string;
  calls: number;
  failures: number;
  prompt_tokens: number;
  completion_tokens: number;
  total_tokens: number;
  duration_ms: number;
  avg_duration_ms: number;
  avg_ttft_ms: number | null;
  tokens_per_sec: number;
  cost_usd: number;
}

/** Per-stage evidence (kind: presync/chapter/chunk/prepass/review). */
export interface StageStatusView {
  kind: string;
  active: number;
  last_started_ms: number | null;
  last_finished_ms: number | null;
  last_duration_ms: number | null;
  last_chapter: number | null;
  last_vol: number | null;
}

/** One finished LLM call from the snapshot ring (exact ok/tokens/tok-s). */
export interface RecentFinishedView {
  id: string;
  ts_ms: number;
  provider: string;
  model: string;
  agent: string;
  vol?: number | null;
  chapter: number | null;
  chunk: number | null;
  attempt: number | null;
  ok: boolean;
  duration_ms: number;
  ttft_ms: number | null;
  think_ms?: number | null;
  prompt_tokens: number;
  cached_tokens: number;
  completion_tokens: number;
  total_tokens: number;
  tokens_per_sec: number;
  cost_usd: number;
  error: string | null;
}

/** One structured log line from the snapshot ring (producer level). */
export interface RecentLogView {
  ts_ms: number;
  level: string;
  msg: string;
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
  /** Per-(agent, model) call aggregates; absent on old snapshots. */
  call_stats?: CallStatsView[];
  active_tools?: ActiveToolView[];
  presync_active?: boolean;
  stages?: StageStatusView[];
  recent_finished?: RecentFinishedView[];
  recent_logs?: RecentLogView[];
}

// ------------------------------------------------------------ monitor DTO ---

export interface PipelineStageView {
  role: string;
  model: string;
}

/** Mirror of `SessionCheckpoint` (`src/workspace/io/session.rs`). */
export interface SessionCheckpointView {
  version: number;
  project_dir: string;
  project_id: string;
  project_title: string;
  vol: number;
  chapters: number[];
  started_at: string;
  run_id: string;
  honya_version: string;
  whole_project: boolean;
  pid: number;
  heartbeat_at: string;
}

export interface MonitorDto {
  run: RunView;
  volume: number | null;
  pipeline: { stages: PipelineStageView[]; workers: number | null };
  checkpoint: SessionCheckpointView | null;
  current: {
    chapter: number | null;
    title: string | null;
    chunk_done: number;
    chunk_total: number;
    path: string | null;
  };
  volume_progress: { done: number; total: number; needs_review: number } | null;
  preview: { heading: string; body: string };
  logs: string[];
  diagnostics: {
    lock_path: string;
    runner_log_path: string;
    debug_log_path: string;
    runtime_secs?: number;
    run: RunView;
  };
}

// --------------------------------------------------------------------- QA ---

export interface QaChapterView {
  project_id: string;
  project_title: string;
  dir: string;
  volume: number;
  chapter: number;
  title: string;
  status: string;
  kind: string;
  has_flags: boolean;
}

export interface QaListView {
  chapters: QaChapterView[];
  total: number;
  flagged: number;
}

export interface QaCaseView {
  project_id: string;
  project_dir_name: string;
  volume: number;
  chapter: number;
  title: string;
  status: string;
  kind: string;
  has_flags: boolean;
  raw: string | null;
  translated: string | null;
  reasons: Record<string, unknown> | null;
  raw_terms: [string, string][];
  tra_terms: [string, string][];
}

// ---------------------------------------------------------------- settings ---

export interface RoleView {
  role: string;
  present: boolean;
  provider: string;
  model: string;
  effort: string;
  provider_models: Record<string, string>;
}

export interface PipelineView {
  parallel_workers: number;
  chunk_target_tokens: number;
  chunk_hard_cap_tokens: number;
  continuity_sentences: number;
  review_mode: string;
  orchestrator_mode: string;
  prepass_extract: boolean;
  coherence_check: boolean;
  retry_attempts: number;
  retry_cooldown_secs: number;
  request_timeout_secs: number;
  first_token_timeout_secs: number;
  loop_stall_secs: number;
  max_attempts: number;
  max_chapter_retranslates: number;
  system_one_enabled: boolean;
  system_one_review_gate: string;
}

export interface KeyView {
  field: string;
  label: string;
  stored: boolean;
  env_override?: string;
}

export interface CatalogStatus {
  slug: string;
  count: number | null;
  fresh: boolean;
  age_secs: number;
}

export interface SettingsView {
  agents: RoleView[];
  pipeline: PipelineView;
  bilingual_epub: boolean;
  preferred_language: string;
  service_tier: string;
  keys: KeyView[];
  catalog: CatalogStatus[];
}

export interface CatalogModelView {
  id: string;
  label: string;
  context?: number;
}

export interface CatalogView {
  slug: string;
  models: CatalogModelView[];
  fetched_at_unix_secs: number;
  fresh: boolean;
  age_secs: number;
}

export interface KeyResult {
  ok: boolean;
  message: string;
  unchanged: boolean;
}

export interface DoctorView {
  ok: boolean;
  output: string;
  keys_configured: number;
  keys_total: number;
}

// ----------------------------------------------------------------- lexicon ---

export interface GlossaryRow {
  key: string;
  source: string;
  target: string;
  romaji: string;
  category: string;
  policy: string;
  protected: boolean;
  do_not_translate: boolean;
  forbidden: string;
  first_ch: string;
  notes: string;
  term_policy: string;
  context_rule: string;
}

export interface CharacterRow {
  key: string;
  id: string;
  character: string;
  target: string;
  aliases: string;
  register: string;
  notes: string;
  romaji: string;
  gender: string;
  honorific: string;
  first_ch: string;
  relations_text: string;
  relationships: { target_id: string; relation: string }[];
  also_called: { jp: string; translated_name: string; by?: string }[];
}

export interface StyleView {
  fixed_lines: string[];
  rules: string[];
  line_count: number;
  line_cap: number;
}

export interface LexiconView {
  project_id: string;
  scope: string;
  volume: number | null;
  file: string;
  rel_path: string;
  exists: boolean;
  body: string;
  target_language: string;
  glossary?: GlossaryRow[];
  characters?: CharacterRow[];
  style?: StyleView;
}

export interface ShelfView {
  shelf: string;
  live_running: number;
}

// ------------------------------------------------------------------ client ---

/** Error carrying the HTTP status (409 = run-lock guard etc.). */
export class ApiError extends Error {
  readonly status: number;
  constructor(status: number, message: string) {
    super(message);
    this.status = status;
  }
}

async function req<T>(path: string, init?: RequestInit): Promise<T> {
  const containsBody = init?.body !== undefined && init?.body !== null;
  const headers: Record<string, string> = containsBody && !(init.body instanceof Blob)
    ? { "content-type": "application/json" }
    : {};
  const res = await fetch(path, { headers, ...init });
  if (!res.ok) {
    const body: unknown = await res.json().catch(() => ({}));
    const msg = body && typeof body === "object" && "error" in body && typeof body.error === "string"
      ? body.error
      : `${res.status} ${path}`;
    throw new ApiError(res.status, msg);
  }
  return res.json() as Promise<T>;
}

function jsonInit(body: unknown): RequestInit {
  return { method: "PUT", body: JSON.stringify(body) };
}

function postInit(body?: unknown): RequestInit {
  return body === undefined ? { method: "POST" } : { method: "POST", body: JSON.stringify(body) };
}

export const api = {
  projects: async (): Promise<ProjectSummary[]> => (await req<{ projects: ProjectSummary[] }>("/api/projects")).projects,
  overview: (id: string): Promise<ProjectOverview> => req<ProjectOverview>(`/api/projects/${encodeURIComponent(id)}/overview`),
  putBio: (id: string, body: string): Promise<MessageView> =>
    req<MessageView>(`/api/projects/${encodeURIComponent(id)}/bio`, jsonInit({ body })),
  coverUrl: (id: string): string => `/api/projects/${encodeURIComponent(id)}/cover`,
  run: (id: string, opts: { volume?: number; chapter?: number } = {}): Promise<MessageView> =>
    req<MessageView>(`/api/projects/${encodeURIComponent(id)}/run`, postInit(opts)),
  stop: (id: string): Promise<MessageView> =>
    req<MessageView>(`/api/projects/${encodeURIComponent(id)}/stop`, postInit()),
  requeue: (id: string, volume: number, chapter: number): Promise<MessageView> =>
    req<MessageView>(`/api/projects/${encodeURIComponent(id)}/requeue`, postInit({ volume, chapter })),
  requeueNeedsReview: (id: string, volume: number): Promise<MessageView> =>
    req<MessageView>(`/api/projects/${encodeURIComponent(id)}/requeue-needs-review`, postInit({ volume })),
  exportProject: (id: string, opts: { volume?: number; bilingual: boolean }): Promise<MessageView> =>
    req<MessageView>(`/api/projects/${encodeURIComponent(id)}/export`, postInit(opts)),
  exportLatestUrl: (id: string, ext: string): string =>
    `/api/projects/${encodeURIComponent(id)}/exports/latest?latest=${encodeURIComponent(ext)}`,
  bible: (id: string, volume: number): Promise<{ body: string }> =>
    req(`/api/projects/${encodeURIComponent(id)}/volumes/${volume}/bible`),
  monitor: (id: string, volume?: number): Promise<MonitorDto> =>
    req<MonitorDto>(`/api/projects/${encodeURIComponent(id)}/monitor${volume !== undefined ? `?volume=${volume}` : ""}`),
  clearLog: (id: string): Promise<MessageView> =>
    req<MessageView>(`/api/projects/${encodeURIComponent(id)}/monitor/clear-log`, postInit()),
  qaList: (): Promise<QaListView> => req<QaListView>("/api/qa"),
  qaCase: (id: string, volume: number, chapter: number): Promise<QaCaseView> =>
    req<QaCaseView>(`/api/projects/${encodeURIComponent(id)}/chapters/${volume}/${chapter}/case`),
  approve: (id: string, volume: number, chapter: number): Promise<MessageView> =>
    req<MessageView>(`/api/projects/${encodeURIComponent(id)}/chapters/${volume}/${chapter}/approve`, postInit({})),
  settings: (): Promise<SettingsView> => req<SettingsView>("/api/settings"),
  putAgents: (roles: { role: string; provider: string; model: string; effort: string }[]): Promise<MessageView> =>
    req<MessageView>("/api/settings/agents", jsonInit({ roles })),
  putKey: (field: string, value: string): Promise<KeyResult> =>
    req<KeyResult>("/api/settings/key", jsonInit({ field, value })),
  clearKey: (field: string): Promise<KeyResult> =>
    req<KeyResult>("/api/settings/key/clear", postInit({ field, confirm: true })),
  putServiceTier: (tier: string): Promise<MessageView> =>
    req<MessageView>("/api/settings/service-tier", jsonInit({ tier })),
  putPipeline: (pipeline: PipelineView): Promise<MessageView> =>
    req<MessageView>("/api/settings/pipeline", jsonInit(pipeline)),
  putGeneral: (body: { bilingual_epub: boolean; preferred_language: string }): Promise<MessageView> =>
    req<MessageView>("/api/settings/general", jsonInit(body)),
  catalog: (): Promise<CatalogView[]> => req<CatalogView[]>("/api/settings/catalog"),
  redacted: (): Promise<Record<string, unknown>> => req<Record<string, unknown>>("/api/settings/redacted"),
  doctor: (): Promise<DoctorView> => req<DoctorView>("/api/settings/doctor", postInit()),
  lexicon: (id: string, opts: { vol?: number; file?: string } = {}): Promise<LexiconView> => {
    const params = new URLSearchParams();
    if (opts.vol !== undefined) params.set("vol", String(opts.vol));
    if (opts.file) params.set("file", opts.file);
    const qs = params.toString();
    return req<LexiconView>(`/api/projects/${encodeURIComponent(id)}/lexicon${qs ? `?${qs}` : ""}`);
  },
  putLexicon: (
    id: string,
    opts: { vol?: number; file?: string },
    body: { glossary?: GlossaryRow[]; characters?: CharacterRow[]; style_rules?: string[]; deleted_keys: string[] },
  ): Promise<MessageView> => {
    const params = new URLSearchParams();
    if (opts.vol !== undefined) params.set("vol", String(opts.vol));
    if (opts.file) params.set("file", opts.file);
    return req<MessageView>(`/api/projects/${encodeURIComponent(id)}/lexicon?${params.toString()}`, jsonInit(body));
  },
  putLexiconRaw: (id: string, opts: { vol?: number; file?: string }, body: string): Promise<MessageView> => {
    const params = new URLSearchParams();
    if (opts.vol !== undefined) params.set("vol", String(opts.vol));
    if (opts.file) params.set("file", opts.file);
    return req<MessageView>(`/api/projects/${encodeURIComponent(id)}/lexicon/raw?${params.toString()}`, jsonInit({ body }));
  },
  shelf: (): Promise<ShelfView> => req<ShelfView>("/api/shelf"),
  putShelf: (shelf: string): Promise<ShelfView> => req<ShelfView>("/api/shelf", jsonInit({ shelf })),
  importLoose: async (): Promise<string[]> => (await req<{ files: string[] }>("/api/import/loose")).files,
  importShelf: (filename: string, project?: string): Promise<MessageView> =>
    req<MessageView>("/api/import/shelf", postInit({ filename, project: project || null })),
  importUpload: (name: string, project: string | undefined, file: Blob): Promise<MessageView> => {
    const params = new URLSearchParams({ name });
    if (project) params.set("project", project);
    return req<MessageView>(`/api/import/upload?${params.toString()}`, { method: "POST", body: file });
  },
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
