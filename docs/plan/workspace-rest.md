# Bereichs-Audit `workspace/` + `export/` + `ingest/` + `epub/` + `ops/` + `theme/` + Root-Dateien

Item 62, Phase 1 — **nur Plan, keine Codeänderung.** Branch
`Malte-Dzierzon/plan-rest`, Basis `9db7d70` (merge item 61), Stand 2026-12-17.

Peer-Pläne derselben Welle: `agents` (`ctx_7fda84a4cdd9`),
`app`+`ui` (`ctx_bf6a288d1573`), `llm`+`model`+`config`+`debug`
(`ctx_ce59c0462263`).

## 0. Methode

- **Pure LOC** = nicht-leere, nicht-Kommentar-Zeilen ausserhalb von
  `#[cfg(test)]`-Modulen (Inline-Testmodule bis zur schliessenden Klammer
  abgezogen). Testdateien (`*/tests.rs`, `tests_e2e.rs`) werden separat
  ausgewiesen und zählen nicht als Prod-Code.
- Zählung per Python-Skript über alle `src/**/*.rs`, gleiche Definition wie im
  agents-Plan (§0 dort).
- **Nutzer** = Treffer für `crate::<mod>` bzw. `<mod>::` über `src/**/*.rs`,
  ohne die eigenen Testdateien des Moduls. Zahlen sind Trefferzahlen, keine
  eindeutigen Aufrufer.
- Fläche gesamt: 87 Dateien, **31.103 Rohzeilen**, davon
  **19.123 pure LOC** (sieben Bereiche 15.354 + Root-Dateien 3.769).

| Bereich | Dateien | pure LOC | Rohzeilen |
|---|---:|---:|---:|
| `workspace/` | 37 | 8.247 | 13.221 |
| `export/` | 11 | 1.758 | 3.074 |
| `ingest/` | 6 | 1.129 | 1.812 |
| `epub/` | 18 | 2.388 | 4.380 |
| `ops/` | 3 | 1.045 | 2.240 |
| `theme/` | 3 | 787 | 1.540 |
| Root (`main/lib/headless/fs/lockfile/tests_e2e/model/ops/ingest`) | 9 | 3.769 | 4.836 |

---

## 1. Ist-Zustand

### 1.1 `workspace/` (37 Dateien, 8.247 pure)

`workspace/mod.rs` (86 pure) ist der Pfad-Resolver `Workspace { root, vol_dir }`
für **ein** Projekt und **ein** aktives Volume plus `slugify`. `domain/` hält
die Dateiformate (CHARACTERS/GLOSSARY/VOLUME/STYLE/PROJECT), `io/` die
Dateioperationen. Genutzt wird `workspace` **334× ausserhalb des Bereichs**,
davon in `agents/` 91 Treffer (Grenze unschärf).

