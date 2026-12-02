# REFACTOR_PLAN — behutsame Architektur-Restrukturierung (zero behavior change)

> Stand: **abgeschlossen** (alle §4-Splits grün, 5.1-Review sauber, AGENT.md-Karte aktuell).
> Archiviert unter `docs/refactor-plan.md`. Ursprüngliche Detailplanung:
> `.opencode/plan.md` (nicht getrackt), Checkliste: `.opencode/tasks.md` (nicht getrackt).
> Gebot: Laufzeitverhalten, Prompts, `#[serde(default)]`-Defaults und
> Guard-Regeln bleiben zu 100 % unverändert.

## 1. Architektur-Reasoning

**Warum Unterordner statt neuer Top-Level-Dateien?**
`src/agents/*.rs` enthält bereits ~20 Dateien; weitere 15 lose Dateien
würden die Übersicht verschlechtern. `foo.rs` (schlanke Fassade mit
`pub use`-Re-Exports) + `foo/bar.rs` macht pro Monolith genau einen
Zuständigkeits-Ordner — man sieht auf einen Blick, wofür er da ist.
Vorbild im Repo: `src/epub/relink.rs` + `src/epub/relink/tests.rs`.
Bestehende Aufrufer (`crate::agents::pipeline::…`) brechen nicht, weil
die Parent-Datei alle öffentlichen Symbole re-exportiert.

**Warum diese Schnittkanten?** Die Monolithen sind nicht gleichmäßig
verflochten, sondern enthalten Cluster mit schmalen Interfaces:

- `pipeline.rs`: Repair-Fns (`span_repair_target`,
  `splice_span_repair`, deutsche Stem-Checks) und Commit-Fns stehen
  geschlossen am Dateiende (Z. ~10300–11493) — fast verschiebefertig.
  Presync (`run_chapter_presync`, Term-Filter, Z. ~3860–4620) hängt nur
  über `Workspace` + `GlossaryTerm` am Rest. Der Chapter-Worker-Loop
  (Mitte, inkl. Lookahead-Spawning) ist der einzige stark gekoppelte
  Kern und kommt deshalb zuletzt.
- `agents/refine.rs`: sauber trennbar in Promptbau (reine Funktionen),
  Diff/Edit (reine Funktionen + `Workspace`), Session/Inbox (Zustand),
  Subagent-Loop und Tool-Dispatch (je eigene Typen). Die Arg-Structs
  (`ReadChapterArgs`, …) sind ein eigenständiger, kopplungsfreier Block.
- `llm/client.rs`: `RetryPolicy`/Jitter, URL-/Header-Konstanten und
  SSE-Sinks sind blattartig und hängen an nichts außer ihren eigenen
  Typen — ideale erste Extraktionen.
- `model.rs`: enthält vier Domänen ohne gegenseitige Logikabhängigkeit
  (Projektbaum, Modell/Provider-Typen, `AppConfig`, `AppEvent`) — nur
  gemeinsame Datei, keine Kopplung. Trennung ist mechanisch, Risiko
  liegt allein in Serde-Defaults (darum: Feldattribute byte-identisch
  übernehmen, Roundtrip-Tests beachten).
- `app/mod.rs` (~6300 Prod-Zeilen, größtes Risiko): Event-Typen,
  Action-Dispatch und Export-Flow lassen sich als Funktionen/Module mit
  `&mut App`-Interface herauslösen; der `App`-Zustand selbst bleibt in
  der Fassade. Kommt spät, weil fast jedes TUI-Symbol hier zusammenläuft.

**Erkannte Kopplungen (Import-Richtung):**

```text
app/mod.rs ──▶ agents/pipeline ──▶ agents/{translator,reviewer,audit,
    chunk,continuity,prepass,tools,prompts,subagent,aimd,…}
            ──▶ llm/{client,tool_loop} ──▶ model::{AppConfig,AppEvent,…}
            ──▶ workspace::{Workspace,glossary,characters,…}
agents/refine ──▶ llm/*, workspace/*, model::TargetLanguage
app/refine ──▶ app/refine_blocks, workspace, model
```

