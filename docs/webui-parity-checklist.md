# Web-UI-Parität: Streamlit (`web_ui/`) → Solid/Axum (`web/`, `src/web/`)

Stand: Scheibe 1 (Basis `b9dd0d0`). Streamlit bleibt unverändert als
Referenz + Fallback. Jede Zeile: Streamlit-Feature → neue Umsetzung.
Status: ✅ gebaut (Commit) · 🔨 im Bau · ⏭ entfällt (Begründung) ·
MVP = war in Scheibe 0 schon da (wird auf Parität gehoben).
> **Item 86 (2026-12-20):** `web_ui/` entfernt — dieses Dokument ist die
> historische Parity-Aufzeichnung. Kanonischer Start: `shoya web` (`sha web`).

Harte Regeln (Auftrag): Semantik aus dem Rust-Kern (`workspace::scan`,
Domain-Stores, `lexicon_lock`), keine Python-Spiegelung neuer Logik;
gleiche Dateiformate + atomare Writes wie TUI. **Jede Schreib-Endpoint
prüft frisch den lebenden Run (`RunLock::check_live`, `src/lockfile.rs`)
und antwortet 409**, wenn eine Translation läuft (Audit F3). Das ist
projektweit strenger als Streamlit (dort prüfen nur Run-Start/Stop
implizit) und bewusst so beauftragt.

## Shell (`web_ui/app.py`)

| Streamlit | Neu | Status |
|---|---|---|
| Sidebar-Nav: Overview/Project/Monitor/Lexicon/QA/Settings | Top-Nav in `web/src/App.tsx`, Hash-Routen `#/overview #/project #/monitor #/lexicon #/qa #/settings`, Platzhalter aktiviert sobald View steht | ✅ Frontend |
| Shelf-Picker (Apply/Rescan), `?shelf=`-Query-Persist, Live-Count-Badge | `GET/POST /api/shelf` (State in `WebState`), Header zeigt Shelf-Pfad + Live-Anzahl, `?shelf=` wird beim Mount übernommen; Rescan = Refetch der View (kein Cache wie Streamlit nötig, Rust-Scan liest frisch) | ✅ Frontend |
| `resolve_shelf`: explizit > `SHOYA_SHELF` > cwd | `web::resolve_shelf` (MVP, unverändert) | ✅ MVP |
| Status-Sidebar (`render_sidebar_status`) | Live-Count im Header (`run.running` aus Projekt-DTOs) | ✅ Frontend |

## Overview (`web_ui/views/overview.py`)

| Streamlit | Neu | Status |
|---|---|---|
| Header „Books & Projects“, Zähler + „· N running“ | `Overview.tsx` Kopfzeile über `/api/projects` | ✅ Frontend |
| Import-Popover: Upload (`.epub/.pdf/.docx/.html/.txt/.md`), lose Shelf-Datei wählen,optionaler Projektname, Copy-Paste-Fallback bei Fehler | `POST /api/import/upload?name=&project=` (Rohbytes) + `POST /api/import/shelf`; Spawn `--import` wie `actions.run_import`, Fehlertext inkl. Kommandozeile | ✅ Frontend |
| Projekt-Cards: Cover 300×450 (PIL-Center-Crop), sonst „no cover“ | `GET /api/projects/{id}/cover` (erstes Bild in `images/`, wie `find_cover`); CSS `object-fit: cover` im 2:3-Rahmen statt PIL-Crop (gleiche Anzeige, keine Bildverarbeitung serverseitig) | ✅ Frontend |
| Titel, Running/Idle-Badge, Direction-Pills, Volumen, Slug | DTO-Felder `run`, Bio-Auszug; `ProjectSummary` in `src/web/projects.rs` | ✅ Frontend |
| Bio-Auszug (Scaffold-Zeilen gefiltert, 280 Zeichen) / „No synopsis yet“ | `bio_excerpt` im DTO (gleiche Filterliste wie `clean_bio_body`) | ✅ Frontend |
| Edit-Synopsis-Popover: voller PROJECT.md-Body, Save erhält `honya:data` byte-identisch | `PUT /api/projects/{id}/bio` via `data_block::write_body`, 409-Guard | ✅ Frontend |
| Progressbar „done/total chapters · pct%“, Pills Done/Needs review/Pending | `overviewModel.ts` (Pending-Formel identisch), Node-Tests | ✅ Frontend |
| Start/Resume (disabled wenn running), Stop (disabled wenn idle) | `POST /api/projects/{id}/run` (detached `--headless`, 2s-Fast-Exit-Check, Log `runner-<id>.log` wie `runner.py`), `POST .../stop` (SIGTERM auf Lock-PID) | ✅ Frontend |
| Open Project / Open Monitor (switch_page mit Pick) | Hash-Links mit `?id=`-Präselektion | ✅ Frontend |
| Export-Popover: Bilingual-Toggle, „Export all formats“, Download neueste `exports/*.{epub,md,docx}` | `POST .../export` (Spawn `export --project … [--bilingual]`), `GET /api/projects/{id}/exports/{file}` (nur Dateien direkt in `exports/`) | ✅ Frontend |
| Live-Status-Expander (nur running): pid/vol/queue + Debug-Tail 12 + Re-scan | Monitor-DTO (`checkpoint`, `logs_tail`) in der Card aufgeklappt, Poll 6 s | ✅ Frontend |
| Leerer Zustand „No projects“ | Text angeglichen (`EmptyState`) | ✅ Frontend |

