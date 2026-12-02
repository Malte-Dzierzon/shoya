# AGENT.md — shoya developer handbook

Sole entry point and binding full reference for every future agent and
sub-agent run in this repo. No other skill files exist. Follow this file.

Repo: `Malte-Dzierzon/shoya` (working copy: `~/honya-de`, branch `main`).
Fork of `altqx/honya`, Apache-2.0. Pure Rust, no Python, no SQLite.

```text
EPUB → chunk → [ChapterPreSync] → translate → guard → (repair) → commit → export
        1 chunk   once/chapter    JoinSet+Semaphore  <1 ms      ordered 0..N
        short     ≤2 rounds/45s   AIMD-limited       audit.rs   atomic flush
```

---

## 1. Repo identity & end-to-end architecture

`shoya` translates English web-novel chapters into German (Thai/English
targets supported) via Orchestrator · Translator · Reviewer plus optional
asymmetric repair (`ModelSet.repair`), over an OpenAI-compatible API.
Verified behavior only:

1. **Chunking** (`src/agents/chunk.rs`): short chapters stay one chunk;
   longer ones cut with `prev_source_tail` / `next_source_head` overlap.
2. **Memory** (`src/workspace/volume_bible.rs`): map/reduce prescan →
   `Vol_NN/digests.json` → `Vol_NN/VOLUME_BIBLE.md` (40-line cap, atomic
   write, static `system` content inside the KV-cache prefix).
3. **ChapterPreSync** (`src/agents/pipeline.rs`, `src/agents/tools.rs`):
   stopword prefilter, `>= 2×` sentence-start exception, speech-verb
   detection; one bundled turn/chapter (presync ≤2 rounds/45 s, then
   abort); given name always in `aliases`; conflict guard; best-effort
   sync even on light `NeedsReview`.
4. **Workers & wire** (`src/llm/client.rs`): `JoinSet`+`Semaphore`, AIMD
   (slots start at max, +1/clean, halve on pressure, floor 1, 429/
   StreamStall); KV-cache prefix static in `system`,
   Mandatory Term-Map + chunk last in `user`; zero thinking flags at
   `Effort::Off`; adaptive `max_tokens`; split HTTP client, idle
   watchdog only, no total timeout on SSE.
5. **Guard & repair** (`src/agents/audit.rs`): `audit_translation_mechanical`
   <1 ms, German-stem guard, `Protected: yes`, `(source, persona)` split,
   Sie/Du dialog guard, paragraph parity; narrow violations →
   span repair (`span_repair_target`/`splice_span_repair`,
   `src/agents/pipeline.rs:10442/10558`), wide errors → full-draft
   repair via `ModelSet.repair`, else `NeedsReview` + sidecar
   (`Vol_NN/review-reasons-{ch:02}.json`).
6. **Commit & export**: `BTreeMap` ordered commit, atomic
   `temp → flush → rename`, 0 orchestrator calls at commit;
   `maybe_refine_style` (`src/agents/pipeline.rs:1378`) every 6 chapters,
   skip if `STYLE.md` ≥45 lines; Path-A EPUB clone
   (`src/export/epub.rs`, legacy relink, `„…"`, bilingual toggle).

## 2. File & symbol map (`wc -l` totals; >700 = monolith, do not grow)

| File (lines) | Owns | Entry points |
|---|---|---|
| `src/agents/pipeline.rs` (11486) | Runs, workers, commit, presync, style refine | `run_pipeline:909`, `run_project_pipeline:935`, `process_chapter_parallel:11375`, `run_chapter_presync:4151`, `run_orchestrator_metadata_turn:4363`, `maybe_refine_style:1378`, `span_repair_target:10442`, `splice_span_repair:10558` |
| `src/agents/chunk.rs` (866) | Anti-frag chunking | overlap fields `prev_source_tail` / `next_source_head` |
| `src/agents/audit.rs` (2613) | Mechanical guard | `audit_translation_mechanical:90`, `SpanViolation.p_idx` |
| `src/agents/prompts.rs` (1146) | Prompt builders | `build_orchestrator_metadata_msg:693`, `build_span_repair_user_for_draft`, `ORCHESTRATOR_SYSTEM*` (genre-neutral!) |
| `src/agents/tools.rs` (1267) | Orchestrator tools | `upsert_character` (+`aliases` = given name), `upsert_term` |
| `src/agents/translator.rs` (618) | Translator call + salvage | translator prompt, truncation parsing |
| `src/agents/reviewer.rs` (78) | Reviewer call | verdict + feedback retry loop driver (in pipeline) |
| `src/agents/review_gate.rs` (597) | System One (Jev) gate | defer-to-LLM on uncertainty; saves calls, never blocks |
| `src/agents/prepass.rs` (525) | Volume pre-extract | per-volume pass before chapters |
| `src/agents/aimd.rs` (116) | Concurrency limiter | `on_clean_chunk`, `on_pressure:49` (halve, floor 1) |
| `src/agents/subagent.rs` | Delegation roles | capability gates for child sessions |
| `src/agents/refine.rs` (6281) | Agent-side chapter edit loop | approval diff, English-target mode |
| `src/agents/tokenize.rs` (37), `continuity.rs` (509), `coherence.rs` (119), `entity_align.rs`, `reference_scope.rs`, `synopsis.rs` (164) | Pipeline helpers | continuity sentences, coherence, entity alignment |
| `src/llm/client.rs` (2858) | SSE client | `ClientConfig::for_endpoint`, `RetryPolicy`, `Effort::Off`, TTFT/reasoning split `:1057`, 400-minimal-retry |
| `src/llm/debug_log.rs` (196) | Wire log | `<config dir>/debug.log`, 0600, 5 MiB rotation, `HONYA_DEBUG=0` off |
| `src/llm/mock.rs` (117), `structured.rs` (752), `google.rs` (867), `codex.rs` (599), `decisions.rs` (657), `mod.rs` (513), `tool_loop.rs` (203) | Transports | per-provider clients, tool loop, typed outputs |

