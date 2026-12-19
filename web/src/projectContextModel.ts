// Pure global project-context derivations (Scheibe 2): which project is
// "the current one" across Project/Monitor/Lexicon/QA, and how context
// changes map onto the existing hash routes. No Solid/DOM — node-tested.
import type { ProjectSummary, QaChapterView } from "./api.ts";

export type ContextRouteName = "overview" | "project" | "monitor" | "lexicon" | "qa" | "settings";

/** The wanted project when it exists on the shelf, else the first one. */
export function resolveContextProjectId(
  projects: readonly ProjectSummary[],
  wanted: string | undefined,
): string | undefined {
  if (wanted && projects.some((p) => p.id === wanted)) return wanted;
  return projects[0]?.id;
}

export function findProject(
  projects: readonly ProjectSummary[],
  id: string | undefined,
): ProjectSummary | undefined {
  return id ? projects.find((p) => p.id === id) : undefined;
}

/** Quiet one-line identity under the context title (slug · direction · volumes). */
export function contextMetaLine(project: ProjectSummary): string {
  const volumes = `${project.volume_count} volume${project.volume_count === 1 ? "" : "s"}`;
  return `${project.id} · ${project.source_language} → ${project.target_language} · ${volumes}`;
}

/**
 * Hash for switching the global context while staying on the current
 * view. Project/Monitor already key their selection off `?id=` and
 * Lexicon joins them (new `?id=`, same mechanic); QA keys off
 * `?project=` — its vol/ch deep-link is dropped because it pointed at a
 * chapter of the previous project, the view then picks that project's
 * first visible chapter. Overview/Settings carry no project param, so
 * the context change does not navigate away from them.
 */
export function hashForContext(route: ContextRouteName, projectId: string): string | undefined {
  const id = encodeURIComponent(projectId);
  switch (route) {
    case "project":
      return `#/project?id=${id}`;
    case "monitor":
      return `#/monitor?id=${id}`;
    case "lexicon":
      return `#/lexicon?id=${id}`;
    case "qa":
      return `#/qa?project=${id}`;
    default:
      return undefined;
  }
}

/**
 * QA chapter pool for the context project: chapters of that project when
 * the shelf knows it, otherwise the full list (honest fallback — the
 * picker must never go empty just because the context id is stale).
 */
export function qaProjectChapters(
  chapters: readonly QaChapterView[],
  projectId: string | undefined,
): QaChapterView[] {
  if (!projectId) return [...chapters];
  const own = chapters.filter((c) => c.project_id === projectId);
  return own.length > 0 ? own : [...chapters];
}
