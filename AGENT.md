# AGENT.md — `shoya` Engineering Handbook

Authoritative project contract and architectural reference for all LLM
coding agents and sub-agents working in this repository. No separate
`CLAUDE.md` or `AGENTS.md` files exist; treat this document as the
single source of truth.

- **Repository:** `Malte-Dzierzon/shoya` (local: `~/honya-de`, `main`)
- **Stack:** pure-Rust fork of `altqx/honya` (`Apache-2.0`); one static
  binary (Ratatui TUI, `egui` GUI, web remote); no Python, no SQLite.

## 1. End-to-end architecture & pipeline contracts

`shoya` translates English fiction/web novels into literary German
(Thai/English targets supported) via a four-stage, KV-cache-aligned
pipeline over OpenAI-compatible APIs:

```text
EPUB / DOCX / PDF / MD (SUPPORTED_IMPORT_EXTS, document_import.rs)
  ▼ 1. Chunking (agents/chunk.rs): 1 chunk for short chapters; longer
      chapters split on paragraph boundaries with overlap tails
  ▼ 2. Volume memory (workspace/volume_bible.rs): map/reduce prescan
      → Vol_NN/digests.json → VOLUME_BIBLE.md (≤ 40 lines), static in
      `system` for KV-cache reuse
  ▼ 3. ChapterPreSync (agents/pipeline.rs, agents/tools.rs): <1 ms
      prefilter; ≤ 1 bundled turn/chapter (≤ 2 rounds / 45 s cap)
  ▼ 4. Workers + guard + ordered commit: JoinSet+Semaphore+AIMD →
      audit (<1 ms) → span/full-draft repair → BTreeMap flush →
      EPUB Path-A export
```

### Verified subsystem behavior

1. **Chunking:** short chapters stay one chunk; longer ones cut on
   paragraph boundaries with `prev_source_tail` / `next_source_head`.
2. **Volume memory:** `digests.json` resume cache → `VOLUME_BIBLE.md`
   (40-line cap, atomic write), pinned in static `system` prefix.
3. **Presync & lexicon:** stopword prefilter, `>= 2×` sentence-start
   exception, speech verbs; ≤ 2 tool rounds / 45 s; given name always
   in `Aliases:`; `(source, persona)` isolation; conflict guard for
   `Protected: yes`; best-effort sync on light `NeedsReview`.
4. **Workers & wire (`agents/aimd.rs`, `llm/client.rs`):** AIMD starts
   at max slots, +1/clean chunk, halve on 429/StreamStall (floor 1).
   At `Effort::Off` thinking params are *omitted* (never `"none"`
   placeholders) with 400-minimal-payload fallback; adaptive
   `max_tokens`; idle watchdog only, no total SSE timeout.
5. **Guard & repair (`agents/audit.rs`):** `audit_translation_mechanical`
   <1 ms (stems, `Protected: yes`, persona scope, Sie/Du, parity).
   All findings pointing at one paragraph → span repair
   (`span_repair_target`/`splice_span_repair` via optional
   `ModelSet.repair`, rest byte-identical); ambiguous/wide errors →
   full-draft repair, else `NeedsReview` + sidecar JSON.
6. **Commit & export:** `BTreeMap` flushes contiguous `0..N` chunks
   atomically (`temp → flush → rename`), 0 post-chunk turns.
   `maybe_refine_style` every 6 chapters (skip if `STYLE.md` ≥45
   lines). EPUB Path A clones `Vol_NN/original.epub` (`„…"`,
   title/TOC sync, legacy relink, bilingual toggle in Settings).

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

