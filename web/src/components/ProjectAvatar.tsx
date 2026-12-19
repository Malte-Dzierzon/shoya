import type { JSX } from "@solidjs/web";
import { Avatar as BaseAvatar } from "@subf/ui/avatar";

export interface ProjectAvatarProps {
  /** Cover image URL; undefined/error shows the fallback. */
  src?: string;
  alt: string;
  /** Fallback content (initials or an icon) shown without a cover. */
  fallback: JSX.Element;
  /** Size/shape utilities, e.g. `h-12 w-9` for a portrait cover thumb. */
  class?: string;
}

/**
 * Project identity tile on `@subf/ui/avatar`: cover image when present,
 * quiet fallback tile otherwise. Sizing/radius come from the caller via
 * token utilities (portrait thumbs stay lightly rounded, never round).
 */
export function ProjectAvatar(props: ProjectAvatarProps): JSX.Element {
  return (
    <BaseAvatar.Root
      class={[
        "relative inline-flex shrink-0 overflow-hidden rounded-(--radius-sm) border border-(--border) bg-(--surface-subtle)",
        props.class ?? "",
      ]
        .filter(Boolean)
        .join(" ")}
    >
      <BaseAvatar.Image src={props.src} alt={props.alt} class="absolute inset-0 h-full w-full object-cover" />
      <BaseAvatar.Fallback class="grid h-full w-full place-items-center text-(--muted)">
        {props.fallback}
      </BaseAvatar.Fallback>
    </BaseAvatar.Root>
  );
}