| Modul | pure | Zweck / Schnittstelle | Hauptnutzer |
|---|---:|---|---|
| `mod.rs` | 86 | `Workspace::{new,vol_dir,raw,translated,reruns_dir,vol_rel,…}`, `slugify` | app, agents, headless, export |
| `domain.rs` | 22 | Facade + `cell`/`opt_cell` Tabellenhelfer | workspace-intern |
| `io.rs` | 12 | Facade + `require_json` | session, refine_session |
| `domain/characters.rs` | 19 | Facade über store/match/render | agents/lexicon, app/lexicon |
| `…/characters/store.rs` | 382 | load/upsert/merge/remove, Tombstones, `invalidate_stale` | agents, app |
| `…/characters/match.rs` | 416 | Tier-Matching, Merge-Helfer, Register-Regeln | store, agents |
| `…/characters/render.rs` | 241 | CHARACTERS.md-Tabelle + Prompt-Blurb | store, agents |
| `domain/glossary.rs` | 684 | load/upsert/replace/remove/get, `render_table`, Top-K-Blurb, Policy, Normalisierung | agents/lexicon, guard, app |
| `…/glossary/morphology.rs` | 234 | deutsches Morphologie-Matching + Context-Rules | guard, pipeline |
| `…/glossary/render.rs` | 118 | TH/EN/DE Prompt-Blurbs | pipeline |
| `…/glossary/memory.rs` | 30 | stabile IDs, Provenance | glossary |
| `…/glossary/curator_guard.rs` | 12 | automatische Curator-Writes | agents/lexicon |
| `domain/volume.rs` | 583 | VOLUME.md laden/schreiben, Run-History, Reruns, Bookmarks, Usage | app, agents |
| `domain/volume_bible.rs` | 312 | Map/Reduce-Prescan mit **LLM-Calls** → `digests.json`, `VOLUME_BIBLE.md` | agents/pipeline/flow, prepass |
| `domain/data_block.rs` | 181 | `honya:data`-Block lesen/schreiben, `atomic_write*` | 21 externe Dateien (export, agents, app) |
| `domain/consistency.rs` | 82 | Roster-Konsistenz für QA | app/flows/qa |
| `domain/kana.rs` | 120 | Kana→Romaji (namenssuche) | characters/match |
| `domain/lexicon_lock.rs` | 24 | Per-File-Mutex für GLOSSARY/CHARACTERS-Writes | characters/store, glossary |
| `domain/style.rs` | 14 | `append_note` an STYLE.md | app |
| `io/scan.rs` | 340 | Projekte/Volumes/Kapitel vom Disk scannen, Status ableiten | app, headless, agents/refine |
| `io/scaffold.rs` | 407 | Projektbaum + 5 Metadatendateien anlegen, Status/Titel sync | app/import, tests |
| `io/session.rs` | 290 | Crash-Recovery-Checkpoints pro Projekt | app, agents/refine |
| `io/sample.rs` | 191 | eingebettetes Beispielprojekt | app |
| `io/backlog.rs` | 33 | `backlog.json` für fehlgeschlagene Kapitel | pipeline/flow, app/qa |
| `io/refine_session.rs` | 244 | Refine-Chat- und Subagent-Checkpoints unter `.shoya/refine/` | app, agents/refine |
| `io/translation/{mod,body,io,markers}.rs` | 32+206+246+195 | Chunk-Marker, Append/Resume, Review-Banner, Prosa-Export | agents/pipeline, app/reader |
| `io/consistency_scan/{mod,scan,project}.rs` | 8+484+328 | Post-hoc-Drift-Scan (pure) + Disk/CLI/Reparaturen | `main.rs` CLI, app/qa |

Testdateien: `glossary/tests.rs` 606, `characters/store/tests.rs` 634,
`characters/match/tests.rs` 108, `characters/render/tests.rs` 66,
`consistency_scan/tests.rs` 255.

### 1.2 `export/` (11 Dateien, 1.758 pure)

Ein Weg: `book::gather_for_language` sammelt Kapitel → `export_volume`
(`export/mod.rs:66`) rendert je `ExportFormat::{Markdown,Epub,Docx}`
(`:25`) nach `<root>/exports/`, synchron in `spawn_blocking` (`:124`).
Aufrufer: `app/mod.rs`, `headless.rs`, `tests_e2e.rs`, `export/tests.rs`.

| Modul | pure | Zweck | Nutzer |
|---|---:|---|---|
| `mod.rs` | 126 | Orchestrierung, `ExportFormat`, `exports_dir` | app, headless |
| `book.rs` | 126 | `ExportBook`/`ExportChapter`, `gather_for_language` | export, headless, app |
| `blocks.rs` | 203 | Markdown-IR `Block`/`Inline`, `parse_blocks` | alle export-Renderer |
| `markdown.rs` | 36 | zusammengeführtes Buch-Markdown + Bilder | export/mod |
| `html.rs` | 85 | **XHTML-Body-Fragmente für EPUB**, `esc` | `export/epub/render`, `xhtml` |
| `docx.rs` | 325 | handgebautes OpenXML | export/mod |
| `epub/mod.rs` | 11 | Facade + Inline-Tests | export |
| `epub/render.rs` | 444 | Path A (Original-Klon + Patch) / Path B (Neubau), Telemetrie | export/epub |
| `epub/xhtml.rs` | 140 | OPF/nav/XHTML-Shell für Path B | render |
| `epub/assets.rs` | 44 | Asset-Endungen, Cover-Suche | render, xhtml |
| `tests.rs` | 218 | Roundtrip Export→Import, Telemetrie | — |

