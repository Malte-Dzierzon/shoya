# AGENT.md — `shoya` Engineering Handbook

Authoritative project contract and architectural reference for all LLM
coding agents and sub-agents working in this repository. No separate
`CLAUDE.md` or `AGENTS.md` files exist; treat this document as the
single source of truth.

- **Repository:** `Malte-Dzierzon/shoya` (local: `/home/xealom/Projects/shoya`, `main`)
- **Stack:** Rust core fork of `altqx/shoya` (`Apache-2.0`); one static
  binary (Ratatui TUI), a Streamlit dashboard in `web_ui/`; no SQLite.

## 1. End-to-end architecture & pipeline contracts

`shoya` translates chapters (source language auto-detected at import —
`SourceLanguage::detect` covers Japanese/Korean/Chinese/German/English/
Thai/Arabic/Hebrew/Hindi, `auto` otherwise, `src/model/settings.rs`) into
a per-project target language (German default; the UI cycle walks the
dedicated-profile languages `de → en → fr → ja → zh → ko → th` in that
order, `TargetLanguage::cycled`; any other/generic code — e.g. `es` —
via project/config data on the generic profile)
via a nested volume → chapter → chunk,
KV-cache-aligned pipeline over OpenAI-compatible APIs:

```text
Per volume (run_pipeline, src/agents/pipeline.rs): volume bible
  (best-effort, no-op < 2 chapters) → optional prepass (default off)
Per chapter (process_chapter, src/agents/pipeline/flow/chapter.rs):
  chunking → resume scan (hash-verified) → presync (single-shot JSON,
  only with remaining work) → snapshot (Arc, once per chapter)
Per chunk: translation (TM replay or streamed call; pool default /
  serial reviewer loop in always|selective) → deterministic guard →
  pool: 1 repair | serial: reviewer loop → ordered commit
Post-chapter passes (curator / coherence / style refine) beside the flow.
Export is an on-demand user action (export_volume), not a pipeline stage.
```

Input formats: `EPUB / DOCX / PDF / MD` (`SUPPORTED_IMPORT_EXTS`,
`document_import.rs`).

### Verified subsystem behavior

1. **Chunking:** short chapters stay one chunk; longer ones cut on
   paragraph boundaries. There are no overlap tails on `Chunk`
   (`src/agents/context/chunk.rs`: index/text/est_tokens/start only); the
   read-only source window (`prev_source_tail` / `next_source_head`) is
   built per attempt from neighbouring chunks
   (`source_window_at`, `src/agents/context/continuity.rs`), is context
   only (never translated), and drops the previous tail at
   structural/narrative breaks.
2. **Volume memory (`src/workspace/domain/volume_bible.rs`):** `digests.json` resume cache → `VOLUME_BIBLE.md`
   (40-line cap, atomic write), pinned in static `system` prefix.
3. **Presync & lexicon:** stopword prefilter, `>= 2×` sentence-start
   exception, speech verbs; presync itself is one single-shot strict-JSON
   call under `cfg.timeout()` (configured request timeout, default 120 s —
   no 45 s cap, no tool rounds; 0 calls when the prefilter finds every
   name already indexed; the ≤2 tool-round cap belongs to the per-chunk
   metadata turn); given name always
   in `Aliases:`; `(source, persona)` isolation; conflict guard for
   `Protected: yes`; best-effort sync on light `NeedsReview`.
4. **Workers & wire (`agents/runtime/aimd.rs`, `llm/client.rs`):** AIMD starts
   at max slots, +1/clean chunk, halve on 429/StreamStall (floor 1).
   At `Effort::Off` thinking params are *omitted* (never `"none"`
   placeholders) with 400-minimal-payload fallback; adaptive
   `max_tokens`; idle watchdog only, no total SSE timeout.
5. **Guard & repair/review (`src/agents/guard/audit.rs`):** `audit_translation_mechanical`
   <1 ms (stems, `Protected: yes`, persona scope, profile register,
   mojibake/alien-glyph, parity).
   Modes diverge after the guard: pool (`guard-fallback`) repairs once —
   all findings pointing at one paragraph → span repair
   (`span_repair_target`/`splice_span_repair` via optional
   `ModelSet.repair`, rest byte-identical); ambiguous/wide errors →
   full-draft repair, else `NeedsReview` + sidecar JSON, and never calls
   the reviewer. Serial (`always`/`selective`) has no repair-slot call:
   guard findings go into the reviewer loop and commit requires reviewer
   approval **and** empty findings (≤ `max_attempts`, default 2).
