# Pipeline Current State — Read-Only Audit (2026-12-19)

> Inventory of the shoya translation pipeline **as it is** at `main` @ `5d57016`.
> This is a descriptive audit, not a redesign proposal: no rebuild plans are
> made anywhere below. Load-bearing claims are tagged
> `[VERIFIED]` (read in the current code by the writer),
> `[SCOUT-RECONSTRUCTED]` (evidence-pack reconstruction, not re-read by the
> writer), `[INFERENCE]`, or `[UNVERIFIED]`. Anchors are `path:line` inline;
> paths are relative to the repository root unless noted. Where the evidence
> pack's anchors were wrong, the corrected anchor is used and the correction
> is listed in §2.3.

---

## 1. Executive Summary

Shoya is a Rust CLI/TUI/headless application that translates book volumes
chapter by chapter, chunk by chunk, through LLM calls, with a layered
pre-seeding stage (volume bible, optional prepass, volume scan, per-chapter
pre-sync), deterministic guards, optional LLM review/repair, and hash-bound
resume. [SCOUT-RECONSTRUCTED]

What the pipeline **is** today [VERIFIED]:

- A volume-ordered driver: `ensure_bible_before_volume` →
  `maybe_run_prepass` → `run_volume_chapters`, ending in exactly one
  `PipelineFinished` event (`src/agents/pipeline.rs:442-455`).
- A two-driver chapter engine: a serial loop when `parallel_chapters == 1`
  (`src/agents/pipeline/flow/volume.rs:230-255`) and a bounded concurrent
  driver (default 2 chapters, clamp 1..4) with exactly one ahead-pre-sync
  (`src/agents/pipeline/flow/volume.rs:590-676` [SCOUT-RECONSTRUCTED]).
- A scanner-chain-only pre-sync: the former G8 single-shot call was removed
  (R1); window extraction / union scan / enrichment are the only seeding path,
  and every non-applied outcome resolves idle — per-chunk metadata turns catch
  up (`src/agents/pipeline/presync_structured.rs:6-10` [VERIFIED]).
- A hash-bound resume: a committed chunk is skipped only when the full
  `ChunkResumeKey` plus the exact source-slice hash still match
  (`src/workspace/io/translation/markers.rs:91-144` [VERIFIED]).
- A guarded commit path: ordered contiguous-prefix flush with abort shells
  (`src/agents/pipeline/commit/flush.rs:85-95` [VERIFIED]), and an EPUB export
  that hard-refuses silently shipping `NeedsReview` prose
  (`src/export/epub/render.rs:105-122` [VERIFIED via grep]).

What it **is not** [VERIFIED / SCOUT-RECONSTRUCTED]:

- Not a single-shot-per-chapter pipeline: every LLM call sits behind
  ping-tick/hold budgets, a deadline client, an idle-gated stream watchdog and
  a pipeline stall watchdog (§9); there is no single "deadline" site
  (Q10, §14).
- Not language-neutral end to end: the core is profile-driven, but the scanner
  language set is closed (`ja|zh|ko|th|de|en|fr`,
  `src/agents/pipeline/presync_structured/window_scan.rs:55-61` [VERIFIED]),
  several guards/prompts hard-code DE/Thai/JP behaviour, and the UI target
  cycle reaches only DE↔EN (§10) [SCOUT-RECONSTRUCTED].
- Not automatically exported: there is no `finalize_volume` symbol and no
  automatic EPUB at volume end; export is a separate user/App path
  [SCOUT-RECONSTRUCTED].
- Not uniformly budget-bounded: the window-only chapter pre-sync path is
  uncapped (`window_scan.rs:733` passes `None`) while the union chapter path
  is capped at 20 counted calls (`union_scan.rs:468`) [VERIFIED] — Q3, §13.

Biggest risks up front [INFERENCE, details §13]: (1) the seed bypass
`ensure_new_project_seed` ignores the P2 attempt ceiling and the kill switch,
so a failing seed can be re-paid per chapter (Q2); (2) the uncapped
window-only presync (Q3) plus the append-only `window_scan_done` cache (Q6)
create unbounded spend/growth surfaces on scannerless volumes; (3) the
`Aborted` vs `Err` asymmetry — an aborted chapter halts the whole run, an
errored chapter does not (`src/agents/pipeline/flow/volume.rs:392-447`
[VERIFIED]) — is correct-by-design but easy to misread operationally;
(4) `docs/pipeline.md` still describes the removed G8/120 s presync (§2.2).
No performance numbers are carried over from earlier reports (§12).

## 2. Repository- und Versionsstand

### 2.1 Aufnahme-Stand

| Item | Value |
|---|---|
| Branch (audit base) | `main` |
| HEAD | `5d57016` — Merge p2-presync: presync total-call budget guardrail + prepass attempted-marker [VERIFIED: `git log -1`] |
| Aufnahme-Datum | 2026-12-19 [VERIFIED] |
| Working tree at record time | clean (`git status --porcelain` empty) [VERIFIED] |
| Writer branch | `Malte-Dzierzon/audit-pipeline-current-state` (created from `5d57016` for this deliverable; not pushed) [VERIFIED] |
| Sync-Stand | `origin/main` not fetched/compared during the audit; no sync claim is made [UNVERIFIED] |

### 2.2 Jüngste relevante Merges (Kontext, aus `git log`) [VERIFIED]

- `5d57016` **P2** — per-presync total-call budget guardrail + prepass
  attempted-marker (`64692bc`, `f723ca6`).
- `3e85c41` **R1** — G8 single-shot pre-sync removed; scanner chain is the sole
  presync source (`1642936`).
- `ede5aba` **X1** — request timeout 180 s / loop stall 240 s defaults baked in
  (`f9db9f8`).
- `b951bc3` **C1** — AIMD time-based regrowth, parallel export renders,
  single-read chunk commit, stagger-permit overlap.
- `78345b6` **P1** — presync economy: window done-cache, volume fingerprint
  gate, prepass skip-if-seeded, incremental bible digests, MAP_WORKERS 8.
- `6f52345` **T1** — translator fine-tunes (cap escalation from attempt 2,
  feedback storage, pool repetition parity, pause abort, reviewer cap).
- `16f0ca2` **bounds** — last unbounded waits capped (background acquire,
  curator/presync joins, stream connect/header, ping-tick budgets).
- `a07d07d` **idle-content** — content-gated stream idle watchdog.
- `1699240` **prepass-lane** — prepass on orchestrator lane; stream/structured
  deadline differentiation.
- `0a34de8` **prepass-deadline** — hard total deadline per LLM call via
  `DeadlineClient`.

### 2.3 Dokumentations-Widersprüche und Pack-Korrekturen

**Code wins.** The following documentation statements are stale [VERIFIED]:

1. `docs/pipeline.md:283-291` — "presync is a single-shot strict-JSON call
   under `cfg.timeout()` (default 120 s …)" is **stale**: G8 was removed (R1),
   the default request timeout is 180 s
   (`src/model/config.rs:276-278` [VERIFIED],
   `src/agents/pipeline/presync_structured.rs:6-10` [VERIFIED]).
2. `docs/pipeline.md:314-316` — "The bundled single-shot call fires only when
   the local prefilter finds uncovered candidates …" is **stale**: the
   single-shot is gone; uncovered chapters resolve uncovered/idle and the
   per-chunk metadata turns catch up (`src/agents/pipeline/presync.rs:797-821`
   [VERIFIED]).
3. `repair_model` doc/code mismatch: the doc comment at
   `src/model/models.rs:310-311` reads "explicit `repair` slot, else reviewer,
   else translator", but the code (`src/model/models.rs:312-314` [VERIFIED])
   is `self.repair.clone().unwrap_or_else(|| self.reviewer.clone())` — the
   translator fallback is unreachable as written. [VERIFIED]

**Evidence-pack corrections applied in this document** (writer re-reads):

