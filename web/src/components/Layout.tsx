import { For, Show } from "solid-js";
import type { JSX } from "@solidjs/web";
import { AlertIcon, CheckIcon } from "./Icons";

export interface PageHeaderProps {
  title: string;
  subtitle?: string;
  /** Right-aligned actions (buttons, badges). */
  actions?: JSX.Element;
}

/** View header: 26px title + muted subtitle, actions on the right. */
export function PageHeader(props: PageHeaderProps): JSX.Element {
  return (
    <div class="flex flex-wrap items-end justify-between gap-4">
      <div class="min-w-0">
        <h1 class="m-0 text-[26px] leading-[1.2] font-semibold tracking-[-0.01em] text-(--fg)">{props.title}</h1>
        <Show when={props.subtitle}>
          <p class="m-0 mt-1 text-[14px] text-(--muted)">{props.subtitle}</p>
        </Show>
      </div>
      <Show when={props.actions}>
        <div class="flex flex-wrap items-center gap-2">{props.actions}</div>
      </Show>
    </div>
  );
}

export interface StatTileProps {
  label: string;
  value: string;
  /** Semantic tone: ok/warn/bad triads; omit for neutral. */
  tone?: "ok" | "warn" | "bad" | "accent";
}

const TONE_CLASSES: Record<string, string> = {
  ok: "border-(--ok-border) bg-(--ok-subtle)",
  warn: "border-(--warn-border) bg-(--warn-subtle)",
  bad: "border-(--bad-border) bg-(--bad-subtle)",
  accent: "border-(--accent-border) bg-(--accent-subtle)",
};

/** Compact stat tile (label + tabular value); tones use the triads. */
export function StatTile(props: StatTileProps): JSX.Element {
  return (
    <div
      class={[
        "border rounded-(--radius-md) px-3.5 py-2.5",
        props.tone ? TONE_CLASSES[props.tone] : "border-(--border) bg-(--surface)",
      ].join(" ")}
    >
      <div class="text-[11px] font-medium uppercase tracking-[0.08em] text-(--muted)">{props.label}</div>
      <div class="num text-[17px] font-semibold text-(--fg)">{props.value}</div>
    </div>
  );
}

export interface EmptyStateProps {
  title: string;
  detail?: string;
  icon?: JSX.Element;
  /** Rendered inside a card boundary (in-card empty states). */
  inCard?: boolean;
}

/** Centered empty state (Streamlit `render_empty_state` look). */
export function EmptyState(props: EmptyStateProps): JSX.Element {
  return (
    <div
      class={[
        "flex flex-col items-center text-center px-6 py-10",
        props.inCard ? "" : "border border-dashed border-(--border-strong) rounded-(--radius-md) bg-(--surface)",
      ].join(" ")}
    >
      <Show when={props.icon}>
        <div class="text-(--muted) mb-3">{props.icon}</div>
      </Show>
      <p class="m-0 text-[15px] font-semibold text-(--fg)">{props.title}</p>
      <Show when={props.detail}>
        <p class="m-0 mt-1 max-w-[440px] text-[13.5px] text-(--muted)">{props.detail}</p>
      </Show>
    </div>
  );
}

export interface NoticeProps {
  message: string;
  tone?: "ok" | "warn" | "bad";
  action?: JSX.Element;
}

/** Inline success/warning banner (Streamlit toast + banner pair). */
export function Notice(props: NoticeProps): JSX.Element {
  const tone = () => props.tone ?? "ok";
  return (
    <div
      role="status"
      class={[
        "flex flex-wrap items-center justify-between gap-3 rounded-(--radius-md) border px-4 py-3 text-[14px]",
        tone() === "ok" && "border-(--ok-border) bg-(--ok-subtle) text-(--ok)",
        tone() === "warn" && "border-(--warn-border) bg-(--warn-subtle) text-(--warn)",
        tone() === "bad" && "border-(--bad-border) bg-(--bad-subtle) text-(--bad)",
      ]
        .filter(Boolean)
        .join(" ")}
    >
      <span class="inline-flex items-center gap-2 min-w-0">
        <Show when={tone() === "ok"} fallback={<AlertIcon size={15} />}>
          <CheckIcon size={15} />
        </Show>
        <span class="text-(--fg-secondary)">{props.message}</span>
      </span>
      {props.action}
    </div>
  );
}

export interface ProgressBarProps {
  /** 0..1 fraction (clamped). */
  fraction: number;
  label?: string;
  height?: "sm" | "md";
}

/** Hairline progress track with accent fill + optional caption. */
export function ProgressBar(props: ProgressBarProps): JSX.Element {
  const pct = () => Math.min(100, Math.max(0, props.fraction * 100));
  return (
    <div>
      <div
        role="progressbar"
        aria-valuenow={Math.round(pct())}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-label={props.label ?? "Progress"}
        class={[
          "rounded-full bg-(--surface-subtle) overflow-hidden",
          props.height === "sm" ? "h-1.5" : "h-2",
        ].join(" ")}
      >
        <div class="h-full bg-(--accent) rounded-full transition-[width] duration-200" style={{ width: `${pct()}%` }} />
      </div>
      <Show when={props.label && props.height !== "sm"}>
        <span class="num block mt-1.5 text-[12.5px] text-(--muted)">{props.label}</span>
      </Show>
    </div>
  );
}

export interface MetaPillProps {
  items: [string, string][];
}

/** Small label/value pills row (Streamlit meta pills). */
export function MetaPills(props: MetaPillProps): JSX.Element {
  return (
    <div class="flex flex-wrap gap-1.5">
      <For each={props.items}>
        {([label, value]) => (
          <span class="inline-flex items-center gap-1.5 rounded-full border border-(--border) bg-(--surface-subtle) px-2.5 py-0.5 text-[12px] text-(--fg-secondary)">
            <span class="text-(--muted)">{label}</span>
            <span class="num font-medium text-(--fg)">{value}</span>
          </span>
        )}
      </For>
    </div>
  );
}
