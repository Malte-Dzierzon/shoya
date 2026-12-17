# Usage

Daily workflows: shelf management, import, translation runs, export, and what each TUI screen does. The CLI covers headless/import/export/remote on purpose — everything interactive lives in the TUI, so each section below says which surface to use and why.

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

Why the shelf matters: the directory you launch `shoya` in *is* the shelf — there is no database, no registry, nothing to migrate. Each subdirectory holding `PROJECT.md` is a project; everything else is derived from the files on disk.

Shared files at the project root — `CHARACTERS.md`, `GLOSSARY.md`, `STYLE.md`, `images/` — apply to all its volumes. Per volume (`Vol_NN/`) live `VOLUME.md` (metadata + run history), `VOLUME_BIBLE.md` and `digests.json` (style/volume bible prescan), `telemetry.jsonl`, `raw/` sources and `translated/` output. Rendered books land in `<project>/exports/`. Press `r` (rescan) on the shelf to pick up new files.

## Import an EPUB

### Why the import is strict about structure

Translation quality starts before the first LLM call: the pipeline needs to know which pages are story, which are front/back matter, and which are image-only — otherwise chapter splits drift and guards compare the wrong paragraphs. So EPUB import keeps the full spine order (OPF parse, TOC, page classification, logical segmentation, cleansing to Markdown, illustration relocation), while formats without a spine go through a converter and split at obvious `#` headings instead.

For EPUBs, `shoya` extracts the archive, parses the OPF, builds the TOC (`nav.xhtml` before NCB), classifies each spine page (mechanical classes win; a System One judgement only fills the ambiguous gaps), segments the spine into logical chapters (front/body/back matter, image-only pages detected), cleanses the XHTML to Markdown, relocates every illustration into `images/`, and scaffolds the workspace (`PROJECT.md` + chapter files under `raw/`). Image-only chapters also get a `translated/` shell so the pipeline skips them. Non-EPUB import degrades gracefully when a format has no clean text layer. Progress and failures surface as app events, not silent logs.

### Run it

```bash
shoya --import <file> [--project <name>]
```

The default project name is the file stem. A two-heading Markdown file shows the converter path end to end:

```text
$ shoya --import demo.md --project demo-proj
[2026-12-12T15:02:30Z] import 0/0 converting demo.md
[2026-12-12T15:02:30Z] import 0/0 markitdown · detecting format
[2026-12-12T15:02:30Z] import 0/0 markitdown · reading text
[2026-12-12T15:02:30Z] import 1/2 writing chapter 1/2
[2026-12-12T15:02:30Z] import 2/2 writing chapter 2/2
[2026-12-12T15:02:30Z] imported project 'demo-proj'
```

Expected: a new shelf entry `demo-proj/` with `PROJECT.md` and the split chapters under `raw/`; exit 0 means done, 1 means fatal. Interactively, drop the file into the shelf and press `r` — same result, no flags. Supported without EPUB: PDF, Word (`.docx`), HTML, Markdown/Text, CSV, JSON, XML.

Per-format conversion (`src/ingest/document_import.rs`; supported-summary string: `EPUB, PDF, Word (.docx), HTML, Markdown/Text, CSV, JSON, XML`):

| Extension | Converter | Fidelity notes |
|---|---|---|
| `.pdf` | `pdf-extract` text layer | scanned/image-only PDFs yield a placeholder comment plus a degraded flag — never silence |
| `.docx` | `word/document.xml` via `roxmltree` | headings, lists and tables map to Markdown; comments or math set the degraded flag |
| `.html` `.htm` `.xhtml` | `htmd` (script/style skipped) | pages with `<ruby>`/gaiji go through the shoya cleanser instead, so furigana survives |
| `.csv` | flexible CSV reader | header + rows become a Markdown table |
| `.xml` | `roxmltree` | element tree renders to nested Markdown, root tag as title |
| `.txt` `.text` `.md` `.markdown` `.json` `.jsonl` | read as text | JSON/JSONL import as raw text, not parsed |

Encoding comes from the BOM when present, otherwise auto-detection handles Shift-JIS and friends. Non-EPUB chapters split at `#` level-1 headings (a missing leading title is prepended from the file stem); image-only chapters are detected as on the EPUB path. A degraded conversion still imports but logs `<file>: MarkItDown reported a degraded conversion`. Failures stay explicit: `unsupported import format: .xyz`, `converter produced no Markdown content`, `EPUB uses shoya's spine-aware importer`. Extension matching is case-insensitive.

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