6. **Commit:** `BTreeMap` flushes contiguous `0..N` chunks
   atomically (`temp → flush → rename`); approved text appends app-side
   with no model call — the per-chunk metadata turn runs only when
   presync did not sync or the translator reported discoveries (≤2
   rounds, best-effort, never rolls back an approved chunk).
   `maybe_refine_style` every 6 chapters (skip if `STYLE.md` ≥45
   lines). Export is on-demand, not a pipeline stage: on export, EPUB
   Path A clones `Vol_NN/original.epub` (`„…"`, title/TOC sync, legacy
   relink, bilingual toggle in Settings).

## 2. Hard rules (when → do → avoid → verify)

### 2.1 Compatibility & naming

- **When:** `Cargo.toml`, config paths, metadata parsers, scaffolding.
- **Do:** keep binary/crate name **`shoya`**, runtime dir
  `~/.config/honya/`, block tags `<!-- honya:data … honya:data -->`.
- **Avoid:** renaming `honya` runtime paths/tags (breaks workspaces,
  keys, crash checkpoints).
- **Verify:** `config_dir` → `~/.config/honya` (XDG-aware);
  existing `PROJECT.md`/`GLOSSARY.md` still parse.

### 2.2 Module size (≤ 700 pure LOC)

- **When:** new `.rs` files or touching an oversize file. Real
  >700-pure-LOC list (item-62 area audits, updated after wave-4 splits
  2026-12-17; counts per file):
  `[MONOLITH]` `app/mod.rs` 3.163, `app/overlay/{mod,state,render}.rs`
  1.731/1.573/1.443, `app/screens/{translate,reader,lexicon,project}.rs`
  1.489/1.485/1.398/1.224, `ui/markdown.rs` 834; `agents/pipeline/worker.rs`
  717 (8 over the worker's own count — watchlist, no clean seam yet);
  `llm/client/openrouter.rs` 728. (Refine-TUI inkl. `app/refine/tests.rs`
  1.199 in Welle-5-Cleanup entfernt.) Split in wave 4 (all ≤700 now): `agents/pipeline/flow.rs` →
  `flow/{mod,volume,chapter}.rs` (6/649/593), `llm/translation_memory.rs`
  → `translation_memory/{mod,types,keys,fuzzy,store,persist}.rs` (max 200),
  `llm/models.rs` → `models/{mod,catalog,cache,fetch,parse}.rs` (max 235),
  `tests_e2e.rs` → `tests_e2e/` (max `recovery.rs` 553).
- **Corrections to earlier editions:** `agents/pipeline.rs` is 497 pure
  with real logic (`RunControl`, `ChapterQueue`, `PipelineCtx`), not a
  thin facade; `agents/guard/audit/rules.rs` is 655 and therefore below
  the limit (watchlist: growth stops).
- **Thin facades:** `agents/refine.rs`, `app/refine.rs`, `model.rs`,
  `llm/client.rs` (+`client/tests_wire.rs`), `agents/lexicon/{prompts,
  tools}.rs`, `export/epub/mod.rs`, `epub/parse/segment/mod.rs`,
  `epub/transform/patch/mod.rs`, `ingest/cleanse/mod.rs`,
  `workspace/io/translation/mod.rs` and `workspace/domain/characters.rs`.
- **Do:** new files ≤700 pure lines (no comments/blanks/tests);
  extract submodules first (e.g. `agents/pipeline/{presync,worker,
  commit,repair,style_refine}.rs`).
- **Avoid:** growing monoliths; mistaking test-heavy files for prod
  monoliths.
- **Verify:** count pure non-test lines on touched files pre-commit.

### 2.3 Crash safety, async & streams

- **When:** persisting files, writing `async` tasks, touching SSE.
- **Do:** every persistent write atomically (`temp → flush →
  rename`); clean `Result` propagation; idle watchdogs only;
  per-chunk isolation with jittered backoff.
- **Avoid:** `.unwrap()`/`.expect()` in prod; `std::sync::Mutex`
  across `.await`; total SSE timeouts; aborting healthy siblings.
- **Verify:** `cargo clippy --all-targets --locked -- -D warnings`
  is clean.

### 2.4 KV-cache, neutrality & secrets

- **When:** prompts, templates, tests, config handling.
- **Do:** static `STYLE.md`+bible first in `system`; Term-Map +
  continuity + chunk last in `user`. Book assets only in
  `templates/`. Sandbox config paths in tests.
- **Avoid:** dynamic text in `system`; lore names in `src/`;
  committing keys, tokens, fixtures, `~/.config/honya/`.
- **Verify:** `git status`/`git diff` show no secrets or lore.

## 3. Navigation map (load only what the task needs)

| Domain | Files | Symbols |
|---|---|---|
| Pipeline/repair | `agents/pipeline.rs` (497 pure: `RunControl`, `ChapterQueue`, `PipelineCtx`) + `agents/pipeline/{presync,presync_structured,curator,watchdog,lookahead,attempt,review,commit,commit/{flush,hash},pool,worker,repair,style_refine,risk,prescreen,snapshot,telemetry}.rs` (`presync.rs` Tool-Loop-Fallback → structured-only, entfernt in Welle 2a nach Q4), `agents/pipeline/flow/{mod,volume,chapter}.rs`, `agents/runtime/aimd.rs`, `agents/context/chunk.rs` (+`chunk/`; kanonisch `agents::context::chunk`, `agents::chunk` ist nur Compat-Re-Export in `agents/mod.rs`), `agents/context/prepass.rs` | `run_pipeline`, `run_project_pipeline`, `run_chapter_presync`, `run_structured_presync`, `spawn_curator`, `join_and_apply_curator`, `maybe_refine_style`, `span_repair_target`, `splice_span_repair`, `AimdConcurrency`, `chunk_chapter`, `prescreen_review`, `assess_review_risk`, `process_chapter_parallel`, `commit_parallel_chunk` |
| Audit/prompts/tools | `agents/guard/audit.rs` (facade) + `agents/guard/audit/{span,rules,normalize}.rs`, `agents/guard/{eval,reviewer}.rs`, `agents/lexicon/{prompts,tools}.rs` (facades) + `agents/lexicon/prompts/{align,entity,scope,language}.rs` + `agents/lexicon/tools/{ctx,lookup,schema}.rs` + `agents/lexicon/{lore_curator,worker,entity_candidates,memory_model}.rs`, `agents/language.rs` (+`language/ui/{en,de,th}.json`), `agents/runtime/translator.rs` (SystemOne-Pfade `guard/{review_gate,audit_judge}.rs`, `lexicon/{entity_align,reference_scope}.rs` entfernt in Welle 2a nach Q2) | `audit_translation_mechanical`, `SpanViolation.p_idx`, `build_orchestrator_metadata_msg`, `build_span_repair_user_for_draft`, `upsert_character`, `upsert_term`, `apply_curator_delta`, `spawn_curate_join_handle`, `GlossaryWorker`, `GLOSSARY_QUEUE_CAP`, `collect`/`EvalSummary`, `translate_chunk_streaming_cached` |
| Refine agent | `agents/refine.rs` (facade) + `agents/refine/{session,turns,subagent,tools,tools_chapter,executor,schema,prompts,diff,tool_args}.rs`, `agents/runtime/subagent.rs` (Rollen/Capability-Gates) | `RefineCtx`, `RefineInteract`, `ApprovalMode`, `refine_tools_vec`, `SubagentRole`, `MAX_LIVE_SUBAGENTS` |

| LLM/telemetry | `llm/client.rs` (facade) + `llm/client/{retry,wire_flags,sse,client_set,openrouter,rate_limit,rate_source}.rs` + `llm/client/tests.rs` + `llm/client/tests_wire.rs` (facade) + `llm/client/tests_wire/{policy,replay}.rs`, `llm/models/` + `llm/{metering,structured,tool_loop}.rs`, `llm/providers/{google,mock}.rs` (`llm/decisions.rs`: SystemOne-Transport, entfernt in Welle 2a nach Q2; `llm/egress/**`: entfernt in Welle 2a nach Q3) | `ClientConfig::for_endpoint`, `RetryPolicy`, `Effort::Off`, `parse_limit_source`, `route_for`, `FailoverClient` |
| Translation memory | `llm/translation_memory/` + `agents/runtime/translator.rs` (`translate_chunk_streaming_cached`) | `TranslationMemory::{for_project,get,store,store_with_source,suggest,flush}`, `tm_key`, `context_version` (`translation-memory.json` v2: payloads + normalized source/context metadata for suggestion-only fuzzy search — `get()` stays the only replay path, `suggest()` candidates (same `context_version` only, conservative trigram+edit gates, scan-budget cap 256 scored/query) ride as reference in the user context, never auto-hit; **fuzzy default OFF** since W2-TM audit (206 queries/0 useful; per-chunk `context_version` windows share no candidate pool) — opt-in via `SHOYA_TM_FUZZY=1`/`--tm-fuzzy`; v1 files load exact-only; 0600, TM default ON; `--no-translation-memory`/`SHOYA_NO_TRANSLATION_MEMORY=1` off; feedback retries bypass exact+fuzzy) |
| Debug monitor | `debug/{bus,calls,events,writer,feed,keys,monitor,session,wire,sink}.rs` (+`debug/mod.rs` facade) (`sha debug` → sha here + monitor in 2nd terminal, file-backed bus, no sockets; kuratierter Bus + HTTP-Wire-Log (`wire.rs`), ein Datei-Sink (`sink.rs`), ein Gate `debug::enabled()`) | `Recorder::global`, `DebugScope`, `DebugClient`, `record_app_event`, `record_tm_suggestions`, `DebugRecord::TmSuggestions` (scores/counts only), `run_debug_monitor`, `FeedTail`, `debug::enabled()`, session `session-<ts>-pid<PID>.log` in project dir (keep 20), `debug-bus.jsonl` + `debug-snapshot.json` (0600, 5 MiB rotation, `SHOYA_DEBUG=0` off; `HONYA_DEBUG` deprecated) |
| Domain/config | `model.rs` (facade) + `model/{project,models,settings,config,types,events,memory}.rs`, `config.rs`, `main.rs` | `ModelSet` (orchestrator/translator/repair?/reviewer/refine/curator?), `curator_or_orchestrator`, `AppConfig`, `AppEvent`, `TargetLanguage`, `SourceLanguage`, `resolve_opencode_key`, `live_opencode_key` |
| Ops/launcher | `ops.rs` (facade) + `ops/{doctor,update,install_launcher}.rs`, `sha` (launcher script, `WEB_FILES` list) | `doctor`, `update`, `install-launcher`, `WEB_FILES`↔`web_ui/` parity (M4) |
| Workspace | `workspace/{mod,io,domain}.rs` (`mod.rs`: Pfad-Resolver + `slugify`; `io`/`domain` Modulwurzeln), `workspace/domain/{volume_bible,glossary(+glossary/),characters(+characters/),kana,style,volume,consistency,lexicon_lock}.rs`, `workspace/io/{translation(+translation/{body,io,markers}.rs),scan,scaffold,session,sample,backlog,data_block,refine_session}.rs`, `workspace/io/consistency_scan/{mod,project,scan}.rs` (`shoya consistency-scan`), `fs.rs` | `read_body`, `BLOCK_OPEN/CLOSE`, `(source, persona)`, `Protected: yes` guard, `review-reasons-{ch:02}.json` |

| EPUB/import/export | `epub/{mod,parse,transform}.rs`, `export/{epub(+epub/{assets,render,xhtml}.rs),book,markdown,html,docx,blocks}.rs`, `export/tests.rs`, `epub/parse/{import,extract,opf,toc,segment(+segment/{split,toc_class}.rs),media,paths}.rs`, `epub/transform/{patch(+patch/{inline,title}.rs),relink(+relink/)}.rs` (LLM-Spine-Judge `transform/judge.rs` entfernt in Welle 2a nach Q2; die `segment`-Heuristik entscheidet die Spine), `ingest/{document_import,cleanse(+cleanse/{gaiji,markdown,ruby,sanitize}.rs)}.rs` (kanonisch `crate::cleanse` per Re-Export in `lib.rs`; `crate::ingest::cleanse` ist der Modulpfad dahinter) | `EpubOptions{bilingual}`, Path A, `EpubPath::{OriginalClone,FallbackBuilder}` (Path B = Legacy-Fallback, Entfernung offener Owner-Entscheid), `is_supported_import_path`, `split_markdown_chapters`, `parse_blocks` |
| TUI | `app/mod.rs` (App-Kern: Events/Render) + `app/screens/{shelf,project,projects,reader,translate,translate_batch,translation,lexicon,lexicon_defs}.rs`, `app/input/{action_table,actions,bindings,keys}.rs`, `app/flows/{import_flow,progress,qa,settings_defs}.rs`, `app/tests/`, `app/overlay/{mod,state,render,model_picker}.rs`, `app/refine.rs` (Scope-Parser-Helfer für `agents/refine`; Refine-TUI-Tab entfernt), `ui/{chrome,clipboard,diff,glyphs,glyphs_nerd,input,layout,markdown,mouse,text,widgets}.rs` (+`ui/kit/`), Streamlit dashboard in `web_ui/{app,components,views}/` | `SField`, `settings_toggle`, `save_action`, `cfg.bilingual_epub` (SystemOne-/Egress-Settings entfernt in Welle 2a nach Q2/Q3) |
| Theme | `theme/{mod,color,quantize}.rs` | `Theme`/`Base`, `ThemeId::build`, `ALL_THEMES`, `panel_block`, WCAG contrast, RGB→ANSI quantization |
| Root/headless | `lib.rs` (module list + compatibility re-exports), `headless.rs`, `lockfile.rs` (`.honya.lock`), `tests_e2e/` (test-only) | `build_clients`, headless run/import/export, PID lock, 40+ integration tests |

Layout: root `PROJECT/STYLE(≤45)/GLOSSARY/CHARACTERS.md`, `images/`;
`Vol_NN/`: `VOLUME.md`, `VOLUME_BIBLE.md`(≤40), `digests.json`,
`original.epub`, `raw/ch_*.md`, `translated/`, `review-reasons-*.json`.
Runtime `~/.config/honya/`: `config.json`, `opencode.key`, `debug.log`
(all 0600). Key chain: `HONYA_OPENCODE_API_KEY`/`OPENCODE_API_KEY` →
`config.json` → `opencode.key`.

## 4. Change recipes

- **Config/settings field:** `model.rs` (`AppConfig`, serde default)
  → `config.rs` load/save → `settings_defs.rs` (`SField`+`Group`) →
  `overlay/state.rs` (`settings_toggle`, `save_action`) →
  `overlay/mod.rs` → round-trip + legacy-deser test.
- **Deterministic guard:** `audit.rs` (`audit_translation_mechanical`)
  → `SpanViolation{p_idx}` (0-based) for single-paragraph splice →
  positive + false-positive tests.
- **AppEvent:** `model.rs` variant → `pipeline.rs` (`ctx.tx.send`) →
  handle in `app/mod.rs`.
- **Live diagnosis:** `~/.config/honya/debug.log` (TTFT vs reasoning,
  429/stall, AIMD slots, guard, repair) + sidecar
  `review-reasons-{ch:02}.json`.

## 5. Workflow & mandatory gates

1. Scope via §3 first; big refactors → 2–3 parallel read-only
   explorer sub-agents on exact symbols (role gates:
   `agents/subagent.rs`).
2. Incremental passes with `cargo check`; unit/integration test per
   new branch.
3. Gate (zero exceptions):
   `cargo test --all-targets --locked && cargo clippy
   --all-targets --locked -- -D warnings && cargo build
   --release --locked`
   (+ optional `cargo test -- --ignored` with `SHOYA_LIVE_SHELF`,
   key via `live_opencode_key()`).

Hooks enforce the gate per worktree: `sh .githooks/install.sh` once per
checkout sets `core.hooksPath=.githooks` (pre-commit: `rustfmt --check`
on staged Rust files; pre-push: the full gate above). Bypass for one
command: `SHOYA_SKIP_HOOKS=1 git ...`.
[slim: 1.8 KB of this argument elided]