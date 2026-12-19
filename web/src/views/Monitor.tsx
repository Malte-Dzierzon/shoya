import { For, Show, createEffect, createMemo, createSignal } from "solid-js";
import type { JSX } from "@solidjs/web";
import { api, subscribeMonitor } from "../api";
import type { DebugSnapshot } from "../api";
import {
  Badge,
  BookIcon,
  Button,
  ChevronRightIcon,
  DownloadIcon,
  EmptyState,
  MetaPills,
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
  formatCount,
  pendingFromProgress,
  stageModelLabel,
  toCallRows,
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

export function Monitor(props: { initialId?: string }): JSX.Element {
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
      if (props.initialId && list.some((p) => p.id === props.initialId) && current !== props.initialId) {
        setSelectedId(props.initialId);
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

  const checkpointVol = createMemo(() => {
    const vol = monitor()?.checkpoint?.["vol"];
    return typeof vol === "number" ? vol : undefined;
  });
  const workerMismatch = createMemo(
    () => checkpointVol() !== undefined && effectiveVolume() !== undefined && checkpointVol() !== effectiveVolume(),
  );

  const filteredLogs = createMemo(() => filterLogLines(monitor()?.logs ?? [], logFilter()));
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
          <label class="flex flex-col gap-1.5">
            <span class="text-[12px] font-medium text-(--fg-secondary)">Project</span>
            <SelectInput
              class="w-[min(360px,86vw)]"
              value={selectedId()}
              onChange={(e) => {
                setSelectedId(e.currentTarget.value);
                setVolumeNumber(undefined);
              }}
              aria-label="Project"
            >
              <For each={projects() ?? []}>
                {(p) => (
                  <option value={p.id}>
                    {p.title} ({p.id})
                  </option>
                )}
              </For>
            </SelectInput>
          </label>
          <label class="flex flex-col gap-1.5">
            <span class="text-[12px] font-medium text-(--fg-secondary)">Volume</span>
            <SelectInput
              class="w-[220px]"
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
                      ? `pid ${dto().run.pid ?? "—"} · via ${dto().run.via ?? "—"}`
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

              <div class="mt-4 grid gap-4 lg:grid-cols-2">
                {/* Current state */}
                <section class="rounded-(--radius-md) border border-(--border) bg-(--surface) px-5 py-4 shadow-(--shadow-sm)">
                  <h2 class="m-0 text-[15px] font-semibold text-(--fg)">Current state</h2>
                  <Show
                    when={dto().current.chapter !== null}
                    fallback={<p class="m-0 mt-2 text-[13.5px] text-(--muted)">No active chapter in this volume yet.</p>}
                  >
                    <p class="m-0 mt-2 text-[14.5px] font-medium text-(--fg)">
                      Chapter {dto().current.chapter}
                      <Show when={dto().current.title}>
                        {" "}
                        <span class="font-normal text-(--fg-secondary)">— {dto().current.title}</span>
                      </Show>
                    </p>
                    <p class="num m-0 mt-1 text-[13px] text-(--muted)">
                      chunks {dto().current.chunk_done}/{dto().current.chunk_total} ·{" "}
                      {chunkPercent(dto().current.chunk_done, dto().current.chunk_total)}%
                    </p>
                  </Show>
                  <Show when={dto().volume_progress}>
                    {(vp) => (
                      <div class="mt-3">
                        <ProgressBar
                          fraction={progressFraction({ status: "", done: vp().done, total: vp().total })}
                          label={`${vp().done}/${vp().total} chapters done`}
                        />
                        <p class="num m-0 mt-1.5 text-[13px] text-(--muted)">
                          {vp().needs_review} needs review · {pendingFromProgress(vp())} pending
                        </p>
                      </div>
                    )}
                  </Show>
                </section>

                {/* Pipeline */}
                <section class="rounded-(--radius-md) border border-(--border) bg-(--surface) px-5 py-4 shadow-(--shadow-sm)">
                  <h2 class="m-0 text-[15px] font-semibold text-(--fg)">Pipeline</h2>
                  <div class="mt-3 flex flex-wrap items-center gap-1.5">
                    <For each={dto().pipeline.stages}>
                      {(stage, index) => (
                        <>
                          <Show when={index() > 0}>
                            <ChevronRightIcon size={14} class="text-(--muted) shrink-0" />
                          </Show>
                          <span class="inline-flex items-center gap-1.5 rounded-(--radius-sm) border border-(--border) bg-(--surface-subtle) px-2.5 py-1 text-[12.5px]">
                            <span class="font-medium text-(--fg)">{stage.role}</span>
                            <span class="num text-(--muted)">{stageModelLabel(stage.role, stage.model)}</span>
                          </span>
                        </>
                      )}
                    </For>
                  </div>
                  <Show when={dto().pipeline.workers !== null && dto().pipeline.workers !== undefined}>
                    <p class="num m-0 mt-2.5 text-[13px] text-(--muted)">{dto().pipeline.workers} workers</p>
                  </Show>
                </section>
              </div>

              {/* Live preview */}
              <section class="mt-4 rounded-(--radius-md) border border-(--border) bg-(--surface) px-5 py-4 shadow-(--shadow-sm)">
                <h2 class="m-0 text-[15px] font-semibold text-(--fg)">Live preview</h2>
                <Show
                  when={dto().preview.body}
                  fallback={<p class="m-0 mt-2 text-[13.5px] text-(--muted)">No translated preview yet.</p>}
                >
                  <h3 class="m-0 mt-2.5 text-[16px] font-semibold text-(--fg)">{dto().preview.heading}</h3>
                  <div class="mt-2 max-h-[320px] overflow-y-auto whitespace-pre-wrap text-[14px] leading-[1.65] text-(--fg-secondary)">
                    {dto().preview.body}
                  </div>
                </Show>
              </section>

              {/* Logs */}
              <section class="mt-4 rounded-(--radius-md) border border-(--border) bg-(--surface) px-5 py-4 shadow-(--shadow-sm)">
                <div class="flex flex-wrap items-center justify-between gap-3">
                  <h2 class="m-0 text-[15px] font-semibold text-(--fg)">Logs</h2>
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
                <div class="mt-3">
                  <SegmentedControl
                    items={LOG_FILTERS}
                    value={logFilter()}
                    ariaLabel="Log filter"
                    onChange={(v) => setLogFilter(v as LogFilter)}
                  />
                </div>
                <Show
                  when={filteredLogs().length > 0}
                  fallback={<p class="m-0 mt-3 text-[13.5px] text-(--muted)">No log lines for this filter.</p>}
                >
                  <pre class="num m-0 mt-3 max-h-[340px] overflow-auto rounded-(--radius-sm) border border-(--border) bg-(--surface-subtle) px-3.5 py-3 text-[12px] leading-[1.6] whitespace-pre-wrap break-all text-(--fg-secondary)">
                    {filteredLogs().join("\n")}
                  </pre>
                </Show>
              </section>

              {/* Diagnostics */}
              <details class="mt-4 rounded-(--radius-md) border border-(--border) bg-(--surface) px-5 py-3.5 shadow-(--shadow-sm)">
                <summary class="cursor-pointer text-[14px] font-medium text-(--fg-secondary) list-none">
                  Diagnostics
                </summary>
                <div class="mt-3 flex flex-col gap-3">
                  <MetaPills
                    items={[
                      ["state", running() ? "running" : "idle"],
                      ["pid", String(dto().run.pid ?? "—")],
                      ["via", dto().run.via ?? "—"],
                    ]}
                  />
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
                  <Show when={checkpointJson()} fallback={<p class="m-0 text-[13px] text-(--muted)">No session checkpoint.</p>}>
                    <div>
                      <p class="m-0 mb-1.5 text-[12px] font-medium text-(--fg-secondary)">Session checkpoint</p>
                      <pre class="num m-0 max-h-[260px] overflow-auto rounded-(--radius-sm) border border-(--border) bg-(--surface-subtle) px-3.5 py-3 text-[11.5px] leading-[1.55] whitespace-pre text-(--fg-secondary)">
                        {checkpointJson()}
                      </pre>
                    </div>
                  </Show>
                </div>
              </details>
            </>
          )}
        </Show>
      </Show>

      {/* ------------------------------------------------ SSE telemetry (MVP) --- */}
      <div class="mt-12 border-t border-(--border) pt-8">
        <div class="flex flex-wrap items-end justify-between gap-4">
          <div>
            <h2 class="m-0 text-[20px] font-semibold tracking-[-0.01em] text-(--fg)">Call telemetry</h2>
            <p class="m-0 mt-1 text-[13.5px] text-(--muted)">
              Debug-bus snapshot stream (SSE, server polls 500 ms) — read-only.
            </p>
          </div>
          <div class="flex flex-wrap items-center gap-2">
            <Badge variant={connMeta().variant}>{connMeta().label}</Badge>
            <Show when={snapshot()}>
              {(snap) => (
                <>
                  <Badge variant={snap().run_active ? "accent" : "neutral"}>
                    {snap().run_active ? "run active" : "idle"}
                  </Badge>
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

        <section class="mt-8">
          <h3 class="m-0 text-[16px] font-semibold text-(--fg)">Active calls</h3>
          <Show
            when={rows().length > 0}
            fallback={
              <p class="mt-3 text-[14px] text-(--muted)">
                {snapshot()
                  ? "No active calls — the stream is live, nothing is in flight."
                  : "Waiting for the first snapshot from the server…"}
              </p>
            }
          >
            <div class="mt-3 overflow-x-auto border border-(--border) rounded-(--radius-md) bg-(--surface)">
              <table class="w-full border-collapse text-[14px]">
                <thead class="bg-(--surface-subtle) border-b border-(--border)">
                  <tr>
                    <th class="text-left font-medium text-(--fg-secondary) px-4 py-2.5">Phase (agent)</th>
                    <th class="text-left font-medium text-(--fg-secondary) px-4 py-2.5">Model</th>
                    <th class="text-left font-medium text-(--fg-secondary) px-4 py-2.5">Provider</th>
                    <th class="text-left font-medium text-(--fg-secondary) px-4 py-2.5">Context</th>
                    <th class="text-right font-medium text-(--fg-secondary) px-4 py-2.5">Elapsed</th>
                    <th class="text-right font-medium text-(--fg-secondary) px-4 py-2.5">TTFT</th>
                    <th class="text-right font-medium text-(--fg-secondary) px-4 py-2.5">Streamed chars</th>
                    <th class="text-right font-medium text-(--fg-secondary) px-4 py-2.5">Est. tok/s</th>
                  </tr>
                </thead>
                <tbody>
                  <For each={rows()}>
                    {(row) => (
                      <tr class="border-b border-(--border) last:border-b-0">
                        <td class="px-4 py-2.5 text-(--fg) font-medium">{row.phase}</td>
                        <td class="px-4 py-2.5 text-(--fg-secondary)">{row.model}</td>
                        <td class="px-4 py-2.5 text-(--muted)">{row.provider}</td>
                        <td class="num px-4 py-2.5 text-(--fg-secondary)">{row.context}</td>
                        <td class="num px-4 py-2.5 text-right text-(--fg)">{row.elapsed}</td>
                        <td class="num px-4 py-2.5 text-right text-(--fg-secondary)">{row.ttft}</td>
                        <td class="num px-4 py-2.5 text-right text-(--fg-secondary)">{row.streamChars}</td>
                        <td class="num px-4 py-2.5 text-right text-(--fg-secondary)">{row.estTokS}</td>
                      </tr>
                    )}
                  </For>
                </tbody>
              </table>
            </div>
          </Show>
        </section>

        <Show when={cache()}>
          {(summary) => (
            <section class="mt-8">
              <h3 class="m-0 text-[16px] font-semibold text-(--fg)">Prompt cache</h3>
              <div class="mt-3 grid grid-cols-1 sm:grid-cols-3 gap-2.5 max-w-[640px]">
                <StatTile label="Prompt tokens" value={summary().promptTokens} />
                <StatTile label="Cached tokens" value={summary().cachedTokens} />
                <StatTile label="Hit rate" value={summary().hitRate} />
              </div>
            </section>
          )}
        </Show>

        <p class="m-0 mt-10 inline-flex items-center gap-2 text-[13px] text-(--muted)">
          <TranslateIcon size={14} /> Polling runs only while a translation is live; the SSE stream above stays connected.
        </p>
      </div>
    </div>
  );
}
