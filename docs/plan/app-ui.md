# Plan `app/` + `ui/` (Item 62, Phase 1 — nur Plan, kein Code)

Stand: Branch `Malte-Dzierzon/plan-app-ui`, Basis `main@9db7d70`.
Keine Codeänderung in dieser Phase; diese Datei ist die einzige neue Datei.
Alle Zahlen sind auf dieser Basis selbst gezählt (Methode: §0).

## 0. Methode, Zählung, Belegdisziplin

- **pure LOC** = Zeilen ohne Leerzeilen und Kommentare, ohne `#[cfg(test)]`-Modul.
  Zählung per Perl-Einzeiler über `src/app/**/*.rs` und `src/ui/**/*.rs`
  (Block-Kommentare, `//`-Zeilen, Testmodule mit Klammertiefe übersprungen).
  Dateien, die selbst Testdateien sind (`app/tests/*`, `app/refine/tests.rs`),
  zählen in der Rohsumme mit und werden in der Prod-Summe abgezogen.
- **Tests** = `#[test]`-Attribute, ebenfalls gezählt.
- **Totholz** = Aufrufer-Grep über `src/` (Kommando und Trefferzahl im Beleg).
- Externe Befunde anderer Audit-Worker sind als `[Peer]` markiert und mit
  Bereich + Quelle benannt, nicht als eigene Messung ausgegeben.
- Scope: nur `src/app/` und `src/ui/`; `theme/`, `model/`, `agents/`, `llm/`
  usw. sind Peers.

## 1. Ist-Zustand

### 1.1 Zahlenübersicht

| Bereich | Dateien | pure LOC | `#[test]` | Anmerkung |
|---|---:|---:|---:|---|
| `app/` Root (`mod.rs`, `screens.rs`, `flows.rs`, `input.rs`, `refine.rs`, `tests.rs`) | 6 | 3.215 | 0 | `mod.rs` allein 3.163 pure |
| `app/screens/` | 10 | 8.248 | 93 | 3 der 10 Dateien sind `impl App`, keine Screens |
| `app/overlay/` | 4 | 5.152 | 64 | `mod.rs` 1.731, `state.rs` 1.573, `render.rs` 1.443 pure |
| `app/refine/` | 10 | 4.225 | 59 | davon `tests.rs` 1.199 pure (test-only) |
| `app/input/` | 4 | 1.110 | 26 | |
| `app/flows/` | 4 | 1.700 | 13 | von `headless.rs` mitgenutzt |
| `app/tests/` | 9 | 1.182 | 48 | nur Tests |
| **`app/` gesamt** | **47** | **24.832** | **303** | Prod nach Abzug test-only Dateien: **≈ 22.451** |
| `ui/` Root (12 Dateien + `mod.rs`) | 13 | 2.041 | 105 | |
| `ui/kit/` (21 Komponenten + `mod.rs`) | 22 | 4.026 | 161 | |
| **`ui/` gesamt** | **35** | **6.067** | **266** | |
| **Summe** | **82** | **30.899** | **569** | plus `src/tests_e2e.rs` (41 Tests, 2.702 pure) |

Rohzeilen gesamt: 47.126. Test-only in `app/`: `app/tests/` (1.182) und
`app/refine/tests.rs` (1.199); inline `#[cfg(test)]`-Module sind oben bereits
abgezogen (z. B. `overlay/mod.rs` 1.537 Testzeilen, `ui/markdown.rs` 469).

### 1.2 `app/` Root

| Datei | pure | Zweck | Schnittstelle (wesentlich) | Nutzer |
|---|---:|---|---|---|
| `mod.rs` | 3.163 | App-Kern: Zustand, Event-Dispatch, Key/Mouse-Routing, Refine-Session-Lebenszyklus, Run-/Kapitelbuchhaltung, Import/Export-Start, Settings-Speichern, Onboarding, Render/Chrome, Recovery |
| `screens.rs` | 10 | Fassade: `pub mod` der 10 Screen-Dateien | – | `app/mod.rs` |
| `flows.rs` | 4 | Fassade: `pub mod import_flow, progress, qa, settings_defs` | – | `app/mod.rs` |
| `input.rs` | 4 | Fassade: `action_table, actions, bindings, keys` | – | `app/mod.rs` |
| `refine.rs` | 25 | Fassade `RefineScreen` + Re-Exports der Refine-Submodule | `RefineScreen`, `parse_scope`, `MentionTarget` | `app/mod.rs`, `agents/` |
| `tests.rs` | 9 | Testmodul-Wurzel für `app/tests/` | – | `cargo test` |

`App` (Zeilen 523–632) hält ~60 Felder aus allen Domänen: Screens, Overlay,
Config, Theme, Clients, Run-Control, Queue, Lockfile, Checkpoints, Log,
Clipboard-Request, Zones/Focus/Hover, Refine-Kanäle/Sessions. `impl App`
läuft von 649 bis 3823 (~3.170 Zeilen) und wird in vier weiteren Dateien
fortgesetzt (`input/actions.rs`, `screens/{projects,translation,translate_batch}.rs`).

### 1.3 `app/screens/` (8.248 pure, 93 Tests)

| Datei | pure | Zweck | Nutzer |
|---|---:|---|---|
| `shelf.rs` | 567 | Shelf/Projekt-Picker (Screen) | `app/mod.rs` |
| `project.rs` | 1.224 | Projekt-Dashboard: Kapitelbaum, Side-Panels, Detailkarte, Marks; enthält geteilte Helfer `tally_chapters`, `counts_as_done`, `translatable` | `app/mod.rs`, `shelf.rs`, `translation.rs` |
| `projects.rs` | 528 | **`impl App`**: Projekt öffnen/aktivieren, Volumes/Kapitel verwalten, Bilder refreshen, Projekt löschen, Reader-Navigation, Queue-Panel |
| `translate.rs` | 1.489 | Live-Run-Screen: Serial- **und** Pool-Zustand, Agentenzeilen, Vorschau, Thought-Panel, Pipeline-Render |
| `translate_batch.rs` | 243 | **`impl App`**: Multi-Volume-Plan und -Start, Fortschritts-Reset |
| `translation.rs` | 480 | **`impl App`**: Einzel-/Volume-/Projekt-Run-Start |
| `reader.rs` | 1.485 | Reader/Diff: Source↔Translation-Panes, Scroll-Sync, Suche, Annotationen, Bookmarks, Review-Highlights |
| `lexicon.rs` | 1.398 | Lexikon-Screen + `EditForm` für Glossary/Characters/Style |
| `lexicon_defs.rs` | 387 | Deklarative Felddefinitionen des Lexikon-Formulars (`ORDER`, `Def`, `LexField`) |
| `refine_blocks.rs` | 447 | Refine-Transkript als adressierbare Blöcke; **nur** von `app/refine/` genutzt |

