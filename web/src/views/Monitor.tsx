import { For, Show, createEffect, createMemo, createSignal } from "solid-js";
import type { JSX } from "@solidjs/web";
import { api, subscribeMonitor } from "../api";
import type { DebugSnapshot } from "../api";
import {
  Badge,
  BookIcon,
  Button,
  Disclosure,
  DownloadIcon,
  EmptyState,
  FlowSteps,
  MaterialIcon,
  Notice,
  PageHeader,
  PlayIcon,
  ProgressBar,
  RefreshIcon,
  SegmentedControl,
  SelectInput,
  StatTile,
  StatusBadge,
  StopIcon,
  TranslateIcon,
} from "../components";
import type { BadgeVariant } from "../components";
import { createQuery, createStaticQuery } from "../query";
import {
  cacheSummary,
  chunkPercent,
  filterLogLines,
  filterStructuredLogRows,
  formatCount,
  hasStructuredLogs,
  logSourceLabel,
  parseLogLine,
  pendingFromProgress,
  pipelineFlow,
  stageModelLabel,
  startedAtLabel,
  toCallRows,
  toCallStatRows,
  toFinishedRows,
  toStructuredLogRows,
  toToolRows,
} from "../monitorModel";
import type { LogFilter } from "../monitorModel";
import { volumeLabel } from "../projectModel";
import { progressFraction } from "../overviewModel";

type ConnState = "connecting" | "live" | "closed";

const CONN_META: Record<ConnState, { variant: BadgeVariant; label: string }> = {
  connecting: { variant: "warn", label: "connecting" },
  live: { variant: "ok", label: "live" },
  closed: { variant: "bad", label: "reconnecting" },
};

function updatedLabel(snapshot: DebugSnapshot | undefined): string {
  if (!snapshot || snapshot.generated_ms === 0) return "no producer yet";
  return new Date(snapshot.generated_ms).toLocaleTimeString("en-GB", { hour12: false });
}

