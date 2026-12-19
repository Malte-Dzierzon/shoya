import type { JSX } from "@solidjs/web";
import { Progress as BaseProgress } from "@subf/ui/progress";
import { Show } from "solid-js";

export interface ProgressProps {
  /** 0..1 fraction; `null` renders an indeterminate bar (no total known). */
  fraction?: number | null;
  label?: string;
  height?: "sm" | "md";
  tone?: "accent" | "ok" | "warn" | "bad";
  class?: string;
}

const TONE_CLASSES: Record<string, string> = {
  accent: "bg-(--accent)",
  ok: "bg-(--ok)",
  warn: "bg-(--warn)",
  bad: "bg-(--bad)",
};

/**
 * Progress bar on `@subf/ui/progress` (Root/Track/Indicator): the lib
 * owns role/aria-valuenow and the indicator width; `value=null` is its
 * indeterminate state, which we render as a pulsing partial fill.
 */
export function Progress(props: ProgressProps): JSX.Element {
  const indeterminate = () => props.fraction === null || props.fraction === undefined;
  const pct = () => (indeterminate() ? null : Math.min(100, Math.max(0, (props.fraction ?? 0) * 100)));
  return (
    <div class={props.class ?? ""}>
      <BaseProgress.Root value={pct()} aria-label={props.label ?? "Progress"} class="w-full">
        <BaseProgress.Track
          class={[
            "overflow-hidden rounded-(--radius-sm) bg-(--surface-subtle)",
            props.height === "sm" ? "h-1.5" : "h-2",
          ].join(" ")}
        >
          <BaseProgress.Indicator
            class={[
              "h-full rounded-r-(--radius-sm) transition-[width] duration-200",
              TONE_CLASSES[props.tone ?? "accent"] ?? "",
              indeterminate() ? "w-2/5 animate-pulse" : "",
            ]
              .filter(Boolean)
              .join(" ")}
          />
        </BaseProgress.Track>
      </BaseProgress.Root>
      <Show when={props.label && props.height !== "sm"}>
        <span class="num block mt-1.5 text-[12.5px] text-(--muted)">{props.label}</span>
      </Show>
    </div>
  );
}