### 1.3 `ingest/` (6 Dateien, 1.129 pure)

| Modul | pure | Zweck | Nutzer |
|---|---:|---|---|
| `document_import.rs` | 598 | MarkItDown-Stil-Konverter (PDF/DOCX/HTML/CSV/XML/Text) + `split_markdown_chapters` | app/import, workspace/scan |
| `cleanse/mod.rs` | 13 | Facade, Regeln dokumentiert | epub, agents, app |
| `cleanse/markdown.rs` | 272 | DOM-Walk XHTML→Markdown, Titel-Erkennung | cleanse, epub |
| `cleanse/sanitize.rs` | 117 | PUA-Säuberung, Image-only-Erkennung, Post-Prozess | cleanse |
| `cleanse/gaiji.rs` | 69 | Gaiji-Inline-Glyphen | cleanse |
| `cleanse/ruby.rs` | 60 | Ruby/Furigana | cleanse |

`cleanse` wird über `crate::cleanse` (18×, u. a. `epub/parse/segment`,
`agents/pipeline`, `export/blocks`) konsumiert, nicht nur aus `ingest/`.

### 1.4 `epub/` (18 Dateien, 2.388 pure)

Richtung: **Import** (Extract/Parse/Segment) plus **Path-A-Patch für den Export**.

| Modul | pure | Zweck | Nutzer |
|---|---:|---|---|
| `mod.rs` | 114 | `EpubBook/ManifestItem/SpineEntry/Metadata/TocEntry`, `EpubError`, `ns` | export, app |
| `parse.rs` / `transform.rs` | 7 / 3 | Facades | — |
| `parse/import.rs` | 183 | Orchestrierung Extract→OPF→TOC→Media | app/import, relink |
| `parse/extract.rs` | 89 | zip-slip-sicheres Entpacken + OPF-Lokation | import |
| `parse/opf.rs` | 158 | OPF-XML | import |
| `parse/toc.rs` | 143 | nav.xhtml > NCX | import |
| `parse/segment/mod.rs` | 9 | Facade | import_flow |
| `parse/segment/split.rs` | 139 | `DocInput`, `LogicalChapter`, `segment_with_roles_for_source` | import_flow, relink |
| `parse/segment/toc_class.rs` | 107 | Heuristik `classify`/`DocClass`/`DocRole` | split, judge |
| `parse/media.rs` | 107 | Bilder nach `images/` kopieren, Rewrite-Maps | import |
| `parse/paths.rs` | 78 | Archiv-Href-Auflösung, `percent_decode` | import, extract |
| `transform/judge.rs` | 149 | System-One-Klassifikation der Spine | import_flow |
| `transform/relink.rs` | 228 | `.epub` aus dem Shelf als `original.epub` nachziehen | app/projects, **export/mod** |
| `transform/relink/tests.rs` | 273 | — | — |
| `transform/patch/mod.rs` | 16 | Facade | export |
| `transform/patch/inline.rs` | 388 | `patch_xhtml`, Escape, Typografie, Lang/Titel | `export/epub/render`, `export/{html,docx,xhtml}` |
| `transform/patch/title.rs` | 197 | OPF/nav/NCX-Titel-Sync | patch |

### 1.5 `ops/` (3 Dateien, 1.045 pure)

| Modul | pure | Zweck | Nutzer |
|---|---:|---|---|
| `update.rs` | 651 | Versions-Check, Stable/Dev-Self-Update, Ersatz der laufenden Exe | `main.rs`, app (Hintergrund) |
| `doctor.rs` | 273 | Terminal-Fähigkeiten (Farbe, Maus, Glyphenbreite, Locale) | `main.rs` |
| `install_launcher.rs` | 121 | `sha`-Launcher nach `~/.local/bin` (919 Rohzeilen, ~790 Testzeilen) | `main.rs` |

### 1.6 `theme/` (3 Dateien, 787 pure)

| Modul | pure | Zweck | Nutzer |
|---|---:|---|---|
| `mod.rs` | 537 | `Theme`/`Base`, Paletten, `ThemeId::build`, `ALL_THEMES`, Status-Glyphen, `panel_block` | app/ui (29 Treffer), `ops/doctor` (1) |
| `color.rs` | 65 | WCAG-Luminanz/Kontrast, Mischen/Elevate | theme |
| `quantize.rs` | 185 | Color-Depth-Erkennung + RGB→ANSI-Quantisierung | theme, doctor |

