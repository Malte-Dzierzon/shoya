import { For, Show, createEffect, createSignal } from "solid-js";
import type { JSX } from "@solidjs/web";
import { api } from "../api";
import type { ProjectOverview, ProjectSummary } from "../api";
import { Button, StatusBadge } from "../components";
import { createQuery, createStaticQuery } from "../query";

function progressPercent(project: ProjectSummary): number {
  const { done, total } = project.progress;
  return total > 0 ? Math.round((done / total) * 100) : 0;
}

function direction(project: ProjectSummary): string {
  return `${project.source_language} → ${project.target_language}`;
}

function ProjectRow(props: { project: ProjectSummary; selected: boolean; onSelect: () => void }): JSX.Element {
  const p = props.project;
  return (
    <button
      type="button"
      onClick={() => props.onSelect()}
      aria-pressed={props.selected ? "true" : "false"}
      class={[
        "w-full text-left border rounded-(--radius-md) px-4 py-3 transition-colors duration-120 cursor-pointer",
        props.selected
          ? "bg-(--surface) border-(--accent-border) shadow-(--shadow-sm)"
          : "bg-(--surface) border-(--border) hover:bg-(--surface-subtle)",
      ].join(" ")}
    >
      <span class="flex items-start justify-between gap-3">
        <span class="min-w-0">
          <span class="block font-semibold text-(--fg) truncate">{p.title}</span>
          <span class="block text-[13px] text-(--muted)">{direction(p)}</span>
        </span>
        <StatusBadge status={p.progress.status} />
      </span>
      <span class="block mt-2.5 h-1.5 rounded-full bg-(--surface-subtle) overflow-hidden">
        <span
          class="block h-full bg-(--accent) rounded-full"
          style={{ width: `${progressPercent(p)}%` }}
        />
      </span>
      <span class="num block mt-1.5 text-[12.5px] text-(--muted)">
        {p.progress.done} / {p.progress.total} chapters
        {p.counts.needs_review > 0 ? ` · ${p.counts.needs_review} review` : ""}
        {p.counts.failed > 0 ? ` · ${p.counts.failed} failed` : ""}
      </span>
    </button>
  );
}

function Fact(props: { label: string; value: string }): JSX.Element {
  return (
    <div class="border border-(--border) rounded-(--radius-md) bg-(--surface) px-3.5 py-2.5">
      <div class="text-[11px] font-medium uppercase tracking-[0.08em] text-(--muted)">{props.label}</div>
      <div class="num text-[17px] font-semibold text-(--fg)">{props.value}</div>
    </div>
  );
}

