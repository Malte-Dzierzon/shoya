# Backlog Problemscan A — Code-Hygiene (2026-12-11) [INFERENCE-freie Zählung, Methoden-Caveats unten]

- Scope: **read-only** Code-Hygiene-Scan, keine Source-Edits. Einzige Schreiboperation: diese Datei.
- Basis: Worktree-Branch `Malte-Dzierzon/backlog-scan-a`, HEAD `83b6209f497ce96e434b4bf4cb7d5937c80de355`
  („Let each front end copy with the mechanism it has“). Hinweis: Task nannte Basis `main @ c7b3b82` oder neuer;
  tatsächlicher HEAD ist `83b6209` — Zählungen beziehen sich auf diesen Stand.
- Repo-Gesamt (src): 141 `.rs`-Dateien, 104 660 LOC, 1 077 `#[test]`-Attribute.
- Overlap-Vermeidung: Scan berührt keine Implementierungszonen (pipeline/llm/data/app werden nur gelesen/gemeldet).

## Zusammenfassung nach Kategorie

| Kategorie | Anzahl (real) | Davon Fehlalarm / harmlos | Kernbefund |
|---|---:|---|---|
| TODO/FIXME/XXX/HACK | **0** | 1 String-False-Positive (`src/app/refine.rs:4460`, Prompt-Text „TODO list“) | Keine offenen Marker im Code. |
| Prod-`.unwrap()` | **28** | 6× Regex-Konstanten (sicher), Rest Lock-Pfade | Konzentriert in `src/agents/pipeline.rs` (22) + `src/cleanse.rs` (6). |
| Prod-`.expect()` | **20** | ~11× Regex-Konstanten, Rest Invarianten | 1× LLM-gesteuerter Pfad (`characters.rs:272`), 3× GUI-Render (`gui/screens.rs:131/145/159`). |
| Prod-`panic!/unreachable!/todo!/unimplemented!` | **0** (außerhalb Tests, Heuristik s. Methode) | Tests: massenhaft, unverdächtig | Kein Panic-Pfad im Prod-Code gefunden. |
| Dateien >700 LOC (Hard Rule) | **33** Prod-Dateien (+1 Testdatei = 34) | `src/tests_e2e.rs:2692` ist Test-Harness | Top-5 liegen bei 3 400–8 400 LOC (4,9–12× Limit). |
| `#[allow(dead_code)]`-Stellen | **28** | teils legitime Test-only-`cfg_attr` | 2 modulweite Inner-Allows mit „Scaffolding“-Kommentar (`quantize.rs:19`, `glyphs.rs:26`). |
| Exakt ungenutzte `pub`-Items (nur Definition) | **5** + 1 Typ-Familie | — | s. Kategorie „Toter Code“. |
| Module ohne Inline-Tests (`#[cfg(test)]`) | **19** | ~13 triviale Mini-/Re-export-Module <200 LOC | 3 große Render-Module >1 500 LOC ohne eigene Tests. |
| Broken relative Markdown-Links | **0 real** | 1 Naive-Parser-False-Positive (`README.md:249`, Code-Span) | Alle echten relativen Links + Anker + `LICENSE` existieren. |
| Rustdoc Intra-Doc-Links | 184 Vorkommen / 137 Namen, **0** ohne Identifier im Tree | nicht per `cargo doc` verifiziert (Build = Worker B) | Heuristik: jeder verlinkte Name existiert irgendwo in `src/`. |
| Dangling Pfad-Erwähnungen (keine Links) | `CONTEXT.md`, `docs/adr/` fehlen; `web/…` liegt im Relay-Repo | `web/…` ist in `AGENTS.md:29-38` dokumentiert | Nur Doku-Drift, Niedrig. |

## Top-10 nach Schweregrad

