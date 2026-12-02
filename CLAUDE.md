# AGENTS.md — shoya project skill

`shoya` (書屋) is a Rust TUI/GUI app that translates English web-novel chapters
into German (Thai and English targets are also supported). It imports an EPUB,
runs a three-agent LLM pipeline (Orchestrator · Translator · Reviewer, plus an
optional asymmetric Repair slot) over OpenAI-compatible providers, and exports
lossless EPUB3/DOCX/Markdown. Rust edition 2024. Upstream: `altqx/honya`
(Apache-2.0); `shoya` keeps the license and the attribution.

Binary name is `shoya`. The on-disk config directory is still `honya`
(`~/.config/honya/config.json`, `XDG_CONFIG_HOME`-aware) for compatibility —
do not rename it. See `docs/` for the full manual; the root `README.md` is the
entry point.

## Commands

```sh
cargo run --release --locked        # launch the TUI in the current directory (= the "shelf")
cargo run --release --locked -- --gui   # native desktop UI instead of the TUI
cargo test --locked                 # full suite (mock clients, no key needed)
cargo test --locked <name>          # single test
cargo clippy --all-targets --locked -- -D warnings   # required clean before finishing
```

`shoya update | --version | --help | doctor` run before the UI and need no key.
The ignored live test spends real budget and needs a shelf:
`SHOYA_LIVE_SHELF=/path/to/shelf cargo test --release live_translate_single_untranslated_chapter -- --ignored --nocapture`.

Running the app needs a provider key, resolved in order: `HONYA_*` env
(`HONYA_API_KEY` / `OPENROUTER_API_KEY`, `HONYA_OPENCODE_API_KEY` /
`OPENCODE_API_KEY`, …) → saved `config.json` → interactive startup prompt.
Never paste real keys into docs, tests, or commits; tests redirect
`XDG_CONFIG_HOME` so fixtures never touch the real config.

## Pipeline invariants (do not break these)

- `ChapterPreSync` (default) makes exactly one bundled terminology turn per
  chapter before any chunk translates; `PerChunk` is the legacy mode.
  Per-chunk metadata turns are skipped when the translator reported nothing
  new and every name-like token is already indexed (stopword + frequency
  prefilter in `agents/pipeline.rs`).
- Parallel chunks run in a `JoinSet` + semaphore pool (`parallel_workers`
  default 3, `worker_stagger_ms` default 400) and commit through streaming
  Ordered Commit — disk order is always chunk order, never finish order.
- The deterministic guard in `agents/audit.rs` runs in-process (< 1 ms) and
  screens every chunk; `ReviewMode::GuardFallback` (default) grants one repair
  call on FAIL. Span repair fixes exactly one paragraph per turn
  (1-turn limit); multi-span failures fall back to a full-draft repair.
- Provider payloads for non-reasoning models omit `reasoning`/`effort`
  entirely (`skip_serializing_if`); `translator_max_tokens` is source×4
  clamped to [4096, 16384]. `Effort::Off` stays off on the wire.
- Writes are atomic (`temp → flush → rename`); `VOLUME_BIBLE.md` is capped at
  40 lines and `STYLE.md` + bible form a static KV-cache prefix.
- No Python, no SQLite, no heavy new dependencies — pure Rust.

## Model routing

`ModelSet` (`model.rs`): `orchestrator`, `translator`, `reviewer`, `refine`,
plus optional asymmetric `repair`. Each slot picks its own `Provider`
(OpenRouter, Tokenrouter, Google, Cloudflare, Codex, `opencode-go`) plus model
id and optional `effort` (`minimal`…`xhigh`). Code defaults are Gemini flash
ids on OpenRouter (`google/gemini-3.5-flash` orchestrator,
`google/gemini-3-flash-preview` translator, `google/gemini-3.1-flash-lite`
reviewer); per-project sets override the global `AppConfig.models`.

## Workspace layout (source of truth: `workspace/mod.rs`)

- Shelf root: `PROJECT.md`, `CHARACTERS.md`, `GLOSSARY.md`, `STYLE.md`;
  per volume `Vol_NN/`: `VOLUME_BIBLE.md` + `digests.json` (map/reduce prescan
  cache), `raw/` sources, `translated/` output.
- Characters merge on exact id/JP/alias hits (bare given names auto-merge via
  suffix match); the Orchestrator must always file the bare given name of a
  first+surname person in `aliases` so the stem guard and the reader marking
  hit bare mentions too.

## TUI screens (keys `1`–`6`)

Shelf · Project · Translate · Reader · Lexicon · Refine. Settings groups:
Agents · Providers · Pipeline · Appearance · Account (+ System One (Jev)
master switch/transport/toggles). Export formats: Markdown, EPUB3 (with
Bilingual EPUB toggle mirroring source paragraphs), DOCX.

## Guardrails for agent runs

- `cargo test --locked` and the clippy line above stay green; fix failures in
  the same session, never commit red.
- Unit-test new branches (name filter, alias merge, coverage rule); no stubs,
  no `todo!()`, no dead code.
- Docs: one fact lives in exactly one place (`docs/README.md` is the index);
  document verified behavior only — never invent flags, defaults, or timings.
  After renames, grep for old anchors/paths and update every hit.
