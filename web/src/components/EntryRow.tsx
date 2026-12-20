import type { JSX } from "@solidjs/web";
import { Button } from "./Button";
import { TrashIcon } from "./Icons";

/**
 * Entry-list block for editable reference lists (Lexicon Glossary /
 * Characters, Scheibe 5): one entry = one calm block separated by
 * hairlines — a prominent Source → Target head pair, a quiet meta row
 * underneath, and a full-width Notes field. No table cells, no
 * expand/collapse: the block itself is the whole editor, so hundreds
 * of entries stay scannable and hand-editable at once.
 */
export interface EntryBlockProps {
  /** Accessible label for the delete action at the block edge. */
  deleteLabel: string;
  onDelete: () => void;
  children: JSX.Element;
}

/** Hairline-separated entry block; hover lifts it only minimally and
 *  the delete button sits dezent at the block edge (top-right). */
export function EntryBlock(props: EntryBlockProps): JSX.Element {
  return (
    <div class="group relative border-b border-(--border) px-3 py-3 transition-colors duration-120 last:border-b-0 hover:bg-(--surface-subtle)/60">
      <div class="flex flex-col gap-2.5 pr-9">{props.children}</div>
      <Button
        variant="ghost"
        size="sm"
        class="absolute right-1 top-1.5 text-(--muted) hover:not-data-[disabled]:text-(--bad)"
        aria-label={props.deleteLabel}
        onClick={props.onDelete}
      >
        <TrashIcon size={14} />
      </Button>
    </div>
  );
}
export interface EntryPairHeadProps {
  source: JSX.Element;
  target: JSX.Element;
}

/** Source → Target head pair: both sides equal weight, a muted arrow
 *  between them. Wraps to two lines on narrow widths (no overflow). */
export function EntryPairHead(props: EntryPairHeadProps): JSX.Element {
  return (
    <div class="flex flex-wrap items-center gap-2.5">
      <div class="min-w-0 flex-[1_1_200px]">{props.source}</div>
      <span aria-hidden="true" class="shrink-0 text-[17px] leading-none text-(--fg-secondary) select-none">
        →
      </span>
      <div class="min-w-0 flex-[1_1_200px]">{props.target}</div>
    </div>
  );
}

export interface EntryHeadInputProps extends JSX.InputHTMLAttributes<HTMLInputElement> {
  invalid?: boolean;
}

/** Prominent head-pair input (h-10, 15px medium) — the entry's name
 *  fields read heavier than the compact meta controls below them.
 *  Carries its own full class string (like CellInput) so no utility
 *  conflicts with the base control are possible. */
export function EntryHeadInput(props: EntryHeadInputProps): JSX.Element {
  const { invalid, class: cls, ...rest } = props;
  return (
    <input
      {...rest}
      aria-invalid={invalid ? ("true" as const) : undefined}
      class={[
        "w-full h-10 px-3 rounded-(--radius-sm) border border-(--border) bg-(--surface) text-(--fg) text-[15px] font-medium shadow-(--shadow-sm) transition-[border-color,background-color] duration-120 hover:border-(--border-strong) focus:outline-2 focus:outline-offset-1 focus:outline-(--accent) disabled:opacity-50 placeholder:text-(--muted)",
        cls ?? "",
        invalid ? "border-(--bad-border)" : "",
      ]
        .filter(Boolean)
        .join(" ")}
    />
  );
}

export interface EntryMetaFieldProps {
  label: string;
  class?: string;
  children: JSX.Element;
}

/** Quiet label → control pair for the meta row under the head pair
 *  (tiny uppercase label, compact control). The label wraps the
 *  control, so clicking it focuses the field. */
export function EntryMetaField(props: EntryMetaFieldProps): JSX.Element {
  return (
    <label class={["flex items-center gap-2", props.class ?? ""].filter(Boolean).join(" ")}>
      <span class="text-[11px] font-semibold tracking-[0.07em] whitespace-nowrap text-(--muted) uppercase">
        {props.label}
      </span>
      {props.children}
    </label>
  );
}