`projects.rs`, `translate_batch.rs`, `translation.rs` beginnen mit
`//! ... methods on App (moved verbatim from app/mod.rs; behavior unchanged)`
und `use crate::app::*;` — es sind App-Erweiterungen, keine Screens.

### 1.4 `app/overlay/` (5.152 pure, 64 Tests)

| Datei | pure | Zweck | Schnittstelle |
|---|---:|---|---|
| `mod.rs` | 1.731 | `Overlay`-Enum (20 Varianten inkl. `None`), Konstruktoren, `handle_key`/`handle_mouse_zones`, je Overlay ein Key-Handler, Hints, freie Helfer |
| `state.rs` | 1.573 | Zustandstypen aller Overlays: `SettingsState` (~900 Zeilen Getter/Save-Mapping), `SynopsisState`, `ImportState`, `PaletteState`, Reader-States, `ExportState`, `ThemePickerState` |
| `render.rs` | 1.443 | `impl Overlay { render }`: pro Variante eine Render-Funktion über `kit::Modal`/`kit::Ui` |
| `model_picker.rs` | 405 | Modell-Picker innerhalb der Settings (Filter, Provider-Zyklus, Bestätigen) |

`Overlay` wird nur von `App` gehalten und gerendert; `qa`, `settings_defs`,
`ui::input`, `ui::kit` sind die Abhängigkeiten. 56 der 64 Overlay-Tests
liegen in `mod.rs`, `state.rs` hat 3, `render.rs` 2, `model_picker.rs` 3.

### 1.5 `app/refine/` (4.225 pure, 59 Tests)

| Datei | pure | Zweck |
|---|---:|---|
| `screen.rs` | 399 | `RefineScreen`-Zustand, Turn-/Session-Lebenszyklus, `on_app_event` |
| `input.rs` | 531 | Key-/Mouse-Handling inkl. Approval-Karte |
| `scope.rs` | 207 | `@`-Mentions und Slash-Scope; `parse_scope` wird auch von `agents/` genutzt `[Peer]` |
| `session_ui.rs` | 333 | Ask-Session-Zustand und Fragekarte |
| `popup.rs` | 278 | Mention-/Slash-Popup |
| `transcript.rs` | 299 | Block-Cursor, Folding, Scrollen, Transkript-Render |
| `chrome.rs` | 342 | Toolbar, Hints, Frame-Layout, Approval-Modal, Statusband |
| `panels.rs` | 509 | Subagent-Panels und -Eingaben |
| `picker.rs` | 128 | Session-Picker |
| `tests.rs` | 1.199 | test-only |

### 1.6 `app/input/` (1.110 pure, 26 Tests)

| Datei | pure | Zweck |
|---|---:|---|
| `action_table.rs` | 223 | Ein Deklarationsmodell pro Screen-Kommando: `Accel`, `Placement`, `Kind`, `Act`, `OpenMenu`, `hit`, `from_zone` |
| `actions.rs` | 544 | `App::apply`: der einzige Mutations-Funnel für `Action` |
| `bindings.rs` | 159 | Doku-Kopie der globalen/Zeiger-/Navigations-Bindings |
| `keys.rs` | 184 | Laden/Binden der User-Keybindings (`~/.config/honya/keybindings.json`) |

`ui/kit/{menu,toolbar}.rs` importieren `Act`/`Placement`/`Kind` direkt aus
`app/input/action_table.rs` (§2.5).

### 1.7 `app/flows/` (1.700 pure, 13 Tests)

| Datei | pure | Zweck | Nutzer |
|---|---:|---|---|
| `import_flow.rs` | 675 | Async-Import-Treiber (EPUB/MarkItDown), Image-Refresh, HTML-Parsing-Helfer | `app/mod.rs`, `headless.rs` |
| `progress.rs` | 286 | Fortschritt/Recovery/Run-History/Glossary-Delta/Listen-Previews + Refine-Export-Markdown + Pfad-Helfer (`working_root`, `slugify`) | `app/mod.rs`, `overlay/`, `screens/`, `headless.rs` |
| `qa.rs` | 166 | QA-Report-Aggregation aus Disk-Signalen + Live-Status | `overlay/`, `screens/` |
| `settings_defs.rs` | 573 | `SField` (55 Felder), `ORDER`, `Def`/`Group`/`Kind`-Metadaten | `overlay/`, `tests_e2e` |

### 1.8 `app/tests/` (1.182 pure, 48 Tests)

`action_table_tests`, `clipboard_tests`, `completeness_tests`,
`image_refresh_tests`, `img_src_tests`, `live_settings_tests`,
`mouse_tests`, `palette_context_tests`, `project_width_tests`.

### 1.9 `ui/` Root (2.041 pure, 105 Tests)

