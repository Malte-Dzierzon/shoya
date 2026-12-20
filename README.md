<div align="center">

# shoya

**Rust TUI · EN→DE novel translation · deterministic guards · lossless EPUB export**

![](https://img.shields.io/github/last-commit/Malte-Dzierzon/shoya?style=flat-square&color=16242d&labelColor=070e15)
![](https://img.shields.io/badge/license-Apache--2.0-3A5078?style=flat-square&logo=apache&logoColor=ffffff&labelColor=070e15)
![](https://img.shields.io/github/v/release/Malte-Dzierzon/shoya?style=flat-square&color=6A8258&labelColor=070e15)

</div>

---

## Quick start

```bash
curl -fsSL https://raw.githubusercontent.com/Malte-Dzierzon/shoya/main/install.sh | sh
```

```powershell
irm https://raw.githubusercontent.com/Malte-Dzierzon/shoya/main/install.ps1 | iex
```

Installs the `shoya` binary plus the `sha` launcher, checksum-verified.

From a checkout, in the directory that holds your books:

```bash
./sha            # TUI
sha web          # dashboard (`sha stream` is the same command)
sha headless     # offline queue
sha debug        # live monitor in 2nd terminal
```

---

## shoya stack

| Layer | Software |
|---|---|
| Language | Rust 2024 core + Solid web UI in `web/` (Axum server in `src/web/`) |
| Interface | Ratatui TUI (+ Solid dashboard via `shoya web` / `sha web`) |
| LLM | OpenAI-compatible: OpenRouter, Tokenrouter, OpenCode Go, Google, Cloudflare |
| Import | EPUB spine-ordered, plus PDF, Word, HTML, Text, CSV, JSON, XML via converter |
| Export | Markdown, EPUB3, DOCX (optional bilingual) |
| Ops | `src/ops/` (`doctor`, `update`, `install-launcher`) + `sha` launcher script |
| Upstream | [altqx/shoya](https://github.com/altqx/shoya) |

---

## Features

Chapter-presync terminology sync, ~2500-token chunks, parallel worker pool
with streaming ordered commit, deterministic guard with span repair and
opt-in selective review, per-volume telemetry, and lossless Markdown/EPUB3/DOCX
export. Details: [docs/architecture.md](docs/architecture.md) and
[docs/usage.md](docs/usage.md).

---

## Configuration

One JSON file (`~/.config/honya/config.json`) plus per-provider env
overrides (`SHOYA_API_KEY`, …), per-agent provider/model/effort slots, and
chapter sizing, retry, and review-mode knobs. Full reference (every key +
default): [docs/configuration.md](docs/configuration.md).

---

## Documentation

Start at [docs/](docs/README.md): getting started, usage, architecture, configuration, troubleshooting, development.

---

## AI disclaimer

This documentation was taken over and restructured with AI assistance. Content was verified against the implementation; errors may remain — please open an issue if you spot one.

## License

Apache-2.0 ([LICENSE](LICENSE)). Fork of [altqx/shoya](https://github.com/altqx/shoya) — EPUB pipeline and agent architecture originate upstream; EN→DE literary focus, deterministic guards, and docs are `shoya` work.
