# Getting started

Install `shoya`, open it, and reach a first visible result in a few minutes: first offline with the bundled sample project, then with your own books once a provider key is set.

## Quick links

[Install](#install) | [Sample project](#open-the-sample-project) | [Translate](#run-one-translation) | [Your own book](#start-your-own-project)

## Contents

1. [Install](#install)
2. [First launch](#first-launch)
3. [Open the sample project](#open-the-sample-project)
4. [Run one translation](#run-one-translation)
5. [Start your own project](#start-your-own-project)
6. [Update and version](#update-and-version)

```mermaid
flowchart TD
    I[Install] --> L[Launch in an empty directory]
    L --> W[Welcome: sample, import, key, or skip]
    W --> S[Sample project: read chapters 1-2 offline]
    W --> T[Set a key: translate chapter 3]
```

Diagram and text are maintained together: every node traces to `install.sh` / `install.ps1`, the `sha` launcher, `src/app/overlay/state.rs` (`welcome_items`), and `src/workspace/io/sample.rs`.

## Install

Two paths lead to the same binaries. From a checkout, the launcher builds for you; standalone, the installer script downloads a checksum-verified archive.

**From a checkout** — the only prerequisite is a working Rust toolchain:

```bash
./sha            # TUI (builds target/release/shoya first when sources are newer)
```

```text
$ ./sha --help
Usage: sha [MODE] [ARGS]
  ./sha                     build if needed, launch TUI
  sha web [--port N] [-- extra]  dashboard (first run downloads web_ui into ~/.local/share/shoya/<tag>/; reuses offline)
  sha stream ...                alias of web (same flags)
  sha headless [ARGS]         run queue headless (maps to --headless)
  sha export [ARGS]           # render Markdown+EPUB+DOCX offline
  sha debug [--here] [-- args]  # sha here + live monitor in a 2nd terminal
  sha import <file> [ARGS]    import file offline (maps to --import)
  sha doctor | update         diagnostics / self-update
  sha --remote | --version .. passed through to shoya verbatim
  sha install [--prefix DIR] [--force]  link sha into DIR (~/.local/bin)
  sha uninstall [--prefix DIR]          remove linked sha
  sha --help | help | -h      this help (no build, no network, no venv)
Env: SHA_NO_BUILD=1 SHA_REBUILD=1 SHA_YES=1 SHA_QUIET=1 SHA_VERBOSE=1 SHA_NO_AUTO_INSTALL=1 SHOYA_WEB_UI_SOURCE=<dir|url> (mirror override for the web_ui download)
Flags: --dry-run (print only) --rebuild --yes --no-auto-install
```

`--help` answers without building anything, so it is a safe first probe. The first real launch compiles the release binary (a few minutes); later launches reuse it. The first launch also links `sha` into `~/.local/bin` automatically — opt out with `SHA_NO_AUTO_INSTALL=1`.

**Standalone** — no toolchain needed, but the archive is verified before anything is installed:

```bash
curl -fsSL https://raw.githubusercontent.com/Malte-Dzierzon/shoya/main/install.sh | sh
```

```powershell
irm https://raw.githubusercontent.com/Malte-Dzierzon/shoya/main/install.ps1 | iex
```

The installer refuses to proceed without a downloader (`curl`/`wget`), a checksum tool, and `tar`, and aborts on a checksum mismatch instead of installing anything. Options: `--version TAG` (default: latest release), `--prefix DIR` (default `~/.local/bin`), `--from-source` (clone at TAG and `cargo build --release --locked` instead — needs git + cargo), `--dry-run`, `--yes`. On Windows everything lands in `%USERPROFILE%\.shoya\bin`, added to the User PATH for the session and persistently; `sha` ships as a `sha.cmd` shim that uses Git Bash `sh` when present and falls back to `shoya.exe` directly.

**From crates.io** — for Rust users who already have cargo:

```bash
cargo install shoya
shoya install-launcher   # one-time: link sha into ~/.local/bin
```

Whichever path you took, the check is the same: `shoya --version` prints the installed version, and `shoya doctor` reports the terminal's readiness for the TUI.

## First launch

`shoya` has no database and no installer step beyond the binaries: the directory you launch it in *is* your shelf, and every project lives beneath it. So start in an empty directory:

```bash
mkdir -p ~/books && cd ~/books
shoya
```

Because no key is configured yet, the in-app Welcome (`Welcome to honya`) opens with four rows:

- **Create a sample project** — explore offline, no API key needed.
- **Import a file** — EPUB · PDF · HTML · Markdown.
- **Set OpenRouter API key** — needed to translate; other providers work too (see [Providers and keys](configuration.md#providers-and-keys)).
- **Skip** — explore on your own.

Keys can also be entered later in Settings → Account; they persist to `~/.config/honya/config.json`. Environment variables (`HONYA_API_KEY`, provider equivalents) override the saved file without touching it.

## Open the sample project

Choose the sample row. `shoya` creates `honya-sample/`, an original mini light novel with a Japanese source: two chapters already translated into Thai, one chapter still pending. No network call happens; everything is local.

Screens are numbered — `1` Shelf, `2` Project, `3` Translate, `4` Reader, `5` Lexicon, `6` Refine — and the number keys switch between them. For the first visible result, open the Reader (`4`): chapters 1 and 2 are there with review markings where the guard flagged something, and the Lexicon (`5`) already holds the characters and glossary terms the presync discovered. That is the whole loop in miniature: source in, pipeline artifacts out, browsable without a key.

## Run one translation

Translating needs a paid provider call, so this step needs a key — the Welcome's key row, `Settings → Account`, or an env override. Then switch to Translate (`3`) and start the run. Only the pending chapter 3 does real work: chapters 1 and 2 carry hash markers binding their exact source text, so the run skips them and translates just the gap.

What you should see: per-chunk progress on the Translate screen, then the finished chapter in the Reader and the new terms landed in `CHARACTERS.md` / `GLOSSARY.md`. If the chapter flags a review marker instead, that is the guard working as designed — see [Review markers](troubleshooting.md#review-markers).

## Start your own project

With the loop understood, bring your own book. Non-interactive form:

```bash
shoya --import <file> [--project <name>]
```

It imports `<file>` as a new project and exits; the default project name is the file stem. Interactively, drop the file into the shelf directory and press `r` (rescan). EPUBs keep the full spine-ordered pipeline; PDF, Word (`.docx`), HTML, Markdown/Text, CSV, JSON, and XML go through a converter instead. How the import becomes chapters, and what each screen does from there: [Import an EPUB](usage.md#import-an-epub).

## Update and version

```bash
sha update     # or: shoya update (aliases: self-update, upgrade)
```

On the stable channel this moves to the latest release. On the dev channel (Settings) it builds the latest `main` commit from source instead — slower, but current to the commit. Releases are cut from `Cargo.toml` and published to crates.io; the dev build reports its commit next to the version so you can tell what you run.

## See also

[Usage](usage.md) for daily workflows once the sample runs, and [Configuration](configuration.md#providers-and-keys) when you are ready to add a provider key.
