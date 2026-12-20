# Night-Web Feld-Abgleich (W6) — Web-UI ↔ Backend-Producer

Basis: lokales `main` @ `66ae789` (Branch `Malte-Dzierzon/night-web-adopt`, per
Fast-Forward auf diesen Stand gebracht). Geprüft wurden die Nicht-Lexikon-Views
(Overview, Project, Monitor, Settings, App-Shell) gegen die Producer in
`src/web/**`, `src/debug/**` (`debug-snapshot.json` / SSE-Wire) und den
Workspace-Scan. Lexikon/QA-Dateien und `web_ui/` (Streamlit) wurden nicht
angetastet und sind nicht Teil dieser Tabelle.

**Status-Legende**

- `ok` — Producer liefert, UI zeigt/benutzt das Feld korrekt.
- `tot` — Feld existiert (mind. einseitig), ist aber wirkungslos: Producer
  liefert über den Web-Pfad nie einen Wert, oder die UI liest es nie.
- `veraltet` — Anzeige/Entscheid beschreibt nicht (mehr) die Realität.
- `fehlt` — Producer-Daten wären im Monitor sinnvoll vorhanden, die UI zeigt
  sie nicht (oder der Snapshot führt sie gar nicht erst mit).

**Top-Empfehlung für den Folge-Worker (nach W1/W4-Merge, in dieser Reihenfolge)**

1. **Stepper-Realität (P0):** `pipelineFlow` (`web/src/monitorModel.ts:149-240`)
   ersetzt echte Stage-Zustände durch Inferenz. Im Idle zeigt der Monitor alle
   vier Stationen DONE (Screenshot unten), obwohl kein Run läuft — die
   „current"-Daten stammen aus der neuesten `translated/`-Datei
   (`src/web/project_monitor.rs:208-228`), nicht aus einem Live-Stage. Nach W4:
   echte Felder aus dem Snapshot nutzen (eigenes `presync_active` statt
   OR-Verknüpfung, Review-/Commit-Evidence, ggf. `recent_finished`-Verlauf);
   bis dahin mindestens Idle als „Stand des letzten Laufs" labeln statt DONE.
2. **Snapshot-Lücken schließen (P0, backendseitig W4):** fertige Calls
   (`LlmFinished`), aktive Tools und strukturierte Log-Events in den Snapshot
   bzw. einen zweiten SSE-Kanal aufnehmen — Details in §4. Erst dann kann die
   UI Fehlerdauer, echte tok/s und Kosten zeigen statt nur In-Flight-Schätzungen.