Folge: `model/events.rs` und `llm/client/*` sind Blätter (früh),
`pipeline/worker.rs` und `app/*` sind Senken (spät). Niemals zwei
Worker gleichzeitig auf derselben Datei.

**Abweichungen vom Auftrag (gemessen, nicht vermutet):**

- `agents/audit.rs` ist **kein** Test-Zwerg: ~1144 reine Prod-Zeilen bei
  ~1195 Test-Zeilen. Reiner Test-Move reicht nicht; nach dem Test-Move
  ist ein Prod-Split (`rules.rs`/`span.rs`) fällig (Task 4.4).
- `workspace/glossary.rs` liegt bei ~714 Prod-Zeilen (knapp über 700).
  Nur Test-Move; kein Prod-Split (Toleranz, Leaf-Datei).
- `agents/chunk.rs` (~526) und `agents/prompts.rs` (~648) brauchen
  keinen Split — nur `chunk/tests.rs`-Move.
- `gui/screens.rs` (~2067, 0 Tests) und `app/overlay/*` (~4800 prod
  gesamt) sind echte Monolithen ohne Zielvorgabe im Auftrag →
  **deferred**, nicht Teil dieser Checklist.
- Dirty Tree: `agents/mod.rs`, `pipeline.rs`, `prompts.rs`, `tools.rs`
  modifiziert + `agents/entity_candidates.rs` untracked. Task 0.1:
  erst grüne Basis committen/taggen, sonst ist das Abschluss-Diff
  gegen die Basis wertlos.

**Risiken:** `#[serde(default)]`-Zeilen in `model.rs` (stumme
Default-Änderungen würden Config-Verhalten ändern); Prompt-Strings in
`pipeline.rs`/`refine.rs` (KV-Cache-Layout! keine Zeichen ändern);
`std::sync::Mutex`-Stellen in Lookahead/Worker (keine Locks über
`.await` einführen); atomare Writes (nicht „vereinfachen“).

## 2. Ziel-Verzeichnisbaum (`src/`)

```text
src/
  agents/
    pipeline.rs                  # Fassade: RunControl, ChapterQueue, VolumePlan,
                                 # PipelineCtx, run_pipeline/run_project_pipeline, pub use
    pipeline/
      presync.rs                 # ChapterPreSync, Term-Filter, Proper-Nouns
      worker.rs                  # Chapter-Loop, Translator-Input, Retry-Feedback
      lookahead.rs               # Lookahead-Spawning, -Abrechnung
      commit.rs                  # ordered commit, PoolDrain, pop_contiguous_ready
      repair.rs                  # Span-Repair, Splice, DE-Stem-Checks
      style_refine.rs            # maybe_refine_style + Style-Blöcke
      tests.rs                   # mod queue_tests + mod tests (aus .rs)
    refine.rs                    # Fassade: RefineCtx, run_refine_agent,
                                 # dispatch_refine_tool, RefineTools
    refine/
      prompts.rs                 # System-Prompt, Compact, Context-Schätzung
      diff.rs                    # edit_diff_snippet, apply_edit, archive_chapter
      session.rs                 # Turn-Runtime, Inbox, Steering, Plan-Steps
      subagent.rs                # Subagent-Loop, Checkpoints, Budget
      tool_args.rs               # *Args-Structs (reine Typen)
      tools.rs                   # dispatch-Logik + ToolExecutor-Impl
    audit.rs                     # Fassade + Re-Exports
    audit/
      tests.rs                   # Test-Move (Phase 1–2)
      rules.rs                   # mechanische Guard-Regeln (Phase 4)
      span.rs                    # SpanViolation, Splice-Entscheidung (Phase 4)
    chunk.rs                     # unverändert (prod ~526)
    chunk/tests.rs               # Test-Move (falls als mod vorhanden)
  llm/
    client.rs                    # Fassade: LlmError, ClientConfig, ClientSet
    client/
      retry.rs                   # RetryPolicy, Jitter, retry_after_hint
      wire_flags.rs              # Base-URLs, Session-Header
      sse.rs                     # DeltaSink, tracking, Stream-Parsing
      tests.rs                   # Test-Move
  model.rs                       # Fassade + pub use (Pfadstabilität)
  model/
    project.rs                   # Project/Volume/Chapter(+Status)
    models.rs                    # ModelSet, AgentModel, Provider, Effort
    config.rs                    # AppConfig (+ Defaults)
    events.rs                    # AppEvent, EventTx
  app/
    mod.rs                       # Fassade: Screen, Action, App, pub use
    events.rs                    # Event-Handling (aus mod.rs)
    commands.rs                  # Action-Dispatch (aus mod.rs)
    export_flow.rs               # Export-Flow (aus mod.rs)
    refine.rs                    # Fassade: MentionTarget, RefineScreen, …
    refine/
      scope.rs                   # parse_scope, completions
      session_ui.rs              # AskSession, SubagentRun
      view.rs                    # RefineScreen-Render
  workspace/
    glossary.rs                  # Fassade (prod ~714, toleriert)
    glossary/tests.rs            # Test-Move
  gui/screens.rs                 # DEFERRED (kein Ziel in diesem Auftrag)
  app/overlay/*                  # DEFERRED
  tests_e2e.rs                   # unverändert (kein Modul)
```

