import type { JSX } from "@solidjs/web";
import { Collapsible as BaseCollapsible } from "@subf/ui/collapsible";
import { ChevronRightIcon } from "./Icons";

export interface DisclosureProps {
  label: JSX.Element | string;
  defaultOpen?: boolean;
  open?: boolean;
  onOpenChange?: (open: boolean) => void;
  children: JSX.Element;
  class?: string;
  triggerClass?: string;
  panelClass?: string;
}

/**
 * Disclosure section on `@subf/ui/collapsible` (the reference app's
 * pattern): animated panel height via `.shoya-collapsible-panel` in
 * styles.css, chevron rotates with the lib's `data-[panel-open]` state.
 * Replaces native `<details>` where a designed expander is wanted.
 */
export function Disclosure(props: DisclosureProps): JSX.Element {
  return (
    <BaseCollapsible.Root
      defaultOpen={props.defaultOpen}
      open={props.open}
      onOpenChange={(next: boolean) => props.onOpenChange?.(next)}
      class={props.class}
    >
      <BaseCollapsible.Trigger
        class={[
          "group inline-flex cursor-pointer items-center gap-2 rounded-(--radius-sm) border border-(--border) bg-(--surface) px-3 py-1.5 text-[13.5px] font-medium text-(--fg-secondary) transition-colors hover:border-(--border-strong) hover:bg-(--surface-subtle) hover:text-(--fg) focus-visible:outline-2 focus-visible:outline-(--accent)",
          props.triggerClass ?? "",
        ]
          .filter(Boolean)
          .join(" ")}
      >
        <ChevronRightIcon
          size={14}
          class="text-(--muted) transition-transform duration-150 group-data-[panel-open]:rotate-90"
        />
        <span>{props.label}</span>
      </BaseCollapsible.Trigger>
      <BaseCollapsible.Panel
        class={["shoya-collapsible-panel [&[hidden]:not([hidden='until-found'])]:hidden", props.panelClass ?? ""]
          .filter(Boolean)
          .join(" ")}
      >
        <div class="pt-3">{props.children}</div>
      </BaseCollapsible.Panel>
    </BaseCollapsible.Root>
  );
}

