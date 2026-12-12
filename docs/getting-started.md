# Getting started

Install `shoya`, launch it, and translate the bundled sample project before
touching your own books.

## Contents

1. [Install](#install)
2. [First launch](#first-launch)
3. [Open the sample project](#open-the-sample-project)
4. [Update and version](#update-and-version)

## Install

```bash
curl -fsSL https://raw.githubusercontent.com/Malte-Dzierzon/shoya/main/install.sh | sh
```

```powershell
irm https://raw.githubusercontent.com/Malte-Dzierzon/shoya/main/install.ps1 | iex
```

Installer options:

- `--version vX.Y.Z` — pin a release (default: latest).
- `--prefix DIR` — install directory (default `~/.local/bin`).
- `--from-source` — clone at TAG and `cargo build --release --locked`
  instead (needs git + cargo).
- `--dry-run` — preview without changing anything.
- `--yes` — skip the overwrite prompt.

On Windows everything lands in `%USERPROFILE%\.shoya\bin`, which is added
to the User PATH (current session + persistent). `sha` ships as a
`sha.cmd` shim: Git Bash `sh` when present, otherwise straight to
`shoya.exe`.

`sha web` needs Git Bash + Python on Windows (the `sha.cmd` shim says so
when `sh` is missing). The first `sha web` run downloads the dashboard
for the installed tag (pinned in `<prefix>/.shoya-tag`, rewritten on
every install); later runs reuse it offline.

From a checkout you only need a working Rust toolchain:

```bash
./sha            # TUI
sha web          # dashboard (`sha stream` is the same command)
sha headless     # offline queue
```

The first launch links `sha` into `~/.local/bin` automatically
(opt out with `SHA_NO_AUTO_INSTALL=1`).

From crates.io instead:

```bash
cargo install shoya
shoya install-launcher   # one-time: link sha into ~/.local/bin
```

`shoya` opens its TUI in the current directory — that directory *is* your
shelf (all projects live beneath it). No installer, no database.

No key yet: just launch — the in-app Welcome guides provider setup, or open
the bundled sample project to explore offline.

## First launch

On first launch `shoya` asks for a provider key unless one is already visible
via environment (`HONYA_API_KEY` / `OPENROUTER_API_KEY`,
`HONYA_OPENCODE_API_KEY` / `OPENCODE_API_KEY`, and the Gemini/Cloudflare
equivalents — see [Configuration](configuration.md#providers-and-keys)) or a
previous `~/.config/honya/config.json`. Keys can be entered in Settings →
Account afterwards; the welcome flow writes them to the config file.

## Open the sample project

The repo ships a bundled sample project for offline exploring — the
first-run Welcome overlay offers to create and open it
(`honya-sample`, an original mini light novel). Screens are numbered,
`1` Shelf, `2` Project, `3` Translate, `4` Reader, `5` Lexicon, `6`
Refine. Switch to Translate and run a chapter; the Reader shows the result
with review markings where the guard flagged something.

Details of every screen: [Usage](usage.md#tui-screens).

## Update and version

```bash
shoya update    # self-update to the latest release (aliases: self-update, upgrade)
shoya --version # print the version
shoya doctor    # environment and config diagnostics
```

Releases are cut by bumping `version` in `Cargo.toml` (CI auto-tags and
publishes the crate). On the dev channel (Settings) `update` builds the
latest git commit from source instead.

## See also

[Usage](usage.md) for daily workflows once the sample runs, and
[Configuration](configuration.md#providers-and-keys) when you are ready to
add a provider key.
