# Changelog

## Unreleased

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