## Project (`web_ui/views/project.py`)

| Streamlit | Neu | Status |
|---|---|---|
| Projekt-Select (Titel (id)), Default aus `_project_pick` | `Project.tsx`, Default aus Hash `?id=` | ✅ Frontend |
| Kopfkarte: Titel, `id · n volume(s)`, Status-Präzedenz Running > NeedsReview > Done > Idle, Projekt-Fortschritt + Stat-Streifen | DTOs `/api/projects`, `/overview`; Präzedenz in `projectModel.ts` | ✅ Frontend |
| Volume-Select, „Vol NN — Label“, Bible-Popover (ersten 2000 Zeichen) | `GET /api/projects/{id}/volumes/{n}/bible` | ✅ Frontend |
| Volume-Stat-Streifen Active/Done/NeedsReview/Pending/Skipped | Ableitung im Frontend-Modell: Skipped = `kind != prose` (Rust-Status kennt kein Skipped; Streamlit zählt leere/Bild-Kapitel so — `scan.rs:derive_status_from_scan` weicht hier bewusst ab und bleibt kanonisch für Badges in Overview) | ✅ Frontend |
| Aktionen: Start/Resume, Translate Volume, Requeue All, Translate NeedsReview (Requeue + Run), Stop; Notice-Banner + Toast + „Open Monitor“ | `POST /run`, `POST /requeue`, `POST /requeue-needs-review`, `POST /stop`; Notice im View-State | ✅ Frontend |
| Filter All/NeedsReview/Pending/Done + Suche (Nummer `NNN` oder Titel, case-insensitiv), Partial zählt als Pending | `projectModel.ts` (`matchesChapter`), Node-Tests | ✅ Frontend |
| Pagination 50/Seite, Prev/Next, „x / y chapters“ | View-State, identische Seitengröße | ✅ Frontend |
| Kapitelzeilen: `#NNN`, Titel, Status-Badge, Translated Yes/—, Requeue (disabled Skipped), Translate, Reader → QA mit Vorauswahl | DTO `has_translated`; Aktionen wie oben; Reader-Link `#/qa?project=&vol=&ch=` | ✅ Frontend |
| Requeue = `translated/ch_NNN.md` → `.md.bak` umbenennen (kein Löschen) | `POST /requeue` mit `os.replace`-Semantik (`std::fs::rename`) | ✅ Frontend |

## Monitor (`web_ui/views/monitor.py` + `widgets.py`, MVP-SSE)

