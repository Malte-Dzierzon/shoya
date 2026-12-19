import type { JSX } from "@solidjs/web";

type IconProps = JSX.SvgSVGAttributes<SVGSVGElement> & { size?: number };

function IconBase(props: IconProps & { children: JSX.Element }) {
  return (
    <svg
      width={props.size ?? 16}
      height={props.size ?? 16}
      viewBox="0 0 16 16"
      fill="none"
      stroke="currentColor"
      stroke-width="1.6"
      stroke-linecap="round"
      stroke-linejoin="round"
      aria-hidden="true"
      class={["shrink-0", props.class]}
    >
      {props.children}
    </svg>
  );
}

/** Geometric brand mark for shoya. */
export function BrandMarkIcon(props: IconProps) {
  return (
    <svg
      width={props.size ?? 20}
      height={props.size ?? 20}
      viewBox="0 0 20 20"
      fill="none"
      aria-hidden="true"
      class={["shrink-0", props.class]}
    >
      <rect x="2" y="2" width="16" height="16" rx="3" stroke="var(--accent)" stroke-width="1.75" />
      <path d="M5 13.5 10 6l5 7.5" stroke="currentColor" stroke-width="1.75" stroke-linejoin="round" stroke-linecap="round" />
    </svg>
  );
}

export function SunIcon(props: IconProps) {
  return (
    <IconBase {...props}>
      <circle cx="8" cy="8" r="3" />
      <path d="M8 1.5v1.4M8 13.1v1.4M1.5 8h1.4M13.1 8h1.4M3.4 3.4l1 1M11.6 11.6l1 1M12.6 3.4l-1 1M4.4 11.6l-1 1" />
    </IconBase>
  );
}

export function MoonIcon(props: IconProps) {
  return (
    <IconBase {...props}>
      <path d="M13.4 10.2A5.5 5.5 0 0 1 5.8 2.6a5.6 5.6 0 1 0 7.6 7.6Z" />
    </IconBase>
  );
}