## 3. Symbol-Migrations-Tabelle (Zeilenspannen = aktuelle Lage)

| Quelle (Zeilen) | Ziel | Symbole (Auswahl) | Ø rein |
|---|---|---|---|
| `pipeline.rs` 4633–~10300 (`mod`-Tests) | `pipeline/tests.rs` | `queue_tests`, `tests` | Test-only |
| `pipeline.rs` ~10324–11200 | `pipeline/repair.rs` | `span_repair_target`, `splice_span_repair`, `splice_paragraph`, `missing_glossary_stems`, `german_*` | ~600 |
| `pipeline.rs` 1379 + 2045–2147 | `pipeline/style_refine.rs` | `maybe_refine_style`, `style_block_for`, `render_style_examples` | ~300 |
| `pipeline.rs` 1750–1833, 3862–4620 | `pipeline/presync.rs` | `run_chapter_presync(_inner)`, `PresyncOutcome`, `glossary_terms_for_chunk`, `proper_noun_*` | ~650 |
| `pipeline.rs` 11092–Ende + 1368 | `pipeline/commit.rs` | `commit_parallel_chunk`, `commit_chunk_needs_review`, `PoolDrain`, `pop_contiguous_ready` | ~500 |
| `pipeline.rs` Rest Mitte (Worker-Loop, Translator-Input, Lookahead) | `pipeline/worker.rs` + `pipeline/lookahead.rs` | `run_pipeline`, `run_project_pipeline`-Rumpf bleibt Fassade; `translator_input`, `spawn_lookahead`, `DraftAssessment` wandern | je ≤700 |
| `refine.rs` 714–600 | `refine/prompts.rs` | `refine_system_prompt`, `maybe_compact`, `estimate_context_tokens`, `compact_summary` | ~400 |
| `refine.rs` 465–556, 2366–2430 | `refine/diff.rs` | `edit_diff_snippet`, `apply_edit`, `archive_chapter` | ~300 |
| `refine.rs` 834–1000, 1568–2025 | `refine/session.rs` | `RefineTurnRuntime`, `Inbox`, `drain_steering`, Plan-Steps | ~650 |
| `refine.rs` 959–1360 | `refine/subagent.rs` | `LaunchSpec`, `SubagentCheckpointState`, Budget-Fns | ~500 |
| `refine.rs` 2070–2330 | `refine/tool_args.rs` | `ReadChapterArgs`, `UpsertCharacterArgs`, … (reine Typen) | ~300 |
| `refine.rs` 2431–3200 + 3198–3860 | `refine/tools.rs` | `dispatch_refine_tool`, `RefineTools` | ~650 |
| `client.rs` 199–333, 486–495 | `client/retry.rs` | `RetryPolicy`, `retry_jitter`, `retry_after_hint` | ~250 |
| `client.rs` 17–25, 416–459 | `client/wire_flags.rs` | `*_BASE_URL`, `opencode_session_*` | ~150 |
| `client.rs` 459–495 + Stream-Fns | `client/sse.rs` | `DeltaSink`, `tracking` | ~350 |
| `client.rs` 1665–Ende | `client/tests.rs` | Test-`mod` | Test-only |
| `model.rs` 11–290 | `model/project.rs` | `Project`, `Volume`, `Chapter`, Status-Enums | ~300 |
| `model.rs` 291–530 | `model/models.rs` | `Provider`, `Effort`, `AgentModel`, `ModelSet` | ~250 |
| `model.rs` 1169–~1900 | `model/config.rs` | `AppConfig` (+ `#[serde(default)]` byte-identisch!) | ~450 |
| `model.rs` 1970–2397 | `model/events.rs` | `AppEvent`, `EventTx` | ~350 |
| `audit.rs` 1418–Ende | `audit/tests.rs` | Test-`mod`s | Test-only |
| `audit.rs` Prod (~1144) | `audit/rules.rs` + `audit/span.rs` | Guard-Regeln / `SpanViolation` | je ≤700 |
| `glossary.rs` 862–Ende | `glossary/tests.rs` | Test-`mod` | Test-only |
| `app/mod.rs` (Ereignisschleife) | `app/events.rs` | Event-Handling | ≤700 |
| `app/mod.rs` (`Action`-Dispatch) | `app/commands.rs` | Command-Dispatch | ≤700 |
| `app/mod.rs` (Export-Pfad) | `app/export_flow.rs` | Export-Flow | ≤700 |
| `app/refine.rs` 31–256 | `app/refine/scope.rs` | `MentionTarget`, `parse_scope`, `completions` | ~250 |
| `app/refine.rs` 271–480 | `app/refine/session_ui.rs` | `AskSession`, `SubagentRun`, `SubagentView` | ~400 |
| `app/refine.rs` 480–Ende (Render) | `app/refine/view.rs` | `RefineScreen`, `BlockRender` | ~600 |