| Streamlit | Neu | Status |
|---|---|---|
| Projekt-/Volume-Selects (Default aus `_monitor_pick`), Refresh-Button | `Monitor.tsx` über `/api/projects` + Monitor-DTO; Refresh = Refetch | ✅ Frontend |
| Status-Hero (Running/Idle, pid·via bzw. „no live run“, Detailzeile), Start/Stop, Caption „Live · auto-refresh 2 s“ / „Idle · no background polling“ | `GET /api/projects/{id}/monitor?volume=`; Frontend pollt 2 s nur solange `run.running` (Übergang auf idle zeigt „Run finished — Back to idle view“) | ✅ Frontend |
| „Worker is on vol X“ wenn Checkpoint-Volume abweicht | `checkpoint.vol` im DTO | ✅ Frontend |
| Current state: aktives/neuestes Kapitel (chunk committed/total, %), Volume-Fortschritt + „needs review · pending“ | DTO `current` + `volume_progress`, Ableitung serverseitig aus `translated/ch_*.md`-Mtime + Markern | ✅ Frontend |
| Pipeline-Fluss orchestrator → translator (hot) → reviewer → repair („auto (reviewer)“), workers-Fakt | DTO `pipeline` aus frisch geladener Config (`config::load_at`) | ✅ Frontend |
| Live-Preview: neueste übersetzte Datei, Marker gestrippt, Heading + letzte 8 Absätze ohne `[REVIEW NEEDED]` | DTO `preview` | ✅ Frontend |
| Log-Panel: kombiniert Debug-Tail + Runner-Log (letzte 50), Filter All/Pipeline & Chunks/Warnings & Errors, Download `shoya-<id>.log`, Clear runner log | DTO `logs.lines` (ungefiltert; Filter im Frontend-Modell wie `_filter_lines`), Download als Blob, `POST .../monitor/clear-log` (409-Guard — Streamlit löscht auch im Lauf; Auftragsregel gewinnt) | ✅ Frontend |
| Diagnose-Expander: Run-State, Lock-Pfad, Runner-/Debug-Log-Pfade, Session-Checkpoint-JSON | DTO `diagnostics` (`session::load_for`) | ✅ Frontend |
| MVP: SSE-Calls-Tabelle + Prompt-Cache (`/api/monitor`) | bleibt unverändert als eigener Abschnitt; Transport bleibt SSE | ✅ MVP |
| Overview-Live-Fragment (`live_status_widget`, 6 s) | s. Overview; gleiches DTO | ✅ Frontend |

## Lexikon (`web_ui/views/lexicon.py`)

Semantik-Entscheid (Auftrag Phase 1): **Projekt-Root-Glossary/Characters
werden wie in der TUI über die Domain-Stores geschrieben** (Data-Block
ist Source of Truth, Body wird per `render_table_for_language`
neu gerendert, Writes unter `lexicon_lock`). Streamlit editiert nur den
Body und lässt den Data-Block unverändert — Body-Edits würden beim
nächsten Rust-Render verworfen; die neue Schreibweise ist die
TUI-Semantik und Teil des Auftrags („gleiche atomare Writes wie die
TUI“). Volume-Scope-Dateien (`Vol_NN/GLOSSARY.md` u. a.) haben keinen
Domain-Store: dort bleibt es beim Body-erhaltenden Write
(`data_block::write_body`, Data-Block byte-identisch) wie bei Streamlit.

Merge-Protokoll (F3-sicher): Frontend sendet die **vollständige**
editierte Zeilenliste (gefiltert ausgeblendete Zeilen bleiben lokal
enthalten) plus `deleted_keys`. Der Server liest frisch von Platte,
wendet Löschungen an, ersetzt/insertiert die gesendeten Zeilen per
stabiler ID (Glossary: Term-ID bzw. Compound-Key; Characters: ID) und
behält nicht gesendete, frisch hinzugekommene Zeilen unverändert
(Streamlit-`_merge_view`-Semantik, serverseitig). Blanko-Zeilen werden
wie bei Streamlit verworfen.

| Streamlit | Neu | Status |
|---|---|---|
| Projekt-Select, Volume-Select (Project root / Vol_NN), Section-Segmented Glossary/Characters/Style | `Lexicon.tsx`, `GET /api/projects/{id}/lexicon?vol=&file=` | ✅ Frontend |
| Datei fehlt → „not found“-Lezustand, Pfad-Caption | DTO-Metadaten (`exists`, relativer Pfad) | ✅ Frontend |
| Glossary-Grid: Source*/Target*, Category-Select (inkl. Legacy-Werte), Protected-Checkbox, Policy `preferred/strict/do-not-translate`, Notes; Advanced: Romaji, DoNotTranslate, Forbidden, FirstCh | Editable Grid (eigene Grid-Komponente im Designsystem); Policy-Abbildung: strict↔`hard locked`, do-not-translate↔`forbidden`+DNT (wie `_policy_cell`/`normalize_policy`); Protected ↔ `blocks_automatic_update`-Logik des Kerns | ✅ Frontend |
| Glossary-Filter: Suche, Scope All/Protected only, Category; „Showing X of Y“, Filter-Hinweis | Frontend-Filter (Modell + Tests), Server-Merge schützt Hidden Rows | ✅ Frontend |
| Add-Term-Popover (Source pflicht), Paste-Import (`A \| B \| C` + volle MD-Zeilen) | Formular + Paste-Feld; Parse-Logik in `lexiconModel.ts` (Port von `parse_import_lines`), Node-Tests | ✅ Frontend |
| Characters-Grid: Character*/Target Name/Aliases/Register/Notes; Register-Select oder Freitext bei Exoten | wie oben; `Register` ↔ `speech_style` | ✅ Frontend |
| STYLE: Regelkarten (Up/Down/Delete, mehrzeilig), Add-Rule mit Sprach-Templates, Header-Expander (Fixed-Lines erhalten), 45-Zeilen-Budget (grün/orange/rot) | `styleBlocks`-DTO (fixed/rule-Skelett serverseitig geparst wie `parse_style_blocks`), Regeln mergen ins Skelett; Templates in `lexiconModel.ts` je Zielsprache | ✅ Frontend |
| Raw-Markdown-Modus je Datei (Body-Edit, Data-Block erhalten) | `PUT …/lexicon/raw` mit `body` → `write_body` | ✅ Frontend |
| Save-Bar + „Metadata synced“-Badge; leere Zeilen fallen raus | Save-Button + Badge; Server verwirft Blanko-Zeilen | ✅ Frontend |

