# Usage

Daily workflows: shelf management, EPUB import, translation runs, export, and
what each TUI screen does. CLI reference is included — the CLI is tiny on
purpose, everything interactive lives in the TUI/GUI.

## Contents

1. [Shelf and projects](#shelf-and-projects)
2. [Import an EPUB](#import-an-epub)
3. [Translate a project](#translate-a-project)
4. [Read and refine](#read-and-refine)
5. [Export a volume](#export-a-volume)
6. [TUI screens](#tui-screens)
7. [CLI commands](#cli-commands)
8. [Remote control](#remote-control)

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
shoya --gui, -g       # native desktop UI
shoya --remote        # enable web remote control for this session
shoya update          # self-update (aliases: self-update, upgrade)
shoya --version, -V   # print the version
shoya --help, -h      # show help
shoya doctor          # environment and config diagnostics
```

## Remote control

`--remote` enables web remote control for the session: a relay pairs the
running app with a browser via GitHub account linking (`src/remote/`). Keys
never leave the machine except through the authenticated relay channel.
