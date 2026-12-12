# Research: Durchsuchbarer Model-Picker (Streamlit + TUI) & TUI-Dichte — Befunde zu Owner-Screenshots

- **Scope:** (a) Model-Auswahl statt Freitext in der Streamlit-Web-UI (`web_ui/`) und in der TUI (Ratatui-Kit, `src/ui/kit/` + Settings in `src/app/flows/settings_defs.rs` / `src/app/overlay/`), beide UIs feature-par; (b) Dichtebefunde: Topbar rechts zu dicht, Mittelpane auf kleinem Raum überladen, Context-Panel rechts als gelungene Referenz; (c) Translate-Tab zeigt den Status der neuen Backend-Engine (Pool) nicht live. Kein Produktions-Code geändert, kein Push.
- **Basis:** `main` @ `32a764f` (2026-12-12, „merge: M3 TUI Breakpoint::Narrow wiring + glyph routing + doctor metrics"). Alle Zeilenanker gegen diesen Stand gelesen.
- **Abgrenzung (nichts doppeln):** `ideas-tui-2026-12-11.md` #1 Settings-Suche ist **gelandet** (`7e068d8`, `state.rs:1442-1488`, `render.rs:1033-1093`) und wird unten als Muster wiederverwendet, nicht neu vorgeschlagen. #2 Breakpoints für Project/Reader ebenfalls gelandet (`76e9532`, `project.rs:596-609`, `reader.rs:484`, `doctor.rs:153-163`); offen ist nur die Ausdehnung auf Translate (Abschnitt 4.3). #4 Bracketed Paste ist weiterhin offen (kein `EnableBracketedPaste` in `src/main.rs`) — hier nur als Abhängigkeit des Picker-Tippens vermerkt. #11 (neue Flächen nur über Kit + Deklaration) gilt als Prämisse aller Vorschläge. `app.md` #8 (`short_model`-Duplikate) und Pool-Engine-Interna (`pipeline.md`, `ideas-pipeline-2026-12-11` P1/P2) werden nicht wiederholt; P2 (Predecessor-Chaining) ist seit `d8b4729` gelandet.
- **Owner-Screenshots (Eingang):** Streamlit Agents-Tab = Provider-Dropdown + freies Model-ID-Textfeld pro Rolle (Defaults `google/gemini-3.5-flash`, `google/gemini-3-flash-preview`, `google/gemini-3.1-flash-lite`, `openai/gpt-5.5` — exakt die Rust-Defaults in `src/model/models.rs:272-289`). Forderung: durchsuchbare Dropdown-Liste aus Provider-Fetch pro Rolle **plus Fallback-Kette**. TUI: (1) Topbar-Metriken rechts zu dicht, (2) Mittelpane zu viel Inhalt auf kleinem Raum, (3) Context-Panel rechts sehr gut → Referenz, (4) Translate-Tab nicht live an neue Engine angepasst. QA-/Reader-Screen unauffällig.

## Empfehlung in einem Absatz

**Top-1 zuerst (S, null Backend-Änderung): Translate-Zähler aus `ChunkStateChanged` statt aus `ChunkStarted` speisen.** Der Pool emittiert nie `ChunkStarted` (`flow.rs:691` ist die einzige Stelle, seriell), wohl aber pro Chunk `ChunkStateChanged{Translating|Reviewing|Approved|Rejected|Committed|NeedsReview}` (`pool.rs:204-208`, `commit.rs:81-85,614`, `review.rs:194,348`). Der Translate-Tab ignoriert dieses Event (`translate.rs:440` `_ => {}`) und zeigt im **Default** (`review_mode=GuardFallback`, `settings.rs:43-46`; `parallel_workers=3`, `config.rs:235-237`) daher permanent `workers 0/1`, Gauge 0 % und „starting…". Das Remote-Dashboard bekommt dasselbe Event korrekt (`remote_projection.rs:315-324`) — der Defekt ist lokal im Screen, nicht im Backend.
**Top-2: Streamlit-Agents-Tab aus dem `st.form` lösen und Model-`selectbox` mit Provider-Kaskade + Fallback-Kette bauen** (Abschnitt 2.2; das Formular blockiert heute jeden provider-abhängigen Refresh). **Top-3: TUI-Model-Picker als Picker-Modus der Settings** (vorhandene `kit::picker`-Maschinerie + Settings-Search-Muster, Abschnitt 2.3), gespeist aus derselben Katalog-Cache-Datei wie Streamlit (Abschnitt 2.4) — dieselbe Fallback-Kette und dieselben Einträge in beiden UIs, nur das Widget unterscheidet sich (`selectbox` vs. Kit-Picker).
Danach: Pool-Buffered-Replay (S), Density/Breakpoint im Translate-Tab nach Context-Panel-Vorbild (S–M), Header-Shedding (S), Per-Chunk-Zeilen (M), AIMD-Slots als Event (M, optional). Matrix in Abschnitt 5, falsifizierbare Experimente in Abschnitt 6.
---

## 1. Ist-Zustand Model-Eingabe (beide UIs)

| | Streamlit (`web_ui/views/settings.py`) | TUI (`src/app/flows/settings_defs.rs`, `overlay/state.rs`) |
|---|---|---|
| Rollen | 5: orchestrator, translator, reviewer, refine, repair (`:45`) | 5 Felder-Tripel; `ModelSet` hat zusätzlich `curator` (`models.rs:266-269`) — **in beiden UIs config-only, kein Feld** |
| Provider | `selectbox` aus hartcodierter Liste (`:35`, 5 Wire-Werte) | `Kind::Select`, `←/→`-Cycle über `Provider::ALL` (`state.rs:1128-1137`) |
| Model | **`text_input` Freitext** (`:179-181`, `:383-384` Pool-Add), Platzhalter pro Provider eine ID (`:39-43`, spiegelt `Provider::default_model()` `models.rs:60-68` — Drift-Risiko) | **`Kind::Text`** (`settings_defs.rs:194-200,215-221,236-242,257-263,278-284`), Tippen im Capturing-Modus; `cycle_field` hat für `*Model` keinen Arm (Durchfall), `select_domain` liefert `Vec::new()` (`state.rs:1266-1270`) |
| Gedächtnis bei Providerwechsel | **Keines:** `_save_agents` (`:139-147`) übernimmt `provider_models` nur passiv aus dem Dict; der Providerwechsel im Widget behält die getippte ID wortgleich | `AgentModel::switch_provider` merkt aktive ID pro Provider und stellt sie wieder her (`models.rs:137,166-191`); Fallback-Regel OpenRouter↔Tokenrouter behält ID, sonst `default_model()` (`state.rs:630-649`) |
| Fallback-Kette (`fallback_models`) | **Nicht vorhanden** (kein Feld in `settings.py`; TUI: `SField::FallbackModels` Text, `settings_defs.rs:335-341`) | Freitext, kommagetrennt |
| Validierung | Keine (leere `repair`-ID = Auto-Fallback auf Reviewer, `:134-135,185-186`) | Keine |
| Gate-Model (System One) | Nur `enabled` + `review_gate` (`:287-297`) | `GateModel` ist `Kind::Text` (`settings_defs.rs:61`) — Modell-IDs sind fix (`typesafe/jev-1.13` / `jev-latest`, `models.rs:342-347`), **bewusst kein Picker** (Abschnitt 2.5) |

`provider_models` (BTreeMap Provider→zuletzt aktive ID, `models.rs:131-140`) ist die bereits vorhandene, nie erfundene Fallback-Quelle: Der Rotator seeded seinen Pool exakt so („auto-seeded from the distinct models of the current config.json ModelSet — never invented", `ops/model_rotator.py:4-5,102-116`). Der Picker erbt dieselbe Regel.

## 2. Model-Picker: Pattern, Katalog, Fallback-Kette, Parität

### 2.1 Provider-Kataloge (Fetch-Quellen)

| Provider (Wire) | Katalog-Endpoint | Auth | Filter/Shape | Quelle |
|---|---|---|---|---|
| open-router | `GET https://openrouter.ai/api/v1/models` | ohne Key öffentlich; mit Key inkl. Presets | 400+ Modelle; `?output_modalities=text`; Felder `id`, `name`, `context_length`, `pricing.{prompt,completion}`, `supported_parameters` (u. a. `tools`, `reasoning`), `:free`-Varianten | OpenRouter-Doku „List all models" (Primärquelle, s. Anhang) |
| tokenrouter | `GET https://api.tokenrouter.com/v1/models` | Bearer (Tokenrouter-Key) | [INFERENCE] OpenAI-kompatibel `{data:[{id}]}` wie die anderen `/v1`-Routen; vor Implementierung per Live-Probe zu verifizieren (Muster wie in-tree `tests.rs:69-89`) | Basis-URL `src/llm/client/wire_flags.rs:4` |
| opencode-go | `GET https://opencode.ai/zen/go/v1/models` | Bearer (OpenCodeGo-Key) | **Im Tree bewiesen:** Live-Smoke-Test liest exakt diesen Endpoint (`src/llm/client/tests.rs:74-83`) | `wire_flags.rs:6` |
| google | `GET https://generativelanguage.googleapis.com/v1beta/models` | `x-goog-api-key`-Header oder `?key=` | Nur `supportedGenerationMethods ∋ generateContent` (sonst Embeddings/Veo/Imagen in der Liste); Präfix `models/` strippen; `nextPageToken`-Pagination | Gemini-API-Doku „models.list" |
| cloudflare | `GET https://api.cloudflare.com/client/v4/accounts/{account_id}/ai/models/search` | Bearer (CF-Token) + Account-ID (beide Felder existieren schon: `settings_defs.rs:321-334`, Streamlit Providers-Tab) | Paginiert (`result_info`); auf Text-Generation-Task filtern [INFERENCE: Feldnamen per Doku/Probe zu pinnen]; ohne Account/Token nur Fallback-Kette | Cloudflare-API-Doku „Model Search" |

Extra-Lanes (`ExtraLanes`: OpenAI-kompatible Basis-URLs, `settings_defs.rs:342-348`) fallen generisch unter `GET {base}/models`, sobald ein Lane-Key vorliegt; ohne Key bleibt es bei der Fallback-Kette. Codex existiert als Provider nicht mehr (`Provider` hat 5 Varianten, `models.rs:25-35`; entfernt in `de61d23`) — `codex`-Katalog entfällt.

**Anzeige-Metadaten pro Eintrag** (für Badge/Detail, nie als harte Filter — Katalogdaten sind pro Provider unterschiedlich vollständig): `context_length` (OpenRouter/Google), Preis pro 1M (OpenRouter `pricing`, sonst leer), `tools`-Badge wenn `supported_parameters ∋ tools` (Orchestrator/Refine brauchen Tool-Support — Hilfetext sagt es schon, `settings_defs.rs:199`), `:free`/Preis-0-Markierung (für die Rotations-Pool-Brücke, s. u.). Ein Eintrag ohne Metadaten zeigt nur die ID.

### 2.2 Streamlit-Pattern (einfach halten)

**Widget:** `st.selectbox` ist in Streamlit abrufbar durchsuchbar (Tippen filtert die Optionsliste im Widget) — das ist das native „durchsuchbare Dropdown", ohne Zusatz-Dependency (Policy im Tree: „stdlib + streamlit only", `web_ui/components/ui.py:3`; `requirements.txt` enthält nur `streamlit>=1.33`). Aufbau pro Rolle:

1. Optionsliste = Fallback-Kette (2.4) **gefolgt von** Katalog-IDs des gewählten Providers, dedupliziert, aktuelle ID immer enthalten (Muster existiert schon für Provider: unbekannter Wert wird vorangestellt, `settings.py:175`).
2. `format_func` zeigt `id · ctx 128k · $0.15/$0.60 · tools` (Detail im Label, da selectbox keine Detailspalte hat); `help`=Providerhinweis.
3. Sentinel-Option `✎ Custom…` als letzte Option: Auswahl blendet ein `text_input` ein (Wert = eingegebene ID). Verlassen wird der Custom-Modus nur über explizites Zurückwählen einer Katalog-ID — so bleibt „beliebige ID" möglich, ohne dass der aktuelle Wert je still umgeschrieben wird.
4. `repair`-Sonderfall bleibt: leere Auswahl ⇒ `None`/Auto (heute `:134-135`); im Picker als explizite Option „Auto (reviewer)" an erste Stelle statt leerem String.

**Das Formular-Problem (der eigentliche Umbau):** `_agents_tab` rendert alles in `st.form("agents-form")` (`:163`). Innerhalb eines Forms löst ein Providerwechsel **keinen** Rerun aus — die Model-Liste kann der Providerwahl nicht folgen. Optionen, absteigend empfohlen:

- **(a) Agents-Tab aus dem Form lösen, pro Rolle Container + ein Save-Button** (oder den vorhandenen Top-Save `settings.py:89-96`, der aus `session_state` liest — Schlüssel `ag-prov-{role}`/`ag-model-{role}`/`ag-eff-{role}`, `:116-128`). Provider-`selectbox` mit `on_change`-Rerun; Model-`selectbox` folgt sofort. Risiko: der Top-Save-Pfad muss auf die neuen Widget-Typen (Katalog-ID statt Freitext, Custom-Sentinel) angepasst werden — genau eine Stelle (`_agents_picks_from_state`).
- (b) Pro-Rolle-`@st.fragment` (Muster vorhanden: `widgets.py:57`) mit eigenem Provider→Model-Kaskaden-State; Save pro Rolle im Fragment. Fünf Save-Buttons statt einem — ehrlich, aber mehr UI-Fläche.
- (c) Form behalten, flache Liste aller Provider mit Präfix-Labels (`open-router: …`) — kein Provider-Filter ohne Submit. **Verwerfen:** erfüllt die Forderung „aus Provider-Fetch pro Rolle" nicht.

**Fetch:** `urllib` (stdlib) gegen Tabelle 2.1, Ergebnis in `@st.cache_data(ttl=3600, show_spinner=False)` (Muster `components/fs.py:128,136,144`), Timeout ~5 s, Fehler ⇒ Fallback-Kette + `st.warning` mit „Retry"-Button (Cache-Bust per `ux.clear()` nur für diesen Key). Keys werden serverseitig aus Env/config gelesen (gleiche Vertrauensgrenze wie `runner.py`, das die `honya`-Binary startet); sie erscheinen nie im UI (Secret-Regel `config_store.py:135-143` bleibt unberührt). Zusätzlich schreibt der Fetch die geteilte Cache-Datei (2.4).

### 2.3 TUI-Pattern (Ratatui-Kit prüfen → vorhanden, kein neues Framework)

Das verwendete Framework ist Ratatui mit eigenem Kit (`src/ui/kit/`). Alle Bausteine für einen durchsuchbaren Picker existieren bereits:

- **`kit::picker`** (`picker.rs`): `Item{label, detail}` (`:32-37`), Subsequence-Score mit Wortstart-/Consecutive-Bonus (`:53-102` — Boundary-Zeichen umfassen `/ . - _ :`, also exakt Model-ID-Syntax wie `google/gemini-3.5-flash`), `filter` gibt Indizes zurück ohne den Katalog zu kopieren (`:108-138`), `render` mit Query-Zeile + Liste (`:167-239`), `render_query` für Suchzeile ohne Liste (`:246-303`).
- **Modal-Muster:** Palette und Reader-Jump sind Picker in `kit::Modal` mit `Sizing::fit_height(clamp(match.len(),1,14)+6)` (`overlay/render.rs:1743-1787`) — die Höhenregel („lange Liste scrollt statt zu wachsen") ist damit schon entschieden.
- **Settings-Einbettung (bewährte Naht):** Die gelandete Settings-Suche hält `search: Option<PickerState>` im `SettingsState` (`state.rs:792`), baut Items aus der Deklaration (`:1452-1457`) und ersetzt den Form-Body durch Query+Matches (`render.rs:1033-1093`). Ein **Model-Picker-Modus nach exakt diesem Muster** (kein neues `Overlay` — vermeidet die vier parallelen Match-Armeen aus `app.md` #12) ist der billigste korrekte Einstieg: `Enter` auf einer `*Model`-Zeile öffnet den Picker-Modus für genau dieses Feld; `Enter` übernimmt (`AgentModel::set_model` → `remember_active_model`, `models.rs:174-177`); `Esc` verlässt ohne Änderung. Die Query-Zeile ist zugleich Freitext-Eingabe: kein Treffer + `Enter` = Custom-ID übernehmen (dieselbe Regel wie Sentinel in Streamlit — Parität im Verhalten, nicht nur im Aussehen).
- **Deklarations-Erweiterung (Idee-11-konform):** Neue `Kind::Model`-Variante in `settings_defs.rs` (neben `Text`/`Select`, `:144-155`) an den sechs Model-Feldern (5 Rollen + `GateModel` **nicht**); `SField::is_text` bleibt wahr (Tippen ohne Picker weiter möglich), `select_domain` bleibt leer. Form-Render zeigt `Wert  ↵ pick` als Affordance (Kit-`form` kennt Hint-Zeilen). Der GUI-/Streamlit-Vertrag „Deklaration einmal" bleibt gewahrt: Streamlit liest die Rollen aus derselben Config-Form, nicht aus `settings_defs` — die **Katalog-Quelle** (2.4) ist der geteilte Vertrag, nicht der Deklarationscode.
- **Katalog-Ladung (UI-Thread-Regel):** Fetch ist Hintergrundarbeit wie Pipeline/Import: Spawn beim Öffnen der Settings (falls Cache älter als TTL), Ergebnis als **neue `AppEvent`-Variante** (Vertrag: neuer Worker→UI-Signaltyp = Variante + `on_app_event`-Arm), Ablage im App-Cache (nicht im clonbaren `SettingsState`-Snapshot). Bis zum Eintreffen rendert der Picker die Fallback-Kette. Kein Netz/Disk im Render (Gegenmuster `app.md` #1).
- **Sofort-Nutzen ohne Netz (Experiment E8):** `←/→` auf `*Model`-Zeilen cyclt durch `provider_models[provider]` + aktuelle ID + `default_model()`. Die Speicherlogik existiert (`switch_provider`, `remember_active_model`); es fehlt nur der Cycle-Arm in `cycle_field`. Das allein ersetzt die häufigsten Tippfehler (Vertipper bei Providerwechsel) noch vor jeder Katalog-Anbindung.

### 2.4 Fallback-Kette & geteilte Cache-Datei (Paritätsvertrag)

Einheitliche Reihenfolge in **beiden** UIs (erfüllt die Owner-Forderung „pro Rolle plus Fallback-Kette"):

1. Aktueller Config-Wert der Rolle (immer sichtbar/auswählbar, auch wenn nicht im Katalog — nie still ersetzen),
2. `provider_models[provider]` der Rolle (zuletzt aktive ID dieses Providers),
3. `Provider::default_model()` (`models.rs:60-68`),
4. Distincte IDs aller Rollen für diesen Provider aus `config.json` (Rotator-Seed-Präzedenz, `model_rotator.py:102-116`),
5. Pool-Einträge aus `free_models.json` mit passendem Provider (Streamlit-Rotation existiert schon, `settings.py:53-58,341-393`; im Picker als Gruppe „pool" markiert; „In Pool übernehmen" ist optionaler Folgeschritt, nicht Teil des Pickers),
6. Provider-Katalog (2.1), falls Fetch frisch genug.

**Geteilte Cache-Datei:** `~/.config/honya/model_catalog.json` = `{fetched_at, source, providers: {wire: [entries]}}`, atomar geschrieben (Muster `config_store.py:_write_config` / `atomic_write_text`), 0600 nicht nötig (keine Secrets; Keys nie mitpersistieren). Wer zuerst fetcht (TUI-Spawn oder Streamlit), versorgt beide; TTL-Vorschlag 24 h Anzeige-Frische, Fetch bei Settings-Öffnung wenn älter. Alternativen: (i) `honya models --provider X` als Headless-Subcommand (Streamlit shellt heute schon zur Binary, `runner.py` Vertrag A; sauberste Trennung, aber neuer CLI-Vertrag + Warten auf Binary-Verfügbarkeit) — als **Folgestufe** nach dem Cache-File-Pfad vormerken; (ii) nur In-Memory je UI — verworfen, beide UIs divergieren dann still (genau das Paritätsproblem von heute).

**Streamlit-Paritätslücken, die mit dem Picker mitwachsen sollten (S):** `curator`-Zeile in beiden UIs (Core hat 6 Rollen, UIs 5 — Flexibilität: Picker-Render über Rollenliste, `curator` als optionale Zeile wie `repair`); `fallback_models`-Editor in Streamlit (heute nur TUI-Textfeld; im Picker = geordnete Mehrfachauswahl bzw. Liste mit ↑/↓ wie Pool-Tab, `settings.py:360-377` als Muster); `extra_lanes` in Streamlit (einfaches Textfeld genügt).

### 2.5 Bewusst kein Picker

- **`GateModel`** (System One): nur zwei feste IDs (`models.rs:342-347`); Textfeld oder 2er-Cycle genügt. Picker-Anbindung wäre Scheingenauigkeit.
- **Pool-Add in Streamlit** (`settings.py:383-384`): profitiert vom selben Kaskaden-Widget (Provider→Model), ist aber kein Settings-Feld; mitpflegen, nicht separat bauen.

---

## 3. Translate-Tab gegen die neue Engine (Pool) — der Live-Status lügt im Default

### 3.1 Event-Matrix serial vs. Pool

Die Engine hat zwei Pfade: seriell (`flow.rs` Hauptloop + `worker.rs`, mit Live-Sink) und Pool (`commit.rs:prozess_chapter_parallel` + `pool.rs`, nur wenn `review_mode == GuardFallback` — dem Default, `flow.rs:624`). Commit-Reihenfolge im Pool ist indexgeordnet (`BTreeMap` + `pop_contiguous_ready`, `commit.rs:332-337`); die Admission ist dynamisch (AIMD-Slots = halbe sich bei Druck, `commit.rs:368-382,458-491`), Dispatch begrenzt (`dispatch_bound(workers)`), Stagger druckabhängig (`:311-330`).

| Signal | Seriell | Pool | TranslateScreen heute |
|---|---|---|---|
| `ChunkStarted` | ✅ `flow.rs:691` | ❌ **nie** (grep über `pool.rs`/`commit.rs`: kein Emit; einzige Stelle ist `flow.rs:691`) | Basis für `pool_active++`, `chunk=(n,total)` (`translate.rs:287-297`) |
| `ChunkStateChanged` | ✅ `worker.rs:116,169,613` | ✅ `pool.rs:204-212` (Translating), `commit.rs:81-85,614` (Approved u. a.), `review.rs:194,348` | ❌ ignoriert (`_ => {}` `:440`) |
| `StreamDelta` / `ThoughtProcessDelta` live | ✅ Live-Sink `worker.rs:220` | ❌ Buffered-Sink (`pool.rs:249-250,420`), **nie replayt** (Replay existiert nur für Lookahead, `lookahead.rs:442`) | Preview hängt an Deltas (`:388-410`) |
| `TranslatorReturned.translated_preview` | leer bei Streaming, sonst Volltext (`worker.rs:540-546`) | 200-Zeichen-Ausschnitt (`pool.rs:305`) | wird ans Preview-Ende angehängt (`:317-328`) — **Completion-Reihenfolge ≠ Datei-Reihenfolge** |
| `UsageUpdate` | pro Attempt (`worker.rs:549-552`) | erst beim Commit-Flush (`commit.rs:250,694`) | Meter springt bei Commits |
| `ReviewerRequested/Returned` | ✅ | ❌ (Guard+Repair statt Reviewer) | Agent-Zeile 3 bleibt „queued"/Retry-Text |
| AIMD-Slots / Commit-Barriere | — | nur Log-Zeilen (`commit.rs:375-382,458-464,483-488`) | unsichtbar |

### 3.2 Befunde (alle gegen `translate.rs` verifiziert)

- **F1 — Zähler/Gauge/Spinner im Pool dauerhaft falsch.** `pool_active` inkrementiert nur in `ChunkStarted` (`:295`), dekrementiert bei Commit/NeedsReview (`:366-382`, saturierend). Im Pool zeigt die Kopfzeile daher `workers 0/1` (`:1230-1235`), die Gauge bleibt `cur=0` ⇒ 0 % (`:1248-1252`), und die „working"-Anzeige bleibt auf „starting…" stehen, weil sie `cur>0` verlangt (`:1207-1212`). `pool_done` zählt dagegen korrekt (geteilter `emit_chunk_committed`, `pipeline.rs:512`). Das ist exakt der Screenshot-Befund (4).
- **F2 — Das korrekte Event wird weggeworfen.** `ChunkStateChanged` trägt `{chapter, chunk, state}` mit `ChunkState::{Queued, Translating, Reviewing, Rejected, Approved, Committed, NeedsReview}` (`model/project.rs:279-287`, `events.rs:84-88`). Alle anderen Konsumenten nutzen es: App (`mod.rs:1035` Kapitel-Arm), Remote-Projektion (`remote_projection.rs:315-324` → Dashboard-Chunkzustand). Nur der TranslateScreen lässt es fallen. Zähler ohne neue Backend-Events ableitbar: aktiv = `Translating|Reviewing`, fertig = `Committed|NeedsReview`, Spitze = Maximum der gleichzeitig Aktiven (statt `pool_max` aus `ChunkStarted`-Hochwasser).
- **F3 — Kein Live-Text im Pool, Preview-Reihenfolge falsch.** Weil der Pool puffert und nie replayt, sieht der Operator pro Chunk erst am `TranslatorReturned` einen 200-Zeichen-Ausschnitt; Deltas und ThoughtProcess-Deltas fehlen komplett (Thought-Panel bleibt auf „waiting…", bis ein Return den Volltext setzt, `:1041-1104`). Angehängte Ausschnitte stehen in **Fertigstellungsreihenfolge**, die Datei wird aber indexgeordnet committed — das Preview widerspricht dem Committed-Stand bei jedem Out-of-order-Fall. Der Screen verwirft zudem die Chunk-Indizes aller Events (`..`-Muster, z. B. `:388-397` StreamDelta ohne Chunk-Check), obwohl das Backend sie überall mitschickt (`events.rs:78-175`).
- **F4 — Singleton-Zeilen flickern.** Drei Agent-Zeilen + ein Thought-Prozess + ein Preview-String (`:61-76,82-87`) werden von beliebig vielen Workern last-writer-wins überschrieben (10 fps Repaint). Bei 3 Workern (Default) ist das primär Rauschen, kein Status.
- **F5 — AIMD/Commit-Barriere unsichtbar.** „Workers x/y" vermengtSemaphore-Aktivität mit Konfigurations-Decke; die reale Admission (`aimd.slots()`) und „fertig, wartet auf Commit hinter langsamem Vorgänger" sind für die UI unsichtbar. Kein Defekt (Log existiert), aber der Tab kann „hängt der Pool oder committet er nur geordnet?" nicht beantworten.
- **F6 — Usage nur bei Commits.** Meter aktualisieren sich im Pool erst beim Flush (`commit.rs:694`). Sekundär, sobald F1/F2 sitzen; optional per-Attempt-Usage aus dem Worker (Accumulator liegt im Dispatcher — kein triviales „mal eben").

### 3.3 Dichte: Pipeline-Panel fix 9 + Thought fix 6 + Preview-Rest (Befund 2)

Geometrie: Skeleton kostet Header+Tabs+Rule+Footer (1–3, `layout.rs:25-36`); Translate teilt den Body fix in `Length(9)` Pipeline + `Length(1)` Band + `Min(6)` Body (`translate.rs:769-776`); der Body stapelt bei Höhe ≥12 und Breite ≥34 einen `Length(6)`-Thought-Panel über das Preview (`:1022-1039`); die Queue nimmt ab Breite 56 eine 34er-Spalte (`:791-800`). `Breakpoint::Narrow` (<80) wird hier **nicht** ausgewertet (nur eigene 56er-Schwelle); `Density` (≤28 Reihen → Compact, `tokens.rs:44-68`) wertet **kein** Screen in `src/app` aus (grep: null Treffer). Zahlenbeispiel 80×24 ohne Toast: Body ≈ 20 Reihen → Pipeline 9 + Band 1 → 10 für Thought(6)+Preview(**4 Reihen**). Genau das ist „Mittelpane: zu viel Inhalt auf kleinem Raum" — Thought und Preview konkurrieren im selben Stapel um dieselben wenigen Reihen.

**Referenz Context-Panel (Befund 3, übernehmen):** Das Project-Seitenpanel ist inhaltshöhen-basiert mit Floor/Cap (`side_layout_heights`, `project.rs:791-820`: Context fix 7, Detail `max(content, floor).min(cap)`, Rest als Lücke) und bricht unter 80 Spalten komplett weg (`:596-609`, Fokal-Reset inklusive). Übertrag auf Translate:

- Pipeline-Panel-Höhe **inhaltsgestaffelt nach `Density`**: Comfortable = 9 (heute), Compact (≤28 Reihen) = 4 (Kopfzeile+Gauge+Usage; Agent-Zeilen fallen weg oder auf 1 Summenzeile), statt fixer 9.
- Thought-Panel im Compact/Narrow-Modus **nicht stapeln**, sondern als umschaltbare Überlagerung/Ersatz des Preview (oder ganz ausblenden; der Panel-Inhalt ist im Pool ohnehin erst ab Return sichtbar, F3).
- Queue-Schwelle 56 → `Breakpoint::Narrow` (80) angleichen (eine Schwelle, `tokens.rs`-Vertrag), Preview bekommt die volle Breite.
- Usage-Meter-Zeile (`:1354-1399`) wird bei Compact zur Kurzform (`run $x · chap $y · retries n`) statt dreier Token-Tripel — heute clippt sie bei schmaler Breite still ab.

### 3.4 Topbar rechts (Befund 1)

`render_header_right` (`chrome.rs:242-333`) zeichnet: Remote-Chip (falls verbunden) + **vier** Tally-Slots (Done/Working/Pending/Failed, `:253-257`, Nullen werden gedimmt, aber gedruckt — `emphasize_zero(false)` nur für Failed, `:301-317`) + Prozent, `GAP=2` zwischen jedem Element. Beispiel 123/4/45/2 done/work/pend/fail, 78 %: ≈ 23 Spalten + Remote ≈ 2–12 → auf 80 Spalten ~30 % der Kopfzeile; die Crumbs verlieren entsprechend Budget (`:148-157`, obwohl sie vorbildlich von links fallen, `:170-238`). Es gibt nur Alles-oder-Nichts (`total >= width → 0`, `:273-275`, greift erst extrem schmal) und keine Priorisierung.

**Shedding-Leiter (Breakpoint-gesteuert, `ui.metrics` liegt schon im `Ui`-Kontext):**

- **Narrow (<80):** nur Prozent + nicht-NULL-Slots (Working/Failed zuerst); Remote-Chip nur als Glyphe ohne Watcher-Zahl; `GAP=1`.
- **Medium (80–119):** alle Slots, aber NULL-Slots ohne Failed-Semantik ausblenden (Failed-0 darf weiter als dezente `✕0` repräsentiert bleiben? Vorschlag: Failed erscheint nur wenn >0 — „failure must not shout at zero" steht schon im Code `:305-306`).
- **Wide (≥120):** wie heute (Vollanzeige inkl. Watcher-Zahl).

Attraktiv ist, dass die Leiter in `render_header_right` lokal ist (Messung existiert schon, `:250-272`) und die Chrome-Tests (`chrome.rs:473+`) Breiten-Snapshots an 40/60/80/120 bereits als Muster führen. Dieselbe Leiter im Streamlit-Kopf wäre Paritäts-Zucker, aber nicht Teil dieser Forderung (Streamlit-Kopf ist sidebar-basiert, `app.py:102-140`, kein dichter Topbar-Befund).

## 4. Vorschlag Translate-Neuverdrahtung (ohne Backend-Umbau, außer wo markiert)

1. **Per-Chunk-Live-Tabelle statt Singleton:** `BTreeMap<usize, ChunkLive{state, attempt, tokens, tail}>` im Screen, gespeist aus `ChunkStateChanged` (Wahrheit) + vorhandenen Events (alle mit Chunk-Index). Daraus: Kopfzähler (F1/F2 behoben), Gauge = fertig/gesamt statt „zuletzt gestartet", Per-Chunk-Zeilen für die aktiven Chunks (eine Zeile je in-flight Chunk: `#5 Translating · attempt 2 · 1.2k tok`), begrenzt + `+N more` — das ist die „Mittelpane in gutem Maß" und zugleich die Engine-Wahrheit. Serial-Modus rendert dieselbe Tabelle mit ≤1 aktiver Zeile (kein Sonderzweig nötig).
2. **Pool-Buffered-Replay (Backend, S):** Nach `Finished` im Pool die gepufferten Events wie im Lookahead-Pfad replayen (`lookahead.rs:442` als Vorlage; Sink-Arc liegt im Worker schon vor, `pool.rs:249-250`). Wirkung: Live-Text und Thought-Deltas kehren in den Pool zurück, als gebündelte Bursts pro Chunk-Ende (kein Live-Streaming, aber vollständiger Text statt 200-Zeichen). Preview-Reihenfolge bleibt Completion-Ordnung — erst die Per-Chunk-Tabelle (1) macht sie ehrlich (Zeilen nach Index sortiert, Status zeigt Commit-Lag). **Nicht** als Live-Sink umbauen (Interleaving mehrerer Streamer in einem String ist schlechter als Bursts).
3. **Density/Breakpoint im Translate-Screen** wie 3.3 (Context-Panel-Muster). Queue-Schwelle an `Breakpoint::Narrow` angleichen.
4. **Optional (M):** `AIMD-Slots` als `AppEvent::PoolAdmission{slots, bound}` aus dem Dispatcher (Log-Zeile `commit.rs:458-488` existiert, nur der Kanal fehlt) → Kopfzeile kann `workers aktiv/aimd/ceiling` zeigen. Erst nach 1.–3. bewerten.

## 5. Kosten-Nutzen-Ranking

| Rang | Maßnahme | Kosten | Nutzen | Risiko | Parität |
|---|---|---|---|---|---|
| 1 | Translate-Zähler/Gauge aus `ChunkStateChanged` (F1/F2) | S | Hoch (Default-Modus lügt heute) | Niedrig (rein Screen-seitig, Event existiert) | Remote zeigt es schon korrekt |
| 2 | Streamlit Agents-Tab: De-Form + Model-Selectbox-Kaskade + Fallback-Kette (2.2/2.4) | S–M | Hoch (Owner-Forderung; Tippfehlerklasse weg) | Mittel (Top-Save-Pfad + Form-Aufbruch) | TUI folgt in Rang 3 |
| 3 | TUI-Model-Picker (Picker-Modus in Settings, `Kind::Model`, Catalog-Cache) | M | Hoch (Parität zu 2; Cache von Streamlit nutzbar) | Niedrig–Mittel (Muster vorhanden; neuer AppEvent-Typ) | Kern des Paritätsvertrags |
| 4 | Pool-Buffered-Replay (F3, nur Backend) | S | Mittel–Hoch (Live-Text im Pool zurück) | Niedrig (Lookahead-Vorlage existiert) | Streamlit-Monitor liest Disk-Commits, unberührt |
| 5 | Density+Breakpoint im Translate-Tab (3.3) | S–M | Mittel–Hoch (Befund 2) | Niedrig (Snapshot-Tests als Netz) | n/a (TUI-only) |
| 6 | Header-Shedding-Leiter (3.4) | S | Mittel (Befund 1) | Niedrig | Streamlit optional |
| 7 | Per-Chunk-Live-Zeilen im Pipeline-Panel (4.1 Anzeige-Teil) | M | Mittel (Engine-Wahrheit sichtbar) | Mittel (Layout-Churn) | Remote-Dashboard hat Chunk-Zustand schon |
| 8 | `←/→`-Cycle über `provider_models` (2.3 Sofort-Nutzen) | S | Mittel (sofort, ohne Netz) | Niedrig | Streamlit-äquivalent = Kaskade Punkt 2 |
| 9 | AIMD als Event (4.4) + `honya models`-CLI (2.4) | M | Niedrig–Mittel | Mittel (neue Verträge) | Folgestufe |
| 10 | Curator-Zeile + `fallback_models`/`extra_lanes` in Streamlit (2.4) | S | Niedrig (Vollständigkeit) | Niedrig | schließt Paritätslücken mit |
**Empfohlene Reihenfolge:** 1 sofort (eigenständig, testbar ohne UI-Umbau). Dann 2+3 als ein Paket mit der Cache-Datei als gemeinsamem Vertrag (Reihenfolge egal, solange Cache-Form zuerst fixiert ist); 8 kann als erster TUI-Schritt vorab landen. 4 und 5/6 als nächstes TUI-Paket. 7 erst, wenn 1+4 stehen (Per-Chunk-Zeilen ohne korrekte Zähler/Replay sind Dekoration). 9/10 nach Gelegenheit.

## 6. Experimente (falsifizierbar)

- **E1 (S) — Zähler aus `ChunkStateChanged`.** Unit-Test im Screen: synthetische Pool-Sequenz (`ChunkStateChanged Translating` ×3, `Committed` ×1 …) ohne ein einziges `ChunkStarted` → Kopfzeile `workers 2/3 · done 1/N`, Gauge >0. Serial-Sequenz unverändert grün. **Verwerfen**, wenn `ChunkStateChanged` im Pool nicht alle Übergänge abdeckt (Gegenprobe: Event-Capture eines Mock-Pool-Laufs auf Vollständigkeit der Zustandsmaschine prüfen).
- **E2 (S) — Buffered-Replay im Pool.** Replay-Aufruf nach `Finished` (Vorlage `lookahead.rs:442`); Mock-e2e: Pool-Lauf zeigt vollständigen Chunk-Text im Preview (statt 200-Zeichen-Schnipsel) und Thought-Deltas vor dem Return. **Verwerfen**, wenn Bursts das 10-fps-Repaint messbar sättigen (Frame-Zähler/`debug`-Bus) — dann Per-Chunk-Puffer im Screen statt Replay.
- **E3 (M) — Katalog-Spike 2 Provider.** Nur OpenRouter (öffentlich) + OpenCodeGo (bewiesen, `tests.rs:69-89` als Vorlage für `#[ignore]`-Live-Test): Fetch → Cache-Datei → beide UIs lesen sie (Streamlit-Selectbox einer Rolle, TUI-Picker-Liste). **Verwerfen/erweitern**, wenn Tokenrouter/Google/Cloudflare-Shapes per Probe nicht zur Tabelle 2.1 passen — dann erst diese drei live verifizieren, bevor sie in den Picker kommen.
- **E4 (S–M) — Streamlit De-Form-Prototyp (1 Rolle).** Provider-Selectbox außerhalb Form mit Rerun-Kaskade, Top-Save (`:89-96`) speichert Rolle korrekt; Providerwechsel anderer Rollen verliert keine Eingaben (Session-State-Keys). **Verwerfen**, wenn der Form-Aufbruch den Save-Pfad sprengt — dann Fallback (b) Fragmente pro Rolle.
- **E5 (S) — Density im Translate-Tab.** Snapshot-Tests (`draw_test`-Konvention in `translate.rs`-Tests) bei 40/60/80/120 Spalten × 20/24/40 Reihen: Compact ⇒ Pipeline ≤4 Reihen, Thought nicht gestapelt, Preview ≥ Rest; Comfortable ⇒ heutiges Bild pixelgleich. **Verwerfen**, wenn Compact die Agent-Info so weit versteckt, dass der Run-Zustand schlechter ablesbar ist — dann nur Thought-Entstapelung behalten.
- **E6 (S) — Header-Shedding.** Chrome-Tests bei 40/60/80/120 mit Tally 123/4/45/2 + Remote: Narrow zeigt nur Prozent + Nicht-Null; kein Element ragt über die Zeile; Crumbs-Budget wächst messbar um die geshedeten Spalten. Screenshot-Abgleich im tmux bei 80 Spalten (Befund-1-Terminal).
- **E7 (M) — Per-Chunk-Zeilen.** Nach E1+E2: Pipeline-Panel zeigt aktive Chunks als Index-Zeilen (Snapshot bei 3 aktiven + 1 commit-lagging Chunk). **Verwerfen**, wenn Zeilen die Queue-Panel-Info (rechtes Panel, `translate.rs:871+`) nur duplizieren — dann bei Zähler+GAUGE bleiben.
- **E8 (S) — `←/→`-Cycle Modell.** `provider_models`-Cycle in `cycle_field` inkl. `repair`-Gedächtnis (`state.rs:691` existiert); Test: Providerwechsel → `←` stellt erinnerte ID wieder her. Kein Netz nötig; Kill-Kriterium: Cycle-Reihenfolge verwirrt (dann nur Erinnerungs-Anzeige im Picker, kein Cycle).

## Anhang: Verifikation dieser Recherche

Gelesen: `ai-guide/research/{ideas-tui-2026-12-11,app,llm,pipeline,problems-scan-2026-12-11-A/B}.md` (Köpfe + relevante Findings); `web_ui/{app.py,views/settings.py (voll),views/monitor.py,components/{config_store,widgets,runner}.py}`; `src/model/{models,config,settings,events,project}.rs` (relevante Abschnitte); `src/app/flows/settings_defs.rs`, `src/app/overlay/{state,render,mod}.rs` (Settings/Picker-Teile), `src/app/screens/{translate.rs (State, on_app_event, Render),project.rs (Panes)}`, `src/app/remote_projection.rs`; `src/ui/{chrome,layout}.rs`, `src/ui/kit/{picker,tokens}.rs`; `src/agents/pipeline/{pool,commit,flow,worker,lookahead,attempt}.rs` (Event-Emissionen, Sink, Dispatcher); `src/llm/client/{tests,wire_flags}.rs`, `src/ops/doctor.rs`; `ops/model_rotator.py` (Pool-Seed). Externe Katalog-Fakten per Web-Suche gegen Primärquellen (OpenRouter-Doku, Gemini-API-Doku, Cloudflare-API-Doku); Tokenrouter-`/models`-Shape und Cloudflare-Feldnamen sind als `[INFERENCE]` markiert und per Live-Probe (E3) zu pinnen, bevor Code sie annimmt. Nicht ausgeführt: Build, Tests, TUI-/Streamlit-Start — alle Wirkungsaussagen sind Code-Befunde mit Anker; Screenshot-Zuordnungen (insb. „Mittelpane" = Translate-Body-Stapel) sind aus der Layout-Geometrie abgeleitet und als solche lesbar.
