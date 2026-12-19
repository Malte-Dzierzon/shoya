# Pipeline

The core pipeline turns one imported chapter (`Vol_NN/raw/ch_NNN.md`) into
literary target-language text (`Vol_NN/translated/ch_NNN.md`) without ever
losing order, silently trusting stale output, or spending provider calls it
can prove unnecessary. It runs in three nested loops — once per volume
(bible, optional prepass), once per chapter (chunk, resume scan, presync,
snapshot), and once per chunk (translate, guard, repair/review, ordered
commit) — over OpenAI-compatible APIs. Two execution modes share the same
leaf stages: the default parallel pool (`review_mode: guard-fallback`) and
the legacy serial path (`always` / `selective`, which keeps the LLM reviewer
loop). For guard semantics, concurrency details, and timings see
[Architecture](architecture.md); this page is the stage-by-stage map.

## Quick links

[Stages](#stages) | [Data flow](#data-flow) | [Pinned guarantees](#pinned-guarantees) | [Known discrepancies](#known-discrepancies)

## Stages

```mermaid
flowchart TD
    subgraph VOL[Per volume, before chapter 1]
        B[Volume bible<br/>map/reduce, resumable]
        PP[Prepass<br/>optional, default off]
    end
    subgraph CH[Per chapter]
        RD[Read raw<br/>image-only short-circuit]
        CK[Chunking<br/>budget-sized]
        RS[Resume scan<br/>hash-verified clean set]
        PS[Presync<br/>prefilter + bundled call]
        SN[Snapshot<br/>Arc, once per chapter]
    end
    subgraph WK[Per chunk]
        TR[Translate<br/>TM replay or streamed call]
        GD{Guard audit<br/>deterministic}
        RP[Repair once<br/>pool mode only: span splice or full draft]
        RV[Reviewer loop<br/>serial modes only]
        CM[Ordered commit]
    end
    B --> PP --> RD --> CK --> RS --> PS --> SN
    SN --> TR --> GD
    GD -->|clean, serial modes| RV
    GD -->|findings, serial modes: into reviewer loop| RV
    GD -->|findings, pool mode| RP --> CM
    GD -->|clean, pool mode| CM
    RV -->|approved / bypassed| CM
    RV -->|rejected, attempts left| TR
    CM -->|exhausted / still failing| NR[Commit as needs-review<br/>+ sidecar]
    CM --> POST[Post-chapter passes<br/>curator, style refine, coherence]
```

### Per volume

0. **Volume bible** (`ensure_volume_bible`, `src/workspace/domain/volume_bible.rs`,
   called from `ensure_bible_before_volume` in `src/agents/pipeline/flow/volume.rs`).
   Purpose: give every chapter of the volume one static ≤40-line context
   block. Input: all `raw/ch_*.md` of the volume. Output:
   `Vol_NN/digests.json` plus `Vol_NN/VOLUME_BIBLE.md`. Map: one fast
   orchestrator call per missing chapter over a 6000-char stratified excerpt
   (bounded `JoinSet` + semaphore, background lane), each digest carrying a
   full-text `source_hash`. Reduce: one call over all digests → bible.
   Invariants: volumes with <2 chapters are a no-op; a fresh envelope
   fingerprint (digest version + every chapter hash) with bible and all
   digests present means zero LLM calls; the envelope is persisted only
   after the bible write succeeds, so a failed reduce cannot mark a stale
   bible fresh; best-effort — failure proceeds with an empty bible (generic, non-literary volumes skip generation entirely). The
   bible rides in the static `system` prefix (stage 6), never in `user`.
1. **Prepass** (optional, `prepass_extract`, default `false`, literary-profile volumes only;
   `maybe_run_prepass` in `flow/volume.rs` → `src/agents/context/prepass.rs`).
   Purpose: seed `CHARACTERS.md` / `GLOSSARY.md` and style exemplars once
   per volume so early chapters start at late-chapter context depth.
   Idempotent via `prepass_done` in `VOLUME.md`; best-effort.

### Per chapter

2. **Read + image-only short-circuit** (`process_chapter`, `src/agents/pipeline/flow/chapter.rs`).
   Image-only chapters (per `cleanse::is_image_only`) copy straight to
   `translated/`; no agent runs.
3. **Chunking** (`chunk_chapter`, `src/agents/context/chunk.rs`). Input: raw
   chapter text. Output: `Vec<Chunk { index, text, est_tokens, start }>`.
   Paragraphs are greedily packed to the token-budget target (default 2500,
   hard cap 3400; the learned budget from `TokenBudgetManager` in
   `src/agents/context/budget.rs` may only shrink the target), protected
   atoms (code, links, inline spans) are never split internally, and
   over-cap paragraphs fall back to sentence splitting. Short chapters
   (≤2200 estimated tokens, or ≤6 paragraphs within the cap, or no
   structural/narrative break under the cap) always stay one chunk.
   `Chunk.start` (`Continuation`, `StructuralBreak`, `NarrativeBreak`) is
   pure metadata: it later suppresses the previous-chunk anchor at scene
   boundaries. It is never part of the chunk text or the resume hash.
4. **Resume scan** (`hash_verified_clean_indices`,
   `src/workspace/io/translation/markers.rs`). The existing translated file
   is parsed and only chunks whose stored source-hash marker still matches
   (exact slice text + index + translator model + STYLE fingerprint + target
   language + source language + translator effort + prompt version) count
   as clean and are skipped. Hash-absent legacy entries are
   never silently trusted. The expected chunk total is recorded up front so
   a stopped chapter reads back as Partial, not Done.
5. **Presync** (`run_chapter_presync`, `src/agents/pipeline/presync.rs` →
   `run_structured_presync`, `src/agents/pipeline/presync_structured.rs`;
   only in `orchestrator_mode: chapter-pre-sync`, the default, and only
   when the resume scan left work). Purpose: file the chapter's new names
   and terms into `CHARACTERS.md` / `GLOSSARY.md` before any worker runs.
   A local proper-noun/stopword prefilter
   (`chunk_proper_nouns_covered`) skips the paid call entirely when every
   name-like token is already indexed (0 calls). Otherwise exactly one
   bundled single-shot strict-JSON Orchestrator call
   (`chat_structured::<PreSyncDelta>`) seeds the chapter directly — no
   tool rounds on this path. Its window is `cfg.timeout()` (the
   configured request timeout, default 120 s via
   `request_timeout_secs`); there is explicitly **no** 45 s cap. A lapse,
   parse failure, or evidence-free payload resolves to idle (no seeding
   this chapter) and the per-chunk metadata turns catch up — presync
   never fails the chapter. (The ≤2 tool-round cap belongs to those
   per-chunk metadata turns, stage 10, not to presync.) In the serial
   driver, the next chapter's presync may already run in the background
   during this chapter's pool drain (overlap); the concurrent-chapter
   driver disables that chaining.
6. **Snapshot** (`ChapterContextSnapshot::load`,
   `src/agents/pipeline/snapshot.rs`), built once per chapter after the
   presync and shared as an immutable `Arc` with every chunk worker: style
   block, project body, volume synopsis, volume bible, style examples,
   running recap + chapter summaries, glossary and characters (filtered to
   the live memory version). Workers filter this copy per chunk — no
   per-chunk file reads. Orchestrator metadata turns still read the live
   files, so a term indexed by chunk K reaches worker prompts from the next
   chapter on.

### Per chunk

7. **Translation** (`translator_input` in `src/agents/pipeline/attempt.rs`
   builds `TranslatorInput`; `translate_chunk_streaming_cached` in
   `src/agents/runtime/translator.rs` executes it). Input per chunk: the
   snapshot's static `Arc`s (STYLE + bible), a per-chunk `reference_ctx`
   filtered from the snapshot (glossary terms the chunk uses, roster incl.
   previous-chunk pronoun carry), the previous translated tail
   (`continuity_sentences`, default 3), a read-only source window (≤4
   trailing sentences of the previous chunk — empty at a `Chunk.start`
   break — plus 1 head sentence of the next; neither is ever translated),
   and the chunk text itself. An exact translation-memory hit replays the
   stored draft with no LLM call; fuzzy TM suggestions only ride along as
   reference, never replay, and feedback-conditioned retries bypass the TM
   entirely. Dispatch: in `guard-fallback` the bounded pool
   (`process_chapter_parallel`, `src/agents/pipeline/commit.rs`) keeps at
   most `parallel_workers + 2` `JoinSet` tasks in flight under an AIMD
   semaphore (`src/agents/runtime/aimd.rs`); in `always` / `selective` the
   serial loop (`process_chunk_with_lookahead`, `src/agents/pipeline/worker.rs`)
   runs one chunk at a time with optional lookahead drafts. Every call
   holds a provider-scheduler lane; translation preempts background work.
8. **Guard** (`audit_translation_mechanical`, `src/agents/guard/audit.rs`):
   deterministic, in-process, <1 ms. Paragraph parity, residue tokens and
   prompt delimiters, mojibake/alien-glyph residue, glossary stems and
   `Protected: yes` rows, character persona scope, merged profile-register
   violations, truncated output.
   Output: a findings list (empty = clean).
9. **Repair / review — the modes diverge after the guard.** Pool mode
   (`guard-fallback`): on guard findings, the asymmetric `repair` slot
   repairs exactly once — exactly one implicated paragraph per turn when
   all findings point at one paragraph (span repair: only that paragraph
   plus minimal context is sent, the splice leaves the rest
   byte-identical; dialogue register violations ship only the source
   span); ambiguous or wide failures fall back to a full-draft repair. No
   reviewer call runs on this path; a still-failing repair lands as
   needs-review (stage 10). Serial modes (`always` / `selective`): there
   is **no** repair-slot call — the guard's blocking findings and
   advisory signals go into the reviewer loop
   (`assess_draft` → `run_reviewer_attempts` in
   `src/agents/pipeline/review.rs`, driven from `worker.rs`), and a chunk
   commits only when the reviewer approves **and** the findings are
   empty. Rejection (or remaining findings) retries the translator with
   combined feedback, ≤ `max_attempts` rounds (default 2), then commits
   as needs-review. In `selective` mode a clean draft with empty findings
   is risk-scored by the pure `assess_review_risk`
   (`src/agents/pipeline/risk.rs`, via `prescreen_review` in
   `prescreen.rs`); only score 0 bypasses the reviewer, anything
   uncertain fails open to it.
10. **Ordered commit** (`commit.rs`, `pop_contiguous_ready`). Finished
    chunks buffer in a `BTreeMap` and flush only in contiguous pending
    order — a fast chunk 5 never lands before chunk 4. Each approved chunk
    is appended via `append_chunk_with_hash` (read-modify-`atomic_write`:
    temp → flush → rename) with a `<!-- honya:source-hash … -->` marker
    binding the exact slice to model, style stand, and language (stage 4).
    Approved text is appended app-side, never through a model call. The
    post-chunk orchestrator metadata turn is skipped entirely when
    presync already synced the chapter and the translator reported no
    discoveries (zero-call commit); otherwise it runs best-effort (≤2
    rounds) and an approved chunk is never rolled back over it. A chunk
    that exhausts its attempts, or still fails the guard after repair, is
    committed as needs-review: best-available text (possibly empty) with a
    `[REVIEW NEEDED]` banner in the chapter file plus a
    `review-reasons-NN.json` sidecar entry — on disk and counted committed
    for progress, but flagged for a human instead of blocking the run.
11. **Post-chapter passes** (best-effort; none can fail the chapter):
    join the previous chapter's lore curator (`curator.rs` — additive-only
   delta over a head excerpt + snapshot roster merged with the chapter's
   discoveries; protected rows refuse, established renderings stay),
   optional coherence sweep
    (`coherence_check`, default off), style refine every 6th chapter while
    `STYLE.md` is under 45 lines, then spawn this chapter's curator beside
    the next chapter. Telemetry emits one record per chunk on span drop
    (`telemetry.rs`, bounded channel; see
    [Architecture](architecture.md#telemetry)).

### Chapter driver and watchdog

Chapters run in queue order, or — with `parallel_chapters > 1` — in a
concurrent window whose finished results buffer in a `BTreeMap` and commit
through the same `pop_contiguous_ready` discipline, so usage, events, and
curator applies land in queue order even when a later chapter finishes
first (`run_volume_chapters_parallel`, `src/agents/pipeline/flow/volume.rs`). `process_chapter_watched`
wraps each chapter: a stall outside an active chunk call cancels and
re-translates the whole chapter (≤ `max_chapter_retranslates`, default 2),
after which the run halts; the resume scan makes the re-translation skip
chunks already clean on disk.

There is a **second, separate abort path** that consumes zero of that
retranslate budget: a pool pass that ends `Partial` without committing
anything new while the run is not stopped (e.g. a dispatcher stall — no
worker completes and no progress is made) ends the chapter as `Aborted`
(`PartialNext::AbortChapter` → `Outcome::Aborted` in `run_pool_phase`,
`src/agents/pipeline/flow/chapter.rs`). `process_chapter_watched` sees a
finished (not looped) chapter, so no watchdog retranslation is counted;
the run halts with the chapter aborted. Committed chunks stay on disk and
the remainder stays pending for resume. A pool-internal controlled abort
(`PoolOutcome::Aborted`, e.g. rate-limit abort in `commit.rs`) likewise
ends the chapter as `Aborted` rather than falling through to the serial
reviewer loop.

### After the pipeline: export (not a pipeline stage)

Export is an on-demand user action, not a stage `run_pipeline` executes
(`export_volume`, `src/export/mod.rs`). It gathers `translated/` chapters
(gaps and `NeedsReview`/`Failed`/`Pending` chapters become warnings, never
blockers), relinks a missing `Vol_NN/original.epub` from the shelf when
possible, then renders EPUB Path A (clone the original archive, patch only
mapped chapter XHTML, sync language/title/TOC; `src/export/epub/`) or
Path B (clean-room rebuild) — see [Usage](usage.md#export-a-volume).

## Data flow

| From → To | Payload |
|---|---|
| raw chapters → bible | per-chapter digests (`digests.json`), then one static bible string |
| presync → lexicon files | new characters/terms written to `CHARACTERS.md` / `GLOSSARY.md` |
| lexicon + style + bible → snapshot | one immutable `Arc<ChapterContextSnapshot>` per chapter |
| snapshot → translator request | static STYLE+bible in `system` (KV-cache prefix, `with_style_bible_block` in `src/agents/lexicon/prompts/scope.rs`); per-chunk filtered terms/roster, continuity tail, source window, and chunk text last in `user` (AGENT.md §2.4) |
| translator → guard | `TranslatorOut` draft (or TM replay) + usage |
| guard → repair/reviewer | findings list; span plan (`p_idx`) or full draft |
| workers → commit | chunk results buffered by index; contiguous prefix flushed in order |
| commit → disk | append-only `translated/ch_NNN.md` blocks with source-hash markers; `review-reasons-NN.json` sidecar; `telemetry.jsonl` |
| translated/ → export | gathered book; EPUB/DOCX/Markdown/HTML render on demand |

## Pinned guarantees

Enforced by tests (targeted filters chunk/bible/presync/worker/commit/epub/
audit/snapshot/repair/review/prepass/aimd/guard plus `tests/m9_paths.rs`
and `tests/m9_fuzz_markers.rs`):

- **Order:** contiguous-only flush incl. resume middle-holes
  (`streaming_flush_skips_clean_committed_middle_hole`,
  `src/agents/pipeline/tests.rs`); same discipline at chapter level;
  dispatch in-flight cap `workers + 2` (`dispatch_bound`, pinned by
  `parallel_m2_dispatch_bound_never_holds_n_tasks`).
- **Atomicity:** every persistent write is temp → flush → rename; a
  kill-mid-write test pins that a crash between temp write and rename
  leaves exactly the old content, and completed appends leave no temp
  litter (`append_leaves_old_or_new_never_torn`,
  `src/workspace/io/translation/io.rs`).
- **Resume honesty:** only hash-equal, model/style/source+target-language/
  effort/prompt-version-matching, review-clean chunks skip (`audit_hash_verified_skips_only_hash_equal_clean_chunks`);
  edited sources or a model switch retranslate exactly the affected chunks.
- **Chunk shape:** short chapters never split (`short_chapter_never_splits`);
  ≤6-paragraph and break-free-under-cap chapters stay whole
  (`src/agents/context/chunk/tests.rs`).
- **Bible freshness:** 40-line cap, stale-source rebuild of only the changed
  chapter, legacy-digest rebuild-once, failed-reduce-keeps-stale
  (`src/workspace/domain/volume_bible.rs` tests:
  `reduce_truncates_bible_to_40_lines`,
  `stale_source_rebuilds_only_changed_chapter_and_bible`,
  `legacy_flat_digests_and_bible_are_rebuilt_once`,
  `failed_reduce_keeps_bible_stale_and_rereduces_next_run`).
- **Presync budget:** presync seeding is the scanner chain only
  (window extraction / union scan / enrichment, one strict-JSON call
  per batch or window; the former G8 single-shot chapter call was
  removed, `src/agents/pipeline/presync_structured.rs:6-10`) under
  `cfg.timeout()` (default 180 s, `default_request_timeout_secs` in
  `src/model/config.rs`) after the local prefilter, and 0 calls when
  every name-like token is already indexed; the ≤2 tool-round hard
  break belongs to the per-chunk metadata turn
  (`phase3_metadata_turn_capped_at_two_rounds`,
  `phase3_metadata_tool_loop_hard_breaks_after_two_rounds`), and the
  prefilter's stopword/speech-verb exceptions are pinned by
  `phase3_stopword_prefilter_needs_repeat_or_speech_verb` (all in
  `src/agents/pipeline/tests.rs`).
- **Cache layout:** static STYLE+bible prefix in `system`, pinned by
  `style_block_wraps_complete_style_up_front`
  (`src/agents/lexicon/prompts/scope.rs`, testing `with_style_bible_block`);
  TM feedback retries bypass exact and fuzzy lookup
  (`tm_hit_skips_call_and_feedback_bypasses_cache`,
  `src/agents/runtime/translator.rs`).
- **Repair locality:** span splice keeps the rest of the draft
  byte-identical (`splice_paragraph_replaces_only_target_paragraph`);
  selective-review bypass requires risk score 0 with empty findings.

## Known discrepancies

Verified against the code on this branch; the code wins:

- **Resume-hash binding in Usage.** [Usage](usage.md#resume-and-retranslate)
  still states the source-hash marker binds the chunking params
  (`chunk_target_tokens`, `chunk_hard_cap_tokens`). The code deliberately
  does **not** bind the configured soft target: the realized slice text +
  index encode the actual boundaries, and binding the target would
  invalidate every chunk whenever the learned budget moves
  (`ChunkResumeKey` rationale, `src/workspace/io/translation/markers.rs`).
  Architecture now states the same binding as the code.
- **Presync seeding path.** There is no bundled single-shot presync
  call: seeding runs through the scanner chain only
  (`run_chapter_presync_inner` in `src/agents/pipeline/presync.rs`),
  fully indexed chapters spend zero presync calls, and every
  non-applied outcome resolves uncovered/idle — the per-chunk
  metadata turns catch up.

## Where the pipeline could get leaner

Analysis only — no rebuild is implied. The default path is already lean in
provider calls (per chunk: one translator call plus at most one repair;
presync/bible/prepass amortized or resumable). The remaining duplication is
in code paths and repeated local reads, not in tokens:

- **Telemetry replay (done, R9.1/S5).** The `TokenBudgetManager` is hoisted
  once per volume (`flow/{volume,chapter}.rs`): the first chapter folds up
  to 500 trailing `telemetry.jsonl` lines, later chapters fold only lines
  appended since (`observe_volume_history_incremental`, `budget.rs`) —
  mid-run lines still feed later chapters' means, with no per-chapter
  full re-read.
- **Serial-path continuity re-read (small, low risk).** The serial worker
  and lookahead spawn re-read the translated file per chunk for the
  continuity tail (`last_translated_sentences` in `worker.rs` /
  `attempt.rs`), while the pool path chains in-memory predecessor tails
  (`approved_predecessor_tail`, `commit.rs`). Carrying the tail in memory
  on the serial path mirrors the pool.
- **Three lexicon-seeding passes (medium, owner decision).** Bible map
  entities, prepass extraction (default off), and per-chapter presync all
  extract names/terms from the same raw text at different times. The
  prepass could seed from existing `digests.json` entities instead of its
  own LLM pass when both are enabled. Quality risk for early chapters —
  needs an owner call.
- **Two chunk engines (large, owner decision).** `worker.rs` (serial:
  attempts + reviewer + lookahead) and `pool.rs` (parallel: one pass +
  one repair) implement translate → guard → repair separately around the
  already-shared `attempt.rs` / `repair.rs` helpers. Unifying them behind
  one attempt loop with the reviewer as an optional stage is the largest
  maintainability win and the largest regression risk; it also raises the
  question of whether the serial `always`/`selective` path (and its
  speculative lookahead drafts, whose spend is discarded whenever the
  prepared input no longer matches) stays supported at all.
