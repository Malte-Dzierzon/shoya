# Usage

Daily workflows: shelf management, EPUB import, translation runs, export, and
what each TUI screen does. CLI reference is included — the CLI covers
headless/import/export/remote on purpose, everything interactive lives in the
TUI.

## Contents

1. [Shelf and projects](#shelf-and-projects)
2. [Import an EPUB](#import-an-epub)
3. [Translate a project](#translate-a-project)
4. [Read and refine](#read-and-refine)
5. [Export a volume](#export-a-volume)
6. [TUI screens](#tui-screens)
7. [CLI commands](#cli-commands)
8. [Headless runs](#headless-runs)
9. [Remote control](#remote-control)
10. [Dashboard and ops](#dashboard-and-ops)

## Shelf and projects

The directory you launch `shoya` in is the shelf. Each subdirectory holding
`PROJECT.md` is a project; shared files at the shelf root —
`CHARACTERS.md`, `GLOSSARY.md`, `STYLE.md` — apply to all of it. Per volume
(`Vol_NN/`) live `VOLUME_BIBLE.md`, `digests.json`, `raw/` sources and
`translated/` output. Press `r` (rescan) on the shelf to pick up new files.

## Import an EPUB

Drop an `.epub` (or supported Markdown) file into the shelf and rescan.
`shoya` parses it spine-ordered, relocates illustrations, cleanses HTML to
Markdown, and scaffolds the workspace (`PROJECT.md` + chapter files under
`raw/`). Progress and failures surface as app events, not silent logs.
Non-interactive form: `shoya --import <file> [--project <name>]` (default
title is the file stem).

## Translate a project

Open the project (`2`), switch to Translate (`3`), and start the run. The
pipeline translates chapter by chapter: chunking → parallel translation →
deterministic guard → repair on failure → ordered commit to `translated/`.
A chapter that fails the guard after `max_attempts` (default 2) is committed
with a review marker instead of blocking the run — see
[Troubleshooting](troubleshooting.md#review-markers).

Chapter `Translate` runs are resumable: cleanly committed chunks are skipped
on re-run; only missing or flagged chunks are rechecked.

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
Non-interactive form: `shoya export --project <dir|name> [--volume <n>]
[--bilingual]` renders Markdown + EPUB + DOCX under `<project>/exports/`.

## TUI screens

| Key | Screen | Does |
|-----|--------|------|
| `1` | Shelf | project list, rescan (`r`), open |
| `2` | Project | volumes, chapters, run status |
| `3` | Translate | run control, per-chunk progress, events |
| `4` | Reader | finished text with term + review markings |
| `5` | Lexicon | characters and glossary browser |
| `6` | Refine | coherence sweep and polish passes |

Settings groups: Agents · Providers · Pipeline · Appearance · Account
(includes the System One (Jev) master switch, transport, and per-judgement
toggles).

## CLI commands

```bash
shoya                 # TUI in the current directory (the shelf)
shoya --headless [--project <name>] [--volume <n>] [--chapter <n> | --chapters 3,4,5]
shoya --import <file> [--project <name>]
shoya export --project <dir|name> [--volume <n>] [--bilingual]
shoya --remote        # enable web remote control for this session
shoya update          # self-update (aliases: self-update, upgrade)
shoya --version, -V   # print the version
shoya --help, -h      # show help
shoya doctor          # environment and config diagnostics
```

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
pool: `status`, `check-and-rotate`, `rotate-next`, `reset-cooldowns`) and
`health_watchdog.py` (locks, log, disk, optional rotator hook, per-project +
global status JSON), plus `systemd/` units (`honya-worker.service` for
`--headless`, `honya-watchdog.service`/`.timer` every ~2.5h). Details in
`ops/README.md`.
