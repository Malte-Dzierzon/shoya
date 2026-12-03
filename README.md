<div align="center">

# shoya

**Rust TUI · EN→DE novel translation · deterministic guards · lossless EPUB export**

![](https://img.shields.io/github/last-commit/Malte-Dzierzon/shoya?style=flat-square&color=16242d&labelColor=070e15)
![](https://img.shields.io/badge/license-Apache--2.0-3A5078?style=flat-square&logo=apache&logoColor=ffffff&labelColor=070e15)
![](https://img.shields.io/github/v/release/Malte-Dzierzon/shoya?style=flat-square&color=6A8258&labelColor=070e15)

</div>

---

## shoya stack

| Layer | Software |
|---|---|
| Language | Rust 2024 core (Streamlit dashboard + ops helpers in Python) |
| Interface | Ratatui TUI (+ Streamlit dashboard in `web_ui/`) |
| LLM | OpenAI-compatible: OpenRouter, Tokenrouter, OpenCode Go, Google, Cloudflare |
| Import | EPUB (+ Markdown chapters) |
| Export | Markdown, EPUB3, DOCX (optional bilingual) |
| Ops | `ops/` model rotation + shelf watchdog (Python stdlib) + systemd units |
| Upstream | [altqx/honya](https://github.com/altqx/honya) |

---

## Quick start

Build once, then launch inside the directory that holds your books — it becomes the shelf.

```bash
cargo build --release --locked
./target/release/shoya
```

Special cases:

- First run without a key: the in-app Welcome guides setup, or open the bundled sample project to explore offline.
- `shoya --headless [--project <name>] [--volume <n>] [--chapter <n>]` runs the shelf queue with no TTY; `shoya --import <file>` imports offline; `shoya export --project <dir|name> [--volume <n>] [--bilingual]` exports offline; `shoya doctor` runs diagnostics; `shoya update` self-updates.
- Full manual: [docs/](docs/README.md).

---

## Features

<details>
<summary><b>Translation pipeline</b></summary>

- `src/agents/pipeline.rs` — ChapterPreSync terminology sync, ~2500-token chunks, parallel JoinSet workers, streaming Ordered Commit.
- `src/workspace/domain/volume_bible.rs` — map/reduce prescan into `digests.json` + 40-line `VOLUME_BIBLE.md`; static KV-cache prefix with `STYLE.md`.
- `src/agents/lexicon/prompts.rs` — EN→DE literary prompts with glossary locks and a bare-given-name alias rule.

</details>

<details>
<summary><b>Quality guards</b></summary>

- `src/agents/guard/audit.rs` — deterministic in-process guard (< 1 ms): paragraph parity, glossary stems, Sie/Du register.
- `src/model.rs` — asymmetric `repair` slot: 1-turn paragraph span-repair, full-draft fallback, loop watchdog with whole-chapter retranslate.
- `src/agents/lexicon/tools.rs` — Orchestrator tools that persist characters, terms, and register notes atomically.

</details>

<details>
<summary><b>Workspace & export</b></summary>

- `src/workspace/` — `PROJECT.md`, `CHARACTERS.md`, `GLOSSARY.md`, `STYLE.md` per project, `VOLUME_BIBLE.md` per volume.
- `src/export/` — merged Markdown, EPUB3, DOCX; Bilingual toggle mirrors every paragraph with its source.
- `src/app/` — screens Shelf `1` · Project `2` · Translate `3` · Reader `4` · Lexicon `5` · Refine `6`.

</details>

---

## Configuration

<details>
<summary><b>Providers & keys</b></summary>

- `~/.config/honya/config.json` — single config file (keeps the `honya` directory for compatibility).
- `HONYA_API_KEY` — env override per provider (`HONYA_OPENCODE_API_KEY`, `HONYA_GOOGLE_API_KEY`, …), checked before the saved key.

</details>

<details>
<summary><b>Model slots</b></summary>

- `src/model.rs` — `orchestrator`, `translator`, `reviewer`, `refine`, optional `repair`: each with own provider, model id, and reasoning `effort`.
- Live tuning: non-reasoning translator so the output budget goes to translation, not hidden thinking.

</details>

Full reference (every key + default): [docs/configuration.md](docs/configuration.md).

---

## Documentation

Start at [docs/](docs/README.md): getting started, usage, architecture, configuration, troubleshooting, development.

Searchable offline manual: install [mdBook](https://rust-lang.github.io/mdBook/) plus `mdbook-mermaid`, then from the repo root:

```bash
mdbook-mermaid install .
mdbook build   # HTML lands in book/ (gitignored)
mdbook serve   # live preview
```

---

## License

Apache-2.0 ([LICENSE](LICENSE)). Fork of [altqx/honya](https://github.com/altqx/honya) — EPUB pipeline and agent architecture originate upstream; EN→DE literary focus, deterministic guards, and docs are `shoya` work.
