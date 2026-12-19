import { Show, createEffect, createSignal, onCleanup } from "solid-js";
import type { JSX } from "@solidjs/web";
import { Button } from "./Button";
import type { ButtonVariant } from "./Button";
import { XIcon } from "./Icons";

export interface ModalProps {
  open: boolean;
  title: string;
  onClose: () => void;
  children: JSX.Element;
  /** Wide variant for editors (bio, raw markdown). */
  wide?: boolean;
}

/**
 * Modal on the native `<dialog>` element: focus trapping, Esc and
 * backdrop come from the platform; visuals are design tokens
 * (`--backdrop`, `--shadow-pop`, radius-md). Close on backdrop click
 * is handled by hit-testing the dialog box itself.
 */
export function Modal(props: ModalProps): JSX.Element {
  let dialog: HTMLDialogElement | undefined;
  createEffect(
    () => props.open,
    (open) => {
      if (!dialog) return;
      if (open && !dialog.open) dialog.showModal();
      if (!open && dialog.open) dialog.close();
    },
  );
  const onClick = (e: MouseEvent) => {
    if (e.target === dialog) props.onClose();
  };
  return (
    <dialog
      ref={(el) => {
        dialog = el;
      }}
      aria-label={props.title}
      onClick={onClick}
      onClose={() => {
        if (props.open) props.onClose();
      }}
      class={[
        "w-[calc(100vw-2rem)] max-h-[calc(100dvh-3rem)] overflow-y-auto rounded-(--radius-md) border border-(--border) bg-(--surface) text-(--fg) shadow-(--shadow-pop) p-0",
        props.wide ? "max-w-[860px]" : "max-w-[560px]",
      ].join(" ")}
    >
      <div class="flex items-center justify-between gap-3 px-5 py-4 border-b border-(--border)">
        <h2 class="m-0 text-[16px] font-semibold text-(--fg)">{props.title}</h2>
        <Button variant="ghost" size="sm" aria-label="Close dialog" onClick={() => props.onClose()}>
          <XIcon size={15} />
        </Button>
      </div>
      <div class="px-5 py-4">{props.children}</div>
    </dialog>
  );
}

export interface PopoverPanelProps {
  label: string;
  variant?: ButtonVariant;
  /** Trigger icon (decorative). */
  icon?: JSX.Element;
  align?: "left" | "right";
  widthClass?: string;
  /** Fired each time the panel opens (fresh data for downloads etc.). */
  onOpen?: () => void;
  children: JSX.Element;
}

/**
 * Disclosure popover (Streamlit `st.popover`): token Button trigger,
 * panel below, closes on Esc / outside click. Panel content scrolls
 * when taller than the viewport.
 */
export function PopoverPanel(props: PopoverPanelProps): JSX.Element {
  const [open, setOpen] = createSignal(false);
  let root: HTMLDivElement | undefined;
  const toggle = () => {
    const next = !open();
    setOpen(next);
    if (next) props.onOpen?.();
  };
  createEffect(
    () => open(),
    (isOpen) => {
      if (!isOpen || typeof document === "undefined") return;
      const closeOnOutside = (e: MouseEvent) => {
        if (root && !root.contains(e.target as Node)) setOpen(false);
      };
      const onKeyDown = (e: KeyboardEvent) => {
        if (e.key === "Escape") setOpen(false);
      };
      document.addEventListener("mousedown", closeOnOutside);
      document.addEventListener("keydown", onKeyDown);
      onCleanup(() => {
        document.removeEventListener("mousedown", closeOnOutside);
        document.removeEventListener("keydown", onKeyDown);
      });
    },
  );
  return (
    <div
      ref={(el) => {
        root = el;
      }}
      class="relative inline-block"
    >
      <Button variant={props.variant ?? "secondary"} size="sm" aria-expanded={open() ? "true" : "false"} onClick={toggle}>
        {props.icon}
        {props.label}
      </Button>
      <Show when={open()}>
        <div
          class={[
            "absolute z-40 top-[calc(100%+8px)] max-h-[calc(100dvh-120px)] overflow-y-auto rounded-(--radius-md) border border-(--border) bg-(--surface) shadow-(--shadow-pop) p-4",
            props.align === "right" ? "right-0" : "left-0",
            props.widthClass ?? "w-[min(420px,92vw)]",
          ].join(" ")}
        >
          {props.children}
        </div>
      </Show>
    </div>
  );
}
