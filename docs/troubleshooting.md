# Troubleshooting

What to do when a run stalls, a chapter flags review, or the app misbehaves.

## Quick links

[Doctor](#doctor) | [Markers](#review-markers) | [Stalls](#stalls-and-retries) | [Locks](#run-locks) | [Import](#import-failures) | [Recovery](#config-recovery)

## Contents

1. [Doctor](#doctor)
2. [Review markers](#review-markers)
3. [Stalls and retries](#stalls-and-retries)
4. [Run locks](#run-locks)
5. [Keys and providers](#keys-and-providers)
6. [Import failures](#import-failures)
7. [Dashboard won't start](#dashboard-wont-start)
8. [Config recovery](#config-recovery)

## Doctor

```bash
shoya doctor
```

Checks the terminal the TUI runs in: window size, color support, glyph
widths, locale, mouse, and keyboard-enhancement protocol — each with the
specific thing to change when it fails. Run it when rendering looks wrong
before changing anything else. It never touches keys, providers, or the
shelf; for those, see [Keys and providers](#keys-and-providers).

Six checks, one per line as `<mark>  <name>  <found>` with marks `ok` / `note` / `FAIL`; fixes print below the list, and the exit code stays 0 unless a check actually `FAIL`s. A `running inside <multiplexer>` line names tmux/screen when one sits between honya and the terminal. Clean run ends with `No problems found.`

| Check | What `note` / `FAIL` means |
|---|---|
| `terminal size` | below 80 columns the layout goes single-pane (Project hides its side panel, Reader shows the translation pane only); narrower than 60 columns `FAIL`s, and fewer than 24 rows compacts density — widen toward 120×24+ for the full layout |
| `color depth` | 256-colour, 16-colour or mono palettes map by hue instead (`COLORTERM=truecolor` / a `256color` `TERM` / unsetting `NO_COLOR` restores exact colours) |
| `glyph width` | `FAIL`s when the locale measures East Asian Ambiguous glyphs wide and shifts every column after them — set `HONYA_GLYPHS=ascii` |
| `locale` | non-UTF-8 or unset locale mangles Japanese/Thai text — set `LANG` to a UTF-8 variant |
| `mouse` | inside tmux/screen clicks may need `set -g mouse on` (or the multiplexer’s own mouse switch) |
| `keyboard protocol` | legacy encoding cannot tell `Ctrl+Tab` from unmodified keys — everything has an alternative binding, press `?` for the list |

## Review markers

A chunk that exhausts `max_attempts` is committed with a review marker
instead of blocking the run. In the Reader this shows as review text; the
Translate screen lists which chunk failed and why (guard errors vs. reviewer
rejection vs. transport error). Typical causes and fixes:

- **Paragraph parity** — re-run the chapter; the repair turn usually closes
  the gap on the second pass.
- **Register (`Sie`/`Du`) mix** — intentional in dialogue-heavy chapters; the
  text is still committed and the names it discovered still land in
  `CHARACTERS.md` / `GLOSSARY.md`. Clear the marker after a manual read.
- **Empty/aborted chunk** — translator returned nothing; check the provider
  status and re-run (committed chunks with a matching `source-hash` are
  skipped, only the gap is retried).
- **Selective-review bypass** — with `review_mode` `selective`, clean drafts
  skip the reviewer and log `selective review: bypassed reviewer (risk score
  0)`; anything uncertain fails open to a full review and logs its risk
  factors. Bypasses still record `review_verdict: bypassed` with score and
  factors in `telemetry.jsonl` — see
  [Architecture](architecture.md#selective-review).

## Stalls and retries

- First-byte stall: an SSE stream with no bytes for `first_token_timeout_secs`
  (default 35 s) trips a retryable stall; HTTP 400 retries once with a strict
  minimal payload.
- Loop watchdog: no pipeline progress for `loop_stall_secs` (default 180 s)
  abandons the chapter and re-translates it whole (up to
  `max_chapter_retranslates`, default 2).
- Rate limits: every provider endpoint shares one `Retry-After` gate (capped
  at 60 s) that all workers — and every retry inside the transports — wait
  on, so a burst of 429s backs off together instead of retrying in lockstep.
  Chunk translation preempts background calls (presync, orchestrator
  metadata, bible prescan), never the reverse. Rate limits still get a
  deeper retry budget than timeouts; one call can never stall a run past
  `retry_cooldown_secs` (default 5 s) per backoff.

## Run locks

One run per project: while a TUI or headless run is live, a second run
refuses with a clear message instead of translating twice.

- A stale lock (the previous process crashed) cleans itself up — just retry.
- If it keeps refusing, check that no `shoya` process is still running; only then remove the project's `.honya.lock` by hand. The lock records `{"pid":<pid>,"mode":"headless"|"tui","started_at":"<RFC 3339>"}`, created exclusively so exactly one of two racing starters wins; the loser refuses with `project is already being translated by a live <mode> run (pid <pid>, started <ts>) — refusing to run twice`. A stale lock (dead PID) is removed on sight, so a crash only ever costs one retry.

## Keys and providers

`401`/`403` on every call means the key is missing or wrong for that
provider: check `shoya doctor`, then the env override
(`HONYA_API_KEY`, `HONYA_OPENCODE_API_KEY`, …), then Settings → Providers.
A `410 Gone` names a retired model id — pick a current one in Settings →
Agents (Enter opens the picker over the cached provider catalog; the list
revalidates in the background and keeps working offline from cache).

## Import failures

Import fails for two different reasons, and they need different fixes.

- **Unsupported file**: the shelf rescan ignores files outside the
  supported list — EPUB, PDF, Word (`.docx`), HTML, Markdown/Text, CSV,
  JSON, XML. Convert first, then re-import.
- **Degraded conversion**: a non-EPUB import whose format has no clean
  text layer completes but warns (`MarkItDown reported a degraded
  conversion`) — the chapters exist but need a manual read before
  translating. When the converter finds nothing at all the import aborts
  instead of scaffolding an empty project.
- **EPUB structure problems** surface as app events during the
  extract/parse/classify steps, not as silent logs — check the TUI event
  view or re-run with `shoya --import` to see them in the terminal.

## Dashboard won't start

`sha web` needs more than the TUI: Python 3 with `venv` (the installer
warns when it is missing — the TUI is unaffected), plus `curl` or `wget`
for the first provisioning. The first run downloads `web_ui/` for the
installed tag (pinned in `<prefix>/.shoya-tag`) into
`~/.local/share/shoya/<tag>/` and reuses it offline afterwards, so a
failing first run is usually the network, not the dashboard. Behind a
mirror or in tests, `SHOYA_WEB_UI_SOURCE` (directory or URL base)
overrides the download source. `sha web --port N` moves the dashboard
when the default port is taken.

## Config recovery

If `config.json` no longer parses, `shoya` salvages it field by field —
bad fields fall back to their defaults while every good field survives —
instead of resetting to defaults. The original bytes are kept in
`config.json.bak`, but only from their first sighting: an existing backup is
never overwritten, so copy values back from the `.bak` only when the
salvaged result lost something you had set. Saves merge over the on-disk
file, so don't hand-edit under a running instance — a concurrent edit to
another key is preserved, yours to the same key may win or lose. Full rules:
[Configuration](configuration.md#recovery). Tests always redirect
`XDG_CONFIG_HOME`, so the suite can never overwrite the real config.

## See also

[Usage](usage.md#translate-a-project) for the run flow behind these
failures, and [Architecture](architecture.md#guard-repair-and-review-decision)
for the guard decision that produces review markers.