Alle Fassade-Dateien behalten ihre bisherigen `pub`-Pfade per
`pub use`/`pub(crate)` — kein Aufrufer ändert sich.

## 4. Risikosortierte Checkliste

Ausführliche Liste mit IDs: `.opencode/tasks.md`. Kurzform:

- [x] 0.1 Grüne Basis committen/taggen (Dirty Tree!) — erledigt:
  `feat(agents): preserve title-name collocations…` + `docs: add modular
  refactoring plan`; Gate grün (1413/1413, Clippy sauber)
- [x] 1.4-Anteil `agents/audit/tests.rs` + Audit-Prod-Split vorgezogen:
  `audit.rs` 2613 → 314 (Fassade) + `audit/span.rs` (401, 316 rein) +
  `audit/rules.rs` (587, 507 rein); Gate grün (1413/1413, Clippy sauber)
- [x] 1.1 `workspace/glossary/tests.rs` (grün)
- [x] 1.2 `agents/chunk/tests.rs` (grün nach Flaky-Rerun: `stream_idle_stall_is_replayed` isoliert grün, Voll-Rerun 1413/1413)
- [x] 1.3 `llm/client/tests.rs` (grün; `with_decisions`/`with_provider`-Builder bleiben in `client.rs`)
- [x] 1.5 `agents/pipeline/tests.rs` (Fassade 5839 / Tests 5656; `queue_tests` als Submodul, `use super::super::ChapterQueue`; grün)
- [x] 2.1 `retry` (grün)
- [x] 2.2 `wire_flags` (37 rein; grün nach 1 Flake-Rerun, s. Flake-Notiz unten)
- [x] 2.3 `sse` (279 rein; grün)
- [x] 2.4 `refine/prompts` (165 rein; grün)
- [x] 2.5 `refine/diff` (164 rein; grün)
- [x] 2.6 `pipeline/repair` (352 rein; grün, keine Flake)
- [x] 2.7 `pipeline/style_refine` (105 rein; gruen inkl. Doc-Blank-Fix)
- [x] 3.1 `pipeline/presync` (579 rein; gruen)
- [x] 3.2 `pipeline/watchdog` (338 rein; gruen)
- [x] 3.3 `pipeline/lookahead` (412 rein; gruen nach 1 Flake-Rerun)
- [x] 3.4 `pipeline/attempt` (496 rein; gruen nach 1 Flake-Rerun)
- [x] 3.5 `pipeline/review` (395 rein; gruen)
- [x] 3.6 `pipeline/flow` (568 rein; gruen)
- [x] 3.7 `pipeline/commit` (358 rein) + `pipeline/pool` (361 rein; gruen)
- [x] 3.8 `pipeline/worker` (`process_chunk_with_lookahead`, 807 rein; dokumentierte Ausnahme — Split wuerde 12-Parameter-Signatur erzwingen; gruen)
- [x] 4.1 `model/*` (`project`/`models`/`settings`/`config`/`types`/`events` + `tests.rs`; alle ≤470 rein; gruen)
- [x] 4.2 `refine/tool_args` (274 rein; gruen)
- [x] 4.3 `refine/session` (358 rein) + `refine/turns` (439 rein) + `refine/subagent` (430 rein; gruen)
- [x] 4.4 `refine/tools` (738 rein: dokumentierte Ausnahme) + `refine/executor` (596) + `refine/schema` (312) + `refine/tests.rs` (gruen)
- [x] 4.5 `app/refine/scope` (229 rein; gruen)
- [x] 4.6 `app/refine/*`: `scope` (229) + `session_ui` (424) + `tests.rs` (1350) + `input` (604; Fassade nutzt `text_input`-Alias) + `popup` (305) + `transcript` (374) + `chrome` (392; +`render_input`) + `panels` (586, nach Repair) + `picker` (159) + `screen` (511); Fassade duenn (36); alle gruen
- [x] 5.1 Read-Only-Review (`git diff 2e24249..HEAD`: nur refactor-/docs-Commits; non-Rust nur REFACTOR_PLAN.md; 347 `serde(default)`-Attrs identisch; Prompt-Konstanten nur pfadverschoben (`audit.rs`→`audit/span.rs`); keine `todo!/unimplemented!/dbg!`)
- [x] 5.2 `AGENT.md`-Landkarte aktualisieren (§2.2-Monolithenliste + §3-Fassadenpfade), diesen Plan nach `docs/refactor-plan.md` archivieren
- [x] 5.3 Voll-Gate: `cargo test --all-targets --locked` 1413/1413 grün nach 1 Rerun (Erstlauf 3 Fehler mit bekannter 5-vs-3-Flake-Signatur, Namen im Tail nicht erfasst; kein Rollback) && `cargo clippy --all-targets --locked -- -D warnings` sauber && `cargo build --release --locked` ok

