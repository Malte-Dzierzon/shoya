# Configuration

Everything lives in one JSON file plus environment overrides. No secrets are
shown here — only key names and where values come from.

## Contents

1. [Config file](#config-file)
2. [Providers and keys](#providers-and-keys)
3. [Model slots](#model-slots)
4. [Tuning knobs](#tuning-knobs)
5. [Languages and modes](#languages-and-modes)

## Config file

`<config dir>/config.json` — that is `$XDG_CONFIG_HOME/honya/config.json`
when `XDG_CONFIG_HOME` is an absolute path, otherwise
`~/.config/honya/config.json`. (The directory keeps the `honya` name for
compatibility.) A file that no longer parses is backed up to
`config.json.bak` instead of being overwritten. Per-project `ModelSet`s
override the global `models` block.

## Providers and keys

Each provider resolves its credential in the same order: `HONYA_*` env (or
the provider's own env name) → saved `config.json` field → interactive
startup prompt. Key names only:

| Provider | Env override | Config field |
|----------|--------------|--------------|
| OpenRouter | `HONYA_API_KEY` / `OPENROUTER_API_KEY` | `api_key` |
| Tokenrouter | `HONYA_TOKENROUTER_API_KEY` / `TOKENROUTER_API_KEY` | `tokenrouter_api_key` |
| OpenCode Go | `HONYA_OPENCODE_API_KEY` / `OPENCODE_API_KEY` | `opencode_api_key` |
| Google Gemini | `HONYA_GOOGLE_API_KEY` / `GEMINI_API_KEY` / `GOOGLE_API_KEY` | `google_api_key` |
| Cloudflare Workers AI | `HONYA_CLOUDFLARE_ACCOUNT_ID` / `CLOUDFLARE_ACCOUNT_ID` (+ `HONYA_CLOUDFLARE_API_TOKEN` / `CLOUDFLARE_API_TOKEN`) | `cloudflare_account_id`, `cloudflare_api_token` |
| TypeSafe (System One gate) | `HONYA_TYPESAFE_API_KEY` / `TYPESAFE_API_KEY` | `typesafe_api_key` |

HTTP identity headers `referer` / `title` are sent to OpenRouter for ranking.

## Model slots

Every slot sets `provider`, model id, and optional `effort`
(`minimal` · `low` · `medium` · `high` · `xhigh`; absent means off and the
`reasoning` param is omitted from the wire). Code defaults (OpenRouter):

| Slot | Default model | Notes |
|------|---------------|-------|
| `orchestrator` | `google/gemini-3.5-flash` | terminology sync |
| `translator` | `google/gemini-3-flash-preview` | use non-reasoning + low effort live |
| `reviewer` | `google/gemini-3.1-flash-lite` | second pair of eyes |
| `refine` | low-reasoning default | polish passes |
| `repair` (optional) | — | asymmetric cheap slot, 1-turn span repair |

Provider fallbacks when a slot has no explicit model: OpenRouter/Tokenrouter
→ `google/gemini-3.5-flash`, OpenCode Go → `deepseek-v3.2` (`glm-5`
fallback), Google → `gemini-3.5-flash`, Cloudflare →
`@cf/meta/llama-3.1-8b-instruct`, Codex → `gpt-5.5`.

## Tuning knobs

| Key | Default | Means |
|-----|---------|-------|
| `max_attempts` | `2` | Translator↔Reviewer rounds per chunk before Failed |
| `chunk_target_tokens` | `2500` | target chunk size |
| `chunk_hard_cap_tokens` | `3400` | hard chunk ceiling |
| `continuity_sentences` | `3` | prior target-language sentences per chunk |
| `parallel_workers` | `3` | translator workers per chapter |
| `worker_stagger_ms` | `400` | stagger between worker starts |
| `parallel_lookahead` | `true` | legacy serial-path draft lookahead |
| `retry_attempts` | `2` | sends per HTTP call on transient faults (rate limits get a deeper budget) |
| `retry_cooldown_secs` | `5` | longest single backoff; caps `Retry-After` |
| `loop_stall_secs` | `180` | no-progress watchdog per chapter (`0` disables the time arm) |
| `max_chapter_retranslates` | `2` | whole-chapter retranslates after watchdog trips |
| `request_timeout_secs` | `120` | per-request HTTP timeout |
| `first_token_timeout_secs` | `35` | first-byte watchdog on SSE streams |

## Languages and modes

- `preferred_language` (alias `target_language`): initial target for new
  projects — `german` (default), `english`, `thai`. Source detection covers
  English, German, Chinese, Japanese, Korean (`auto` fallback).
- `orchestrator_mode`: `chapter-presync` (default, one bundled turn) or
  `per-chunk` (legacy metadata turns).
- `review_mode`: `guard-fallback` (default, deterministic guard + one repair)
  or `always` (every chunk through the LLM reviewer, legacy serial path).