### 1.7 Root-Dateien

| Datei | pure | Rolle |
|---|---:|---|
| `main.rs` | 317 | CLI-Dispatch (update/doctor/debug-monitor/install-launcher/consistency-scan/headless/import/export), TUI-Loop, `present`, Help-Texte |
| `lib.rs` | 23 | Modulliste, Compatibility-Re-Exports (`:78-79`), `build_clients`, `tests_e2e`-Einbindung |
| `headless.rs` | 542 | Headless-Run, Import, Export, Projektwahl, Event-Drain, Signal-Handling |
| `fs.rs` | 52 | `ensure_parent_dir`, `atomic_write(path, bytes, mode)`, `basename` |
| `lockfile.rs` | 114 | PID-Lock `.honya.lock` pro Projekt |
| `tests_e2e.rs` | 2.702 | 40+ Integrationstests: App/UI, Recovery, EPUB-Roundtrip, Pipeline, Refine |
| `model.rs` | 14 | Facade über `model/{config,events,memory,models,project,settings,types}.rs` |
| `ops.rs` | 3 | Modulwurzel `doctor/install_launcher/update` |
| `ingest.rs` | 2 | Modulwurzel `cleanse/document_import` |

---

## 2. Befunde

### 2.1 Doppelte Atomar-Write-Implementierung

`fs::atomic_write(path, bytes, mode)` (`fs.rs:28`) und
`workspace::data_block::atomic_write(path, contents)` (`data_block.rs:150`)
plus `atomic_write_with` (`:161`), `temp_sibling`/`replace_through`/
`sync_parent_dir` sind zwei Umsetzungen desselben Crash-Safe-Musters
(temp → flush → rename → Parent-Sync). Aufrufe: `data_block::atomic_write*`
**30×** (u. a. `workspace/io/translation/io.rs` 5,
`consistency_scan/project.rs` 4, `app/mod.rs` 3), `fs::atomic_write` **3×**
(nur `config.rs` und `llm/translation_memory.rs`, beide wegen `0600`).
`fs.rs` begründet die Trennung mit der `workspace→llm`-Kante (Header
`:1-4`) — die ist aber nur ein Argument gegen das Platzieren in
`workspace/domain`, nicht für zwei Implementierungen.

### 2.2 `data_block` liegt falsch in `domain/`

`workspace/domain/data_block.rs` ist kein Domänenmodell, sondern die
zentrale Datei-I/O-Schicht (Lesen/Schreiben/Atomik) mit **21 externen
Nutzern** aus `export/`, `agents/`, `app/` und `ingest/`. `domain/` sollte
Datenformate halten; `io/` (oder `fs.rs`) ist der richtige Ort.

### 2.3 `volume_bible` ist eine Pipeline-Stufe, kein Domänentyp

`workspace/domain/volume_bible.rs` importiert `LlmClient`, `ModelSet`,
`agents::context::excerpt` (`:292`) und macht Map/Reduce-LLM-Calls
(`ensure_volume_bible`). Einziger Prod-Nutzer: `agents/pipeline/flow.rs`.
Damit hängt `workspace/domain` an `llm` **und** `agents`.

### 2.4 Bidirektionale `workspace` ↔ `agents`-Kante

`agents → workspace`: 33 Agenten-Dateien mit `crate::workspace`
(91 Treffer; `translation` 234, `glossary` 124, `characters` 102,
`volume` 84 ausserhalb workspace). `workspace → agents`: drei echte Kanten
(`volume_bible.rs:292`, `translation/io.rs:257-258`,
`characters/store.rs:60` nur Doc-Verweis). Die Grenze ist faktisch
"shared domain/persistence", nicht "workspace unten, agents oben".

### 2.5 `epub/transform/patch` ist Export-Code unter `epub/` (Import)

`patch_xhtml` wird nur aus `export/epub/render.rs` gerufen; die
Escape-Helfer aus `export/html.rs`, `export/docx.rs`,
`export/epub/xhtml.rs`. `epub/transform/` enthält sonst Import-Code
(`relink`, `judge`). Der `epub/`-Baum mischt damit zwei Richtungen.

