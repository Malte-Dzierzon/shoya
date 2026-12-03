# Getting started

Install `shoya`, launch it, and translate the bundled sample project before
touching your own books.

## Contents

1. [Install](#install)
2. [First launch](#first-launch)
3. [Open the sample project](#open-the-sample-project)
4. [Update and version](#update-and-version)

## Install

One premise: a working Rust toolchain builds everything, no other runtime.

```bash
cargo build --release --locked
./target/release/shoya
```

`shoya` opens its TUI in the current directory — that directory *is* your
shelf (all projects live beneath it). No installer, no database.

Special cases:

- Headless server mode: `shoya --headless [--project <name>] [--volume <n>] [--chapter <n>]` translates the shelf queue with no TTY.
- Web remote control for the session: `shoya --remote`.
- No key yet: just launch — the in-app Welcome guides provider setup, or open
  the bundled sample project to explore offline.

## First launch

On first launch `shoya` asks for a provider key unless one is already visible
via environment (`HONYA_API_KEY` / `OPENROUTER_API_KEY`,
`HONYA_OPENCODE_API_KEY` / `OPENCODE_API_KEY`, and the Gemini/Cloudflare
equivalents — see [Configuration](configuration.md#providers-and-keys)) or a
previous `~/.config/honya/config.json`. Keys can be entered in Settings →
Account afterwards; the welcome flow writes them to the config file.

## Open the sample project

The repo ships a sample project for offline exploring:

1. Launch `shoya` in any empty directory (your shelf).
2. Open the sample from the shelf — screens are numbered, `1` Shelf,
   `2` Project, `3` Translate, `4` Reader, `5` Lexicon, `6` Refine.
3. Switch to Translate and run a chapter; the Reader shows the result with
   review markings where the guard flagged something.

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
