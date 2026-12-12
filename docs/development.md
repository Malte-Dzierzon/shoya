# Development

Build, test, and contribution rules for `shoya`. Rust core (TUI + pipeline);
the Streamlit dashboard (`web_ui/`) and shelf tooling (`ops/`) are Python.

## Contents

1. [Build and gates](#build-and-gates)
2. [Benchmarks and parser fuzz](#benchmarks-and-parser-fuzz)
3. [Repo layout](#repo-layout)
4. [Agent guardrails](#agent-guardrails)
5. [Documentation gaps](#documentation-gaps)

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

## Benchmarks and parser fuzz

M9 baselines (AIMD transitions, scheduler admission, marker parsing) live
in `benches/m9_baselines.rs` and are checked against the committed
`benches/baselines/m9.json`: a bench slower than 4× its baseline fails,
so CI catches real regressions without flaking on noisy runners. Short by
default (each bench well under a second):

```bash
cargo bench
SHOYA_FULL_SOAK=1 cargo bench        # full soak: bench counts ×50, fuzz 200k cases
SHOYA_BENCH_ITERS=N cargo bench      # override the short bench counts
SHOYA_UPDATE_BASELINES=1 cargo bench # refresh benches/baselines/m9.json, then commit the diff
```

Refreshing baselines is a deliberate manual step — run it, inspect the
diff, then commit the file.

`tests/m9_paths.rs` pins one integration test per M1–M8 milestone through
the public API (`m1_…` … `m8_…`; sandbox temp dirs only, no network, no
secrets). `tests/m9_fuzz_markers.rs` feeds ~2k deterministic PRNG cases —
pure random bytes, mutated `tests/corpus/` seeds, marker-fragment splices
— through every marker/sidecar parser plus the review-reasons sidecar
JSON; arbitrary bytes must never panic (`SHOYA_FULL_SOAK=1` runs 200k
cases, `SHOYA_FUZZ_CASES=N` overrides the count):

```bash
cargo test --locked --test m9_paths
cargo test --locked --test m9_fuzz_markers
```

Version is the single source of truth in `Cargo.toml`; CI auto-tags on
version change and publishes the crate (`cargo install shoya`), which needs
a `CRATES_IO_TOKEN` repo secret. The publish step is idempotent.

## Repo layout

- `src/main.rs` — CLI (`update`, `--version`, `--help`, `doctor`,
  `--headless`, `--import`, `export`, `--remote`) then TUI startup.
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
- `src/remote/` — web remote control. `src/headless.rs` — headless queue
  runner, `--import`, `export`. `src/model.rs` (+ `src/model/`) — config,
  ModelSet, events. `src/config.rs` — load/save,
  key resolution. `src/ops/` (`doctor`, `update`), `src/theme/`, `src/ui/`.
- `benches/` (`m9_baselines.rs` + `baselines/m9.json`) — bench baselines;
  `tests/` (`m9_paths.rs`, `m9_fuzz_markers.rs`, `corpus/`) — milestone
  pins and parser fuzz.
- `web_ui/` — Streamlit dashboard (Overview, Project, Monitor, Lexicon,
  QA & Reader, Settings). `ops/` — model rotation, shelf watchdog, systemd
  units (see `ops/README.md`).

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

## Documentation gaps

Named areas the docs deliberately do not cover yet — pointers, not
claims. Do not document these from assumption; verify against the listed
code first.

- **Refine internals** (`src/agents/refine/`, `src/agents/pipeline/style_refine.rs`) — beyond the screen and the `refine` model slot in [Usage](usage.md#read-and-refine), pass structure and coherence-sweep triggers are unverified.
- **Lexicon curator** (`src/agents/lexicon/lore_curator.rs`, `src/agents/pipeline/curator.rs`) — post-chapter lore consolidation exists in code; its scheduling and delta rules are not documented here.
- **System One / Jev** (`src/llm/decisions.rs`, `src/model/` `SystemOne*`) — the Settings → Pipeline toggles are real ([Usage](usage.md#tui-screens)), but transports, confidence handling, and per-judgement semantics are not documented here.
- **Dashboard details** (`web_ui/views/`) — the overview in [Usage](usage.md#dashboard-and-ops) is verified; per-view behavior is not.
- **Format matrix** (`src/ingest/document_import.rs`) — the supported extension list in [Usage](usage.md#import-an-epub) is verified; per-format conversion fidelity is not.
- **`sha` monitor** (`sha` `debug` command, `src/debug_bus.rs`) — the live-monitor surface is not documented here.
- **Headless locking** (`src/lockfile.rs`, `src/headless.rs`) — the one-run-per-project rule in [Usage](usage.md#headless-runs) and [Troubleshooting](troubleshooting.md#run-locks) is verified; queue-selection internals are not.
