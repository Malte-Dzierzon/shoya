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

export function PlayIcon(props: IconProps) {
  return (
    <IconBase {...props}>
      <path d="M4.5 2.8v10.4c0 .5.6.8 1 .5l8-5.2c.4-.3.4-1 0-1.2l-8-5.2c-.4-.3-1 0-1 .7Z" />
    </IconBase>
  );
}

export function StopIcon(props: IconProps) {
  return (
    <IconBase {...props}>
      <rect x="3.5" y="3.5" width="9" height="9" rx="1" />
    </IconBase>
  );
}

export function DownloadIcon(props: IconProps) {
  return (
    <IconBase {...props}>
      <path d="M8 2v8M5 7l3 3 3-3M2.5 13.5h11" />
    </IconBase>
  );
}

export function UploadIcon(props: IconProps) {
  return (
    <IconBase {...props}>
      <path d="M8 10V2M5 5l3-3 3 3M2.5 13.5h11" />
    </IconBase>
  );
}

export function PlusIcon(props: IconProps) {
  return (
    <IconBase {...props}>
      <path d="M8 2.5v11M2.5 8h11" />
    </IconBase>
  );
}

export function TrashIcon(props: IconProps) {
  return (
    <IconBase {...props}>
      <path d="M2.5 4h11M6 4V2.5h4V4M3.5 4l.7 9c0 .6.4 1 1 1h5.6c.6 0 1-.4 1-1l.7-9M6.5 6.5v5M9.5 6.5v5" />
    </IconBase>
  );
}

export function ChevronLeftIcon(props: IconProps) {
  return (
    <IconBase {...props}>
      <path d="M10 2.5 4.5 8 10 13.5" />
    </IconBase>
  );
}

export function ChevronRightIcon(props: IconProps) {
  return (
    <IconBase {...props}>
      <path d="M6 2.5 11.5 8 6 13.5" />
    </IconBase>
  );
}

export function ChevronUpIcon(props: IconProps) {
  return (
    <IconBase {...props}>
      <path d="M2.5 10 8 4.5 13.5 10" />
    </IconBase>
  );
}

export function ChevronDownIcon(props: IconProps) {
  return (
    <IconBase {...props}>
      <path d="M2.5 6 8 11.5 13.5 6" />
    </IconBase>
  );
}

export function PenIcon(props: IconProps) {
  return (
    <IconBase {...props}>
      <path d="M10.8 2.6a1.8 1.8 0 0 1 2.6 2.6L6 12.6l-3.6 1L3.4 10 10.8 2.6ZM9 5l2 2" />
    </IconBase>
  );
}

export function BookIcon(props: IconProps) {
  return (
    <IconBase {...props}>
      <path d="M3 2.5h10v11H3zM3 2.5v11M5.5 5.5h5M5.5 8h5" />
    </IconBase>
  );
}

export function SearchIcon(props: IconProps) {
  return (
    <IconBase {...props}>
      <circle cx="7" cy="7" r="4.5" />
      <path d="m10.5 10.5 3.5 3.5" />
    </IconBase>
  );
}

export function RefreshIcon(props: IconProps) {
  return (
    <IconBase {...props}>
      <path d="M13.5 8a5.5 5.5 0 1 1-1.6-3.9M13.5 1.8v3h-3" />
    </IconBase>
  );
}

export function CheckIcon(props: IconProps) {
  return (
    <IconBase {...props}>
      <path d="m2.5 8.5 3.5 3.5 7-8" />
    </IconBase>
  );
}

export function XIcon(props: IconProps) {
  return (
    <IconBase {...props}>
      <path d="M3.5 3.5l9 9M12.5 3.5l-9 9" />
    </IconBase>
  );
}

export function AlertIcon(props: IconProps) {
  return (
    <IconBase {...props}>
      <path d="M8 2 1.8 13.5h12.4L8 2ZM8 7v3.5M8 12.3v.2" />
    </IconBase>
  );
}

export function ActivityIcon(props: IconProps) {
  return (
    <IconBase {...props}>
      <path d="M1.5 8h3l1.8-5 3 10 1.8-5h3.4" />
    </IconBase>
  );
}

export function GearIcon(props: IconProps) {
  return (
    <IconBase {...props}>
      <circle cx="8" cy="8" r="2.2" />
      <path d="M8 1.5v2M8 12.5v2M1.5 8h2M12.5 8h2M3.4 3.4l1.4 1.4M11.2 11.2l1.4 1.4M12.6 3.4l-1.4 1.4M4.8 11.2l-1.4 1.4" />
    </IconBase>
  );
}

export function EyeIcon(props: IconProps) {
  return (
    <IconBase {...props}>
      <path d="M1.5 8s2.3-4.5 6.5-4.5S14.5 8 14.5 8 12.2 12.5 8 12.5 1.5 8 1.5 8Z" />
      <circle cx="8" cy="8" r="1.8" />
    </IconBase>
  );
}

export function TranslateIcon(props: IconProps) {
  return (
    <IconBase {...props}>
      <path d="M2.5 4h6M5.5 2v2c0 3-1.8 6-4.5 8M3.5 9c1.2 2.3 3.4 4.2 6 5M9.5 13.5 13 4l3.5 9.5M10.6 10h4.8" />
    </IconBase>
  );
}