Diagram and text are maintained together: every node traces to `src/app/flows/import_flow.rs`, `src/epub/parse/import.rs`, `src/epub/parse/segment/`, `src/epub/transform/judge.rs`, and `src/ingest/document_import.rs`.

## Translate a project

### Why the run looks the way it does

A chapter moves through one pipeline — presync, chunking, shared snapshot, bounded parallel translation, deterministic guard, selective review gate (opt-in) / repair on failure, ordered commit — because two goals pull in opposite directions: chapters must translate in parallel for speed, but the output must read as one ordered book with consistent names. The presync and the shared snapshot carry the consistency; the ordered commit restores the sequence. Details: [Architecture](architecture.md#pipeline-stages).

### Run it

Open the project (`2`), switch to Translate (`3`), and start the run. A chapter that fails the guard after `max_attempts` (default 2) is committed with a review marker instead of blocking the run — see [Troubleshooting](troubleshooting.md#review-markers).

### Resume and retranslate

Chapter `Translate` runs are resumable: only hash-verified clean chunks are skipped on re-run. Each committed chunk carries a `source-hash` marker binding the exact source text plus the chunking params and target language, so edited sources or changed settings retranslate exactly the affected chunks — files written before hash markers existed are never silently trusted. Missing or flagged chunks are always rechecked; see [Architecture](architecture.md#pipeline-stages).

## Read and refine

The Reader (`4`) shows the finished chapter with markings on indexed glossary/character terms and review markers where the guard flagged something — it renders what the pipeline recorded, so a marker there always has a matching entry on the Translate screen or in the review-reasons sidecar.

Refine (`6`) re-reads a finished chapter end to end for drift and can apply a polishing pass with the `refine` model slot. Lexicon (`5`) browses `CHARACTERS.md` / `GLOSSARY.md` entries discovered by the Orchestrator (new names land here after each chapter presync).

Refine works as an agent on the on-disk project: it reads source, translation, `CHARACTERS.md` / `GLOSSARY.md` / `STYLE.md` and applies surgical edits (`edit_chapter`, `multi_edit_chapter`; `replace_across_project` first reports a dry run with `would change` before it writes `changed`). Genuine either/or questions arrive through `ask_user` — every related question goes into one call and shows as a single card — and multi-step work is tracked with `update_plan` (exactly one step `in_progress`; an empty step list clears the plan when done). Chapter-edit approval cycles with `Ctrl+Tab` through `auto` (routine fixes apply directly; risky, bulky or subjective edits ask first) → `always` (apply everything) → `ask` (every edit pauses for accept/reject). A turn runs at most 40 tool rounds; delegated `task` subagents run 120 rounds at up to 3 levels deep, and background children are always collected with `subagent_output` before the turn ends.

## Export a volume

### Why gaps never block a render

Exports are the one place where strictness would hurt: a book with one untranslated chapter should still render. So chapters with no translation, or still flagged `NeedsReview`, `Failed`, or `Pending`, never block the render — they become human-readable warnings instead. Exporting a freshly imported (still untranslated) project proves it:

```text
$ shoya export --project demo-proj
[2026-12-12T15:02:30Z] Vol.01 warning: ch_001 “Chapter One” — no translation (skipped)
[2026-12-12T15:02:30Z] Vol.01 warning: ch_002 “Chapter Two” — no translation (skipped)
[2026-12-12T15:02:30Z] exported demo-proj/exports/demo-proj_Vol_01.md
[2026-12-12T15:02:30Z] exported demo-proj/exports/demo-proj_Vol_01.epub
[2026-12-12T15:02:30Z] exported demo-proj/exports/demo-proj_Vol_01.docx
```

### Run it

```text
$ shoya export --help
shoya export — render a project without a terminal

USAGE:
    shoya export --project <dir|name> [--volume <n>] [--bilingual]

    Renders Markdown + EPUB + DOCX into <project>/exports/.
    --project takes a project directory or a shelf filter;
    without --volume every volume with chapters is exported.
    Exit 0 = done, 1 = fatal error.
```

The `Bilingual EPUB` toggle (Settings → Pipeline) mirrors every translated paragraph with its source paragraph in EPUB exports. The style bible and volume bible travel with the project so exports stay consistent across runs.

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

Diagram and text are maintained together: every node traces to `src/export/mod.rs`, `src/export/book.rs`, `src/export/epub/render.rs`, and `src/export/docx.rs` / `src/export/markdown.rs`.

## TUI screens

Six screens, one per number key. Each owns one stage of the loop above, so you always know where you are by the number in the corner:

| Key | Screen | Does |
|-----|--------|------|
| `1` | Shelf | project list, rescan (`r`), open |
| `2` | Project | volumes, chapters, run status |
| `3` | Translate | run control, per-chunk progress, events |
| `4` | Reader | finished text with term + review markings |
| `5` | Lexicon | characters and glossary browser |
| `6` | Refine | interactive polish agent on finished chapters |

Settings groups: Agents · Providers · Pipeline · Appearance · Account. The Pipeline group holds the System One (Jev) master switch, transport, and per-judgement toggles; the Account tab holds no settings rows, only actions (key sign-ins and the remote link).

## CLI commands

One surface for everything non-interactive. Exit codes are uniform: 0 means done, 1 means fatal.

```bash
shoya                 # TUI in the current directory (the shelf)
shoya --headless [--project <name>] [--volume <n>] [--chapter <n> | --chapters 3,4,5]
shoya --import <file> [--project <name>]
shoya export --project <dir|name> [--volume <n>] [--bilingual]
shoya consistency-scan <project> [--apply] [--strict] [--volume <n>] [--json <path>] [--md <path>]
shoya --remote        # enable web remote control for this session
shoya update          # self-update (aliases: self-update, upgrade)
shoya install-launcher [--prefix DIR] [--force] [--dry-run]   # link the sha launcher (once, for cargo-install users)
shoya --version, -V   # print the version
shoya --help, -h      # show help
shoya doctor          # environment and config diagnostics
```

`consistency-scan` re-checks every translated chapter against the canonical
character/glossary mappings after the fact (the in-pipeline review does not
enforce Preferred/ContextDependent renderings, and character names only
advisorially) and reports drift — forbidden renderings, refused glossary
attempts, same-reading renames, and `also_called` alias forms rendered with
the canonical name — with chapter/chunk/line spans. Repairs are dry-run by
default; `--apply` writes only the flagged literal replacements, archives
each touched chapter under `reruns/`, and logs every applied group to
`consistency-fixes.jsonl`. `--strict` exits 1 when findings exist.

## Launcher (`sha`)

Why `sha` exists: daily use needs no flags to memorize — it picks the right binary, builds it when the checkout changed, and passes the rest through.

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

Anything else (`--remote`, `--version`, …) passes through to `shoya` verbatim. `sha --help` prints this list without building anything.

`sha debug` runs the TUI here and opens the live monitor (`shoya debug-monitor`) in a second terminal: a new tmux window when inside tmux, otherwise Terminal.app, `$TERMINAL`, xterm/kitty/wezterm, or a new Windows Terminal/`cmd` window — with no opener it prints the fallback command instead of failing. `sha debug --here` runs the monitor inline (for SSH sessions) and takes no extra arguments; anything after `--` is forwarded to the TUI in this terminal.

The monitor shows three panes — `CALLS` (live calls with estimated t/s plus recent finished calls), `LOG` (every feed line: events, API and tool calls), `DETAIL` (the selected row) — with `q`/Esc to quit, arrows to move, `f` to toggle log follow and `Tab` to switch panes. A source older than 5 s reads as stale/offline.

Every translation run also writes a human-readable session log into the project directory (`session-YYYYMMDD-HHMMSS-pid<PID>.log`, newest 20 kept): one timestamped line per API call (chapter context, tokens, exact t/s, duration, cost) and tool execution, plus a totals footer — so a hanging or slow run can be reconstructed afterwards:

```text
=== shoya session "demo-proj vol 1" · started 2026-12-11 12:16:50 · pid 318095 ===
[12:16:50.123] ch21 c2 a0 API translator → openrouter/m · stream
[12:17:18.023] ch21 c2 a0 API translator ✓ openrouter/m · 2008 in / 412 out · 11.1 t/s · 27.9s · $0.000123
=== session end · 2026-12-11 12:17:20 · 30.1s · 1 api · 0 tools · 0 errors · 2420 tok · $0.000123 ===
```

The live feed behind the monitor (`<config dir>/debug-bus.jsonl`, `<config dir>/debug.log` at mode `0600`, rotated past 5 MiB) and the session logs share one switch: `SHOYA_DEBUG=0` (or deprecated `HONYA_DEBUG=0`) disables all file-backed debug output and the monitor idles.

Installed without a checkout (`install.sh`/`install.ps1`), `sha` runs the sibling binary from any directory — no build is attempted. `--rebuild` needs a checkout; outside one it refuses with a hint instead of building. `sha web` self-provisions the dashboard on first run: it downloads `web_ui/` for the installed tag (pinned in `<prefix>/.shoya-tag`) into `~/.local/share/shoya/<tag>/` and reuses it offline afterwards. `SHOYA_WEB_UI_SOURCE` (dir path or URL base) overrides the download source, e.g. for mirrors or tests.

## Headless runs

Why headless runs exist: translation is a queue, and queues belong in scripts, timers, and second terminals — no TUI needed.

`--headless` translates the shelf queue with no TTY and exits: `--project` picks one shelf entry (otherwise the most recently modified project runs — matching id, directory name or title, exact first then case-insensitive substring), `--volume <n>` narrows to one volume, `--chapter <n>` / `--chapters a,b` / `--chapters-csv a,b` narrow to chapters. Queue rule (same as the TUI project plan): only prose chapters that are not terminal run — plus `Failed` ones and chapters incomplete on disk. An explicit `--chapter` list runs those prose chapters as-is regardless of status and requeues committed output first (`translated/ch_NNN.md` moved aside to `ch_NNN.md.bak`, the same convention the dashboard lane uses), so explicit chapters always retranslate from scratch; anything else resumes (clean chunks are skipped). One run per project: a live TUI/headless run holds `.honya.lock`, a second run refuses — see [Run locks](troubleshooting.md#run-locks).

## Remote control

`--remote` enables web remote control for the session: a relay pairs the running app with a browser via GitHub account linking (`src/remote/`). Keys never leave the machine except through the authenticated relay channel.

The relay host is tried as `https://api.shoya.altqx.com` first and `https://api.honya.altqx.com` (legacy) only if that connection fails. `SHOYA_RELAY_BASE` (or the deprecated `HONYA_RELAY_BASE`) replaces the candidate list at build time via `option_env!` — it is not read from the runtime environment.

## Dashboard and ops

Why two extra surfaces: the TUI is for translating; the dashboard is for watching, and `ops/` is for unattended machines.

`web_ui/` is a Streamlit dashboard (indigo theme, sidebar nav) over the same shelf, one tab per stage:

- **Overview** — card grid with cover, progress and actions per project, plus the import box: loose shelf files with a supported extension and an upload field limited to `.epub .pdf .docx .html .txt .md` (narrower than the CLI importer above); importing shells out to `<bin> --import <file> [--project <name>]`, exit 0 means created.
- **Project** — volumes and chapters with an `All · NeedsReview · Pending · Done` filter, volume-bible popover (first 2000 chars), per-chapter requeue/stop and progress bars; notices surface as a one-line banner above the list and toasts.
- **Monitor** — read-only mirror of the Translate screen: run header with runtime from the `.honya.lock` age, a one-line pipeline bar (`translator / orchestrator / repair · workers N · pool H/T healthy`), a `ch NNN done/total` chapter line, live preview and combined log. It ticks every 2 s only while a live run holds the lock, otherwise it idles at ~0 CPU.
- **Lexicon** — native-table editors for `GLOSSARY.md` / `CHARACTERS.md` (main plus advanced columns) and rule cards for `STYLE.md`. Only the Markdown above the `<!-- honya:data … -->` block is edited; the machine block at the file end is preserved byte-identically (atomic temp → flush → rename), and saving with an active filter merges view rows back instead of dropping hidden ones.
- **QA & Reader** — chapter reader with line gutters, marker toggle and review filter. Review banners, legacy auto-fail boilerplate and reviewer prefixes are stripped from display; glossary/character terms get the same blue highlights as the TUI reader (case-insensitive, stem-based).
- **Settings** — Agents & Models, Providers & Keys, Pipeline, Rotation, General. Every save is read → merge → atomic write with mode `0600`; empty password fields never overwrite stored keys. The pipeline form offers the `guard-fallback` / `always` review modes and the `off` / `gate` / `standalone` review gates — `selective` review stays a config-file/TUI setting.

`ops/` holds the Python-stdlib shelf tooling: `model_rotator.py` (free-model pool: `status`, `check-and-rotate`, `rotate-next`, `reset-cooldowns`, `failover`) and `health_watchdog.py` (locks, log, disk, optional rotator hook, per-project + global status JSON), plus `systemd/` units (`honya-worker.service` for `--headless`, `honya-watchdog.service`/`.timer` every ~2.5h). Details live in [ops/README.md](../ops/README.md), not here.

## See also

[Architecture](architecture.md) for how the pipeline works, [Configuration](configuration.md) for every key and default, and [Troubleshooting](troubleshooting.md) when a run stalls or flags a review.
