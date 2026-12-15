# Changelog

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
