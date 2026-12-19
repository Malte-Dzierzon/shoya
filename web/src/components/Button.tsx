import type { JSX } from "@solidjs/web";
import { Button as BaseButton } from "@subf/ui/button";
import type { ButtonProps as BaseButtonProps } from "@subf/ui/button";
import { omit } from "solid-js";

export type ButtonVariant = "primary" | "secondary" | "ghost" | "danger";
export type ButtonSize = "sm" | "md" | "lg";

export interface ButtonProps extends Omit<BaseButtonProps, "class"> {
  variant?: ButtonVariant;
  size?: ButtonSize;
  class?: string;
}

const VARIANT_CLASSES: Record<ButtonVariant, string> = {
  primary:
    "bg-(--accent) border-(--accent) text-(--accent-fg) hover:not-data-[disabled]:bg-(--accent-hover) hover:not-data-[disabled]:border-(--accent-hover)",
  secondary:
    "bg-(--surface) border-(--border) text-(--fg) shadow-(--shadow-sm) hover:not-data-[disabled]:bg-(--surface-subtle) hover:not-data-[disabled]:border-(--border-strong)",
  ghost:
    "bg-transparent border-transparent text-(--fg-secondary) hover:not-data-[disabled]:bg-(--surface-subtle) hover:not-data-[disabled]:text-(--fg)",
  danger:
    "bg-(--bad-subtle) border-(--bad-border) text-(--bad) hover:not-data-[disabled]:bg-(--bad) hover:not-data-[disabled]:text-white hover:not-data-[disabled]:border-(--bad)",
};

const SIZE_CLASSES: Record<ButtonSize, string> = {
  sm: "h-9 px-3.5 text-[13.5px] gap-1.5",
  md: "h-10 px-4.5 text-[14.5px] gap-2",
  lg: "h-11 px-5.5 text-[15px] gap-2",
};

const BASE_CLASSES =
  "inline-flex items-center justify-center border rounded-(--radius-sm) font-medium whitespace-nowrap select-none cursor-pointer transition-[background-color,border-color,color,box-shadow] duration-120 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-(--accent) data-[disabled]:opacity-45 data-[disabled]:cursor-not-allowed disabled:opacity-45 disabled:cursor-not-allowed disabled:text-(--muted)";

export function buttonClasses(variant: ButtonVariant = "secondary", size: ButtonSize = "md", extra?: string): string {
  return [BASE_CLASSES, VARIANT_CLASSES[variant], SIZE_CLASSES[size], extra].filter(Boolean).join(" ");
}

/** Accessible button built on `@subf/ui/button`. */
export function Button(props: ButtonProps): JSX.Element {
  const rest = omit(props, "variant", "size", "class");
  return (
    <BaseButton
      {...rest}
      class={buttonClasses(props.variant ?? "secondary", props.size ?? "md", props.class)}
    />
  );
}

export interface LinkButtonProps extends Omit<JSX.AnchorHTMLAttributes<HTMLAnchorElement>, "class"> {
  variant?: ButtonVariant;
  size?: ButtonSize;
  class?: string;
}

/** Anchor link styled consistently with `Button`. */
export function LinkButton(props: LinkButtonProps): JSX.Element {
  const rest = omit(props, "variant", "size", "class");
  return (
    <a
      {...rest}
      class={[buttonClasses(props.variant ?? "secondary", props.size ?? "md", props.class), "no-underline hover:no-underline"].join(" ")}
    />
  );
}