- **PK-1 (Q8 resolved, pack wrong):** Pack §D classified style-refine as the
  "refine lane". Code says otherwise: `maybe_refine_style` builds its client
  from `ctx.models.orchestrator` (`src/agents/pipeline/style_refine.rs:65`
  [VERIFIED]) and sends `model: ctx.models.orchestrator.model` (line 99
  [VERIFIED]). Style-refine runs on the **orchestrator** lane, bounded by
  `cfg.timeout()` on the background lane (lines 78-79). Q8 is therefore
  **geklärt** (§14).
- **PK-2:** Pack line 65 token typo "`=V />OLUME.md`" is corrected to
  `VOLUME.md` throughout (the underlying claim — per-chapter usage folds into
  `VOLUME.md` — is unaffected) [VERIFIED as typo].
- **PK-3 (repair_model precision):** see item 3 above; the pack's shorthand
  "doc comment says translator" is imprecise — the comment lists reviewer
  first, then an unreachable translator step.
- **PK-4 (scanner comment/code tension, beyond pack Q3):** the P2 comment at
  `src/agents/pipeline/presync_structured/scanner.rs:62-68` [VERIFIED] states
  the 20-call cap bounds "one chapter presync" including windows; the
  window-only chapter path (`window_scan.rs:733` `None` [VERIFIED]) is not
  bound by it. Documented as Q3 in §13/§14.

No other pack anchor checked by the writer was found wrong; §2.1/§4–§10 cite
the re-read anchors.

## 3. Gesamtarchitektur

Textual layer diagram (top = user-facing, bottom = persistence) [SCOUT-RECONSTRUCTED
except where anchored]:

```
┌────────────────────────────────────────────────────────────────────┐
│ Entry: CLI (main.rs --import/--run) · TUI/App · headless runner    │
│        (headless::run_import_headless, shared import_flow)         │
├────────────────────────────────────────────────────────────────────┤
│ Pipeline drivers                                                   │
│   run_pipeline / run_project_pipeline (pipeline.rs:425-455)        │
│   ├─ volume driver: serial loop | concurrent driver (flow/volume)  │
│   ├─ chapter flow: presync → snapshot → chunk dispatch             │
│   │     (flow/chapter.rs) · serial worker (worker.rs)              │
│   │     · pool dispatcher + ordered commit (commit.rs/flush.rs)    │
│   └─ post-chapter passes: coherence, curator, style-refine,        │
│        volume-end condense (pipeline/curator.rs)                   │
├────────────────────────────────────────────────────────────────────┤
│ Agents / model lanes (ModelSet: orchestrator, translator,          │
│   reviewer, refine, repair?, curator?)  src/model/models.rs        │
│   translator · reviewer · repair · orchestrator (bible/prepass/    │
│   scan/style-refine) · curator · coherence (reviewer lane)         │
├────────────────────────────────────────────────────────────────────┤
│ LLM client layer                                                   │
│   ClientSet (failover) · DeadlineClient · ProviderScheduler        │
│   (lanes/429 gate) · retry policy · SSE transports (OpenRouter/    │
│   Google) with IdleGate · AIMD admission (SharedChapterPool)       │
├────────────────────────────────────────────────────────────────────┤
│ Workspace persistence                                              │
│   PROJECT.md · VOLUME.md (VolumeData) · VOLUME_BIBLE.md +          │
│   digests.json · GLOSSARY.md · CHARACTERS.md · STYLE.md (body +    │
│   honya:data JSON blocks) · Vol_NN/raw · Vol_NN/translated ·       │
│   translation-memory.json (+ journal) · telemetry.jsonl            │
├────────────────────────────────────────────────────────────────────┤
│ Debug bus / metering (side channels, never on the commit path)     │
│   debug-bus.jsonl + debug-snapshot.json · cache-prefix metering ·  │
│   per-volume telemetry.jsonl                                       │
└────────────────────────────────────────────────────────────────────┘
```

Layer notes:

- **CLI/TUI/headless:** import is reachable via CLI `--import`
  (`main.rs:82-90,274-286,312-313` [SCOUT-RECONSTRUCTED]) and headless
  (`headless.rs:532-583`, dest-exists → bail) [SCOUT-RECONSTRUCTED], both over
  the shared `run_import` (`import_flow.rs:16-31`) [SCOUT-RECONSTRUCTED].
- **Pipeline drivers:** `run_pipeline` seeds the queue, then bible → prepass →
  chapters → TM flush → exactly one `PipelineFinished`
  (`src/agents/pipeline.rs:442-455` [VERIFIED]). Project runs chain volumes
  under one run control (`run_project_pipeline`, `pipeline.rs:462+`
  [VERIFIED header]).
- **Agents:** model slots are `orchestrator/translator/reviewer/refine` plus
  optional `repair`/`curator`; effective fallbacks are
  `repair_model()` → reviewer (`models.rs:312-314` [VERIFIED]) and
  `curator_or_orchestrator()` → orchestrator (`models.rs:318-322` [VERIFIED]).
- **LLM client:** see §9 — three timeout layers (transport deadline,
  `DeadlineClient`, pipeline watchdog) plus the content-gated `IdleGate`.
- **Workspace persistence:** Markdown files carry a trailing
  `<!-- honya:data -->` JSON block as source of truth with the Markdown body
  as derived view (`data_block.rs:1-8` [SCOUT-RECONSTRUCTED]); all domain
  writes go through atomic temp→sync→rename (§8).
- **Debug bus:** append-only JSONL + atomic snapshot, bounded channel,
  drop-not-block (`debug/bus.rs:9-15,387-404` [SCOUT-RECONSTRUCTED]); §12.

## 4. Vollständiger Ablauf der Pipeline

Stages with triggers and skip conditions (details §5; anchors §5 table).
The volume driver order is bible → prepass → chapters
(`src/agents/pipeline.rs:442-444` [VERIFIED]); the prepass itself runs the
volume scan first, independent of `prepass_done` [SCOUT-RECONSTRUCTED].

```mermaid
flowchart TD
    A[Import EPUB / file<br/>--import or headless] --> B[Scaffold project<br/>PROJECT/CHARACTERS/GLOSSARY/STYLE/VOLUME.md]
    B --> C{Volume start}
    C --> D[Volume bible<br/>skip: non-literary, &lt;2 chapters, fresh fingerprint]
    D --> E[Volume scan + optional prepass<br/>scan: fingerprint hit = 0 calls<br/>prepass skip: off/non-literary/done/attempts≥2+roster]
    E --> F{Per chapter}
    F --> G[Chapter presync<br/>window-only / union / scannerless branch]
    G --> G1{Seed guard<br/>ensure_new_project_seed<br/>empty roster + not prepass_done}
    G1 -->|seed| G2[Inline head-sample prepass<br/>orchestrator lane]
    G2 --> H[Snapshot freeze<br/>ChapterContextSnapshot]
    G1 -->|no seed| H
    H --> I[Chunking<br/>profile-aware, ≤ target/hard cap]
    I --> J{Resume check<br/>ChunkResumeKey + slice hash match?}
    J -->|clean hit| K[Skip chunk, replay stored]
    J -->|miss/stale| L[Translate chunk<br/>serial worker or pool dispatch<br/>TM exact hit skips LLM]
    L --> M{Guard assess}
    M -->|pass pool| N[Repair if needed<br/>1 span-splice/full repair]
    M -->|pass serial| O[Approval = review + empty audit<br/>or prescreen Approve]
    N --> P{Guard pass after repair?}
    P -->|yes| Q[Commit chunk<br/>ordered contiguous flush]
    P -->|no| R[NeedsReview sidecar<br/>review-reasons JSON]
    O --> Q
    R --> Q
    L -->|429 / infra| S[Hold/backoff<br/>serial: 5→60s · pool: abort+pressure]
    S --> L
    L -->|feedback retry| T[Attempt ≤ max_attempts<br/>salvage decision]
    T --> L
    Q --> U{More chunks / chapters?}
    U -->|yes| F
    U -->|no| V[Chapter end passes<br/>coherence? curator, style-refine every 6th]
    V --> W{Chapter outcome}
    W -->|Completed| X[done + ChapterCompleted]
    W -->|NeedsReview| Y[done + need_review, no ChapterCompleted]
    W -->|Aborted| Z[failed + backlog + ctl.stop<br/>HALT whole run]
    W -->|Err| AA[failed + backlog<br/>run CONTINUES]
    X --> AB[Volume end: condense, Halt::Completed]
    Y --> AB
    AB --> AC[Run end: flush TM, exactly one PipelineFinished]
    AC --> AD[Export separate path<br/>MD / DOCX / EPUB<br/>EPUB refuses NeedsReview]
    G -.->|kill switch off| H
    G -.->|covered G5| H
    G -.->|uncovered G7 disabled| H
    D -.->|client fail| C2[Continue bible-less]
    L -.->|watchdog trip| AE[Retranslate unfinished<br/>≤ max_chapter_retranslates]
    AE --> L
```