| # | Schweregrad | Datei:Zeile | Kategorie | Einzeiler-Empfehlung |
|---|---|---|---|---|
| 1 | **Hoch** | `src/app/mod.rs` (8 351 LOC gesamt) | >700 LOC | Inkrementell nach Screen/Event-Faltung splitten; Reihenfolge: Overlay-/Refine-Anteile zuerst herauslösen (größter Merge-Konflikt-Treiber). |
| 2 | **Hoch** | `src/agents/pipeline.rs` (7 618 LOC) | >700 LOC | Nach Phasen zerlegen (Queue/RunControl, Speculative, Chunk-Loop); Lock-`unwrap`-Cluster (s. #8) gleich mitziehen. |
| 3 | **Hoch** | `src/agents/refine.rs` (6 217 LOC) | >700 LOC | Subagent-/Tool-Executor-Teile als eigene Module ausgliedern; Testmodul-Anteil separat ausweisen. |
| 4 | **Hoch** | `src/app/refine.rs` (4 774 LOC) | >700 LOC | Block-/Render-Logik von State-Machine trennen (Anknüpfung: `app/refine_blocks.rs` existiert schon). |
| 5 | **Hoch** | `src/app/overlay/mod.rs` (3 409 LOC) | >700 LOC | State vs. Render vs. Key-Routing — `render.rs`/`state.rs` existieren, Rest konsequent dorthin migrieren. |
| 6 | **Mittel** | `src/gui/screens.rs:131,145,159` (2 221 LOC, keine Inline-Tests) | Panic-Pfad + Testlücke | `expect("just populated")` durch `Option`-Fallback/Debug-Assert ersetzen; mind. Render-Smoke-Tests wie im TUI-Pfad ergänzen. |
| 7 | **Mittel** | `src/gui/overlays.rs` (1 501 LOC), `src/app/overlay/render.rs` (1 657 LOC) | Testlücke | Keine eigenen `#[cfg(test)]`-Module; indirekte Abdeckung prüfen und je 1 Render-Smoke pro Screen/Overlay pinnen. |
| 8 | **Mittel** | `src/agents/pipeline.rs:100,110,117,132,143,152,161,166,176,447,463,478,491,492,557,668,690,730,738,742,752,2196` | Lock-`unwrap` (22×) | Poison-Fall im Stream-Sink (668/690) mind. als `unwrap_or_else(|e| e.into_inner())` abfedern, statt Task-Panic zu riskieren. |
| 9 | **Mittel** | `src/workspace/characters.rs:272` | LLM-naher `expect`-Panic | `expect("into_id present…")` in `Result`/`bool` überführen — ID stammt aus Orchestrator-Tool-Aufruf, Fehler gehört als Tool-Ergebnis zurück, nicht als Panic. |
| 10 | **Mittel** | `src/theme/quantize.rs:19`, `src/ui/glyphs.rs:26` (`#![allow(dead_code)]`) | Toter Code maskiert | Modulweite Allows mit Ablauf entfernen („comes off with the kit's“/„must not outlive the redesign“); danach gezielt pro Item erlauben oder löschen. |

## Full-Liste: Dateien >700 LOC (33 Prod + 1 Test, absteigend)

| LOC | Datei |
|---:|---|
| 8 351 | `src/app/mod.rs` |
| 7 618 | `src/agents/pipeline.rs` |
| 6 217 | `src/agents/refine.rs` |
| 4 774 | `src/app/refine.rs` |
| 3 409 | `src/app/overlay/mod.rs` |
| 2 613 | `src/agents/audit.rs` |
| 2 577 | `src/model.rs` |
| 2 221 | `src/gui/screens.rs` |
| 2 013 | `src/app/overlay/state.rs` |
| 1 945 | `src/app/lexicon.rs` |
| 1 943 | `src/app/reader.rs` |
| 1 888 | `src/app/translate.rs` |
| 1 813 | `src/app/project.rs` |
| 1 657 | `src/app/overlay/render.rs` |
| 1 555 | `src/workspace/characters.rs` |
| 1 537 | `src/llm/client.rs` |
| 1 532 | `src/ui/markdown.rs` |
| 1 501 | `src/gui/overlays.rs` |
| 1 187 | `src/agents/tools.rs` |
| 1 172 | `src/ui/kit/form.rs` |
| 1 087 | `src/gui/mod.rs` |
| 908 | `src/workspace/translation.rs` |
| 884 | `src/workspace/volume.rs` |
| 882 | `src/cleanse.rs` |
| 867 | `src/llm/google.rs` |
| 845 | `src/update.rs` |
| 828 | `src/app/shelf.rs` |
| 803 | `src/theme/mod.rs` |
| 751 | `src/llm/structured.rs` |
| 746 | `src/workspace/glossary.rs` |
| 735 | `src/agents/chunk.rs` |
| 715 | `src/document_import.rs` |
| 714 | `src/ui/chrome.rs` |
| 2 692 | `src/tests_e2e.rs` (Testdatei, kein Prod-Verstoß — nur zur Einordnung) |

Einstufung: ≳3 000 LOC = Hoch (Top-5 oben); 1 000–3 000 = Mittel; 700–1 000 = Niedrig (Limit-Verstoß, aber wartbar). Empfehlung je Datei: Split nach bestehender Modulgrenze (viele Geschwistermodule existieren bereits) statt Big-Bang.

## Full-Liste: TODO / Panic-Familie

### TODO/FIXME/XXX/HACK — 0 echte Treffer
- Einziger Treffer: `src/app/refine.rs:4460` — Prompt-String „the TODO list is persistent — it survives across turns“. Kein Arbeitsmarker. In `*.md`: ebenfalls 0.

### Prod-`.unwrap()` — 28 (ohne `src/tests_e2e.rs`, dort 74 test-seitig)
- `src/agents/pipeline.rs` — 22 Stellen, sämtlich `Mutex::lock().unwrap()` (Zeilen s. Top-10 #8). `[INFERENCE]` Risiko: nur relevant bei vergiftetem Mutex (Panic in einem Task, der den Lock hält); Impact ist dann aber Task-Abbruch im Streaming-/Queue-Pfad.
- `src/cleanse.rs:495,501,507,513,519,589` — 6× `Regex::new(<Konstante>).unwrap()`. Praktisch sicher; einheitlich auf `.expect("… regex is valid")` wie in `audit.rs` angleichen (Niedrig).

### Prod-`.expect()` — 20 (ohne `src/tests_e2e.rs`, dort 34)
- Regex-Konstanten (harmlos, ~11): `src/agents/audit.rs:23,27,31,123`, `src/agents/chunk.rs:32,158`, `src/agents/continuity.rs:15,19`, `src/cleanse.rs:99`, `src/export/blocks.rs:35`.
- Invarianten mit Guard (Niedrig, akzeptabel): `src/app/mod.rs:4364` (`vols.len()==1` ⇒ nicht leer), `src/app/refine.rs:1681` („just pushed“), `src/app/overlay/state.rs:1212` („guarded by the match arm“), `src/agents/chunk.rs:218` (Char-Boundary), `src/ui/markdown.rs:510,748` (Char-Boundary).
- **Auffällig (Mittel):** `src/workspace/characters.rs:272` (s. Top-10 #9), `src/gui/screens.rs:131,145,159` (s. Top-10 #6).

### `panic!/unreachable!/todo!/unimplemented!` im Prod-Code — 0
- Brace-bewusste Test-Regionen-Strippung findet alle Treffer ausschließlich in Testmodulen/`src/tests_e2e.rs` (z. B. `src/agents/refine.rs:4600` ist ein Test-Mock). Vorsicht: Heuristik, kein `cargo clippy`-Beweis (Build-Scope = Worker B).

## Full-Liste: Toter Code

### Exakt nur definierte `pub`-Items (Identifier kommt im ganzen `src/`-Tree genau 1× vor)
| Schweregrad | Datei:Zeile | Item | Empfehlung |
|---|---|---|---|
| Mittel | `src/epub/extract.rs:84` | `pub fn locate_opf` (`#[allow(dead_code)]` Z.83) | Wird durch `locate_opf_from_dir` ersetzt (s. `src/epub/import.rs:18`); löschen oder als Test-Helper markieren. |
| Mittel | `src/epub/media.rs:54` | `pub fn relocate_images_move` (Allow Z.53) | Keine Caller; löschen, falls Superset `relocate_images_with_prefix` der Prod-Pfad ist. |
| Niedrig | `src/ui/widgets.rs:20` | `pub fn render_spinner` (Allow Z.19) | Löschen oder in `ui/glyphs.rs`-Spinner-Rotation verdrahten. |
| Niedrig | `src/workspace/scaffold.rs:252` | `pub fn ensure_volume` (Allow Z.251) | Löschen; Prod nutzt die feineren Scaffold-Pfade. |
| Niedrig | `src/theme/quantize.rs:106` | `pub fn is_truecolor` | Löschen oder `ColorDepth`-Match darauf stützen (modulweites Allow Z.19). |

### Test-only / geräuschlose Altlasten
| Schweregrad | Datei:Zeile | Befund | Empfehlung |
|---|---|---|---|
| Mittel | `src/error.rs:4-19` | Gesamtes `HonyaError`/`Result<T>` nur 2× im Tree (Enum + Alias), beide `#[allow(dead_code)]`; Prod nutzt `anyhow`. | Datei löschen oder als verbindlichen Fehlertyp einführen — aktuell reine Scaffolding-Leiche. |
| Niedrig | `src/epub/import.rs:13,29` (`import_epub`, `import_with_media`) | Beide `#[allow(dead_code)]`; Prod-Pfad ist `import_with_media_prefixed` (Z.39); `import_epub` wird nur in Tests (`src/export/mod.rs:174`, `src/tests_e2e.rs:1983`), `import_with_media` nur in `src/tests_e2e.rs:1825` benutzt. | Als `#[cfg(test)]`-Wrapper führen oder auf `_prefixed`-Signatur umstellen. |
| Niedrig | `src/epub/mod.rs:83,108,138,152`; `src/epub/segment.rs:26` | `#[allow(dead_code)]` auf vorgeblich ungenutzten Feldern (`ManifestItem` etc. sind über `opf.rs`/`media.rs` sehr wohl genutzt — Allow bezieht sich auf Einzelfelder). | Allows auf Feld-Ebene mit Grundkommentar schärfen oder entfernen, sobald Compiler sie als ungenutzt meldet. |
| Niedrig | `src/gui/theme_map.rs:294` | `fn _style_ty` — absichtlicher Wegwerf-Typanker. | Belassen oder löschen (dokumentiert Absicht). |

Kein Modul ist komplett undeklariert/tot (alle 141 Dateien per `mod`-Deklaration referenzierbar) `[INFERENCE]` — geprüft über `mod <Name>`-Suche im Tree, nicht über Compiler.

## Full-Liste: Module ohne Inline-Tests (19 von 141)

| Schweregrad | Datei | LOC | Einordnung |
|---|---|---:|---|
| Mittel | `src/gui/screens.rs` | 2 221 | Kein `#[cfg(test)]`; GUI-Testabdeckung läuft über `gui/tabs.rs` (12 Tests) u. a. — Render-Smoke für Screens fehlt. |
| Mittel | `src/app/overlay/render.rs` | 1 657 | Kein `#[cfg(test)]`; TUI-Render-Smoke existiert in `tests_e2e.rs`/`app/mod.rs`-Tests, Overlay-spezifisch dünn. |
| Mittel | `src/gui/overlays.rs` | 1 501 | Kein `#[cfg(test)]`; wie oben. |
| Niedrig | `src/epub/import.rs` | 168 | Indirekt getestet: `tests_e2e.rs:1825,1983`, `export/mod.rs:174`. Direkt-Tests für `build_toc`/`assemble_book` fehlen. |
| Niedrig | `src/epub/extract.rs` | 138 | Kein Direkt-Test; ZIP-Pfade indirekt über Import-E2E abgedeckt. `locate_opf` (s. o.) ist dabei komplett ungetestet. |
| Niedrig | `src/gui/theme_map.rs` | 295 | Kein Inline-Test; Mapping-Logik nur indirekt. |
| Niedrig | `src/gui/fonts.rs` | 158 | Kein Inline-Test; Font-Loading-Fallbacks ungetestet. |
| Niedrig | `src/agents/reviewer.rs` | 59 | Dünner Wrapper; Relevantes liegt in `review_gate.rs`/`pipeline.rs` (getestet). |
| Niedrig | `src/workspace/style.rs` | 21 | Trivial. |
| Niedrig | `src/ui/widgets.rs` | 59 | Enthält totes `render_spinner` (s. o.). |
| Niedrig | `src/agents/tokenize.rs` | 37 | Klein; Tokenizer-Callers (`chunk.rs`) sind getestet. |
| Niedrig | `src/error.rs` | 19 | Toter Typ (s. o.) — Testfrage obsolet, falls gelöscht. |
| Niedrig | `src/llm/mock.rs` | 117 | Test-only per Design (`#[cfg(test)]`-Modulverzeichnis ist hier der Zweck). |
| Info | `src/agents/mod.rs` (26), `src/epub/mod.rs` (168), `src/workspace/mod.rs` (123), `src/ui/mod.rs` (13), `src/ui/kit/mod.rs` (35), `src/ui/layout.rs` (47) | — | Re-export-/Layout-Module; keine eigenen Tests nötig. |

Gegenprobe: Test-Schwerpunkte sind gesund — `#[test]`-Top: `agents/audit.rs` (58), `app/refine.rs` (56), `app/mod.rs` (49), `ui/markdown.rs` (46), `app/overlay/mod.rs` (46), `tests_e2e.rs` (41), `cleanse.rs` (36), `agents/pipeline.rs` (31).

## Full-Liste: Broken Docs-Links

### Markdown (6 Dateien im Repo: `AGENTS.md`, `CLAUDE.md`, `README.md`, `docs/agents/{domain,issue-tracker,triage-labels}.md`)
- **0 echte gebrochene relative Links.** Geprüft: alle `](…)`-Ziele — externe URLs (`https://…`) nicht offline verifizierbar, Anker nicht als Dateipfade gewertet.
- `README.md:7,339` → `LICENSE` existiert. Anker `#installation`, `#quick-start`, `#the-five-screens`, `#api-key--models` (Z.11,133) haben passende Headings (`## Installation`, `## Quick start`, `## The five screens`, `## API key & models`).
- Naive-Parser-False-Positive: `README.md:249` — `![ภาพประกอบ](../../images/file.png)` steht **innerhalb eines Code-Spans** als Syntax-Beispiel der Cleanse-Regeln, ist kein Link.
- `ai-guide/*.md` existiert im Worktree nicht (kein Verzeichnis) — daher keine Links aus dieser Gruppe prüfbar; diese Report-Datei legt das Verzeichnis erstmals an.
- Dangling Pfad-Erwähnungen (Backtick-Pfade, keine Links, Niedrig): `CONTEXT.md` und `docs/adr/` werden in `AGENTS.md:149` bzw. `docs/agents/domain.md:9` als existent beschrieben, fehlen aber im Tree. `web/public/`, `web/src/data/changelog.ts`, `web/src/data/site.ts` (`AGENTS.md:31,37,38`) sind laut `AGENTS.md:29-38` bewusst ins private `honya-relay`-Repo ausgelagert — kein Defekt, nur für lokale Leser nicht auflösbar.

### Rustdoc Intra-Doc-Links
- 184 `[`Name`]`-Vorkommen in Doc-Kommentaren, 137 distinkte Namen; **0** Namen, deren Identifier im gesamten `src/`-Tree nicht existiert (Heuristik über Identifier-Menge).
- **Nicht** verifiziert: echte `cargo doc`-Auflösung (Pfad-/Scope-Fehler trotz existierendem Namen). Das ist Build-Scope (Worker B) — Empfehlung: `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps` einmalig laufen lassen und hier nachziehen.

## Methode & Caveats

- TODO/Panic-Familie: Regex über alle `src/**/*.rs`; Prod-vs.-Test-Trennung über brace-bewusste Entfernung von `#[cfg(test)]`-Blöcken (Modul-/Fn-Ebene) plus Ausschluss von `src/tests_e2e.rs`. Heuristik kann verschachtelte Fälle verfehlen — alle Prod-Listen oben sind an den Zeilen manuell gegenprüfbar.
- Toter Code: Identifier-Vorkommenszählung (Wortgrenzen) über den gesamten `src/`-Tree; „genau 1×“ = nur Definition. Generische/Trait-Methoden-Aufrufe über andere Empfänger können hier falsch-negativ ausfallen `[INFERENCE]` — die 5 Items wurden zusätzlich per exakter Suche einzeln bestätigt.
- LOC: physische Zeilen (`wc -l`-Äquivalent), inkl. Tests/Leerzeilen — entspricht der Hard-Rule-Zählung „Files >700 LOC“ ohne Testbereinigung.
- Keine Builds/Tests ausgeführt (read-only-Auftrag; `cargo test/clippy/doc` liegt bei Worker B). Aussagen zu `cargo doc`/Compiler-Warnungen sind daher als [INFERENCE] bzw. Heuristik markiert.
- Nicht im Scope (Worker B): Build-/Clippy-Lage, Duplikate, stale Branches.

## Empfohlene Reihenfolge (nächste Schritte, kein Impl-Auftrag)

1. Modulweite `#![allow(dead_code)]` (`quantize.rs:19`, `glyphs.rs:26`) entfernen und Folgefehler als Backlog-Items listen.
2. Die 5 exakt ungenutzten `pub`-Items + `src/error.rs` löschen bzw. test-only markieren (klein, risikoarm).
3. `characters.rs:272` und `gui/screens.rs:131/145/159` von `expect` auf Ergebnis-/Fallback-Pfade umstellen.
4. Render-Smoke-Tests für `gui/screens.rs`, `gui/overlays.rs`, `app/overlay/render.rs`.
5. Split-Plan für die Top-5 >700-LOC-Dateien (`app/mod.rs`, `agents/pipeline.rs`, `agents/refine.rs`, `app/refine.rs`, `app/overlay/mod.rs`) — jeweils ein Modul pro PR, Testzähler als Regressionsschutz.
6. `cargo doc` mit `-D warnings` zur Intra-Doc-Verifikation (Worker B).