| `src/model.rs` (3076) | All types | `ModelSet:507` (orchestrator/translator/repair/reviewer/refine + effort), `AppConfig:1169`, `AppEvent:1970`, `TargetLanguage:1035`, `SourceLanguage:1074`, `ReviewMode`, `OrchestratorMode` (ChapterPreSync default) |
| `src/config.rs` (637) | Config + keys | `config_dir:16` (XDG/`~/.config/honya`), `save:82` (0600), `resolve_opencode_key:156` (env→config→file), `live_opencode_key:248`, `HONYA_OPENCODE_API_KEY`/`OPENCODE_API_KEY:265` |
| `src/main.rs` | CLI | `update`/`version`/`help`/`doctor`, `--version`, `--help`, `--gui`/`-g`, `--remote`, `HONYA_GUI`/`HONYA_REMOTE` |
| `src/workspace/volume_bible.rs` (440) | Bible prescan | 40-line cap `:62`, atomic write `:66` |
| `src/workspace/volume.rs` | Volume meta | `VOLUME.md` read/render, `ws.vol_dir` paths |
| `src/workspace/glossary.rs` (1171) | Glossary | compound-key guard, `(source, persona)` lookup |
| `src/workspace/characters.rs` (1844) | Characters | upsert/merge, `Aliases:` read/write |
| `src/workspace/translation.rs` (929) | Chapter state | translated read, `review-reasons-{ch:02}.json:145` |
| `src/workspace/data_block.rs` (257) | Metadata blocks | `BLOCK_OPEN:13` / `BLOCK_CLOSE:14` (`honya:data`) |
| `src/workspace/style.rs` (21) | Style notes | `append_note` (STYLE.md side) |
| `src/workspace/scan.rs` (547), `scaffold.rs` (760), `session.rs` (643), `backlog.rs` (75), `consistency.rs` (171), `kana.rs` (172), `sample.rs`, `mod.rs` (125) | Project IO | `raw/`+`translated/` creation, volume scan, session/backlog |

| `src/app/mod.rs` (8770) | TUI root | event loop, `cfg.bilingual_epub:5278`, export wiring `:3548/3580` |
| `src/app/translate.rs` (2000) | Translate screen | chunk queue, worker status, AIMD/slot surfacing |
| `src/app/reader.rs` (2012) | Reader screen | review markers, paragraph navigation |
| `src/app/lexicon.rs` (1961) + `lexicon_defs.rs` (616) | Lexicon screen | glossary/character editing |
| `src/app/project.rs` (1797) | Project screen | volume/chapter selection |
| `src/app/shelf.rs` (832) | Shelf screen | project list, rescan |
| `src/app/refine.rs` (4842) | Refine UI | `refine_blocks.rs` (650), approval flow |
| `src/app/overlay/mod.rs` (3600) + `overlay/state.rs` (2287) + `overlay/render.rs` (1659) | Settings overlay | `SField` decl, `settings_toggle:873`, `save_action:1748` (state.rs) |
| `src/app/settings_defs.rs` (732) | Settings schema | groups Agents/Providers/Pipeline/Appearance/Account, `BilingualEpub` |
| `src/app/qa.rs` (223) | QA helpers | pre-commit style checks |
| `src/export/epub.rs` (881) | EPUB export | `EpubOptions.bilingual:82-86`, Path A clone, telemetry |
| `src/export/book.rs` (239), `markdown.rs` (100), `html.rs` (163) | Other exports | merged Markdown/HTML/DOCX assembly |
| `src/epub/patch.rs` (826), `relink.rs` (+`relink/tests.rs` 265), `opf.rs`, `toc.rs`, `segment.rs` (726), `judge.rs`, `extract.rs` (138), `import.rs` (168), `media.rs`, `paths.rs` (150), `mod.rs` (173) | EPUB import | Path A original clone, spine order, illustrations, legacy relink |
| `src/document_import.rs` (715) | Import entry | `is_supported_import_path:43`, `split_markdown_chapters:232` |
| `src/cleanse.rs` (938) | HTML→Markdown | spine-order cleanse rules |
| `src/gui/screens.rs` (2281), `overlays.rs` (1561), `mod.rs` (1078), `inspector.rs` (643), `commands.rs` (237), `shell.rs` (263), `focus.rs` (198), `fonts.rs` (158), `widgets.rs` (59) | Native GUI | egui desktop, same pipeline underneath |
| `src/remote/auth.rs` (264), `mod.rs` (182), `protocol.rs`, `relay.rs` (193) | Web remote | GitHub linking, event mirror (`AppEvent`), relay |
| `src/update.rs` (845), `doctor.rs`, `error.rs` (13), `theme/*`, `ui/*` | Ops + kits | self-update, diagnostics, render kits |

