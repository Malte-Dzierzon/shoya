# Changelog

## Unreleased

### Changed
- **Project rename `honya` → `shoya`**: binary and crate are now `shoya` (`cargo install shoya`); the config directory stays `~/.config/honya/` for compatibility. Fork attribution to `altqx/honya` kept under Apache-2.0.
- **Documentation rework**: `README.md` rewritten from the readme-template (stack, quick start, features, configuration); new `docs/` manual (getting started, usage, architecture, configuration, troubleshooting, development); `AGENTS.md`/`CLAUDE.md` synced as the project skill; stale upstream process docs removed.

### Added
- **Streaming Ordered Commit & Zero-Call PreSync path**: Parallel chunk workers now stream results through `PoolDrain` (`pop_contiguous_ready`) and commit contiguous finished chunks to disk in index order as they complete, while `should_skip_orchestrator_turn` skips redundant per-chunk Orchestrator calls under `ChapterPreSync` or when discoveries are empty.
- **Configurable HTTP timeout & chunk-isolated stall recovery**: Added `AppConfig.request_timeout_secs` (default `120`, clamped `>= 1s` via `AppConfig::timeout()`) wired into `ClientConfig::for_endpoint`, and updated `process_chapter_watched` to re-queue only the stalled chunk instead of wiping already-committed chunks.
- **Asymmetric `ModelSet.repair` slot & targeted draft repair**: Added optional `ModelSet.repair: Option<AgentModel>` with `reviewer` fallback (`ModelSet::repair_model()`), dedicated `DRAFT`/`AUDIT` prompt builder (`build_repair_user_for_draft`), and **Repair provider / Repair model / Repair effort** fields under **Settings → Agents** (leaving them unset/Auto cleanly persists `repair: None`).
- **Deterministic German `Sie`/`Du` dialogue register guard & compound stem matching**: Added zero-regex word-boundary dialogue register checking (`german_register_findings` via `audit_character_pronoun_rules`) and inflected/compound German glossary stem matching (`missing_glossary_stems`).
- **High-Fidelity EPUB Path A clone & polish**: Original-layout EPUB cloning (`src/epub/patch.rs`) with German book typography, `<title>` and TOC synchronization, legacy shelf spine relinking (`src/epub/relink.rs`), atomic workspace writes, and export telemetry.
