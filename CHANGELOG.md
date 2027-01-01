# Changelog

## v0.17.2 (2027-01-01)

Upgrade note: data-compatible — existing projects, configs, and
settings load unchanged; user settings and bookshelf projects are
never touched, and neither is the user-level `~/.streamlit/`
directory. After installing 0.17.2 by any path (old updater,
tarball, cargo build, install.sh), the first launch performs the
installation cleanup automatically.

### Fixed

- First-launch reconcile: installs that bypassed `shoya update`
  (an old updater pushing the new binary, a tarball, a cargo
  build) now clean themselves up on the first start of the new
  binary — a cheap stat-only scan that only acts when it finds
  work to do. Stale `shoya` binaries elsewhere on PATH are
  updated (only older copies; a newer build is never downgraded),
  copied `sha` launchers are refreshed so `sha web` runs
  `shoya web`, and pre-Item-86 Streamlit legacy is pruned —
  including remnants reduced to a `.venv`/`__pycache__` skeleton
  (the prune markers are broadened to `.venv`, `components`,
  `views`, and `__pycache__` in the updater and in
  `install.sh`/`install.ps1`).

## v0.17.1 (2026-12-25)

Upgrade note: data-compatible — existing projects, configs, and
settings load unchanged; user settings and bookshelf projects are
never touched. On the next `shoya update` after upgrading, the
installation is automatically reconciled: legacy Streamlit
artifacts are removed and copied `sha` launchers are refreshed.

### Fixed

- Self-update now updates the whole active installation instead of
  only the running binary: every `shoya` binary location the user
  launches from (including the checkout `target/release` binary the
  `sha` launcher prefers) is brought to the new build, and copied
  `sha` launchers are refreshed so `sha web` runs `shoya web`.
- Updates remove pre-Item-86 Streamlit leftovers (program-owned
  install artifacts only): `web_ui/` with its venv, the `web-ui/`
  duplicate, the `.shoya-tag` pin, and provisioned per-tag copies
  under the data dir (`~/.local/share/shoya/<tag>/`).
- `shoya update` no longer silently no-ops when the version is
  already current: it verifies the active installation layout,
  repairs stale binaries/launchers, removes legacy structures, and
  reports what it changed.
- `install.sh` / `install.ps1` prune the same legacy artifacts from
  the install prefix when installing.

## v0.17.0 (2026-12-24)

Upgrade note: data-compatible — existing projects, configs, and
settings load unchanged; runtime paths (`~/.config/honya/`), markers
(`honya:data`), and CLI flags are unchanged. Users of the old
Streamlit backend switch to `shoya web` (see Changed below).

### Changed

- Streamlit `web_ui/` is removed entirely. The web UI now runs only
  via `shoya web` (Axum server with the Solid frontend embedded in
  the binary); `sha web` delegates to `shoya web` and no longer
  provisions a Python/Streamlit environment.
- Volume scan is scoped to the queued chapters instead of reading
  every raw chapter from chapter 1: it resumes from the persisted
  per-window progress, and a queue inside already-covered scope
  scans only its uncovered horizon delta (or nothing) instead of
  rescanning from chapter 1 — a single-chapter start no longer
  pays the ~8-minute full-volume scan lead-in.

### Fixed

- Lexicon sync round budget raised from 2 to 3: the closing
  tool-call-free stop round was counted against the cap, so the
  documented upserts (+ optional recap) flow could never finish
  cleanly and was logged as a skipped sync.
- Structured-layer failures are now reported on the debug bus as
  `ok=false` with a stable `structured_*` reason instead of a
  transport-level `ok=true`, so bus-based failure counts no longer
  understate structured losses. Caller-visible results are
  unchanged.

## v0.16.0 (2026-12-20)

Upgrade note: data-compatible — existing projects, configs, and
translation-memory files load unchanged; nothing is rewritten on disk
except new additive cache/telemetry files. Runtime paths
(`~/.config/honya/`), markers (`honya:data`), and CLI flags are
unchanged. Two default changes to know about: `parallel_workers` now
defaults to 6 (configs that set it explicitly keep their value), and
translation-memory fuzzy suggestions are now opt-in only
(`SHOYA_TM_FUZZY=1` / `--tm-fuzzy`).