## 3. Data formats, workspace layout & runtime paths

Project root: `PROJECT.md`, `CHARACTERS.md`, `GLOSSARY.md`, `STYLE.md`,
`images/`. Per volume `Vol_NN/`: `VOLUME.md`, `VOLUME_BIBLE.md`,
`digests.json`, `raw/ch_*.md`, `translated/`, `review-reasons-*.json`,
`original.epub` (absent for pre-restructure projects; `src/workspace/scan.rs:170`).

- Metadata files carry body + `<!-- honya:data … honya:data -->` JSON
  (`src/workspace/data_block.rs:13-14`); read body via `read_body`, never
  hand-parse. Human body stays editable (Enter-guard,
  `src/workspace/volume.rs:106`).
- Glossary rows: `(source, persona)` keys, `Protected: yes` hard locks;
  characters: `Aliases:` (bare given name mandatory), `Register: Du|Sie`.
- Runtime (never in repo): `~/.config/honya/config.json` (XDG-aware,
  0600), `~/.config/honya/opencode.key` (one line, `install -m 600`),
  `~/.config/honya/debug.log` (append-only, 0600, 5 MiB rotation,
  `HONYA_DEBUG=0` disables). Key chain:
  `HONYA_OPENCODE_API_KEY`/`OPENCODE_API_KEY` → `config.json`
  (`opencode_api_key`) → `opencode.key`; tests redirect to a sandbox
  (never touch the real config); ignored live tests use
  `live_opencode_key()` + `SHOYA_LIVE_SHELF`.

## 4. Hard Rust & architecture rules

1. **600–700-line limit (pure code, no comments/blanks/tests):** new
   `.rs` files stay ≤700; beyond that split first (e.g.
   `src/agents/pipeline/` → `presync.rs`, `worker.rs`, `commit.rs`,
   `repair.rs`, `style_refine.rs`). Monoliths
   (`pipeline.rs`, `app/mod.rs`, `agents/refine.rs`, `app/refine.rs`,
   `overlay/*`, `tests_e2e.rs`, `model.rs`, `client.rs`, `audit.rs`)
   must not grow; split on touch.
2. **Crash & concurrency:** every persistent write
   (`translated/`, `*.md`, `config.json`, `review-reasons-*.json`)
   atomic via `temp → flush → rename`. No `.unwrap()`/`.expect()` in
   prod paths; no `std::sync::Mutex` guards across `.await`; no total
   timeout on SSE streams (idle watchdog only).
3. **KV-cache & domain:** static `STYLE.md` + `VOLUME_BIBLE.md` first in
   `system`; Mandatory Term-Map + context + source last in `user`.
   Never hardcode book names in Rust (only `templates/`). Never commit
   keys, tokens, or personal paths; `~/.config/honya/` stays local.

## 5. Recipes (“where do I touch?”)

- **New config/settings field:** `model.rs` (`AppConfig`, `#[serde(default)]`,
  default fn) → `config.rs` load/save → `settings_defs.rs` (`SField` +
  group) → `overlay/state.rs` (`settings_toggle`, `save_action`) →
  `overlay/mod.rs` wiring → round-trip test.
- **New deterministic guard:** `audit.rs` (`audit_translation_mechanical`),
  return the paragraph index as `p_idx` so span repair
  (`span_repair_target`/`splice_span_repair`, pipeline) can splice
  exactly that paragraph; add a unit test per new branch.
- **New `AppEvent`:** variant in `model.rs:1970`, emit via `ctx.tx.send`
  in `pipeline.rs`, handle in TUI (`app/mod.rs`), GUI (`gui/screens.rs`),
  remote (`remote/protocol.rs`).
- **Live debugging:** `~/.config/honya/debug.log` carries TTFT,
  reasoning time, 429/stall events, AIMD slots, guard findings,
  repair spans; ignored e2e (`SHOYA_LIVE_SHELF`, `live_opencode_key()`).

## 6. Workflow, sub-agents & mandatory gates

1. Read first via the §2 map; for big refactors spawn 2–3 parallel
   read-only explorer sub-agents on exact symbols (paths/lines, no
   pasted file dumps). `src/agents/subagent.rs` defines delegation
   roles (capability gates).
2. Implement in passes (outline → structure → detail); `cargo check`
   after each step; unit/integration test per new logic path.
3. Gates before every commit (no exceptions):
   `cargo test --all-targets --locked && cargo clippy --all-targets --locked -- -D warnings && cargo build --release --locked`.
   Optional live: `cargo test -- --ignored` (key via `live_opencode_key()`).
[slim: 18.0 KB of this argument elided]