## QA & Reader (`web_ui/views/qa.py`)

| Streamlit | Neu | Status |
|---|---|---|
| Kopf: Titel/Untertitel, Badge-Präzedenz NeedsReview > Done > Idle, Pills chapters/needs review (gesamte Shelf) | `GET /api/qa` (Übersicht aller Kapitel + Flag-Zähler) + Case-DTO | ✅ Frontend |
| Filter „NeedsReview only“ (Default) / „All chapters“, Markers-Toggle | Frontend-Modell + Tests | ✅ Frontend |
| Prev/Picker/Next mit Labels `id · Vol NN · ch NNN — Titel…`, `_monitor_pick`-Hint zuerst | Navigation im View-State; Präselektion aus Project-View (`?project&vol&ch`) | ✅ Frontend |
| Case-Kopf (Projekt · Vol · Chapter, Titel, Badge: Flags → NeedsReview) | DTO | ✅ Frontend |
| Diagnosen-Karte: Banner-Blöcke + Sidecar `review-reasons-NN.json` gemergt, Boilerplate bereinigt (DE/EN/TH-Sätze, Chunk-Label) | Anzeige-Logik in `qaModel.ts` (Port von `_clean_point` u. a.), Node-Tests; Banner-Erkennung serverseitig via `translation::is_review_banner_line` (Kern) für `has_flags` | ✅ Frontend |
| Read (Highlighted): nummerierte Zeilen Raw/Translated, Marker/Banner standardmäßig ausgeblendet | `displayLines` im Frontend-Modell | ✅ Frontend |
| Lexikon-Highlights blau mit Tooltip (Raw: Source-Terms; Translated: Targets + Aliases, Stem-Match inkl. `'s`, Fallback Raw-Terms) | Terms vom Server (`lexicon_highlights`-Äquivalent über Domain-Loads), Highlight im Frontend-Modell, Tests | ✅ Frontend |
| Edit Translation: Textarea, „Save Translation“ (trailing newline), „Approve & Clear Flag“ | `PUT …/translation`, `POST …/approve` (Flags bereinigen wie `_clear_review_flags`, Sidecar → `.json.cleared.bak`); beide 409-Guard | ✅ Frontend |
| Leere Zustände (keine Projekte, nichts markiert, fehlende Dateien „(missing)“) | DTO + Views | ✅ Frontend |

## Settings (`web_ui/views/settings.py`)

