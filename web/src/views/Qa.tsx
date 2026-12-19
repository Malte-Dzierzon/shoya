import { For, Show, createEffect, createMemo, createSignal } from "solid-js";
import type { JSX } from "@solidjs/web";
import { api } from "../api";
import type { QaChapterView } from "../api";
import {
  AlertIcon,
  BookIcon,
  Button,
  CheckLine,
  ChevronLeftIcon,
  ChevronRightIcon,
  EmptyState,
  MetaPills,
  Notice,
  PageHeader,
  RefreshIcon,
  SegmentedControl,
  SelectInput,
  StatTile,
  StatusBadge,
  TextArea,
} from "../components";
import { createQuery, createStaticQuery } from "../query";
import {
  chapterLabel,
  diagnosisBullets,
  displayLines,
  filterQaChapters,
  qaStatus,
  segmentLine,
} from "../qaModel";

export interface QaInitial {
  project?: string;
  vol?: number;
  ch?: number;
}

function errorText(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

function chapterKey(ch: QaChapterView): string {
  return `${ch.project_id}|${ch.volume}|${ch.chapter}`;
}

const FILTER_ITEMS = [
  { value: "flagged", label: "NeedsReview only" },
  { value: "all", label: "All chapters" },
];

export function Qa(props: { initial?: QaInitial }): JSX.Element {
  const [list, listState] = createStaticQuery(() => api.qaList());
  const [needsReviewOnly, setNeedsReviewOnly] = createSignal(true);
  const [showMarkers, setShowMarkers] = createSignal(false);
  const [selectedKey, setSelectedKey] = createSignal<string>("");
  const [initialApplied, setInitialApplied] = createSignal(false);
  const [notice, setNotice] = createSignal<{ message: string; ok: boolean } | undefined>(undefined);
  const [busy, setBusy] = createSignal(false);
  const [draft, setDraft] = createSignal("");

  const chapters = createMemo(() => list()?.chapters ?? []);
  const visible = createMemo(() => filterQaChapters(chapters(), needsReviewOnly()));

  // Preselection from the Project view (`?project&vol&ch`): pick first,
  // widening the filter when the chapter is not flagged.
  createEffect(
    () => list(),
    (dto) => {
      if (!dto || initialApplied()) return;
      const init = props.initial;
      if (init?.project !== undefined && init.vol !== undefined && init.ch !== undefined) {
        const found = dto.chapters.find(
          (c) => c.project_id === init.project && c.volume === init.vol && c.chapter === init.ch,
        );
        if (found) {
          if (found.has_flags) setNeedsReviewOnly(true);
          else setNeedsReviewOnly(false);
          setSelectedKey(chapterKey(found));
          setInitialApplied(true);
          return;
        }
      }
      setInitialApplied(true);
    },
  );

  // Keep the selection inside the filtered list (Streamlit session pick).
  createEffect(
    () => visible(),
    (rows) => {
      if (rows.length === 0) return;
      if (!rows.some((c) => chapterKey(c) === selectedKey())) {
        setSelectedKey(chapterKey(rows[0]));
      }
    },
  );

  const selectedIndex = createMemo(() => visible().findIndex((c) => chapterKey(c) === selectedKey()));
  const selected = createMemo(() => visible()[selectedIndex()] ?? visible()[0]);

  const [caseDto, caseState] = createQuery(
    () => selectedKey(),
    (key) => {
      const ch = chapters().find((c) => chapterKey(c) === key);
      if (!key || !ch) return Promise.reject(new Error("No chapter selected"));
      return api.qaCase(ch.project_id, ch.volume, ch.chapter);
    },
  );

  createEffect(
    () => caseDto()?.translated,
    (translated) => {
      if (translated !== undefined) setDraft(translated ?? "");
    },
  );

  const bullets = createMemo(() => {
    const dto = caseDto();
    return dto ? diagnosisBullets(dto.translated, dto.reasons) : [];
  });

  const step = (delta: number) => {
    const rows = visible();
    const idx = selectedIndex();
    const next = Math.min(rows.length - 1, Math.max(0, idx + delta));
    if (rows[next]) setSelectedKey(chapterKey(rows[next]));
  };

  const act = async (action: () => Promise<{ message: string }>) => {
    const ch = selected();
    if (!ch) return;
    setBusy(true);
    setNotice(undefined);
    try {
      const res = await action();
      setNotice({ message: res.message, ok: true });
      caseState.refetch();
      listState.refetch();
    } catch (err) {
      setNotice({ message: errorText(err), ok: false });
    } finally {
      setBusy(false);
    }
  };

  const numberedLines = (lines: string[], terms: [string, string][], fallback: [string, string][] = []) => (
    <div class="overflow-auto rounded-(--radius-sm) border border-(--border) bg-(--surface) max-h-[420px]">
      <table class="w-full border-collapse">
        <tbody>
          <For each={lines}>
            {(line, i) => (
              <tr class="border-b border-(--border) last:border-b-0">
                <td class="num w-10 px-2 py-1 text-right align-top text-[11.5px] text-(--muted) select-none">{i() + 1}</td>
                <td class="px-2 py-1 text-[13px] leading-[1.65] text-(--fg-secondary) whitespace-pre-wrap break-words">
                  <Show when={line} fallback={" "}>
                    <For each={segmentLine(line, terms, fallback)}>
                      {(seg) => (
                        <Show
                          when={seg.tip !== undefined}
                          fallback={<span>{seg.text}</span>}
                        >
                          <span title={seg.tip} class="rounded-[3px] bg-(--accent-subtle) px-px text-(--fg)">
                            {seg.text}
                          </span>
                        </Show>
                      )}
                    </For>
                  </Show>
                </td>
              </tr>
            )}
          </For>
        </tbody>
      </table>
    </div>
  );

  return (
    <div>
      <PageHeader
        title="QA & Reader"
        subtitle="Flagged chapters first — read raw against translated, clear the flag when it is fixed."
        actions={
          <Button
            variant="secondary"
            size="sm"
            onClick={() => {
              listState.refetch();
              caseState.refetch();
            }}
          >
            <RefreshIcon size={14} /> Refresh
          </Button>
        }
      />

      <Show when={notice()}>
        {(n) => (
          <div class="mt-5">
            <Notice message={n().message} tone={n().ok ? "ok" : "bad"} />
          </div>
        )}
      </Show>
      <Show when={caseState.error()}>
        {(msg) => (
          <div class="mt-5">
            <Notice
              message={`Could not load chapter: ${msg()}`}
              tone="bad"
              action={
                <Button variant="secondary" size="sm" onClick={() => caseState.refetch()}>
                  Retry
                </Button>
              }
            />
          </div>
        )}
      </Show>

      <Show
        when={list()}
        fallback={<p class="mt-6 text-[14px] text-(--muted)">{listState.loading() ? "Loading chapters…" : ""}</p>}
      >
        {(dto) => (
          <>
            <div class="mt-5 grid grid-cols-2 gap-2.5 max-w-[480px]">
              <StatTile label="Chapters (shelf)" value={String(dto().total)} />
              <StatTile label="Needs review" value={String(dto().flagged)} tone={dto().flagged > 0 ? "warn" : undefined} />
            </div>

            <Show
              when={dto().total > 0}
              fallback={
                <div class="mt-5">
                  <EmptyState icon={<BookIcon size={28} />} title="No projects" detail="No chapters on the shelf yet — import a book on the Overview page first." />
                </div>
              }
            >
              <div class="mt-5 flex flex-wrap items-center gap-3">
                <SegmentedControl
                  items={FILTER_ITEMS}
                  value={needsReviewOnly() ? "flagged" : "all"}
                  ariaLabel="Chapter filter"
                  onChange={(v) => setNeedsReviewOnly(v === "flagged")}
                />
                <CheckLine
                  label="Show markers"
                  checked={showMarkers()}
                  onChange={(e) => setShowMarkers(e.currentTarget.checked)}
                />
              </div>

              <Show
                when={visible().length > 0}
                fallback={
                  <div class="mt-5">
                    <EmptyState
                      icon={<AlertIcon size={28} />}
                      title="Nothing flagged"
                      detail="No chapter carries a review flag right now. Switch to “All chapters” to browse everything."
                      inCard={false}
                    />
                    <div class="mt-3">
                      <Button variant="secondary" size="sm" onClick={() => setNeedsReviewOnly(false)}>
                        Show all chapters
                      </Button>
                    </div>
                  </div>
                }
              >
                <div class="mt-4 flex flex-wrap items-center gap-2.5">
                  <Button variant="secondary" size="sm" disabled={selectedIndex() <= 0} onClick={() => step(-1)}>
                    <ChevronLeftIcon size={14} /> Prev
                  </Button>
                  <SelectInput
                    class="w-[min(460px,80vw)] flex-1"
                    value={selectedKey()}
                    aria-label="Chapter"
                    onChange={(e) => setSelectedKey(e.currentTarget.value)}
                  >
                    <For each={visible()}>
                      {(ch) => <option value={chapterKey(ch)}>{chapterLabel(ch)}</option>}
                    </For>
                  </SelectInput>
                  <Button
                    variant="secondary"
                    size="sm"
                    disabled={selectedIndex() >= visible().length - 1}
                    onClick={() => step(1)}
                  >
                    Next <ChevronRightIcon size={14} />
                  </Button>
                  <span class="num text-[12.5px] text-(--muted)">
                    {selectedIndex() + 1} / {visible().length}
                  </span>
                </div>

                <Show when={caseDto()} fallback={<p class="mt-6 text-[14px] text-(--muted)">Loading chapter…</p>}>
                  {(c) => (
                    <>
                      <section class="mt-5 rounded-(--radius-md) border border-(--border) bg-(--surface) px-5 py-4 shadow-(--shadow-sm)">
                        <div class="flex flex-wrap items-center gap-2.5">
                          <h2 class="m-0 min-w-0 truncate text-[18px] font-semibold text-(--fg)">
                            {c().title || "(untitled)"}
                          </h2>
                          <StatusBadge status={qaStatus(selected()!)} />
                        </div>
                        <div class="mt-2">
                          <MetaPills
                            items={[
                              ["project", c().project_id],
                              ["volume", String(c().volume)],
                              ["chapter", String(c().chapter)],
                              ["kind", c().kind],
                            ]}
                          />
                        </div>
                      </section>

                      <Show when={bullets().length > 0}>
                        <section class="mt-4 rounded-(--radius-md) border border-(--warn-border) bg-(--warn-subtle) px-5 py-4">
                          <h2 class="m-0 inline-flex items-center gap-2 text-[14px] font-semibold text-(--warn)">
                            <AlertIcon size={15} /> Diagnoses
                          </h2>
                          <ul class="m-0 mt-2.5 flex flex-col gap-1.5 pl-5 text-[13.5px] leading-[1.55] text-(--fg-secondary)">
                            <For each={bullets()}>{(b) => <li>{b}</li>}</For>
                          </ul>
                        </section>
                      </Show>

                      <div class="mt-4 grid gap-4 xl:grid-cols-2">
                        <section class="rounded-(--radius-md) border border-(--border) bg-(--surface) px-4 py-3.5 shadow-(--shadow-sm)">
                          <h3 class="m-0 text-[13px] font-semibold uppercase tracking-[0.07em] text-(--muted)">Raw</h3>
                          <div class="mt-2.5">
                            <Show
                              when={c().raw !== null}
                              fallback={<p class="m-0 text-[13.5px] text-(--muted)">(missing)</p>}
                            >
                              {numberedLines(displayLines(c().raw ?? "", showMarkers()), c().raw_terms)}
                            </Show>
                          </div>
                        </section>
                        <section class="rounded-(--radius-md) border border-(--border) bg-(--surface) px-4 py-3.5 shadow-(--shadow-sm)">
                          <h3 class="m-0 text-[13px] font-semibold uppercase tracking-[0.07em] text-(--muted)">Translated</h3>
                          <div class="mt-2.5">
                            <Show
                              when={c().translated !== null}
                              fallback={<p class="m-0 text-[13.5px] text-(--muted)">(missing)</p>}
                            >
                              {numberedLines(
                                displayLines(c().translated ?? "", showMarkers()),
                                c().tra_terms,
                                c().raw_terms,
                              )}
                            </Show>
                          </div>
                        </section>
                      </div>

                      <section class="mt-4 rounded-(--radius-md) border border-(--border) bg-(--surface) px-5 py-4 shadow-(--shadow-sm)">
                        <h2 class="m-0 text-[15px] font-semibold text-(--fg)">Edit translation</h2>
                        <p class="m-0 mt-1 text-[12.5px] text-(--muted)">
                          Saving writes the full text back (with trailing newline); approving additionally clears the
                          review flags and archives the sidecar.
                        </p>
                        <div class="mt-3">
                          <TextArea
                            rows={12}
                            class="num text-[13px] leading-[1.6]"
                            value={draft()}
                            aria-label="Translation text"
                            disabled={c().translated === null}
                            onInput={(e) => setDraft(e.currentTarget.value)}
                          />
                        </div>
                        <div class="mt-3 flex flex-wrap items-center gap-2">
                          <Button
                            variant="primary"
                            disabled={busy() || c().translated === null}
                            onClick={() => void act(() => api.saveTranslation(c().project_id, c().volume, c().chapter, draft()))}
                          >
                            Save Translation
                          </Button>
                          <Button
                            variant="secondary"
                            disabled={busy()}
                            onClick={() => void act(() => api.approve(c().project_id, c().volume, c().chapter))}
                          >
                            Approve &amp; Clear Flag
                          </Button>
                        </div>
                      </section>
                    </>
                  )}
                </Show>
              </Show>
            </Show>
          </>
        )}
      </Show>
    </div>
  );
}