Stage-by-stage (trigger / skip):

1. **Import** — CLI `--import` or headless; slug from dest name else
   `slugify(title)`; EPUB gets `.epub_work` + `images/`, byte-copied
   `original.epub` (skip on identical size+mtime), spine-href map persisted;
   non-EPUB via MarkItDown [SCOUT-RECONSTRUCTED]. Non-append import writes
   source metadata to `VOLUME.md` and (non-append only) the detected source
   language to `PROJECT.md` [SCOUT-RECONSTRUCTED].
2. **Scaffold** — `create_project_for_language_domain`
   (`scaffold.rs:275-280` [SCOUT-RECONSTRUCTED]) creates root, `images/`,
   `Vol_NN/raw|translated`; `PROJECT.md`/`GLOSSARY.md`/`STYLE.md` written only
   when absent, `CHARACTERS.md` only when literary+absent, `VOLUME.md` always
   rewritten after loading the existing one [SCOUT-RECONSTRUCTED]. Legacy
   defaults: missing source language → Auto, literary → true, target → Thai
   (`scaffold.rs:16-65,138-164` [SCOUT-RECONSTRUCTED]).
3. **Volume bible** — two-stage (map → reduce), ≤40 lines, `VOLUME_BIBLE.md`
   + `digests.json` (`volume_bible.rs:1-19,37-49` [SCOUT-RECONSTRUCTED]).
   Skip: non-literary profile; <2 chapters → `Ok(false)`; fresh
   (file+fingerprint+count match) → 0 calls; client failure → continue
   bible-less (`flow/volume.rs:41-74` [SCOUT-RECONSTRUCTED]). See §5.
4. **Volume scan (S4) + Prepass** — the scan runs at the top of
   `maybe_run_prepass` on every run regardless of `prepass_extract`/mode/
   profile; 0 calls only on kill switch off or stopped
   [SCOUT-RECONSTRUCTED]. Prepass skips, in order: `!prepass_extract`
   (default false, `config.rs:324` [SCOUT-RECONSTRUCTED]) | non-literary |
   stopped; `prepass_done`; attempts≥2 with non-empty roster (P2); roster
   non-empty with style examples present [SCOUT-RECONSTRUCTED]. The attempt
   counter increments **before** the call [SCOUT-RECONSTRUCTED].
5. **Chapter presync** — `run_chapter_presync_inner` order: stopped/idle
   guards → `structured_active` → candidates computed once → **seed first**
   if structured-active (`ensure_new_project_seed`) → G6 log-only roster
   before/after → scanner chain → G5 covered gate → G7 vestigial dispatch
   (log `outcome=disabled` when structured-active; G8 removed) → idle
   (`src/agents/pipeline/presync.rs:652-822`; G5/G7 at 750-821 [VERIFIED]).
   Window mode iff `is_scannerless_text(source, raw)`
   (`presync.rs:687-693` [SCOUT-RECONSTRUCTED]).
6. **Chunking** — `chunk_chapter_with_profile(md, target, hard_cap, profile)`,
   `target = min(target, hard_cap)` (`chunk.rs:103` [SCOUT-RECONSTRUCTED]);
   atoms protect code/links/emphasis/ruby; single-chunk fast paths; greedy
   packing to target with structural-break, narrative-signal and size flushes
   [SCOUT-RECONSTRUCTED]. `ChunkStart` is pure metadata — never in text or
   resume hash — but gates continuity (`chunk.rs:15-19` [SCOUT-RECONSTRUCTED]).
7. **Snapshot** — built once per chapter **after** presync, shared as
   immutable `Arc` (`src/agents/pipeline/snapshot.rs:1-29` [VERIFIED]);
   mid-chapter edits reach prompts only from the next chapter.
8. **Translation dispatch** — GuardFallback (default) → pool only;
   Always/Selective → serial worker + lookahead
   (`flow/chapter.rs:854-894` [SCOUT-RECONSTRUCTED]). TM exact hit replays a
   stored draft and skips the LLM; **only successful complete drafts are
   stored**, feedback retries bypass TM, truncated-salvage errors are never
   cached [SCOUT-RECONSTRUCTED].
9. **QA gates** — `repair::assess` (mechanical audit → DE stem → pronoun →
   canonical names → semantic → dialogue register) decides commit / repair /
   review; serial approval additionally needs `review.approved && audit
   empty` (`worker.rs:687` [SCOUT-RECONSTRUCTED]); pool guard-fail gets
   exactly 1 repair, then `NeedsReview` [SCOUT-RECONSTRUCTED]. §9.
10. **Commit** — pool: `pop_contiguous_ready` contiguous prefix only, aborted
    chunks become needs-review shells, gate-closed reinsertion
    (`flush.rs:85-95` [VERIFIED]). Serial chapter commit folds usage into
    `VOLUME.md` however the chapter ended, then branches on outcome (§9)
    [SCOUT-RECONSTRUCTED].
11. **Volume end** — no `finalize_volume`; serial exhaustion folds/aborts the
    pending pre-sync, joins the curator, runs local `volume_end_condense`,
    returns `Halt::Completed` [SCOUT-RECONSTRUCTED].
12. **Export** — separate user/App path, never automatic at volume end
    (`export/mod.rs:63-72` [SCOUT-RECONSTRUCTED]); EPUB hard-refuses on any
    warning containing `NeedsReview` (`src/export/epub/render.rs:105-122`
    [VERIFIED via grep]); Path A byte-clones `original.epub` when present,
    unpatched-href is a hard error, other Path-A errors fall back to Path B
    with a `fallback_reason` string [SCOUT-RECONSTRUCTED].

## 5. Komponenten und Verantwortlichkeiten