| Datei | pure | Zweck |
|---|---:|---|
| `mod.rs` | 12 | Fassade über 12 Module |
| `chrome.rs` | 364 | Persistenter Rahmen: Breadcrumb, Tabbar, Toast, Shortcut-Bar, `StatusTally` |
| `markdown.rs` | 834 | Markdown→ratatui über termimad: Render, Cache, Highlight, Vorverarbeitung, Inline-Parser, Tabellen |
| `glyphs.rs` | 168 | Glyph-Tabelle mit ASCII-Fallback und gepinnter Breite |
| `glyphs_nerd.rs` | 52 | Nerd-Font-Overrides |
| `text.rs` | 125 | Spaltenbreite/Truncation, Thai-Sicherheit |
| `input.rs` | 228 | Cursor-bewusste Textfeld-Bearbeitung (`EditOpts`, `handle`, `caret_halves`) |
| `mouse.rs` | 55 | Normalisierung `MouseEvent` → `MouseInput` |
| `layout.rs` | 32 | `Skeleton` (Header/Tabs/Rule/Body/Toast/Footer) |
| `widgets.rs` | 66 | `LineGauge`, Status-Zelle, Frame-basierte Scrollbars |
| `diff.rs` | 76 | Zeilen-Diff (LCS) für Reader-Vergleich |
| `clipboard.rs` | 29 | OSC-52-Clipboard |

### 1.10 `ui/kit/` (4.026 pure, 161 Tests)

21 Komponenten + Fundament: `ctx` (`Ui`), `zones` (Zonen-Registry), `focus`
(Fokus/Hover), `tokens` (Spacing/Breakpoints/`Metrics`), `style`
(Interaktions-Looks), `modal` (einziger Modal-Rahmen inkl. Fokus-Trap),
`form`, `list`, `table`, `picker`, `menu`, `toolbar`, `tabs`, `button`,
`badge`, `card`, `progress`, `shortcuts`, `editor`.

Das Kit ist in sich konsistent: eine Komponente zeichnet und registriert im
selben Aufruf, alle Breiten laufen über `ui::text`, kein App-Zustand außer den
Importen aus §2.5.

### 1.11 Wer nutzt `app/` und `ui/`?

- `main.rs`: `App`, `app::keys::Bindings`, `ui::glyphs`, `ui::clipboard`.
- `headless.rs`: `app::flows::{progress,import_flow}` (kein TUI).
- `agents/`: `app::refine::scope` (`MentionTarget`, `parse_scope`) und
  `ui::text` (`excerpt`, `truncate_cols`) `[Peer]`.
- `epub/transform/relink.rs`: hat HTML-Helfer aus `app/flows/import_flow.rs`
  kopiert (§2.4).
- `tests_e2e.rs`: mehrheitlich App/UI/Recovery (`[Peer]`: Settings/UI
  :37–666, Onboarding/Shelf :668–822, Recovery :824–1480, EPUB :1482–1752,
  QA :1754–2076, Pipeline :2078–2686, Refine :2688–3010, Bindings :3012–3078).

## 2. Befunde

### 2.1 Zu groß (> 700 pure LOC, AGENT.md §2.2)

| Datei | pure | roh | `#[test]` | Einordnung |
|---|---:|---:|---:|---|
| `app/mod.rs` | 3.163 | 3.832 | 0 | God-Objekt; §2.2 `[MONOLITH]` |
| `app/overlay/mod.rs` | 1.731 | 3.756 | 56 | §2.2 `[MONOLITH]` |
| `app/overlay/state.rs` | 1.573 | 2.155 | 3 | §2.2 `app/overlay/*` |
| `app/screens/translate.rs` | 1.489 | 2.356 | 18 | §2.2 „split pending" |
| `app/screens/reader.rs` | 1.485 | 2.223 | 16 | §2.2 „split pending" |
| `app/overlay/render.rs` | 1.443 | 1.678 | 2 | §2.2 `app/overlay/*` |
| `app/screens/lexicon.rs` | 1.398 | 1.992 | 12 | §2.2 „split pending" |
| `app/screens/project.rs` | 1.224 | 2.159 | 23 | §2.2 „split pending" |
| `ui/markdown.rs` | 834 | 1.567 | 47 | §2.2 „split pending" |

Für `app/ui` ist die AGENT.md-§2.2-Liste damit vollständig bestätigt: keine
überlange Datei fehlt, keine der genannten ist inzwischen unter 700.
Zusätzlich test-only über der Grenze (von §2.2 als akzeptiert markiert):
`app/refine/tests.rs` 1.199 pure.

**Nahe der Grenze (kein Verstoß, Wachstum stoppen):** `import_flow.rs` 675,
`kit/form.rs` 666, `settings_defs.rs` 573, `shelf.rs` 567, `actions.rs` 544,
`refine/input.rs` 531, `projects.rs` 528, `refine/panels.rs` 509.

### 2.2 Tot / verwaist

- **`AppEvent::ChapterQueued` hat keinen Producer.** Deklariert in
  `model/events.rs:24`, einziger weiterer Treffer der Match-Arm
  `app/mod.rs:885`. Grep `ChapterQueued` über `src/` = 2 Treffer
  (Definition + Arm), 0 Konstruktoren. Entweder fehlt ein Sender oder
  Variante + Arm können weg. `[Peer]`-relevant für `model/`.
- **Keine toten Enum-Varianten in `app/`/`ui/`.** Skript über alle `enum`-Bodies
  in `app/`/`ui/`: 0 Varianten mit ≤1 Vorkommen in `src/`.
- **Keine `#[allow(dead_code)]`-Verstecke** in `app/`/`ui/` (Grep = 0;
  nur drei `#[allow(unused_imports)]` auf den Kompatibilitäts-Fassaden
  `app/mod.rs:15,17,19`).
- `app/screens/refine_blocks.rs` ist nicht tot, aber nur von `app/refine/`
  erreichbar (Grep `refine_blocks`: 5 Nutzer, alle in `app/refine/`) §2.5.
- `app/overlay/model_picker.rs` ist nicht tot (3 Tests, von `overlay/mod.rs:26`
  eingebunden), fehlt aber in AGENT.md §3 §2.6.

### 2.3 Veraltet / inkonsistent

