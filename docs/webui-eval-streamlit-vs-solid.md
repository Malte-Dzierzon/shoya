# Web-UI-Eval: Streamlit behalten oder eigene Solid-UI?

Phase 1 (nur Evidenz, kein Bau). Quellen: Referenz-App
`/home/xealom/Projects/AI-Stack/benchmarks/apps/web` (+ `apps/api`,
`packages/core`), Ist-UI `web_ui/` in diesem Repo. Alle Aussagen mit
Pfad belegt; Aufwände sind Schätzungen `[INFERENCE]` (siehe §6).
Repo-Regeln: `AGENT.md:86-149` (§2.1 Naming `shoya`/`~/.config/honya/`,
§2.2 ≤700 pure LOC pro neuem Rust-Modul, §2.3 atomare Writes / keine
Total-SSE-Timeouts / Idle-Watchdogs, §2.4 keine Secrets in Logs) und
`AGENT.md:150-168` (§3: Streamlit-Dashboard = `web_ui/{app,components,views}/`,
Debug-Bus dateibasiert ohne Sockets).

## 1. Referenz-Steckbrief (`benchmarks/apps/web`)

### Stack

| Baustein | Beleg |
|---|---|
| `solid-js 2.0.5`, `@solidjs/web 2.0.5` | `apps/web/package.json:14-16` |
| `@subf/ui 0.5.1` (Runtime-Dep) | `apps/web/package.json:15` |
| `@subf/unocss 0.5.0`, `unocss: "latest"` (ungepinnt!), `vite ^8.4.1`, `vite-plugin-solid 3.0.0-next.27` (Prerelease-Pin) | `apps/web/package.json:19-22` |
| `@ahb/core 0.1.0`, Dev-Alias auf `../../packages/core/src` (Typen `types.ts`, `metrics.ts`, `telemetry.ts`, `markdown.ts`, `rankings-grader.ts`) | `vite.config.ts:9`, `tsconfig.json:10`, `packages/core/src/` |
| Entry: `render(() => <App/>, #root)` + `styles.css` + `virtual:uno.css` | `src/main.tsx:1-8` |

### UI-Library `@subf/ui` — wie tief integriert?

`@subf/ui` = ungestylte, accessible Primitiven für Solid 2.0 mit
Base-UI-API, **null CSS**, einzige Runtime-Dep `@floating-ui/dom`
(`node_modules/@subf/ui/README.md:9-15`); Import pro Subpfad
(`@subf/ui/dialog`, `@subf/ui/button`, …; Export-Map in
`node_modules/@subf/ui/package.json:31ff`). Die Referenz nutzt sie
überall als **dünne Wrapper** in `src/components/` (Visuals komplett
eigene UnoCSS-Klassen auf `data-[…]`-States + CSS-Variablen):

- Wrapper auf `@subf/ui`: `Button.tsx` (Varianten primary/secondary/
  ghost/danger × sm/md/lg, `buttonClasses()` wiederverwendet in
  `Dialog.tsx:6`), `Dialog.tsx` (Portal/Backdrop/Viewport/Popup),
  `Tabs.tsx` (List + animierter Indicator `--active-tab-left/width`),
  `Select.tsx`, `ModelPicker.tsx` (Combobox + Slider),
  `FormControls.tsx` (Checkbox/Input/Switch/Textarea),
  `SegmentedControl.tsx`, `Collapsible.tsx`, `Tooltip.tsx`,
  `PageHeader.tsx` (Breadcrumbs).
- Eigene Komponenten (kein `@subf/ui`): `Badge.tsx` (Varianten +
  `StatusBadge`/`DemoBadge`), `DataTable.tsx` (reine Anzeige-Tabelle
  + `LoadingState`/`EmptyState`), `Icons.tsx`, `Stat.tsx`.
- Alle 14 über `components/index.ts:1-14` exportiert. **Kein
  Editable-Grid/Data-Editor in der verwendeten Auswahl** — Tabellen
  sind Anzeige.

### CSS-System