| Komponente | Verantwortung | Kern-Quelldateien | Trigger / Skip |
|---|---|---|---|
| Import (`run_import`, headless `run_import_headless`) | EPUB/file → workspace chapters, metadata, `original.epub`, spine map | `main.rs:82-90,274-286,312-313`; `headless.rs:532-583`; `import_flow.rs:16-84` [SCOUT] | dest exists → bail (headless); byte-copy skip on identical (size, mtime) |
| Scaffold (`create_project_for_language_domain`) | Dirs + PROJECT/CHARACTERS/GLOSSARY/STYLE/VOLUME.md seeding | `scaffold.rs:275-351,524-551` [SCOUT] | metadata only when absent (VOLUME.md always rewritten after load); CHARACTERS only literary+absent |
| Volume bible (`ensure_volume_bible`) | Two-stage map→reduce ≤40-line bible + digests; fingerprint invalidation | `volume_bible.rs:37-49,82-185,246-461` [SCOUT] | skip: non-literary; <2 chapters; fresh fingerprint → 0 calls; client fail → bible-less |
| Volume scan S4 (`maybe_run_volume_scan`) | Whole-volume algorithmic/window scan before ch.1; fingerprint-gated | `scanner.rs:559-734,784-799` [SCOUT] | runs every `maybe_run_prepass` entry; 0 calls only kill-switch off / stopped; equal fingerprint → skip |
| Prepass (`maybe_run_prepass`, `run_prepass`) | Synopsis+sample → chars/terms/style examples in 1 structured call | `flow/volume.rs:103-211`; `context/prepass.rs:108-276` [SCOUT] | skip order §4.4; counter incremented before call; empty → `Ok(None)` |
| Seed guard (`ensure_new_project_seed`) | Empty roster + no `prepass_done` → inline head-sample prepass | `presync_structured.rs:307-336` [VERIFIED] | caller gate: `structured_active` (ChapterPreSync+literary); ⚠️ no attempt increment, no kill-switch check (Q2) |
| Window scan E1 (`run_window_scan_for_chapter`, `extract_and_apply`) | LLM span extraction for scannerless sources; done-cache; ≤64 entries/window | `window_scan.rs:37-48,53,70-161,504-582,683-740` [SCOUT; 55-61,733 VERIFIED] | window mode iff scannerless text; chapter path **uncapped** (`None`, Q3); failed iff windows>0 && all failed |
| Union scan E3 (`union_scan_capped`) | Window extraction **first**, then algorithmic reconciliation, neutral classification ≤40/batch, enrichment | `union_scan.rs:1-21,272-398,437-469` [VERIFIED] | scanner languages only; chapter total cap 20 (`Some(SCANNER_CHAPTER_MAX_CALLS)`) |
| Scanner enrichment/classify (`enrich_candidates_capped`) | Batch enrichment (1 re-batch, then discard+count); deferred re-enter next presync | `scanner.rs:5-13,39-68,75-91` [SCOUT; 49-68 VERIFIED] | volume caps 50/13/13 = 76 total; chapter ≤3+3 batches; P2 ceilings defer, never fail |
| Entity scan (`scan_chapter`) | Algorithmic candidates per subtag dispatch + generic fallback | `entity_scan.rs:42-51,183-530` [SCOUT] | per-subtag `scan_jp/zh/ko/th/de` + latin en/fr + generic fallback |
| Chapter presync (`run_chapter_presync_inner`) | Seed → roster log → scanner chain → G5 covered → G7 (vestigial) → idle | `presync.rs:652-822,499-556` [VERIFIED 750-821] | G5 covered → return; G8 removed; kill switch gates chain + bg spawn |
| G11 application (`commit.rs:136-141` call site) | Per-chunk discoveries → files when metadata turn is skipped | `presync_structured/scanner.rs:801-959` [SCOUT] | ApplyDirectly iff ChapterPreSync && scanner-enabled, else Discard; PerChunk never G11 |
| Chunker (`chunk_chapter_with_profile`) | Protected-atom regrouping, sentence/hard splits, greedy packing | `chunk.rs:1-19,65-128,147-308` [SCOUT] | single-chunk arms §4.6; structural/narrative/size flushes |
| Context assembly (`ChapterContextSnapshot`, `attempt.rs`, `continuity.rs`) | Frozen per-chapter prompt context: style+bible system block, user prefix order, glossary/character filters | `snapshot.rs:1-29,83-120` [VERIFIED 1-29]; `attempt.rs:86-231`; `continuity.rs:567-626` [SCOUT] | built once/chapter after presync; glossary literal-match cap 80, TopK 20; chars cap 40 |
| Translator dispatch (serial worker / pool) | Chunk→LLM with TM, retries, salvage; GuardFallback→pool-only | `flow/chapter.rs:854-894`; `worker.rs`; `pool.rs:38-66,151-163,240-312` [SCOUT] | dispatcher bound workers+2; AIMD semaphore shared volume-wide |
| Translation memory (TM) | Exact replay + fuzzy suggestions; stricter key than resume | `translator.rs:227-437`; `persist.rs:11-249` [SCOUT] | off: env/flag/`cfg!(test)`; feedback retries bypass; salvage errors never stored |
| Guard `repair::assess` | Mechanical/DE/pronoun/name/semantic/register verdicts | `repair.rs:9-13,73-157,166-251` [SCOUT] | pool: exact para count, ratio 0.85–1.45 iff src≥50; fail → 1 repair → NeedsReview |
| Reviewer (serial only) | LLM approve/reject; prescreen bypass for Selective+clean+risk 0 | `review.rs:43-154`; `prescreen.rs:27-68`; `scope.rs:133-158` [SCOUT] | pool/GuardFallback: **no** LLM reviewer — guard pass = commit; Always never prescreens |
| Repair (`repair_model`) | Span-splice (single-para/dialogue) else full rewrite | `pool.rs:464-626,517-533`; `models.rs:309-314` [VERIFIED] | explicit repair slot else **reviewer**; splice neighbours byte-identical |
| Coherence check | Warning/conflict findings only, never auto-applied | `coherence.rs:19-21,68-73,102`; `review.rs:416-532` [SCOUT] | trigger `cfg.coherence_check && literary` at chapter finish (default false; live true per pack) |
| Curator (lore) | Background roster curation beside N+1, applied before N+1 returns | `curator.rs:1-63,96-117`; `flow/chapter.rs:692-708` [SCOUT] | skip: total==1&&covered, non-literary, test/stopped/no client; join bounded `cfg.timeout()` |
| Style refine | ≤3 new STYLE.md rules from chapter tail | `style_refine.rs:36-142` [VERIFIED 36-112] | literary only, every 6th chapter, STYLE<45 lines, non-empty tail; **orchestrator lane** (PK-1) |
| Metadata turn | ≤2-round tool loop per chunk (PerChunk owner) | `presync.rs:854-933`; `commit.rs:148-218` [SCOUT] | skip iff `!has_disc` or ChapterPreSync → G11 direct or discard |
| Ordered commit / flush | Contiguous-prefix commit, abort shells, gate reinsertion | `commit/flush.rs:21-164` [VERIFIED 85-95]; `commit.rs:220-278` [SCOUT] | gate-closed reinserts batch; aborted → shell (first reason kept) |
| Chapter/volume commit (`flow/volume.rs`) | Usage fold, outcome branches, halt semantics | `flow/volume.rs:218-449,549-843` [VERIFIED 392-447] | Aborted → halt run; Err → continue (§9) |
| Export | MD/DOCX parallel renders, EPUB last; Path A clone / Path B clean-room | `export/mod.rs:25-203`; `export/epub/render.rs:94-149` [VERIFIED gate 105-122] | EPUB refuses on `NeedsReview` warning string; unpatched href hard error |
| LLM client chain | SSE + IdleGate, DeadlineClient, failover, retry, ProviderScheduler | `llm/client/{sse,retry}.rs`; `client_set.rs:29-155`; `rate_limit.rs:31-297` [SCOUT; IdleGate VERIFIED] | §9 timeout layers; failover upstream-429 only, each lane/model once |
| AIMD admission (`SharedChapterPool`) | Volume-wide concurrency budget; halve on pressure, regrow on cleans | `runtime/aimd.rs:1-214`; `pool.rs:38-66,151-163` [SCOUT] | +1 every 4th clean OR ≥2 cleans after 45 s window (C1) |
| Watchdog | Stall + repetition detection; external-wait arms | `pipeline/watchdog.rs:30-40,179-185,254-256,331-335,441-467` [VERIFIED 254-256,441-467] | enabled iff `loop_stall_secs>0` (default 240); trip → retranslate ≤2 |
| Debug bus + metering | JSONL records, snapshot, cache-prefix hit-rate (measurement only) | `debug/bus.rs:9-404`; `llm/metering.rs:9-131` [SCOUT] | `SHOYA_DEBUG=0` off; bounded chan 1024, drop-not-block |

All "SCOUT" rows are pack reconstructions not individually re-read by the
writer; VERIFIED rows were read in the current tree (§2.3 lists corrections).

## 6. Datenfluss und Datenstrukturen

**Persisted artifacts** [SCOUT-RECONSTRUCTED unless anchored]:

- Per volume `Vol_NN/`: `raw/ch_*.md`, `translated/ch_{:03}.md`,
  `VOLUME_BIBLE.md`, `digests.json`, `VOLUME.md` (data block), `reruns/`,
  `telemetry.jsonl`, `exports/`.