### 2.6 `export/mod.rs` ruft Import-Code (`relink`) mitten im Export

`export/mod.rs:82-106` ruft `crate::epub::relink::relink_volume` und lädt
danach `volume::load`, um `book.chapters[].spine_hrefs` zu patchen. Der
Export orchestriert damit Import-Reparatur; das gehört in den Aufrufer
(App/Headless) vor `export_volume` oder in einen expliziten
`prepare_export`-Schritt.

### 2.7 Doppeltes `percent_decode`

`epub/parse/paths.rs:24` (public, mit `hex_val`) und
`export/epub/render.rs:246` (private Kopie, andere Hex-Implementierung).
Beide werden für Archivpfad-Vergleiche gebraucht; eine Implementierung
reicht.

### 2.8 Doppelte Modulpfade

`lib.rs:78-79` re-exportiert `cleanse`, `document_import`, `doctor`,
`install_launcher`, `update` zusätzlich zu `pub mod ingest; pub mod ops;`
(`:67,71`). In der Praxis ist der Re-Export kanonisch: `crate::cleanse`
18×, `crate::ingest::cleanse` 0×; `update::run`/`doctor::`/`install_launcher::`
kommen aus dem Re-Export (`main.rs:10`). Auch innerhalb von `workspace`
existieren zwei Pfade: `workspace::glossary` vs
`workspace::domain::glossary` (4× `workspace::domain::…`).

### 2.9 Kein toter Code, aber Test-only-API

Die `-D warnings`-Gate schliesst ungenutzten privaten Code aus. Öffentliche
test-only Wrapper: `export/html.rs:19` `blocks_to_xhtml` (`#[cfg(test)]`),
`export/book.rs:67` `gather`, `epub/parse/import.rs:29` `import_with_media`,
`epub/parse/segment/mod.rs:14-23` Test-Re-Exports. `#[allow(unused_imports)]`
in den Facades (`epub/mod.rs:11,13`, `segment/mod.rs`, `patch/mod.rs`,
`translation/mod.rs`, `export/epub/mod.rs`) ist bewusst dokumentiert.

### 2.10 Größen (> 700 pure)

Über 700: **nur `tests_e2e.rs` (2.702)**, in AGENT.md §2.2 als test-only
akzeptiert. Knapp darunter (Wachliste ≥ 500): `glossary.rs` 684,
`ops/update.rs` 651, `document_import.rs` 598, `volume.rs` 583,
`headless.rs` 542, `theme/mod.rs` 537. Grosse Rohdateien sind
test-lastig, nicht monolithisch: `ops/install_launcher.rs` 919 roh / 121
pure, `export/epub/mod.rs` 416 roh / 11 pure, `workspace/io/translation/mod.rs`
455 roh / 32 pure, `epub/parse/segment/mod.rs` 388 roh / 9 pure,
`epub/transform/patch/mod.rs` 180 roh / 16 pure, `ingest/cleanse/mod.rs`
341 roh / 13 pure. AGENT.md §2.2 listet genau diese als Facades korrekt.

### 2.11 AGENT.md §3-Anker fehlen

Nicht in der Navigationskarte: `theme/` **komplett**, `export/docx.rs`,
`export/blocks.rs`, `lockfile.rs`, `headless.rs`, `lib.rs`,
`tests_e2e.rs`, `workspace/mod.rs`, `workspace/io.rs`,
`workspace/domain.rs`, `workspace/domain/lexicon_lock.rs`,
`workspace/io/consistency_scan/**` (obwohl `shoya consistency-scan` ein
CLI-Subcommand ist, `main.rs:54-57`), `epub/mod.rs`. `fs.rs` ist unter der
Workspace-Zeile verankert.

### 2.12 Testplatzierung inkonsistent

Inline-Tests in Facades (`epub/mod.rs`, `segment/mod.rs`, `patch/mod.rs`,
`translation/mod.rs`, `export/epub/mod.rs`, `cleanse/mod.rs`) vs.
Geschwisterdateien (`glossary/tests.rs`, `characters/*/tests.rs`,
`relink/tests.rs`, `consistency_scan/tests.rs`, `export/tests.rs`).