`uno.config.ts:1-12`: nur `presetWind4()` + `transformerVariantGroup({separators:[":"]})`
+ Font-Override (`Inter`/`JetBrains Mono`). `@subf/unocss` ist ein
kuratiertes UnoCSS-Subset (Wind3/Wind4, Icons, Web-Fonts,
Transformer; `node_modules/@subf/unocss/README.md:9-22`). Das eigentliche
Theme liegt **nicht** in UnoCSS, sondern als CSS-Variablen in
`src/styles.css:7-104` (`:root` light, `.dark`). Dark-Mode: Klasse
`dark` auf `<html>`, `localStorage["ahb-theme"]`, Inline-Script in
`index.html:11-19` setzt sie vor dem ersten Render (kein FOUC);
Toggle per Effect in `App.tsx:59-71`. Kein Shade von
`prefers-color-scheme` (ohne gespeicherten Wert immer light).

### App-Architektur, State, Datenfluss, Backend

- **Routing:** handgerollt, kein Router-Paket. `App.tsx:11-34`
  (`Route`-Union + `parseHash`), `hashchange`-Listener (`App.tsx:73-80`),
  Views: `Benchmarks`(+Detail), `Experiments`, `ExperimentDetail`,
  `Runs`(+RunDetail), `Compare`; `renderers.tsx` rendert Artefakte
  (sandboxed iframe, Markdown, JSON pretty/raw).
- **State:** lokal `createSignal`/`createEffect`/`createMemo`,
  `createStore` nur in `criteria.ts` (Row-Identität beim Tippen —
  per Test `test/criteria.test.ts` abgesichert). Kein globaler Store.
- **Daten:** eigenes `createQuery` (`src/query.ts:1-23`, Kommentar:
  Solid 2 entfernte `createResource`/`onMount`; Stale-Guard per
  Laufzähler, manuelles Refetch). `api.ts:7-55`: `fetch`-Wrapper
  `req<T>` (JSON, Fehler `{error}`), Endpunkte
  `/api/benchmarks|experiments|runs|harnesses` inkl.
  `/{id}/start|cancel|grade|events|artifacts`; Upload als
  Base64-JSON (`content_base64`, `api.ts:51-52`) aus
  `<input type="file">` (`views/Benchmarks.tsx:303`).
- **Live:** SSE `subscribeRun` (`api.ts:58-68`): `EventSource`
  `/api/runs/:id/stream`, Named Events `event|run|artifact`;
  genutzt in `views/Runs.tsx:489` und `views/ExperimentDetail.tsx:622`.
- **Backend existiert:** `benchmarks/apps/api` — Node
  `node:http` + `node:sqlite`, praktisch ohne Dependencies
  (`apps/api/package.json:12-14`), `server.ts` (670 Zeilen): REST +
  SSE (`subscribers`-Map + `publish`, `server.ts:82-89`), CORS `*`,
  Port `AHB_PORT` Default 3023 (`server.ts:22`), liefert
  `apps/web/dist` aus inkl. SPA-Fallback (`server.ts:138-153`).
  Dev: Vite-Proxy `/api → localhost:3023` (`vite.config.ts:13`),
  Prod: ein Node-Prozess (API serviert dist).
- **Workflow:** Workspace-Root (`benchmarks/package.json:6-16`):
  `dev` = `vite --port 3024`, `build`, `preview`, `typecheck`
  (`tsc --noEmit`), `test` = `node --test test/*.test.ts`.
  `start.sh:19-27` baut bei Bedarf und startet `node
  apps/api/src/server.ts`. Einziger Web-Test:
  `test/criteria.test.ts` (3 Editor-Identitäts-Tests, keine UI-Tests).

## 2. Design-Extrakt (übertragbar)

Exakte Tokens aus `benchmarks/apps/web/src/styles.css:7-104`:

| Token | Light | Dark |
|---|---|---|
| `--bg` | `#f6f6f3` | `#0b0c0e` |
| `--surface` / `--surface-subtle` / `--surface-hover` | `#ffffff` / `#efefe9` / `#e7e7e0` | `#121418` / `#181b21` / `#20242c` |
| `--fg` / `--fg-secondary` / `--muted` | `#141413` / `#454540` / `#6c6c65` | `#f1f3f5` / `#b9bec7` / `#838996` |
| `--border` / `--border-strong` | `#e1e1da` / `#c6c6bc` | `#252932` / `#39404e` |
| `--accent` / `--accent-hover` / `--accent-fg` | `#1d4ed8` / `#1e40af` / `#ffffff` | `#60a5fa` / `#93c5fd` / `#090b0f` |
| `--ok` / `--warn` / `--bad` | `#15803d` / `#b45309` / `#b91c1c` | `#4ade80` / `#fbbf24` / `#f87171` |
| `--radius-xs/sm/md` | `2px / 4px / 5px` („crisp, never bubbly") | gleich |
| `--shadow-sm/pop`, `--backdrop` | `0 1px 2px …(.05)` / 2-lagig / `rgba(20,20,19,.42)` | `.40` / 2-lagig / `rgba(0,0,0,.65)` |

Status-Triaden einheitlich `base + subtle(8–12%) + border(28–32%)`.
Typografie: Inter (400–700) + JetBrains Mono per Google Fonts
(`index.html:10`), Body 16px/1.65 (`styles.css:122-132`), `.num` =
Mono + `tabular-nums` (`styles.css:140-143`). Stilregeln:
1px-Hairlines statt Schatten-Flächen; Buttons h-9/10/11,
`rounded-(--radius-sm)`, `focus-visible` 2px-Outline
(`Button.tsx:26-33`); Cards = `surface` + Border + `radius-md`;
Inputs h-9 + `shadow-sm`, Fokus = Accent-Rahmen
(`ModelPicker.tsx:29`); Tabellen-Header `surface-subtle` + Hairline
(`DataTable.tsx:34`); Badges = Triaden-Füllung + Hairline
(`Badge.tsx:15-22`); Tabs/Underlines 2px-Accents (`Tabs.tsx:38`);
Dialog `max-w-lg`, `p-6`, `shadow-pop`, Backdrop-Blur
(`Dialog.tsx:30-34`); Page-in 260ms + `prefers-reduced-motion`-Respekt
(`styles.css:161-173`).

**1:1 übernehmbar:** Tokenwerte/Triaden-System, Fontstacks, `.num`,
Hairline-Prinzip, Fokus-Regel, Reduced-Motion, Dark-Toggle-Mechanismus
(`index.html`-Inline-Script + `localStorage`).

**Muss Shoya-eigen bleiben:**

- **Befund Konvergenz:** Shoyas Dark-Theme ist bereits deckungsgleich
  zur Referenz-Darkline — Accent `#60A5FA`/`#93C5FD`, Ok/Warn/Bad-
  Triaden inkl. alpha-Werte, `SHADOW_POP`, `BACKDROP`, Fonts
  (`web_ui/components/theme.py:13-53,108-123` vs. oben). Differenzen
  nur Flächen (`#111418/#171C23` vs. `#0b0c0e/#121418`) und Radius
  (Shoya Basis 4px, sm 3px — `theme.py:97-99`). „Ähnlich, aber nicht
  100 %" ist im Ist-Zustand **erreicht**; der neue Teil wäre allein
  die Referenz-Lightline (warmgraues `#f6f6f3`-System) — Shoya hat
  parallel eine eigene, nie emittierte Light-Spec
  (`LIGHT_COLORS`, `theme.py:55-95`). Nur **eine** Light-Linie darf
  am Ende existieren (Entscheid Light-Spec vs. Referenz-Light).
- Shoya-Semantik: Status `Pending/Partial/Done/NeedsReview/Skipped`
  (`STATUS_TONES`, `theme.py:125-135`), 2:3-Buchcover-Overview,
  dichte Monitor-/QA-Ansichten (Kicker/Facts) — dafür gibt es kein
  Referenz-Äquivalent; hier bleibt Shoya Handschrift.

## 3. Shoya-Ist-Inventar (`web_ui/`, nur `streamlit>=1.33`)

Aufwand = Rebuild in Solid+Backend, Begründung je Feature.

| Feature (Beleg) | Kommunikation | Rebuild |
|---|---|---|
| Shell: Sidebar-Nav, Shelf-Picker mit `query_params`+Persist, Live-Count (`app.py:19-101`) | `resolve_shelf` (`components/fs.py:79-86`) | normal — Routing trivial, Shelf-State über Views/URL ist der Inhalt |
| Overview: Projekt-Cards, Cover 300×450 PIL-Crop gecacht, Progress, Direction aus `PROJECT.md`-Data-Block, Start/Stop/Export/Edit (`.switch_page`) (`views/overview.py:103-290`) | `shelf_projects`, Binary-Spawns (`components/actions.py:110-144`) | schwer — Cover-Erzeugung nötig (serverseitig oder CSS `object-fit`), Spawn-Aktionen |
| Import: `file_uploader`, lose Shelf-Dateien, Spawn `--import`, Copy-Paste-Fallback (`overview.py:63-101`, `actions.py:73-101`) | Datei → `shoya --import` | normal — Upload im Browser trivial, Validierung/Spawn ist Backend |
| Project: Vol/Chapter-Liste, Filter (`All/NeedsReview/Pending/Done`)+Suche, Requeue, Bible-Popover, Notice+\|switch_page (`views/project.py:21-352`) | `scan_volume`, `requeue_*` (`components/runner.py:121-136`) | normal — Lesen trivial, Requeue = Backend-Aktion |
| Monitor: Pipeline-Flow, Chunk-Telemetrie, Live-Preview, Log-Tail + Download; `@st.fragment(run_every=2)` nur bei lebendem Run (`views/monitor.py:1-7,382-409`, `components/widgets.py:45-72` 6s) | Aggregation aus `.honya.lock`-PID, Session-Checkpoint (Heartbeat 90s), `debug.log` (`components/fs.py:347-463`) | schwer — 3 Datenquellen live zusammenführen; SSE/Polling neu |
| **Lexicon-Editor**: `data_editor` für GLOSSARY/CHARACTERS, Parse-once-Slots + `_key`-Merge (gefilterte Rows nie verlieren), STYLE-Regelkarten + Sprach-Templates, Paste-Import; Data-Block byte-identisch (`views/lexicon.py:1-8,111-141,410,523`) | `parse_/render_*_body` + `save_body_preserving_data` (`components/fs.py:482-1119`) | **schwer (härtester Block)** — kein Editor-Grid in der Referenz (`DataTable` nur Anzeige); Merge-Semantik muss neu gebaut + getestet werden |
| QA & Reader: Zeilen-Gutter, Marker-Toggle, Review-Filter, Banner-Parsing (DE/EN/TH), Lexikon-Highlight (Stem-Match + Tooltip) (`views/qa.py:1-47,68-124`) | spiegelt Rust-Reader-Regeln (`qa.py:40-42`) | schwer — Regex-/Bannerlogik muss exakt zur Rust-Semantik passen |
| Settings: 4 Tabs; Provider→Model-Kaskade aus **Rust-Cache-Dateien** (kein Provider-API-Call, `views/settings.py:127-157`); Keys mit Redaction/Env-Override/`0600`; Pipeline/Export; Sprachcode-Mapping `de→german` (`settings.py:54-102`) | `load/merge/atomic save config.json` (`components/config_store.py:1-159`) | schwer — Kaskade + Secret-Handling; Referenz-`ModelPicker` (live ACP-Discovery) ist Vorbild nur fürs Gefühl, Datenquelle ist offline |
| Run-Steuerung: detached `Popen --headless`, Stop per SIGTERM auf Lock-PID, Queue nur in `session_state` (Klick-getrieben) (`components/runner.py:1-164`, `actions.py:125-144`) | CLI-Spawns, `.honya.lock` | normal — Spawn aus Backend; Queue-Besitz (wer persistiert sie serverseitig?) ist Designarbeit |
| FS-Schicht: Shelf/Projekt/Volume-Scan, mtime-Cache, `dir_sig`, atomare Writes, Data-Block-Split/Preserve, MD-Tabellen-Parse/Render, PID/Heartbeat (`components/fs.py:1-13,140-535`) | alles dateibasiert zum Rust-Core | schwer als Port — aber Kern existiert in Rust (§4a) |
| Theme über Streamlit: 1128 Zeilen `unsafe_allow_html`-CSS auf `data-testid`-Selektoren (`components/ui.py:70ff`, `inject_global_css` `app.py:16`) | Streamlit-DOM | entfällt bei Migration; heute: Wartungsrisiko bei Streamlit-Upgrades auf DOM-Selektoren `[INFERENCE]` |

Wirklich genutzte Streamlit-Features: `navigation/Page`
(`app.py:53-99`), `cache_data` mit mtime/dir-Signatur (`fs.py:140ff`),
`fragment(run_every)` (Monitor/widgets/Lexicon), `session_state`
 überall, `query_params`, `file_uploader`, `data_editor` ×2,
`popover`, `tabs`, `download_button`, `toast`, `switch_page`,
`columns/progress/expander`. Nichts davon ist exotisch — genau
darum ist Streamlit hier produktiv; die harten rebuildbaren Teile
sind `data_editor`-Merge, Fragment-Live und Cache-Invalidierung.

## 4. Backend-Frage (kritisch)

Shoya hat **keinen** HTTP-Server (kein `axum/hyper` in
`Cargo.toml:14-84`; `TcpListener` nur in LLM-Mock-Tests). Die UI
dupliziert Rust-Semantik in Python: `config_dir` als „Mirror von
`crate::config::config_dir_from`" (`components/fs.py:45-60`),
atomare Writes „same semantics as Rust `atomic_write`"
(`fs.py:9-10`), QA-Highlight „mirroring the Rust reader rules"
(`qa.py:40-42`). Das ist die eigentliche technische Schuld —
unabhängig vom Frontend.

**(a) Rust-Axum-Server im `shoya`-Binary.** Handler rufen
vorhandene Domain-Funktionen: `scan_projects/scan_one_project/
scan_volumes/scan_chapters` (`src/workspace/io/scan.rs:23-149`),
`atomic_write` (`src/fs.rs:29`), `load/save/config_dir`
(`src/config.rs:72,203,361`). Frontend als `dist/` ins Binary
eingebettet ⇒ `shoya web` = ein Prozess, kein Node/Python zur
Runtime. Zu beachten: §2.2 (≤700 LOC/Modul), §2.3 (SSE ohne
Total-Timeouts), §2.4 (Keys nie zurück ins Frontend unredigiert),
Bind nur `127.0.0.1`. Neue Deps (Axum/Tower/Embed) + Packaging-Frage
(`Cargo.toml:12` schließt `web/` heute aus dem Crate aus) sind
offen. Aufwand Backend ~8–14 PT `[INFERENCE]`. Risiko: größter
Vorlauf, dafür entfällt die Python-Spiegelung komplett.

**(b) Python-FastAPI-Sidecar.** `fs.py`/`config_store.py`/
`runner.py`/`actions.py`/`model_catalog.py` sind bis auf
`@st.cache_data`/`session_state` reine Logik ⇒ ~80 % wiederverwendbar,
Backend ~3–5 PT `[INFERENCE]`; Provisionierung existiert schon
(`sha:406-446` venv + pip; nur `requirements.txt` tauschen).
Aber: zwei Runtimes bleiben (Python + Node zur Buildzeit), die
Python↔Rust-Spiegelung bleibt (Drift-Risiko), und ein späterer
Axum-Wechsel bezahlt das Backend zweimal.

**(c) Static-Frontend + File-System-Access.** **Verwerfen.**
Browser-Sandbox kann weder `shoya --headless/--import` spawnen
(`actions.py:115-119`, `runner.py:71ff`) noch SIGTERM auf die
Lock-PID senden (`actions.py:125-144`), nicht ohne Picker in
`~/.config/honya/` lesen/schreiben (0600-Config,
`config_store.py:3-6`), keine PID-Liveness/Heartbeat
(`fs.py:347-389`) und keine verlässliche Dir-Aufsicht. FS-Access
(Chromium-only) deckte höchstens „Shelf-Ordner wählen" ab — alles
Operative bliebe unerfüllbar. Ein „privilegierter lokaler Agent"
wäre nur (a)/(b) unter anderem Namen.

## 5. Pro/Contra: Streamlit behalten vs. Solid+eigene UI

| Dimension | Streamlit (Ist) | Solid + eigene UI |
|---|---|---|
| Dev-Geschwindigkeit neuer Views | **+** Widgets gratis (`data_editor`, `file_uploader`, `popover`); Referenz-Views sind 7–40 KB Handbau | − jede View + Grid/Editor selbst gebaut; `@subf/ui` ohne Data-Editor |
| Design-Kontrolle | − nur per `unsafe_allow_html`-Override auf Fremd-DOM (`ui.py`) | **+** eigenes DOM; ABER Token-Parität zur Referenz ist heute schon erreicht (§2) — Design allein trägt keine Migration |
| Performance/Live (Monitor!) | − `fragment(run_every=2/6)` = Polling-Reruns; Idle-0-CPU ist erkämpft (`monitor.py:5-6`) | **+** SSE-Push wie Referenz (`api.ts:58ff`); lokal 1 Nutzer ⇒ Komfort-, kein Funktionsgewinn |
| Wartbarkeit | − Python spiegelt Rust-Semantik dreifach (§4) | **+** nur mit (a) Axum; mit (b) FastAPI unverändert |
| Dependencies | **+** nur Python (runtime); Streamlit `>=1.33` offen gepinnt (`requirements.txt:1`) | − Node-Toolchain neu; Referenz selbst riskant: `unocss:"latest"`, `vite-plugin-solid` Prerelease, `@subf/ui 0.5.1` pre-1.0 `[INFERENCE: Churn]` |
| Testbarkeit | ◦ reine Helper testbar (`ui.py:12-13`), Views nur manuell | ◦ Referenz testet nur Logik (`criteria.test.ts`); Axum-Handler wären wie Rust-Tests gut unit-testbar |
| Start-Komfort Owner | − `sha web` lädt `web_ui` per Tag + venv + pip (`sha:232-446`) — Netz beim Erststart; Parity-Test `WEB_FILES` (`src/ops/install_launcher.rs:497ff`) | **+** mit (a): ein Binary, embedded UI, kein venv/pip/Node zur Runtime; mit (b): wie heute |
| Langfrist-Risiko | Rerun-Decke + DOM-CSS-Fragilität, aber reifes Framework | junges Ökosystem (Solid 2, `@subf/ui` 0.5.x); Axum selbst unkritisch |

## 6. Empfehlung

**Migration — gestaffelt, mit Rust-Axum-Backend (a), Streamlit
parallel bis zum Parity-Gate.** Begründung: Nicht das Design trägt
(das ist §2 zufolge schon da), sondern (i) ein Binary ohne
venv/pip-Provisionierung, (ii) Ende der Python↔Rust-Spiegelung,
(iii) SSE-Monitor ohne Rerun-Workarounds (`_lex_state`-Slots,
Klick-Queue, mtime-Caches sind alles Symptome des Rerun-Modells).
FastAPI (b) wäre schneller, bezahlt das Backend aber zweimal und
konserviert die Spiegelung — nur wählen, falls das Axum-Backend
explizit nicht gewollt ist.

**MVP (Scheiben, PT `[INFERENCE]`):**

0. Axum-Gerüst + Static-Embed + Scan-/Config-DTOs (read-only) — 3–4
1. Shell (Hash-Nav, Shelf-State/URL, Theme) + Overview read-only — 4–6
2. Monitor read-only live (2s-Polling reicht fürs MVP, SSE danach) — 3–5
3. Project + Run-Aktionen (Start/Stop/Requeue, Import) — 3–5
4. Settings (inkl. Kaskade, Keys nur redigiert) — 4–6
5. Lexicon-Editor (data_editor-Ersatz + Merge-Regel mit Tests) — 6–10
6. QA & Reader (Highlight-/Banner-Port) — 4–7

Gesamt ~27–43 PT. **Nicht im MVP:** Lexicon-Editor, QA-Highlighting,
Key-Eingabe ohne Redaction-Pfad, persistente Run-Queue.
Migrationsreihenfolge: Backend-first (Overview/Monitor-DTOs) →
Views in obiger Reihenfolge; Streamlit bleibt Default und Fallback,
`shoya web` läuft parallel/experimentell bis alle 6 Views +
Parity-Gate durch sind; erst dann `web_ui/` + `sha`-Provisionierung
löschen. Node wird nur zur Build-/CI-Zeit gebraucht (dist ins
Binary bzw. Crate — Packaging-Entscheid im Bau).

**Fallback-Klausel:** Will der Owner keine eigene UI als
strategisches Ziel, ist „Streamlit behalten" gleichwertig — dann
geschlossen nachbessern: (1) Streamlit-Version pinnen statt
`>=1.33`, (2) Selektor-Regressionstest für `ui.py`-CSS bei jedem
Bump, (3) Light-Entscheid fällen (`LIGHT_COLORS` emittieren oder
streichen), (4) Lexicon-Merge-Regel nicht ohne Tests weiter ausbauen.

### Nicht geprüft

Per Task-Verbot nichts ausgeführt: keine Builds, kein
Streamlit-/Vite-Start, keine API-Calls, besonders kein `sha web`
(Echtheit der Provisionierung nur aus `sha` gelesen). `@subf/ui`:
nur README + `package.json`-Exporte gelesen, nicht alle `.d.mts`-Typen.
Referenz-Interna `runner/`/ACP-Discovery und `apps/api/test/` nicht
gelesen. Keine Web-Recherche (Axum-/Embed-Versionen, Streamlit-/
Solid-Roadmaps offen). Keine web_ui-Testinventur. Alle PT-Werte
sind Schätzungen aus Codeumfang, keine Messung.