- Project root: `PROJECT.md` (body-only snapshot), `GLOSSARY.md`,
  `CHARACTERS.md` (tombstones for removed ids), `STYLE.md` (body preserved
  across data-block writes), sidecars `glossary-conflicts.json`,
  `review-reasons-{ch:02}.json`, `<root>/translation-memory.json` (+
  `.journal.jsonl`, mode 0600). Corrupt/missing data block → default +
  debug trace (`data_block.rs:18-48`) [SCOUT].
- Translated file blocks: `<!-- honya:chunks-total -->` up front (crash ⇒
  Partial), per chunk `<!-- honya:chunk N -->` +
  `<!-- honya:source-hash N <hex> -->` (`markers.rs:13-40`;
  `flow/chapter.rs:303-312`) [SCOUT].

**Who writes / reads what** (selected) [SCOUT]:

- Bible writes `VOLUME_BIBLE.md`+`digests.json`; snapshot reads bible+STYLE
  into the static system prefix (`scope.rs:106-131`; `translator.rs:606-615`);
  `invalidate_stale_memory` reacts to bible fingerprint changes
  (`flow/volume.rs:61-94`).
- Prepass/scanner/enrichment/G11 all write through the same upsert writers
  (`upsert_aligned`, `upsert_from_orchestrator`) into CHARACTERS/GLOSSARY;
  protected terms are refused (→ sidecar) and below-confidence (`<0.5`) rows
  never apply (`presync_structured.rs:160-167,433-536`).
- Chapter commit folds usage into `VOLUME.md` however the chapter ended
  (`flow/volume.rs:344-356`); the run accumulator lives in meters [SCOUT].
  (Pack typo "=V />OLUME.md" corrected per PK-2.)

**Temporär (never persisted as truth):** the immutable
`ChapterContextSnapshot` (`Arc`, built once/chapter — VERIFIED
`snapshot.rs:1-29`); pool reorder buffers (`BTreeMap` done-map in
`commit.rs:220-241`); per-chunk `Chunk{index,text,est_tokens,start}`
(`chunk.rs:65-72`); in-flight `ScannerOutcome` counters.

**Central structs:**

| Struct | Location | Role |
|---|---|---|
| `VolumeData` | `src/model/types.rs:218` [VERIFIED] (fields 231-256: `prepass_done`, `prepass_attempts`, `window_scan_done`, `volume_scan_fingerprint`, `style_examples` cap 6; helpers `src/workspace/domain/volume.rs:42-109` [VERIFIED]) | VOLUME.md honya:data payload |
| `ChunkResumeKey<'a>` | `src/workspace/io/translation/markers.rs:91-102` [VERIFIED] | resume binding (§8) |
| `ChapterContextSnapshot` | `src/agents/pipeline/snapshot.rs` (header 1-29 [VERIFIED]) | frozen per-chapter prompt context |
| UsageStats / accumulator (`Acc`, `stats_from_usage`) | `pipeline.rs:544-551` [SCOUT]; per-chapter fold `flow/volume.rs:344-356` [SCOUT] | provider usage source-of-truth (§12) |
| DebugRecord variants | `debug/bus.rs:99-168` [SCOUT] | `llm_started/finished`, `tool_*`, `log`, TM counts (§12) |

## 7. Parallelisierung und Synchronisierung

- **Serial driver** (`parallel_chapters == 1`; default 2, clamp 1..4 —
  `src/model/config.rs:247-249` [VERIFIED]): strict queue order, chapter N
  warms N+1's pre-sync while N drains (`flow/volume.rs:230-255` [VERIFIED]);
  the pending handle folds/aborts at loop points.
- **Concurrent driver** (>1): bounded window + reorder buffer, exactly one
  `ahead_presync`; refill counts in-flight + buffered; harvest via `BTreeMap`,
  commit contiguous only (`flow/volume.rs:549-733` [SCOUT]).
- **Pool dispatcher:** bound `workers + 2` `JoinSet` (`commit.rs:280-288`
  [SCOUT]); admission via the volume-wide AIMD semaphore
  (`SharedChapterPool`, created once per volume `flow/volume.rs:248-255`
  [VERIFIED]); worker stagger 400 ms default, 0 in tests (`pool.rs:271-282`;
  `config.rs:251-253` [VERIFIED]).
- **ProviderScheduler lanes** [SCOUT]: global per-endpoint registry (semaphore,
  `not_until`, waiters); background lane polls every 5 ms while translation
  waiters/active > 0 (translation preempts); bg acquire bounded by
  `cfg.timeout()`; source-aware 429 handling (FreeTier/Unknown → Hold,
  UpstreamSharedPool → Failover).
- **Ordered commit:** `BTreeMap` + `pop_contiguous_ready` — contiguous prefix
  only (`flush.rs:85` [VERIFIED]); gate-closed reinserts the whole batch;
  aborted results commit as needs-review shells (first reason kept, batch
  commits full) (`flush.rs:87-95` [VERIFIED]); missing chunks at
  abort-remainder become empty shells, gate stop leaves a resume remainder
  (`flush.rs:121-164` [SCOUT]).
- **Snapshot freeze + visibility:** immutable `Arc` snapshot, no lock held
  across `.await`; mid-chapter file writes are invisible to workers until the
  next chapter — with one documented exception: the finished predecessor's
  tail chains to its immediate pool successor (`commit.rs:266-278`;
  `pool.rs:306-312`) [SCOUT]. Concurrent chapters each own a snapshot taken
  after their own pre-sync [SCOUT].
- **Ahead-pre-sync:** spawn gates (`presync.rs:615-650` [SCOUT]); join bounded
  by `cfg.timeout()` — timeout ⇒ `covered=false`, foreground redoes
  (`presync_structured.rs:56-98` [SCOUT]). Serial join at
  `flow/volume.rs:316-319` [SCOUT].

## 8. Persistenz und Resume

**`ChunkResumeKey` — exact fields** (`markers.rs:91-102` [VERIFIED]; hash
assembly `markers.rs:121-144` [VERIFIED]):

| Field | Type | Bound value |
|---|---|---|
| `chunk_index` | `u32` | realized chunk position |
| `translator_model` | `&str` | `"{provider}:{model}"` (`commit/hash.rs:14-16` [SCOUT]) |
| `style_fingerprint` | `&str` | SHA-256 of the transformed style block (`markers.rs:104-114` [VERIFIED]) |
| `target_language` | `TargetLanguage` | code bytes (`markers.rs:132` [VERIFIED]) |
| `source_code` | `&str` | chapter-start resolved source (or `und`) (`hash.rs:38-52` [SCOUT]) |
| `effort` | `&str` | translator effort or `""` (`hash.rs:56-58` [SCOUT]) |
| `prompt_version` | `&str` | `prompt_version(system, schema)` (`hash.rs:65-79` [SCOUT]) |
| (+ `source_chunk_hash`) | SHA-256 | NUL-separated fields over exact source text (`markers.rs:121-144` [VERIFIED]) |

Built once per chapter via `ResumeBinding` (`hash.rs:92-160` [SCOUT]),
refreshed post-presync for style (`flow/chapter.rs:743-792` [SCOUT]).

**Deliberately NOT bound** [SCOUT rationale via `markers.rs:68-85`;
`hash.rs:81-90`; `chunk.rs:18-19`]: volume bible, glossary/characters,
continuity/POV, `chunk_target_tokens`, `ChunkStart`. The realized slice text +
index encode the actual boundaries; binding the soft target would invalidate
every chunk whenever the learned budget moves (documented OQ5).

**Invalidation** (`markers.rs:146-186` [SCOUT]): committed/needs-review ∩
stored-hash == recomputed-hash survives; any field change, source edit,
boundary shift, hash-absent legacy entry, or NeedsReview status drops the
chunk. Pre-U6 hashes never match (`markers.rs:87-89` [VERIFIED]).

**Marker format & writes** [SCOUT]: `<!-- honya:chunks-total -->` up front;
per chunk `<!-- honya:chunk N -->` + `<!-- honya:source-hash N <hex> -->`;
writes are read-modify-`atomic_write`, single-writer per chapter, never
`O_APPEND` (`translation/io.rs:81-93,166-174`); same-hash replay is a no-op,
stale content is replaced. Resume verification in `prepare_chapter`
(`flow/chapter.rs:314-384`); pool-abort re-derives the clean set from disk.