function Detail(props: { overview: ProjectOverview }): JSX.Element {
  const o = props.overview;
  return (
    <div>
      <div class="flex flex-wrap items-start justify-between gap-3">
        <div class="min-w-0">
          <h1 class="m-0 text-[26px] font-semibold tracking-[-0.01em] text-(--fg)">{o.title}</h1>
          <p class="m-0 mt-1 text-[14px] text-(--muted)">
            {direction(o)} · <span class="num">{o.dir}</span>
          </p>
        </div>
        <StatusBadge status={o.progress.status} size="md" />
      </div>

      <div class="mt-5 h-2 rounded-full bg-(--surface-subtle) overflow-hidden">
        <div class="h-full bg-(--accent) rounded-full" style={{ width: `${progressPercent(o)}%` }} />
      </div>

      <div class="mt-4 grid grid-cols-2 sm:grid-cols-3 lg:grid-cols-6 gap-2.5">
        <Fact label="Volumes" value={String(o.volume_count)} />
        <Fact label="Chapters" value={String(o.counts.total)} />
        <Fact label="Done" value={String(o.counts.done)} />
        <Fact label="Review" value={String(o.counts.needs_review)} />
        <Fact label="Pending" value={String(o.counts.pending)} />
        <Fact label="Failed" value={String(o.counts.failed)} />
      </div>

      <For each={o.volumes}>
        {(volume) => (
          <section class="mt-8">
            <div class="flex flex-wrap items-baseline justify-between gap-2">
              <h2 class="m-0 text-[16px] font-semibold text-(--fg)">
                Vol {String(volume.number).padStart(2, "0")}
                {volume.label ? <span class="text-(--muted) font-normal"> — {volume.label}</span> : null}
              </h2>
              <span class="num text-[12.5px] text-(--muted)">
                {volume.counts.done} done · {volume.counts.needs_review} review · {volume.counts.pending} pending ·{" "}
                {volume.counts.failed} failed
              </span>
            </div>
            <div class="mt-3 overflow-x-auto border border-(--border) rounded-(--radius-md) bg-(--surface)">
              <table class="w-full border-collapse text-[14px]">
                <thead class="bg-(--surface-subtle) border-b border-(--border)">
                  <tr>
                    <th class="text-left font-medium text-(--fg-secondary) px-4 py-2.5">Chapter</th>
                    <th class="text-left font-medium text-(--fg-secondary) px-4 py-2.5">Title</th>
                    <th class="text-left font-medium text-(--fg-secondary) px-4 py-2.5">Kind</th>
                    <th class="text-left font-medium text-(--fg-secondary) px-4 py-2.5">Status</th>
                    <th class="text-right font-medium text-(--fg-secondary) px-4 py-2.5">Chunks</th>
                  </tr>
                </thead>
                <tbody>
                  <For each={volume.chapters}>
                    {(chapter) => (
                      <tr class="border-b border-(--border) last:border-b-0">
                        <td class="num px-4 py-2.5 text-(--fg)">{chapter.number}</td>
                        <td class="px-4 py-2.5 text-(--fg)">{chapter.title}</td>
                        <td class="px-4 py-2.5 text-(--muted)">{chapter.kind}</td>
                        <td class="px-4 py-2.5">
                          <StatusBadge status={chapter.status} />
                        </td>
                        <td class="num px-4 py-2.5 text-right text-(--fg-secondary)">
                          {chapter.total_chunks > 0 ? `${chapter.committed_chunks} / ${chapter.total_chunks}` : "-"}
                        </td>
                      </tr>
                    )}
                  </For>
                </tbody>
              </table>
            </div>
          </section>
        )}
      </For>
    </div>
  );
}

export function Overview(): JSX.Element {
  const [projects, projectsState] = createStaticQuery(() => api.projects());
  const [selected, setSelected] = createSignal<string | undefined>(undefined);
  const [detail, detailState] = createQuery(
    () => selected() ?? "",
    async (id: string): Promise<ProjectOverview | undefined> => (id ? api.overview(id) : undefined),
  );

  createEffect(
    () => projects(),
    (list) => {
      if (list && list.length > 0 && selected() === undefined) {
        setSelected(list[0].id);
      }
    },
  );

  const refresh = () => {
    projectsState.refetch();
    detailState.refetch();
  };

  return (
    <div>
      <div class="flex items-end justify-between gap-4">
        <div>
          <h1 class="m-0 text-[26px] font-semibold tracking-[-0.01em] text-(--fg)">Overview</h1>
          <p class="m-0 mt-1 text-[14px] text-(--muted)">Projects on this shelf — read-only.</p>
        </div>
        <Button variant="secondary" size="sm" onClick={refresh}>
          Refresh
        </Button>
      </div>

      <div class="mt-6 grid gap-6 lg:grid-cols-[340px_1fr] items-start">
        <div class="flex flex-col gap-2.5">
          <Show
            when={projects()}
            fallback={<p class="text-[14px] text-(--muted)">Loading projects…</p>}
          >
            {(list) => (
              <Show
                when={list().length > 0}
                fallback={<p class="text-[14px] text-(--muted)">No projects found under the shelf root.</p>}
              >
                <For each={list()}>
                  {(project) => (
                    <ProjectRow
                      project={project}
                      selected={selected() === project.id}
                      onSelect={() => setSelected(project.id)}
                    />
                  )}
                </For>
              </Show>
            )}
          </Show>
        </div>

        <Show
          when={detail()}
          fallback={
            <p class="text-[14px] text-(--muted)">
              {projects() && projects()!.length === 0 ? "" : "Select a project to see its chapters."}
            </p>
          }
        >
          {(overview) => <Detail overview={overview()} />}
        </Show>
      </div>
    </div>
  );
}
