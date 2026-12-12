---
name: doc-skill
description: Keep shoya docs current (docs/ + mdBook + README). Use when a code change touches user-visible behavior, config keys, CLI flags, TUI screens, pipeline or guard semantics, import/export paths, or troubleshooting-relevant behavior. Maps each change to its doc files and validates links plus the mdBook build.
---

# doc-skill (shoya)

Keep `README.md`, `docs/` and the mdBook manual in sync with the code.
Source of truth for process and gates is `AGENT.md` (§2–§5); this skill
only decides **when docs are due, which file each change maps to, and how
to verify**. Docs build with mdBook (`mdbook build`, HTML in `book/`,
gitignored). No `CLAUDE.md`/`AGENTS.md` — `AGENT.md` is single source.

## When docs are due

Update docs when a change is user-visible:

- new/changed/removed config key, provider, model slot, default, or limit
- new/changed CLI flag, exit behavior, or `sha` launcher command
- new/changed TUI screen, keybinding, or Settings group/row
- changed pipeline, guard, repair, selective-review, telemetry, or
  token-budget semantics (including new timings worth quoting)
- changed import/export formats, paths, or workspace layout
- new failure mode, lock behavior, retry/backoff rule, or `doctor` check

No doc update for pure refactors, internal renames, or test-only changes
with identical observable behavior. Never invent flags, defaults, keys,
or timings — trace every claim to code, tests, or manifests.

## Change → doc-file mapping

One fact lives in exactly one place; everything else links to it.

| Code change | Doc file(s) |
|---|---|
| `model.rs` `AppConfig`, `config.rs`, `settings_defs.rs` (`SField`), overlay state, new provider/key | `docs/configuration.md` (knobs table, providers/keys, slots, modes); `docs/usage.md` only if a Settings group changed |
| CLI (`main.rs` flags, `--import`, headless, `export`, `doctor`, `update`) | `docs/usage.md` (CLI, headless, remote), `docs/getting-started.md` if install/update flow changed |
| `install.sh` / `install.ps1` / `sha` launcher | `docs/getting-started.md` (Install), `docs/usage.md` (Launcher) |
| TUI screens (`app/screens/*`, keybindings, Settings Accounts/Remote) | `docs/usage.md` (TUI screens table + groups line) |
| Pipeline, guard, repair (`agents/pipeline.rs`, `agents/audit.rs`, selective review, `telemetry.jsonl`, token budget) | `docs/architecture.md` (stages, guards, selective review, telemetry, token budget, timings) |
| Import/export (`epub/*`, `ingest/*`, `export/*`, `images/`, `Vol_NN/` layout) | `docs/usage.md` (Import, Export); `docs/architecture.md` only if stage semantics changed |
| Failures, locks, retries (`ops/doctor.rs`, `.honya.lock`, backoff, 401/403/410) | `docs/troubleshooting.md` (matching section) |
| Build, tests, layout (`Cargo.toml` version, `benches/`, gates, hooks, CI) | `docs/development.md` |
| Root `README.md` | mirror only: Quick start, stack, feature lists, config summary link to `docs/` — never duplicate a facts table |
| New docs page | `docs/README.md` (index entry) **and** `docs/SUMMARY.md` (chapter entry) in the same change — parity is mandatory, `book.toml` has `create-missing = false` |

Not versioned (gitignored, never commit as doc changes):
`book/` output, `CHANGELOG.md`, `mermaid.min.js` / `mermaid-init.js`.

## mdBook build + link check

```bash
mdbook build   # static HTML into book/ (gitignored); must pass
```

- `book.toml`: `src = "docs"`, `build-dir = "book"`,
  `create-missing = false`; Mermaid needs the `mdbook-mermaid`
  preprocessor plus local `mermaid.min.js` / `mermaid-init.js`.
- `docs/SUMMARY.md`: every entry points at an existing file, no empty
  or fictional chapters, reading order preserved.
- Links: relative `.md` paths, anchors match GitHub slugs (lowercase,
  spaces → hyphens); on heading rename, update Contents, Quick links,
  and cross-page links in the same change.
- `docs/README.md` lists every maintained page with a one-line purpose;
  no links to missing files or removed headings.

## Do / avoid / verify

Do: answer-first page openings; one H1 per page; Contents on substantial
pages; Mermaid diagram beside every documented flow (diagram + text
updated together); key names only, never key values or secrets.

Avoid: second sources for one fact; placeholder pages; invented defaults
or URLs; screenshots with secrets; committing `book/` output.

Verify: `mdbook build` green and sidebar/prev-next sane in `book/`;
`git diff --check` clean; `git status` shows no secrets or lore names;
`cargo fmt --all --check` green (hook-enforced).

## References

Load only what the change needs:

- `references/change-checklist.md` — per-change-type file checklist.
- `templates/doc-pr.md` — doc-PR report template.