**Atomic writes** (`fs.rs:23-124` [SCOUT]): temp `{file}.{pid}.{seq}.tmp` →
write → flush → `sync_all` → rename → parent-dir sync. All domain writes go
through `data_block::atomic_write[_json]`; TM snapshot is 0600.

**TM** (`persist.rs:11-249` [SCOUT]): v3 snapshot + append journal (0600,
sync per append, flush every 8 or at run end); off via
`SHOYA_NO_TRANSLATION_MEMORY` / `--no-translation-memory` /
`SHOYA_TRANSLATION_MEMORY=0`, always off under `cfg!(test)`. TM key is
**stricter** than the resume key: normalized source + languages + model + full
context version (style/bible/ref/continuity/window/POV) + prompt version
(`translator.rs:227-317` [SCOUT]); v1/v2 entries are exact-only, never fuzzy.

**Stale protection elsewhere:** bible `memory_version =
hash(digests bytes, bible bytes)` → `invalidate_stale_memory`; volume-scan
fingerprint `["shoya-volume-scan-v1", VERSION=1, (num, chapter_hash)…]` set
only after a clean complete scan; window done-cache hashes salted with
`PROMPT_VERSION`+system prompt+model (§5) [SCOUT].

## 9. Fehlerbehandlung und Recovery

**Retry classes** [SCOUT]: `max_attempts` default 2 (`config.rs:227-229`, VERIFIED) and transport `retry_attempts` 2 with cooldown 5 s (`config.rs:258-264`, VERIFIED). `classify_translator_fail` (`attempt.rs:380-397`): pure 429 → `RateLimited` (no write); infra (408/429/5xx/timeout/DNS) → `InfraHold` (serial backoff 5→60 s honoring Retry-After, `review.rs:245-278`; pool → abort + pressure). `salvage_decision` (`attempt.rs:484-536`); both paths share the `AttemptState` machine (`attempt.rs:408-470`). LLM retry policy: floor 10 attempts, ≤12 infra holds ≈ 8 min worst case, exp backoff 1 s→cap, ≤250 ms nanos jitter (`llm/client/retry.rs:28-134` [SCOUT]).

**Salvage:** truncated-but-usable drafts go through `salvage_decision`; truncated salvage errors are **never cached** in TM (`translator.rs:194-212` [SCOUT]); only successful complete drafts are stored.

**Watchdog — three levels** [VERIFIED anchors]:

1. **Stream level:** `IdleGate` (`src/llm/client/sse.rs:82-132` [VERIFIED]) —
   budget before content = `min(first_token, stream_idle)`, after Start/
   content = `stream_idle` (lines 101-107); only Content resets the clock
   (Start once, pre-content, lines 119-125); keep-alive/empty/`[DONE]`/
   role/usage/ping reset nothing. Trip → retryable `StreamStall`
   (`client.rs:98-111` [SCOUT]). Config: `stream_idle` fixed 90 s
   (`client.rs:384` [SCOUT]); `first_token` default 35 s (`config.rs:280-282`
   [VERIFIED]); request timeout 180 s (`config.rs:276-278` [VERIFIED] →
   `client.rs:383` [SCOUT]).
2. **Transport/deadline level:** `ClientConfig.timeout` (180 s) is **not** a
   stream-total cap; non-stream calls get a hard `DeadlineClient::within`
   deadline, streams exempt (`client_set.rs:52-88` [SCOUT]).
3. **Pipeline level:** `Watchdog` enabled iff `loop_stall_secs > 0`
   (`watchdog.rs:254-256` [VERIFIED]), default 240 s (`config.rs:266-268`
   [SCOUT]); poll `stall/4` clamped 100–500 ms (`watchdog.rs:441-444`
   [VERIFIED]); paused/stopped counts as progress (447-450); trip at
   `idle >= deadline` (465-467 [VERIFIED]). External-wait RAII arms:
   active-call holders get deadline = 2× stall (`STALL_EXTERNAL_WAIT_GRACE=2`,
   `watchdog.rs:40,458-459` [SCOUT/VERIFIED region]); chapter-arm external
   waits never trip (460-461 [VERIFIED]). Repetition arm: degenerate mono
   >96 chars or tail ≥8 repeating beyond source budget+3
   (`watchdog.rs:30-40,179-185` [SCOUT]). Trip → retranslate unfinished
   chunks ≤ `max_chapter_retranslates` = 2 (`config.rs:272-274` [VERIFIED]).

**Ping budgets:** metadata-turn/coherence bounds are ping-tick budgets —
12 holds / 1500×120 ms ≈ 180 s (`attempt.rs:28-81` [SCOUT]); exhausting the
budget abandons the turn, the chunk stays (`commit.rs:148-218` [SCOUT]).
Coherence ping budget ticks every 500 ms up to `cfg.timeout()`
(`review.rs:444-470` [SCOUT]). There is no `StructuredGuard` symbol —
bounds = ping-tick/hold budgets (Q12, verified absence [SCOUT]).

**Abort / halt semantics incl. the Aborted-vs-Err asymmetry** [VERIFIED
`flow/volume.rs:392-447`]: `Aborted{reason}` → failed + `ChapterFailed` +
durable backlog append + `Error` event + `ctl.stop()` + `Halt::Stopped` —
**the whole run halts** (a project run does not advance volumes). `Err(e)` →
identical reporting, but **the run continues** with the next chapter. The
concurrent driver mirrors this (`commit_chapter_result`,
`flow/volume.rs:796-841` [SCOUT]); a panicked chapter task surfaces as
`Err("chapter task panicked")` [SCOUT]. Abort is cooperative
(`worker.rs:156-168` [SCOUT]); the resting state is re-derived from disk.

**NeedsReview sidecars** [SCOUT]: translated file gets a banner + optional
`honya:qa-kind`; machine-readable reasons in `review-reasons-{ch:02}.json`
(`translation/io.rs:95-126,281-308`). Pool guard-fail after repair lands here
(`commit.rs:91-113`); NeedsReview chapters count as done+`need_review` with
**no** `ChapterCompleted` event (`flow/volume.rs:367-381` [SCOUT]). EPUB
export refuses NeedsReview prose via the warning-string gate (§4.12).

**Global model-call ceiling:** exceeding `max_model_calls` refuses the call →
`Stalled` (`attempt.rs:689-710` [SCOUT]).

## 10. Sprach- und Domänenunabhängigkeit

Four-category model (pack §4) [SCOUT-RECONSTRUCTED unless anchored]:

- **Cat 1 — neutral core:** `LanguageCode` (BCP47-ish, 32 B, unknown = generic; legacy long forms migrate, `language.rs:69-169`); `profile_for` returns a generic profile for non-dedicated codes (`has_dedicated=false`, neutral terminators/closers/quotes, length ratio (0.5, ∞), `language.rs:1010-1073`); Auto resolves from text else `und` + bus warning, **never** silently JP (`settings.rs:383-410`; the JP-returning `effective()` is legacy-compat, must-not-use-live, `settings.rs:351-364`).
- **Cat 2 — dynamic (data-driven):** `LanguageProfile` fields (`language.rs:224-300`): labels, user texts, pack/orchestrator/curator/reviewer/prepass/coherence rules, script, terminators, abbreviations, POV/speech verbs, transitions, token weight, length corridor, register terms. Dedicated: `th, en, de, fr, ja, zh, ko` (`language.rs:1010-1021`). Adding a language = 1 registry entry (`language.rs:11-16`); prompt composition goes through `profile_for` + warn-once lexicon (`lexicon/prompts/language.rs:7,149-151,223,274-294`).
- **Cat 3 — optional domain switch:** `literary_profile` (bool in PROJECT.md, default true for legacy, `scaffold.rs:20-45,161-177`; read at `pipeline.rs:325-332`) is the **only** domain switch — there is no domain enum, generic = false. It gates: bible (`flow/volume.rs:42-46`), prepass (`:120`), coherence/POV (`flow/chapter.rs:681-706`), scanner prompt variants (`scanner.rs:469,679`).
- **Cat 4 — unintended hard-coding:** scanner subtag set is closed (`ja|zh|ko|th|de|en|fr` — `window_scan.rs:55-61` [VERIFIED]); `entity_scan.rs:42-51` dispatches per subtag with a generic fallback; direct branches exist for DE morphology audit (`guard/audit/rules.rs:451-462`), Thai sanitization (`attempt.rs:241,260`; `style_refine.rs:17` [VERIFIED region]), German pool register (`pool.rs:412`; `characters/render.rs:95`), de/th seed data (`scaffold.rs:325,396,455,458`), Thai-hardcoded export (`export/book.rs:49,57`), DE quote/dash in export (`export/html.rs:23-31`; `epub/xhtml.rs:36,70`), UI catalogs only `en/de/th.json` (`agents/language.rs:11-61`), and `TargetLanguage::cycled` DE↔EN only (`settings.rs:279-288` — Thai unselectable via cycle). JP naming leaks into watchdog (`source_jp`) and curator fields (`jp_name`/`jp_term`) — [INFERENCE] confusion risk, not functional breakage.