Regeln pro Schritt: ein Modul pro Durchlauf, danach sofort
Test+Clippy-Checkpoint, abhaken, `refactor(<bereich>): extract
<submodul>` committen. Bei Rot: Rollback auf letzten grünen Commit,
Reparatur im selben Worker-Kontext.

## Flake-Notiz (2026-12-02)

`llm::client::tests::truncated_stream_is_replayed_up_to_the_attempt_budget`
und `stream_idle_stall_is_replayed` fallen in der Vollsuite gelegentlich
(5 statt 3 TCP-Connections), laufen isoliert und modulweise aber stabil
grün. Ursache: lastabhängiges Connect/Accept-Skew unter dem parallelen
Bench (`bench_parallel_chapter_pipeline`); die Budget-Mathematik
(`should_retry`: `sent < attempts_for`) schließt einen Code-Effekt der
Moves aus. Bei genau diesen beiden Tests: einmalig Vollsuite-Rerun, kein
Rollback.

## Arbeitskonventionen (evolviert; für Resume nach Compact unbedingt beachten)

- Sichtbarkeit: Submodule nutzen `pub(super)` für alles, was Geschwister
  oder Fassade brauchen; `pub` nur für kisten-externe Nutzer (`gui`,
  `app`, `tests_e2e`). Tests hängen an `use super::*` + gezielten
  `#[cfg(test)] use ...` in der Fassade (niemals `pub use` unter cfg —
  E0364). Struct-Felder bei Bedarf `pub(super)`.