### 2.13 Markdown-Exporter: kein Duplikat

Drei Rollen, nicht drei Exporter: `ingest/cleanse/markdown.rs` (Import),
`workspace/io/translation/markers.rs::export_prose` (Kapitel-Prosa für den
Export säubern), `export/markdown.rs` (einziger Buch-Markdown-Writer,
1 Aufruf aus `export/mod.rs`). `ui/markdown.rs` ist TUI-Rendering, ein
anderer Bereich.

### 2.14 EPUB-Pfade

Vier Pfade existieren: Import (`epub/parse`), Relink (`epub/transform/relink`),
Export Path A (Original-Klon + Patch) und Path B (Neubau) in
`export/epub/render.rs`. Path B ist der Legacy-Fallback ohne
`original.epub`; Relink existiert genau dafür, Path A nachträglich zu
ermöglichen (`export/epub/mod.rs:4-11`). Path A und `epub/transform/patch`
sind derselbe Mechanismus in zwei Bäumen (Befund 2.5).

### 2.15 `Workspace` modelliert nur das aktive Volume

`Vol_NN`-Pfade werden an sechs Stellen ad hoc gebaut
(`format!("Vol_")`: `workspace/mod.rs:27`, `volume_bible.rs:96`,
`consistency_scan/scan.rs`, `headless.rs`, `app/flows/import_flow.rs`,
`export/epub/render.rs`). `workspace/mod.rs:96` (`vol_rel`) und `volume_number`
sind die einzigen Abstraktionen; ein `Workspace::for_volume(vol)` fehlt.

### 2.16 `ingest/cleanse` ist eine geteilte Textschicht

Nutzer ausserhalb `ingest/`: `epub/parse/segment/{mod,split,toc_class}`,
`epub/transform/relink`, `agents/{pipeline,pipeline/flow,guard/audit/normalize}`,
`app/flows`, `export/blocks`. Es ist damit eher
"Quelltext-Normalisierung" als reiner Import.

### 2.17 Kleinere Platzierungs-/Namensthemen

- `export/html.rs` erzeugt XHTML-Fragmente für EPUB, kein HTML-Export
  (einziger Prod-Nutzer `export/epub`).
- `export/blocks.rs` kollidiert namentlich mit `app/refine/blocks.rs`
  (verschiedene Konzepte).
- `model.rs`/`ops.rs`/`ingest.rs` sind **keine Shims**: `model.rs` ist eine
  echte Facade über sieben Untermodule, `ops.rs`/`ingest.rs` sind
  Verzeichnis-Modulwurzeln. Überflüssig ist nicht die Datei, sondern der
  zusätzliche Re-Export-Pfad in `lib.rs` (2.8).

### 2.18 Abhängigkeit vom Pipeline-Zielbild (agents-Entwurf, Owner Q1 offen)

Diese Kandidaten sind **nicht final priorisiert**, weil ihr Sinn vom
Pipeline-Zielbild abhängt (`plan-agents/docs/plan/agents.md` §3.3):

- `workspace/io/translation/*` (Marker, Review-Banner, Resume-Hashes) und
  `io/session.rs` (Checkpoint-Felder) hängen an **Q1 Serialpfad**.
- `epub/transform/judge.rs` (LLM-Hälfte, `classify_spine`) hängt an
  **Q2 SystemOne**; die Heuristiken bleiben.
- `workspace/domain/volume_bible.rs` bleibt Zielbild-Stufe, aber seine
  API-Form (Hash-Carry, Fingerprint) hängt an der Pipeline-Restrukturierung.
- `volume.rs` Run-History/Telemetrie und der Export von Needs-Review-Text
  hängen an Q1 (Serial-Output-Format).

---

## 3. Zielbild

### 3.1 Workspace-I/O-Grenze

**Soll:** `workspace/` = Projekt-/Volume-Layout + reine Persistenz der
Metadatendateien. Keine LLM-Calls, keine Agenten-Abhängigkeit.

- `data_block` → `workspace/io/data_block.rs` (oder `src/atomic.rs` neben
  `fs.rs`); **eine** Atomar-Write-Implementierung in `fs.rs`, `data_block`
  delegiert (Modus-Parameter optional).