Token-estimate weights are per-script heuristics (CJK 1.05, Hangul 0.65, Thai 0.60, else 0.30; `model/language.rs:241-248`) [SCOUT-RECONSTRUCTED] — estimates only; provider usage is the source of truth (§12).

## 11. Tests und Testabdeckung

Inventory (pack §5; counts grep-capped at 50/file unless exact) [SCOUT-RECONSTRUCTED]:

| Area | Coverage sketch |
|---|---|
| `pipeline/tests.rs` | unit + mock-pipeline ≥200 tests: watchdog (`:4982-5114`), ordered commit out-of-order (`:11780-11798`), resume hashes (`:3789-3814`), `PipelineFinished` emission (`:5626-5874`), dispatcher stall disabled (`:10978`) |
| Inline unit tests | AIMD converge (`aimd.rs:425-440`); telemetry (`telemetry.rs:481-550`); risk (`risk.rs:222-233`); scanner err→idle (`scanner.rs:1270-1277`); union window-first (`union_scan.rs:657`) |
| Context (`chunk/tests.rs` + inline) | chunk/tokenize/entity_scan/budget/coherence/continuity/excerpt/prepass/synopsis — small per file |
| Guard / lexicon | `guard/audit/tests.rs` + rules/span/normalize/eval/reviewer moderate; lexicon entity_candidates/lore_curator/memory_model/prompts small; `refine/tests.rs` [UNVERIFIED count] |
| Model / LLM client | `model/tests.rs` 34 exact (pins request timeout 180 at `:646-649`); `llm/client/tests.rs` 25 exact (IdleGate replay `:303-403`); metering 5 (`metering.rs:192-262`); cost ~4 (`mod.rs:433-453`); google-several (`:1002-1067`) |
| Wire tests | `tests_wire/{replay,policy}` loopback `127.0.0.1:0` (`replay.rs:12-64`) moderate |
| E2E / public API | `src/tests_e2e/{pipeline,corpus,qa,recovery,shelf,export_epub,bindings,settings_ui}` mock clients + temp workspaces [UNVERIFIED count]; `tests/m9_paths.rs` 8 exact (M1–M8 pins); `m9_fuzz_markers` 2; headless inline 7 (`:635-780`) |
| Live | `tests_e2e/live.rs` 1 `#[ignore]` test, real key, 1 chapter (`:5-31`) — **not executed** in this audit |
| Benches | `benches/pipeline_bench.rs` (2480 lines, harness=false; real-CLI ≤4 chapters via bus poll; `--self-test` fixtures `:1947-2450`; `cargo test` runs fixtures only, never spawns `:2474-2476`) |

**Gaps** [SCOUT]: no dedicated test files for `debug/{bus,writer,monitor}`, `ops/doctor`, `theme/quantize` (inline tests may exist [UNVERIFIED]); export gather tests are Thai-only (+1 EN metadata test `book.rs:231-247`), DE/FR/generic rest on inline epub DE fixtures (`epub/mod.rs:61,154`); ProviderScheduler starvation and `DeadlineClient` stream-exemption depth [UNVERIFIED].

**Impl-detail-only tests** [SCOUT]: config default pins (`model/tests.rs:646-647`); repetition thresholds (`pipeline/tests.rs:4982-4990,5056-5066`); metering fingerprint splitting (`metering.rs:215-223`); bench fixture aggregation (`pipeline_bench.rs:1969-2447` — parser vs synthetic, not a real run); epub `media_type` table (`epub/mod.rs:33-40`).

**Slow/flaky candidates** [SCOUT]: real sleeps 350–600 ms (`pipeline/tests.rs:2603-2609`), 1 s (`:10532`), 60 s mocks with timeout cancel (`:11103,11145`); stall-1s windows (`:6340`); loopback 5 s reads (`tests_wire/replay.rs:46-49`) + 2–10 s stream-idle waits (`client/tests.rs:342,403,790`); temp-dir same-tag parallel collision [INFERENCE] (`book.rs:188`; `m9_paths.rs:22`); retry jitter ≤250 ms (`retry.rs:85-91`).

