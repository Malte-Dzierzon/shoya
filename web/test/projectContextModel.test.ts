import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  contextMetaLine,
  findProject,
  hashForContext,
  qaProjectChapters,
  resolveContextProjectId,
} from "../src/projectContextModel.ts";
import type { ProjectSummary, QaChapterView } from "../src/api.ts";

function project(id: string, overrides: Partial<ProjectSummary> = {}): ProjectSummary {
  return {
    id,
    title: `Title ${id}`,
    source_language: "ja",
    target_language: "de",
    dir: `/shelf/${id}`,
    volume_count: 3,
    progress: { status: "idle", done: 0, total: 0 },
    counts: { total: 0, done: 0, needs_review: 0, failed: 0, pending: 0, active: 0, partial: 0 },
    run: { running: false },
    bio_body: "",
    bio_excerpt: "",
    ...overrides,
  };
}

const projects = [project("alpha"), project("beta")];

describe("resolveContextProjectId", () => {
  it("keeps a wanted project that exists on the shelf", () => {
    assert.equal(resolveContextProjectId(projects, "beta"), "beta");
  });

  it("falls back to the first project for unknown/empty wishes", () => {
    assert.equal(resolveContextProjectId(projects, "gone"), "alpha");
    assert.equal(resolveContextProjectId(projects, undefined), "alpha");
    assert.equal(resolveContextProjectId(projects, ""), "alpha");
  });

  it("is undefined on an empty shelf", () => {
    assert.equal(resolveContextProjectId([], "alpha"), undefined);
  });
});

describe("findProject / contextMetaLine", () => {
  it("finds by id and names slug, direction and volumes", () => {
    assert.equal(findProject(projects, "beta")?.title, "Title beta");
    assert.equal(findProject(projects, undefined), undefined);
    assert.equal(contextMetaLine(projects[0]), "alpha · ja → de · 3 volumes");
    assert.equal(contextMetaLine(project("one", { volume_count: 1 })), "one · ja → de · 1 volume");
  });
});

describe("hashForContext", () => {
  it("re-keys project-scoped routes on ?id=", () => {
    assert.equal(hashForContext("project", "beta"), "#/project?id=beta");
    assert.equal(hashForContext("monitor", "beta"), "#/monitor?id=beta");
    assert.equal(hashForContext("lexicon", "beta"), "#/lexicon?id=beta");
  });

  it("re-keys QA on ?project= and drops the chapter deep-link", () => {
    assert.equal(hashForContext("qa", "beta"), "#/qa?project=beta");
  });

  it("does not navigate away from overview/settings", () => {
    assert.equal(hashForContext("overview", "beta"), undefined);
    assert.equal(hashForContext("settings", "beta"), undefined);
  });

  it("url-encodes the project id", () => {
    assert.equal(hashForContext("project", "a b/c"), "#/project?id=a%20b%2Fc");
  });
});

function qaChapter(projectId: string, chapter: number): QaChapterView {
  return {
    project_id: projectId,
    project_title: projectId,
    dir: `/shelf/${projectId}`,
    volume: 1,
    chapter,
    title: `Ch ${chapter}`,
    status: "done",
    kind: "prose",
    has_flags: false,
  };
}

describe("qaProjectChapters", () => {
  const chapters = [qaChapter("alpha", 1), qaChapter("alpha", 2), qaChapter("beta", 1)];

  it("restricts the QA pool to the context project", () => {
    assert.deepEqual(
      qaProjectChapters(chapters, "alpha").map((c) => c.chapter),
      [1, 2],
    );
    assert.deepEqual(
      qaProjectChapters(chapters, "beta").map((c) => c.chapter),
      [1],
    );
  });

  it("falls back to all chapters for a stale/absent context id", () => {
    assert.equal(qaProjectChapters(chapters, "gone").length, 3);
    assert.equal(qaProjectChapters(chapters, undefined).length, 3);
  });
});
