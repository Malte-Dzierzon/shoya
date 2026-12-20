# Configuration

Everything lives in one JSON file plus environment overrides. No secrets are
shown here — only key names and where values come from.

## Contents

1. [Config file](#config-file)
2. [Providers and keys](#providers-and-keys)
3. [Model slots](#model-slots)
4. [Tuning knobs](#tuning-knobs)
5. [Languages and modes](#languages-and-modes)
6. [Recovery](#recovery)

## Config file

`<config dir>/config.json` — that is `$XDG_CONFIG_HOME/honya/config.json`
when `XDG_CONFIG_HOME` is an absolute path, otherwise
`~/.config/honya/config.json`. (The directory keeps the `honya` name for
compatibility.) A file that no longer parses is backed up to
`config.json.bak` instead of being overwritten. Per-project `ModelSet`s
override the global `models` block.

An old `system_one` config block is now an unknown field: it still loads
and is ignored (there is no System One transport or judgement call left in
the pipeline; the semantic audit is decided locally/heu­ristically).

## Providers and keys

Each provider resolves its credential in the same order: `SHOYA_*` env (or
the provider's own env name) → deprecated `HONYA_*` env → saved
`config.json` field → interactive startup prompt. Key names only:

| Provider | Env override | Config field |
|----------|--------------|--------------|
| OpenRouter | `SHOYA_API_KEY` / `OPENROUTER_API_KEY` | `api_key` |
| Tokenrouter | `SHOYA_TOKENROUTER_API_KEY` / `TOKENROUTER_API_KEY` | `tokenrouter_api_key` |
| OpenCode Go | `SHOYA_OPENCODE_API_KEY` / `OPENCODE_API_KEY` | `opencode_api_key` |
| Google Gemini | `SHOYA_GOOGLE_API_KEY` / `GEMINI_API_KEY` / `GOOGLE_API_KEY` | `google_api_key` |
| Cloudflare Workers AI | `SHOYA_CLOUDFLARE_ACCOUNT_ID` / `CLOUDFLARE_ACCOUNT_ID` (+ `SHOYA_CLOUDFLARE_API_TOKEN` / `CLOUDFLARE_API_TOKEN`) | `cloudflare_account_id`, `cloudflare_api_token` |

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
| `curator` (optional) | — | lore-curator model; unset falls back to orchestrator |

Provider fallbacks when a slot has no explicit model: OpenRouter/Tokenrouter
→ `google/gemini-3.5-flash`, OpenCode Go → `deepseek-v3.2` (`glm-5`
fallback), Google → `gemini-3.5-flash`, Cloudflare →
`@cf/meta/llama-3.1-8b-instruct`.

The Agents tab also hosts a model picker: Enter on an agent model row
(Orchestrator, Translator, Reviewer, Refine — repair has no picker) opens a
filterable per-provider list. It renders the on-disk catalog instantly and
revalidates in the background (stale-while-revalidate, single-flight per
provider): `~/.cache/honya/models-<provider>.json` (XDG-aware), 24 h TTL,
atomic writes. A failed fetch keeps serving the stale cache, and the
configured, remembered, and provider-default ids are always listed even
offline. The WebUI reads the same cache files and never fetches itself —
whoever fetches first (TUI or backend) supplies both UIs.


## Tuning knobs

| Key | Default | Means |
|-----|---------|-------|
| `max_attempts` | `2` | Translator↔Reviewer rounds per chunk before Failed |
| `chunk_target_tokens` | `2500` | target chunk size |
| `chunk_hard_cap_tokens` | `3400` | hard chunk ceiling |
| `continuity_sentences` | `3` | prior target-language sentences per chunk |
| `parallel_workers` | `6` | translator workers per chapter |
| `worker_stagger_ms` | `400` | stagger between worker starts |
| `parallel_lookahead` | `true` | legacy serial-path draft lookahead |
| `retry_attempts` | `2` | sends per HTTP call on transient faults (rate limits get a deeper budget) |
| `retry_cooldown_secs` | `5` | longest single backoff; caps `Retry-After` |
| `loop_stall_secs` | `240` | no-progress watchdog per chapter (`0` disables the time arm) |
| `max_chapter_retranslates` | `2` | whole-chapter retranslates after watchdog trips |
| `request_timeout_secs` | `180` | per-request HTTP timeout |
| `first_token_timeout_secs` | `35` | first-byte watchdog on SSE streams |
| `service_tier` | Off | provider queue: Off · Flex (cheaper/slower) · Priority |
| `fallback_models` | — (empty) | model ids tried in order after an upstream 429 fails over, comma separated |
| `extra_lanes` | — (empty) | extra OpenRouter-compatible base URLs, entries separated by semicolons |
| `prepass_extract` | `false` | seed characters and glossary terms from raw text before translating |
| `coherence_check` | `false` | re-read each finished chapter end to end and flag drift |
| `bilingual_epub` | `false` | mirror every translated paragraph with its source in EPUB exports |

The WebUI Settings tab shows its own fallback values for keys missing from
`config.json` — `parallel_workers` 6 (Rust default 6), `chunk_target_tokens`
1200 (Rust default 2500), plus `retry_attempts` 5, `retry_cooldown_secs` 30,
`first_token_timeout_secs` 60, `loop_stall_secs` 600, and
`max_chapter_retranslates` 1 (Rust defaults 2, 5, 35, 180, and 2). Saving the
pipeline form writes every field it shows, so on a config that never set
those keys the displayed fallbacks become the saved values; keys the form
does not touch are preserved by merge.

## Languages and modes

- `preferred_language` (alias `target_language`): initial target for new
  projects — `german` (default). The UI language cycle
  (`TargetLanguage::cycled` in `src/model/settings.rs`) walks the
  dedicated-profile languages in fixed order: `de → en → fr → ja → zh →
  ko → th` (Thai included: its profile is fully dedicated; its earlier
  exclusion traced to the DE/EN-only UI decision, not a functional gap).
  A code outside the cycle lands on `de`. Project/config data may carry
  any other BCP-47-shaped code (e.g. `es`); unregistered codes run on
  the generic profile. Source detection covers English, German, Chinese,
  Japanese, Korean, Thai, Arabic, Hebrew and Hindi (`auto` fallback).
- `orchestrator_mode`: `chapter-pre-sync` (default, one bundled single-shot call) or
  `per-chunk` (legacy metadata turns).
- `review_mode`: `guard-fallback` (default, deterministic guard + one repair),
  `always` (every chunk through the LLM reviewer, legacy serial path), or
  `selective` (opt-in: only risky drafts take the reviewer call, clean ones
  bypass it, anything uncertain fails open — see
  [Architecture](architecture.md#selective-review)).

## Recovery

A `config.json` that no longer parses is salvaged field by field: bad
fields fall back to their defaults while every good field survives, and only
a file that is not a JSON object at all resets to full defaults. The
original bytes are copied to `config.json.bak` the first time they are seen
— an existing backup is never overwritten. Saves are atomic and merge-safe:
only changed keys are written over the on-disk state, so a concurrent WebUI
edit to another key survives a TUI save and vice versa. See
[Troubleshooting](troubleshooting.md#config-recovery) if a run already
refused to start.

## See also

[Usage](usage.md#translate-a-project) for the run flow these keys tune, and
[Architecture](architecture.md#selective-review) for what `review_mode`
changes.
