import { For, Show, createEffect, createSignal } from "solid-js";
import type { JSX } from "@solidjs/web";
import { api } from "../api";
import type { MonitorDto, ProjectSummary } from "../api";
import {
  BookIcon,
  Button,
  CheckLine,
  ChevronDownIcon,
  DownloadIcon,
  EmptyState,
  Field,
  LinkButton,
  MetaPills,
  Modal,
  Notice,
  PageHeader,
  PenIcon,
  PlayIcon,
  PopoverPanel,
  ProgressBar,
  RefreshIcon,
  SelectInput,
  StatusBadge,
  StatTile,
  StopIcon,
  TextArea,
  TextInput,
  TranslateIcon,
  UploadIcon,
} from "../components";
import { createStaticQuery } from "../query";
import { directionLabel, pendingCount, progressCaption, progressFraction } from "../overviewModel";

interface NoticeState {
  message: string;
  ok: boolean;
}

function errorText(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

function ImportBox(props: { onImported: (message: string) => void }): JSX.Element {
  const [file, setFile] = createSignal<File | undefined>(undefined);
  const [projectName, setProjectName] = createSignal("");
  const [loose, setLoose] = createSignal<string[]>([]);
  const [loosePick, setLoosePick] = createSignal("");
  const [looseName, setLooseName] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string | undefined>(undefined);

  const loadLoose = () => {
    api
      .importLoose()
      .then((files) => {
        setLoose(files);
        if (files.length > 0 && !files.includes(loosePick())) setLoosePick(files[0]);
      })
      .catch(() => setLoose([]));
  };
  createEffect(() => true, () => loadLoose());

  const run = async (action: () => Promise<{ message: string }>) => {
    setBusy(true);
    setError(undefined);
    try {
      const res = await action();
      props.onImported(res.message);
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div class="flex flex-col gap-4">
      <p class="m-0 text-[13px] text-(--muted) leading-[1.55]">
        Drop a source file into the shelf and run the Rust importer
        (<span class="num">--import &lt;file&gt; [--project &lt;name&gt;]</span>, exit 0 = project created).
      </p>
      <Show when={error()}>
        {(msg) => (
          <div>
            <Notice message={msg()} tone="bad" />
            <details class="mt-2">
              <summary class="text-[13px] text-(--muted) cursor-pointer">Copy-paste equivalent</summary>
              <pre class="num mt-1.5 mb-0 rounded-(--radius-sm) border border-(--border) bg-(--surface-subtle) px-3 py-2 text-[12px] whitespace-pre-wrap break-all text-(--fg-secondary)">
                {msg()}
              </pre>
            </details>
          </div>
        )}
      </Show>
      <Field label="Upload source file" hint="EPUB, PDF, DOCX, HTML, TXT or MD — saved into the shelf, then imported.">
        <input
          type="file"
          accept=".epub,.pdf,.docx,.html,.txt,.md"
          class="block w-full text-[13.5px] text-(--fg-secondary) file:mr-3 file:h-8 file:px-3 file:rounded-(--radius-sm) file:border file:border-(--border) file:bg-(--surface) file:text-(--fg) file:text-[13px] file:font-medium file:cursor-pointer hover:file:bg-(--surface-subtle)"
          onChange={(e) => setFile(e.currentTarget.files?.[0])}
        />
      </Field>
      <Field label="Project name (optional)" hint="Defaults to the file stem.">
        <TextInput
          value={projectName()}
          placeholder="Project name"
          onInput={(e) => setProjectName(e.currentTarget.value)}
        />
      </Field>
      <Button
        variant="primary"
        size="md"
        disabled={!file() || busy()}
        onClick={() =>
          file() &&
          run(() => api.importUpload(file()!.name, projectName().trim() || undefined, file()!))
        }
      >
        <UploadIcon size={15} /> Save &amp; import upload
      </Button>
      <div class="border-t border-(--border) pt-3">
        <Show
          when={loose().length > 0}
          fallback={<p class="m-0 text-[13px] text-(--muted)">No loose source files in the shelf — upload one above.</p>}
        >
          <div class="flex flex-col gap-3">
            <Field label="Or pick a file already in the shelf">
              <SelectInput value={loosePick()} onChange={(e) => setLoosePick(e.currentTarget.value)}>
                <For each={loose()}>{(name) => <option value={name}>{name}</option>}</For>
              </SelectInput>
            </Field>
            <Field label="Project name (optional)" hint="Defaults to the file stem.">
              <TextInput
                value={looseName()}
                placeholder="Project name"
                onInput={(e) => setLooseName(e.currentTarget.value)}
              />
            </Field>
            <Button
              variant="secondary"
              disabled={!loosePick() || busy()}
              onClick={() => run(() => api.importShelf(loosePick(), looseName().trim() || undefined))}
            >
              <UploadIcon size={15} /> Import selected file
            </Button>
          </div>
        </Show>
      </div>

    </div>
  );
}

// --------------------------------------------------------------- live status ---

function LiveStatus(props: { project: ProjectSummary }): JSX.Element {
  const [monitor, setMonitor] = createSignal<MonitorDto | undefined>(undefined);
  const fetchNow = () => {
    api
      .monitor(props.project.id)
      .then((dto) => setMonitor(() => dto))
      .catch(() => undefined);
  };
  createEffect(
    () => props.project.run.running,
    (running) => {
      if (!running) return;
      fetchNow();
      const timer = setInterval(fetchNow, 6000);
      return () => clearInterval(timer);
    },
  );
  const queue = () => {
    const chapters = monitor()?.checkpoint?.["chapters"];
    return Array.isArray(chapters) ? chapters.length : 0;
  };
  return (
    <div class="mt-3 rounded-(--radius-md) border border-(--border) bg-(--surface-subtle) px-4 py-3">
      <div class="flex flex-wrap items-center justify-between gap-2">
        <span class="inline-flex items-center gap-2 text-[13px] font-medium text-(--fg)">
          <StatusBadge status="running" /> Live status (auto-refresh 6s)
        </span>
        <Button variant="ghost" size="sm" onClick={fetchNow}>
          <RefreshIcon size={13} /> Re-scan now
        </Button>
      </div>
      <div class="mt-2">
        <MetaPills
          items={[
            ["pid", String(props.project.run.pid ?? monitor()?.diagnostics.run.pid ?? "—")],
            ["vol", String(monitor()?.checkpoint?.["vol"] ?? "?")],
            ["queue", `${queue()} ch`],
          ]}
        />
      </div>
      <Show
        when={(monitor()?.logs ?? []).slice(-12).join("\n")}
        fallback={<p class="m-0 mt-2 text-[13px] text-(--muted)">No log lines yet</p>}
      >
        {(tail) => (
          <pre class="num mt-2.5 mb-0 max-h-[180px] overflow-auto rounded-(--radius-sm) border border-(--border) bg-(--surface) px-3 py-2 text-[11.5px] leading-[1.5] whitespace-pre-wrap break-all text-(--fg-secondary)">
            {tail()}
          </pre>
        )}
      </Show>
    </div>
  );
}

// --------------------------------------------------------------------- card ---

function ProjectCard(props: {
  project: ProjectSummary;
  onChanged: () => void;
  onNotice: (notice: NoticeState) => void;
}): JSX.Element {
  const p = props.project;
  const [busy, setBusy] = createSignal(false);
  const [coverFailed, setCoverFailed] = createSignal(false);
  const [bioOpen, setBioOpen] = createSignal(false);
  const [bioDraft, setBioDraft] = createSignal("");
  const [bilingual, setBilingual] = createSignal(true);
  const [downloads, setDownloads] = createSignal<Record<string, boolean>>({});

  const act = async (action: () => Promise<{ message: string }>, okMessage?: string) => {
    setBusy(true);
    try {
      const res = await action();
      props.onNotice({ message: okMessage ?? res.message, ok: true });
      props.onChanged();
    } catch (err) {
      props.onNotice({ message: errorText(err), ok: false });
    } finally {
      setBusy(false);
    }
  };

  const probeDownloads = () => {
    for (const ext of ["epub", "md", "docx"]) {
      fetch(api.exportLatestUrl(p.id, ext))
        .then((res) => {
          void res.body?.cancel();
          setDownloads((prev) => ({ ...prev, [ext]: res.ok }));
        })
        .catch(() => setDownloads((prev) => ({ ...prev, [ext]: false })));
    }
  };

  const saveBio = () => {
    setBioOpen(false);
    void act(() => api.putBio(p.id, bioDraft()));
  };

  return (
    <section class="rounded-(--radius-lg) border border-(--border) bg-(--surface) px-5 py-4 shadow-(--shadow-sm)">
      <div class="grid gap-4 grid-cols-[92px_1fr] sm:grid-cols-[104px_1fr] items-start">
        <div class="min-w-0">
          <Show
            when={!coverFailed()}
            fallback={
              <div class="flex aspect-[2/3] w-[104px] max-w-full flex-col items-center justify-center gap-1.5 rounded-(--radius-md) border border-dashed border-(--border-strong) bg-(--surface-subtle) text-(--muted)">
                <BookIcon size={22} />
                <span class="text-[12px]">no cover</span>
              </div>
            }
          >
            <img
              src={api.coverUrl(p.id)}
              alt={`Cover of ${p.title}`}
              class="aspect-[2/3] w-[104px] max-w-full object-cover rounded-(--radius-md) border border-(--border)"
              onError={() => setCoverFailed(true)}
            />
          </Show>
        </div>

        <div class="min-w-0">
          <div class="flex flex-wrap items-center gap-2.5">
            <h2 class="m-0 min-w-0 truncate text-[18px] font-semibold text-(--fg)">{p.title}</h2>
            <StatusBadge status={p.run.running ? "running" : "idle"} />
            <Button
              variant="ghost"
              size="sm"
              class="ml-auto"
              aria-label="Edit synopsis"
              onClick={() => {
                setBioDraft(p.bio_body);
                setBioOpen(true);
              }}
            >
              <PenIcon size={14} /> Edit synopsis
            </Button>
          </div>
          <Show when={p.translated_title}>
            <p class="m-0 mt-1 text-[14px] text-(--muted)">{p.translated_title}</p>
          </Show>
          <p class="num m-0 mt-1.5 text-[12.5px] text-(--muted)">
            {directionLabel(p)} · {p.id} · {p.volume_count} volume{p.volume_count === 1 ? "" : "s"}
          </p>
          <Show
            when={p.bio_excerpt}
            fallback={<p class="m-0 mt-3 text-[13.5px] italic text-(--muted)">No synopsis yet — add one via Edit Synopsis.</p>}
          >
            <p class="m-0 mt-2.5 line-clamp-2 text-[13.5px] leading-[1.55] text-(--fg-secondary)">{p.bio_excerpt}</p>
          </Show>
          <div class="mt-4 max-w-[560px]">
            <ProgressBar fraction={progressFraction(p.progress)} label={progressCaption(p.progress)} />
          </div>
          <div class="mt-4 grid max-w-[560px] grid-cols-3 gap-2.5">
            <StatTile label="Done" value={String(p.progress.done)} tone={p.progress.done > 0 ? "ok" : undefined} />
            <StatTile label="Needs review" value={String(p.counts.needs_review)} tone={p.counts.needs_review > 0 ? "warn" : undefined} />
            <StatTile label="Pending" value={String(pendingCount(p.counts))} />
          </div>
          <div class="mt-5 flex flex-wrap items-center gap-2 border-t border-(--border) pt-4">
            <Button
              variant="primary"
              disabled={p.run.running || busy()}
              onClick={() => void act(() => api.run(p.id))}
            >
              <PlayIcon size={15} /> Start / Resume
            </Button>
            <Button
              variant="danger"
              disabled={!p.run.running || busy()}
              onClick={() => void act(() => api.stop(p.id))}
            >
              <StopIcon size={14} /> Stop
            </Button>
            <LinkButton variant="secondary" href={`#/project?id=${encodeURIComponent(p.id)}`}>
              <BookIcon size={15} /> Open Project
            </LinkButton>
            <LinkButton variant="secondary" href={`#/monitor?id=${encodeURIComponent(p.id)}`}>
              <TranslateIcon size={15} /> Open Monitor
            </LinkButton>
            <PopoverPanel
              label="Export"
              variant="secondary"
              icon={<DownloadIcon size={15} />}
              align="right"
              widthClass="w-[min(320px,92vw)]"
              onOpen={probeDownloads}
            >
              <div class="flex flex-col gap-3">
                <CheckLine label="Bilingual" checked={bilingual()} onChange={(e) => setBilingual(e.currentTarget.checked)} />
                <Button
                  variant="secondary"
                  disabled={busy()}
                  onClick={() => void act(() => api.exportProject(p.id, { bilingual: bilingual() }))}
                >
                  <DownloadIcon size={15} /> Export all formats
                </Button>
                <For each={["epub", "md", "docx"] as const}>
                  {(ext) => (
                    <Show when={downloads()[ext]}>
                      <a
                        href={api.exportLatestUrl(p.id, ext)}
                        class="inline-flex h-9 items-center justify-start gap-2 rounded-(--radius-sm) border border-(--border) bg-(--surface) px-3.5 text-[13.5px] font-medium text-(--fg) no-underline hover:no-underline hover:bg-(--surface-subtle)"
                      >
                        <DownloadIcon size={14} /> Download {ext === "md" ? "Markdown" : ext.toUpperCase()}
                      </a>
                    </Show>
                  )}
                </For>
              </div>
            </PopoverPanel>
          </div>
        </div>
      </div>


      <Show when={p.run.running}>
        <LiveStatus project={p} />
      </Show>

      <Modal open={bioOpen()} title="Edit synopsis" wide onClose={() => setBioOpen(false)}>
        <div class="flex flex-col gap-3">
          <p class="m-0 text-[13px] text-(--muted)">
            Bio (PROJECT.md body, <span class="num">honya:data</span> preserved)
          </p>
          <TextArea rows={10} value={bioDraft()} onInput={(e) => setBioDraft(e.currentTarget.value)} aria-label="Bio" />
          <div class="flex justify-end gap-2">
            <Button variant="secondary" onClick={() => setBioOpen(false)}>
              Cancel
            </Button>
            <Button variant="primary" disabled={busy()} onClick={saveBio}>
              Save Bio
            </Button>
          </div>
        </div>
      </Modal>
    </section>
  );
}

// -------------------------------------------------------------------- view ---

export function Overview(): JSX.Element {
  const [projects, projectsState] = createStaticQuery(() => api.projects());
  const [notice, setNotice] = createSignal<NoticeState | undefined>(undefined);
  const [importOpen, setImportOpen] = createSignal(0);

  const list = () => projects() ?? [];
  const runningCount = () => list().filter((p) => p.run.running).length;
  const subtitle = () => {
    const n = list().length;
    const base = `${n} project${n === 1 ? "" : "s"}`;
    return runningCount() > 0 ? `${base} · ${runningCount()} running` : base;
  };

  return (
    <div>
      <PageHeader
        title="Books & Projects"
        subtitle={subtitle()}
        actions={
          <>
            <PopoverPanel
              label="Import Book"
              variant="secondary"
              icon={<UploadIcon size={15} />}
              align="right"
              widthClass="w-[min(440px,94vw)]"
              onOpen={() => setImportOpen((v) => v + 1)}
            >
              <Show when={importOpen() > 0}>
                <ImportBox
                  onImported={(message) => {
                    setNotice({ message, ok: true });
                    projectsState.refetch();
                  }}
                />
              </Show>
            </PopoverPanel>
            <Button variant="secondary" size="sm" onClick={() => projectsState.refetch()}>
              <RefreshIcon size={14} /> Refresh
            </Button>
          </>
        }
      />

      <Show when={notice()}>
        {(n) => (
          <div class="mt-5">
            <Notice message={n().message} tone={n().ok ? "ok" : "bad"} />
          </div>
        )}
      </Show>
      <Show when={projectsState.error()}>
        {(msg) => (
          <div class="mt-5">
            <Notice
              message={`Could not load projects: ${msg()}`}
              tone="bad"
              action={
                <Button variant="secondary" size="sm" onClick={() => projectsState.refetch()}>
                  Retry
                </Button>
              }
            />
          </div>
        )}
      </Show>

      <div class="mt-6 flex flex-col gap-4">
        <Show
          when={!projectsState.loading() || projects()}
          fallback={<p class="text-[14px] text-(--muted)">Loading projects…</p>}
        >
          <Show
            when={list().length > 0}
            fallback={
              <EmptyState
                icon={<BookIcon size={28} />}
                title="No projects"
                detail="No projects found — import a book above or check the shelf directory."
              />
            }
          >
            <div class="grid items-start gap-4 min-[1200px]:grid-cols-2">
              <For each={list()}>
                {(project) => (
                  <ProjectCard
                    project={project}
                    onChanged={() => projectsState.refetch()}
                    onNotice={setNotice}
                  />
                )}
              </For>
            </div>
          </Show>
        </Show>

        <details class="group rounded-(--radius-md) border border-(--border) bg-(--surface) px-4 py-3">
          <summary class="inline-flex cursor-pointer items-center gap-2 text-[13.5px] font-medium text-(--fg-secondary) list-none marker:hidden">
            <ChevronDownIcon size={14} /> Shelf directory is managed in the header — change it there to rescan another shelf.
          </summary>
          <p class="m-0 mt-2 text-[13px] text-(--muted)">
            The shelf root is set at server start (<span class="num">--shelf</span>) and can be changed from the
            shelf control in the top bar. Rescan always reads the current shelf fresh.
          </p>
        </details>
      </div>
    </div>
  );
}
