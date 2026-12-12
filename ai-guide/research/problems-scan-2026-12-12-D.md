# Problems-Scan D — TUI/Streamlit-Parität, Live-Tab, TUI-Layout, Screenshots, Research-Ordner (2026-12-12)

Read-only Scan (Worker D). Keine Source-Änderungen; einzige Schreiboperation ist diese Datei.
Scan C (Provider/Settings-Tiefe) wird nicht wiederholt — hier nur Paritäts-Differenzen mit Datei:Zeile.

- **Basis:** lokales `main` @ `32a764f` („merge: M3 TUI Breakpoint::Narrow wiring + glyph routing + doctor metrics").
  Der Worktree `Malte-Dzierzon/backlog-scan-d` stand initial auf dem Ancestor `83b6209` (keine eigenen
  Commits, sauberer Baum) und wurde daher auf `main` zurückgesetzt — gleiches Vorgehen wie Scan B
  (`problems-scan-2026-12-11-B.md:7-9`). Alle Zeilenanker = Stand `32a764f`.
- **Methode:** Streamlit (`web_ui/`) gegen TUI (`src/app/`, `src/ui/`, `src/model/`) je Feature-Kategorie
  gelesen; Live-Tab gegen die Event-Engine (`src/model/events.rs`, `src/app/screens/translate.rs`,
  `src/workspace/io/session.rs`, `src/lockfile.rs`) geprüft; Layout-Code (Breakpoint-Verdrahtung je Screen);
  `git ls-files`/`check-ignore` für Bilder; Research-Dateien per Basis-SHA + `git log c7b3b82..main` bewertet.
  Keine Tests gelaufen (reiner Lese-Scan, keine Codeänderung).

## Zählung und Top-5

| Bereich | Befunde |
|---|---|
| Parität TUI ↔ Streamlit | 9 Lücken (P1–P9), davon 2× „nur Streamlit", 5× „nur TUI", 2× Divergenz |
| Live-Translate-Tab (Monitor) | 9 Befunde (L1–L9), davon 1 harter Key-Bug, Rest „Dateisystem-Inferenz statt Events" |
| TUI-Layout (Owner-Feedback) | 4 Problemstellen (M1–M4); (3) nur als Referenz, nicht angefasst |
| Screenshots | 3 Befunde (S1–S3), Ordner existiert nicht |
| Research-Ordner | 11 Dateien bewertet; 9 Archiv-/Stale-Kandidaten, 2 als historisch behalten |

**Top-5 (Priorität für den Koordinator):**

1. **L1 — Falscher Checkpoint-Key im Live-Tab:** Streamlit liest `volume`, Rust schreibt `vol` — die
   Volumen-Warnung und die Overview-Live-Zeile sind immer falsch/leer (`web_ui/views/monitor.py:297`
   vs. `src/workspace/io/session.rs:50`). Kleiner Fix, sofortiger Live-Wert.
2. **P1 — Export-Parität:** TUI exportiert Markdown · EPUB · DOCX mit Fortschritt
   (`src/export/mod.rs:33-36`, `src/app/overlay/render.rs:1658`), Streamlit nur EPUB ohne
   Volumenwahl/Fortschritt (`web_ui/components/actions.py:146-169`, `web_ui/views/overview.py:237-254`).
3. **L2/L3 — Live-Werte nur inferiert:** Monitor zeigt Chunk- und Kapitelstand aus Datei-Markern/mtime
   (`web_ui/views/monitor.py:114-139`), nicht aus den Pool-/Usage-Events, die die TUI live fährt
   (`src/app/screens/translate.rs:287-368,411-414`). Unter dem parallelen Pool systematisch hinterher
   und ohne Token-/Kosten-/Retry-Werte.
4. **P2/P3 — Rotation/System-One je nur in einer UI:** Freie-Modell-Rotation (`free_models.json` + Rotator)
   existiert nur in Streamlit (`web_ui/views/settings.py:341-426`), System-One-Transport,
   `fallback_models` und `extra_lanes` nur in der TUI (`src/app/flows/settings_defs.rs:336-348,497-559`).
   Der TypeSafe-Key ist in Streamlit speicherbar, aber ohne Provider-/Modell-Auswahl wirkungslos
   (`web_ui/components/config_store.py:41-42` ohne Gegenstück in `web_ui/views/settings.py`).
5. **M1/M2 — Layout auf kleinem Raum:** Header-Rechts-Cluster ohne Breakpoint
   (`src/ui/chrome.rs:242-332`) und fixe 9-Zeilen-Kopfzone im Translate-Screen
   (`src/app/screens/translate.rs:769-776`) fressen auf Narrow-Terminals genau den Platz, den
   `Breakpoint::Narrow` (nur Project/Reader verdrahtet) freigeben sollte.

---
## 1. TUI ↔ Streamlit Feature-Parität

Maßstab: Backend/`config.json`-Feld existiert, eine UI kann es bedienen, die andere nicht.
„Vorhanden" heißt: Feld wird in der jeweiligen UI gelesen **und** geschrieben.

### 1.1 Nur Streamlit (TUI-Lücke)

| ID | Feature | Streamlit | TUI-Lücke (Datei:Zeile) |
|---|---|---|---|
| P2 | Free-Model-Rotation: Pool pflegen (Reihenfolge, Cooldown, Reset), Probe/Rotate-next über `ops/model_rotator.py` | `web_ui/views/settings.py:341-426` (Tab „Free-Model Rotation"), Rotator-Aufruf `:68-81`, Pool-Datei `web_ui/components/config_store.py:87-132` | Kein `free_models`-Leser in `src/` (grep: 0 Treffer); die TUI kennt nur das CSV-Feld `Fallback models` (`src/app/flows/settings_defs.rs:336-341`). Ein in Streamlit rotierter Modellwechsel wäre in der TUI nicht sichtbar (die liest `config.json` beim Start; [INFERENCE] laufende TUI sieht ihn gar nicht). |
| P5 | `request_timeout_secs` / `first_token_timeout_secs` einstellen | `web_ui/views/settings.py:305-309,323-324` | Felder existieren im Modell (`src/model/config.rs:87-96`), haben aber **kein** `SField` in `src/app/flows/settings_defs.rs:18-74` und keine Row in `ORDER` (`:185-582`) — in der TUI nur per Hand-Editing der `config.json` änderbar. |
| P8 | In-App-Diagnose (`honya doctor`) per Knopfdruck | `web_ui/views/settings.py:441-486` | Kein Doctor-Einstieg in `src/app/` (grep: 0 Treffer); nur CLI-Subcommand (`src/main.rs:46-48`). |

### 1.2 Nur TUI (Streamlit-Lücke)

| ID | Feature | TUI | Streamlit-Lücke (Datei:Zeile) |
|---|---|---|---|
| P1 | Export: Format-Checkliste Markdown · EPUB · DOCX, Volumenwahl, Live-Fortschritt, Ergebnis-/Warnliste | Formate `src/export/mod.rs:25-36,157-159`; Picker `src/app/overlay/render.rs:1579-1686`; Fortschritts-Events `src/model/events.rs:248-261` | Nur EPUB: `export_epub()` mit blockierendem 600-s-Subprocess (`web_ui/components/actions.py:146-160`), Aufruf fest ohne Volumen (`web_ui/views/overview.py:243`, `volume=None` trotz vorhandenem Parameter `actions.py:146,163-169`), kein Fortschritt, Download nur der neuesten `.epub` (`overview.py:245-254`). Die CLI spiegelt das: `src/main.rs:91-102` kennt nur `--volume/--bilingual`, kein Format-Flag — MD/DOCX gibt es nur über die TUI-interne Engine. |
| P3 | System-One-Transport + Per-Feature-Toggle: Provider (OpenRouter/TypeSafe), Modell, `min_confidence`, fünf Judgement-Toggle (Audit, Continuity, Entity-Alignment, Spine, Reference-Scope) | `src/app/flows/settings_defs.rs:483-559` | Streamlit-Pipeline-Tab kann nur Master-Schalter + Gate-Modus (`web_ui/views/settings.py:287-328`); Provider/Modell/Confidence/Fein-Toggle fehlen (grep `min_confidence\|jev\|typesafe` in `web_ui/views/settings.py`: nur der Key in `config_store.py:41`). Der dort speicherbare TypeSafe-Key ist ohne Transport-Auswahl wirkungslos. Tiefe: Scan C. |
| P4 | `fallback_models` (Failover-Reihenfolge), `extra_lanes` (Egress-Bas-URLs), `worker_stagger_ms`, `parallel_lookahead` | `settings_defs.rs:336-348` (Fallbacks/Lanes), `:407-426` (Lookahead/Stagger); Backend `src/model/config.rs:45-56,162` | In `web_ui/` nicht vorhanden (grep `fallback\|extra_lanes\|stagger\|lookahead` ohne Settings-Treffer). Streamlit kann weder die Rust-native Failover-Liste sehen noch die Pool-Staffelung stellen, die es im Monitor sogar anzeigt (`monitor.py:71` liest nur `parallel_workers`). |
| P7 | Pause/Resume eines Laufs (RunControl zwischen Chunks), Queue editieren (move up/down, sort, remove) | Pause/Stop Aktionen `src/app/screens/translate.rs:107-115` + `PipelinePaused/Resumed` `src/model/events.rs:193-194` | Streamlit kennt nur Start + SIGTERM-Stop (`web_ui/components/widgets.py:85-129`, `web_ui/components/actions.py:124-143`; grep `pause` in `web_ui/`: 0 Treffer). Die Queue-Helfer `enqueue_run/pop_next_run` (`web_ui/components/runner.py:139-164`) haben **keinen Aufrufer** in den Views — tote Session-Warteschlange statt der persistierten TUI-Queue. |

### 1.3 Divergenzen (beide vorhanden, aber verschieden)

| ID | Punkt | Befund |
|---|---|---|
| P6 | Zahlenbereiche der Pipeline-Felder weichen ab | TUI deklariert enge Bereiche (`settings_defs.rs:358-426`: MaxAttempts 1–9, Continuity 0–12, LoopStall 0–3600, RetryAttempts 1–10, RetryCooldown 1–120, ChunkTarget 200–8000, ParallelWorkers 1–8). Streamlit schreibt weitere/ungültige Werte: RetryAttempts 0–50, Cooldown 0–3600, MaxAttempts 1–20, Continuity 0–20, ChunkTarget 100–20000, Workers 1–16 (`web_ui/views/settings.py:260-315`). Ein in Streamlit gespeicherter Wert kann in der TUI nicht darstellbar sein; welcher Bereich „wahr" ist, entscheidet allein das Rust-Modell (`src/model/config.rs:33-96` ohne Range-Validierung beim Laden — die UI-Ranges sind die einzige Bremse). |
| P9 | Cloudflare-Felder: Parität vorhanden, Feldtyp-Drift | Provider + Credentials in beiden UIs: TUI Account als Text + Token als Secret (`settings_defs.rs:321-334`), Streamlit Account als Text-Feld (`web_ui/components/config_store.py:46-49`) und Token als Key (`:38-40`), Provider-Listen identisch (`src/model/models.rs:38-44` vs. `web_ui/views/settings.py:35`). Aber: Die Streamlit-Providers-Ansicht rendert `TEXT_FIELDS` im selben `type="password"`-Widget wie Secrets (`web_ui/views/settings.py:199-214`) — die Account-ID wird unnötig maskiert und ist nicht prüfbar/vergleichbar. Kein Funktionsverlust, nur Sichtbarkeit (Details: Scan C). |

**Kein Paritätsproblem (explizit geprüft):** Agenten-Rollen/Provider/Effort sind in beiden UIs
gleich aufgebaut (5 Rollen inkl. Repair: TUI `settings_defs.rs:187-291`, Streamlit
`web_ui/views/settings.py:45,157-189`). Appearance (Theme/Glyphs/Update) ist TUI-only
(`settings_defs.rs:561-581`) — im Web-Kontext vertretbar, nicht als Lücke gezählt.

---
## 2. Live-Translate-Progress-Tab (Streamlit-Monitor)

Der Monitor (`web_ui/views/monitor.py`, Fragment-Refresh 2 s, `:192`) hängt an der **alten Engine**:
Er liest keine `AppEvent`s (die gibt es für Headless-Läufe nur prozessintern,
`src/model/events.rs:22-382`), sondern inferiert den Fortschritt aus Dateien — Lock-mtime,
Checkpoint-JSON, `honya:chunk`-Markern in `translated/ch_*.md`, globalem `debug.log` und dem
Runner-Log des Headless-Kindprozesses (`web_ui/components/runner.py:71-118`, startet
`honya --headless` losgelöst). Die TUI dagegen fährt live aus Events: Pool-Zähler aus
`ChunkStarted/ChunkCommitted` (`src/app/screens/translate.rs:287-368`), Token-Meter aus
`UsageUpdate` (`:411-414`), Agenten-Zeilen aus `Translator/Reviewer*` (`:298-359`).
Jeder Befund unten ist eine Stelle, an der diese Inferenz falsche oder fehlende Werte liefert.

| ID | Befund | Fundstelle Streamlit | Was die neue Engine stattdessen weiß |
|---|---|---|---|
| L1 | **Falscher Key `volume` statt `vol`** — die „Worker ist auf Vol X"-Caption erscheint nie, die Overview-Live-Zeile zeigt immer `vol ?` und die volle Queue-Länge statt des Rests | `web_ui/views/monitor.py:296-299`; `web_ui/components/widgets.py:67-71` | Checkpoint-Feld heißt `vol` (`src/workspace/io/session.rs:49-52`); `chapters` ist die Queue zum Start, nicht der Rest |
| L2 | „Aktives Kapitel" = neueste mtime aller `translated/ch_*.md`; Chunk-Fortschritt = nur committete Marker. In der Prepass-/Startphase und bei gepufferten Pool-Chunks (geordneter Commit) zeigt der Tab ein altes Kapitel als „Translating" oder einen Rückstand, der nicht stimmt | `web_ui/views/monitor.py:114-139,199-213` | `pool_active/pool_max/pool_done` aus `ChunkStarted/Committed` in-flight (`src/app/screens/translate.rs:82-87,287-368`); Pool-Commit-Reihenfolge `src/agents/pipeline/commit.rs:31` ff. |
| L3 | **Keine Usage-/Kosten-/Retry-Anzeige:** weder Token (Run/Kapitel), Kosten, `cached_tokens`, noch Retry-Zähler oder welcher Agent gerade läuft | Monitor komplett (Statuskarte `web_ui/views/monitor.py:85-111` zeigt nur pid/Runtime/Kapitelzähler) | `UsageUpdate{run,chapter}` (`src/model/events.rs:176-181`), `ChunkRetry` (`:114-120`), Agenten-Aktivität (TUI `translate.rs:298-359`) |
| L4 | Pipeline-Leiste ist **statische Config**, nicht der Live-Lauf: nur `translator/orchestrator/repair`-Modellname aus `config.json`, kein Reviewer/Refine, kein Provider/Effort, keine Failover-Lane nach 429, Workerzahl aus Config statt Ist | `web_ui/views/monitor.py:56-73` | Failover-Lane erst zur Laufzeit (`src/llm/client/client_set.rs:45-63,206-215`); TUI zeigt alle drei Agenten-Zeilen mit Modell (`translate.rs:1187-1190`) |
| L5 | Log ist **gemischt und keyword-gefiltert**: globale `debug.log` (alle Projekte, kein Projekt-Filter) + Runner-Log, dann Wortlisten-Filter (`chunk/pipeline/worker/...` bzw. `warn/error/retry/cooldown/...`). Neue Pool-/Failover-Zeilen ohne diese Wörter fallen aus der Pipeline-Ansicht; fremde Projektzeilen können auftauchen | `web_ui/views/monitor.py:34-38,183-189,226-230`; `web_ui/components/fs.py:429-447` (globaler Pfad, kein Filter) | Strukturierte `AppEvent::Log{level,msg}` mit Ebene (`src/model/events.rs:189-192`) |
| L6 | Kapitel ohne `chunks-total`-Marker gelten als **Done mit 100 %**: `total = len(committed)` | `web_ui/components/fs.py:188-200` | TUI zählt `total_chunks` aus `ChapterChunked` (`src/model/events.rs:61-65`) |
| L7 | Live-Vorschau **blendet `[REVIEW NEEDED]`-Absätze aus** — genau die Chunks, die Aufmerksamkeit brauchen, fehlen in der Vorschau | `web_ui/views/monitor.py:142-156` (Filter `:155`) | TUI markiert `ChunkNeedsReview` sichtbar (`translate.rs:369-383`) |
| L8 | Fortschrittszähler kommen aus dem gecachten Shelf-Scan; die Signatur ist auf 4000 Pfade gedeckelt und nur sekunden-genau — große Shelves oder schnelle Chunk-Fortschritte können stale Zähler zeigen | `web_ui/components/fs.py:84-122,145-147,316-319` | In-Memory-Queue der TUI (`ChapterQueue`, `translate.rs:94`) |
| L9 | Laufzeit aus Lock-**mtime** statt aus `started_at` im Lock; UI ignoriert `mode` (`tui`/`headless`) des Lock-Inhabers | `web_ui/views/monitor.py:46-53,100-102` | `LockInfo{pid,mode,started_at}` (`src/lockfile.rs:18-25`), einmalig beim `acquire` geschrieben (`:63-78`) — mtime ≈ Start, solange die Datei nie angefasst wird; der eigentliche Startzeitpunkt liegt aber im JSON, nicht in der mtime |

**Klein, aber symptomatisch:** `run_state` fällt auf den Session-Checkpoint zurück, wenn kein
Lock lebt (`web_ui/components/fs.py:415-426`) — mit frischem Heartbeat (90 s, `fs.py:367-375`)
meldet der Monitor dann einen „laufenden" Worker, dessen Checkpoint zur letzten TUI-Session
gehören kann, während der eigentliche Headless-Lauf (nur Lock) längst fertig ist [INFERENCE aus
der Fallback-Reihenfolge; die Live-Erkennung selbst (Lock-PID) ist korrekt, `fs.py:417-419`].

---
## 3. TUI-Layout — Problemstellen zum Owner-Feedback (kein Redesign)

Auftrag war nur Lokalisierung. Die Nummerierung (1) rechts-oben zu dicht, (2) zu viel auf kleinem
Raum, (3) guter Bereich als Referenz, Platzverhältnis-Verbesserung, stammt aus Owner-Feedback
außerhalb des Repos — eine Screenshot-Zuordnung liegt im Baum nicht vor; die Zuordnung unten ist
daher an den Code-Ankern festgemacht und bei (3) als solche markiert.

| ID | Stelle | Code |
|---|---|---|
| M1 = (1) | **Header rechts oben zu dicht:** Remote-Chip + vier Tally-Slots (Done/Working/Pending/Failed) + Prozentwert stehen in **einer** Zeile mit festem Abstand 2. Es gibt keinen Breakpoint: Passt der Block nicht in die Breite, verschwindet er komplett (`total >= row.width → return 0`), sonst frisst er dem Breadcrumb links den Platz (Budget = Breite − Block − 1) und löscht Segmente von links. Null-Zähler werden bis auf Failed immer mitgezählt — der Block ist auch im Leerlauf breit. | `src/ui/chrome.rs:135-158` (Budget), `:241-333` (Block, Gap `:267`, Alles-oder-Nichts `:273-275`, Slots `:301-317`), Test-Hinweis „cramped header" `:559-564` |
| M2 = (2) | **Zu viel auf kleinem Raum, Höhe:** Das Skelett reserviert fix Header + Tabbar + Regelzeile (3 Zeilen), Footer bis 3 Zeilen. Darüber legt der Translate-Screen eine **fixe 9-Zeilen-Kopfzone** (Chunk-Header, Gauge, 3 Agentenzeilen, Usage-Zeile) — bei 24-Zeilen-Terminals bleibt für die eigentliche Vorschau gut die Hälfte. Die Queueblendung nutzt eine eigene 56-Spalten-Schwelle statt `Breakpoint` (Min 40 + fix 34 daneben): bei 56–79 Spalten stehen nur ~40 für die Vorschau bereit. | `src/ui/layout.rs:25-36`; `src/app/screens/translate.rs:769-800` (9 Zeilen `:772`, Queue-Schwelle/Min(40)+34 `:791-795`), Kopfzeilen `:1184-1193` |
| M2b = (2) | **Breakpoint nur in zwei Screens verdrahtet:** `Breakpoint::Narrow` (<80) kollabiert nur Project (Side-Panel weg, Baum volle Breite) und Reader (Split → nur Translation). Shelf, Lexicon, Refine und Translate prüfen `is_narrow()` nie — sie bekommen auf schmalen Terminals unverändert ihre Mehrpane-Layouts (Translate s. o., Refine stapelt Plan/Subagenten/Input fix `src/app/refine/chrome.rs:147-164`). Auch im Medium-Band (80–119) bleibt Project beim starren 70/30-Split: bei 80 Spalten sind das 24 Spalten Side-Panel. | Definition `src/ui/kit/tokens.rs:18-42`; verdrahtet `src/app/screens/project.rs:596-641`, `src/app/screens/reader.rs:480-484`; Split-Verhältnisse `project.rs:599`, `reader.rs:508,555`; grep `is_narrow` in `src/app/screens/` ohne Treffer für shelf/lexicon/translate/refine |
| M3 = (3) | **Guter Bereich / Referenzmuster (nicht anfassen):** [INFERENCE — Zuordnung ohne Screenshot im Repo nicht verifizierbar] Die beiden Narrow-verdrahteten Flächen sind das vorhandene gute Muster: Project ersetzt das 70/30-Split unter 80 Spalten durch volle Breite und stellt bei Resize exakt wieder her (`project.rs:601-609`); Reader degradiert den Split zu einem Pane (`reader.rs:480-484`). Als Referenz für künftige Verdrahtung geeignet, selbst nicht Teil der Problemliste. | `src/app/screens/project.rs:596-641`; `src/app/screens/reader.rs:480-484`; Tests `src/app/tests/project_width_tests.rs:137`, `reader.rs:2178` |
| M4 | **Platzverhältnis:** Die festen Höhen (Skelett 3 + Footer bis 3, Translate-Kopf 9) sind `Length`, nie `Min/Percentage` — auf kurzen Terminals schrumpft ausschließlich der Body (`Min(0)`, `layout.rs:32`). Wer das Verhältnis verbessert, muss an `skeleton()` (`src/ui/layout.rs:25-36`) und der 9-Zeilen-Vorgabe (`translate.rs:772`) ansetzen, nicht an den Screens einzeln. Density-Automatik (`Compact` unter 28 Zeilen, `tokens.rs:52-63`) greift nur auf optionale Leerzeilen, nicht auf diese Fixhöhen. | `src/ui/layout.rs:28-35`; `src/ui/kit/tokens.rs:44-68`; `src/app/screens/translate.rs:769-776` |

---

## 4. Screenshots — Ordner, Versionierung, Guideline-Vorschlag

| ID | Befund |
|---|---|
| S1 | **Ordner existiert nicht:** `ai-guide/assets/` fehlt (nur `research/`, `skills/`, `styleguide/` unter `ai-guide/`); auch `assets/` und `screenshots/` im Repo-Root fehlen. Es ist **kein einziges Bild versioniert** (`git ls-files` mit `*.png/jpg/gif/webp`: 0 Treffer), die README referenziert keine Screenshots (grep ohne Treffer). |
| S2 | **Weder `.gitignore` noch ignores Bilder:** `.gitignore:1-30` deckt `*.epub`, `shelf/`, `fixtures/`, `bookshelf/` etc. ab, aber kein `*.png`. `git check-ignore ai-guide/assets/screens/x.png` → nicht ignoriert (Exit 1): Ein neuer Screenshot-Ordner würde versioniert, sobald er committet wird. Achtung Crate-Paket: `Cargo.toml:13` schließt nur `web/`, `CLAUDE.md`, `AGENTS.md`, `.github/`, `.remember/` aus — Bilder unter `ai-guide/assets/` würden ins crates.io-Paket wandern. |
| S3 | **Risiko:** Settings-Screens zeigen Key-/Provider-Zustände; ungeprüfte Captures können Token-Titel, Pfade oder Nutzerinhalte (Buchtitel aus dem eigenen Shelf) leaken. Roh-Captures gehören daher nie direkt ins Repo. |

**Guideline-Vorschlag (nicht umgesetzt, nur Vorschlag):**

1. Ordner `ai-guide/assets/screens/` für kuratierte, bereinigte PNGs; Rohfänge nach
   `ai-guide/assets/screens/raw/` und diese in `.gitignore` aufnehmen.
2. Pro Screen ein Bild, Name `<screen>-<breite>x<hoehe>-<sha-kurz>.png`
   (z. B. `translate-120x40-32a764f.png`), nur aus dem Sample-/Testprojekt, keine echten Keys,
   keine privaten Buchtitel; vor dem Commit Sichtprüfung auf Secrets/Pfade.
3. `Cargo.toml`-Exclude um `"ai-guide/assets/"` ergänzen, damit Bilder nicht ins Crate-Paket
   gelangen (analog `web/`); alternativ Bilder außerhalb des Workspace-Verzeichnisses halten
   und nur verlinken. Beides ist eine Entscheidung des Maintainers, kein Scan-Befund.
4. Obergrenze ~200 KB/Bild (PNG komprimieren), sonst LFS/Web-Hosting statt Git — das Repo hat
   bisher 0 Binärdateien, ein stilles Anwachsen ist die eigentliche Gefahr.

---
## 5. Research-Ordner `ai-guide/research/` — Stale-/Archiv-Kandidaten (nichts gelöscht)

Alle elf Dateien stammen vom 2026-12-11 und nennen als Basis `c7b3b82`, `f243a01` oder `83b6209` —
alle **vor** den Impl-Merges (`36564f0` „4 impl-zonen integriert", S1–S3, M1–M3 bis `32a764f`).
Seitdem sind u. a. umgesetzt: positions-ordered commit (S1/P1), `cached_tokens` + Prefix-Hash-Metering
(S2/L1), Chunking-Hard-Cap (S3/C1), Settings-Suche, Predecessor-Continuity (M1/P2), EPUB-Fallbacks
(M2), `Breakpoint::Narrow`-Verdrahtung + Glyphen-Routing (M3) — `git log --oneline c7b3b82..main`.
Zeilenanker in den Research-Dateien zeigen daher routinemäßig auf tote Stellen. Scan B (§2, D1–D14)
hat die Duplikate unter den vier Zonen-Dateien bereits katalogisiert; er wird hier nicht wiederholt,
nur um die Stale-Einstufung je Datei ergänzt.

| Datei | Basis (laut Datei) | Einstufung |
|---|---|---|
| `app.md` (125 Z.) | `main` @ `c7b3b82` (`app.md:4`) | **Archiv-Kandidat.** Section-2.3-Inventar wird von Scan B D1 als Duplikat geführt, Findings teils per Impl-1/2 erledigt (z. B. tote `error.rs` entfernt, `app.md:99` selbst vermerkt). Als historischer Zonen-Scan behalten oder unter `research/archive/pre-impl-2026-12-11/` verschieben — nicht als offene Backlog-Quelle weiterverwenden. |
| `llm.md` (251 Z.) | `c7b3b82` (`llm.md:4`) | **Archiv-Kandidat.** Finding zu `drive_bounded` war real, ist seit Impl-2 gelandet (Scan B §1, `:43-44`); `cached_tokens` (S2) ist umgesetzt. Zeilenanker tot. |
| `pipeline.md` (482 Z.) | `c7b3b82` (`pipeline.md:8`) | **Archiv-Kandidat.** Größte Datei; Kernbefunde (Pool/Commit) durch S1 + Impl-Pipeline-Zone überholt. Globales Inventar laut Scan B D1 dort kanonisch — wer konsolidiert, behält diese Fassung als Anhang, nicht als lebendes Backlog. |
| `data.md` (336 Z.) | `c7b3b82` (`data.md:7`) | **Archiv-Kandidat.** Wie `app.md`/`llm.md`: pre-impl, Anker veraltet; die intra-Datei-Überschneidungen D12/D13 (Scan B) machen sie ohne Re-Verifikation zur Phantom-Ticket-Quelle. |
| `ideas-pipeline-2026-12-11.md` | `f243a01` / Code `c7b3b82` (`:9`) | **Teilweise umgesetzt → Stale-Banner nötig.** P1 (positions-ordered commit) und P2 (Predecessor-Continuity) sind gelandet (S1/M1); übrige Ideen nicht re-verifiziert. Nicht löschen (Entscheidungs-Historie), aber umgesetzte Items als erledigt markieren, bevor jemand sie erneut implementiert. |
| `ideas-llm-2026-12-11.md` | `f243a01` / `c7b3b82` (`:10`) | **Teilweise umgesetzt.** L1 `cached_tokens` gelandet (S2); Rest stale. Gleiche Behandlung wie oben. |
| `ideas-chunking-2026-12-11.md` | `f243a01` (`:8`) | **Teilweise umgesetzt.** C1 Hard-Cap gelandet (S3, `5e57af8`); Rest stale. |
| `ideas-epub-2026-12-11.md` | `f243a01` (`:7`) | **Teilweise umgesetzt.** E1 sichtbare EPUB-Fallbacks gelandet (M2, `3834460`); Rest stale. |
| `ideas-tui-2026-12-11.md` | lokaler HEAD `83b6209` (`:4`) | **Archiv-Kandidat (älteste Basis).** Die Datei sagt selbst, dass Befunde aus `app.md` nur Querverweis sind (`:51,75`) und ihre Anker an einem Baum hängen, dessen Pfade es auf `main` so nicht gibt (`:5`). M3 hat die Narrow-Verdrahtung inzwischen gelandet. Als Ideen-Historie archivieren. |
| `problems-scan-2026-12-11-A.md` | `83b6209` (`:4-6`) | **Behalten (historisch).** Selbstdeklarierter Momentaufnahme-Scan; seine Zählungen sind durch Impl-1/2 teils überholt, als Audit-Trail aber wertvoll. Kein Löschkandidat. |
| `problems-scan-2026-12-11-B.md` | `f243a01` (`:7-17`) | **Behalten (historisch).** Momentaufnahme mit ausdrücklicher Zeitwarnung (`:15-17`); §2-Dedup (D1–D14) ist für §5 dieses Reports die Bezugsquelle. Kein Löschkandidat. |

**Empfehlung an den Koordinator (keine Ausführung in diesem Scan):**

1. Die vier Zonen-Dateien (`app/llm/pipeline/data.md`) und `ideas-tui-2026-12-11.md` nach
   `ai-guide/research/archive/pre-impl-2026-12-11/` verschieben oder mit einem STALE-Banner
   („Basis `<sha>`, durch Impl-Merges bis `32a764f` überholt; Zeilenanker ungültig") versehen.
   Löschen wird nicht empfohlen — die Begründungen der verworfenen Optionen gehen verloren.
2. In den übrigen `ideas-*` die bereits gelandeten Items (P1/P2, L1, C1, E1) als erledigt
   markieren; alles andere vor Wiederaufnahme gegen `main` re-verifizieren.
3. `problems-scan-2026-12-11-A/B.md` unverändert behalten; dieser Scan D reiht sich daneben ein.
4. Duplikate: Keine neue Dublette gefunden, die Scan B nicht schon führt (D1 §2.3-Vierfachinventar,
   D2 Fehlermodell ×3, D7 LOC-Zählkonflikt). Neu ist nur die Stale-Einstufung durch die
   seither gelandeten Impl-Merges.

---

## 6. Was dieser Scan nicht getan hat

- Keine Edits an Code, `.gitignore` oder `Cargo.toml`; keine Commits außer diesem Report.
- Kein Redesign-Vorschlag zum Layout — nur Fundstellen (M1–M4).
- Keine Löschung/Archivierung im Research-Ordner — nur Kandidatenliste (§5).
- Provider-/Settings-Tiefe (Key-Felder, Range-Semantik) bleibt Scan C; hier nur die
  UI-gegen-UI-Differenzen (P3/P6/P9) als Fundstellen.
- Keine Screenshots erzeugt; die Guideline (§4) ist ein Vorschlag, Ordner wurde nicht angelegt.

*Ende Report D. Basis `main` @ `32a764f`, Branch `Malte-Dzierzon/backlog-scan-d`.*