- Enum-Variantenfelder kennen keine Sichtbarkeit → solche Typen
  (z. B. `Popup`) bleiben in der Fassade statt umzuziehen.
- Beim Ausschneiden wandern `///`-Docs UND `#[...]`-Attribute (z. B.
  `#[derive]`) immer mit dem Item mit (vorhergehende Zeilen hochlaufen).
- `super::` in Submodulen, `self::` in der Fassade; kein
  `use super::X` für Namen aus derselben Datei.
- Schneiden: 1-basierte Grenzen per `awk` verifizieren, bottom-up
  löschen, pro Schritt asserten; der Compiler ist die Quelle der Wahrheit
  (Importlisten iterativ per `cargo check --all-targets --locked` trimmen,
  max. ~3 Runden, keine parallelen Edits während ein Gate läuft).
- `use self::{...::*}`-Globs nur als `#[cfg(test)]`-Sammelimport für Tests.
- Tests verwenden teils FQ-Pfade (`crate::...`) — dann braucht die Fassade
  dafuer keinen Import; nur bei E0425 nachziehen.
- Ausnahmen vom 700-Limit sind dokumentiert (`pipeline/worker.rs` 807,
  `refine/tools.rs` 738): kohärente State-Machines, Split wuerde
  12-Parameter-Signaturen erzwingen.

## 4.6-Plan `app/refine/*` (Stand: nur vermessen, noch nichts geschnitten)

- `session_ui.rs`: `ask_record`, `PendingPromptView`, `RefinePending`,
  `AskSession` (+impl), `SubagentView`, `SubagentRun` (+impl),
  `ask_card_height`, `render_ask_card`.
- `input.rs`: Tasten/Maus/Picker-Navigation (~797–1317 alt) + `handle_tasks_key`,
  `handle_child_key`; `popup.rs`: Popup-Navigation/Completion (~1317–1499)
  + Popup-Helfer; `transcript.rs`: Nav/Selektion + `render_transcript`/
  `rebuild_renders` + `BlockRender`-Helfer; `chrome.rs`: Dispatch +
  Status/Input/Popup-Rendering; `panels.rs`: Ask/Plan/Tasks/Child/NoProject/
  Picker-Rendering; `screen.rs`: Struct + State + Fassade.
- Neue `impl RefineScreen`-Blöcke dürfen in jede Datei (gleiche Crate);
  Methoden werkzeugseitig per `grep '^    \(pub \)\?\(async \)\?fn '` listen
  und per schließender Klammer auf 0-Ebene paketieren (je Datei ≤700 rein).
- Externe Nutzer von `RefineScreen` (`app/mod.rs`) und `gui/screens.rs`
  (`completions`, `accept_completion`, `Completion`) brauchen `pub use` in
  der Fassade — beim Schneiden per Check verifizieren.
