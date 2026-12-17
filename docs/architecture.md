# Architecture

How a chapter moves through `shoya`: stages, agents, guards, and the
invariants that keep parallel translation ordered and lossless.

## Quick links

[Stages](#pipeline-stages) | [Guard decision](#guard-repair-and-review-decision) | [Concurrency](#concurrency-and-ordering) | [Telemetry](#telemetry) | [Side channels](#runtime-side-channels)

## Contents

1. [Pipeline stages](#pipeline-stages)
2. [Pipeline diagram](#pipeline-diagram)
3. [Agents and model slots](#agents-and-model-slots)
4. [Quality guards](#quality-guards)
5. [Selective review](#selective-review)
7. [Guard, repair, and review decision](#guard-repair-and-review-decision)
8. [Post-chapter passes](#post-chapter-passes)
9. [Concurrency and ordering](#concurrency-and-ordering)
10. [Telemetry](#telemetry)
11. [Token budget](#token-budget)
12. [Runtime side channels](#runtime-side-channels)
13. [Observed timings](#observed-timings)

## Pipeline stages

The literal runtime order nests volume, chapter, and chunk passes
(`run_pipeline` in `src/agents/pipeline.rs`, `process_chapter` in
`src/agents/pipeline/flow/chapter.rs`):

1. **Volume bible (+ optional prepass)** — before any chapter runs, the
   best-effort volume bible builds (no-op for volumes with < 2 chapters or
   non-literary volumes; `ensure_bible_before_volume`), followed by the
   optional prepass when `prepass_extract` is on (default off, literary
   volumes only; `maybe_run_prepass`).
2. **Chunking** — the source splits into ~2500-token chunks (hard cap 3400)
   with continuity sentences carried between chunks. The target size flows
   through the [token-budget manager](#token-budget), which shrinks it
   toward the measured context budget once the volume telemetry holds
   per-model means.
3. **Resume scan** — the existing translated file is parsed and only
   hash-verified clean chunks are counted as committed. The
   `<!-- honya:source-hash … -->` marker binds the exact realized slice
   text plus chunk index, translator model, STYLE fingerprint, target
   language, source language, translator effort, and prompt version
   (`ChunkResumeKey` in
   `src/workspace/io/translation/markers.rs`). The configured chunking
   params (`chunk_target_tokens`, `chunk_hard_cap_tokens`) are
   deliberately **not** bound: the realized slice already encodes the
   boundaries the chunking produced, and binding the soft target would
   invalidate every chunk whenever the learned budget moves. Hash-absent
   legacy entries are never silently trusted.
4. **Presync** — only when the resume scan left work and
   `orchestrator_mode` is `chapter-pre-sync` (the default), the chapter's
   new names and terms are filed into `CHARACTERS.md` / `GLOSSARY.md`
   before any worker runs. A stopword + frequency prefilter skips the
   call entirely when every name-like token is already indexed;
   otherwise exactly one bundled single-shot strict-JSON Orchestrator
   call runs (`run_chapter_presync` in `src/agents/pipeline/presync.rs`,
   `run_structured_presync` in `presync_structured.rs`). Its window is the
   configured request timeout (`cfg.timeout()`, default 120 s) — there is
   no 45 s cap and no tool-round loop on this path; a lapse or unusable
   payload resolves to idle and the per-chunk metadata turns catch up.
5. **Snapshot** — right after the presync, `ChapterContextSnapshot::load`
   reads glossary, characters, style block, project body, style examples,
   volume synopsis, and volume bible exactly once per chapter and shares the
   immutable copy via `Arc` with every chunk worker (serial and parallel).
   Workers filter this in-memory copy per chunk — no per-chunk file reads.
   Orchestrator metadata turns still use the live files (they interleave
   writes); workers see chapter-start data, so a term indexed by chunk K
   reaches worker prompts from the next chapter on.
6. **Translation** — in the default `guard-fallback` mode a bounded
   dispatcher feeds the parallel `JoinSet` worker pool: in-flight tasks
   stay at most `parallel_workers` + 2 (`dispatch_bound`), and each spawn
   is staggered (see [concurrency](#concurrency-and-ordering)). In
   `always` / `selective` the serial loop translates one chunk at a time
   (with optional lookahead drafts). Every LLM call holds a
   provider-scheduler lane guard — translation preempts background calls.
7. **Guard** — the deterministic Rust guard (`repair::assess` core via
   `assess_draft` serial / `guard_parallel_translation` parallel) screens
   every chunk in-process (< 1 ms): paragraph parity, glossary stems,
   register (`Sie`/`Du`) consistency.
8. **Mode-dependent decision** — the two execution modes diverge after the
   guard. Pool (`guard-fallback`): on guard FAIL the asymmetric `repair`
   slot fixes exactly one paragraph per turn (span repair; multi-span
   failures fall back to a full-draft repair), once, with no reviewer
   call. Serial (`always` / `selective`): guard findings go into the
   reviewer loop as audit findings — the reviewer's approval only commits
   when the findings are also empty; in `selective` a clean draft is
   risk-scored and only score 0 skips the LLM reviewer call (see
   [Selective review](#selective-review)). Anything uncertain fails open
   to the reviewer; exhausted attempts commit with a review marker.
9. **Commit** — streaming Ordered Commit writes contiguous finished chunks to
   `translated/` in chunk order, each carrying the source-hash marker
   from stage 3. Exhausted chunks are committed with a review marker
   plus a `review-reasons-NN.json` sidecar entry instead of blocking the
   run. A pool pass that ends `Partial` without committing anything new
   (and without a stop) aborts the chapter as `Aborted` with zero
   watchdog retranslates — committed chunks stay on disk and the
   remainder stays pending for resume (`partial_next_action` /
   `run_pool_phase` in `src/agents/pipeline/flow/chapter.rs`); that is a
   separate abort path from the watchdog's whole-chapter retranslation
   budget ([Quality guards](#quality-guards)).

## Pipeline diagram

```mermaid
flowchart LR
    VB[Volume bible<br/>+ optional prepass] --> C[Chunking<br/>~2500 tokens]
    C --> RS[Resume scan<br/>hash-verified]
    RS --> P[Presync<br/>only if work left]
    P --> S[Snapshot<br/>Arc once/chapter]
    S --> D[Dispatch<br/>bounded workers+2 / serial]
    D --> T[Translation<br/>pool or serial workers]
    T --> G{Guard<br/>audit}
    G -->|pool FAIL: 1 repair| M[Commit<br/>ordered]
    G -->|serial: findings to reviewer| M
    G -->|PASS| M
    SCH[(Provider scheduler<br/>Retry-After + lanes)] -. gate .-> D
    SCH -. gate .-> T
```

The FAIL edges compress the mode-dependent decision — pool repairs once with no reviewer call, serial sends guard findings into the reviewer loop; span repair vs full draft, reviewer rounds, and the selective-review bypass live in the [guard, repair, and review decision](#guard-repair-and-review-decision) below. The volume bible path runs before the chapters: digests accumulate per chapter and merge into a static prefix the provider can cache. The selective-review gate only exists when `review_mode` is `selective`: a risk-scored clean draft bypasses the reviewer, anything uncertain fails open to it. The provider scheduler gates every LLM attempt and feeds the dispatch stagger.

## Agents and model slots

`ModelSet` assigns each role its own provider, model id, and reasoning
`effort`: `orchestrator`, `translator`, `reviewer`, `refine`, plus the
optional asymmetric `repair` slot (cheaper model, low effort by default).
Code defaults are Gemini flash ids on OpenRouter; the live-tuned setup
prefers a non-reasoning translator (reasoning fields are omitted from the
wire for `Effort::Off`/`None`) so the output budget goes to translation,
not hidden thinking. Payloads retry once on HTTP 400 with a strict minimal
payload; retired-model 410s surface as actionable errors.

## Quality guards

- Paragraph parity: source and translation paragraph counts must match.
- Glossary stems and character aliases: indexed terms must appear in their
  locked renderings; the Orchestrator files the bare given name of every
  first+surname person in `aliases` so bare mentions resolve.
- Register audit: target-profile address forms (DE `Sie`/`Du`, FR
  `tu`/`vous`) are checked per span.
- Mojibake/alien-glyph residue: profile script classes flag glyphs that
  cannot belong to the target (UTF-8-as-Latin-1 mojibake, replacement
  characters) as hard findings.
- Loop watchdog: a chapter with no pipeline progress for `loop_stall_secs`
  (default 180 s) is abandoned and re-translated whole, at most
  `max_chapter_retranslates` times (default 2). This is separate from the
  pool dispatcher-stall abort in stage 9, which consumes zero watchdog
  retranslates.

## Selective review

Opt-in via `review_mode: selective` (Settings → Pipeline cycles
`guard-fallback` → `always` → `selective`). It applies on the serial path,
which keeps its reviewer loop: a clean draft skips the LLM reviewer call,
everything else goes through it unchanged. The parallel `guard-fallback`
path has no reviewer call to skip.

A chunk is only eligible when the deterministic gate passed with no
verdict and the audit findings are empty. Then `assess_review_risk`
scores the draft (pure function, no IO): empty source or translation
fails open at score 100; otherwise each fired signal adds to the score —
blocking audit findings, repetition/stall history, paragraph-count
mismatch, length ratio outside 0.85–1.45 (below 50 source chars the ratio
is skipped), leftover markers (`[REVIEW NEEDED]`, `<!-- honya:`,
`REVIEWER_FEEDBACK`, `SOURCE_WINDOW`), missing glossary stems (German) or
glossary signals in findings (other languages), mixed `Sie`/`du` address
(German), advisory findings. Any score above 0 routes to the reviewer;
only a zero-signal draft bypasses it.

Every routing is logged (`selective review: routing to reviewer (risk
score N): …`) and every bypass is logged (`selective review: bypassed
reviewer (risk score 0)`) and recorded in telemetry as
`review_verdict: bypassed` with its `risk_score` and `risk_factors`.

## Guard, repair, and review decision

What happens to one translated draft differs by execution mode; the
deterministic audit runs first on both.

**Serial path** (`always` / `selective` in
`src/agents/pipeline/worker.rs`): there is no repair-slot call. The audit
(`assess_draft` in `review.rs`) produces blocking findings plus advisory
signals, and both go into the reviewer loop
(`run_reviewer_attempts`); a chunk commits only when the reviewer approves
**and** the audit findings are empty (`worker.rs`: `approved =
review.approved() && audit_findings.is_empty()`). Rejections retry the
translator with combined feedback — at most `max_attempts` rounds
(default 2) — before the chunk is committed with a review marker. In
`selective` mode only, `prescreen_review` (`prescreen.rs`) may bypass the
reviewer up front: clean audit, risk score 0.

```mermaid
flowchart TD
    DFT[Translator draft] --> ADT[Deterministic audit]
    ADT -->|blocking + advisory findings| REV[LLM reviewer loop: approve or itemized reject]
    ADT -->|clean, selective risk 0| COM[Ordered commit]
    ADT -->|clean, always or uncertain| REV
    REV -->|Approved and no findings| COM
    REV -->|Rejected / findings, attempts left| DFT
    REV -->|Exhausted| NRS[Commit with review marker + sidecar]
```

**Parallel path** (`guard-fallback`, `pool.rs`): on guard FAIL the repair
slot runs exactly once with the guard's error list — span splice when one
paragraph is implicated, full-draft repair otherwise — and never calls
the reviewer. A still-failing repair lands as needs-review.

Diagram and text are maintained together: every node traces to
`src/agents/pipeline/worker.rs` (attempt loop, `max_attempts`),
`src/agents/pipeline/review.rs` (`assess_draft`, reviewer attempts),
`src/agents/pipeline/prescreen.rs` (selective bypass),
`src/agents/pipeline/repair.rs` (span splice vs full-draft fallback),
`src/agents/pipeline/pool.rs` (parallel guard + single repair), and
`src/agents/pipeline/commit.rs` (ordered commit, needs-review sidecar).
Approved text is appended deterministically app-side, never through a model
call; only metadata (new characters/terms) goes through the Orchestrator
tool turn afterwards. A chunk that exhausts its attempts is committed with
a review marker plus a `review-reasons-NN.json` sidecar entry instead of
blocking the run.

## Post-chapter passes

Three best-effort passes run beside or after chunk work; none of them can fail a chapter — failures log and resolve to no writes.

- **Coherence sweep** — after all chunks commit, when `coherence_check` is on (default off), the assembled chapter is re-read end to end with the reviewer model over a whole-chapter reference bundle; warning/conflict findings persist as continuity notes surfaced in the QA inbox. Chapters past the character cap are examined partially, and the log names which prefix was covered.
- **Style refine** — every 6th chapter (`chapter % 6 == 0`), when `STYLE.md` is short (under 45 lines) and a continuity tail exists: one background orchestrator turn proposes new style lines, appended only. Translation preempts it (background lane), so it never slows a run.
- **Lore curator** — spawned when chapter N commits and joined before chapter N+1 commits, so applied lore lands on disk without ever blocking chunk work: it reads a head excerpt (12 000 chars) plus the active roster/term snapshot merged with the chapter's own discoveries (40 characters, 40 terms, longest-name match first) and returns a strictly additive delta (missed faces, roster refinements, new terms). Established renderings stay, protected glossary rows refuse, and a `Register:` marker only fills a missing value — never flips one. Overlong character notes condense on the same 6-chapter cadence plus once at volume end, keeping `Register:` markers and core lines. No spawn happens in tests, when stopped, or when no client resolves for the `curator` slot (else orchestrator).

## Concurrency and ordering

- Bounded dispatcher: in-flight `JoinSet` tasks never exceed
  `parallel_workers` + 2 lookahead (`dispatch_bound`); the AIMD semaphore
  still caps actually running workers.
- Dispatch stagger: healthy (slots at max) steps `worker_stagger_ms` /
  workers per position; under pressure each spawn waits the full ceiling
  plus the last `Retry-After` share per worker — always capped at
  `worker_stagger_ms` (default 400 ms).
- Provider scheduler: one `ProviderScheduler` per endpoint (`base_url`
  registry). Every LLM call holds a lane guard — `Lane::Translation` for
  chunk translation, `Lane::Background` for presync, per-chunk
  orchestrator metadata, and the bible prescan. Background yields while a
  translation is waiting or running (translation starves background,
  never the reverse). Each observed `RateLimited{retry_after}` raises a
  shared per-endpoint gate (capped at 60 s) that every worker — and every
  retry inside the transports — waits on, so a burst of 429s backs off
  together instead of retrying in lockstep. The in-flight cap defaults to
  effectively unlimited, so only the gate and lane priority apply; the
  dispatch stagger reads the highest observed `Retry-After` back in.
- AIMD limiter adapts concurrency, growing slowly on clean chapters.
- Lookahead: the legacy serial path prepares the next draft while persisting
  metadata; the parallel path replaces it with the worker pool.
- All writes are atomic (`temp → flush → rename`) — except the append-only
  `telemetry.jsonl` sidecar, which needs no rename because lines are never
  rewritten. A chapter boundary is a tail-latency drain — the next
  chapter's chunks only start once all workers are done. No Python, no
  SQLite, pure Rust.

## Telemetry

One append-only `telemetry.jsonl` per volume directory, opened when the
volume run starts (skipped in tests). One JSON record per chunk, emitted
exactly once when its span drops — attempts, usage, and error counts are
aggregated across the chunk's translator calls. Schema version 4
(`SCHEMA_VERSION` in `src/agents/pipeline/telemetry.rs`) carries the
translator model id per record (since v3), so the
[token-budget manager](#token-budget) can replay per-model means from
previous runs; v4 adds cached-token accounting, the prompt-prefix hash /
prompt version pair, and the narrative scene-start kind.

Recorded per chunk: `schema_version`, `ts_unix_ms` (wall-clock emit
time), `run_id` (unix nanos at writer start, so lines from resumed runs
stay separable), `chapter`, `chunk`, `model`, `attempts`,
`queue_wait_ms`, `ttft_ms` (first streamed delta), `gen_duration_ms`
(summed translator walls), `prompt_tokens` / `completion_tokens` /
`total_tokens`, `cached_tokens` / `cache_hit_rate` (provider-cache share
of prompt tokens, v4), `prompt_prefix_hash` / `prompt_version` (static
prefix fingerprint + TM prompt version, v4), `scene_start` (narrative
start kind, v4), `toks_per_sec`, `guard_ms`, `repair_ms`,
`review_verdict` (`approve` / `reject` / `bypassed`), `risk_score` /
`risk_factors` (selective-review decision), `retry_count` /
`retry_causes`, `aimd_slots` (admission sample), `count_429` /
`count_5xx` / `count_stall`, `outcome` (`committed` | `needs_review` |
`aborted` | `error` | `unknown`), and `dropped`.

The pipeline never blocks on telemetry: records travel over a bounded
channel (depth 256) and a full or closed channel drops the line and
counts it — the running total rides in each record's `dropped` field.

Flagged chunks also get a durable sidecar: `review-reasons-NN.json` in
the volume directory maps chunk index → review reason.

## Token budget

`TokenBudgetManager` replaces heuristic-only sizing with a manager that
learns per-model prompt/completion means (EMA, α = 0.3) from live `Usage`
records plus a best-effort replay of the volume `telemetry.jsonl` (up to
500 trailing lines; lines without a model id — pre-v3 schema — are
skipped, corrupt lines never fail a chapter). Learned advice needs at
least 3 observations per model; with no history the manager returns the
heuristic/config values byte-for-byte.

Two guarantees hold at every exit: the heuristic `translator_max_tokens`
stays the fallback ceiling (adaptive caps only tighten it), and nothing
proposed ever exceeds `chunk_hard_cap_tokens` or the model's context
window (85 % safety fraction). Shrinking toward the measured budget is
automatic; growing past `chunk_target_tokens` needs an explicit
`allow_wider` opt-in (currently off at the chunking call site). The
output cap is derived from the measured prompt — which already contains
the snapshot overhead and the `continuity_sentences` tail — plus a
reserve, so snapshot cost is accounted instead of guessed.

## Runtime side channels

Everything a run leaves behind besides the translated chapters. The
pipeline never blocks on these: telemetry drops and counts, the session log
prunes itself, a stale lock cleans itself up, and the watchdog turns a dead
chapter into a fresh whole-chapter attempt.

```mermaid
flowchart TD
    RUN[Running chapter] --> TEL[telemetry.jsonl: one record per chunk span]
    RUN --> SES[Session log: one line per API call, newest 20 kept]
    RUN --> LCK[.honya.lock: one live run per project]
    RUN --> WDG[Loop watchdog: 180 s of no progress abandons the chapter]
```

Diagram and text are maintained together: every node traces to
`src/agents/pipeline/telemetry.rs` (bounded channel, depth 256, drops
counted in each record), `src/debug/session.rs` (per-project
`session-*.log`, `SESSION_KEEP = 20`), `src/lockfile.rs` (PID lock, stale
locks removed, exactly one winner on races), and
`src/agents/pipeline/watchdog.rs` with `src/agents/pipeline/flow/`
(pause/stop honored between chapters; a tripped watchdog re-translates the
chapter whole, up to `max_chapter_retranslates`).

## Observed timings

Measured, not estimated (Intel laptop, server-side model time dominates):

- One live chapter (~3000 source tokens, non-reasoning translator): **~83 s
  wall**, ~46k tokens in / ~27k out, both chunks first-attempt.
- Typical steady-state chapter in the same setup: **~90 s**.
- Local mock harness (8 B-class profile: 400 ms TTFT + 15 ms/token):
  ~19 s/chapter steady-state; deterministic guard 0.1 ms; repair +9 s per
  extra failed chunk. Harness only — real quality comes from real runs.

## See also

[Usage](usage.md#translate-a-project) for running a translation,
[Configuration](configuration.md#tuning-knobs) for the knobs above, and
[Troubleshooting](troubleshooting.md) when a run stalls or flags a review.
