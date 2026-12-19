import { Show, createEffect, createSignal } from "solid-js";
import type { JSX } from "@solidjs/web";
import { api } from "./api";
import { BrandMarkIcon, Button, MoonIcon, PopoverPanel, SunIcon, TextInput } from "./components";
import { Lexicon } from "./views/Lexicon";
import { Monitor } from "./views/Monitor";
import { Overview } from "./views/Overview";
import { Project } from "./views/Project";
import { Qa } from "./views/Qa";
import { Settings } from "./views/Settings";
import { createStaticQuery } from "./query";

type Route = {
  name: "overview" | "monitor" | "project" | "qa" | "lexicon" | "settings";
  id?: string;
  project?: string;
  vol?: number;
  ch?: number;
};

function parseHash(hash: string): Route {
  const h = hash.replace(/^#\/?/, "");
  const [path, query] = h.split("?");
  const seg = path.split("/").filter(Boolean);
  const params = new URLSearchParams(query ?? "");
  if (seg[0] === "monitor") return { name: "monitor", id: params.get("id") ?? undefined };
  if (seg[0] === "project") return { name: "project", id: params.get("id") ?? undefined };
  if (seg[0] === "qa") {
    return {
      name: "qa",
      project: params.get("project") ?? undefined,
      vol: params.has("vol") ? Number(params.get("vol")) : undefined,
      ch: params.has("ch") ? Number(params.get("ch")) : undefined,
    };
  }
  if (seg[0] === "lexicon") return { name: "lexicon" };
  if (seg[0] === "settings") return { name: "settings" };
  return { name: "overview" };
}

function NavLink(props: { href: string; label: string; active: boolean }): JSX.Element {
  return (
    <a
      href={props.href}
      aria-current={props.active ? "page" : undefined}
      class={[
        "relative inline-flex items-center h-[68px] px-4 text-[15.5px] font-medium whitespace-nowrap no-underline hover:no-underline transition-colors duration-120",
        props.active ? "text-(--fg)" : "text-(--muted) hover:text-(--fg)",
      ].join(" ")}
    >
      <span>{props.label}</span>
      <Show when={props.active}>
        <span
          aria-hidden="true"
          class="absolute bottom-0 left-2 right-2 h-[2px] bg-(--accent) rounded-t-full"
        />
      </Show>
    </a>
  );
}

/**
 * Shelf header control (Streamlit sidebar shelf picker): shows the
 * active shelf root; applying a new path re-points the server-side
 * shelf and reloads the app so every view rescans.
 */
function ShelfControl(): JSX.Element {
  const [shelf, shelfState] = createStaticQuery(() => api.shelf());
  const [draft, setDraft] = createSignal<string | undefined>(undefined);
  const [error, setError] = createSignal<string | undefined>(undefined);
  const [busy, setBusy] = createSignal(false);

  const apply = () => {
    const value = (draft() ?? shelf()?.shelf ?? "").trim();
    if (!value) return;
    setBusy(true);
    setError(undefined);
    api
      .putShelf(value)
      .then(() => location.reload())
      .catch((err: unknown) => {
        setError(err instanceof Error ? err.message : String(err));
        setBusy(false);
      });
  };

  return (
    <PopoverPanel
      label={shelf()?.shelf ?? "Shelf"}
      variant="ghost"
      align="right"
      widthClass="w-[min(420px,94vw)]"
      onOpen={() => setDraft(shelf()?.shelf)}
    >
      <div class="flex flex-col gap-3">
        <p class="m-0 text-[13px] text-(--muted)">
          Shelf root — projects are scanned from here. Live runs:{" "}
          <span class="num">{shelf()?.live_running ?? 0}</span>
        </p>
        <Show when={error()}>
          {(msg) => <p class="m-0 text-[13px] text-(--bad)">{msg()}</p>}
        </Show>
        <TextInput
          value={draft() ?? ""}
          aria-label="Shelf directory"
          placeholder="/path/to/shelf"
          onInput={(e) => setDraft(e.currentTarget.value)}
        />
        <div class="flex items-center justify-between gap-2">
          <span class="num text-[12px] text-(--muted)">current: {shelf()?.shelf ?? "…"}</span>
          <span class="flex gap-2">
            <Button variant="secondary" size="sm" onClick={() => shelfState.refetch()}>
              Refresh
            </Button>
            <Button variant="primary" size="sm" disabled={busy()} onClick={apply}>
              Apply &amp; reload
            </Button>
          </span>
        </div>
      </div>
    </PopoverPanel>
  );
}



export function App(): JSX.Element {
  const [route, setRoute] = createSignal<Route>(parseHash(location.hash));
  const [theme, setTheme] = createSignal<"light" | "dark">(
    localStorage.getItem("shoya-theme") === "dark" ? "dark" : "light",
  );

  createEffect(
    () => theme(),
    (mode) => {
      document.documentElement.classList.toggle("dark", mode === "dark");
      try {
        localStorage.setItem("shoya-theme", mode);
      } catch {}
    },
  );

  createEffect(
    () => 0,
    () => {
      const onChange = () => setRoute(parseHash(location.hash));
      addEventListener("hashchange", onChange);
      return () => removeEventListener("hashchange", onChange);
    },
  );

  const r = () => route();

  return (
    <div class="root flex flex-col bg-(--bg) text-(--fg)">
      <header class="sticky top-0 z-30 h-[68px] bg-(--surface-header) backdrop-blur-md border-b border-(--border)">
        <div class="max-w-[1560px] mx-auto h-full px-5 sm:px-8 flex items-center justify-between gap-4">
          <div class="flex items-center gap-6 sm:gap-8 min-w-0">
            <a
              href="#/overview"
              class="inline-flex items-center gap-2.5 text-(--fg) no-underline hover:no-underline shrink-0"
            >
              <BrandMarkIcon size={20} class="text-(--fg)" />
              <span class="text-[17px] font-semibold tracking-[-0.02em] text-(--fg)">shoya</span>
            </a>

            <nav aria-label="Primary" class="flex items-center gap-1 sm:gap-2 overflow-x-auto">
              <NavLink href="#/overview" label="Overview" active={r().name === "overview"} />
              <NavLink href="#/project" label="Project" active={r().name === "project"} />
              <NavLink href="#/monitor" label="Monitor" active={r().name === "monitor"} />
              <NavLink href="#/lexicon" label="Lexicon" active={r().name === "lexicon"} />
              <NavLink href="#/qa" label="QA &amp; Reader" active={r().name === "qa"} />
              <NavLink href="#/settings" label="Settings" active={r().name === "settings"} />
            </nav>
          </div>

          <div class="flex items-center gap-3 shrink-0">
            <ShelfControl />
            <Button
              variant="ghost"
              size="sm"
              aria-label={theme() === "dark" ? "Switch to light theme" : "Switch to dark theme"}
              onClick={() => setTheme(theme() === "dark" ? "light" : "dark")}
            >
              {theme() === "dark" ? <SunIcon size={14} /> : <MoonIcon size={14} />}
              <span class="hidden sm:inline">{theme() === "dark" ? "Light" : "Dark"}</span>
            </Button>
          </div>
        </div>
      </header>

      <main class="flex-1 w-full max-w-[1560px] mx-auto px-5 sm:px-8 py-10 pb-24 min-w-0">
        <Show when={r().name === "project"}>
          <Project initialId={r().name === "project" ? r().id : undefined} />
        </Show>
        <Show when={r().name === "qa"}>
          <Qa initial={r().name === "qa" ? { project: r().project, vol: r().vol, ch: r().ch } : undefined} />
        </Show>
        <Show when={r().name === "lexicon"}>
          <Lexicon />
        </Show>
        <Show when={r().name === "settings"}>
          <Settings />
        </Show>
        <Show when={r().name === "monitor"} fallback={<Show when={r().name === "overview"}><Overview /></Show>}>
          <Monitor initialId={r().id} />
        </Show>
      </main>
    </div>
  );
}