### Added

- New Solid web UI (`shoya web`): a local Axum server with a Solid
  frontend embedded in the binary, at full parity with the dashboard —
  overview/import, project view, live monitor (pipeline stepper,
  presync badge, telemetry, structured logs), settings, lexicon
  (glossary/characters/style rules), QA review, and reader. Writes go
  through the same run-lock guard as the TUI.
- Presync classification cache: union-classification verdicts are
  cached per candidate across restarts (keyed by prompt/schema hash,
  bible/style salt, provider/model, and chapter hash) and revalidated
  against the current chapter text; enrichment still runs fresh, and a
  corrupt cache file is a transparent miss.
- Debug bus expansion: phase/guard/coverage/TM-hit records and a
  snapshot with per-chapter stages, recent finishes, and call stats
  (additive, wire v1) — the basis for the monitor's honest state and
  for offline pipeline measurement.
- Window scan applies incrementally per chapter and persists
  progressively, and presync/window-scan now show as the active run
  phase instead of looking idle.

### Changed

- Presync union classification overlaps with `buffered(3)` like window
  extraction (results still consumed strictly in batch order, and
  `max_calls` is capped up front to the fetched batches — no
  speculative spend).
- `parallel_workers` default 3 → 6 (measured A/B on chapters 3–5:
  wall time −17 %, shorter queue waits, fewer needs-review chapters,
  no added 429s).
- Translation-memory fuzzy matching is default-off: corpus scores sat
  at 0–7 % against a 50 % gate while costing 100–200 ms per chapter.
  Opt in via `SHOYA_TM_FUZZY=1` / `--tm-fuzzy`; the scan is capped at
  256 candidates per query. Exact-match replay is unchanged.
- Long 429 quota windows now park chunks permit-free instead of
  polling inside the worker permit (short holds still throttle in the
  hold loop; real 429s still fail fast at the call site).
- German stem/term guard checks now match on token boundaries instead
  of substrings: short terms no longer fire inside unrelated words
  (stem findings −70 % on the reference corpus, no exact token hit
  lost). TUI and web polish throughout: monitor log source labelled
  (structured vs. fallback tail), honest current-state/prepass
  display, translator output budget raised against length truncations.

### Fixed

- Web: the synopsis dialog rendered empty — saving from it would have
  deleted the synopsis text. The dialog now shows and preserves the
  value; plus doctor ANSI-noise, unreadable disabled labels, and
  layout/overflow nits in lexicon, QA, and reader views.
- LLM: a route that rejects the `reasoning` parameter (HTTP 400
  `unsupported_parameter`) is now remembered per provider+model route,
  so later calls stop paying the rejected round-trip; the
  OpenRouter path is unchanged.
- TUI: row-action glyph leaks, empty log state, about-text truncation,
  and narrow-terminal reserves; the auto-unresolved warning now fires
  once per process instead of once per occurrence.

## v0.15.0 (2026-12-19)

Upgrade note: data-compatible — existing projects load unchanged (the
`literary_profile` bool keeps parsing and now maps to the new domain
profile field; nothing is rewritten on disk). Runtime paths, markers, and
CLI flags are unchanged. One removal to note: the optional `ops/`
background automation (systemd units + Python model-rotation/health
scripts) is deleted; installations that enabled those units should
disable/remove them, the engine never needed them.

### Added

- Universal target-language selection: the TUI language cycle now walks
  all seven dedicated profiles (German, English, French, Japanese,
  Chinese, Korean, Thai) in both directions instead of only de/en, and
  the web dashboard offers the same seven languages as preferred target.
- Domain profiles: `DomainProfile::{Literary, Generic}` replaces the
  `literary_profile` boolean (legacy bool configs still read correctly);
  Generic keeps the literary gates (bible/prepass/style/curator) off, as
  the old `false` did. Prompt composition is byte-identical per profile.