- `volume_bible` → `agents/pipeline/volume_bible.rs` (oder
  `workspace/domain/volume_bible.rs` behält nur die reinen Digest-/Fingerprint-
  Helfer, die LLM-Stufe zieht zu agents).
- `chars/glossary`-Stores bleiben Domäne; `agents` konsumiert sie über die
  bestehenden `workspace::…`-Pfade.
- `Workspace::for_volume(vol)` ergänzen, ad-hoc-`Vol_NN`-Joins ersetzen.

### 3.2 Export-Wege

Ein Gather (`book.rs`) → drei Renderer (`markdown`, `epub`, `docx`).
`export/epub/{render,xhtml,assets,body}.rs`; `epub/` behält Import/Parse/
Relink, `patch` wandert zu `export/epub/patch/`. Relink-Aufruf aus
`export/mod.rs` heraus in App/Headless. `export/html.rs` →
`export/epub/body.rs`.

### 3.3 Der eine EPUB-Weg

Path A ist der kanonische Weg für jedes neue Projekt (Import schreibt
`original.epub`). Path B bleibt expliziter Legacy-Fallback; seine
Entfernung ist Owner-Entscheid, abhängig von der Relink-Abdeckung alter
Projekte. `epub/transform/patch` und `export/epub` teilen danach einen Baum.

### 3.4 Root-Aufräumung

- `main.rs`: CLI-Parsing + Help-Texte nach `cli.rs`; der TUI-Loop bleibt.
- `headless.rs` → `headless/{run,import,export,plan,signals}.rs` (jede < 300).
- `tests_e2e.rs` → `tests_e2e/{mod,fixtures,settings_ui,recovery,export_epub,qa,pipeline,refine,bindings,live}.rs`.
- `lib.rs`: genau ein kanonischer Pfad pro Modul (entweder Re-Exports
  behalten und `ingest`/`ops` privat machen, oder Re-Exports streichen).
- `model.rs` bleibt Facade; `ops.rs`/`ingest.rs` bleiben Modulwurzeln.

### 3.5 Modulgrössen

Vor dem nächsten Feature splitten: `glossary.rs` (684),
`ops/update.rs` (651), `document_import.rs` (598), `volume.rs` (583),
`headless.rs` (542). `theme/mod.rs` (537) ist Kandidat bei Wachstum, kein
Muss.

---

## 4. Massnahmenliste

Priorität: **A** = sofort sicher, **U** = Umbau, **O** = Owner-Entscheid,
**P** = abhängig vom Pipeline-Zielbild (agents-Entwurf, Owner Q1 offen).
Aufwand S/M/L. "Abdeckung" nennt bestehende Tests, nicht neue.