- **When:** new `.rs` files or touching `[MONOLITH]`
  (`app/mod.rs`, `app/overlay/*`, `gui/views/screens.rs`, `tests_e2e.rs` —
  `agents/pipeline.rs`, `agents/refine.rs`, `app/refine.rs`, `model.rs`
  and `llm/client.rs` are thin facades since the 2026-12 modular
  refactoring, see `docs/refactor-plan.md`).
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
| Pipeline/repair | `agents/pipeline.rs` (facade) + `agents/pipeline/{presync,watchdog,lookahead,attempt,review,flow,commit,pool,worker,repair,style_refine}.rs`, `agents/runtime/aimd.rs`, `agents/context/chunk.rs` (+`chunk/`), `agents/guard/review_gate.rs`, `agents/context/prepass.rs`, `agents/runtime/subagent.rs` | `run_pipeline`, `run_project_pipeline`, `run_chapter_presync`, `maybe_refine_style`, `span_repair_target`, `splice_span_repair`, `AimdConcurrency`, `chunk_chapter` |
| Audit/prompts/tools | `agents/guard/audit.rs` (facade) + `agents/guard/audit/{span,rules}.rs`, `agents/lexicon/{prompts,tools}.rs`, `agents/runtime/translator.rs`, `agents/guard/reviewer.rs` | `audit_translation_mechanical`, `SpanViolation.p_idx`, `build_orchestrator_metadata_msg`, `build_span_repair_user_for_draft`, `upsert_character`, `upsert_term` |
| Refine agent | `agents/refine.rs` (facade) + `agents/refine/{session,turns,subagent,tools,executor,schema,prompts,diff,tool_args}.rs` | `RefineCtx`, `RefineInteract`, `ApprovalMode`, `refine_tools_vec` |

| LLM/telemetry | `llm/client.rs` (facade) + `llm/client/{retry,wire_flags,sse}.rs`, `llm/debug_log.rs`, `llm/providers/{google,codex,mock}.rs`, `llm/{structured,tool_loop,decisions}.rs` | `ClientConfig::for_endpoint`, `RetryPolicy`, `Effort::Off`, `debug.log` (0600, 5 MiB rotation, `HONYA_DEBUG=0` off) |
| Domain/config | `model.rs` (facade) + `model/{project,models,settings,config,types,events}.rs`, `config.rs`, `main.rs` | `ModelSet` (orchestrator/translator/repair?/reviewer/refine), `AppConfig`, `AppEvent`, `TargetLanguage`, `SourceLanguage`, `resolve_opencode_key`, `live_opencode_key` |
| Workspace | `workspace/domain/{volume_bible,glossary(+glossary/),characters,kana,style,volume,consistency,data_block}.rs`, `workspace/io/{translation,scan,scaffold,session,sample,backlog,refine_session}.rs` | `read_body`, `BLOCK_OPEN/CLOSE`, `(source, persona)`, `Protected: yes` guard, `review-reasons-{ch:02}.json` |

| EPUB/import/export | `export/{epub,book,markdown,html}.rs`, `epub/parse/{import,extract,opf,toc,segment,media,paths}.rs`, `epub/transform/{patch,judge,relink(+relink/)}.rs`, `ingest/{document_import,cleanse}.rs` | `EpubOptions{bilingual}`, Path A, `is_supported_import_path`, `split_markdown_chapters` |
| TUI/GUI/remote | `app/mod.rs` (App-Kern: Events/Render) + `app/screens/{shelf,project,projects,reader,translate,translate_batch,translation,lexicon,lexicon_defs,refine_blocks}.rs`, `app/input/{action_table,actions,bindings,keys}.rs`, `app/flows/{import_flow,progress,qa,settings_defs}.rs`, `app/tests/`, `app/overlay/{mod,state,render}.rs`, `app/refine.rs` (facade) + `app/refine/{screen,scope,session_ui,input,popup,transcript,chrome,panels,picker}.rs`, `gui/views/{screens,overlays,settings,inspector,lexicon_form,drawer,tree,tabs}.rs`, `gui/kit/{shell,widgets,markdown,fonts,theme_map,focus,keys,commands}.rs`, `remote/{auth,protocol,relay}.rs` | `SField`, `settings_toggle`, `save_action`, `cfg.bilingual_epub` |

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
  handle in `app/mod.rs` + `gui/screens.rs` + `remote/protocol.rs`.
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
[slim: 1.8 KB of this argument elided]