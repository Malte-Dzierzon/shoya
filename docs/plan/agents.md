# Plan agents/ + Pipeline-Zielbild (Item 62, Phase 1 — nur Plan, kein Code)

Stand: Branch `Malte-Dzierzon/plan-agents`, Basis `main@9db7d70`
(merge R1+R2+R10+R5+R8+R9+R3). Datum 2026-12-17. Keine Codeänderung in
dieser Phase; diese Datei ist die einzige neue Datei der Phase.

## 0. Methode, Zählung, Belegdisziplin

- **Pflichtlektüre:** `AGENT.md` §1–§3 (Hard Rules §2, Navigationskarte §3),
  `/home/xealom/orca/workspaces/shoya/pipeline-simplify/PIPELINE_SIMPLIFICATION_REPORT.md`
  (§0 Methode/Soll-Modell, §2 Löschkandidaten K1–K12, §3 R1–R11, §6 „Nicht
  anfassen", §7 Owner-Fragen) als Pipeline-Basis.
- **pure LOC** wie im Item-61-Report §0: Prod-Code (vor dem abschließenden
  `#[cfg(test)] mod tests`), ohne Blank- und reine Kommentarzeilen;
  separate `tests.rs`/`test_support.rs` zählen 0. Alle Zahlen unten sind
  frisch auf `9db7d70` gezählt (Skriptauszug im Anhang). Inline-`#[cfg(test)]`-Seams
  in Prod-Dateien sind eingerechnet (Obergrenzen).
- **Aufrufer** = Dateien in `src/` mit Symbolreferenz außerhalb der
  definierenden Datei, Testpfade ausgenommen (Prod-Fassung je Datei,
  `#[cfg(test)]`-Blöcke abgeschnitten). Wo das Verfahren falsch-negative
  Risiken hat (frühe `#[cfg(test)]`-Module in Fremddateien, z. B. `app/mod.rs`),
  wurde der Kandidat zusätzlich per Text-Grep in der Fremddatei geprüft —
  das hat zwei Scheinbefunde korrigiert (`translate_title`,
  `reroll_temperature` sind in `app/mod.rs:3019-3049` sehr wohl genutzt,
  s. §2.2). Jede Tot-Aussage nennt Kommando/Ergebnis oder `file:line`.
- **Cross-Area:** Funde an den Grenzflächen wurden an die Peer-Worker
  geschickt (app/ui `ctx_bf6a288d1573`, llm/model `ctx_ce59c0462263`,
  workspace `ctx_04b1f6691241`) und sind in §2.5/§4 mitvermerkt.

### Gesamtzahlen (frisch gezählt, `src/agents/` gesamt 19.410 pure LOC)

| Bereich | pure LOC | Dateien (.rs) | Test-`#[test]` in agents/ | Bemerkung |
|---|---:|---:|---:|---|
| `pipeline/` (+ `commit/`) | 7.475 | 20 | 174 (davon `pipeline/tests.rs` 141) | ohne Facade `pipeline.rs` (497, Root) |
| `refine/` | 3.798 | 11 | 56 (`refine/tests.rs`) | eigener Agent, keine Core-Pipeline |
| `lexicon/` | 2.465 | 15 | 66 | Prompts/Tools/Curator |
| `context/` | 2.171 | 10 | 51 | war 2.623 vor R1/R2 |
| `guard/` | 1.928 | 9 | 124 (davon `audit/tests.rs` 69) | unverändert zum Report |
| `runtime/` | 946 | 3 | 30 | davon `subagent.rs` 324 = Refine-Rahmen |
| Root-Facaden/`pipeline.rs`/`language.rs` | 627 | 9 | 3 | s. §1.1 |
| **`src/agents/` gesamt** | **19.410** | **77** | **501** | + `tests_e2e.rs` 41 Tests außerhalb |

Pipeline-relevanter agents-interner Kern (Report-Scope ohne `llm/`):
`pipeline.rs`+`pipeline/` 7.972 + `context/` 2.171 + `runtime/{translator,aimd}`
622 + `guard/` 1.928 = **12.693 pure** (Report: 13.325). Differenz −632 =
R1 (−~350 Hierarchy) + R2 (−~280 Kalibrierung),442 netto gegen R3-Zuwachs in
`repair.rs` (411→514). Allein `pipeline/tests.rs` = 9.268 Zeilen / 141 Tests.

---

## 1. Ist-Zustand je Modul/Unterordner

### 1.1 Root: Facaden, `pipeline.rs`, `language.rs`, `test_support.rs` (627 pure)

| Datei | pure | Zweck / öffentliche Schnittstelle | Prod-Nutzer (außerhalb der Datei) |
|---|---:|---|---|
| `mod.rs` | 18 | Modulbaum + **Compat-Fassade**: `pub use context::{budget,chunk,…}`, `guard::{audit,…}`, `lexicon::{entity_align,prompts,tools,…}`, `runtime::{aimd,subagent,translator}`, `pipeline::{VolumePlan,run_pipeline,run_project_pipeline}`. Kopfkommentar behauptet „Orchestrator runs once per committed chunk" — im Default falsch (§2.3). | Jeder `crate::agents::<x>`-Pfad (s. §2.7) |
| `pipeline.rs` | 497 | **Kein dünnes Facade** (AGENT §2.2 behauptet das): `RunControl`, `ChapterQueue`/`QueueSnapshot`, `VolumePlan`, `PipelineCtx` (clients/ws/models/cfg/tx/ctl/queue), `run_pipeline`/`run_project_pipeline`, `system_one()`/`translation_memory()`-Konstruktoren, `emit_*`. Private Submodule `mod attempt; commit; curator; flow; lookahead; pool; prescreen; presync; presync_structured; repair; review; risk; style_refine; telemetry; watchdog; worker;` + **`pub mod snapshot`**. Viele `use self::…` sind `#[cfg(test)]`-Re-Exports für `pipeline/tests.rs`. | `app/screens/{translation,translate_batch}.rs`, `headless.rs` (`PipelineCtx/RunControl/ChapterQueue/run_project_pipeline/VolumePlan`); `workspace/io/session.rs` (`run_pipeline`) |
| `context.rs` / `guard.rs` / `lexicon.rs` / `runtime.rs` | 8/5/8/3 | Reine Modul-Facaden (`pub mod …`). | — |
| `refine.rs` | 36 | Facade: private Submodule, re-exportiert `session::{ApprovalMode,RefineCtx,RefineInteract,UserTurn,refine_tools_vec,run_refine_agent}` + `prompts::model_max_context`. Importiert `crate::app::refine::{MentionTarget,parse_scope}` (s. §2.5). | `app/mod.rs:1387` (`run_refine_agent`), `app/{mod,input}` (Control/Interact/ApprovalMode) |
| `language.rs` (+ `language/ui/{en,de,th}.json`) | 52 | UI-String-Katalog `review_needed_tag/detail(TargetLanguage)`, EN-Basis + DE-Override, TH leer. | **Einziger Prod-Nutzer:** `workspace/io/translation/io.rs:257-258` (Schreibseite). Kein App-Nutzer. |
| `test_support.rs` | 0 (118 Z.) | `#[cfg(test)] pub mod`: `FakeBackend` (DecisionsBackend-Testdouble) für SystemOne-Tests. | nur Tests |

### 1.2 `pipeline/` (7.475 pure) — der Kern

Alle Submodule sind privat (`mod` in `pipeline.rs`); Sichtbarkeit ist
`pub(super)`/`pub(crate)` gegen `pipeline`. Externe Nutzer gibt es nur über
`pipeline.rs` (s. 1.1) und `pub mod snapshot`.

| Modul | pure | Zweck (Kopf) | Wesentliche Schnittstelle → Prod-Aufrufer |
|---|---:|---|---|
| `flow.rs` | **1.049** | Volume-/Chapter-Driver: `run_volume_chapters` (:186), paralleler Driver `run_volume_chapters_parallel` (:527), `process_chapter_watched` (:805), `process_chapter` (:888, ~370 Zeilen in einer Fn), `gate` (:1264); Bible/Prepass-Gating, Budget-Hoisting (R9.1), Curator-Spawn + Style-Refine am Kapitelende. | aus `pipeline.rs` ×2 (`run_volume_chapters`, `ensure_bible_before_volume`); einziger Aufrufer von `process_chapter_parallel`, `spawn_curator/maybe_refine_style/maybe_run_prepass` |
| `worker.rs` | **717** | Serialer Attempt-Loop: `process_chunk_with_lookahead` (:42) → `_inner` (:95–760: Translate→Audit→Prescreen→Reviewer→Retry→Commit, POV-Carry, Continuity-Echo-Strip). `process_chunk` (:764) ist `#[cfg(test)]`-Wrapper. | nur `flow.rs` (Serial-Loop + Pool-Partial-Restlauf, `flow.rs:1171`) |
| `pool.rs` | 635 | Paralleler Worker: `translate_chunk_parallel_worker(_inner)` (:190/:246, ~500 Z. in einer Fn), AIMD-Anbindung, `pressure_of` (:128), Guard→**1 Repair** (`repair_model()`-Aufruf :532 = einziger Repair-Slot-Aufruf in `src/`), `should_skip_orchestrator_turn` (:748). | `commit.rs` (Dispatcher) ×1 |
| `commit.rs` + `commit/{flush,hash}.rs` | 681+126+23 | Ordered Commit: `process_chapter_parallel` (:327), `commit_parallel_chunk` (:41), `pop_contiguous_ready`/`dispatch_bound=workers+2`, `approved_predecessor_tail`/`predecessor_continuity` (:206/:224, Pool-Tail in-memory), **zweiter Einstieg** `commit_approved_chunk` (:683, serial), NeedsReview-Commit; `flush.rs` = Streaming-Flush/Abort-Drain, `hash.rs` = Resume-Hash-Schlüssel. | `flow.rs` (parallel), `worker.rs` (serial), `flush.rs` |
| `attempt.rs` | 609 | Gemeinsamer Blattkern beider Engines: `translator_input`, `run_translator_attempt`, `classify_translator_fail`, `build_scoped_reference_ctx` (:34, SystemOne-`reference_scope`-Einhängung), `fresh_translator_input` (:559, **liest Continuity-Datei pro Aufruf**). | `worker.rs`, `pool.rs`, `review.rs`, `lookahead.rs`, `commit.rs` |
| `review.rs` | 626 | Nur serial: `assess_draft` (:42, delegiert an `repair::assess` SERIAL, :78), Reviewer-Loop, NeedsReview-Commit-Anbindung, Coherence-Sweep (`run_coherence_sweep`, `reconcile_coherence_issue` :472), `strip_translation_markers`. | `worker.rs` ×1 |
| `presync.rs` | 559 | Proper-Noun-Prefilter (`chunk_proper_nouns_covered` :370), `run_chapter_presync_inner` (:472: Covered→0 Calls; Structured primär :494; **Tool-Loop-Fallback :501–595**), Metadata-Turns, `sync_lexicon_for_needs_review`. | `flow.rs`, `commit.rs`, `snapshot.rs`, `presync_structured.rs` |
| `presync_structured.rs` | 303 | Single-Shot-JSON-Presync (`run_structured_presync` :155 → `Applied/Idle/UseToolLoop`), Env-Kill-Switch `SHOYA_STRUCTURED_PRESYNC` (:34), `ensure_new_project_seed` (:261, Empty-Roster-Guard → `run_prepass`). Typen `PreSyncDelta/NewChar/NewTerm` nur intern. | `presync.rs` ×1 |
| `lookahead.rs` | 418 | Spekulativer Next-Chunk-Entwurf (`spawn_lookahead`, Owner/Discard-Accounting), Gate `cfg.parallel_lookahead` (:168). | nur serial: `commit.rs:731`-Pfad, `flow.rs` (Discard bei Stop/Pause/Resume) |
| `repair.rs` | 514 | **Guard-Kern (R3)**: `assess()` (:74) mit `AssessOptions::{SERIAL,POOL}` (:34-57), `guard_parallel_translation(_with_speaker)` (:166/:180), Span-/Dialogue-Span-Pläne, `splice_span_repair`, DE-Stems. | `pool.rs`, `review.rs`, `risk.rs`-Umfeld |
| `snapshot.rs` | 104 | `ChapterContextSnapshot::load` (Arc, 1×/Kapitel nach Presync), `glossary/character/style`-Filtermethoden, `volume_number`. **HierarchyView nach R1 gelöscht.** | alle Pipeline-Module; extern niemand (trotz `pub mod`) |
| `telemetry.rs` | 252 | `ChunkSpan`, bounded Channel, JSONL-Schema (v4-Kalibrierungsfelder nach R2 entfernt; nur v3-Kern + `model/prompt/completion/outcome`). | `worker.rs`, `pool.rs`, `flow.rs` |
| `watchdog.rs` | 388 | `Watchdog` (Stall/Repetition), `WatchdogExternalWait`-Tokens, `LoopReason`. | alle Worker |
| `curator.rs` | 144 | `spawn_curator` (:40) / `join_and_apply_curator` (Verdrahtung; Logik in `lexicon/lore_curator.rs`), `volume_end_condense` (:135). | `flow.rs` ×1 |
| `prescreen.rs` | 108 | `prescreen_review` (:18): SystemOne-Gate (`review_gate::try_review`) + Selective-Risiko-Bypass. | `worker.rs` ×1 (nur serial) |
| `risk.rs` | 97 | `assess_review_risk` (:36): rein deterministischer Selective-Score. | `prescreen.rs` ×1 |
| `style_refine.rs` | 122 | `style_block_for` (überall) + `maybe_refine_style` (alle 6 Kapitel, selbstlimitierend ≤45 STYLE-Zeilen). | `flow.rs` ×1 + `style_block_for` ×3 intern |
| `tests.rs` | 0 (9.268 Z., 141 Tests) | Gesamte Pipeline-Testsuite (Worker, Pool, Presync, Lookahead, Coherence, Span-Repair, Curator…). | — |

### 1.3 `context/` (2.171 pure)

| Modul | pure | Zweck | Prod-Aufrufer |
|---|---:|---|---|
| `chunk.rs` + `chunk/signals.rs` (+ `chunk/tests.rs` 439 Z./21) | 663+227 | Paragraph-Packing, Protected Atoms, `Chunk{start}`/`ChunkStart::is_break`, Narrative-Signals (deterministisch). `chunk_chapter` (:90). | Pipeline (`flow.rs` ×1) + **App**: `app/screens/reader.rs:754,779`, `app/flows/progress.rs:125` (über Compat-Pfad `agents::chunk`) |
| `continuity.rs` | 381 | `last_translated_sentences(_from_text)`, `SourceWindow`/`source_window_at`, Translator-User-Msg in **drei Sprach-Renderern** (`_thai` :304, `_english` :387, DE danach; `render_source_window_*`). | `attempt.rs`, `worker.rs:140`, `pool.rs`, `translator.rs` |
| `budget.rs` | 206 | `TokenBudgetManager` nach R2: EMA-Means, `observe_volume_history_incremental` (:172, R9.1), `propose_chunk_target` (:248), `predicted_prompt/completion` (nur Log-Zeile in `flow.rs:935`), `adaptive_max_tokens`. **Kalibrierung/Hierarchy gelöscht (R1/R2).** Importiert `agents::refine::model_max_context` (:34!). | `flow.rs` ×1 (hooked, shared pro Volumen), `translator.rs` (`adaptive_max_tokens(…, None, …, None)` :585 — gelernte Means erreichen den Output-Cap nie) |
| `prepass.rs` | 309 | `run_prepass` (:90): volumenweite Cast/Term-Extraktion; `roster_is_empty` (:293). | `flow.rs` (Flag-Pfad `maybe_run_prepass` + Guard) + `presync_structured.rs` (`ensure_new_project_seed`) |
| `excerpt.rs` | 174 | `stratified_excerpt` (:87): Head/Tail/Namen-Sampling. | Presync, Prepass, **extern** `workspace/domain/volume_bible.rs:292` |
| `synopsis.rs` | 110 | `translate_synopsis` (:23), `translate_title` (:74), `reroll_temperature` (:13). **Kein Pipeline-Aufrufer** — reine App-Aktion. | nur `app/mod.rs:3019-3049` |
| `coherence.rs` | 78 | `coherence_sweep` (:44, ≤24.000 Zeichen). | `pipeline/review.rs` ×1 (Flag `coherence_check`, default aus) |
| `tokenize.rs` | 23 | `estimate_tokens` (:5), `is_cjk` (:18). ScriptClass/Kalibrierung nach R2 gelöscht. | `chunk.rs`, `translator.rs`, `llm/translation_memory.rs` |

### 1.4 `runtime/` (946 pure; pipeline-relevant 622)

| Modul | pure | Zweck | Prod-Aufrufer |
|---|---:|---|---|
| `translator.rs` | 502 | Streaming-Translator: `translate_chunk_streaming(_cached)` (:105/:320), `TranslatorInput/TranslatorStreamError`, Salvage-Parser, **TM-Hülle**: `get()`-Replay (:336), `suggest()`-Referenz (:349), `store_with_source` (:388), Feedback-Bypass (`cacheable = feedback.is_none()` :332). | `attempt.rs` ×1 (beide Engines) |
| `aimd.rs` | 120 | `AimdLimiter`: `on_pressure_sync`/`on_clean_chunk_sync` (+Semaphore-Reconcile) sind die Prod-Einträge; `on_pressure_with_source` (:171) s. §2.2. | `pool.rs`, `commit.rs` |
| `subagent.rs` | 324 | **Refine-Rahmen, keine Pipeline**: `SubagentRole` (Explore/Editor/…-Capability-Gates über Refine-Toolnamen), `SubagentSpec/Registry`, `MAX_LIVE_SUBAGENTS`. | nur `refine/*` + `app/mod.rs:624` (Registry-Typfeld, via `agents::subagent`) |

### 1.5 `guard/` (1.928 pure)

| Modul | pure | Zweck | Prod-Aufrufer |
|---|---:|---|---|
| `audit.rs` (+`audit/{rules,span,normalize}.rs`, `audit/tests.rs` 1.630 Z./69) | 244+655+325+21 | Mechanischer Audit: `audit_translation_mechanical` (:62, in der Facade-Datei selbst), Advisory-Tiers, Re-Exports aus `rules` (Pronomen, Hard-Names, Semantic Candidates/Findings, Preferred-Terms) und `span` (`SpanViolation`, `audit_dialogue_register`, `strip_copied_continuity_for_language`). `normalize_inner` ist der generische Normalizer. | `pipeline/repair.rs` (assess-Kern), `pool.rs`, `worker.rs`; `normalize_inner` extern `ingest/cleanse/sanitize.rs:147` |
| `reviewer.rs` | 68 | `review_chunk` (:14): LLM-Reviewer-Verdict (kein Repair). | `pipeline/review.rs` ×1 (nur serial) |
| `review_gate.rs` | 220 | SystemOne-Gate: `try_review` (:187). | `pipeline/prescreen.rs` ×1 (nur SystemOne-an + serial) |
| `audit_judge.rs` | 92 | SystemOne-Semantic-Judge: `judge` (:74). | `pipeline/review.rs` ×1 (nur SystemOne-an + serial) |
| `eval.rs` | 303 | Offline-QA-Kalibrierung: `collect` (:134), `EvalSummary`; `GOLDEN_FOLLOW_UP` (:32) s. §2.2. Kein Runtime-Pfad. | `app/flows/qa.rs:220` ×1 |

### 1.6 `lexicon/` (2.465 pure)

| Modul | pure | Zweck | Prod-Aufrufer |
|---|---:|---|---|
| `prompts.rs` (Facade) + `prompts/{entity,scope,align,language}.rs` | 7+139+132+337+111 | System-Prompts aller Agenten (Orchestrator/Curator/Translator in `entity`, Reviewer/Prepass/Coherence + `with_style_bible_block` in `scope`, Reviewer-User-Builder + Orchestrator-Metadata in `align`, Language-Packs TH/EN/DE in `language`). Muster: Basis-Fn (`*_system`) + `*_for_source`-Wrapper. | Pipeline (`presync`, `attempt`-Umfeld), `guard/reviewer.rs`, `context/prepass.rs`, `runtime/translator.rs`; `prompts.rs`-Re-Export wird als `agents::prompts` ×9 Dateien genutzt |
| `tools.rs` (Facade) + `tools/{ctx,lookup,schema}.rs` | 6+558+80+183 | Orchestrator-Tools: `dispatch_tool`/`ToolCtx` (ctx :596, mutiert Workspace-Dateien direkt), `WorkspaceTools`-Adapter (lookup), `orchestrator_tools()`-Schema. | `pipeline/presync.rs` (beide Presync-Pfade + Metadata-Turn), `lexicon/worker.rs` |
| `lore_curator.rs` | 311 | Curator-Logik: `spawn_curate_join_handle` (:209), `apply_curator_delta` (:272), Schema/Prompts, `should_condense_profiles` (:334, nur intern :367 genutzt), Profil-Verdichtung. | `pipeline/curator.rs` ×1 |
| `worker.rs` | 106 | `GlossaryWorker` (Single-Writer-Queue, `GLOSSARY_QUEUE_CAP=512`), `shared()` (:140). **Modul lebt, Typname extern tot** (s. §2.2). | einzige Prod-Callsite: `lexicon/tools/ctx.rs` via `worker::shared()` |
| `entity_candidates.rs` | 196 | Title+Name-Kandidaten für Presync-Prefilter (`title_collocations`, `longest_match_filter`, …). | `pipeline/presync.rs` ×1 |
| `entity_align.rs` | 131 | SystemOne-Entity-Alignment `align` (:66). | `lexicon/tools/ctx.rs` + `context/prepass.rs` (nur bei SystemOne-an wirksam) |
| `reference_scope.rs` | 107 | SystemOne-Reference-Scoping `scope` (:55). | `pipeline/attempt.rs:48` ×1 (nur bei Lücke/Overflow + SystemOne-an) |
| `memory_model.rs` | 61 | `MemoryMeta`-Glue: `stamp_*`, `invalidate_stale` (:75), `is_live_character/term`. Schema liegt in `model/memory.rs` (R1 ausdrücklich unberührt). | `workspace/domain/{characters,glossary,characters/store}.rs`, `pipeline/{flow,snapshot}.rs`, `lore_curator.rs` |

### 1.7 `refine/` (3.798 pure) — separater Chat-Agent, keine Pipeline-Stufe

| Modul | pure | Zweck | Nutzer |
|---|---:|---|---|
| `session.rs` | 537 | `RefineCtx/RefineControl/RefineInteract/ApprovalMode/UserTurn`, `run_refine_agent` | `app/mod.rs:1387` (Spawn), App-Input (Steering/Approval) |
| `executor.rs` | 612 | `RefineTools` (`ToolExecutor`-Adapter, Subagent-Spawning, Approval-Gates) | `session.rs`, `subagent.rs` |
| `tools.rs` | 633 | `dispatch_refine_tool(_for_owner)` — projektweite Tools (außer Kapitel-Text) | `executor.rs`; `dispatch_refine_tool` selbst nur `#[cfg(test)]`-Re-Export aus `refine.rs` |
| `tools_chapter.rs` | 250 | `dispatch_chapter_tool`: `replace/edit/multi_edit_chapter`, `replace_across_project` (vorab in `tools.rs:52` delegiert) | `tools.rs` ×1 |
| `turns.rs` | 438 | Compacting Tool-Loop, Plan-/Steering-Hilfen; nutzt `app::refine::parse_scope` (:462) | `session.rs`, `executor.rs` |
| `subagent.rs` | 415 | Delegation/Checkpoints der Refine-Subagenten (`drive_subagent`, `execute_tool_calls_*`) auf Basis von `runtime/subagent.rs`-Rollen | `session.rs`, `executor.rs` |
| `schema.rs` / `tool_args.rs` / `diff.rs` / `prompts.rs` | 312/272/164/165 | Tool-Schema, Argument-Structs, Edit-Diff/Archive-Helfer, Prompts + `model_max_context` (:14, s. §2.5) + Compaction | intern; `model_max_context` extern in `context/budget.rs:34` |
| `tests.rs` | 0 (2.409 Z., 56 Tests) | Refine-Suite | — |

### 1.8 Wer nutzt `agents/` von außen (Zusammenfassung)

`app/` (Pipeline-Einstieg `run_pipeline/run_project_pipeline/PipelineCtx/
RunControl/ChapterQueue` in `screens/{translation,translate_batch}.rs`, Refine-
Session `app/mod.rs:1387`, `chunk_chapter` Reader/Progress, Synopsis/Title
`app/mod.rs:3019-3049`, `guard::eval` QA-Flow, Registry-Typ), `headless.rs`
(Pipeline-Einstieg), `workspace/` (`excerpt` in `volume_bible.rs:292`,
`language` in `translation/io.rs:257`), `ingest/` (`normalize_inner`),
`llm/translation_memory.rs` (`estimate_tokens`). `main.rs` nutzt `agents::`
gar nicht (Text-Grep: 0 Treffer).

---

## 2. Befunde

### 2.1 Zu gross (>700 pure LOC, AGENT §2.2)

| Datei | pure | Befund |
|---|---:|---|
| `pipeline/flow.rs` | **1.049** | Einziger echter Verstoss. Mischt Volume-Driver, Parallel-Driver, `process_chapter` (~370 Z. eine Fn: Resume-Scan → Presync → Pool-Dispatch → Serial-Loop → Curator/Style), Watchdog-Wrapper, `gate`. In AGENT §2.2 als „split pending" geführt — zutreffend. |
| `pipeline/worker.rs` | **717** | Knapp über Limit; `_inner` (:95–760) ist ein zweiter Attempt-Loop neben `pool.rs`. In §2.2 geführt — zutreffend. |

Nah an der Grenze (kein Verstoss, aber Wachstum verboten): `commit.rs` 681,
`chunk.rs` 663, `audit/rules.rs` 655, `pool.rs` 635, `refine/tools.rs` 633,
`refine/executor.rs` 612, `attempt.rs` 609. **AGENT §2.2 ist an zwei Stellen
stale:** `agents/pipeline.rs` wird als „thin facade" geführt, ist aber 497
pure mit eigener Logik (1.1); `agents/guard/audit/rules.rs` wird als
„split pending" über Limit geführt, zählt aber 655 (<700).

### 2.2 Tot / verwaist / nur-testtot (jeweils belegt)

| Kandidat | Beleg (Prod-Aufrufer ausserhalb Def.-Datei = 0) | Einordnung |
|---|---|---|
| `AimdLimiter::on_pressure_with_source` (`runtime/aimd.rs:171`) | Python-Grep über `src/` (Prod-Fassungen): **0 Prod-Dateien**; einziger Aufruf `aimd.rs:204ff` (eigenes Testmodul). Prod geht über `on_pressure_sync` ohne `LimitSource` (`pipeline/commit.rs`). Doc-Kommentar (:165-170) verspricht UpstreamPool-Schonung, die Prod-Verhalten nicht hat. | **Test-toter API-Vertrag**, kein toter Codepfad im Produkt. Löschen = 0 Verhalten; Verdrahten = Verhaltensänderung (Owner/llm-Entscheid, s. §3.3/M2). R10 hat ihn nicht angefasst. |
| `guard/eval.rs:32 GOLDEN_FOLLOW_UP` | Text-Grep `src/`: **0 Prod-Referenzen** ausser Definition. | Tote Konstante (Sofort-Massnahme M3). |
| Basis-Prompt-Funktionen `orchestrator_system`, `curator_system` (`lexicon/prompts/entity.rs`) | Externe Prod-Dateien: **0** (ihre `*_for_source`-Wrapper werden genutzt: `orchestrator_system_for_source` in 5 Dateien). `build_reviewer_user_for_language` (`align.rs:10`): extern 0, **intern lebendig** (`align.rs:60` + Tests :405/:421). | Kein toter Code — überflüssig `pub`-sichtbare interne Bausteine. Sichtbarkeit senken statt löschen (M2). |
| `budget.rs`: `observe_volume_history` (nicht-inkrementell, :153), `observe_counts` (:103), `ModelBudget` (:59) | Externe Prod-Dateien: **0** für alle drei. Prod nutzt ausschliesslich `observe_volume_history_incremental` (`flow.rs:931`), `propose_chunk_target` (:945), `predicted_*` als Log-Zeile. `observe_counts` intern via `observe_value` lebendig. | `pub`-Hygiene (M2); `observe_volume_history` ist nach R9.1 ein zweiter, ungenutzter Einstieg. |
| `should_condense_profiles` (`lore_curator.rs:334`), `dispatch_tool_inner` (`tools/ctx.rs:244`), `curator_schema` (`lore_curator.rs:108`), `stats()` (`budget.rs:224`) | Externe Prod-Aufrufer: **0**; interne Nutzung ja (`lore_curator.rs:367`, `dispatch_tool` ruft `dispatch_tool_inner`). | Sichtbarkeit `pub(super)`/`pub(crate)` genügt (M2). Vorsicht: `stats()` wird von `advised()` intern genutzt. |
| `lexicon/worker.rs` Typname `GlossaryWorker`/`GLOSSARY_QUEUE_CAP` | Text-Grep: Typname extern **0**, aber Modul lebendig über `worker::shared()` in `tools/ctx.rs` (einzige Prod-Callsite). | **Kein Totbefund** — hier nur festgehalten, weil Namens-Greps ihn falsch als tot melden. Testabdeckung: 4 eigene Tests. |
| `synopsis.rs` `translate_title/reroll_temperature` | Scheinbefund meines Skripts (0) wurde per Grep korrigiert: genutzt in `app/mod.rs:3019-3049`. | **Nicht tot.** Einziger echter Befund: kein Pipeline-Nutzer (s. §2.5). |

Nach R10 verifiziert *entfernt* (Text-Grep `src/llm/client/client_set.rs` +
`src/llm/egress/config.rs`): `try_next_lane`, `fn lanes`, `EgressConfig.max_inflight`
— je 0 Definitionen. Nach R1/R2 verifiziert entfernt: `hierarchy_for_chunk`,
`propose_hierarchy_budget`, `refresh_calibration`, `adopted_factor`,
`calibration_report` — je 0 Treffer in `src/agents/` (Prod wie Tests).

### 2.3 Veraltet / ersetzt, aber noch im Baum

- **Serialpfad als Altlast mit Live-Fallback:** `worker.rs`/`review.rs`/
  `prescreen.rs`/`risk.rs`/`lookahead.rs`/`reviewer.rs` (Summe 2.034 pure)
  sind nur in `always`/`selective` erreichbar — **plus** im Default bei
  `PoolOutcome::Partial` (`flow.rs:1088-1101` adoptiert den Clean-Stand,
  danach läuft derselbe Serial-Loop mitsamt Reviewer für Restchunks,
  `flow.rs:1117-1203`). „Serial löschen" (K11/R11) ist deshalb nicht ohne
  Partial-Ersatz möglich (§3.3, Q1).
- **Presync-Tool-Loop-Fallback** (`presync.rs:501-595`, ~95 pure) ist der
  Legacy-Pfad hinter Structured (R7 offen, §3.3). Der Structured-Pfad selbst
  liefert bereits `Idle` bei leerem Delta (`presync_structured.rs:229`) —
  der Fallback feuert nur bei `UseToolLoop` (kein Client/unparsebar/Env aus).
- **Stale Kopfkommentare:** `agents/mod.rs:1-6` („Orchestrator once per
  committed chunk" — Default: `should_skip_orchestrator_turn` = immer skip,
  `pool.rs:752`); `pipeline.rs:1-5` („translate → audit → review" — Default:
  Guard+Repair ohne Reviewer); `runtime/translator.rs:1` („Thai"); 
  `context/continuity.rs:1` („Last-N Thai"); `runtime.rs:1-3` („subagent
  spawning" — Spawning liegt in `refine/subagent.rs`);
  `lexicon/prompts.rs:1` („three agent system prompts" — es sind 6+).
- **Stale AGENT.md §1-Pfade:** `agents/chunk.rs`, `agents/tools.rs`,
  `agents/aimd.rs`, `agents/audit.rs`, `workspace/volume_bible.rs` existieren
  so nicht (real: `agents/context/chunk.rs`, `agents/lexicon/tools.rs`,
  `agents/runtime/aimd.rs`, `agents/guard/audit.rs`,
  `workspace/domain/volume_bible.rs`). §3 ist aktueller als §1.
- **Stale `docs/pipeline.md`:** Die Sektion „Where the pipeline could get
  leaner" (:280-315) führt R9.1 (Telemetry-Hoist) und R9.3 (Bible-Doppel-Read)
  weiterhin als offene Ideen, obwohl beide gemerged sind (s. §3.2). Idee 4
  („drei Seeding-Pässe") bleibt nach Report §0 falsch prämiert.

### 2.4 Dupliziert

| Duplikat | Beleg | Stand |
|---|---|---|
| **Zwei Chunk-Engines** (Serial `worker.rs` vs. Pool `pool.rs`) | Geteilt seit jeher: `attempt.rs` (`translator_input/run_translator_attempt/classify_translator_fail/build_scoped_reference_ctx`) + seit R3 `repair::assess()` (:74, `AssessOptions::{SERIAL,POOL}`). Dupliziert bleibt die *Behandlung*: Serial-Failure-Loop `worker.rs:95-760` (RateLimited→Abort, Feedback-Retry, Reviewer-Verdict-Schleife) vs. Pool-Failure-Handling `pool.rs:246-748` (Pressure statt Hold, Repair-Strategie); zwei Commit-Einstiege (`commit.rs:41` parallel vs. `:683` serial); POV-Carry nur serial (`flow.rs:1112` → Worker), Pool fixiert `None` (`pool.rs:345`); Continuity-Tail serial aus Datei (`worker.rs:140`, `attempt.rs:578`) vs. Pool in-memory (`commit.rs:224,435`). | R4 (Stufen A–C) offen; hängt an Q1 (§3.3). Grösste verbleibende Wartbarkeitsdividende, ~400 pure schätzbar (Report §3/R4). |
| **Guard-Asymmetrie (gewollt, aber dokumentationspflichtig)** | `assess()`-Optionen machen sie sichtbar: nur Pool = Dialogue-Register (`repair.rs:119-123`), nur Serial = Pronomen-Regeln + Semantic (`:100-118`). | R3 erledigt die *Mechanik*; die Asymmetrie selbst ist Produktentscheid (Pool hat keinen Reviewer, der Semantic adjudizieren könnte). Im Zielbild explizit halten oder angleichen (Q1-Folge). |
| **Continuity-Renderer ×3** | `continuity.rs`: `build_translator_user_msg_thai` (:304), `_english` (:387), DE analog, dazu je `render_source_window_*` (:366/:436) — parallele Template-Bäume statt Daten- + einer Render-Funktion. | ~150 pure Überlappung (Report §1.2). M10. |
| **Refine-Makros ×2** | `parse!`/`scan!`-Makros wortgleich in `refine/tools.rs:35-51` und `refine/tools_chapter.rs:39-55`. `parse_args` in `refine/executor.rs:30` kommentiert selbst die lexicon-Entsprechung („kept local so each module's error prefix stays byte-identical"). | Klein (M11). Fehlerpräfix-Unterschiede sind der Grund — Dedup nur mit Präfix-Parität. |
| **Prompt-Wrapper ×2 Ebenen** | Je Agent Basis-Fn + `*_for_source`-Wrapper + je Sprache Builder (`align.rs:76/127/180` TH/EN/DE für Reviewer-User). | Funktional ok, aber `pub`-Oberfläche doppelt so gross wie genutzt (§2.2). |
| **Doppelte Adressierbarkeit** | Compat-Fassade `mod.rs:21-30` erzeugt zweite Pfade (`agents::chunk` statt `agents::context::chunk` usw., Zählung §2.7). | Namensdrift, kein Logikduplikat (M9). |

### 2.5 Falsch platziert (gehört in anderen Bereich / falsche Abhängigkeitsrichtung)

| Fund | Beleg | Zielbild-Richtung (§4) |
|---|---|---|
| `runtime/subagent.rs` (324 pure) ist der **Refine**-Rollen/Registry-Rahmen, keine Pipeline-Runtime. AGENT §3 führt ihn in der *Pipeline*-Zeile. | Toolnamen-Konstanten sind reine Refine-Tools (`subagent.rs:19-65`); Nutzer ausschliesslich `refine/*` + `app/mod.rs:624`. | Nach `refine/subagent_roles.rs` (oder `refine/roles.rs`); `runtime/` bleibt Translator+AIMD. |
| `context/budget.rs:34` importiert `agents::refine::model_max_context` | Pipeline-Budget hängt am Refine-Promptmodul; Peer llm/model informiert. | Helper nach `llm/client` (neben `translator_max_tokens`) oder `model/`. |
| `agents/refine.rs:16` + `refine/turns.rs:26,462` importieren `app::refine::{MentionTarget,parse_scope}` (definiert `app/refine/scope.rs:9,64`) | **Agenten → UI-Schicht** (Importinversion). Peer app/ui informiert. | Typen nach `model/` (Scope ist ein Domänen-Typ) oder in `agents/refine/` selbst definieren; App konsumiert. |
| `agents/` importiert `crate::ui::text::{excerpt,truncate_cols}` | `pipeline/attempt.rs:14`, `guard/audit/rules.rs:9`, `lexicon/tools/lookup.rs:27`. | Reiner Text-Helper gehört in ein UI-freies `text`-Modul (Vorschlag: `workspace`-nah oder eigenes `util`-Modul; Entscheid mit app/workspace-Peers). |
| `agents/language.rs` (52 pure + 3 JSON) = Schreibseiten-Strings | Einziger Nutzer `workspace/io/translation/io.rs:257-258`. | Nach `workspace/io/translation/` (wo der Banner geschrieben wird) oder `model/`. |
| `guard/audit/normalize.rs` `normalize_inner` wird von `ingest/cleanse/sanitize.rs:147` genutzt | Generischer Normalizer, einziger Nicht-Guard-Konsument. | Mit dem `ui::text`-Helper zusammen als geteiltes Text-Modul neu verorten (Peer workspace). |
| `context/excerpt.rs` wird von `workspace/domain/volume_bible.rs:292` genutzt | Agents→Workspace-Inversion für einen reinen Text-Algorithmus. | Gleiches geteiltes Text-Modul (s. o.). |
| `context/synopsis.rs` (110 pure) hat **keinen Pipeline-Nutzer** | Einzige Callers `app/mod.rs:3019-3049`. Liegt unter `context/` (Pipeline-Kontext), ist aber ein App-One-off-Service. | Entweder als App-Service dokumentiert in `context/` belassen (billig) oder nach `app/`-nahes Service-Modul; kein Muss. |
| `lexicon/memory_model.rs` (61 pure) schreibt/liest `model::MemoryMeta` auf Workspace-Dateien | Nutzer auf beiden Seiten der Grenze (`workspace/domain/*` + Pipeline). | Grenze in AGENT §3 explizit dokumentieren; physischer Umzug optional (Peer workspace). |
| `pipeline/repair.rs` = Guard-Kern liegt im Pipeline-Ordner | `assess()` (:74) ist die gemeinsame Guard-Logik beider Engines + `guard/`-Fassade existiert. | Nach `guard/assess.rs`; `repair.rs` behält Span-Repair-Mechanik. Mechanischer Umzug, M12. |

### 2.6 Fehlend verankert (nicht in AGENT.md §3 / widerspricht ihr)

In §3 fehlen vollständig: `context/{budget,coherence,continuity,excerpt,
synopsis,tokenize}.rs` (nur `chunk` + `prepass` sind genannt), `guard/{audit_judge,
eval}.rs` + `guard/audit/normalize.rs`, `lexicon/{entity_align,entity_candidates,
memory_model,reference_scope}.rs` + `lexicon/prompts/language.rs`,
`refine/tools_chapter.rs`, `pipeline/commit/{flush,hash}.rs`, `language.rs`
(+ `language/ui/*.json`), `test_support.rs`. Falsch einsortiert: `runtime/
subagent.rs` und `guard/review_gate.rs` stehen in der Pipeline-Zeile.
Widersprüche: §2.2-„thin facades"-Liste (`pipeline.rs` s. §2.1) und die
§1-Pfade (§2.3). → Massnahme M1.

### 2.7 Namens-/Konventionsdrift

- **Zwei kanonische Pfade pro Modul** (Textzählung der Pfadpräfixe in `src/`,
  Prod-Dateien): `agents::chunk::` 16 Dateien vs. `agents::context::chunk::` 0;
  `agents::subagent::` 5 vs. `agents::runtime::subagent::` 0;
  `agents::translator::` 3 vs. `agents::runtime::translator::` 1 (Kommentar);
  `agents::prompts::` 9 vs. `agents::lexicon::prompts::` 1; dagegen kanonisch
  `agents::context::budget::` 2 vs. `agents::budget::` 0. Die Compat-Fassade
  ist faktisch der Primärpfad — §3 dokumentiert die Dateipfade, nicht die
  tatsächlich genutzten `crate::`-Pfade. → M9 (einen Pfad zum kanonischen
  erklären, Fassade stufenweise abbauen oder umgekehrt §3 an die Realität anpassen).
- **JP/TH-Legacy in Signaturen:** `source_jp`-Parameternamen im mehrsprachigen
  Audit (`guard/audit.rs:64`), `build_*_thai`-Basis-Builder (`continuity.rs`,
  `prompts/align.rs`), Serde-Aliase `thai_name/thai_term/forbidden_thai`
  (`lexicon/tools/ctx.rs:24,55,65`). Kompat-Aliase sind ok, aber in §3
  nirgends vermerkt; neue Builder sollten sprachneutral benannt werden.
- **`_for_language` vs. `_for_source`:** Zwei Wrapper-Ebenen mit unklarer
  Zuständigkeit (Sprache vs. Quellsprache) — intern ok (§2.4), extern als
  eine Ebene dokumentieren.
- **Dateikopf-Herkunftsvermerke** („from pipeline.rs; unchanged") in fast
  jedem Pipeline-/Refine-Modul sind Momentaufnahmen der Modularisierung —
  als Herkunftsnachweis behalten oder beim nächsten Touch streichen; kein
  Funktionsproblem.

---

## 3. Pipeline-Zielbild (Kern)

### 3.1 Ist-Pipeline heute (auf `9db7d70`, verifiziert)

```text
Import (workspace/epub/ingest)
  ▼ Chunking        agents/context/chunk.rs (+signals) — Budget-Vorschlag aus
  │                 agents/context/budget.rs (Volume-Hoisting R9.1, flow.rs:931)
  ▼ Volume Bible    workspace/domain/volume_bible.rs — Map/Reduce, Hash-Texte
  │                 werden mitgeführt (R9.3, :240); agents/excerpt als Helper
  ▼ Prepass         agents/context/prepass.rs — nur Opt-in-Flag ODER
  │                 Empty-Roster-Guard (presync_structured.rs:261), nie blind aus
  ▼ PreSync         agents/pipeline/presync.rs — Covered-Prefilter (0 Calls),
  │                 Structured primär, Tool-Loop-Fallback (R7 offen)
  ▼ Snapshot        agents/pipeline/snapshot.rs — Arc, 1×/Kapitel, frozen
  ▼ Kapitel-Chunks  DEFAULT (review_mode=guard-fallback):
  │                   Pool (pool.rs): TM get/suggest (translator.rs:336/349)
  │                   → assess() POOL (repair.rs:74, R3) → 1× Repair
  │                   (repair-Slot, einziger Aufruf pool.rs:532) → Ordered
  │                   Commit (commit.rs, BTreeMap, dispatch_bound w+2)
  │                 SERIAL (always/selective ODER Pool-Partial-Rest):
  │                   Worker (worker.rs): assess() SERIAL + Reviewer-Loop
  │                   (guard/reviewer.rs), Prescreen/Risk (SystemOne aus = 0),
  │                   Lookahead-Spekulation (lookahead.rs, default AN, nur serial)
  ▼ Pro Kapitel     Curator (spawn neben N+1, Join vor Commit von N+1;
  │                 R8-Gate: 1-Chunk-Kapitel + alle Namen covered → 0 Calls,
  │                 flow.rs:1233), Style-Refine (1/6 Kapitel, selbstlimitierend),
  │                 Coherence-Sweep (opt-in, default aus)
  ▼ Export          Path A (workspace/export, nicht Teil der Pipeline)
```

Call-Bilanz Default (Report §4, unverändert ausser R8-Gate): pro Kapitel
`1× Presync (covered: 0) + K×1 Translate (TM-Hit: 0) + ≤K×1 Repair (nur bei
Guard-Fail) + 1× Curator (1-Chunk-covered: 0) + 1/6× Style`. Schlank; die
einzigen strukturellen Überschüsse sind der bedingungslose Curator bei
Multi-Chunk-Kapiteln und der Presync-Fehlerpfad (bis +2 Tool-Loop-Calls).

### 3.2 Bereits umgesetzt und gemerged (Item 61, `9db7d70`)

Präzisierung zur Briefing-Formulierung „R1/R2/R3/R5/R8/R9 erledigt": gemerged
sind die unten genannten Teilumfänge; **R5 ist nur die Messhälfte** und
**R9 nur .1+.3** (s. „offen" in 3.3).

| Schritt | Commit | Verifikation auf HEAD |
|---|---|---|
| R1 Hierarchy-Stack tot | `c1860f0` | `snapshot.rs` 343→104 pure; `hierarchy_for_chunk` etc. 0 Treffer (§2.2). `model/memory.rs`-Bestand unberührt. |
| R2 Budget-Kalibrierung tot | `1bc556f` | `budget.rs` 520→206 pure; `refresh_calibration/adopted_factor` 0 Treffer. Telemetry-v4-Felder weg (§2.2). |
| R3 Guard vereint | `d362671` | `repair::assess()` + `AssessOptions::{SERIAL,POOL}` (`repair.rs:34-74`); `assess_draft` und `guard_parallel_translation` delegieren beide dorthin. |
| R5 (Messung) | `bc61630` | `fuzzy_queries/fuzzy_candidates` jetzt in der Run-End-Zeile (`pipeline.rs:306`). **Lösch-/Index-Entscheid offen.** |
| R8 Curator-Gate | `8302528` | Nur 1-Chunk + covered → skip (`flow.rs:1233`), mit dokumentierter Begründung für Multi-Chunk (`flow.rs:1227-1232`). |
| R9.1 Telemetry-Hoist | `13ae4c3` | Shared Budget-Manager pro Volumen, `observe_volume_history_incremental` (`flow.rs:929-931`). |
| R9.3 Bible-Hash-Carry | `4907572` | `volume_bible.rs:240,283` — Texte aus dem Hash-Pass werden wiederverwendet. |
| R10 (Teil) | `517f685`, `158194f` | ClientSet-Testgetter + `EgressConfig.max_inflight` + `LaneClient.base_url` entfernt (§2.2). **`on_pressure_with_source` nicht angefasst.** |

### 3.3 Zielbild-Schritte + offene Owner-Entscheide (Entscheid-Vorlagen)

Empfehlungen sind **Vorschläge an den Owner**, keine Entscheidungen. Preis =
pure LOC (agents-intern, wenn nicht anders vermerkt) bzw. Calls/Risiko.

| # | Entscheid | Optionen | Empfehlung (mit Preis) | Preis der Alternativen |
|---|---|---|---|---|
| **Q1 Serialpfad** (`always`/`selective` + Pool-Partial-Fallback) — blockiert R4 vs. R11 | A) Serial löschen (R11/K11): `worker 717 + review 626 + prescreen 108 + risk 97 + lookahead 418 + reviewer 68 = 2.034` + Serial-Anteile in `commit.rs`/`flow.rs` ≈ **−2.200 pure**; Partial-Fallback durch Pool-Retry ohne Reviewer oder Kapitel-Abort ersetzen. B) Serial behalten + mit Pool vereinen (R4): eine Attempt-Maschine, Reviewer als optionale Stufe, Repair als Strategie-Enum. | **B, mit Entkopplung:** Serial als expliziten Qualitätsmodus behalten (er ist die einzige semantische LLM-Stufe;stille Löschung entfernt ein konfiguriertes Feature, dessen Nutzung aus Code nicht sichtbar ist), aber den **Pool-Partial-Fallback vom Reviewer entkoppeln** (Restchunks via Pool-Retry oder kontrollierten Kapitel-Abort mit Shells — `PoolOutcome::Aborted`-Semantik existiert bereits, `flow.rs:1102`). R4-Stufe A (Failure-Handling vereinen) sofort, B/C nach Q1-Klärung. | A: −2.200 pure, aber Verlust der Reviewer-Qualitätsstufe in `always/selective` + `Partial`-Ersatz nötig (M, mittleres Risiko: Resume-/Restchunk-Semantik). B: R4 ≈ −400 pure Duplikat, Aufwand L, Risiko hoch (beide Engines, volle Guard-/Pipeline-Suite als Netz). |
| **Q2 SystemOne** je aktiviert? — blockiert K6 | Master-Flag default aus (`model/settings.rs`, Test `system_one_round_trips_and_defaults_to_off`); erreichbar nur: `reference_scope` (attempt), `entity_align` (tools/ctx), `review_gate`+`audit_judge` (nur serial). Alle Fallbacks sind bereits der `None`-Pfad. | **Löschen, falls kein realer Nachweis** (kein `system_one.enabled=true`/`typesafe_api_key` in echten User-Configs binnen einer gesetzten Frist). Nachweis ist billig zu führen; ohne ihn ist die Suite warteter Deadcode mit API-Versprechen (§2.2-Muster). | Löschen: agents-intern ≈ −550 pure (`review_gate 220 + audit_judge 92 + reference_scope 107 + entity_align 131`) + `llm/decisions.rs` 307 (Peer llm) + Settings-Zeilen (Peer model). Risiko 0 falls ungenutzt; falls genutzt: Verlust der Judgement-Schärfung, Heuristiken/Gates bleiben. Behalten: 0 Einmalkosten, laufende Wartungskosten aller 5 Callsites. |
| **Q3 Egress** je Proxy konfiguriert? — blockiert R6 | Default leer (`model/config.rs:215-218`); Routing an **genau 1** Stelle (`pool.rs:355` `route_client`), Repair/Serial/Reviewer/Metadaten umgehen den Pool; Health-Signale dieser Pfade sieht er nie. | **Löschen statt verdrahten** (Halbzustand ist das Schlechteste: Codepfad, der im Default nie läuft, aber gewartet wird). Failover über Lanes (`FailoverClient`, Peer llm) bleibt. | Löschen: ≈ −420 pure gesamt (egress 373 Peer-llm + Install-Branch) + Config-Felder (Peer model). Risiko 0 für Direct-only (Default); Proxy-Nutzer verlieren Cooldown-Routing. Verdrahten: `route_client` an allen Attempts + symmetrisches Health-Noting (M, kleines Risiko, behält Feature). |
| **Q4/R7 Presync-Fallback** streichen? | Structured ist Primärpfad (default an, Env-Kill-Switch). Fallback feuert bei `UseToolLoop` (kein Client/unparsebar) mit ≤2 zusätzlichen Tool-Rounds. `run_tool_loop` selbst bleibt (Metadaten-Turns). | **Structured-only** (R7/K7): `UseToolLoop` → `Idle` (kein Seeding dieses Kapitels; Curator + nächster Presync fangen auf). | −95 pure (`presync.rs:501-595`) + bis −2 Calls im Fehlerpfad. Risiko klein-mittel: Endpoints ohne striktes `json_schema` verlieren Seeding; im Default sind Commit-Metadata-Turns abgeschaltet (`pool.rs:752`), Catch-up bliebe an Curator/Nächstkapitel hängen. Behalten: Komplexität eines zweiten LLM-Pfads für einen Fehlerfall. |
| **Q5/R5 TM-`suggest()`** — Messung läuft, Auswertung offen (blockiert K4) | Counter werden seit `bc61630` geloggt (`pipeline.rs:306`); aus dem Repo ist **keine** Aggregat-Zahl ablesbar (Laufzeitgrösse). Kosten heute: O(Korpus)-Trigram+Edit pro TM-Miss (`llm/translation_memory.rs`, Peer llm), Nutzen: ≤3 Referenzblöcke im Prompt, nie Replay. | **Erst 2–3 reale Volumenläufe auswerten, dann per Regel entscheiden:** `fuzzy_candidates/fuzzy_queries < 5 %` → löschen; sonst Index (Trigram-Map) statt O(Korpus)-Scan. Entscheidregel vorab festnageln, damit die Messung nicht zur Bauchdebatte wird. | Löschen: −130 pure minimal (`suggest`+Callsite `translator.rs:349`+`fuzzy_reference_block`), ~−250 inkl. v2-Metadaten (Peer llm). Risiko [Vermutung]: Near-Duplicate-Konsistenz wiederkehrender Phrasen könnte leicht sinken; Call-Zahl unverändert. Indexieren: kleine Einmal-kosten, behebt die eigentliche Komplexitätsschuld im Behalten-Fall. |
| **Abgeleitet aus Q1: Lookahead** (K3) | Default **an** (`model/config.rs:70-71`), wirkt nur serial, verwirft Spend bei Input-Drift/Pause/Stop/Resume (`lookahead.rs:385`, `flow.rs:1119-1142`); Auto-Abschaltung erst nach 2× Pressure. 418 pure + Verdrahtung. | **Mit Q1 entscheiden:** Fällt Serial (Q1=A) → Lookahead fällt mit (−418). Bleibt Serial (Q1=B) → Default **aus** + Discard-Aggregat-Zähler, bevor behalten wird (heute wird verbucht, aber kein Aggregat ausgewiesen). | Default-aus: 0 pure, −bis 1 verworfener Call/Chunk serial. Im Default-Pool ist der Toggle heute wirkungslos — Sichtbarkeit in Settings sagt „an" (`settings_defs`-Text existiert, Peer app). |
| **Nicht blockierend, aber offen** (Report §7 Q7–Q10) | Prepass-Volumen-Flag (K9: nur Flag streichen ≈ −30, Guard-Modul bleibt), `per-chunk`-Modus (K10: ≈ −30 + UI-Plumbing), Coherence-Sweep (K8: ≈ −220, default aus, nur QA-Notizen), Pool-Metadata-Skip im Default (bewusst? `pool.rs:752` — saubere Pool-Chunks persistieren Translator-Discoveries im GuardFallback+PreSync-Modus nicht). | Jeweils Usage-Nachweis einfordern wie Q2; ohne Nachweis streichen (K9-Flag, K10, K8). Metadata-Skip ist ein **Produktentscheid** (Discovery-Verlust [INFERENCE aus Code, nicht kommentiert]) — explizit bestätigen oder Discoveries sauberer Chunks doch persistieren. | s. K-Zahlen im Report; alles S-Aufwand einzeln, Prüfling ist der Owner-Nachweis, nicht der Code. |

**Zielbild-Stufenfolge (nach den Entscheiden):**
Chunk → Volume-Bible (hash-carry, fingerprint-gated) → Prepass nur als
Empty-Roster-Guard (Flag-Pfad nach Q-Nachweis streichen) → PreSync
**structured-only** (nach Q4) mit Covered-Prefilter → Snapshot → **Pool als
einzige Engine** (GuardFallback: `assess()` + 1 Repair + Ordered Commit;
Reviewer als optionale Stufe falls Q1=B) → Curator (R8-Gate, ggf. auf
Multi-Chunk ausweiten falls Q-Nachweis) → Style-Refine (unangetastet,
selbstlimitierend) → Export (ausserhalb). TM-`suggest()` läuft parallel zur
Pool-Stufe (nach Q5: gelöscht oder indexiert). „Nicht anfassen"-Invarianten
aus Report §6 bleiben unverändert gültig (Ordered Commit, Resume-Hash,
Span-Splice-Isolation, Snapshot-Arc, AIMD-Reconcile, Watchdog-Tokens,
TM-Exact-Feedback-Bypass, Bible-Fingerprint-Ordnung, Failover-vor-Delta).

### 3.4 Nächste Zielbild-Schritte (Reihenfolge nach Entscheiden)

1. **M5/R9.2** Serial-Tail in-memory (mit Backfill-Semantik über
   Kapitelgrenzen — Pool-Tail kennt nur approved Vorgänger, Serial-Tail sah
   bisher NeedsReview-Text auf Disk; `continuity.rs:27-62` läuft rückwärts
   über Kapitel). Unabhängig von Q1 machbar, klein.
2. **Q4/R7** (S, nach Owner-Go) und **Q5-Auswertung** (0 Code bis zur Regel).
3. **Q1 → R4-Stufe A** (Failure-Handling als eine Zustandsmaschine
   `Draft|Retry(fb)|NeedsReview|Aborted`) — baut auf `classify_translator_fail`
   + `assess()` auf, die beide schon vereint sind.
4. **Q2/Q3** Löschungen agents-interner Anteile (Rest Peer llm/model).
5. R4-Stufen B/C nur falls Q1=B (Reviewer als Stage; Commit-Vereinheitlichung
   inkl. POV-Carry-/Echo-Strip-Angleichung als bewusste Semantikänderung).

---

## 4. Zielbild `agents/` (Soll-Struktur)

```text
agents/
  mod.rs            dünnes Facade, EIN kanonischer Pfad je Modul (M9);
                    Kopfkommentar = Ist-Pipeline (Default zuerst)
  pipeline.rs       Runner-Schale: PipelineCtx, RunControl, ChapterQueue,
                    run_pipeline/run_project_pipeline, Emit-Helfer (497→ok,
                    aber als Logik-Datei dokumentiert, nicht „facade")
  pipeline/
    flow/           NEU: volume.rs (Driver, parallel+sequentiell) +
                    chapter.rs (process_chapter-Phasen: Resume, Presync-
                    Dispatch, Pool/Serial-Wahl, Kapitelende) — behebt 1.049er
    pool.rs         Default-Engine (Guard→Repair→Commit) [bleibt]
    worker.rs       NUR falls Q1=B: Serial-Attempt-Loop als Stage der
                    vereinheitlichten Maschine (R4); falls Q1=A: gelöscht
    attempt.rs      Blattkern [bleibt]
    commit.rs       Ordered Commit; Serial-Einstieg nur falls Q1=B
    presync.rs      Structured-only nach Q4 (Tool-Loop-Branch fällt);
                    Prefilter + Metadata-Turns bleiben
    presync_structured.rs / snapshot.rs / curator.rs /
    style_refine.rs / telemetry.rs / watchdog.rs   [bleiben]
    lookahead.rs / prescreen.rs / risk.rs          nur falls Q1=B
    review.rs       nur falls Q1=B (Reviewer-Loop + Coherence-Anbindung)
  guard/            audit.rs(+rules/span/normalize) [bleiben]
    assess.rs       NEU: assess()/AssessOptions aus pipeline/repair.rs
                    (Guard-Kern gehört zu guard/, M12)
    repair.rs (in pipeline/) Span-/Dialogue-Pläne + Splice-Mechanik [bleibt dort]
    reviewer.rs     nur falls Q1=B
    review_gate.rs / audit_judge.rs   nur falls Q2=behalten
    eval.rs         [bleibt, Offline-QA]
  context/          chunk.rs(+signals) / continuity.rs (EIN Renderer mit
                    Sprachdaten, M10) / budget.rs (206, Helper aus llm/, M6) /
                    prepass.rs (Guard-Pfad bleibt; Flag nach Nachweis) /
                    excerpt.rs → geteiltes Text-Modul (s. u.) /
                    synopsis.rs (App-Service, dokumentiert) /
                    coherence.rs (nach Nachweis) / tokenize.rs [bleibt]
  lexicon/          prompts/ (entity/scope/align/language; pub-Hygiene M2) /
                    tools/ / lore_curator.rs / worker.rs (GlossaryWorker) /
                    memory_model.rs (Grenze dokumentiert) /
                    entity_align.rs + reference_scope.rs  nur falls Q2=behalten
  runtime/          translator.rs / aimd.rs  (subagent.rs → refine/)
  refine/           session/executor/tools/tools_chapter/turns/subagent/
                    roles.rs (NEU aus runtime/subagent.rs) / schema/tool_args/
                    diff/prompts — tools_chapter in §3 aufnehmen
  language.rs       → workspace/io/translation/ (Peer workspace) oder model/
  test_support.rs   [bleibt]
```

Grenzregeln im Zielbild: `agents/` importiert nur `llm/`, `model/`,
`workspace/` — **kein `app/`** (Scope-Typen nach `model/`), **kein `ui/`**
(`excerpt`/`truncate_cols`/`normalize_inner` als geteiltes, UI-freies
Text-Modul; die konkrete Heimat entscheidet der jeweilige Peer-Plan) — hier
gilt nur die Forderung: keine Importe aus `app/`/`ui/` mehr. `model_max_context` wandert
zu `llm/client` (M6). Die `pipeline/`-Submodule bleiben privat; `snapshot`
verliert `pub` oder bekommt einen dokumentierten externen Nutzer (heute: 0).

Datei-Splits im Zielbild: `flow.rs` 1.049 → `flow/{volume,chapter}.rs`
(`process_chapter`-Phasen einzeln benennbar); `worker.rs` 717 nur falls Q1=B
weiterhin eigenständig (sonst R4-Maschine); Watchlist `commit.rs` 681 /
`chunk.rs` 663 / `audit/rules.rs` 655 — Wachstum stoppt am Limit, kein
vorgezogener Split.

---

## 5. Massnahmenliste (priorisiert)

Aufwand S/M/L; Risiko = Verhaltens-/Regressionsrisiko. Testabdeckung je
Bereich: `pipeline/tests.rs` 141 Tests, `guard/audit/tests.rs` 69,
`refine/tests.rs` 56, `context/chunk/tests.rs` 21, `translator.rs` 13
(inkl. TM-Fuzzy/Fedback-Bypass), `aimd.rs` 11, `budget.rs` 8;
**Lücke:** `lexicon/tools/ctx.rs` (558 pure) hat keine eigenen Tests
(Grep `dispatch_tool` in `pipeline/tests.rs` = 0; Abdeckung nur indirekt
über Presync-/E2E-Pfade) — jede Änderung dort braucht vorher gezielte Tests.

### 5.1 Sofort sicher (kein Verhaltensrisiko)

| # | Massnahme | Aufwand | Risiko | Testnetz |
|---|---|---|---|---|
| M1 | AGENT.md §1-Pfade + §3-Vollstaendigkeit (§2.6) + §2.2-Liste korrigieren; Kopfkommentare in `mod.rs`/`pipeline.rs`/`translator.rs`/`continuity.rs`/`runtime.rs`/`prompts.rs` auf Ist-Stand bringen | S | 0 (Docs only) | — |
| M2 | `pub`-Hygiene (§2.2): `build_reviewer_user_for_language`, Basis-Prompt-Fns, `should_condense_profiles`, `dispatch_tool_inner`, `curator_schema`, `observe_volume_history` (nicht-inkrementell), `ModelBudget`-Felder auf `pub(super)`/`pub(crate)` senken; `on_pressure_with_source` loeschen **oder** verdrahten (Letzteres ist M2b/Verhaltensentscheidung, nicht hier) | S | klein (nur Sichtbarkeit; bricht ggf. Test-Imports — mitziehen) | betroffene Modultests |
| M3 | `GOLDEN_FOLLOW_UP` (`guard/eval.rs:32`) loeschen | S | 0 | `eval.rs`-Tests (6) |
| M4 | `docs/pipeline.md` „leaner"-Liste aktualisieren: R9.1/R9.3/R3/R8 als erledigt markieren, R9.2 als offen fuehren | S | 0 (Docs) | — |
| M11 | Refine-Makro-Dedup `tools.rs`/`tools_chapter.rs` (Fehlerpraefix-Paritaet wahren, s. §2.4) | S | klein | `refine/tests.rs` (56) |
| M6 | `model_max_context` von `agents/refine/prompts.rs` nach `llm/client` (neben `translator_max_tokens`); `context/budget.rs:34` + `refine/prompts.rs`-Nutzer umhaengen — **Cross-Area mit Peer llm/model abstimmen** | S | klein (reiner Umzug) | `budget.rs`-Tests (8), `refine/tests.rs` |

### 5.2 Umbau mit Risiko (nach Owner-Go je Punkt)

| # | Massnahme | Aufwand | Risiko | Testnetz / Auflage |
|---|---|---|---|---|
| M5 | **R9.2:** Serial-Continuity-Tail in-memory cachen **mit** Backfill-Semantik (Kapitelgrenzen + NeedsReview-Text wie heute aus Datei, `continuity.rs:27-62`); POOL-Pfad (`commit.rs:224`) bleibt unberuehrt | S–M | klein–mittel (Semantik an Kapitel-/Fehlergrenzen ist der ganze Punkt) | `pipeline/tests.rs` Continuity-/Backfill-Faelle; kein O(n)-Read mehr pro Chunk serial |
| M12 | `assess()`/`AssessOptions` aus `pipeline/repair.rs` nach `guard/assess.rs` umziehen (mechanisch) | S–M | klein (reiner Umzug; Tier-Verhalten stringent gleich halten) | `audit/tests.rs` (69) + Pipeline-Guard-/Span-Faelle in `pipeline/tests.rs` |
| M7 | `flow.rs` (1.049) splitten: `flow/volume.rs` (Driver) + `flow/chapter.rs` (`process_chapter`-Phasen); `process_chapter` (~370 Z.) in benannte Phasenfunktionen zerlegen | M | mittel (reine Zerlegung, aber heisser Pfad: Resume/Pool/Serial-Verkettung) | `pipeline/tests.rs` voll; keine Call-/Semantikänderung |
| M10 | Continuity-Renderer vereinheitlichen: ein `build_translator_user_msg` mit Sprach-Datenblock statt TH/EN/DE-Template-Baeumen (`continuity.rs:304-586`) | M | mittel (Prompt-Text aendert sich leicht — KV-Cache-Prefixe + Snapshot-Tests) | `continuity.rs`-Tests (7) + Snapshot-/Attempt-Faelle; Prompt-Diffs byteweise pruefen |
| M9 | Compat-Fassade abbauen: EIN kanonischer Pfad/Modul (§2.7); vorab entscheiden, ob Fassade oder Direktpfade kanonisch sind (heute gemischt) | M | klein–mittel (viele Importstellen, mechanisch; Risiko = vergessene Pfade) | Build + volle Suite; Peer app stimmt Pfade ab |
| M13a | **R4-Stufe A:** Failure-Handling von Serial/Pool als eine Zustandsmaschine (`Draft\|Retry(fb)\|NeedsReview(text,reason)\|Aborted`) hinter `classify_translator_fail` — nur falls Q1=B | L | hoch (beide Engines; RateLimited→Abort vs. Pressure-Semantik angleichen ist Verhaltensentscheidung je Fall) | `pipeline/tests.rs` (141) als Netz; stufenweise je Fehlerart |
| M13b | **R4-Stufen B/C:** Reviewer als optionale Stage im Pool; Commit-Vereinheitlichung (POV-Carry, Echo-Strip) — nur falls Q1=B | L | hoch (Qualitaetsverhalten beider Pfade) | `pipeline/tests.rs` + Guard-Suite; Prompt-/Feedback-Texte mitziehen |

### 5.3 Owner-Entscheid (blockiert, s. §3.3)

| # | Entscheid | Aufwand nach Entscheid | Preis / Ersparnis | Testfolge bei Loeschung |
|---|---|---|---|---|
| M14 | Q1 Serial: R11 loeschen **oder** R4 (M13a/b) | R11: M (Loeschung + Partial-Ersatz); R4: L | R11 ≈ −2.200 pure (Cluster 2.034 + Serial-Anteile); R4 ≈ −400 pure Duplikat | R11: ~2/3 der Serial-Faelle in `pipeline/tests.rs` entfallen mit; Partial-Tests auf Ersatzpfad umschreiben |
| M15 | Q2 SystemOne loeschen (K6) | S–M | ≈ −550 pure agents-intern + 307 `llm/decisions.rs` (Peer) + Settings-Zeilen (Peer model) | 13 SystemOne-Test-Fns (Gate/Judge/Settings) entfallen; FakeBackend in `test_support.rs` wird obsolet |
| M16 | Q3 Egress loeschen statt verdrahten (R6) | S (Loeschung) / M (Verdrahtung) | Loeschung ≈ −420 pure gesamt (Peer llm/model) | Egress-Tests (Peer llm); agents-seitig nur `pool.rs:355`-Routingstelle |
| M17 | Q4/R7 Presync-Fallback streichen | S | −95 pure, bis −2 Calls im Fehlerpfad | Presync-Faelle in `pipeline/tests.rs` (Tool-Loop-Faelle auf Idle umschreiben); `run_tool_loop` bleibt |
| M18 | Q5/R5 TM-`suggest()` auswerten → loeschen oder indexieren | Messung: 0; Loeschung S, Index M | Loeschung −130 bis −250 pure (Peer llm); Index behält Kosten bei Nutzen | `translator.rs`-Fuzzy-Tests (2) + TM-Tests (Peer llm) |
| M19 | Abgeleitete Nutzungsnachweise: Lookahead-Default (Q1-Folge), Prepass-Flag (K9, −30), `per-chunk` (K10, −30+UI), Coherence (K8, −220), Metadata-Skip-Bestaetigung (`pool.rs:752`) | S je Punkt | s. §3.3 | je 1–5 Test-Fns (Report §2) |

---

## Anhang A: Reproduzierbare Belege (Kernkommandos)

- LOC/Tests: Python-Skript ueber `src/agents/**/*.rs` — pure = Zeilen vor
  erstem `#[cfg(test)] mod …`, ohne Blank-/`//`-Zeilen; `tests.rs`-Dateien = 0.
  Testzaehlung: Regex `#\[test\]` + `#\[tokio::test` je Datei.
- Aufrufer: Python-Skript, Prod-Fassung je Datei (ab `#[cfg(test)] mod`/Use
  abgeschnitten), Wortgrenzen-Suche je Symbol; externe Gegenprobe per
  Text-Grep in `src/app/mod.rs` (hatte zwei Falsch-Negative korrigiert, §2.2).
- Pfadpraefix-Zaehhlung §2.7: Textsuche `agents::chunk::` usw. ueber alle
  `src/**/*.rs` ohne `tests`-Pfade (Ergebniswerte im Text).
- Entfernungs-Verifikation §2.2: Text-Grep `hierarchy_for_chunk|
  propose_hierarchy_budget|refresh_calibration|adopted_factor` in
  `src/agents/` = 0; `try_next_lane|max_inflight` in den llm-Definitionsdateien = 0.
- Merge-Umfang §3.2: `git log --oneline` + `git show --stat 9db7d70`;
  R-Schritte einzeln: `c1860f0 1bc556f d362671 bc61630 8302528 13ae4c3 4907572 517f685 158194f`.

## Anhang B: Offene Owner-Fragen (Kurzliste, Details §3.3)

1. Q1 Serialpfad behalten (R4) oder loeschen (R11)? — blockiert M13/M14, Lookahead.
2. Q2 SystemOne je aktiviert? — ohne Nachweis Loeschung (M15).
3. Q3 Egress-Proxies je konfiguriert? — ohne Nachweis Loeschung (M16).
4. Q4/R7 Presync-Tool-Loop-Fallback streichen? (M17)
5. Q5/R5 TM-`suggest()`: Messregel (Schwelle 5 %) bestaetigen, dann auswerten (M18).
6. Abgeleitet: Lookahead-Default, Prepass-Flag, `per-chunk`, Coherence, Metadata-Skip (M19).

...[truncated 11083 chars]