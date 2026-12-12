# Beispiel: `regal` (fiktiv)

Filled example for an invented project — structure only, no real names.
`regal` is a fictional Rust TUI that shelves loose ebook files into a
numbered series library. Every placeholder from `SKILL.md` resolved,
empty blocks deleted (no hero images, no gallery, no special cases).

---

<div align="center">

# regal

**Rust TUI · ebook shelf manager · checksum-verified imports**

![](https://img.shields.io/github/last-commit/Malte-Dzierzon/regal?style=flat-square&color=16242d&labelColor=070e15)
![](https://img.shields.io/badge/license-Apache--2.0-3A5078?style=flat-square&logo=apache&logoColor=ffffff&labelColor=070e15)
![](https://img.shields.io/github/v/release/Malte-Dzierzon/regal?style=flat-square&color=6A8258&labelColor=070e15)

</div>

---

## Quick start

Installs the `regal` binary plus the `re` launcher, checksum-verified.

```bash
curl -fsSL https://raw.githubusercontent.com/Malte-Dzierzon/regal/main/install.sh | sh
```

```powershell
irm https://raw.githubusercontent.com/Malte-Dzierzon/regal/main/install.ps1 | iex
```

From a checkout, in the directory that holds your ebooks:

```bash
./re            # TUI
re scan         # rescan shelf
```

---

## regal stack

| Layer | Software |
|---|---|
| Language | Rust 2024 core |
| Interface | Ratatui TUI |
| Import | EPUB (+ loose chapters) |
| Export | Sorted library tree |
| Ops | `ops/` shelf watchdog + systemd units |
| Upstream | [altqx/honya](https://github.com/altqx/honya) |

---

## Features

<details>
<summary><b>Shelf sync</b></summary>

- `src/shelf/` — scans loose files, assigns series numbers, writes checksums.
- `src/import/` — spine-order read, duplicate detection by hash.

</details>

<details>
<summary><b>Quality guards</b></summary>

- `src/guard/` — deterministic checks (< 1 ms): filename parity, hash match.

</details>

---

## Library

<details>
<summary><b>Views</b></summary>

- `src/app/` — screens Shelf `1` · Series `2` · Book `3`.

</details>

---

## Configuration

<details>
<summary><b>Paths & keys</b></summary>

- `~/.config/regal/config.json` — single config file.

</details>

Full reference (every key + default): [docs/configuration.md](docs/configuration.md).

---

## Documentation

Start at [docs/](docs/README.md): getting started, usage, configuration, troubleshooting.

---

## License

Apache-2.0 ([LICENSE](LICENSE)). Fork of [altqx/honya](https://github.com/altqx/honya) — shelf scan and TUI chrome originate upstream; series numbering is `regal` work.
