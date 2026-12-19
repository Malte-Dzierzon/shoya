import { For, Show } from "solid-js";
import type { JSX } from "@solidjs/web";

export interface TabItem {
  value: string;
  label: string;
}

export interface TabsProps {
  items: TabItem[];
  value: string;
  onChange: (value: string) => void;
  ariaLabel?: string;
}

/** Underline tab bar (2px accent on the active tab, arrow-key roving). */
export function Tabs(props: TabsProps): JSX.Element {
  const onKeyDown = (e: KeyboardEvent) => {
    if (e.key !== "ArrowRight" && e.key !== "ArrowLeft") return;
    const idx = props.items.findIndex((t) => t.value === props.value);
    const next =
      e.key === "ArrowRight"
        ? (idx + 1) % props.items.length
        : (idx - 1 + props.items.length) % props.items.length;
    props.onChange(props.items[next].value);
    e.preventDefault();
  };
  return (
    <div
      role="tablist"
      aria-label={props.ariaLabel}
      class="flex items-center gap-1 border-b border-(--border) overflow-x-auto"
      onKeyDown={onKeyDown}
    >
      <For each={props.items}>
        {(item) => {
          const active = () => props.value === item.value;
          return (
            <button
              type="button"
              role="tab"
              aria-selected={active() ? "true" : "false"}
              tabindex={active() ? 0 : -1}
              onClick={() => props.onChange(item.value)}
              class={[
                "relative h-10 px-3.5 text-[14px] font-medium whitespace-nowrap cursor-pointer bg-transparent border-0 transition-colors duration-120 focus-visible:outline-2 focus-visible:outline-(--accent)",
                active() ? "text-(--fg)" : "text-(--muted) hover:text-(--fg)",
              ].join(" ")}
            >
              {item.label}
              <Show when={active()}>
                <span aria-hidden="true" class="absolute bottom-0 left-2 right-2 h-[2px] bg-(--accent) rounded-t-full" />
              </Show>
            </button>
          );
        }}
      </For>
    </div>
  );
}

export interface SegmentedProps {
  items: TabItem[];
  value: string;
  onChange: (value: string) => void;
  ariaLabel?: string;
  size?: "sm" | "md";
}

/** Compact segmented radio group (the Streamlit segmented_control). */
export function SegmentedControl(props: SegmentedProps): JSX.Element {
  return (
    <div
      role="radiogroup"
      aria-label={props.ariaLabel}
      class="inline-flex flex-wrap items-center gap-0.5 p-0.5 rounded-(--radius-md) border border-(--border) bg-(--surface-subtle)"
    >
      <For each={props.items}>
        {(item) => {
          const active = () => props.value === item.value;
          return (
            <button
              type="button"
              role="radio"
              aria-checked={active() ? "true" : "false"}
              onClick={() => props.onChange(item.value)}
              class={[
                "rounded-(--radius-sm) font-medium whitespace-nowrap cursor-pointer border-0 transition-colors duration-120 focus-visible:outline-2 focus-visible:outline-(--accent)",
                props.size === "sm" ? "h-7 px-2.5 text-[12.5px]" : "h-8 px-3 text-[13px]",
                active()
                  ? "bg-(--surface) text-(--fg) shadow-(--shadow-sm)"
                  : "bg-transparent text-(--muted) hover:text-(--fg)",
              ].join(" ")}
            >
              {item.label}
            </button>
          );
        }}
      </For>
    </div>
  );
}
