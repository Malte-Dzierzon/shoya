# Problems-Scan B — Build-Signale, Duplikate, Stale-Branches, Unowned Areas

Read-only Scan (Worker B). Keine Source-Änderungen; einzige Schreiboperation ist diese Datei.
Worker A deckt TODOs/tote Pfade/>700 LOC/fehlende Tests/Broken-Links im Code ab — hier nur
Schnittmengen, die B explizit gehören (Build-Status, Research-Duplikate, Branches, Ownership).

- **Basis:** lokales `main` = `f243a01` (2026-12-11, „ai-guide: deep-research findings (4 bereiche)").
  Der Worktree `Malte-Dzierzon/backlog-scan-b` stand initial auf `83b6209` (2026-09-29, = `origin/main`);
  Baum war clean, daher auf `main` zurückgesetzt (kein Code-Verlust, keine Source-Änderung).
- **Methode:** `cargo clippy --all-targets --locked` (voller Lauf, Exit + Fehlerzeilen);
  `git branch -a` / `--merged` / `--no-merged` / `rev-list --left-right --count` / `cherry` /
  pfadgenaue `git diff main..<branch> -- <owned-path>`; Research-Dateien vollständig gelesen und
  per Stichwort-Suche kreuzgeprüft; Test-Attribute pro Modul per Skript gezählt (`#[test]`/`#[tokio::test]`);
  Ownership gegen `AGENT.md` §3 (Navigationskarte) geprüft. **Keine Full-Tests gelaufen** (Auftrag).
- **Zeitpunkt-Warnung:** Die `ai-guide/impl-*`-Branches sind **aktiv und bewegen sich während des Scans**
  (impl-app-Tip wechselte innerhalb der Scan-Dauer von `09ac951` auf `2398467`). Alle Branch-Aussagen
  unten sind eine Momentaufnahme von 2026-12-11; vor jeder Lösch-/Merge-Entscheidung re-verifizieren.

---

## 1. Build-Signal: `main` kompiliert nicht (Clippy nicht erreichbar)

`cargo clippy --all-targets --locked --message-format=short` → **Exit 101**, 298 Log-Zeilen,
davon 0 Clippy-Warnungen: Der Lauf endet an **6 Compile-Fehlern** in lib und lib-test, bevor Clippy
irgendeine Warnung für den eigenen Code ausgeben kann. `cargo test --no-run` wurde nicht separat
gelaufen — sinnlos: „could not compile `shoya` (lib test) due to 6 previous errors" ist bereits im
Clippy-Log enthalten; Test-Warnungen sind hinter demselben Fehlerberg nicht erreichbar.

| # | Schwere | Datei:Zeile | Fehler |
|---|---|---|---|
| 1 | Blocker | `src/agents/lexicon/lore_curator.rs:406:35` | E0425: `characters::update_entry_fields` nicht gefunden |
| 2 | Blocker | `src/agents/lexicon/lore_curator.rs:308:52` | E0599: Variante `SkippedRemoved` fehlt in `CharacterUpsertOutcome` |
| 3 | Blocker | `src/agents/lexicon/tools/ctx.rs:301:61` | E0599: `SkippedRemoved` fehlt |
| 4 | Blocker | `src/agents/lexicon/tools/ctx.rs:341:61` | E0599: `SkippedRemoved` fehlt |
| 5 | Blocker | `src/agents/refine/tools.rs:336:61` | E0599: `SkippedRemoved` fehlt |
| 6 | Blocker | `src/llm/decisions.rs:391:14` | E0599: `RetryPolicy::drive_bounded` existiert nicht |

- **Fehler 6 war vorhergesagt:** `ai-guide/research/llm.md` Finding 8 hat exakt diese Stelle
  („`drive_bounded` wird aufgerufen, existiert auf `main` aber nicht", per `git show main:`
  verifiziert) — der Research-Befund ist also kein Stale-Wissen, sondern der aktuelle Grund, warum
  `main` nicht baut.
- **Wo die Fixes liegen (nicht auf `main`):**
  - `drive_bounded`: `ai-guide/impl-llm` definiert sie (`src/llm/client/retry.rs:178`, Commit
    „llm: bounded retry drive and single 60s hold ceiling (F8, F6)" inkl. Tests).
  - `SkippedRemoved` + `update_entry_fields`: `ai-guide/impl-data` (`store.rs:50` Variante,
    `store.rs:267` Funktion; Commit „… character tombstones (F1, F13)").
  - **Integrationsrisiko:** `ai-guide/impl-pipeline` enthält **kein** `Removed`-Handling an den
    vier Caller-Stellen (per `git grep` geprüft) — die Pipeline-Zone baut erst, wenn impl-data
    gelandet ist [INFERENCE aus Branch-Greps; Merge-Reihenfolge muss der Integrator festlegen].
    `gate-data-temp` (Merge von impl-data, 31 Commits ahead) deutet darauf hin, dass diese
    Reihenfolge gerade getestet wird.
- **Clippy-Warnungen auf `main`: 0 erreichbar** (nicht „0 vorhanden"). Ob die impl-Branches
  clippy-clean sind, ist hier nicht geprüft worden (kein Checkout fremder Branches). Ein
  impl-app-Commit („drop needless borrows clippy flags after Cow/short_model cleanup (F8)")
  deutet darauf, dass dort lokal gegen Clippy gearbeitet wird [INFERENCE nur aus Commit-Subject].

**Empfehlung an Koordinator:** Erst impl-Branches (Data → LLM/Pipeline/App) auf einen gemeinsamen
Tipp integrieren und dort `cargo clippy --all-targets --locked -- -D warnings` laufen lassen,
bevor irgendeine Cleanup-Backlog-Liste aus den Research-Dateien abgearbeitet wird — die
Zeilenangaben der Research-Dateien beziehen sich auf `c7b3b82`/`ffafd8b`-Stände, nicht auf den integrierten Stand.

---

## 2. Duplikate über `ai-guide/research/{pipeline,llm,data,app}.md`

Vier Dateien, 15 + 15 + 15 + 15 Findings (pipeline F1–F15, llm 1–15, data 1–15, app 1–15).
Die meisten „Helper kopiert"-Findings sind **keine** Duplikate (disjunkte Dateien) — unten nur
echte Überschneidungen, Grenzfälle mit Fehl_merge-Risiko und Zähl-Konflikte. „Behalten" = welcher
Text bei einer Konsolidierung der kanonische bleibt.

| ID | Paar / Gruppe | Art | Behalten / Vorgehen |
|---|---|---|---|
| D1 | §2.3-Inventare: pipeline „§2.3-Inventar" ‖ llm „Report-only" ‖ data #15 ‖ app „Nur berichtet" | **Echtes Duplikat (Rahmen)** | Dieselben drei Global-Claims (`unwrap`≈0 in Prod, kein `Mutex` über `.await`, Timeout-Disziplin) werden viermal mit zonenlokaler Evidenz wiederholt. Ein konsolidiertes Global-Inventar behalten (pipeline-Version ist die detaillierteste), die zonen-einmaligen Befunde als Anhänge: data #15.1–15.4 (Dir-Sync, Temp-Name nur PID, ZIP ohne `sync_all`), llm Google-Stream ohne Watchdog + `debug_log::snippet`-Panic-Kante, pipeline `presync_structured`-Kommentar/Timeout-Diskrepanz, app SIGTERM-loses TUI. |
| D2 | Fehlermodell anyhow/thiserror: app #13 ‖ llm „bewusst NICHT" ‖ data #15 (positiv vermerkt) | **Echtes Duplikat (Frage)** | Drei Zonen beantworten dieselbe Frage („ist der Mix ok?") mit „ja, Grenz-Muster". Nur app #13 ist actionable (tote `error.rs` löschen) → **behalten: app #13**; llm/data-Sätze als Kontext-Zeile in #13 überführen, nicht als eigene Backlog-Punkte. |
| D3 | Debug-Logging: app #6 (`debug_writer.rs`/`debug_bus.rs`: Reopen+Syscalls pro Zeile) ‖ llm #11 (`llm/debug_log.rs`: eager `format!`, Bearer-Materialisierung) | **Kein Duplikat** (Namens-Kollision) | Verschiedene Dateien/Mechanismen (File-Bus-Recorder vs. Wire-Log). Beide behalten, im Backlog mit vollem Pfad benennen (`src/debug_writer.rs` ≠ `src/llm/debug_log.rs`), sonst Doppelzählung. llms `snippet`-Byte-Grenzen-Panic (Report-only) gehört zu llm #11, nicht zu app #6. |
| D4 | `config.rs`: app #7 (`resolve_*_key`, `src/config.rs`, 639 Zeilen) ‖ llm #15 (`AppConfig::default`-Literale, `src/model/config.rs`, 466 Zeilen) | **Kein Duplikat** (Namens-Kollision) | Zwei verschiedene Dateien mit fast gleichem Namen. Beide behalten; Backlog-Titel müssen den Pfad tragen. |
| D5 | Cycle-Tabellen: llm #14 (`model/{models,settings}.rs`: `Provider/Effort/ReviewMode::cycled`) ‖ app #9 (`SettingsTab` = `Group`-Duplikat in `app/overlay/state.rs` + `app/flows/settings_defs.rs`) | Grenzfall | Gleiches Muster (handgeschriebene Enum-Nachbarschaft), disjunkte Enums/Dateien. Beide behalten, gegenseitig verweisen; ein gemeinsamer „cycle-Tabellen"-Helfer darf nicht über beide Zonen gestülpt werden, ohne die serde-Namen (`label()`) zu brechen — llm #14 sagt das selbst. |
| D6 | Helper-Dedup-Cluster: app #8 (`tally`/`human_num`/`short_model`) ‖ data #9 (`cell`/`opt`, Basename, Archiv-Join, `ns_matches`) ‖ pipeline F13 (`german_address_mix` bytegleich) ‖ llm #6 (60-s-Hold-Konstante 5×) | Muster-Duplikat, **kein** Finding-Duplikat | Vier verschiedene Helfer-Sätze in vier Zonen. Alle behalten, aber: die Ziel-Orte unterscheiden sich (`ui::text` vs. `workspace/domain.rs` vs. `pipeline/repair.rs`) — wer daraus ein Ticket „zentrale Helfer-Datei" macht, erzeugt falsche Kopplung. |
| D7 | 700-LOC-Zählung: app #5 + „Vermessene Größen" ‖ data #3 ‖ pipeline F5 ‖ llm Kopf | **Zähl-Konflikt** | llm/data/pipeline zählen *pure Prod-LOC* (ohne Tests, wie `AGENT.md` §2.2 es verlangt: „no comments/blanks/tests"). App zählt „pure LOC ≈, **inkl. Tests in der Datei**" — `app/mod.rs` 3.830 und `install_launcher.rs` 817 (≈770 Tests!) sind damit nicht vergleichbar; z. B. würde llms Zone nach App-Methode mehrere >700-Dateien haben, nach Prod-Methode keine. Kanonisch: **Prod-pure-Zählung (llm/data/pipeline)**; App-Zahlen vor Backlog-Aufnahme nachzählen. Der `[MONOLITH]`-Status (`app/mod.rs`, `overlay/*`) bleibt davon unberührt. |
| D8 | Clone-Hotspots: llm #3/#10/#12 ‖ pipeline F4/F10/F14 ‖ data #14 ‖ app #3 | **Kein Duplikat** | Disjunkte Dateien, gleiches Anti-Muster. Alle behalten; kein Sammel-Ticket. |
| D9 | `slugify` (pipeline „Bewusst kein Dedup") vs. data #9 (Basename/`cell`-Helfer) | **Explizit KEIN Duplikat** | Pipeline warnt: `lexicon/tools/ctx.rs`-`slugify` (Unicode) ≠ `workspace::slugify` (nur ASCII) — Angleichung ändert persistierte Character-IDs. Diese Warnung ist kanonisch und gehört als oberste Zeile über jeden künftigen Dedup-Backlog (data #9 nennt `slugify` nicht; Fehlmerge-Risiko entsteht erst beim Konsolidieren). |
| D10 | Timeouts: llm Report (Google ohne Watchdog) ‖ pipeline §2.3 (`presync_structured`: „Idle guard" ist Total-Timeout) ‖ app Report (TUI ohne SIGTERM-Handler) | Drei verschiedene Defekte | Alle behalten; in D1s konsolidiertem Inventar als drei getrennte Zeilen führen, nicht zu einem „Timeout-Finding" verschmelzen. |
| D11 | pipeline F15 (`FakeBackend` 4× in Test-Modulen) ‖ llm `providers/mock.rs` (Prod-Mock-Client, Finding #5) | **Kein Duplikat** | Test-Fake (System-One-Judgements) ≠ Prod-Mock. Nur F15 behalten; llm #5s `mock:{:p}`-Allokation ist ein eigener Punkt. |
| D12 | data #7 (`patch/inline`: O(n²) + 4. XHTML-Scanner) ‖ data #8 (`parse_inline` in `export/blocks.rs` vs. `patch/inline.rs`: dieselbe Markdown-Grammatik) | **Intra-Datei-Überschneidung** | Dieselbe Datei (`epub/transform/patch/inline.rs`) in zwei Findings; ein Umbau (IR-basierter Renderer) löst beide. Beide behalten (Risiken verschieden: Laufzeit vs. Grammatik-Drift), aber **ein** Implementierungs-Ticket. |
| D13 | data #11 (`document_import` parst HTML 3×) ‖ data #12 (Cleanse parst HTML bis 3×) | **Überlappende Zählung** | Beide Findings zählen Parse-Durchläufe am selben Import-Pfad; Stellen addiert man sie leicht doppelt. Ein gemeinsames Parse-Budget pro Import festhalten (#11 = `document_import`-Ebene, #12 = Cleanse-Ebene), Fixes aber getrennt. |
| D14 | `ui/markdown.rs` (app-Inventar: 1.300 Zeilen) vs. data #8 (Inline-Grammatik in Export/EPUB) | Unklar [INFERENCE] | Ob der TUI-Markdown-Renderer dieselbe Grammatik wie `export/blocks.rs` implementiert, wurde in keinem Research geprüft. Nicht als Duplikat behaupten; als Prüffrage an die App-Zone notieren. |

**Verdict:** Kein Finding ist wörtlich doppelt. Die konsolidiente Backlog-Gefahr sind D1 (vier
§2.3-Inventare), D2 (Fehlermodell dreimal), D7 (inkonsistente LOC-Zählung) und die Namens-
Kollisionen D3/D4. Wer die vier Dateien blind in Tickets übersetzt, erzeugt ~4 Phantom-Tickets
(§2.3-Pauschale ×4 bzw. Fehler-Modell ×3) und vergleicht LOC-Äpfel mit Birnen.

---

## 3. Stale-Branches (Momentaufnahme 2026-12-11)

Zählung: **45 lokale + 14 Remote-Tracking-Refs**. Zwei Remotes existieren: `origin`
(= `Malte-Dzierzon/shoya`-Fork, steht seit 2026-09-29 auf `83b6209`) und `shoya/*`
(= Stand `ffafd8b`). Alter = Tage bis 2026-12-11. „Content-identisch" heißt: `git diff
main..<branch> -- <owned-path>` ist **leer** (Dateien bytegleich auf `main`), obwohl der Branch
per Ancestry als „not merged" erscheint (Squash auf `f243a01` statt Merge).

### A. Content-gemerged, löschbar (Dateien identisch auf `main`)

| Branch | Letzter Commit | Ahead/Behind (Merge-Base) | Nachweis |
|---|---|---|---|
| `ai-guide/research-app` | 2026-12-11 (`77fc0e7`) | 1/1 | `diff main.. -- ai-guide/research/app.md` leer; wird von `f243a01` als Teilmenge abgedeckt |
| `ai-guide/research-data` | 2026-12-11 (`38dad25`) | 1/1 | analog `data.md` leer |
| `ai-guide/research-llm` | 2026-12-11 (`06406e1`) | 1/1 | analog `llm.md` leer |
| `ai-guide/research-pipeline` | 2026-12-11 (`12aacf2`) | 1/1 | analog `pipeline.md` leer |
| `ai-guide/skill-doc-skill` | 2026-12-11 (`4971298`) | 1/3 | `diff -- ai-guide/skills/doc-skill/` leer |
| `ai-guide/skill-readme-template` | 2026-12-11 (`56976d4`) | 1/131 | `diff -- ai-guide/skills/readme-template/` leer |
| `ai-guide/skill-release-please` | 2026-12-11 (`9dd6773`) | 1/131 | `diff -- ai-guide/skills/release-please/` leer |
| `ai-guide/skill-brand-writer` | 2026-12-11 (`860f181`) | 1/2 | `diff -- ai-guide/skills/brand-writer/` leer |
| `ai-guide/skill-humanizer` | 2026-12-11 (`3040c3a`) | 1/2 | `diff -- ai-guide/skills/humanizer/` leer |
| `ai-guide/styleguide` | 2026-12-11 (`f569494`) | 1/131 | `diff -- ai-guide/styleguide/` leer |
| `ai-guide-complete` | 2026-12-11 (`036ae76`) | 1/131 | Alle seine `ai-guide/`-Dateien identisch auf `main` (Diff zeigt nur Löschungen von Dateien, die `main` seither hinzugefügt hat) — reiner Snapshot, durch `98f730e`+`c7b3b82`+`f243a01` ersetzt |

Alle elf sind <1 Tag alt, aber inhaltlich **fertig** — „jung" ≠ „aktiv". Löschbar, sobald der
Koordinator bestätigt, dass keine weiteren Commits in ihnen geplant sind (insb. `ai-guide-complete`
als Gesamt-Snapshot nicht mehr pflegen).

### B. Aktiv, NICHT löschen

| Branch | Stand | Einordnung |
|---|---|---|
| `ai-guide/impl-app` | 13 Commits auf `ffafd8b`, Subjects bilden app-Findings F1–F15 ab; Tip wechselte **während dieses Scans** (`09ac951` → `2398467`) | Aktiv, in Bewegung |
| `ai-guide/impl-data` | 10 Commits auf `f243a01` (data-F1–F15, inkl. der Blocker-Fixes aus §1) | Aktiv |
| `ai-guide/impl-llm` | 6 Commits auf `f243a01` (llm-F1–F15, inkl. `drive_bounded`) | Aktiv |
| `ai-guide/impl-pipeline` | 8 Commits auf `c7b3b82` (pipeline-F1–F14) | Aktiv; hängt an impl-data (§1) |
| `gate-data-temp` | 31 Commits, Merge-Commit von impl-data (2026-12-11 23:50) | Integrator-/Gate-Branch — kein Stale-Kandidat, aber als temporär benannt |

### C. Leere Platzhalter auf `83b6209` (2026-09-29, 73 Tage alt, 0 ahead, Ancestry-gemerged)

17 lokale Branches, alle exakt auf `origin/main`-Stand `83b6209` (kein eigener Commit):
`Malte-Dzierzon/ai-{brand,doc,hum,impl-app,impl-data,impl-llm,impl-pipe,merge,readme,rel,res-app,res-data,res-llm,res-pipe,style}`
(15) + `Malte-Dzierzon/research-chunking-bible-presync` + `Malte-Dzierzon/research-pipeline-parallel-ordered`.
Alle löschbar (Arbeitsbäume ohne Commits). Ebenfalls 0-ahead & ancestry-gemerged:
`Malte-Dzierzon/backlog-scan-a` (Worker A), `Malte-Dzierzon/backlog-scan-b` (dieser Worktree, bis
dieser Report gelandet ist), `Malte-Dzierzon/darter` (= `ffafd8b`, Ancestor von `main`).

### D./Remote: alt oder überholt — mit Prüfung löschbar

| Branch | Datum | Ahead/Behind | Merge-Status | Verdict |
|---|---|---|---|---|
| `origin/feature/native-gui` | 2026-07-16 (148 d) | 0/185 | ancestry-gemerged | Löschbar (Remote) |
| `origin/settings-codex-theme` | 2026-09-20 (82 d) | 0/171 | ancestry-gemerged | Löschbar (Remote) |
| `origin/deepen-seams` | 2026-09-22 (80 d) | 9/136 | nicht ancestry-gemerged; `git cherry`: alle 9 ohne Patch-Äquivalent („+"); Subjects überlappen mit PR #7 „Deepen seams" (`597a8fb` auf `main`) | Vermutlich per Squash gelandet [INFERENCE] — vor dem Löschen Diff der 9 Subjects gegen `main` spot-checken, dann Remote-Branch löschen |
| `origin/ui-redesign` | 2026-09-20 (82 d) | 43/173 | nicht ancestry-gemerged; `cherry`: keine Patch-Äquivalente; `main` enthält inzwischen `src/ui/kit/` | Vermutlich überholt/eingearbeitet [INFERENCE] — **nicht blind löschen**, 43 Commits sind zu viel für eine Bauchentscheidung; Owner der UI-Zone sichten lassen |
| `ui-overhaul` | 2026-12-07 (4 d) | 0/10 | ancestry-gemerged | Löschbar (lokal) |
| `backup/pre-wip-restore` | 2026-12-08 (3 d) | 1/10 | nicht gemerged | **Behalten**, bis WIP-Restore als abgeschlossen gilt |
| `backup/impl-app-ffafd8b` | 2026-12-11 | — | Tip `26f1643` ist inzwischen ein mittlerer Commit von `ai-guide/impl-app` selbst | Backup eines aktiven Branch; behalten, bis impl-app gelandet ist |

Remote-tracking `shoya/*` (5 Refs auf `ffafd8b`) und `shoya/main`: Ancestor von `main` (6 behind),
keine eigenen Branches im engeren Sinn — keine Aktion, aber beim Branch-Aufräumen nicht mit
`origin/*` verwechseln (zwei verschiedene Remotes, zwei verschiedene Stände).

---

## 4. Unowned Areas (keine Tests **und** kein klarer Owner)

**Repo-weiter Befund zuerst:** Es gibt **kein `CODEOWNERS`** (weder Root noch `.github/`).
Ownership existiert nur als Zonentabelle in `AGENT.md` §3 (8 Zeilen: Pipeline/Refine,
Audit/Prompts/Tools, LLM/Telemetry, Debug-Monitor, Domain/Config, Ops/Launcher, Workspace,
EPUB/Import/Export, TUI/Remote). Alles, was §3 nicht namentlich oder per Pattern nennt und
keine Tests hat, ist faktisch unowned.

### Test-Abdeckung pro Top-Level-Modul (nur `#[test]`/`#[tokio::test]` gezählt)

| Modul | Dateien | Zeilen | Test-Attribute | Dateien mit Tests |
|---|---|---|---|---|
| `agents` | 67 | 34.807 | 394 | 36 |
| `app` | 47 | 34.380 | 297 | 31 |
| `ui` | 31 | 12.393 | 260 | 28 |
| `workspace` | 29 | 9.856 | 124 | 25 |
| `llm` | 24 | 9.116 | 119 | 17 |
| `(root)` | 19 | 8.144 | 80 | 14 |
| `epub` | 18 | 4.240 | 75 | 11 |
| `model` | 7 | 3.383 | 43 | 2 |
| `theme` | 3 | 1.551 | 33 | 3 |
| `export` | 11 | 2.625 | 26 | 8 |
| `ops` | 3 | 2.188 | 22 | 3 |
| `remote` | 4 | 1.133 | 19 | 4 |
| `ingest` | 6 | 1.771 | 47 | 6 |

Achtung zur Zählung: „0 Test-Attribute in der Datei" ≠ „ungetestet" (viele Module testen über
Geschwister-Dateien: `agents/pipeline/tests.rs`, `llm/client/tests_wire/*`, `app/tests/*` (58),
`export/tests.rs`, `src/tests_e2e.rs` (47)). Unten nur die Schnittmenge, die **beide** Kriterien
erfüllt (kein In-File-Test **und** kein §3-Eintrag, kein Geschwister-Test-Anker erkennbar).

### Harte Treffer (unowned + testlos)

| Pfad | Tests | Owner-Lage |
|---|---|---|
| `src/error.rs` (19 Zeilen) | 0; 0 Aufrufer im Tree (app-Research #13) | In `AGENT.md` §3 **nicht genannt**; kein CODEOWNERS. Toter `HonyaError`-Umbrella-Typ — unowned *und* tot; app #13 deckt die Löschung ab, hier nur als Ownership-Lücke benannt. |

### Grenzfälle (benannt, nicht hart behauptet)

| Pfad | Lage |
|---|---|
| `src/ui/layout.rs` (47 Zeilen) | 0 In-File-Tests; §3-TUI-Zeile nennt `ui/{glyphs,glyphs_nerd}` + `kit/`, nicht `layout.rs`. Klein, vermutlich über `ui/mod.rs`/Schwester-Tests abgedeckt — Owner formal unklar. |
| `src/theme/` (`mod.rs`, `color.rs`, `quantize.rs`) | **33 Test-Attribute** (kein Test-Gap), aber in §3 nicht genannt (kommt nur in app-Research #10 vor). Owner-Lücke ohne Test-Lücke. |
| `src/lockfile.rs`, `src/headless.rs` | In §3 nicht genannt, haben aber Tests (2 bzw. 7) → kein Unowned-Treffer nach der B-Definition; falls §3 vervollständigt wird, mit eintragen. |
| `benches/m9_baselines.rs` | Nur in pipeline-Research „Referenz" genannt, nicht in §3; Benchmark statt Test — Owner formal offen. |

### Nicht unowned (owned, nur In-File-Test=0 — zur Vermeidung von Fehlalarmen)

`src/debug_writer.rs` (einzige `debug_*`-Datei mit 0 Tests; §3-Debug-Zeile nennt das Pattern),
`src/epub/parse/{extract,import}.rs`, `src/agents/guard/reviewer.rs`,
`src/workspace/domain/style.rs` + `src/fs.rs` (§3-Wworkspace-Zeile nennt beide),
`src/llm/client/{retry,wire_flags,sse,openrouter}.rs` (Abdeckung über `tests_wire/{policy,replay}`),
`model/{events,models,project,settings,types}.rs` (§3-Domain-Zeile nennt alle; nur 2/7 Dateien
mit In-File-Tests), Fassaden (`mod.rs`-Dateien, `src/model.rs` 19 Zeilen). Ob diese Abdeckung
tief genug ist, gehört zu Worker A (fehlende Tests) — B behauptet hier keine Lücke.

Python-Flächen (`web_ui/`, `ops/*.py`) nennt §3 bzw. die AGENT-Einleitung; ein Test-Attribut-
Äquivalent wurde im B-Scope nicht gezählt — keine Aussage zu deren Teststand.

---

## 5. Top-5 für den Koordinator

1. **`main` baut nicht.** 6 Blocker (§1); Fixes existieren nur auf `impl-llm`/`impl-data`,
   Pipeline-Caller hängen an impl-data. Vor jeder Backlog-Abarbeitung integrieren + clippy-gaten.
2. **Research-Konsolidierung:** §2.3-Inventare ×4 und Fehlermodell ×3 zu je einem kanonischen
   Text zusammenführen (D1/D2); LOC-Zählung auf Prod-pure vereinheitlichen (D7), sonst sind die
   vier Research-Dateien als Ticket-Quelle nicht vergleichbar.
3. **Branch-Hygiene:** Gruppe A (11 content-gemergte `ai-guide/*`) + Gruppe C (17 leere
   `Malte-Dzierzon/ai-*`-Platzhalter) + `ui-overhaul` + 2 ancestry-gemergte `origin/*` sind
   löschbar; `origin/ui-redesign` (43 Commits) und `origin/deepen-seams` (9, squash-verdächtig)
   brauchen einen Owner-Blick. Impl-Branches + `gate-data-temp` + Backups: **aktive** Baustelle,
   nicht anfassen.
4. **Ownership formalisieren:** CODEOWNERS fehlt repo-weit; `AGENT.md` §3 ist die einzige Karte
   und lässt u. a. `theme/`, `lockfile.rs`, `headless.rs`, `error.rs` aus. Mindestens `error.rs`
   (tot + unowned) mit app #13 entsorgen; §3 um die fehlenden Root-Module ergänzen.
5. **Zombie-Remote:** `origin` steht seit 2026-09-29 auf `83b6209` (73 Tage hinter `main`) —
   wer von `origin/main` startet, arbeitet auf einem Stand, der nicht einmal kompiliert-relevante
   Fixes enthält; Remote-Refs vor dem nächsten Fan-out aktualisieren.

---

## Anhang: Verifikation

- `cargo clippy --all-targets --locked --message-format=short` → Exit 101 (s. §1), Log 298 Zeilen,
  6 Fehler, 0 Warnungen. Kein `cargo test`, kein Build, kein Checkout anderer Branches.
- Branch-Aussagen per `git branch -a/--merged/--no-merged`, `rev-list --left-right --count`,
  `git cherry main <branch>`, pfadgenaue Diffs gegen `f243a01`.
- Test-Zählung per Skript über alle `src/**/*.rs` (`#[test]`/`#[tokio::test]`, `#[cfg(test)]`
  nur zur Plausibilisierung).
- `git status --porcelain` nach dem Schreiben: nur diese Report-Datei (unge­tracked/neu),
  keine Änderungen unter `src/`.