1. **Gemischter Render-Vertrag.** Top-Level `render` aller Screens geht über
   `kit::Ui`, aber zahlreiche Helfer nehmen weiter `f: &mut Frame`:
   `project.rs:646,822,849,931`, `translate.rs:884,1068,1087,1171,1460`,
   `reader.rs:841,883,1038,1105`, `lexicon.rs:1114,1146`, dazu
   `ui.frame`-Escape-Hatches (`project.rs:581,637`, `reader.rs:473,996`,
   `translate.rs:866`, `lexicon.rs:1023,1042`). Die Migration auf das Kit ist
   halb abgeschlossen; zwei Render-APIs nebeneinander.
2. **`human_size` formatiert unterschiedlich.** `overlay/state.rs:111–124`
   (B/KB/MB/GB, „1.0 KB") vs. `screens/shelf.rs:656–664` (nur MB/KB,
   < 1 MB → „… KB"). Gleiche Information, zwei Ausgaben; 500 B erscheinen im
   Overlay als „500 B", im Shelf als „0 KB".
3. **`ParallelLookahead` ist als „Legacy serial path only (review mode
   Always)" dokumentiert** (`settings_defs.rs:407–409`), bleibt aber im
   Pool-Default sichtbar und wird gespeichert. Abhängig vom Pipeline-Zielbild
   (Q1/K3), nicht final priorisierbar.
4. **`TranslateScreen` hält Serial- und Pool-Zustand parallel**:
   `agent_lines: [String; 3]` (Orchestrator/Translator/Reviewer),
   `active_agent`, `chunk` neben `pool_inflight`, `pool_active/max/done`
   (`translate.rs:54–112`). Bei Pool-only (Q1) fallen die Serial-Felder.
5. **Glob-Importe in Prod:** `use crate::app::*;` in `screens/projects.rs:4`,
   `translate_batch.rs:4`, `translation.rs:4` verstecken die Abhängigkeiten
   genau der Dateien, die ohnehin falsch einsortiert sind.
6. **Status-Vokabular dreifach:** `progress::status_tag` (Kurz-Tags),
   `project::status_word` (Wörter) und `theme::status_glyph[+_cell]`
   (Glyphen) mappen denselben `ChapterStatus` unabhängig.
7. **`project_progress` (`project.rs:1372`) vs `project_prose_progress`
   (`flows/progress.rs:95`)** — zwei Fortschrittsbegriffe (alle Kapitel vs.
   nur Prosa/Config-bewusst), die je nach Aufrufer divergieren können.

### 2.4 Dupliziert (belegt)

| Duplikat | Fundstellen | Beleg / Risiko |
|---|---|---|
| HTML-Helfer | `app/flows/import_flow.rs:677–771` (`count_internal_xhtml_links`, `body_class`, `extract_attr`, `collect_img_srcs`) vs. `epub/transform/relink.rs:232–279` (erste drei privat) | Grep: jede Funktion 2 Definitionen; relink-Kommentar: „Mirrors of the App import helpers … keep the logic in sync". `extract_attr` divergiert bereits (relink lowercased nicht vor `find`, app behandelt unquoted Werte anders). **Cross-Area (epub/).** |
| `working_root` | `app/flows/progress.rs:269–271` vs. `app/screens/shelf.rs:666–668` | Identische Implementierung; `shelf.rs:454` nutzt die lokale Kopie, die kanonische nutzen u. a. `app/mod.rs`, `input/actions.rs`, `screens/projects.rs` und `headless.rs:554`. |
| `human_size` | `app/overlay/state.rs:111` vs. `app/screens/shelf.rs:656` | s. §2.3.2; Konsumenten `overlay/render.rs:520,1293`, `shelf.rs:342`. |
| `render_scrollbar` | `ui/widgets.rs:49–64` (Frame, zustandslos) vs. `ui/kit/list.rs:281–319` (Ui, registriert dragbare Zone) | Gleicher Zweck, zwei APIs; widget-Version: `lexicon.rs:1147`, Reader/Translate/Refine-Panels; kit-Version: `form.rs:251`, `table.rs:295`. |
| `accel_style` | `ui/kit/button.rs:153–165` vs. `ui/kit/menu.rs:230–239` | Fast identische Dim-/Bg-Logik; Konsolidierung in `kit/style.rs`. |
| `find_chapter` | `app/mod.rs:1946` (App-Methode) vs. `screens/project.rs:1229` (freie Funktion) | Gleiche Suche über `ActiveProject.project.volumes`, unterschiedliche Signatur. |

### 2.5 Falsch platziert / Grenzverletzungen

**Innerhalb `app/` (Feature-Logik in der falschen Schublade):**

1. `screens/{projects,translate_batch,translation}.rs` sind `impl App`
   (~40 Methoden, zusammen ~1.250 pure) unter „Full-screen TUI views".
2. `screens/refine_blocks.rs` gehört zu `refine/` (einzige Nutzer dort).
3. `flows/progress.rs` enthält Refine-Export-Formatierung
   (`refine_session_to_markdown:11`, `refine_session_title:59`), Pfad-Helfer
   (`working_root:269`, `slugify:287`) und System-One-Beschreibung
   (`describe_system_one:79`).
4. `flows/import_flow.rs` enthält EPUB/HTML-Parsing (`:677–771`) und
   Metadata-Schreibung (`insert_metadata:670`).
5. Refine-Lebenszyklus liegt in `app/mod.rs:1307–1724` (400 Zeilen), obwohl
   `RefineScreen` in `refine/` lebt.
6. Settings sind über sechs Dateien verteilt: Definition
   (`flows/settings_defs.rs`), Zustand/Getter/Save-Mapping
   (`overlay/state.rs:680–1683`), Key-Handling (`overlay/mod.rs:1158–1323`),
   Render (`overlay/render.rs:937–1187`), Modell-Picker
   (`overlay/model_picker.rs`), Persistenz (`app/mod.rs:3071–3260`).
   Settings sind kein Overlay-Konzern, sondern ein eigener Bereich.
7. `app/overlay/mod.rs` enthält Fachlogik von Import, Settings, Reader, QA,
   Welcome, Export und Theme in einer 1.731-pure-Datei; das Overlay ist Host
   und Feature zugleich.

**Grenze `app/` ↔ `ui/`:**

8. **`ui/` importiert `app/`-Typen** (Produktion): `ui/chrome.rs:15`
   `app::Screen`, `ui/kit/menu.rs:19` `app::action_table::{Act, Placement}`,
   `ui/kit/toolbar.rs:19` `app::action_table::{Act, Kind, OVERFLOW_ID,
   Placement}`; test-only `ui/kit/zones.rs:17` `app::Screen`. Dazu kennt
   `ui/kit/zones.rs:25` Chrome-Semantik (`Tab`-Zone = Screen-Diskriminante) und
   `ZoneKind::{Tab,Crumb,Tally,Hint,ToastClose,ToastBody}` sind App-Chrome,
   nicht generische Controls.
9. **`headless.rs` importiert `app::flows`**: `progress::{
   chapter_complete_on_disk, slugify, working_root}` (`headless.rs:169,553,
   554`) und `import_flow::run_import` (`:567`). `app/flows` ist damit de facto
   eine Core-Schicht, nicht TUI. **Cross-Area (Root/headless).**
10. **`agents/` importiert `app::refine::scope` und `ui::text`** `[Peer]`:
    `agents/refine.rs:16`, Nutzung `agents/refine/turns.rs:26,462,477`;
    `ui::text` in `pipeline/attempt.rs:14`, `guard/audit/rules.rs:9`,
    `lexicon/tools/lookup.rs:27`. Richtung Agenten → UI-Schicht ist invertiert.

### 2.6 Fehlend verankert (AGENT.md §3-Abgleich)

Die TUI-Zeile in §3 nennt `app/mod.rs`, alle 10 Screen-Dateien, `input/*`,
`flows/*`, `tests/`, `overlay/{mod,state,render}.rs`, `refine.rs` +
`refine/{9 Module}`, `ui/{glyphs,glyphs_nerd}.rs (+kit/)`. Nicht verankert:

- `app/overlay/model_picker.rs`
- `ui/chrome.rs`, `ui/clipboard.rs`, `ui/diff.rs`, `ui/input.rs`,
  `ui/layout.rs`, `ui/markdown.rs`, `ui/mouse.rs`, `ui/text.rs`,
  `ui/widgets.rs`

(9 UI-Dateien, 1 App-Datei). `app/refine/tests.rs` ist test-only und
braucht keinen §3-Eintrag. `theme/` hat gar keinen §3-Anker `[Peer]`.

### 2.7 Settings-/Zustands-Sprawl und tote UI-Zustände

- **Settings-Teilmengen driften zwischen den Frontends** `[Peer]`: laut
  llm/model-Audit fehlen `parallel_lookahead`, `parallel_chapters`,
  `worker_stagger_ms` in TUI **und** WebUI; `extra_lanes`/`fallback_models`
  gibt es nur in der TUI; `service_tier`, `prepass_extract`,
  `coherence_check`, `bilingual_epub`, `retry_*`, `loop_stall_secs`,
  `request_timeout_secs`, `max_chapter_retranslates` nur im WebUI.
  `AppConfig.egress` ist in keinem Frontend verdrahtet (nur per Hand-Edit).
- **Tote UI-Zustände:** keine belegt (§2.2). Die 55 `SField`-Varianten sind
  über exhaustive Matches erzwungen; `save_action` (`state.rs:1613`) und
  `system_one` (`:1671`) lesen die Arbeitskopie vollständig.
- **Ein Testnetz-Defizit:** `overlay/state.rs` (1.573 pure, das komplette
  Settings-Mapping) hat 3 eigene Tests; die Abdeckung kommt aus
  `overlay/mod.rs` (56) und `tests_e2e` (41).

### 2.8 Abhängig vom Pipeline-Zielbild (agents-Entwurf, Owner Q1 offen)

Diese Kandidaten sind **nicht final priorisiert**; Sinnhaftigkeit hängt an
`docs/plan/agents.md` §3.3 (Q1–Q5) im Branch `plan-agents`.

| Kandidat | Ort | Abhängigkeit |
|---|---|---|
| Serial-/Reviewer-UI-Zustand (`agent_lines`, `active_agent`, `chunk`) | `screens/translate.rs:54–112` | Q1 (Pool als einzige Engine), K3 |
| `SField::ParallelLookahead` | `flows/settings_defs.rs:404–409` | Q1/K3 (Lookahead nur serial) |
| `SField::ReviewModeField` | `settings_defs.rs:424–430` | Q1 (Reviewer als optionale Stufe) |
| `SField::OrchestratorModeField` | `settings_defs.rs:431–437` | Q4 (Presync structured-only) |
| `SField::SystemOneEnabled`, `Gate*`, `Feat*` | `settings_defs.rs:480–556` | Q2 (SystemOne nach Nachweis) |
| `SField::PrepassExtract` | `settings_defs.rs:458–464` | K9 (Prepass-Flag) |
| `SField::CoherenceCheck` | `settings_defs.rs:465–471` | K8 (Coherence-Sweep) |
| `SField::ParallelWorkers`, `WorkerStaggerMs` | `settings_defs.rs:410–423` | Q1/Pool |
| `describe_system_one` | `flows/progress.rs:79` | Q2 |
| Prepass-/Reviewer-/Looping-Event-Behandlung | `app/mod.rs:874–1035` | Q1/Q4 |

Unabhängig davon bleiben alle Totholz-, Duplikat- und >700-LOC-Befunde normal
priorisiert.

## 3. Zielbild

### 3.1 Grenzregeln `app/` ↔ `ui/`

1. **`ui/` kennt keine `app/`-Typen.** `Screen`, `Act`, `Placement`, `Kind`,
   `Accel` sind Kommando-/Chrome-Metadaten, keine App-Semantik: sie wandern
   nach `ui/command.rs` (reine Daten + `hit`/`from_zone`), `app/` konsumiert
   sie. `ui::chrome` bekommt `TabSpec`/`Crumb`-Daten statt `Screen`;
   `ZoneKind` verliert die Chrome-Varianten (die ziehen nach `ui::chrome`).
   Alternative (gleichwertig): `ui/` bleibt komplett dumm und bekommt
   vorgerenderte Labels; dann entfällt `Act` im Kit ganz. Empfehlung: erste
   Variante, weil das Kit heute schon `Act`-fähig ist.
2. **Richtung:** `ui → (nichts in app)`, `app → ui`, `app → model/workspace/
   llm/agents`, `agents → model/llm/workspace` (nicht `app`/`ui`).
3. **Screens sind Views:** Sie halten Layout, lokale Navigation, Fokus und
   Maus-Hit-Testing. Alles, was Disk, LLM, Config, Queue oder Run-Control
   anfasst, ist eine Methode auf `App` oder ein Flow.
4. **Ein Status-Vokabular:** `status_word`/`status_tag`/`status_glyph`
   werden zu einer Quelle (Label + Glyph) in `ui` oder `model`.
5. **Eine Render-API:** `kit::Ui` überall; `&mut Frame` nur noch hinter einem
   expliziten, dokumentierten `Ui::raw()` für komplexe Panes.

### 3.2 Soll-Struktur

```text
ui/
  mod.rs
  command.rs        Act/Accel/Placement/Kind + hit/from_zone   (aus app/input)
  chrome.rs         Header/Tabs/Toast/Footer aus TabSpec/Crumb/StatusTally
  layout.rs  mouse.rs  clipboard.rs  diff.rs
  text.rs           Breite/Truncation/Thai (oder Root-text/, s. Owner-Entscheid)
  glyphs.rs  glyphs_nerd.rs
  markdown/
    mod.rs          Render + RenderCache (Public API)
    preprocess.rs   shoya-spezifische Vorverarbeitung
    inline.rs       Emphasis/Link/Code-Parser
    table.rs        Tabellen-Layout
    highlight.rs    Highlight/Matching
  widgets.rs        nur noch, was das Kit nicht kann (Ziel: löschen)
  kit/              21 Komponenten, unverändert generisch
app/
  mod.rs            Types (Screen/Action/Toast/ActiveProject) + App + new
  events/
    mod.rs          on_app_event-Dispatch
    run_state.rs    Kapitel-/Run-Buchhaltung, Checkpoints, Recovery
  router/
    mod.rs          on_key/on_mouse/route_*/menu_*
  sessions/
    project.rs      open/activate/rescan/delete (aus screens/projects.rs)
    refine.rs       Refine-Lebenszyklus (aus app/mod.rs)
  runs/
    single.rs       Run-Start (aus screens/translation.rs)
    batch.rs        Multi-Volume (aus screens/translate_batch.rs)
    queue.rs        Queue-Panel/Resync (aus screens/projects.rs)
  settings/
    defs.rs         SField/ORDER/Def
    state.rs        SettingsState + Getter + save_action
    save.rs         App::save_settings + refresh_models
    picker.rs       model_picker
  overlays/
    host.rs         Overlay-Enum + Dispatch + Hints
    settings.rs  import.rs  reader.rs  qa.rs  export.rs  welcome.rs
    synopsis.rs  palette.rs  theme.rs  log_help_about.rs
    render/         pro Overlay-Familie eine Render-Datei
  refine/
    mod.rs  blocks.rs (aus screens/)  screen.rs  input.rs  scope.rs
    session_ui.rs  popup.rs  transcript.rs  chrome.rs  panels.rs  picker.rs
  input/
    action_table.rs (Handler-Registry bleibt)  actions.rs  bindings.rs  keys.rs
  flows/            Core-Use-Cases, auch von headless genutzt
    import/  progress.rs  recovery.rs  qa.rs  paths.rs
  screens/          nur echte Views
    shelf.rs  project.rs  translate.rs  reader.rs  lexicon.rs  lexicon_defs.rs
  tests/
```

### 3.3 Split-Vorschläge für die Riesen-Dateien

**`app/mod.rs` 3.163 → 10 Module (je ≤ 700):**

| Neues Modul | Inhalt (Zeilen heute) | ≈ pure |
|---|---|---:|
| `app/mod.rs` | Typen `Screen`/`Action`/`Toast`/`ActiveProject`/`PendingChapterRun`, `App`, `new`, Fassaden (27–88, 480–521, 523–648, 649–720) | ~470 (mit `Action` in eigener Datei ~210) |
| `app/action.rs` | `Action` + `Toast` + `show_overlay` (92–470, 480–521) | ~290 |
| `app/events/dispatch.rs` | `on_app_event` (866–1304) | ~410 |
| `app/events/run_state.rs` | Kapitel-/Run-Buchhaltung, Checkpoints, Recovery (1725–2070) | ~300 |
| `app/sessions/refine.rs` | Refine-Session-Lebenszyklus (1307–1724) | ~380 |
| `app/router/mod.rs` | `on_key`/`on_mouse`/`route_*`/`menu_*` (2082–2770) | ~520 |
| `app/settings/save.rs` | `save_settings` (3071–3260) + `refresh_models` (2794–2847) | ~230 |
| `app/flows/…` | `start_import`/`start_export` (2847–3071) | ~200 |
| `app/render.rs` | `render`/`render_body`/`crumb_segments`/`tally`/`footer_hints` (3572–3818) | ~210 |
| `app/onboarding.rs` + `app/notes.rs` | Sample/Onboarding (3260–3443), Reader-Notizen/Bookmarks (3492–3515) | ~175 |

**`app/overlay/mod.rs` 1.731 → 5 Module:** `host.rs` (Enum, Konstruktoren,
`is_input_capturing`, `uses_tab`, `handle_key`-Dispatch, 33–536) ~520;
`mouse.rs` (`handle_mouse_zones`, `move_caret_to`, `zone_action`, 537–814)
~280; `keys/{settings,import,reader,qa,synopsis,export,theme,palette,
welcome}.rs` (815–1659) ~700; `hints.rs` (1659–1905) ~180; `helpers.rs`
(1759–1975) ~120. Tests bleiben inline oder nach `overlay/tests.rs`.

**`app/overlay/state.rs` 1.573 → 6 Module:** `settings.rs` (680–1683) ~900 →
weiter in `settings/state.rs` + `settings/save.rs`; `synopsis.rs` (195–389);
`import.rs` (434–630); `palette.rs` (1707–1832); `reader.rs` (1832–1967);
`misc.rs` (ImportStep, HelpRow, ThemePicker, Export, Welcome, `human_size`).

**`app/overlay/render.rs` 1.443 → 6 Module:** `render/mod.rs` (Dispatch
50–96) ~120; `settings.rs` (937–1187); `import.rs` (1187–1408);
`welcome_image.rs` (411–529); `qa.rs` (529–703); `reader.rs` (350–411,
703–812); `synopsis.rs` (812–937); `export_theme.rs` (1448–1631);
`help_about_log.rs` (96–350).

**`app/screens/translate.rs` 1.489 → 4 Module:** `mod.rs` (Screen, Queue,
Keys, Actions, Run, Hints, 32–792 + 1574–1592) ~700; `event.rs`
(`on_app_event` + Chunk/Preview/Thought-Helfer, 207–541) ~330;
`render.rs` (`render` + Queue + Pipeline, 793–1460) ~450; `preview.rs`
(`render_preview` + Reasoning-/Thought-Zeilen, 1460–1724) ~200.

**`app/screens/reader.rs` 1.485 → 4 Module:** `mod.rs` (State, Keys, Mouse,
Actions, Run, Hints) ~550; `load.rs` (Workspace-Laden, Compare, Annotationen,
Bookmarks, 175–385) ~250; `render.rs` (Panes, Diff, Status, 463–1358) ~600;
`search.rs` + `helpers.rs` (Suche 644–724, Outline, Chunk-Zuordnung,
Annotationstext, 1501–1805) ~250.

**`app/screens/lexicon.rs` 1.398 → 4 Module:** `edit_form.rs` (`EditForm`,
36–282) ~250; `screen.rs` (State, Keys, Mouse, Actions, Run) ~450;
`render.rs` (Render-Header/-Tabelle/-Edit, 896–1338) ~350;
`helpers.rs` (Columns/Cells/Format/Parse/Filter, 1403–1628) ~200.

**`app/screens/project.rs` 1.224 → 4 Module:** `mod.rs` (State, Keys, Mouse,
Actions, Run, Hints) ~600; `rows.rs` (Row/TreeHit/Auswahl/Marks, 27–211 +
286–571) ~250; `render.rs` (Dashboard/Side/Context/Detail, 646–1101) ~350;
`helpers.rs` (Zeilen-Bauer, `find_chapter`, `tally_chapters`,
`counts_as_done`, `translatable`, 1115–1430) ~200.

**`ui/markdown.rs` 834 → 5 Module:** `mod.rs` (Render + Cache, 51–175);
`preprocess.rs` (618–904); `inline.rs` (485–609, 693–810,
904–1020); `table.rs` (323–379); `highlight.rs` (176–283). Tests (1.022–1567)
bleiben als `markdown/tests.rs`.

## 4. Massnahmenliste

Aufwand S/M/L; Risiko = Verhaltens-/Regressionsrisiko; Testnetz = heute
vorhandene Tests, die die Änderung abdecken.

### 4.1 Sofort sicher (kein Verhaltensrisiko)

| # | Massnahme | Aufwand | Risiko | Testnetz |
|---|---|---|---|---|
| A1 | `working_root`-Kopie in `shelf.rs:666` löschen, kanonische aus `flows::progress` nutzen | S | keins | Shelf-Tests + e2e |
| A2 | `human_size` vereinheitlichen (eine Impl in `ui::text`, Overlay-Format als Referenz) | S | keins | Overlay-Render-Tests, Shelf-Tests |
| A3 | `accel_style` in `kit/style.rs` konsolidieren | S | keins | Kit-Tests 161 |
| A4 | `refine_blocks.rs` von `screens/` nach `refine/blocks.rs` verschieben (nur Pfad) | S | keins | Refine-Tests 59 |
| A5 | `impl App`-Dateien `projects/translation/translate_batch.rs` von `screens/` nach `app/sessions/` bzw. `app/runs/` verschieben; `use crate::app::*` durch explizite Importe ersetzen | S/M | keins (reine Verschiebung) | e2e 41 + app/tests 48 |
| A6 | `ChapterQueued`-Arm und Variante entfernen **oder** fehlenden Sender benennen (mit model-Peer abgleichen) | S | keins | Compiler + e2e |
| A7 | AGENT.md §3 um `overlay/model_picker.rs` + 9 `ui/`-Dateien ergänzen | S | keins | – (Doku) |
| A8 | `refine_session_to_markdown`/`refine_session_title` von `flows/progress.rs` nach `refine/` verschieben | S | keins | Refine-/Export-Tests |
| A9 | Ein Status-Vokabular zentralisieren (`status_tag`/`status_word`/`status_glyph`) | S/M | klein | project/reader/progress-Tests |
| A10 | `find_chapter`-Doppelung: App-Methode delegiert an freie Funktion | S | keins | project-Tests |

### 4.2 Umbau mit Risiko (nach Owner-Go je Punkt)

| # | Massnahme | Aufwand | Risiko | Testnetz / Auflage |
|---|---|---|---|---|
| B1 | `app/mod.rs` in die Module aus §3.3 aufteilen (schrittweise, je Modul ein Commit) | L | mittel-hoch | app/tests 48 + e2e 41; nach jedem Schritt `cargo test --lib app::` |
| B2 | `overlay/{mod,state,render}.rs` aufteilen | L | mittel | overlay 64 + e2e Settings/Recovery |
| B3 | `screens/{translate,reader,lexicon,project}.rs` aufteilen | L (4×M) | mittel | jeweilige Inline-Tests (18/16/12/23) |
| B4 | `ui/markdown.rs` aufteilen | M | klein-mittel | 47 Inline-Tests |
| B5 | Settings-Subsystem in `app/settings/` zusammenführen (aus `flows/settings_defs`, `overlay/{state,render,mod,model_picker}`, `app/mod.rs`) | M/L | mittel | overlay 64 + e2e Settings + `live_settings_tests` |
| B6 | Render-API vereinheitlichen: alle Helfer auf `kit::Ui`, `&mut Frame` nur über `Ui::raw()` | M | mittel | Screens-Tests + Snapshot-lose Render-Tests |
| B7 | `ui/command.rs` einführen und `app/`-Importe aus `ui/` entfernen | M | mittel | Kit 161 + Chrome-Tests |
| B8 | Refine konsolidieren: Blocks, Session-Lebenszyklus, UI an einem Ort | M | mittel | refine 59 + e2e Refine |
| B9 | `flows::progress` in `progress/recovery/paths/refine_session` teilen | M | klein | app/tests + headless |
| B10 | `import_flow.rs` in `import/{driver,epub,images}.rs` teilen und HTML-Helfer nach `epub/` abgeben (Cross-Area) | M | klein-mittel | Import-Tests `img_src_tests`, e2e EPUB |
| B11 | `render_scrollbar` auf die Kit-Variante vereinheitlichen, sobald B6 durch ist | S/M | klein | Widget-/Kit-Tests |

### 4.3 Owner-Entscheid

| # | Entscheid | Optionen | Empfehlung |
|---|---|---|---|
| C1 | Heimat der geteilten Text-Helfer (`ui::text`, die `agents/` und `app/` nutzen) | (a) bleibt `ui::text`, `agents` darf `ui` (Regel aufweichen); (b) neues Root-`text/`-Modul; (c) nach `model/` | (b): UI-freies Text-Modul, beide Seiten importieren es; `ui::text` re-exportiert als Kompatibilität |
| C2 | `app/flows` als Core-Schicht (headless nutzt sie) | (a) bleibt in `app/`; (b) neues Top-Level `flows/`/`core/` | (b): `headless` soll nicht die TUI-Schicht importieren; mit Root-Peer abstimmen |
| C3 | `Act`-Modell | (a) nach `ui/command.rs`; (b) `ui` bekommt nur vorgerenderte Labels | (a) |
| C4 | `tests_e2e.rs` aufteilen (mehrheitlich App/UI) | Ko-Owner-Sache mit workspace-Peer; Split nach Bereichen (Settings/UI, Onboarding, Recovery, EPUB, QA, Pipeline, Refine, Bindings) | App/UI-nahe Testmodule nach `app/tests/` ziehen, Rest beim jeweiligen Bereich |

### 4.4 Abhängig vom Pipeline-Zielbild (agents-Entwurf, Owner Q1 offen)

Nicht final priorisiert; erst nach Q1–Q5 aus `plan-agents` §3.3 entscheiden:
Serial-/Reviewer-UI in `translate.rs` (Q1/K3), `ParallelLookahead`
(Q1/K3), `ReviewModeField` (Q1), `OrchestratorModeField` (Q4),
SystemOne/Gate/Feat-Settings (Q2), `PrepassExtract` (K9),
`CoherenceCheck` (K8), `describe_system_one` (Q2).

### 4.5 Testabdeckung und Lücken

- Vorhanden: app 303 Tests (davon 48 in `app/tests/`), ui 266, e2e 41
  (mehrheitlich App/UI). Gut abgedeckt: Kit (161), Overlay-Host (56),
  Refine (59), Screens (93).
- Lücken: `overlay/state.rs` (Settings-Mapping) nur 3 direkte Tests;
  `app/mod.rs` 0 Inline-Tests (Abdeckung nur über `app/tests` + e2e);
  `refine/screen.rs` 0 Inline-Tests (über `refine/tests.rs`);
  `ui/clipboard.rs` hat 0 Tests; der Aufrufer `drain_clipboard` ist in
  `app/tests/clipboard_tests.rs` abgedeckt, der OSC-52-Sink selbst nicht;
  `ui/widgets.rs` (4 Tests) und `ui/layout.rs` (3) sind dagegen abgedeckt.
- Nach jedem Split gilt: die bestehenden Tests bleiben unverändert gültig
  (reine Modulverschiebung), erst danach neue Tests für neu gezogene Grenzen.

## Anhang A: Belege (Kernkommandos)

- **LOC/Tests:** Perl-Einzeiler über `src/app/**/*.rs`, `src/ui/**/*.rs`
  (pure = Zeilen ohne Leerzeile/Kommentar/`#[cfg(test)]`-Modul; `#[test]`
  separat gezählt). Dateien, die selbst Tests sind, sind separat ausgewiesen.
- **Totholz AppEvent:** Perl-Census aller `enum`-Varianten + Grep
  `ChapterQueued` über `src/` = 2 Treffer (Definition, Match-Arm).
- **Tote Enum-Varianten:** Perl-Skript über alle `enum`-Bodies in
  `app/`/`ui/`, Vorkommen in ganz `src/` gezählt → 0 mit ≤ 1.
- **Duplikate:** Grep `human_size` (5 Treffer: 2 Def., 3 Nutzer),
  `working_root` (2 Def., Nutzer u. a. in `app/mod.rs`, `input/actions.rs`,
  `screens/{projects,shelf}.rs`, `flows/import_flow.rs`, `headless.rs`),
  `render_scrollbar` (2 Def. + Nutzer), `count_internal_xhtml_links|body_class|extract_attr`
  (je 2 Def.).
- **Grenze ui→app:** Grep `use crate::app` in `src/ui` → `chrome.rs:15`,
  `kit/menu.rs:19`, `kit/toolbar.rs:19`, `kit/zones.rs:17` (test-only).
- **Render-API:** Grep `f: &mut Frame` in `src/app/screens` → 16 Signaturen
  in project/translate/reader/lexicon.
