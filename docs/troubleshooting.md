# Troubleshooting

What to do when a run stalls, a chapter flags review, or the app misbehaves.

## Contents

1. [Doctor](#doctor)
2. [Review markers](#review-markers)
3. [Stalls and retries](#stalls-and-retries)
4. [Keys and providers](#keys-and-providers)
5. [Config recovery](#config-recovery)

## Doctor

```bash
shoya doctor
```

Runs environment and config diagnostics (key presence, provider reachability,
shelf layout). Start here before changing anything.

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
  status and re-run (clean chunks are skipped, only the gap is retried).

## Stalls and retries

- First-byte stall: an SSE stream with no bytes for `first_token_timeout_secs`
  (default 35 s) trips a retryable stall; HTTP 400 retries once with a strict
  minimal payload.
- Loop watchdog: no pipeline progress for `loop_stall_secs` (default 180 s)
  abandons the chapter and re-translates it whole (up to
  `max_chapter_retranslates`, default 2).
- Rate limits get a deeper retry budget than timeouts; one call can never
  stall a run past `retry_cooldown_secs` (default 5 s) per backoff.

## Keys and providers

`401`/`403` on every call means the key is missing or wrong for that
provider: check `shoya doctor`, then the env override
(`HONYA_API_KEY`, `HONYA_OPENCODE_API_KEY`, …), then Settings → Providers.
A `410 Gone` names a retired model id — pick a current one in Settings →
Agents.

## Config recovery

If `config.json` no longer parses, `shoya` backs it up to `config.json.bak`
and starts from defaults — copy values back from the `.bak`, don't hand-edit
under a running instance. Tests always redirect `XDG_CONFIG_HOME`, so the
suite can never overwrite the real config.