3. **Checkpoint typisieren (P1, rein frontend möglich):** `checkpoint` ist
   `Record<string, unknown>` (`web/src/api.ts:128`); UI liest nur `vol` und
   `chapters.length`. TS-Interface als Spiegel von `SessionCheckpoint`
   (`src/workspace/io/session.rs:39-74`) einführen und `whole_project` in
   Overview-LiveStatus („queue N ch" ist dann nur das Segment) sowie Monitor
   auswerten. Kein Backend-Change nötig.
4. **Kleine Anzeige-Lücken (P1):** `run.mode`/`run.started_at` im Monitor
   (Hero/Diagnostics), Chunk-Zähler (`committed/total`) in der Project-Tabelle,
   Per-Prefix-Cache-Breakdown nur falls gewünscht. Alle Producer stabil, kein W4 nötig.
5. **Owner-Entscheide (P2, nicht stillschweigend bauen):** funktionslose
   System-One-Schalter in Settings (§5) und `counts.failed`, das der Web-Scan
   nie liefert (§2). Beide brauchen eine Backend-/Produktentscheidung, kein UI-Tile.

## 1. In diesem Slice bereits behoben

| Anzeige | Producer | Vorher | Nachher |
|---|---|---|---|
| Settings → Model catalog: Alter/Zähler je Provider | `CatalogStatus.age_secs/count` (`src/web/settings.rs:240-245`, Sentinel `-1` in `:297-314`) | `-1s old` und `1 models` für jeden Eintrag ohne Fetch-Zeitstempel | `no timestamp` bei `age_secs < 0`, Pluralform korrekt (`catalogAgeLabel`/`catalogCountLabel` in `web/src/settingsModel.ts`, Tests in `web/test/settingsModel.test.ts`) |

## 2. Projects / Overview / Project

Producer: `src/web/projects.rs`, `src/web/guard.rs`; UI: `web/src/api.ts:7-68`,
`Overview.tsx`, `Project.tsx`, `overviewModel.ts`, `projectModel.ts`.

| UI-Feld | Producer (Datei:Zeile) | Status | Notiz |
|---|---|---|---|
| `ProjectSummary.id/title` | `projects.rs:77-78` | ok | ContextBar, Cards, Routing |
| `translated_title` (optional) | `projects.rs:79-80` | ok | `skip_serializing_if` leer; TS optional ✓ |
| `source_language` / `target_language` | `projects.rs:81-84` | ok | Anzeige-Label bzw. Code, unverändert durchgereicht |
| `volume_count` | `projects.rs:86` | ok | Meta-Zeilen |
| `progress.done/total` | `projects.rs:66-71` (Prosa, Done+NeedsReview) | ok | Balken + Caption; Achtung: `done` inkl. NeedsReview — s. Tiles unten |
| `progress.status` (`draft/in_progress/done`) | `projects.rs:67-68` | tot (UI) | UI liest es nie; Project leitet eigenen Status ab (`projectModel.ts:10-15`), Overview nur running/idle. Entweder nutzen oder TS-Feld streichen |
| `counts.total/done/needs_review/pending/active/partial` | `projects.rs:24-35` | ok | Tiles/Stripes; `pendingCount` = pending+active+partial (`overviewModel.ts:21-23`) |
| `counts.failed` | `projects.rs:29`, Bucket `:43` | **tot (Producer-Pfad)** | Der Disk-Scan leitet nie `Failed` ab: `derive_status_from_scan` (`src/workspace/io/scan.rs:438-468`) kennt nur Pending/Partial/Done/NeedsReview. `Failed` entsteht nur als In-Memory-Pipeline-Ereignis. Über `/api/projects` ist der Zähler immer 0 — **kein Failed-Tile bauen**, erst Backend-Ableitung (oder Feld entfernen) entscheiden |
| `run.running/pid/via` | `guard.rs:24-30`, `:52-74` | ok | Hero/Badges; `pid`-Fallback über `diagnostics.run` im Overview-LiveStatus (`Overview.tsx:191`) |
| `run.mode`, `run.started_at` | `guard.rs:31-34`, gesetzt `:58-59` (Lock) / `:69-70` (Session) | fehlt (UI) | Werden geliefert, aber nirgends gelesen. Folge-Worker: Monitor-Hero/Diagnostics um Modus + Startzeit ergänzen (Live-Verifikation nötig; Idle-Fixture zeigt sie nicht) |
| `bio_body` / `bio_excerpt` | `projects.rs:91-94` | ok | Synopsis-Editor bzw. Card-Auszug |
| `ProjectSummary.dir`, `VolumeOverview.dir` | `projects.rs:85`, `:120` | tot (UI) | Absolutpfade; UI zeigt sie bewusst nicht (Ausnahme: Diagnostics-Pfade §3). Harmlos, aber ohne UI-Nutzen |
| `ChapterView.number/title/kind/status/has_translated` | `projects.rs:99-112` | ok | Tabelle, Filter, Badges (`failed` rendert das Badge korrekt, `Badge.tsx:59-61` — nur die Aggregate ignorieren den Bucket, s.o.) |
| `ChapterView.source_segments` | `projects.rs:106` | tot (UI) | Nie gelesen |
| `ChapterView.total_chunks/committed_chunks/skipped_chunks` | `projects.rs:107-109` | fehlt (UI) | Project-Tabelle zeigt nur `has_translated` (Ja/—). Folge-Kandidat: Spalte `committed/total` (+ skipped bei `>0`). Producer aus Scan stabil (`scan.rs:297` ff.), kein W4-Bezug |
| `VolumeOverview.label/counts/chapters` | `projects.rs:116-123` | ok | Vol-Select, Stripes, Tabelle |
| `MessageView.ok/message` | `actions.rs:31-38` | ok | Notices überall aus `message` |
| `MessageView.pid/requeued` | `actions.rs:34-37` | tot (UI) | Nie typisiert gelesen; die Zahl steckt nur im Message-Text. Harmlos |
| `BibleView.body` | `actions.rs:615-631`, 2000-Zeichen-Cap `:629` | ok | UI kappt zusätzlich auf 2000 (`Project.tsx:137`) — doppelt, harmlos |

Hinweis Tiles-Semantik: Das Overview-„Done"-Tile zeigt `progress.done`
(inkl. NeedsReview), das Nachbar-Tile `counts.needs_review` — Summe kann
`total` übersteigen. Bestand aus Streamlit-Parität; beim Anfassen mit Folge-Worker
abgleichen, nicht in diesem Slice umdefinieren.

## 3. Monitor-DTO (`GET /api/projects/{id}/monitor`)

Producer: `src/web/project_monitor.rs`; UI: `web/src/api.ts:119-146`,
`Monitor.tsx`, `monitorModel.ts`.

| UI-Feld | Producer (Datei:Zeile) | Status | Notiz |
|---|---|---|---|
| `run` (s. §2) | `project_monitor.rs:69,293` | ok | Hero + Diagnostics-Pills |
| `volume` (Echo) | `project_monitor.rs:70,170-173` | ok | Header-Zeile |
| `pipeline.stages[]` (role/model) | `project_monitor.rs:23-26,186-204` | ok | Stepper + Stages-Fußzeile; `repair` als `auto (reviewer)` wenn leer (`:182-185`) |
| `pipeline.workers` | `project_monitor.rs:29-32,205` | ok, untypisiert | Rust `Option<Value>` mit `json!(parallel_workers)`; TS `number \| null`. Bei Backend-Änderung brüchig — mit typisieren |
| `current.chapter/title/chunk_done/chunk_total` | `project_monitor.rs:35-42,208-228` | ok | „Current state"-Card; Quelle ist die **neueste** übersetzte Datei des Volumens, nicht zwingend der Live-Stand |
| `current.path` | `project_monitor.rs:41,224` | tot (UI) | Deklariert, nie gelesen |
| `volume_progress.done/total/needs_review` | `project_monitor.rs:45-49,244-268` | ok mit Semantik-Warnung | `done` zählt Done+Appended+**NeedsReview** (`:250-258`); UI-Labels („Chapters done", Stepper-Review) übernehmen das ungefiltert |
| `preview.heading/body` | `project_monitor.rs:52-55,112-134` | ok | Letzte 8 Prosa-Absätze, Honya-Kommentare gestrippt |
| `logs[]` | `project_monitor.rs:77-79,270-285` | ok | Debug.log-Tail + `[runner]`-Zeilen, auf 50 zusammengeführt; UI filtert per Substring (§4) |
| `diagnostics.lock_path/runner_log_path/debug_log_path` | `project_monitor.rs:58-65,306-309` | ok | Diagnostics-Disclosure |
| `diagnostics.runtime_secs` | `project_monitor.rs:62-63,288-292` | ok, lückenhaft | Lock-mtime-Delta; bei Session-Run ohne Lock fehlt das Feld, obwohl `run.started_at` die Info trüge (§2) |
| `diagnostics.run` | `project_monitor.rs:64,311` | ok (Dublette) | Identisch zu Top-Level `run`; einziger Leser ist der Overview-pid-Fallback |
| `checkpoint` | `project_monitor.rs:73,294-295` ← `SessionCheckpoint` (`session.rs:39-74`) | **veraltet/untypisiert** | TS: `Record<string, unknown>`. Gelesen werden nur `vol` (Monitor-Mismatch, `Monitor.tsx:156-162`) und `chapters.length` (Overview-Queue, `Overview.tsx:174-176`) — beide aktuell korrekt benannt. Rest (`started_at:54`, `run_id:58`, `whole_project:61-66`, `pid:70`, `heartbeat_at:73`) nur als Roh-JSON in Diagnostics sichtbar. `whole_project=true` heißt: `vol/chapters` sind nur das In-Flight-Segment — „queue N ch" ohne Qualifier ist dann irreführend |

### Stepper (`pipelineFlow`, `monitorModel.ts:149-240`) — veraltet

Alle vier Stationen werden aus Stage-Liste, `current`, `volume_progress` und
den aktiven Agenten-Namen **inferiert** (Code-Kommentar `:141-148` sagt das
ehrlich; `STYLE.md:186-190` dokumentiert es als Scheibe-3-Stand). Konkret
irreführend im Idle-Smoke (kein Run, 1 fertiges Kapitel auf Disk): Presync
DONE („presync done" aus altem Kapitelstand), Translation DONE
(`chunkComplete` der letzten Datei), Review DONE (`volumeDone > 0`, inkl.
NeedsReview-Zählung), Commit DONE. Review-Detail sagt selbst
„outcome not in snapshot" (`:209`), setzt den State aber auf `done`
(`:210-213`). **Das ist der Hauptpunkt für W4**: ohne echte Stage-Evidence im
Snapshot (s. §4) ist kein korrekter Stepper möglich; Übergangslösung wäre ein
„Stand des letzten Laufs"-Label im Idle-Zustand.

## 4. Debug-Bus / SSE-Telemetrie (`GET /api/monitor`, `debug-snapshot.json`)

Producer: `src/debug/bus.rs` (Snapshot `:287-296`, Bau `:599-622`),
`src/web/monitor.rs:56-96` (SSE pollt die Datei alle 500 ms); UI:
`web/src/api.ts:77-115,442-467`, `monitorModel.ts:54-81`, `Monitor.tsx:528-637`.

| UI-Feld | Producer (Datei:Zeile) | Status | Notiz |
|---|---|---|---|
| `version` | `bus.rs:613` (konstant `1`), `monitor.rs:40` | tot | UI liest nie; kein Aushandlungswert. W4 sollte Bump-Policy festlegen, bevor Felder entstehen/verschwinden |
| `pid` | `bus.rs:289,614` | ok | `0` = kein Producer (`monitor.rs:41`); UI zeigt `-` |
| `generated_ms` | `bus.rs:290,615` | ok | `0` = „no producer yet"; sonst Update-Zeit im Kopf |
| `run_active` | `bus.rs:291,616-617` | ok mit Warnung | Ist `run_active \|\| presync_active` — UI-Badge „run active" feuert also auch bei reiner Presync-Phase. Kein separates Feld vorhanden → `fehlt` (eigenes Presync-Flag, s.u.) |
| `dropped_lines` | `bus.rs:293,619` | ok | Kopfzeile der Telemetrie |
| `active_calls[].provider/model/agent` | `bus.rs:214-231,634-658` | ok | Call-Cards; `agent` = Phasen-Badge |
| `active_calls[].chapter/chunk/attempt` | `bus.rs:219-221` | ok | Kontext-Label 1-basiert (`monitorModel.ts:46-52`) |
| `active_calls[].stream` | `bus.rs:223` | ok | Nur für `~`-Präfix der tok/s-Schätzung (`monitorModel.ts:64`) |
| `active_calls[].elapsed_ms/ttft_ms/stream_chars/est_tokens_per_sec` | `bus.rs:224-230,634-658` | ok | Alle vier gerendert. `stream_chars` zählt nur Content (`:636`); Reasoning-Deltas setzen TTFT (`:195-199,203-209`), ihr eigener Zähler (`:182`) geht nie in den Snapshot — Producer-intern halb tot |
| `active_calls[].id` | `bus.rs:215` | tot (UI) | `CallRow.id` existiert im Model, wird nie gerendert. Harmlos (Listen-Key-Reserve) |
| `cache.prompt_tokens/cached_tokens/cache_hit_rate` | `bus.rs:247-252,254-283` | ok | Aggregat-StatTiles + Hit-Rate-Balken (`monitorModel.ts:73-81`) |
| `cache.prefixes[]` (requests/prompt/cached/hit_rate je Hash) | `bus.rs:236-242` ← `PrefixStats` (`src/llm/metering.rs:72-78`) | fehlt (UI) | `cacheSummary` ignoriert `prefixes` komplett. Hashes sind opak — Breakdown nur bei echtem Bedarf (z.B. kollabierbare Tabelle) nachrüsten |

**Fehlt im Snapshot/Wire, Producer existiert aber (W4-Checkliste):**

| Benötigte Daten | Producer heute (Datei:Zeile) | Status |
|---|---|---|
| Verlauf fertiger Calls: `ok`, `duration_ms`, `ttft_ms`, `prompt/cached/completion/total_tokens`, exakte `tokens_per_sec`, `cost_usd`, `error` | `DebugRecord::LlmFinished` (`bus.rs:114-134`), landet nur im JSONL-Feed (`debug-bus.jsonl`), nicht im Snapshot | fehlt — Monitor kann keine abgeschlossenen Calls/Fehler/Kosten zeigen; nur In-Flight-Schätzungen |
| Aktive + fertige Tool-Calls: `name/context/args_preview`, `ok/duration_ms/detail` | `DebugRecord::ToolStarted/ToolFinished` (`bus.rs:135-150`); aktive Tools liegen in `Recorder.inner.tools` (`:298-302,318`), werden von `snapshot()` (`:599-622`) aber **nie** mitgeliefert | fehlt — Tool-Phasen sind im Web-Monitor unsichtbar |
| Eigenes Presync-Flag | `presync_active` (`bus.rs:322,363-364`), wird nur in `run_active` OR-verknüpft (`:616-617`) | fehlt — Stepper-Presync muss aus Orchestrator-Calls raten |
| Strukturierte Log-Events (`level`, `ts_ms`, `msg`) | `DebugRecord::Log` (`bus.rs:151-155`) im JSONL; der Monitor nutzt stattdessen debug.log-**Textzeilen** (`project_monitor.rs:270-285`) | veraltet — Level/Filter sind Substring-Heuristik (`monitorModel.ts:101-113,245-250`): „error" im Fließtext fehl-alarmiert, echte Level gehen verloren |
| TM-Suggestionen (`candidates`, `best_permille`) | `DebugRecord::TmSuggestions` (`bus.rs:159-167`) | fehlt (optional) — wäre ein Qualitäts-Signal im Monitor |
| Strukturierte Wire-Daten (Status, Headers, Snippets) | `src/debug/wire.rs:77-147` schreibt nur Textzeilen in `debug.log` | fehlt strukturiert — als Log-Zeilen sichtbar, nicht auswertbar |

## 5. Settings

Producer: `src/web/settings.rs`; UI: `web/src/api.ts:186-264`, `Settings.tsx`,
`settingsModel.ts`.

| UI-Feld | Producer (Datei:Zeile) | Status | Notiz |
|---|---|---|---|
| `agents[].role/provider/model/effort/provider_models` | `settings.rs:173-182,184-207` | ok | Drafts, Fallback-Kette (`settingsModel.ts:61-89`), Custom-ID-Sentinel |
| `agents[].present` | `settings.rs:175-176` (`false` nur bei `repair=None`) | tot (UI) | Nie gelesen; die UI erkennt „repair = Auto" am leeren Model-Pfad. Harmlos, aber das Feld ist die eigentlich autoritative Quelle |
| `pipeline.*` (17 Felder, davon 11 numerisch) | `settings.rs:210-228`; Schranken `:614-649` | ok | TS-Ranges (`settingsModel.ts:126-138`) decken sich exakt mit den Rust-Checks; Enums 400-validiert serverseitig |
| `pipeline.system_one_enabled/system_one_review_gate` + TypeSafe-Key „(System One gate)" | `settings.rs:226-227` ← Raw-Passthrough `:259-274`, Schreiben `:691-712` | **veraltet** | Der Rust-Kern hat System One entfernt (Welle 2a, Kommentar `:259-260`); die Schalter (`Settings.tsx:590-613`) schreiben nur noch einen wirkungslosen Config-Block zurück. Der Round-Trip ist in `docs/webui-parity-checklist.md:128` als ✅-Entscheid dokumentiert — Entfernen oder Umbenennen („legacy round-trip") ist ein Owner-Entscheid, kein stiller UI-Fix |
| `bilingual_epub`, `preferred_language`, `service_tier` | `settings.rs:251-254,349-354`; Schreiben `:559-574,734-751` | ok | General-Tab; `service_tier` als `off/flex/priority` gespiegelt |
| `keys[].field/label/stored/env_override` | `settings.rs:231-237,355-364` | ok | Nur Status, nie Werte; Präzedenz env > stored > missing (`settingsModel.ts:157-171`). Die „env_override" ist der Env-**Name**, kein Secret |
| `catalog[]` (Statusliste im Settings-DTO) | `settings.rs:240-245,288-316,365-368` | ok (nach Fix §1) | Zähler/Fresh-Badge; `age_secs=-1`-Sentinel wird jetzt als `no timestamp` gerendert |
| `catalog[].models[].id/context` (GET /catalog) | `settings.rs:756-761,786-796` | ok | Modell-Optionen + Kontext-Labels (`Settings.tsx:106-119`) |
| `catalog[].models[].label`, `fetched_at_unix_secs`, `fresh/age_secs` (GET /catalog) | `settings.rs:758-769` | tot (UI) / Dublette | `label` und `fetched_at_unix_secs` werden nie angezeigt; `fresh/age_secs` doppelt zum `CatalogStatus` im Settings-DTO. Folge-Worker kann die Statusliste auf einen Producer konsolidieren |
| `KeyResult.ok/message` | `settings.rs:547-551` (u.a.) | ok | Notice-Text |
| `KeyResult.unchanged` | u.a. `settings.rs:550` | tot (UI) | Nie gelesen |
| `DoctorView.ok/output/keys_configured/keys_total` | `settings.rs:842-847,851-870` | ok | Alle vier Felder gerendert (Badge + Output-`pre`) |
| `redacted` (Roh-Config, maskiert) | `settings.rs:818-839` | ok mit Vorbehalt | Maskierung nur Top-Level per Key-Substring (`key/token/secret/auth`); verschachtelte Secrets würden durchrutschen — heute liegt kein solches Feld im Top-Level-Root vor. Als Roh-JSON-Dump in der UI ok |
| `ShelfView.shelf/live_running` | `src/web/mod.rs:206-209,213-224` | ok | Shelf-Popover (`App.tsx:91-112`) |
| Import (Loose-Files-Liste, Upload) | `actions.rs:692-770` | ok | Anzeige folgt der Server-Liste; keine Feld-Auffälligkeiten |

## 6. Smoke-Befunde (Temp-Fixture, Dark+Light, 1706px)

- DOM-Checks grün: ContextBar 54 px einzeilig, Select zeigt nur Titel;
  Stepper-Stationen auf einer Zeile (gleiche `top`); `sr-only`-Spanne 1 px.
- Settings-Catalog zeigte den `-1s old`-Sentinel (§1, behoben).
- Monitor im Idle: Stepper zeigt 4× DONE ohne laufenden Run (§3, W4-Punkt 1).
- Keine Overflow-/Layout-Brüche in Overview/Project/Monitor/Settings in
  beiden Themes; Screenshots nur unter `/tmp` (Pfade im Worker-Report).
- Nicht verifizierbar an der Idle-Fixture: LiveStatus-Expander (Overview),
  Telemetrie-Cards mit echten Calls, Hero-Livezustand. Diese Zustände sind im
  Code gelesen, aber nicht im Bild geprüft — der Folge-Worker braucht dafür
  einen echten Lauf oder eine Snapshot-Fixture.
