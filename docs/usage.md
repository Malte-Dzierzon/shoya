# Usage

Daily workflows: shelf management, import, translation runs, export, and
what each TUI screen does. CLI reference is included — the CLI covers
headless/import/export/remote on purpose, everything interactive lives in the
TUI.

## Quick links

[Import](#import-an-epub) | [Translate](#translate-a-project) | [Export](#export-a-volume) | [Headless](#headless-runs) | [Launcher](#launcher-sha)

## Contents

1. [Shelf and projects](#shelf-and-projects)
2. [Import an EPUB](#import-an-epub)
3. [Translate a project](#translate-a-project)
4. [Read and refine](#read-and-refine)
5. [Export a volume](#export-a-volume)
6. [TUI screens](#tui-screens)
7. [CLI commands](#cli-commands)
8. [Launcher (`sha`)](#launcher-sha)
9. [Headless runs](#headless-runs)
10. [Remote control](#remote-control)
11. [Dashboard and ops](#dashboard-and-ops)

## Shelf and projects

The directory you launch `shoya` in is the shelf. Each subdirectory holding
`PROJECT.md` is a project; shared files at the project root —
`CHARACTERS.md`, `GLOSSARY.md`, `STYLE.md`, `images/` — apply to all its
volumes. Per volume (`Vol_NN/`) live `VOLUME.md` (metadata + run history),
`VOLUME_BIBLE.md` and `digests.json` (style/volume bible prescan),
`telemetry.jsonl`, `raw/` sources and `translated/` output. Rendered books
land in `<project>/exports/`. Press `r` (rescan) on the shelf to pick up
new files.

## Import an EPUB

Drop a source file into the shelf and rescan. EPUBs keep the full
spine-ordered pipeline below; PDF, Word (`.docx`), HTML, Markdown/Text, CSV,
JSON, and XML go through a MarkItDown-style converter instead, and obvious
`#` sections become raw chapters. Non-EPUB import degrades gracefully when a
format has no clean text layer.

For EPUBs, `shoya` extracts the archive, parses the OPF, builds the TOC
(`nav.xhtml` before NCX), classifies each spine page (mechanical classes win;
a System One judgement only fills the ambiguous gaps), segments the spine
into logical chapters (front/body/back matter, image-only pages detected),
cleanses the XHTML to Markdown, relocates every illustration into `images/`,
and scaffolds the workspace (`PROJECT.md` + chapter files under `raw/`).
Image-only chapters also get a `translated/` shell so the pipeline skips
them. Progress and failures surface as app events, not silent logs.
Non-interactive form: `shoya --import <file> [--project <name>]` (default
title is the file stem).

```mermaid
flowchart TD
    SRC[Source file in shelf] --> KIND{EPUB?}
    KIND -- Yes --> OPF[Extract + OPF parse + TOC]
    OPF --> CLS[Classify spine pages]
    CLS --> SEG[Segment into logical chapters]
    SEG --> CLT[Cleanse to Markdown + relocate images]
    KIND -- No --> CONV[Convert + split at headings]
    CLT --> RAW[Write raw/ch_NNN.md]
    CONV --> RAW
```

Diagram and text are maintained together: every node traces to
`src/app/flows/import_flow.rs`, `src/epub/parse/import.rs`,
`src/epub/parse/segment/`, `src/epub/transform/judge.rs`, and
`src/ingest/document_import.rs`.

## Translate a project

Open the project (`2`), switch to Translate (`3`), and start the run. The
pipeline translates chapter by chapter: presync → chunking → shared chapter
snapshot → bounded parallel translation → deterministic guard → selective
review gate (opt-in) / repair on failure → ordered commit to `translated/`.
A chapter that fails the guard after `max_attempts` (default 2) is committed
with a review marker instead of blocking the run — see
[Troubleshooting](troubleshooting.md#review-markers).

Chapter `Translate` runs are resumable: only hash-verified clean chunks are
skipped on re-run. Each committed chunk carries a `source-hash` marker
binding the exact source text plus the chunking params and target language,
so edited sources or changed settings retranslate exactly the affected
chunks — files written before hash markers existed are never silently
trusted. Missing or flagged chunks are always rechecked; see
[Architecture](architecture.md#pipeline-stages).

## Read and refine

- Reader (`4`) shows the finished chapter with blue markings on indexed
  glossary/character terms and review markers where the guard flagged
  something.
- Refine (`6`) re-reads a finished chapter end to end for drift and can apply
  a polishing pass with the `refine` model slot.
- Lexicon (`5`) browses `CHARACTERS.md` / `GLOSSARY.md` entries discovered by
  the Orchestrator (new names land here after each chapter presync).

## Export a volume

Export from the project as merged Markdown, EPUB3, and/or DOCX. The
`Bilingual EPUB` toggle (Settings → Pipeline) mirrors every translated
paragraph with its source paragraph in EPUB exports. The style bible and
volume bible travel with the project so exports stay consistent across runs.
Chapters with no translation, or still flagged `NeedsReview`, `Failed`, or
`Pending`, never block the render — they become human-readable warnings
instead. Non-interactive form: `shoya export --project <dir|name> [--volume
<n>] [--bilingual]` renders Markdown + EPUB + DOCX under `<project>/exports/`.

```mermaid
flowchart TD
    VOL[Finished volume] --> GTH[Gather chapters into one book]
    GTH --> GAP{Gaps or review flags?}
    GAP -- Yes --> WARN[Record warnings, keep rendering]
    GAP -- No --> RND[Render Markdown + EPUB3 + DOCX]
    WARN --> RND
    RND --> BI{Bilingual toggle?}
    BI -- Yes --> MIR[Mirror each paragraph with its source]
    BI -- No --> OUT[Write to exports/]
    MIR --> OUT
```

Diagram and text are maintained together: every node traces to
`src/export/mod.rs`, `src/export/book.rs`, `src/export/epub/render.rs`, and
`src/export/docx.rs` / `src/export/markdown.rs`.

## TUI screens

| Key | Screen | Does |
|-----|--------|------|
| `1` | Shelf | project list, rescan (`r`), open |
| `2` | Project | volumes, chapters, run status |
| `3` | Translate | run control, per-chunk progress, events |
| `4` | Reader | finished text with term + review markings |
| `5` | Lexicon | characters and glossary browser |
| `6` | Refine | coherence sweep and polish passes |

Settings groups: Agents · Providers · Pipeline · Appearance · Account. The
Pipeline group holds the System One (Jev) master switch, transport, and
per-judgement toggles; the Account tab holds no settings rows, only actions
(key sign-ins and the remote link).

## CLI commands

```bash
shoya                 # TUI in the current directory (the shelf)
shoya --headless [--project <name>] [--volume <n>] [--chapter <n> | --chapters 3,4,5]
shoya --import <file> [--project <name>]
shoya export --project <dir|name> [--volume <n>] [--bilingual]
shoya --remote        # enable web remote control for this session
shoya update          # self-update (aliases: self-update, upgrade)
shoya install-launcher [--prefix DIR] [--force] [--dry-run]   # link the sha launcher (once, for cargo-install users)
shoya --version, -V   # print the version
shoya --help, -h      # show help
shoya doctor          # environment and config diagnostics
```

## Launcher (`sha`)

`sha` wraps the same binary for daily use — no flags to memorize:

```bash
sha                        # TUI (builds first if needed)
sha web [--port N]         # dashboard (`sha stream` is the same command)
sha headless [ARGS]        # maps to `shoya --headless`
sha export [ARGS]          # render Markdown + EPUB + DOCX offline
sha import <file> [ARGS]   # import offline (maps to `shoya --import`)
sha debug [--here] [-- args] # sha TUI here + live monitor in a 2nd terminal: right = live log (events, API + tool calls), left = call stats with live t/s + detail (`--here` runs the monitor inline; extra args go to the TUI)
sha doctor                 # diagnostics
sha update                 # self-update
sha install [--prefix DIR] # link `sha` into DIR (default `~/.local/bin`)
sha uninstall              # remove the linked `sha`
```

Anything else (`--remote`, `--version`, …) passes through to `shoya`
verbatim. `sha --help` prints this list without building anything.

Every translation run also writes a human-readable session log into the
project directory (`session-YYYYMMDD-HHMMSS-pid<PID>.log`, newest 20 kept):
one timestamped line per API call (chapter context, tokens, exact t/s,
duration, cost) and tool execution, plus a totals footer — so a hanging
or slow run can be reconstructed afterwards. `HONYA_DEBUG=0` disables
both the session log and the live monitor feed.

Installed without a checkout (`install.sh`/`install.ps1`), `sha` runs the
sibling binary from any directory — no build is attempted. `--rebuild`
needs a checkout; outside one it refuses with a hint instead of building.
`sha web` self-provisions the dashboard on first run: it downloads `web_ui/`
for the installed tag (pinned in `<prefix>/.shoya-tag`) into
`~/.local/share/shoya/<tag>/` and reuses it offline afterwards.
`SHOYA_WEB_UI_SOURCE` (dir path or URL base) overrides the download source,
e.g. for mirrors or tests.

## Headless runs

`--headless` translates the shelf queue with no TTY and exits: `--project`
picks one shelf entry (otherwise the most recently modified project runs),
`--volume <n>` narrows to one volume, `--chapter <n>` / `--chapters a,b` /
`--chapters-csv a,b` narrow to chapters. Explicit `--chapter` runs requeue
committed output first, so they retranslate from scratch; anything else
resumes (clean chunks are skipped). One run per project: a live TUI/headless
run holds `.honya.lock`, a second run refuses.

## Remote control

`--remote` enables web remote control for the session: a relay pairs the
running app with a browser via GitHub account linking (`src/remote/`). Keys
never leave the machine except through the authenticated relay channel.

## Dashboard and ops

`web_ui/` is a Streamlit dashboard (indigo theme, sidebar nav) over the same
shelf: Overview, Project, Monitor, Lexicon, QA & Reader, Settings. The live
worker count and pool health show in the sidebar; zero idle overhead.

`ops/` holds the Python-stdlib shelf tooling: `model_rotator.py` (free-model
pool: `status`, `check-and-rotate`, `rotate-next`, `reset-cooldowns`,
`failover`) and `health_watchdog.py` (locks, log, disk, optional rotator
hook, per-project + global status JSON), plus `systemd/` units
(`honya-worker.service` for `--headless`,
`honya-watchdog.service`/`.timer` every ~2.5h). Details live in
[ops/README.md](../ops/README.md), not here.

## See also

[Architecture](architecture.md) for how the pipeline works,
[Configuration](configuration.md) for every key and default, and
[Troubleshooting](troubleshooting.md) when a run stalls or flags a review.
