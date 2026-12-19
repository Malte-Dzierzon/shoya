# Changelog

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