| # | Massnahme | Bereich | Prio | Aufwand | Risiko | Abdeckung |
|---|---|---|---|---|---|---|
| 1 | `percent_decode`-Kopie in `export/epub/render.rs` löschen, `epub::parse::paths::percent_decode` nutzen | epub/export | A | S | niedrig | `export/tests.rs`, `relink/tests.rs` |
| 2 | `export/html.rs` → `export/epub/body.rs` umbenennen (nur EPUB-Body) | export | A | S | niedrig | `export/epub`-Inline-Tests, `tests_e2e` |
| 3 | AGENT.md §3 um `theme/`, `export/{docx,blocks}.rs`, `lockfile`, `headless`, `tests_e2e`, `consistency_scan`, `lexicon_lock`, `epub/mod` ergänzen | root | A | S | keins | Doku-Gate |
| 4 | Testplatzierung vereinheitlichen (Inline vs. `tests.rs`) | alle | U | M | niedrig | alle Modultests |
| 5 | Atomar-Write konsolidieren: `fs.rs` als einzige Implementierung, `data_block` delegiert | workspace/root | U | M | mittel (Crash-Safe, 30 Callsites) | `data_block`-Tests, `fs`-Tests, `config`/TM-Tests, `export/tests.rs` |
| 6 | `data_block` nach `workspace/io/` verschieben (21 externe Nutzer anpassen) | workspace | U | M | niedrig-mechanisch, grosse Streuung | `tests_e2e`, `consistency_scan/tests` |
| 7 | `epub/transform/patch` → `export/epub/patch` verschieben | epub/export | U | M | mittel (5 Dateien, Pfad-Churn) | `patch/mod.rs`-Tests, `tests_e2e` Hifi-Roundtrip |
| 8 | Relink-Aufruf aus `export/mod.rs` in App/Headless vor den Export ziehen | export | U | S | mittel (Verhalten bei Legacy-Projekten) | `tests_e2e` Export, `relink/tests.rs` |
| 9 | `workspace/domain/volume_bible.rs` nach `agents/pipeline/` verschieben | workspace/agents | O | L | hoch (Pipeline-Kern) | `volume_bible`-Inline-Tests, `tests_e2e` |
| 10 | Ein kanonischer Modulpfad: `lib.rs`-Re-Exports streichen **oder** `ingest`/`ops` privat machen (callsite-weit, betrifft agents/app) | root | O | M | mittel | `cargo check`, alle Tests |
| 11 | `glossary.rs` (684) splitten → `{store,query,blurb,policy}.rs` | workspace | U | M | mittel | `glossary/tests.rs` (606), `tests_e2e` |
| 12 | `volume.rs` (583) splitten → `{store,history,render}.rs` | workspace | U | M | mittel | Inline-Tests, `tests_e2e` |
| 13 | `document_import.rs` (598) splitten → `{pdf,docx,html,tabular,split}.rs` | ingest | U | M | niedrig | Inline-Tests (82 Zeilen) |
| 14 | `headless.rs` (542) → Modulordner splitten | root | U | M | niedrig | Inline-Tests (`:637-803`) |
| 15 | `ops/update.rs` (651) → `{check,stable,dev,platform}.rs` | ops | U | M | mittel (Self-Update) | Inline-Tests (`:828-906`) |
| 16 | `tests_e2e.rs` (2.702) nach Themen splitten (Bereiche: Settings/UI `:37-666`, Onboarding/Shelf `:668-822`, Recovery `:824-1480`, EPUB `:1482-1752`, QA/Backlog `:1754-2076`, E2E-Import/Pipeline `:2078-2686`, Refine `:2688-3010`, Bindings `:3012-3078`, Live `:3080-3182`); Ko-Owner app/ui-Peer | root/app | U | L | niedrig (mechanisch) | die Tests selbst |
| 17 | Path B (Legacy-EPUB-Neubau) Ablöseregel + später Entfernung | export/epub | O | L | mittel | `export/epub`-Tests (Path B explizit) |
| 18 | `Workspace::for_volume(vol)` einführen, sechs ad-hoc-Joins ersetzen | workspace | U | M | niedrig | `tests_e2e`, scan-Tests |
| 19 | Review-Marker/Translation-Format an Q1-Entscheid anpassen | workspace | P | M | hoch | `translation`-Inline-Tests, `tests_e2e` |
| 20 | `judge.rs`-LLM-Hälfte an Q2-Entscheid anpassen (Heuristik bleibt) | epub | P | M | mittel | `tests_e2e`, `segment`-Tests |

**Unabhängig von Q1–Q5 sofort sinnvoll:** 1–8, 11–16, 18.
**Vom Pipeline-Zielbild abhängig:** 9 (API-Form), 19, 20.
**Owner-Entscheid ohne Pipeline-Zwang:** 10, 17.

---

## Anhang: Belege

- Zählung/Consumer: Python-Skript über `src/**/*.rs`
  (pure = Zeilen vor `#[cfg(test)]`-Modulen ohne Kommentare/Blanks).
- Duplikate: `fs.rs:28` vs `data_block.rs:150`; `paths.rs:24` vs
  `render.rs:246`.
- Grenzkanten: `volume_bible.rs:292`, `translation/io.rs:257-258`;
  `agents/`-Importe via `grep crate::workspace`.
- Pfad-Doppelung: `lib.rs:78-79`; `workspace::domain::` 4 Treffer.
- EPUB-Richtungen: `export/epub/mod.rs:4-11`, `export/mod.rs:82-106`,
  `epub/transform/patch/mod.rs:1-13`.
- Pipeline-Abhängigkeit: `plan-agents/docs/plan/agents.md` §3.3 (Q1–Q5).
