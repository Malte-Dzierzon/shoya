import type { JSX } from "@solidjs/web";
import { Show, createEffect, onCleanup } from "solid-js";

const CONTROL_BASE =
  "w-full h-9 px-3 rounded-(--radius-sm) border border-(--border) bg-(--surface) text-(--fg) text-[14px] shadow-(--shadow-sm) transition-[border-color,background-color] duration-120 hover:border-(--border-strong) focus:outline-2 focus:outline-offset-1 focus:outline-(--accent) disabled:opacity-50 disabled:cursor-not-allowed placeholder:text-(--muted)";

export interface TextInputProps extends JSX.InputHTMLAttributes<HTMLInputElement> {
  invalid?: boolean;
  class?: string;
}

/** Token-styled text input (h-9, hairline border, accent focus ring). */
export function TextInput(props: TextInputProps): JSX.Element {
  const { invalid, class: cls, ...rest } = props;
  return (
    <input
      {...rest}
      value={props.value}
      aria-invalid={invalid ? ("true" as const) : undefined}
      class={[CONTROL_BASE, cls ?? "", invalid ? "border-(--bad-border)" : ""].filter(Boolean).join(" ")}
    />
  );
}

export interface TextAreaProps extends JSX.TextareaHTMLAttributes<HTMLTextAreaElement> {
  invalid?: boolean;
  class?: string;
}

/** Token-styled multi-line text input. */
export function TextArea(props: TextAreaProps): JSX.Element {
  const { invalid, class: cls, ...rest } = props;
  return (
    <textarea
      {...rest}
      value={props.value}
      aria-invalid={invalid ? ("true" as const) : undefined}
      class={[
        CONTROL_BASE,
        "h-auto py-2 leading-[1.55] resize-y",
        cls ?? "",
        invalid ? "border-(--bad-border)" : "",
      ]
        .filter(Boolean)
        .join(" ")}
    />
  );
}

export interface SelectInputProps extends JSX.SelectHTMLAttributes<HTMLSelectElement> {
  class?: string;
}

/** Native select with token styling (`.select-input` owns the chevron).
 *  A caller width utility (`w-[170px]`, `w-40`, …) replaces the default
 *  `w-full` — both classes on one element resolved by stylesheet order,
 *  which made width-constrained selects (e.g. the Lexicon category
 *  filter) stretch full-width and wrap their whole filter row. */
export function SelectInput(props: SelectInputProps): JSX.Element {
  const { class: cls, ...rest } = props;
  const base = /(^|\s)(w-\[|w-\d|min-w-\[)/.test(cls ?? "") ? CONTROL_BASE.replace("w-full ", "") : CONTROL_BASE;
  let el: HTMLSelectElement | undefined;
  let observer: MutationObserver | undefined;
  // A select mounted before its options (async lists) keeps
  // selectedIndex=-1 when the value was applied too early, and a
  // rebuilt option list (filter/context change) drops the selection
  // again — re-sync the controlled value whenever options change.
  const syncValue = () => {
    if (!el || props.value === undefined) return;
    const wanted = String(props.value);
    if (el.value !== wanted && [...el.options].some((o) => o.value === wanted)) {
      el.value = wanted;
    }
  };
  createEffect(() => props.value, syncValue);
  onCleanup(() => observer?.disconnect());
  return (
    <select
      ref={(node) => {
        el = node;
        observer?.disconnect();
        observer = new MutationObserver(syncValue);
        observer.observe(node, { childList: true });
        syncValue();
      }}
      {...rest}
      disabled={props.disabled}
      class={[base, "select-input appearance-none pr-8 cursor-pointer", cls ?? ""].filter(Boolean).join(" ")}
    />
  );
}

/**
 * Compact grid-cell input (h-8) for dense editable tables
 * (Lexicon grids). Same tokens as TextInput, tighter metrics.
 */
export function CellInput(props: TextInputProps): JSX.Element {
  const { invalid, class: cls, ...rest } = props;
  return (
    <input
      {...rest}
      value={props.value}
      aria-invalid={invalid ? ("true" as const) : undefined}
      class={[
        "w-full h-8 px-2 rounded-(--radius-sm) border border-(--border) bg-(--surface) text-(--fg) text-[13px] transition-[border-color] duration-120 hover:border-(--border-strong) focus:outline-2 focus:outline-offset-1 focus:outline-(--accent) disabled:opacity-50 placeholder:text-(--muted)",
        cls ?? "",
        invalid ? "border-(--bad-border)" : "",
      ]
        .filter(Boolean)
        .join(" ")}
    />
  );
}
/**
 * Compact multi-line grid-cell editor for long cell text (Lexicon Notes):
 * same tokens as CellInput, grows via the `rows` the caller derives from
 * the content (see `notesRows` in lexiconModel), manually resizable.
 */
export function CellTextArea(props: TextAreaProps): JSX.Element {
  const { invalid, class: cls, ...rest } = props;
  return (
    <textarea
      {...rest}
      value={props.value}
      aria-invalid={invalid ? ("true" as const) : undefined}
      class={[
        "w-full px-2 py-1.5 rounded-(--radius-sm) border border-(--border) bg-(--surface) text-(--fg) text-[13px] leading-[1.5] resize-y transition-[border-color] duration-120 hover:border-(--border-strong) focus:outline-2 focus:outline-offset-1 focus:outline-(--accent) disabled:opacity-50 placeholder:text-(--muted)",
        cls ?? "",
        invalid ? "border-(--bad-border)" : "",
      ]
        .filter(Boolean)
        .join(" ")}
    />
  );
}

export interface FieldProps {
  label: string;
  hint?: string;
  /** Ties the visible label to the control for screen readers. */
  forId?: string;
  class?: string;
  children: JSX.Element;
}

/** Label + hint wrapper used by every form surface. */
export function Field(props: FieldProps): JSX.Element {
  return (
    <label class={["block", props.class ?? ""].filter(Boolean).join(" ")} for={props.forId}>
      <span class="block text-[12.5px] font-medium text-(--fg-secondary) mb-1.5">{props.label}</span>
      {props.children}
      <Show when={props.hint}>
        <span class="block mt-1 text-[12px] text-(--muted)">{props.hint}</span>
      </Show>
    </label>
  );
}

export interface CheckLineProps extends Omit<JSX.InputHTMLAttributes<HTMLInputElement>, "type" | "class"> {
  label: string;
  hint?: string;
}

/** Checkbox with visible label (accent-color via styles.css token). */
export function CheckLine(props: CheckLineProps): JSX.Element {
  const { label, hint, ...rest } = props;
  return (
    <label class="inline-flex items-start gap-2.5 cursor-pointer select-none">
      <input type="checkbox" {...rest} class="mt-0.5 size-4 shrink-0 accent-(--accent) cursor-pointer disabled:cursor-not-allowed" />
      <span>
        <span class="block text-[14px] text-(--fg) leading-[1.4]">{label}</span>
        <Show when={hint}>
          <span class="block text-[12px] text-(--muted) leading-[1.45]">{hint}</span>
        </Show>
      </span>
    </label>
  );
}
