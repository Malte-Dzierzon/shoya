import type { JSX } from "@solidjs/web";

export type BadgeVariant = "neutral" | "accent" | "ok" | "warn" | "bad";
export type BadgeSize = "sm" | "md";

export interface BadgeProps {
  variant?: BadgeVariant;
  size?: BadgeSize;
  mono?: boolean;
  class?: string;
  children: JSX.Element;
}

const VARIANT_CLASSES: Record<BadgeVariant, string> = {
  neutral: "bg-(--surface-subtle) border-(--border) text-(--fg-secondary)",
  accent: "bg-(--accent-subtle) border-(--accent-border) text-(--accent)",
  ok: "bg-(--ok-subtle) border-(--ok-border) text-(--ok)",
  warn: "bg-(--warn-subtle) border-(--warn-border) text-(--warn)",
  bad: "bg-(--bad-subtle) border-(--bad-border) text-(--bad)",
};

const SIZE_CLASSES: Record<BadgeSize, string> = {
  sm: "px-2 py-0.5 text-[12px]",
  md: "px-2.5 py-0.5 text-[12.5px]",
};

/** Compact hairline badge for categories, counts, and status tags. */
export function Badge(props: BadgeProps): JSX.Element {
  return (
    <span
      class={[
        "inline-flex items-center gap-1.5 border rounded-(--radius-sm) whitespace-nowrap leading-[1.35]",
        VARIANT_CLASSES[props.variant ?? "neutral"],
        SIZE_CLASSES[props.size ?? "sm"],
        props.mono ? "font-mono" : "",
        props.class ?? "",
      ]
        .filter(Boolean)
        .join(" ")}
    >
      {props.children}
    </span>
  );
}

export interface StatusBadgeProps {
  status: string;
  size?: BadgeSize;
  class?: string;
}

/** Chapter/project status -> badge triad (shoya status slugs). */
function statusVariant(status: string): BadgeVariant {
  switch (status) {
    case "done":
    case "appended":
    case "ready":
      return "ok";
    case "failed":
    case "error":
      return "bad";
    case "needs_review":
    case "partial":
    case "paused":
      return "warn";
    case "chunking":
    case "translating":
    case "reviewing":
    case "in_progress":
    case "running":
      return "accent";
    default:
      return "neutral";
  }
}

function dotColor(status: string): string {
  switch (statusVariant(status)) {
    case "ok":
      return "bg-(--ok)";
    case "bad":
      return "bg-(--bad)";
    case "warn":
      return "bg-(--warn)";
    case "accent":
      return "bg-(--accent)";
    default:
      return "bg-(--muted)";
  }
}

const ACTIVE_STATUSES: Record<string, true> = { chunking: true, translating: true, reviewing: true, running: true };

const STATUS_LABELS: Record<string, string> = {
  needs_review: "Needs review",
  image_only: "Image only",
  in_progress: "In progress",
};

/** Semantic status pill with subtle tint, hairline border, and dot indicator. */
export function StatusBadge(props: StatusBadgeProps): JSX.Element {
  return (
    <Badge variant={statusVariant(props.status)} size={props.size ?? "sm"} class={props.class}>
      <span
        class={[
          "inline-block size-1.5 rounded-full shrink-0",
          dotColor(props.status),
          ACTIVE_STATUSES[props.status] ? "animate-pulse" : "",
        ]
          .filter(Boolean)
          .join(" ")}
        aria-hidden="true"
      />
      <span>{STATUS_LABELS[props.status] ?? props.status}</span>
    </Badge>
  );
}