function errorText(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

const LOG_FILTERS: { value: string; label: string }[] = [
  { value: "all", label: "All" },
  { value: "pipeline", label: "Pipeline & Chunks" },
  { value: "problems", label: "Warnings & Errors" },
];

const LOG_LEVEL_CHIP_CLASSES: Record<string, string> = {
  error: "border-(--bad-border) bg-(--bad-subtle) text-(--bad)",
  warn: "border-(--warn-border) bg-(--warn-subtle) text-(--warn)",
  info: "border-(--border) bg-(--surface) text-(--muted)",
};

const FLOW_ICONS: Record<string, "sync" | "translate" | "fact-check" | "check-circle" | "layers"> = {
  prepass: "layers",
  presync: "sync",
  translation: "translate",
  review: "fact-check",
  commit: "check-circle",
};

export function Monitor(props: { projectId?: string }): JSX.Element {
  // ---------------------------------------------------------- SSE telemetry ---
  const [snapshot, setSnapshot] = createSignal<DebugSnapshot | undefined>(undefined);
  const [conn, setConn] = createSignal<ConnState>("connecting");
  createEffect(
    () => 0,
    () =>
      subscribeMonitor({
        onSnapshot: (next) => {
          setSnapshot(() => next);
        },
        onOpen: () => setConn("live"),
        onError: () => setConn("closed"),
      }),
  );
  const rows = createMemo(() => {
    const snap = snapshot();
    return snap ? toCallRows(snap) : [];
  });
  const cache = createMemo(() => {
    const snap = snapshot();
    return snap ? cacheSummary(snap) : null;
  });
  const finishedRows = createMemo(() => {
    const snap = snapshot();
    return snap ? toFinishedRows(snap) : [];
  });
  const callStatRows = createMemo(() => {
    const snap = snapshot();
    return snap ? toCallStatRows(snap) : [];
  });
  const toolRows = createMemo(() => {
    const snap = snapshot();
    return snap ? toToolRows(snap) : [];
  });
  const connMeta = () => CONN_META[conn()];

  // ------------------------------------------------------- project monitor ---
  const [projects, projectsState] = createStaticQuery(() => api.projects());
  const [selectedId, setSelectedId] = createSignal<string>("");
  const [volumeNumber, setVolumeNumber] = createSignal<number | undefined>(undefined);
  const [logFilter, setLogFilter] = createSignal<LogFilter>("all");
  const [busy, setBusy] = createSignal(false);
  const [notice, setNotice] = createSignal<string | undefined>(undefined);
  const [wasRunning, setWasRunning] = createSignal(false);
  createEffect(
    () => projects(),
    (list) => {
      if (!list || list.length === 0) return;
      const current = selectedId();
      if (props.projectId && list.some((p) => p.id === props.projectId) && current !== props.projectId) {
        setSelectedId(props.projectId);
      } else if (!current || !list.some((p) => p.id === current)) {
        setSelectedId(list[0].id);
      }
    },
  );

  const [overview] = createQuery(
    () => selectedId(),
    (id) => (id ? api.overview(id) : Promise.reject(new Error("No project selected"))),
  );
  const volumes = createMemo(() => overview()?.volumes ?? []);
  const effectiveVolume = createMemo(() => {
    const vols = volumes();
    if (vols.length === 0) return undefined;
    return vols.some((v) => v.number === volumeNumber()) ? volumeNumber() : vols[0].number;
  });

  const [monitor, monitorState] = createQuery(
    () => [selectedId(), effectiveVolume()] as const,
    ([id, vol]) => (id ? api.monitor(id, vol) : Promise.reject(new Error("No project selected"))),
  );

  // Poll every 2 s only while a run is live; remember the transition.
  createEffect(
    () => monitor()?.run.running ?? false,
    (running) => {
      if (running) {
        setWasRunning(true);
        const timer = setInterval(() => monitorState.refetch(), 2000);
        return () => clearInterval(timer);
      }
      if (wasRunning()) setWasRunning(false);
    },
  );
  const runFinished = createMemo(() => wasRunning() && monitor() !== undefined && !monitor()?.run.running);

  const checkpointVol = createMemo(() => monitor()?.checkpoint?.vol);
  const runStarted = createMemo(() => startedAtLabel(monitor()?.run.started_at));
  const workerMismatch = createMemo(
    () => checkpointVol() !== undefined && effectiveVolume() !== undefined && checkpointVol() !== effectiveVolume(),
  );

  const structuredLogs = createMemo(() => {
    const snap = snapshot();
    return hasStructuredLogs(snap) ? snap?.recent_logs ?? [] : [];
  });
  const logRows = createMemo(() => {
    if (structuredLogs().length > 0) return filterStructuredLogRows(toStructuredLogRows(structuredLogs()), logFilter());
    return filterLogLines(monitor()?.logs ?? [], logFilter()).map(parseLogLine);
  });
  const checkpointJson = createMemo(() => {
    const cp = monitor()?.checkpoint;
    return cp ? JSON.stringify(cp, null, 2) : undefined;
  });

  const act = async (action: () => Promise<{ message: string }>) => {
    setBusy(true);
    setNotice(undefined);
    try {
      const res = await action();
      setNotice(res.message);
      monitorState.refetch();
      projectsState.refetch();
    } catch (err) {
      setNotice(errorText(err));
    } finally {
      setBusy(false);
    }
  };

  const downloadLogs = () => {
    const text = (monitor()?.logs ?? []).join("\n");
    const url = URL.createObjectURL(new Blob([text], { type: "text/plain" }));
    const a = document.createElement("a");
    a.href = url;
    a.download = `shoya-${selectedId()}.log`;
    a.click();
    URL.revokeObjectURL(url);
  };

  const running = () => monitor()?.run.running ?? false;

  return (
    <div>
      <PageHeader
        title="Monitor"
        subtitle="Live run state, pipeline, preview and logs — plus the SSE call telemetry below."
        actions={
          <Button
            variant="secondary"
            size="sm"
            onClick={() => {
              monitorState.refetch();
              projectsState.refetch();
            }}
          >
            <RefreshIcon size={14} /> Refresh
          </Button>
        }
      />

      <Show
        when={(projects() ?? []).length > 0}
        fallback={
          <div class="mt-6">
            <Show when={!projectsState.loading()} fallback={<p class="text-[14px] text-(--muted)">Loading projects…</p>}>
              <EmptyState
                icon={<BookIcon size={28} />}
                title="No projects"
                detail="No projects found — import a book on the Overview page first."
              />
            </Show>
          </div>
        }
      >
        <div class="mt-5 flex flex-wrap items-end gap-3">
          <label class="flex w-full max-w-[220px] flex-col gap-1.5">
            <span class="text-[12px] font-medium text-(--fg-secondary)">Volume</span>
            <SelectInput
              class="w-full max-w-[220px]"
              value={String(effectiveVolume() ?? "")}
              onChange={(e) => setVolumeNumber(Number(e.currentTarget.value))}
              aria-label="Volume"
            >
              <For each={volumes()}>{(v) => <option value={v.number}>{volumeLabel(v)}</option>}</For>
            </SelectInput>
          </label>
        </div>

        <Show when={notice()}>
          {(msg) => (
            <div class="mt-5">
              <Notice message={msg()} tone={msg().includes("409") || msg().toLowerCase().includes("error") ? "bad" : "ok"} />
            </div>
          )}
        </Show>
        <Show when={runFinished()}>
          <div class="mt-5">
            <Notice message="Run finished — Back to idle view" tone="ok" />
          </div>
        </Show>
        <Show when={monitorState.error()}>
          {(msg) => (
            <div class="mt-5">
              <Notice
                message={`Could not load monitor data: ${msg()}`}
                tone="bad"
                action={
                  <Button variant="secondary" size="sm" onClick={() => monitorState.refetch()}>
                    Retry
                  </Button>
                }
              />
            </div>
          )}
        </Show>

        <Show when={monitor()} fallback={<p class="mt-6 text-[14px] text-(--muted)">Loading monitor…</p>}>
          {(dto) => (
            <>
              {/* Status hero */}
              <section class="mt-5 rounded-(--radius-md) border border-(--border) bg-(--surface) px-5 py-4 shadow-(--shadow-sm)">
                <div class="flex flex-wrap items-center gap-3">
                  <StatusBadge status={running() ? "running" : "idle"} />
                  <span class="text-[15px] font-medium text-(--fg)">
                    {running()
                      ? `pid ${dto().run.pid ?? "—"} · via ${dto().run.via ?? "—"}${dto().run.mode ? ` · ${dto().run.mode}` : ""}${runStarted() ? ` · started ${runStarted()}` : ""}`
                      : "no live run"}
                  </span>
                  <span class="num ml-auto text-[12.5px] text-(--muted)">
                    {running() ? "Live · auto-refresh 2 s" : "Idle · no background polling"}
                  </span>
                </div>
                <p class="m-0 mt-1.5 text-[13.5px] text-(--muted)">
                  {overview()?.title ?? selectedId()} · Vol {effectiveVolume() ?? "—"}
                  {dto().diagnostics.runtime_secs !== undefined && running()
                    ? ` · running for ${Math.round(dto().diagnostics.runtime_secs ?? 0)} s`
                    : ""}
                </p>
                <Show when={workerMismatch()}>
                  <p class="m-0 mt-1.5 text-[13.5px] text-(--warn)">Worker is on vol {checkpointVol()}</p>
                </Show>
                <div class="mt-3.5 flex flex-wrap items-center gap-2">
                  <Button
                    variant="primary"
                    disabled={running() || busy()}
                    onClick={() => void act(() => api.run(selectedId(), { volume: effectiveVolume() }))}
                  >
                    <PlayIcon size={15} /> Start / Resume
                  </Button>
                  <Button variant="danger" disabled={!running() || busy()} onClick={() => void act(() => api.stop(selectedId()))}>
                    <StopIcon size={14} /> Stop
                  </Button>
                </div>
              </section>

              {/* Pipeline flow: stations from producer stage evidence
                  (stages[] + presync_active); no snapshot = all unknown. */}
              <section class="mt-4 rounded-(--radius-lg) border border-(--border) bg-(--surface) px-6 py-5 shadow-(--shadow-sm)">
                <div class="flex flex-wrap items-center justify-between gap-2">
                  <h2 class="m-0 text-[15px] font-semibold text-(--fg)">Pipeline</h2>
                  <Show when={dto().pipeline.workers !== null && dto().pipeline.workers !== undefined}>
                    <Badge variant="neutral" class="num">{dto().pipeline.workers} workers</Badge>
                  </Show>
                </div>
                <div class="mt-4">
                  <FlowSteps
                    steps={pipelineFlow({
                      stages: dto().pipeline.stages,
                      stageEvidence: snapshot()?.stages ?? [],
                      hasEvidence: (snapshot()?.generated_ms ?? 0) > 0,
                      presyncActive: snapshot()?.presync_active ?? false,
                    }).map((step) => ({
                      ...step,
                      icon: <MaterialIcon name={FLOW_ICONS[step.key]} size={17} />,
                    }))}
                  />
                </div>
                <p
                  class="m-0 mt-4 truncate border-t border-(--border) pt-3 text-[11.5px] text-(--muted)"
                  title={dto().pipeline.stages.map((s) => `${s.role} (${stageModelLabel(s.role, s.model)})`).join(" → ")}
                >
                  Configured stages:{" "}
                  <For each={dto().pipeline.stages}>
                    {(stage, index) => (
                      <span class="num">
                        {index() > 0 ? " → " : ""}
                        {stage.role} ({stageModelLabel(stage.role, stage.model)})
                      </span>
                    )}
                  </For>
                </p>
              </section>

              <div class="mt-4 grid gap-4 lg:grid-cols-2">
                {/* Current state */}
                <section class="rounded-(--radius-lg) border border-(--border) bg-(--surface) px-6 py-5 shadow-(--shadow-sm)">
                  <div class="flex flex-wrap items-center gap-2">
                    <h2 class="m-0 text-[15px] font-semibold text-(--fg)">Current state</h2>
                    <Badge variant="neutral">On disk</Badge>
                  </div>
                  <p class="m-0 mt-1 text-[12.5px] text-(--muted)">
                    Latest translated chapter in this volume — file state, not the live run.
                  </p>
                  <Show
                    when={dto().current.chapter !== null}
                    fallback={<p class="m-0 mt-2 text-[13.5px] text-(--muted)">No translated chapter in this volume yet.</p>}
                  >
                    <p class="m-0 mt-2.5 text-[17px] font-semibold text-(--fg)">
                      Chapter {dto().current.chapter}
                      <Show when={dto().current.title}>
                        {" "}
                        <span class="text-[14px] font-normal text-(--fg-secondary)">— {dto().current.title}</span>
                      </Show>
                    </p>
                    <Show when={dto().current.chunk_total > 0}>
                      <div class="mt-3">
                        <div class="flex items-baseline justify-between gap-3">
                          <span class="text-[12.5px] font-medium text-(--fg-secondary)">Chunks</span>
                          <span class="num text-[12.5px] text-(--muted)">
                            {dto().current.chunk_done}/{dto().current.chunk_total} ·{" "}
                            {chunkPercent(dto().current.chunk_done, dto().current.chunk_total)}%
                          </span>
                        </div>
                        <div class="mt-1.5">
                          <ProgressBar
                            height="sm"
                            fraction={dto().current.chunk_done / dto().current.chunk_total}
                            label={`Chunks ${dto().current.chunk_done}/${dto().current.chunk_total} · ${chunkPercent(dto().current.chunk_done, dto().current.chunk_total)}%`}
                          />
                        </div>
                      </div>
                    </Show>
                  </Show>
                  <Show when={dto().volume_progress}>
                    {(vp) => (
                      <div class="mt-4">
                        <div class="flex items-baseline justify-between gap-3">
                          <span class="text-[12.5px] font-medium text-(--fg-secondary)">Chapters</span>
                          <span class="num text-[12.5px] text-(--muted)">
                            {vp().done}/{vp().total} · {chunkPercent(vp().done, vp().total)}%
                          </span>
                        </div>
                        <div class="mt-1.5">
                          <ProgressBar
                            height="sm"
                            fraction={progressFraction({ status: "", done: vp().done, total: vp().total })}
                            label={`Chapters ${vp().done}/${vp().total} · ${chunkPercent(vp().done, vp().total)}%`}
                          />
                        </div>
                        <p class="num m-0 mt-1.5 text-[13px] text-(--muted)">
                          {vp().needs_review} needs review · {pendingFromProgress(vp())} pending
                        </p>
                      </div>
                    )}
                  </Show>
                </section>

                {/* Live preview */}
                <section class="rounded-(--radius-lg) border border-(--border) bg-(--surface) px-6 py-5 shadow-(--shadow-sm)">
                  <h2 class="m-0 text-[15px] font-semibold text-(--fg)">Live preview</h2>
                  <Show
                    when={dto().preview.body}
                    fallback={<p class="m-0 mt-2 text-[13.5px] text-(--muted)">No translated preview yet.</p>}
                  >
                    <h3 class="m-0 mt-2.5 text-[17px] font-semibold text-(--fg)">{dto().preview.heading}</h3>
                    <div class="mt-2 max-h-[380px] overflow-y-auto whitespace-pre-wrap text-[14.5px] leading-[1.7] text-(--fg-secondary)">
                      {dto().preview.body}
                    </div>
                  </Show>
                </section>
              </div>

              {/* Logs */}
              <section class="mt-4 rounded-(--radius-lg) border border-(--border) bg-(--surface) px-6 py-5 shadow-(--shadow-sm)">
                <div class="flex flex-wrap items-center justify-between gap-3">
                  <h2 class="m-0 inline-flex items-center gap-2 text-[15px] font-semibold text-(--fg)">
                    Logs
                    <Badge variant="neutral" class="num">{logRows().length} lines</Badge>
                  </h2>
                  <div class="flex flex-wrap items-center gap-2">
                    <Button variant="ghost" size="sm" onClick={downloadLogs}>
                      <DownloadIcon size={14} /> Download log
                    </Button>
                    <Button
                      variant="ghost"
                      size="sm"
                      disabled={busy()}
                      onClick={() => void act(() => api.clearLog(selectedId()))}
                      title="Clear the runner log (blocked with 409 while a run is live)"
                    >
                      Clear runner log
                    </Button>
                  </div>
                </div>
                <p class="m-0 mt-1.5 text-[12px] text-(--muted)">{logSourceLabel(structuredLogs().length > 0)}</p>
                <div class="mt-3">
                  <SegmentedControl
                    items={LOG_FILTERS}
                    value={logFilter()}
                    ariaLabel="Log filter"
                    onChange={(v) => setLogFilter(v as LogFilter)}
                  />
                </div>
                <Show
                  when={logRows().length > 0}
                  fallback={<p class="m-0 mt-3 text-[13.5px] text-(--muted)">No log lines for this filter.</p>}
                >
                  <div class="mt-3 max-h-[340px] overflow-auto rounded-(--radius-md) border border-(--border) bg-(--surface-subtle)">
                    <For each={logRows()}>
                      {(parts) => {
                        return (
                          <div class="flex items-baseline gap-2.5 border-b border-(--border) px-3 py-1 last:border-b-0">
                            <span
                              class={[
                                "num w-12 shrink-0 rounded-(--radius-xs) border px-1 py-px text-center text-[10px] font-semibold uppercase tracking-[0.06em]",
                                LOG_LEVEL_CHIP_CLASSES[parts.level] ?? "",
                              ].join(" ")}
                            >
                              {parts.level}
                            </span>
                            <Show when={parts.stamp}>
                              <span class="num hidden shrink-0 text-[11px] text-(--muted) sm:inline">{parts.stamp}</span>
                            </Show>
                            <Show when={parts.source}>
                              <span class="shrink-0 text-[11.5px] font-medium text-(--muted)">{parts.source}:</span>
                            </Show>
                            <span class="min-w-0 flex-1 whitespace-pre-wrap [overflow-wrap:anywhere] text-[12px] leading-[1.5] text-(--fg-secondary)">{parts.text}</span>
                          </div>
                        );
                      }}
                    </For>
                  </div>
                </Show>
              </section>

              {/* Diagnostics */}
              <Disclosure
                label="Diagnostics"
                class="mt-4 rounded-(--radius-lg) border border-(--border) bg-(--surface) px-5 py-4 shadow-(--shadow-sm)"
              >
                <div class="flex flex-col gap-3">
                  <div class="grid gap-1.5 text-[13px]">
                    {(
                      [
                        ["Lock path", dto().diagnostics.lock_path],
                        ["Runner log", dto().diagnostics.runner_log_path],
                        ["Debug log", dto().diagnostics.debug_log_path],
                      ] as const
                    ).map(([label, value]) => (
                      <div class="flex flex-wrap gap-2">
                        <span class="w-[110px] shrink-0 text-(--muted)">{label}</span>
                        <span class="num break-all text-(--fg-secondary)">{value}</span>
                      </div>
                    ))}
                  </div>
                  <Show when={dto().checkpoint?.whole_project}>
                    <p class="m-0 text-[13px] text-(--muted)">
                      Whole-project run — the checkpoint below is the in-flight segment (vol {dto().checkpoint?.vol} ·{" "}
                      {dto().checkpoint?.chapters.length} chapters); on resume the queue is recomputed across volumes.
                    </p>
                  </Show>
                  <Show when={checkpointJson()} fallback={<p class="m-0 text-[13px] text-(--muted)">No session checkpoint.</p>}>
                    <div>
                      <p class="m-0 mb-1.5 text-[12px] font-medium text-(--fg-secondary)">Session checkpoint</p>
                      <pre class="num m-0 max-h-[260px] overflow-auto rounded-(--radius-sm) border border-(--border) bg-(--surface-subtle) px-3.5 py-3 text-[11.5px] leading-[1.55] whitespace-pre text-(--fg-secondary)">
                        {checkpointJson()}
                      </pre>
                    </div>
                  </Show>
                </div>
              </Disclosure>
            </>
          )}
        </Show>
      </Show>

      {/* ------------------------------------------------ SSE telemetry (MVP) --- */}
      <section class="mt-8 rounded-(--radius-lg) border border-(--border) bg-(--surface) px-6 py-5 shadow-(--shadow-sm)">
        <div class="flex flex-wrap items-end justify-between gap-4">
          <div>
            <h2 class="m-0 text-[18px] font-semibold tracking-[-0.01em] text-(--fg)">Call telemetry</h2>
            <p class="m-0 mt-1 text-[13px] text-(--muted)">
              Debug-bus snapshot stream (SSE, server polls 500 ms) — read-only.
            </p>
          </div>
          <div class="flex flex-wrap items-center gap-2 rounded-(--radius-md) border border-(--border) bg-(--surface-subtle) px-3 py-2">
            <Badge variant={connMeta().variant}>{connMeta().label}</Badge>
            <Show when={snapshot()}>
              {(snap) => (
                <>
                  {snap().presync_active ? (
                    <Badge variant="warn">presync active</Badge>
                  ) : (
                    <Badge variant={snap().run_active ? "accent" : "neutral"}>
                      {snap().run_active ? "run active" : "idle"}
                    </Badge>
                  )}
                  <span class="num text-[12.5px] text-(--muted)">
                    pid {snap().pid > 0 ? snap().pid : "-"} · dropped {formatCount(snap().dropped_lines)} · updated{" "}
                    {updatedLabel(snap())}
                  </span>
                </>
              )}
            </Show>
          </div>
        </div>

        <span class="sr-only" aria-live="polite">
          {connMeta().label}
        </span>

        <section class="mt-6">
          <h3 class="m-0 text-[15px] font-semibold text-(--fg)">Active calls</h3>
          <Show
            when={rows().length > 0}
            fallback={
              <div class="mt-3">
                <EmptyState
                  icon={<TranslateIcon size={24} />}
                  title={snapshot() ? "No active calls" : "Waiting for snapshot"}
                  detail={
                    snapshot()
                      ? "The stream is live, nothing is in flight."
                      : "Waiting for the first snapshot from the server…"
                  }
                />
              </div>
            }
          >
            <div class="mt-3 grid gap-3 md:grid-cols-2 xl:grid-cols-3">
              <For each={rows()}>
                {(row) => (
                  <section class="rounded-(--radius-lg) border border-(--border) bg-(--surface) px-4 py-3.5 shadow-(--shadow-sm)">
                    <div class="flex flex-wrap items-center gap-2">
                      <Badge variant="accent">{row.phase}</Badge>
                      <span class="num ml-auto text-[12.5px] text-(--muted)">{row.context}</span>
                    </div>
                    <p class="m-0 mt-2 truncate text-[13.5px] text-(--fg)" title={`${row.model} · ${row.provider}`}>
                      {row.model} <span class="text-(--muted)">· {row.provider}</span>
                    </p>
                    <ProgressBar fraction={null} height="sm" label={`Call in flight since ${row.elapsed}`} class="mt-3" />
                    <div class="mt-3 grid grid-cols-4 gap-2 border-t border-(--border) pt-2.5">
                      <div>
                        <div class="text-[10.5px] font-medium uppercase tracking-[0.06em] text-(--muted)">Elapsed</div>
                        <div class="num text-[13.5px] font-medium text-(--fg)">{row.elapsed}</div>
                      </div>
                      <div>
                        <div class="text-[10.5px] font-medium uppercase tracking-[0.06em] text-(--muted)">TTFT</div>
                        <div class="num text-[13.5px] text-(--fg-secondary)">{row.ttft}</div>
                      </div>
                      <div>
                        <div class="text-[10.5px] font-medium uppercase tracking-[0.06em] text-(--muted)">Streamed</div>
                        <div class="num text-[13.5px] text-(--fg-secondary)">{row.streamChars}</div>
                      </div>
                      <div>
                        <div class="text-[10.5px] font-medium uppercase tracking-[0.06em] text-(--muted)">Tok/s</div>
                        <div class="num text-[13.5px] text-(--fg-secondary)">{row.estTokS}</div>
                      </div>
                    </div>
                  </section>
                )}
              </For>
            </div>
          </Show>
        </section>

        <Show when={toolRows().length > 0}>
          <section class="mt-6">
            <h3 class="m-0 text-[15px] font-semibold text-(--fg)">Active tools</h3>
            <div class="mt-3 flex flex-wrap gap-2">
              <For each={toolRows()}>
                {(tool) => (
                  <span class="inline-flex items-center gap-2 rounded-(--radius-md) border border-(--border) bg-(--surface-subtle) px-3 py-1.5">
                    <Badge variant="accent">{tool.name}</Badge>
                    <span class="num text-[12px] text-(--muted)">
                      {tool.context} · {tool.elapsed}
                    </span>
                  </span>
                )}
              </For>
            </div>
          </section>
        </Show>

        <section class="mt-8">
          <h3 class="m-0 inline-flex items-center gap-2 text-[15px] font-semibold text-(--fg)">
            Recent calls
            <Badge variant="neutral" class="num">{finishedRows().length}</Badge>
          </h3>
          <Show
            when={finishedRows().length > 0}
            fallback={<p class="m-0 mt-3 text-[13.5px] text-(--muted)">No finished calls yet this session.</p>}
          >
            <div class="mt-3 max-h-[340px] overflow-auto rounded-(--radius-md) border border-(--border)">
              <table class="w-full border-collapse">
                <thead>
                  <tr class="bg-(--surface-subtle) text-left">
                    <th class="px-3 py-2 text-[11px] font-semibold uppercase tracking-[0.07em] text-(--muted)">Status</th>
                    <th class="px-3 py-2 text-[11px] font-semibold uppercase tracking-[0.07em] text-(--muted)">Agent / model</th>
                    <th class="px-3 py-2 text-[11px] font-semibold uppercase tracking-[0.07em] text-(--muted)">Context</th>
                    <th class="px-3 py-2 text-[11px] font-semibold uppercase tracking-[0.07em] text-(--muted) text-right">Duration</th>
                    <th class="px-3 py-2 text-[11px] font-semibold uppercase tracking-[0.07em] text-(--muted) text-right">TTFT</th>
                    <th class="px-3 py-2 text-[11px] font-semibold uppercase tracking-[0.07em] text-(--muted) text-right">Tok/s</th>
                    <th class="px-3 py-2 text-[11px] font-semibold uppercase tracking-[0.07em] text-(--muted) text-right">Tokens</th>
                    <th class="px-3 py-2 text-[11px] font-semibold uppercase tracking-[0.07em] text-(--muted) text-right">Cost</th>
                  </tr>
                </thead>
                <tbody>
                  <For each={finishedRows()}>
                    {(row) => (
                      <tr class="border-b border-(--border) last:border-b-0" title={row.error ?? undefined}>
                        <td class="px-3 py-2 whitespace-nowrap">
                          <Badge variant={row.ok ? "ok" : "bad"}>{row.ok ? "ok" : "error"}</Badge>
                        </td>
                        <td class="px-3 py-2">
                          <span class="block truncate text-[13px] text-(--fg)" title={`${row.model} · ${row.provider}`}>
                            {row.phase} · {row.model}
                          </span>
                          <Show when={!row.ok && row.error}>
                            <span class="block truncate text-[11px] text-(--bad)">{row.error}</span>
                          </Show>
                        </td>
                        <td class="num px-3 py-2 text-[12.5px] whitespace-nowrap text-(--muted)">{row.context}</td>
                        <td class="num px-3 py-2 text-right text-[13px] text-(--fg-secondary)">{row.duration}</td>
                        <td class="num px-3 py-2 text-right text-[13px] text-(--fg-secondary)">{row.ttft}</td>
                        <td class="num px-3 py-2 text-right text-[13px] text-(--fg-secondary)">{row.tokS}</td>
                        <td class="num px-3 py-2 text-right text-[13px] text-(--fg-secondary)">{row.tokens}</td>
                        <td class="num px-3 py-2 text-right text-[13px] text-(--fg-secondary)">{row.cost}</td>
                      </tr>
                    )}
                  </For>
                </tbody>
              </table>
            </div>
          </Show>
        </section>

        <Show when={callStatRows().length > 0}>
          <section class="mt-8">
            <h3 class="m-0 inline-flex items-center gap-2 text-[15px] font-semibold text-(--fg)">
              Call stats
              <Badge variant="neutral" class="num">{callStatRows().length}</Badge>
            </h3>
            <p class="m-0 mt-1 text-[13px] text-(--muted)">Session aggregates per agent + model — exact finished-call numbers.</p>
            <div class="mt-3 overflow-x-auto rounded-(--radius-md) border border-(--border)">
              <table class="w-full border-collapse">
                <thead>
                  <tr class="bg-(--surface-subtle) text-left">
                    <th class="px-3 py-2 text-[11px] font-semibold uppercase tracking-[0.07em] text-(--muted)">Agent</th>
                    <th class="px-3 py-2 text-[11px] font-semibold uppercase tracking-[0.07em] text-(--muted)">Model</th>
                    <th class="px-3 py-2 text-[11px] font-semibold uppercase tracking-[0.07em] text-(--muted) text-right">Calls</th>
                    <th class="px-3 py-2 text-[11px] font-semibold uppercase tracking-[0.07em] text-(--muted) text-right">Failures</th>
                    <th class="px-3 py-2 text-[11px] font-semibold uppercase tracking-[0.07em] text-(--muted) text-right">Ø duration</th>
                    <th class="px-3 py-2 text-[11px] font-semibold uppercase tracking-[0.07em] text-(--muted) text-right">Ø TTFT</th>
                    <th class="px-3 py-2 text-[11px] font-semibold uppercase tracking-[0.07em] text-(--muted) text-right">Tok/s</th>
                    <th class="px-3 py-2 text-[11px] font-semibold uppercase tracking-[0.07em] text-(--muted) text-right">Cost</th>
                  </tr>
                </thead>
                <tbody>
                  <For each={callStatRows()}>
                    {(row) => (
                      <tr class="border-b border-(--border) last:border-b-0">
                        <td class="px-3 py-2 text-[13px] font-medium whitespace-nowrap text-(--fg)">{row.agent}</td>
                        <td class="px-3 py-2 text-[13px] whitespace-nowrap text-(--fg-secondary)" title={row.model}>{row.model}</td>
                        <td class="num px-3 py-2 text-right text-[13px] text-(--fg-secondary)">{row.calls}</td>
                        <td class={`num px-3 py-2 text-right text-[13px] ${row.hasFailures ? "font-medium text-(--bad)" : "text-(--muted)"}`}>{row.failures}</td>
                        <td class="num px-3 py-2 text-right text-[13px] text-(--fg-secondary)">{row.avgDuration}</td>
                        <td class="num px-3 py-2 text-right text-[13px] text-(--fg-secondary)">{row.avgTtft}</td>
                        <td class="num px-3 py-2 text-right text-[13px] text-(--fg-secondary)">{row.tokS}</td>
                        <td class="num px-3 py-2 text-right text-[13px] text-(--fg-secondary)">{row.cost}</td>
                      </tr>
                    )}
                  </For>
                </tbody>
              </table>
            </div>
          </section>
        </Show>

        <Show when={cache()}>
          {(summary) => (
            <section class="mt-8">
              <h3 class="m-0 text-[16px] font-semibold text-(--fg)">Prompt cache</h3>
              <div class="mt-3 grid grid-cols-1 sm:grid-cols-3 gap-2.5 max-w-[640px]">
                <StatTile label="Prompt tokens" value={summary().promptTokens} />
                <StatTile label="Cached tokens" value={summary().cachedTokens} />
                <StatTile label="Hit rate" value={summary().hitRate} />
              </div>
              <div class="mt-3 max-w-[640px]">
                <ProgressBar
                  fraction={summary().hitRateFraction}
                  tone="ok"
                  label={`Hit rate ${summary().hitRate} of prompt tokens`}
                />
              </div>
            </section>
          )}
        </Show>

        <p class="m-0 mt-6 inline-flex items-center gap-2 border-t border-(--border) pt-4 text-[12.5px] text-(--muted)">
          <TranslateIcon size={14} /> Polling runs only while a translation is live; the SSE stream above stays connected.
        </p>
      </section>
    </div>
  );
}