- DOCX exports now carry `w:lang` (the book's language) on every text
  run, so Word spell-checking uses the right dictionary.
- EPUB/Markdown/DOCX export headings (volume, synopsis, contents) are
  localized from the target language profile instead of falling back to
  English for non-Thai languages.

### Changed

- Background automation removed: `ops/` (systemd units, model rotator,
  health watchdog) and the matching dashboard panels (free-model
  rotation tab, watchdog/service status) are gone; the lockfile already
  recovered stale locks on its own. The NeedsReview export gate is now
  typed state instead of a warning-string match.
- Pipeline hardening: the structured-presync seed honors its kill switch
  and shares the prepass attempt budget, scanner chapter windows are
  capped (surplus defers instead of failing), volume scanner sampling
  covers mixed volumes, and the window-scan done-cache is bounded.
  Language-specific scanner/morphology dispatch (entity scan, German
  stem matching, Thai legacy cleanup) is now driven by language-profile
  fields instead of hard-coded language comparisons.

### Fixed

- `french` as a stored preferred-language value failed to parse; the
  legacy long-form language codes are now complete.
- Scheduler rate-limit gate could lose its bump under mutex contention;
  the deadline gate now always lands.

## v0.14.1 (2026-12-16)

Upgrade note: data-compatible — workspace files load unchanged (the new
memory metadata fields are additive; legacy records without a version stay
in the snapshot). Runtime paths, markers, and CLI flags are unchanged.

### Added

- Hierarchical context memory (Roadmap 5.1): characters and glossary
  entries carry additive provenance metadata — stable entity IDs,
  provenance (`confirmed_canon` / `vermutung` / `veraltet`), a canon tier
  (project → volume → chapter → scene → chunk), and the digest/bible
  version a speculative entry was derived from. Entries derived from an
  older digest or bible version are filtered out of the chapter snapshot,
  alignment, and reference scope; confirmed canon is never
  auto-invalidated. No second store or database.
- Context hierarchy wiring: the chapter snapshot exposes a borrowed
  five-level view (project, volume, chapter, scene, chunk) built from the
  existing snapshot fields and the single `volume::load` read — running
  recap, per-chapter summaries, synopsis, prepass, and excerpts carry
  their hierarchy level, and per-level token budgets cap each level's
  share of the context window without extra file reads or LLM calls.
- Dashboard visual redesign: unified dark desktop design language across
  all six pages and the app shell — shared design tokens, 4px corner
  radii throughout (no pill controls), consistent typography, spacing,
  and button hierarchy; Overview rebuilt with project cards, cover
  crops, clearer progress and statistics, and grouped actions; Project,
  Monitor, Settings, Lexicon, and QA & Reader restructured for scanning
  and density. Existing functionality, callbacks, and session keys are
  unchanged.
- Crate and module rustdoc overhaul: crate-level overview, module docs,
  and resolved intra-doc links (`cargo doc` warnings 7 → 0).

### Fixed

- Dashboard settings: removed the redundant top-level Save button; the
  lexicon style editor's undefined save handler no longer raises a
  `NameError`, and the missing-file guard is reachable for empty states.

## v0.14.0 (2026-12-15)

Upgrade note: data-compatible — translation-memory files written as v1
load exact-only, v2 adds normalized source/context metadata for fuzzy
suggestions; legacy flat `digests.json` files are rebuilt once as a
fingerprinted envelope. Runtime paths and markers are unchanged.

### Added

- Added `shoya consistency-scan <project>`: post-hoc whole-work drift scan
  against the canonical CHARACTERS/GLOSSARY mappings (forbidden renderings,
  refused glossary attempts, same-reading renames, `also_called` alias
  forms). Writes `consistency-report.json` + `.md` into the project;
  repairs are dry-run by default and `--apply` writes chapter-bounded
  replacements (archived under `reruns/`, logged to
  `consistency-fixes.jsonl`).
- Exact-match translation memory: successful translator drafts are cached
  per project (`translation-memory.json`, SHA-256 key over normalized
  source, languages, model, and a glossary/bible/style context version)
  and replayed across chapters and reruns, skipping the LLM call on a
  hit. Feedback retries always bypass the cache. Disable with
  `--no-translation-memory` or `SHOYA_NO_TRANSLATION_MEMORY=1`.
- Suggestion-only fuzzy translation-memory search (v2 metadata): near
  matches under the same context version are shown to the translator as
  reference candidates (max 3, trigram + edit-distance gates); the model
  still translates, and feedback retries bypass exact and fuzzy lookup.
- Offline literary evaluation harness: reviewer-vs-audit agreement
  (including Cohen's kappa), bypass/false-bypass counts, and a structured
  error taxonomy are aggregated into `QaReport.eval` from telemetry and
  review-reasons sidecars (fail-open; no runtime gate change).
- Deterministic narrative scene signals in chunking: POV, speaker, and
  location/transition heuristics mark scene/monologue breaks (kept out of
  the resume hash), and the previous-chunk context window is cleared at
  POV breaks so earlier POV text does not leak across a scene change.
- Terminology matching for German morphology: umlaut/plural,
  transliteration, Fugen-s and compound forms are recognised by the audit
  advisory tier and the pipeline stem guard alike; machine-checkable
  `context_rule` branches (`marker => rendering`) become hard requirements
  when the marker triggers, with serial/parallel stem parity.
- Cache telemetry: provider cached-token counts, per-chunk cache hit
  rates, and prompt-prefix fingerprints/version tags now land in pipeline
  telemetry and the debug snapshot.
- Token-budget calibration: source estimates are recalibrated per model,
  prompt kind, and script class from recorded telemetry (holdout-gated),
  falling back to the previous estimates when no factor is adopted.

### Fixed

- OpenCode Go model ids copied as `opencode-go/<id>` no longer fail with
  HTTP 400 on Zen Go endpoints: the prefix is stripped at the wire
  boundary for `opencode.ai` endpoints; other providers are untouched.
- Stale volume bibles are invalidated via a SHA-256 fingerprint over the
  chapter digests, and the new fingerprint is persisted only after the
  bible write succeeds, so a failed reduce is retried on the next run.
- Pipeline abort/window handling: finished sibling chunks are no longer
  discarded when a pool worker aborts, buffered chapters count against
  the chapter window, and the resume hash now binds the actual chunk
  slice, translator model, and `STYLE.md` fingerprint.
- Chunking no longer splits sentences on decimal or abbreviation dots
  (e.g. `3.5`, `Mr.`, initials).
- Dashboard: the `selective` review mode is selectable in the web UI, and
  unknown stored review modes are preserved instead of being silently
  replaced on save.

## v0.13.0 (2026-12-13)

Branding release: the product is now `shoya` everywhere users see it.
Upgrade note: fully data-compatible — `~/.config/honya/` (+ `~/.cache/honya/`),
file markers, `honya:data` blocks, `.honya.lock`, and checkpoint fields are
unchanged. Nothing to do: update and keep working.

### Added

- `SHOYA_*` environment variables as the new standard across API keys,
  config/session/shelf paths, display, remote control, and update behavior;
  existing `HONYA_*` variables keep working as a deprecated fallback.

### Changed

- Product branding `honya` → `shoya` across `--help`, `--version`,
  `doctor`/`update`/export output, error messages, update notes, the Settings
  and doctor surfaces, the dashboard, and the docs.
- Package repository and homepage now point to
  `github.com/Malte-Dzierzon/shoya`; the About card links there instead of
  the old brand domain.

### Fixed

- Release builds now honor `SHOYA_GITHUB_CLIENT_ID` from CI.
- Windows CI configuration and environment handling repaired.
- TUI: live progress counters, narrow-terminal layout, and export parity.
- Closed documentation gaps carried over from the previous release.

## v0.12.0 (2026-12-12)

- Consolidated codebase release: EPUB spine pipeline, three-agent LLM
  pipeline over OpenRouter-compatible providers, TUI + dashboard,
  self-update from GitHub Releases.
