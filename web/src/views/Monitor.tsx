import { For, Show, createEffect, createMemo, createSignal } from "solid-js";
import type { JSX } from "@solidjs/web";
import { subscribeMonitor } from "../api";
import type { DebugSnapshot } from "../api";
import { Badge } from "../components";
import type { BadgeVariant } from "../components";
import { cacheSummary, formatCount, toCallRows } from "../monitorModel";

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

export function Monitor(): JSX.Element {
  const [snapshot, setSnapshot] = createSignal<DebugSnapshot | undefined>(undefined);
  const [conn, setConn] = createSignal<ConnState>("connecting");

  createEffect(
    () => 0,
    () =>
      subscribeMonitor({
        onSnapshot: (next) => {
          setSnapshot(() => next);
          setConn("live");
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

  return (
    <div>
      <div class="flex flex-wrap items-end justify-between gap-4">
        <div>
          <h1 class="m-0 text-[26px] font-semibold tracking-[-0.01em] text-(--fg)">Monitor</h1>
          <p class="m-0 mt-1 text-[14px] text-(--muted)">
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
        <h2 class="m-0 text-[16px] font-semibold text-(--fg)">Active calls</h2>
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
            <h2 class="m-0 text-[16px] font-semibold text-(--fg)">Prompt cache</h2>
            <div class="mt-3 grid grid-cols-1 sm:grid-cols-3 gap-2.5 max-w-[640px]">
              <div class="border border-(--border) rounded-(--radius-md) bg-(--surface) px-3.5 py-2.5">
                <div class="text-[11px] font-medium uppercase tracking-[0.08em] text-(--muted)">Prompt tokens</div>
                <div class="num text-[17px] font-semibold text-(--fg)">{summary().promptTokens}</div>
              </div>
              <div class="border border-(--border) rounded-(--radius-md) bg-(--surface) px-3.5 py-2.5">
                <div class="text-[11px] font-medium uppercase tracking-[0.08em] text-(--muted)">Cached tokens</div>
                <div class="num text-[17px] font-semibold text-(--fg)">{summary().cachedTokens}</div>
              </div>
              <div class="border border-(--border) rounded-(--radius-md) bg-(--surface) px-3.5 py-2.5">
                <div class="text-[11px] font-medium uppercase tracking-[0.08em] text-(--muted)">Hit rate</div>
                <div class="num text-[17px] font-semibold text-(--fg)">{summary().hitRate}</div>
              </div>
            </div>
          </section>
        )}
      </Show>
    </div>
  );
}