| Streamlit | Neu | Status |
|---|---|---|
| 4 Tabs: Agents & Models / Providers & Keys / Pipeline & Retries / Export & General | `Settings.tsx` Tab-Leiste im Designsystem; DTO `GET /api/settings` (frisch geladen) | ✅ Frontend |
| Agents: Rolle × (Provider-Select mit Legacy-`openrouter`→`open-router`-Normalisierung, Modell-Select aus Fallback-Kette + Backend-Katalog-Cache, Custom-ID-Freitext, Effort off/minimal/low/medium/high/xhigh); repair leer = None (folgt reviewer) | `PUT /api/settings/agents`; Modell-Optionen im Frontend-Modell (Kette wie `build_options`); Katalog `GET /api/settings/catalog` über `llm::models::cache::read_cache_in` (nie Netzwerk); Defaults/Validierung vom Rust-Kern (`AppConfig`/`ModelSet`) | ✅ Frontend |
| Katalog-Frischezeile + Refresh (Disk-Re-Read) | DTO-Felder `count/fresh/age_secs` je Provider; Refresh = Refetch | ✅ Frontend |
| Providers & Keys: nur Status (env-Override > gespeichert > nicht konfiguriert), Passwortfeld leer = unverändert, Clear nur mit Confirm-Checkbox; Service-Tier off/flex/priority | `PUT /api/settings/key {field,value}` (leer → `unchanged`), `POST /api/settings/key/clear {field,confirm}` (ohne Confirm 400), `PUT /api/settings/service-tier`; Feld-Whitelist = `KEY_FIELDS`+`TEXT_FIELDS`; **Werte werden nie ausgeliefert** (Identische Maskierung wie Streamlit) | ✅ Frontend |
| Pipeline: alle Zahlen mit min/max/step wie Streamlit-Widgets, Review-/Orchestrator-Modi (unbekannter Ist-Wert bleibt selektierbar), Prepass/Coherence-Toggles, Retry/Timeouts | `PUT /api/settings/pipeline` mit Bereichsvalidierung 400; unbekannte Enum-Werte: Rust-Load salvatiert Feld (Defaults) — Anzeige zeigt Ist-Wert aus DTO, unbekannte Werte bleiben als Option erhalten (Streamlit-`_options_with_current`) | ✅ Frontend |
| System One (enabled/review_gate) | Rust-Kern hat den Block entfernt (unbekanntes Feld, bleibt auf Platte erhalten); UI zeigt die zwei Felder und schreibt sie per Raw-Merge auf die frische `config.json` zurück (wie Streamlit-Patch), damit Platte-Verhalten identisch bleibt | ✅ Frontend |
| Export & General: Bilingual-EPUB-Toggle, Preferred Language (Kurzcode ↔ Langform, unbekannte Werte erhalten) | `PUT /api/settings/general`; Frontend zeigt Langformen-Labels, schreibt den Kurzcode (kanonisch im Rust-Kern, `legacy_code` liest Langformen weiterhin) | ✅ Frontend |
| Doctor-Block: `shoya doctor` per Klick, Ausgabe + Key-Zähler-Badge | `POST /api/settings/doctor` (Spawn `doctor`, 60s-Timeout); Ergebnis im View-State | ✅ Frontend |
| Redacted-JSON-Inspector (Top-Level-Maskierung `••• hidden`) | `GET /api/settings/redacted` (identische SECRET_HINTS-Maskierung, nur Top-Level wie Streamlit) | ✅ Frontend |
| Speichern: read→merge→atomar 0600, unbekannte Felder bleiben | `config::load_at`/`save_at` (Baseline-Diff-Merge des Kerns), Modus 0600 | ✅ Frontend |

## Backend/Infra (`src/web/`)

| Punkt | Umsetzung | Status |
|---|---|---|
| Dist ins Binary embedden, `--dist`-Override bleibt | `build.rs` generiert die Datei-Liste aus `web/dist` (`include_bytes!` je Datei; fehlt dist → leere Liste + Build-Hinweis). Auf-Platte-`dist` (Flag/Env/cwd/exe) gewinnt vor Embed. Kein neues Crate-Dep (offline-fähig, `Cargo.lock` unberührt) | ✅ Backend-Commit |
| Run-Lock-Guard 409 für **jede** Mutation (Bio, Run-Start/-Stop, Requeue, Export, Import, Lexikon, QA, Log-Clear) | `src/web/guard.rs`: `require_idle` auf `RunLock::check_live`; Settings-Schreibzugriffe sind projektunabhängig (kein Run-Bezug) und werden nicht gegated — Streamlit gated sie auch nicht; **Ausnahme dokumentiert**: Alle Settings-Writes gelten nicht als projektgebunden | ✅ Backend-Commit |
| Frisch von Platte lesen vor jedem Write | Handler laden Scan/Config/Domain jeweils neu (keine Render-Snapshots) | ✅ Backend-Commit |
| Mutationen-Tests inkl. 409-Beleg | `src/web/tests.rs` (Temp-Fixtures, simulierter lebender Run via `.honya.lock` mit eigenem lebenden PID) | ✅ Backend-Commit |
| Session-Run-Queue (`runner.py: queued_runs/enqueue_run`) | ⏭ **entfällt**: in Streamlit-Views nie aufgerufen (toter Code; `start_run` meldet „queued“ nur im Text). Neue UI bildet sichtbare Queue nicht nach, weil Streamlit keine anzeigt | ⏭ |
| Streamlit-Theme-CSS (`ui.py`, 1128 Zeilen unsafe HTML-CSS) | ⏭ entfällt ersatzlos: Designsystem aus `web/uno.config.ts` + `styles.css` (MVP-Tokens) | ⏭ |
| `sha`-Provisionierung / venv | unverändert (Streamlit-Fallback bleibt) | ✅ |

## Fortschreibung

Vor jedem Commit diese Datei aktualisieren (Status + Commit-Message
als Beleg). `web/STYLE.md` beschreibt nach Scheibe 1 den Ist-Zustand.
