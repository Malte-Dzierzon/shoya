# Architecture

How a chapter moves through `shoya`: stages, agents, guards, and the
invariants that keep parallel translation ordered and lossless.

## Contents

1. [Pipeline stages](#pipeline-stages)
2. [Agents and model slots](#agents-and-model-slots)
3. [Quality guards](#quality-guards)
4. [Concurrency and ordering](#concurrency-and-ordering)
5. [Observed timings](#observed-timings)
6. [Pipeline diagram](#pipeline-diagram)

## Pipeline stages

One chapter, in order:

1. **Presync** — `ChapterPreSync` (default) makes exactly one bundled
   Orchestrator turn per chapter before translation, syncing new names and
   terms into `CHARACTERS.md` / `GLOSSARY.md`. A stopword + frequency
   prefilter skips the turn when the translator reported nothing new and
   every name-like token is already indexed.
2. **Chunking** — the source splits into ~2500-token chunks (hard cap 3400)
   with continuity sentences carried between chunks.
3. **Translation** — parallel `JoinSet` workers translate chunks; each chunk
   gets `max_attempts` Translator↔Reviewer rounds.
4. **Guard** — the deterministic Rust guard in `agents/guard/audit.rs`
   screens every chunk in-process (< 1 ms): paragraph parity, glossary
   stems, register (`Sie`/`Du`) consistency.
5. **Repair** — on guard FAIL, the asymmetric `repair` slot fixes exactly one
   paragraph per turn (1-turn limit for span repair); multi-span failures
   fall back to a full-draft repair.
6. **Commit** — streaming Ordered Commit writes contiguous finished chunks to
   `translated/` in chunk order. Exhausted chunks are committed with a review
   marker instead of blocking the run.

## Pipeline diagram

```mermaid
flowchart LR
    P[Presync<br/>ChapterPreSync] --> C[Chunking<br/>~2500 tokens]
    C --> T[Translation<br/>JoinSet workers]
    T --> G{Guard<br/>audit}
    G -->|PASS| M[Commit<br/>ordered]
    G -->|FAIL| R[Repair<br/>1 span/turn]
    R --> M
    V[(Volume bible<br/>digests → map/reduce)] -. static prefix .-> T
```

The volume bible path runs beside the main flow: digests accumulate per
chapter and merge into a static prefix the provider can cache.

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
- Register audit: `Sie`/`Du` address forms are checked per span.
- Loop watchdog: a chapter with no pipeline progress for `loop_stall_secs`
  (default 180 s) is abandoned and re-translated whole, at most
  `max_chapter_retranslates` times (default 2).

## Concurrency and ordering

- Worker pool: `parallel_workers` (default 3) with `worker_stagger_ms`
  (default 400 ms) between starts; AIMD limiter adapts concurrency,
  growing slowly on clean chapters.
- Lookahead: the legacy serial path prepares the next draft while persisting
  metadata; the parallel path replaces it with the worker pool.
- All writes are atomic (`temp → flush → rename`); a chapter boundary is a
  tail-latency drain — the next chapter's chunks only start once all workers
  are done. No Python, no SQLite, pure Rust.

## Observed timings

Measured, not estimated (Intel laptop, server-side model time dominates):

- One live chapter (~3000 source tokens, non-reasoning translator): **~83 s
  wall**, ~46k tokens in / ~27k out, both chunks first-attempt.
- Typical steady-state chapter in the same setup: **~90 s**.
- Local mock harness (8 B-class profile: 400 ms TTFT + 15 ms/token):
  ~19 s/chapter steady-state; deterministic guard 0.1 ms; repair +9 s per
  extra failed chunk. Harness only — real quality comes from real runs.
