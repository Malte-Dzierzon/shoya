import { For, Show, createEffect, createMemo, createSignal } from "solid-js";
import type { JSX } from "@solidjs/web";
import { api } from "../api";
import type { ChapterView } from "../api";
import {
  BookIcon,
  Button,
  ChevronLeftIcon,
  ChevronRightIcon,
  EmptyState,
  LinkButton,
  MetaPills,
  Notice,
  PageHeader,
  PlayIcon,
  PopoverPanel,
  ProgressBar,
  RefreshIcon,
  SearchIcon,
  SegmentedControl,
  SelectInput,
  StatTile,
  StatusBadge,
  StopIcon,
  TextInput,
  TranslateIcon,
  EyeIcon,
} from "../components";
import { createQuery, createStaticQuery } from "../query";
import {
  PAGE_SIZE,
  filterChapters,
  pageSlice,
  projectStatus,
  totalSkipped,
  volumeLabel,
  volumeStripes,
} from "../projectModel";
import type { ChapterFilter } from "../projectModel";
import { directionLabel, progressCaption, progressFraction } from "../overviewModel";

function errorText(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

interface NoticeState {
  message: string;
  ok: boolean;
}

const FILTERS: { value: string; label: string }[] = [
  { value: "all", label: "All" },
  { value: "needs_review", label: "Needs Review" },
  { value: "pending", label: "Pending" },
  { value: "done", label: "Done" },
];

export function Project(props: { initialId?: string }): JSX.Element {
  const [projects, projectsState] = createStaticQuery(() => api.projects());
  const [selectedId, setSelectedId] = createSignal<string>("");
  const [volumeNumber, setVolumeNumber] = createSignal<number>(1);
  const [filter, setFilter] = createSignal<ChapterFilter>("all");
  const [queryText, setQueryText] = createSignal("");
  const [page, setPage] = createSignal(1);
  const [busy, setBusy] = createSignal(false);
  const [notice, setNotice] = createSignal<NoticeState | undefined>(undefined);
  const [bibleBody, setBibleBody] = createSignal<string | undefined>(undefined);

  // Default selection: hash pick, else first project.
  createEffect(
    () => projects(),
    (list) => {
      if (!list || list.length === 0) return;
      const current = selectedId();
      if (props.initialId && list.some((p) => p.id === props.initialId) && current !== props.initialId) {
        setSelectedId(props.initialId);
      } else if (!current || !list.some((p) => p.id === current)) {
        setSelectedId(list[0].id);
      }
    },
  );

  const [overview, overviewState] = createQuery(
    () => selectedId(),
    (id) => (id ? api.overview(id) : Promise.reject(new Error("No project selected"))),
  );

  const volumes = createMemo(() => overview()?.volumes ?? []);
  const volume = createMemo(() => volumes().find((v) => v.number === volumeNumber()) ?? volumes()[0]);

  // Keep selected volume valid when the project changes.
  createEffect(
    () => volumes(),
    (vols) => {
      if (vols.length > 0 && !vols.some((v) => v.number === volumeNumber())) {
        setVolumeNumber(vols[0].number);
      }
    },
  );
  // Reset paging on filter/search/volume/project changes.
  createEffect(
    () => [filter(), queryText(), volumeNumber(), selectedId()] as const,
    () => {
      setPage(1);
    },
  );

  const filtered = createMemo(() => {
    const vol = volume();
    return vol ? filterChapters(vol.chapters, filter(), queryText()) : [];
  });
  const paging = createMemo(() => pageSlice(filtered(), page()));
  const stripes = createMemo(() => (volume() ? volumeStripes(volume()!) : undefined));

  const act = async (action: () => Promise<{ message: string }>) => {
    setBusy(true);
    setNotice(undefined);
    try {
      const res = await action();
      setNotice({ message: res.message, ok: true });
      overviewState.refetch();
      projectsState.refetch();
    } catch (err) {
      setNotice({ message: errorText(err), ok: false });
    } finally {
      setBusy(false);
    }
  };

  const loadBible = () => {
    const vol = volume();
    if (!vol) return;
    setBibleBody(undefined);
    api
      .bible(selectedId(), vol.number)
      .then((res) => setBibleBody(res.body.slice(0, 2000)))
      .catch((err: unknown) => setBibleBody(`(could not load bible: ${errorText(err)})`));
  };

  const chapterRow = (ch: ChapterView, volNumber: number): JSX.Element => {
    const skipped = () => ch.kind !== "prose";
    return (
      <tr class="border-b border-(--border) last:border-b-0 hover:bg-(--surface-subtle)">
        <td class="num px-3 py-2.5 text-[13px] text-(--muted) whitespace-nowrap">#{String(ch.number).padStart(3, "0")}</td>
        <td class="px-3 py-2.5 text-[14px] text-(--fg) max-w-[420px]">
          <span class="block truncate" title={ch.title}>
            {ch.title || "(untitled)"}
          </span>
        </td>
        <td class="px-3 py-2.5 whitespace-nowrap">
          <StatusBadge status={ch.status} />
        </td>
        <td class="px-3 py-2.5 text-[13px] text-(--fg-secondary) whitespace-nowrap">
          {ch.has_translated ? <span class="text-(--ok) font-medium">Yes</span> : "—"}
        </td>
        <td class="px-3 py-2.5">
          <div class="flex flex-wrap items-center gap-1.5 justify-end">
            <Button
              variant="ghost"
              size="sm"
              disabled={skipped() || busy()}
              title={skipped() ? "Skipped chapters cannot be requeued" : "Requeue chapter"}
              onClick={() => void act(() => api.requeue(selectedId(), volNumber, ch.number))}
            >
              Requeue
            </Button>
            <Button
              variant="ghost"
              size="sm"
              disabled={busy()}
              onClick={() => void act(() => api.run(selectedId(), { volume: volNumber, chapter: ch.number }))}
            >
              <PlayIcon size={12} /> Translate
            </Button>
            <LinkButton
              variant="ghost"
              size="sm"
              href={`#/qa?project=${encodeURIComponent(selectedId())}&vol=${volNumber}&ch=${ch.number}`}
            >
              <EyeIcon size={13} /> Reader
            </LinkButton>
          </div>
        </td>
      </tr>
    );
  };

  return (
    <div>
      <PageHeader
        title="Project"
        subtitle="Volumes, chapters and run controls — fresh from disk on every load."
        actions={
          <Button
            variant="secondary"
            size="sm"
            onClick={() => {
              overviewState.refetch();
              projectsState.refetch();
            }}
          >
            <RefreshIcon size={14} /> Refresh
          </Button>
        }
      />

      <Show
        when={(projects() ?? []).length > 0}
        fallback={
          <div class="mt-6">
            <Show
              when={!projectsState.loading()}
              fallback={<p class="text-[14px] text-(--muted)">Loading projects…</p>}
            >
              <EmptyState
                icon={<BookIcon size={28} />}
                title="No projects"
                detail="No projects found — import a book on the Overview page first."
              />
            </Show>
          </div>
        }
      >
        <div class="mt-5 flex flex-wrap items-end gap-3">
          <label class="flex flex-col gap-1.5">
            <span class="text-[12px] font-medium text-(--fg-secondary)">Project</span>
            <SelectInput
              class="w-[min(360px,86vw)]"
              value={selectedId()}
              onChange={(e) => setSelectedId(e.currentTarget.value)}
              aria-label="Project"
            >
              <For each={projects() ?? []}>
                {(p) => (
                  <option value={p.id}>
                    {p.title} ({p.id})
                  </option>
                )}
              </For>
            </SelectInput>
          </label>
        </div>

        <Show when={notice()}>
          {(n) => (
            <div class="mt-5">
              <Notice message={n().message} tone={n().ok ? "ok" : "bad"} />
            </div>
          )}
        </Show>
        <Show when={overviewState.error()}>
          {(msg) => (
            <div class="mt-5">
              <Notice
                message={`Could not load project: ${msg()}`}
                tone="bad"
                action={
                  <Button variant="secondary" size="sm" onClick={() => overviewState.refetch()}>
                    Retry
                  </Button>
                }
              />
            </div>
          )}
        </Show>

        <Show when={overview()} fallback={<p class="mt-6 text-[14px] text-(--muted)">Loading project…</p>}>
          {(ov) => (
            <>
              <section class="mt-5 rounded-(--radius-md) border border-(--border) bg-(--surface) px-5 py-4 shadow-(--shadow-sm)">
                <div class="flex flex-wrap items-center gap-2.5">
                  <h2 class="m-0 min-w-0 truncate text-[20px] font-semibold text-(--fg)">{ov().title}</h2>
                  <StatusBadge status={projectStatus(ov().run.running, ov().counts)} />
                </div>
                <Show when={ov().translated_title}>
                  <p class="m-0 mt-1 text-[14px] text-(--muted)">{ov().translated_title}</p>
                </Show>
                <div class="mt-2.5">
                  <MetaPills
                    items={[
                      ["id", ov().id],
                      ["volumes", `${ov().volume_count} volume${ov().volume_count === 1 ? "" : "s"}`],
                      ["direction", directionLabel(ov())],
                    ]}
                  />
                </div>
                <div class="mt-3 max-w-[560px]">
                  <ProgressBar fraction={progressFraction(ov().progress)} label={progressCaption(ov().progress)} />
                </div>
                <div class="mt-3.5 flex flex-wrap items-center gap-2">
                  <Button
                    variant="primary"
                    disabled={ov().run.running || busy()}
                    onClick={() => void act(() => api.run(selectedId()))}
                  >
                    <PlayIcon size={15} /> Start / Resume
                  </Button>
                  <Button
                    variant="secondary"
                    disabled={busy() || !volume()}
                    onClick={() => volume() && void act(() => api.run(selectedId(), { volume: volume()!.number }))}
                  >
                    <TranslateIcon size={15} /> Translate Volume
                  </Button>
                  <Button
                    variant="secondary"
                    disabled={busy()}
                    onClick={() =>
                      volume() && void act(() => api.requeueNeedsReview(selectedId(), volume()!.number))
                    }
                  >
                    Requeue All
                  </Button>
                  <Button
                    variant="secondary"
                    disabled={busy() || !volume()}
                    onClick={() =>
                      volume() &&
                      void (async () => {
                        await api.requeueNeedsReview(selectedId(), volume()!.number);
                        await act(() => api.run(selectedId(), { volume: volume()!.number }));
                      })()
                    }
                    title="Requeue needs-review chapters, then start the volume"
                  >
                    <TranslateIcon size={15} /> Translate NeedsReview
                  </Button>
                  <Button
                    variant="danger"
                    disabled={!ov().run.running || busy()}
                    onClick={() => void act(() => api.stop(selectedId()))}
                  >
                    <StopIcon size={14} /> Stop
                  </Button>
                  <LinkButton variant="ghost" href={`#/monitor?id=${encodeURIComponent(selectedId())}`}>
                    <TranslateIcon size={15} /> Open Monitor
                  </LinkButton>
                </div>
                <p class="m-0 mt-2.5 text-[12.5px] text-(--muted)">
                  Skipped chapters across volumes: <span class="num">{totalSkipped(ov().volumes)}</span>
                </p>
              </section>

              <section class="mt-4 rounded-(--radius-md) border border-(--border) bg-(--surface) px-5 py-4 shadow-(--shadow-sm)">
                <div class="flex flex-wrap items-end gap-3">
                  <label class="flex flex-col gap-1.5">
                    <span class="text-[12px] font-medium text-(--fg-secondary)">Volume</span>
                    <SelectInput
                      class="w-[240px]"
                      value={String(volume()?.number ?? "")}
                      onChange={(e) => setVolumeNumber(Number(e.currentTarget.value))}
                      aria-label="Volume"
                    >
                      <For each={volumes()}>{(v) => <option value={v.number}>{volumeLabel(v)}</option>}</For>
                    </SelectInput>
                  </label>
                  <PopoverPanel
                    label="Volume Bible"
                    variant="secondary"
                    icon={<BookIcon size={15} />}
                    widthClass="w-[min(640px,94vw)]"
                    onOpen={loadBible}
                  >
                    <Show
                      when={bibleBody() !== undefined}
                      fallback={<p class="m-0 text-[13px] text-(--muted)">Loading bible…</p>}
                    >
                      <pre class="num m-0 max-h-[52dvh] overflow-auto whitespace-pre-wrap break-words text-[12px] leading-[1.55] text-(--fg-secondary)">
                        {bibleBody()}
                      </pre>
                    </Show>
                  </PopoverPanel>
                </div>

                <Show when={stripes()}>
                  {(s) => (
                    <div class="mt-4 grid grid-cols-2 sm:grid-cols-5 gap-2">
                      <StatTile label="Active" value={String(s().active)} />
                      <StatTile label="Done" value={String(s().done)} tone="ok" />
                      <StatTile label="Needs review" value={String(s().needsReview)} tone={s().needsReview > 0 ? "warn" : undefined} />
                      <StatTile label="Pending" value={String(s().pending)} />
                      <StatTile label="Skipped" value={String(s().skipped)} />
                    </div>
                  )}
                </Show>

                <div class="mt-4 flex flex-wrap items-center gap-3">
                  <SegmentedControl
                    items={FILTERS}
                    value={filter()}
                    ariaLabel="Chapter filter"
                    onChange={(v) => setFilter(v as ChapterFilter)}
                  />
                  <div class="relative flex-1 min-w-[180px] max-w-[340px]">
                    <span class="absolute left-2.5 top-1/2 -translate-y-1/2 text-(--muted) pointer-events-none">
                      <SearchIcon size={15} />
                    </span>
                    <TextInput
                      class="pl-9"
                      placeholder="Search number or title…"
                      value={queryText()}
                      onInput={(e) => setQueryText(e.currentTarget.value)}
                      aria-label="Search chapters"
                    />
                  </div>
                  <span class="num ml-auto text-[13px] text-(--muted)">
                    {filtered().length} / {volume()?.chapters.length ?? 0} chapters
                  </span>
                </div>

                <div class="mt-3 overflow-x-auto rounded-(--radius-md) border border-(--border)">
                  <table class="w-full border-collapse">
                    <thead>
                      <tr class="bg-(--surface-subtle) text-left">
                        <th class="px-3 py-2 text-[11px] font-semibold uppercase tracking-[0.07em] text-(--muted)">#</th>
                        <th class="px-3 py-2 text-[11px] font-semibold uppercase tracking-[0.07em] text-(--muted)">Title</th>
                        <th class="px-3 py-2 text-[11px] font-semibold uppercase tracking-[0.07em] text-(--muted)">Status</th>
                        <th class="px-3 py-2 text-[11px] font-semibold uppercase tracking-[0.07em] text-(--muted)">Translated</th>
                        <th class="px-3 py-2 text-[11px] font-semibold uppercase tracking-[0.07em] text-(--muted) text-right">Actions</th>
                      </tr>
                    </thead>
                    <tbody>
                      <For
                        each={paging().pageItems}
                        fallback={
                          <tr>
                            <td colspan={5} class="px-3 py-8 text-center text-[13.5px] text-(--muted)">
                              No chapters match this filter.
                            </td>
                          </tr>
                        }
                      >
                        {(ch) => chapterRow(ch, volume()?.number ?? 1)}
                      </For>
                    </tbody>
                  </table>
                </div>

                <div class="mt-3 flex items-center justify-between gap-3">
                  <span class="num text-[13px] text-(--muted)">
                    Page {paging().page} / {paging().pages} · {PAGE_SIZE} per page
                  </span>
                  <div class="flex items-center gap-2">
                    <Button
                      variant="secondary"
                      size="sm"
                      disabled={paging().page <= 1}
                      onClick={() => setPage(paging().page - 1)}
                    >
                      <ChevronLeftIcon size={14} /> Prev
                    </Button>
                    <Button
                      variant="secondary"
                      size="sm"
                      disabled={paging().page >= paging().pages}
                      onClick={() => setPage(paging().page + 1)}
                    >
                      Next <ChevronRightIcon size={14} />
                    </Button>
                  </div>
                </div>
              </section>
            </>
          )}
        </Show>
      </Show>
    </div>
  );
}