**Ausgeführte Tests:** `cargo test --all-targets --locked` am 2026-12-19, HEAD `5d57016` — **Exit 0**: 1876 passed, 0 failed, 5 ignored über 4 Test-Binaries (Hauptsuite 1865 passed / 5 ignored in 16.23 s; +1, +2, +8 in den übrigen Binaries), Wall time 95.11 s [VERIFIED — Lauf im Audit-Worktree]. Die Bench-Targets liefen mit (pipeline_bench Eigenselbsttests 11/11 PASS; `lpt_dispatch_sim` meldet `GATE FAIL-no-prod-change` und `m9_baselines` REGRESSED-Zeilen bei gleichzeitigem Hinweis „debug build: timings not compared" — beides sind Bench-Gates, keine Test-Failures). Live-Tests (`--ignored`, `live.rs`) wurden **nicht** ausgeführt. Damit ist Q13 geklärt: die exakte Gesamtzahl (ohne Bench-Eigenselbsttests) beträgt **1876 passed / 0 failed / 5 ignored** [VERIFIED].

## 12. Telemetrie und Performance

**Debug bus** (`debug/bus.rs` [SCOUT]): `<config>/debug-bus.jsonl` (append, rotate >5 MiB) + `debug-snapshot.json` (atomic, 2/s), both 0600; **no prompt/response bodies**, previews capped at 200 chars. `SHOYA_DEBUG=0` disables (`HONYA_DEBUG` deprecated). Record kinds: `llm_started{id,ts,provider,model,agent,chapter?,chunk?,attempt?,stream}`, `llm_finished{…,ok,duration_ms,ttft_ms?,*tokens,tokens_per_sec,cost_usd,error?}`, `tool_started/finished`, `log`, TM-suggestion counts only. Snapshot: `ActiveCallView` (elapsed/ttft/stream chars/est. tokens = chars/4) + `CacheStatsView`. Producer: bounded channel 1024, `try_send` drop-not-block with dropped counter; writer thread created once; session log + totals footer at `end_session`.

**Telemetry file:** one append-only `telemetry.jsonl` per volume (serial driver wires the handle, `flow/volume.rs:237-241` [VERIFIED]; skipped under `cfg!(test)`).

**Metering:** provider `Usage` is the source of truth (`llm/mod.rs:292-322` [SCOUT]); `cost_usd = cost + upstream` (BYOK), cached tokens = max of the two spellings, missing cost → 0. Cache-prefix metering (`llm/metering.rs:45-131` [SCOUT]) hashes leading system messages (length-prefixed SHA-256) and reports a hit rate — **measurement only**, never gates a call. Chunking/output token numbers are estimates (§10) except the T1 output cap: `max_tokens = adaptive_max_tokens(model, est(raw)×attempt.max(2), learned=None, prompt_est)` with heuristic clamp `clamp(source×4, 4096, 16384)`, explicit values only raise (`translator.rs:637-643`; `client.rs:470-473` [SCOUT]); learned tightening is **not** active (`learned=None`).

**Performance figures:** none are carried over from earlier reports in this document. The end-bench report named in the audit brief (`benches/results/20261219-035202.json`) is **not present in this worktree** (no `benches/results/` directory) [VERIFIED via glob] — any numbers from it would be [UNVERIFIED] here and are therefore omitted. Default config values that bound performance behaviour [VERIFIED]: chunk 2500/3400 (`config.rs:231-237`), attempts/retry/cooldown 2/2/5 s (`:227-229,:258-264`), stall/request/first-token 240/180/35 s (`:266-282` region), workers/chapters/stagger 3/2/400 ms (`:243-253`), retranslates 2 (`:272-274`). Live-config values in the pack (chunk 1000/1200, attempts 3/3/20 s, all lanes `beam-contributor`, prepass+coherence on) are [SCOUT-RECONSTRUCTED] and are treated as an open question in §14 (Q1), not as defaults.

## 13. Identifizierte Stabilitätsrisiken

Consolidated findings only — no rebuild plans. Severity is [INFERENCE] where marked.

| # | Risk | Evidence | Severity [INFERENCE] |
|---|---|---|---|
| R-1 | **Seed bypass (Q2):** `ensure_new_project_seed` neither increments `prepass_attempts` nor honors the kill switch/caps — a failing seed re-pays per chapter until `prepass_done` flips | `presync_structured.rs:307-336` [VERIFIED] | Medium — bounded by `covered`/roster state, but unbounded re-pay on persistent failure |
| R-2 | **Uncapped window-only presync (Q3):** chapter window path passes `max_windows=None` with no total cap, while union chapter path caps at 20 counted calls; the P2 comment claims the 20-cap bounds "one chapter presync" incl. windows | `window_scan.rs:733` vs `union_scan.rs:468` [VERIFIED]; `scanner.rs:62-68` [VERIFIED] | Medium — spend surface scales with chapter length on scannerless sources |
| R-3 | **Append-only window done-cache (Q6):** `window_scan_done` only ever merges; entries for edited/deleted chapters are never pruned → unbounded growth + stale-hash accumulation | `domain/volume.rs:60-77` [VERIFIED]; `types.rs:240-245` [VERIFIED] | Low — growth is slow; correctness unaffected (hash-gated) |
| R-4 | **Scannerless branch by first chapter only (Q5):** volume scan picks window-vs-algorithmic by chapter-1 text; mixed-script volumes misroute later chapters | `scanner.rs:649-669` [SCOUT] | Low–Medium [INFERENCE] — misroute degrades seeding, per-chunk turns catch up |
| R-5 | **G7 label misleading (Q4):** log says `outcome=disabled` describing the removed G8 dispatch; readers may infer a live gate | `presync.rs:801-812` [VERIFIED] | Low — observability/confusion only |
| R-6 | **Aborted-vs-Err asymmetry:** Aborted halts the entire run (incl. project volumes), Err continues — correct by design, easy to misoperate/misread in incidents | `flow/volume.rs:392-447` [VERIFIED] | Medium [INFERENCE] — operational surprise risk, not a defect per se |
| R-7 | **NeedsReview string coupling in export:** EPUB refusal keys on any warning **containing** `"NeedsReview"`; unrelated warning text containing the substring would also refuse, and rewording the gather warning silently lifts the gate | `export/epub/render.rs:105-122` [VERIFIED via grep]; `export/book.rs:118-119` [SCOUT] | Medium — safety gate coupled to prose |
| R-8 | **Stale `docs/pipeline.md`** (§2.3 items 1–2): describes removed G8 single-shot + 120 s default | `docs/pipeline.md:283-291,314-316` [VERIFIED] | Low — documentation only; code wins |
| R-9 | **`repair_model` doc mismatch:** comment promises reviewer→translator fallback; code only falls back to reviewer | `models.rs:310-314` [VERIFIED] | Low — reviewer always present in practice; doc-only |
| R-10 | **JP naming leaks** (`source_jp`, `jp_name`, `jp_term`, `<<SOURCE_JP>>` marker) in a multi-language pipeline | §10 [SCOUT] | Low [INFERENCE] — confusion/maintenance risk |
| R-11 | **Missing debug/ops/theme tests:** no dedicated test files; inline existence unverified | pack §5 [SCOUT] | Low–Medium [INFERENCE] |
| R-12 | **`system_one` untraced:** live config key with `enabled:false` whose handling could not be traced in the pack | pack §G [UNVERIFIED] | Unknown — may be dead config or a hidden gate (Q9) |
| R-13 | **Resume key excludes bible/glossary/continuity:** a bible or glossary change does not invalidate committed chunks (deliberate OQ5) — stale chunks can survive lexicon corrections | `markers.rs:68-85` rationale [SCOUT] | Medium [INFERENCE] — deliberate trade-off, must be known to operators |
| R-14 | **TM stricter than resume:** chunks skipped by resume never consult TM, and TM keys include full context version — cache usefulness drops exactly when context changed | `translator.rs:227-317` [SCOUT] | Low [INFERENCE] — cost, not correctness |

## 14. Offene Fragen und nicht verifizierbare Annahmen

From the evidence pack (Q1–Q13), with writer status:

- **Q1 — live lanes all `beam-contributor` vs. owner memory "subq-primary":** documented Ist-vs-Präferenz-Widerspruch, **kept as-is without recommendation** (out of audit scope). The live-config reading itself is [SCOUT-RECONSTRUCTED].
- **Q2 — seed bypasses P2 ceiling + kill switch:** [VERIFIED] still open as a finding (R-1); `ensure_new_project_seed` (`presync_structured.rs:307-336`) sets `prepass_done` on success but never touches the attempt counter and never checks `structured_presync_enabled()`.
- **Q3 — window-only chapter uncapped vs. union-chapter 20 cap:** [VERIFIED] open (R-2); additionally the `scanner.rs:62-68` comment overclaims the cap's scope (PK-4).
- **Q4 — G7 misleading log label:** [VERIFIED] open (R-5).
- **Q5 — volume scannerless branch by ch.1 text only:** [SCOUT]; mixed-script risk [INFERENCE] (R-4).
- **Q6 — `window_scan_done` append-only growth:** [VERIFIED] open (R-3).
- **Q7 — bible reduce refine-model name via orchestrator client handle — per-request routing honored?** [UNVERIFIED] (not re-traced by the writer).
- **Q8 — style_refine model lane:** **geklärt** by the writer — orchestrator lane (`style_refine.rs:65,99` [VERIFIED]); pack §D corrected (PK-1).
- **Q9 — `system_one` config key handling:** [UNVERIFIED] (R-12).
- **Q10 — deadline conversion is distributed** (IdleGate + watchdog select + dispatcher defer); no single site; exact `stream_idle` wiring to `ClientConfig` [UNVERIFIED] at scout level. The three layers themselves are documented in §9 [SCOUT/VERIFIED anchors].
- **Q11 — `reruns/` archiving path scope:** [INFERENCE] in the pack (pipeline resume does not archive; scan/refine path does).
- **Q12 — no `StructuredGuard` symbol:** verified absence [SCOUT]; bounds are the ping-tick/hold budgets (`attempt.rs:28-81`).
- **Q13 — exact test totals:** **geklärt durch Ausführung** — see §11 "Ausgeführte Tests": 1876 passed / 0 failed / 5 ignored [VERIFIED].

Own additions from the writer's re-reads:

- **Q14 — `repair_model` unreachable translator fallback:** is the reviewer→translator step dead by design (reviewer is non-optional in `ModelSet::default`, `models.rs:296-306` [VERIFIED]) or a latent bug for hand-built `ModelSet`s? [UNVERIFIED] — doc/code mismatch recorded as R-9.
- **Q15 — end-bench report absent:** `benches/results/20261219-035202.json` does not exist in this worktree [VERIFIED via glob]; whether it lives in another worktree/ignored path is [UNVERIFIED]. No performance number in this document depends on it (§12).
