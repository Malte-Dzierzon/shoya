# Development

Build, test, and contribution rules for `shoya`. Pure Rust — no Python, no
SQLite, no heavy new dependencies.

## Contents

1. [Build and gates](#build-and-gates)
2. [Repo layout](#repo-layout)
3. [Agent guardrails](#agent-guardrails)

## Build and gates

```bash
cargo build --release --locked
cargo test --locked                 # full suite, mock clients, no key needed
cargo test --locked <name>          # single test
cargo clippy --all-targets --locked -- -D warnings
```

Tests and clippy stay green; fix failures in the same session, never commit
red. The suite uses mock LLM clients throughout — the only test that spends
real budget is the ignored live test:

```bash
SHOYA_LIVE_SHELF=/path/to/shelf cargo test --release live_translate_single_untranslated_chapter -- --ignored --nocapture
```

Version is the single source of truth in `Cargo.toml`; CI auto-tags on
version change and publishes the crate (`cargo install shoya`), which needs
a `CRATES_IO_TOKEN` repo secret. The publish step is idempotent.

## Repo layout

- `src/main.rs` — CLI (`update`, `--version`, `--help`, `doctor`,
  `--gui`, `--remote`) then TUI/GUI startup.
- `src/agents/` — pipeline, translator, reviewer, repair, audit (deterministic
  guard), prompts, tools, chunking, AIMD limiter.
- `src/llm/` — OpenAI-compatible clients per provider, mock, structured
  output, retry/backoff policy.
- `src/workspace/` — shelf layout, characters, glossary, style, volume
  bible, translation state, refine sessions.
- `src/epub/` (`parse/`, `transform/`) + `src/ingest/` — EPUB parse,
  cleanse, chapter split, document import.
- `src/export/` — Markdown, EPUB3, DOCX writers.
- `src/app/` — TUI screens, settings, shelf/project state.
- `src/gui/` — native desktop UI. `src/remote/` — web remote control.
  `src/model.rs` — config, ModelSet, events. `src/config.rs` — load/save,
  key resolution. `src/ops/` (`doctor`, `update`), `src/theme/`, `src/ui/`.

## Agent guardrails

- Keep `cargo test --locked` and the clippy line above green.
- Unit-test new branches (name filter, alias merge, coverage rule); no
  stubs, no `todo!()`, no dead code.
- Prefer self-explanatory code over comments; comment only the non-obvious
  *why* in one or two lines.
- Docs live in `docs/` (index: `docs/README.md`), one fact in one place;
  document verified behavior only. After renames, grep old anchors/paths and
  update every hit; keep `git diff --check` clean.
- Never commit keys, tokens, or private paths; never touch
  `~/.config/honya/` from tests (redirect `XDG_CONFIG_HOME`).
