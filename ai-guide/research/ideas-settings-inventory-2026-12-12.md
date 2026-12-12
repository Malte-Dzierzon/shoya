# Ideen: Settings-Reset nach Neustart (Hypothesen) · ai-guide-Inventur · Screenshot-Feedback-Konvention

- **Basis:** `main` @ `32a764f` (2026-12-12, „merge: M3 TUI Breakpoint::Narrow wiring + glyph routing + doctor metrics"). Alle `pfad:zeile` gegen diesen Baum gelesen. Reine Recherche — **kein Code geändert, kein Push**.
- **Gelesen zuerst:** alle 11 Dateien in `ai-guide/research/` (Stand `main`): `app.md`, `data.md`, `llm.md`, `pipeline.md`, `ideas-pipeline/llm/chunking/epub/tui-2026-12-11.md`, `problems-scan-2026-12-11-A/B.md`. Was diese Arbeit **nicht** doppelt: `app.md` #7 (nur `resolve_*_key`-Duplikate in `src/config.rs`), `llm.md` #15 (nur Default-Literale in `src/model/config.rs`) und `pipeline.md` §2.3 (Crash-Safety-Inventar der Pipeline-Zone) streifen Persistenz nur; Save/Load/Migration der `config.json` selbst war bisher kein Report-Gegenstand.
- **Scope dieses Reports:** (1) Hypothesen zur Settings-Reset-Ursache nach Neustart — Persistenzpfad, Cloudflare-Bezug, Migration/Defaults — plus Persistenz-Pattern-Vorschlag, **kein Fix**. (2) Inventur `ai-guide/research/*`: stale/superseded nur auflisten, **nichts löschen**. (3) Konvention für einen Screenshot-Feedback-Ordner (z. B. `ai-guide/feedback/`), Bilder **nicht ausliefern**.
- **HEAD-Verifikation der Alt-Reports:** §4 (Kurzfassung in der Kopfzeile unten).

> **Top-3 für den Koordinator:**
> 1. **Zementierungs-Kette (H1+H2):** Load-Fehler → `AppConfig::default()` im Speicher → der erste Save (u. a. automatisiert beim Start über `init_onboarding`/`mark_onboarded`) schreibt die Defaults über die Datei. Konkreter Auslöser auf aktuellem `main`: eine vor `de61d23` geschriebene Config mit Provider `"codex"` parst nicht mehr (Variante ersatzlos entfernt) und fällt komplett auf Defaults zurück.
> 2. **Stille Zahlen-Resets bei jedem Settings-Save (H3):** `save_action()` parst **alle** Textfelder neu — mit Clamps und Fallback-Literalen, die von den `AppConfig`-Defaults abweichen (Retry-Cooldown leer → 20 statt 5, Chunk-Target leer → 1000 statt 2500). Ein Theme-Wechsel kann so fremde Felder umschreiben.
> 3. **Inventur:** `problems-scan-A/B` sind als Ist-Listen superseded (Build ist wieder grün, Branch-Snapshot veraltet); die vier Basis-Reports (`app/data/llm/pipeline`) sind durch `36564f0` + Impl-1/2 + S1–S3 + M1–M3 teilweise erledigt — die fünf `ideas-*`-Reports bleiben dagegen aktive Backlogs minus der erledigten Punkte.

---

## 1. Settings-Reset nach Neustart — Mechanismus-Ist (belegt, bevor Hypothesen)

Der komplette Persistenzpfad auf `main`:

- **Ort:** `config_dir()` (`src/config.rs:16-49`) → absolutes `XDG_CONFIG_HOME/honya`, sonst `$HOME/.config/honya`, sonst `./.config/honya` (CWD-abhängig); Windows: `APPDATA` → `USERPROFILE/.config` → `LOCALAPPDATA`. Datei: `<config_dir>/config.json` (`config.rs:52-54`). Daneben liegen `keybindings.json` (`src/app/input/keys.rs:48-50`), `opencode.key` (Fallback-Datei, `config.rs:190-192`), `debug.log`, Sessions — alles am selben Dir.
- **Load:** `config::load()` (`config.rs:60-78`), aufgerufen in `src/main.rs:123`, `src/headless.rs:341,559`, Self-Update-Pfad `main.rs:36`. Semantik: `read` → `serde_json::from_slice::<AppConfig>`; **jeder** Fehler (fehlende Datei, Syntaxfehler, unbekannte Enum-Variante, Typfehler in einem Feld) → `AppConfig::default()` für die **ganze** Config. Nur bei Parse-Fehler einer existierenden Datei werden die Bytes nach `config.json.bak` geschrieben (`config.rs:72`, überschreibt eine ältere `.bak` ersatzlos). Kein Log, kein Toast, kein Pfad-Hinweis — `load()` läuft vor der Terminal-Init und schreibt nirgends hin.
- **Save:** `config::save` → `save_to` (`config.rs:86-97`): `ensure_parent_dir`, `serde_json::to_string_pretty`, **`std::fs::write` direkt auf das Ziel** (kein Temp+Rename, kein `sync_all`), danach best-effort `0600`. Die atomare Schreibmaschinerie existiert im Repo (`atomic_write` mit Temp-Sibling, `sync_all`, Dir-Sync, Crash-Test in `src/workspace/domain/data_block.rs:125-182,309-325`) — `config.rs` nutzt sie nicht.
- **Save-Aufrufer (vollständige Liste):** Settings-Save `App::save_settings` (`src/app/mod.rs:3409-3412`, Fehler → Toast), Theme-Picker (`src/app/input/actions.rs:542-548`, Toast), Glyph-Cycle (`actions.rs:527-540`, Toast), Refine-Modell (`mod.rs:1699-1704`, Log-Warnung), und **drei stille** `let _ = save(...)`: Remote-Sign-in (`mod.rs:1327`), Remote-Logout (`mod.rs:3004`), `mark_onboarded` (`mod.rs:3481`). Jeder Save schreibt die **komplette** `AppConfig` aus dem In-Memory-`self.cfg` — es gibt kein Feld-Patchen, keinen Reload-vor-Save, kein Mtime-Vergleich.
- **Startup-Zement:** `main.rs:134` ruft direkt nach dem Load `app.init_onboarding()`; dessen Pfade rufen `mark_onboarded()` (`mod.rs:3489-3508`) — und `mark_onboarded` speichert sofort (`mod.rs:3478-3483`), wenn `onboarded` im geladenen Stand `false` ist. Ein per Load-Fehler auf Default gefallener Stand hat `onboarded: false` (`src/model/config.rs:304`) ⇒ **der erste Start nach einem Load-Fehler schreibt die Defaults beim Hochfahren über die Datei**, bevor der Nutzer irgendetwas tut. Die `.bak`-Datei rettet dann nur noch die korrupte/unparsbare Originaldatei, nicht einen guten Stand.
- **Negativbefund (wichtig, schließt eine naheliegende Hypothese aus):** `SettingsState::from_cfg_focus` (`src/app/overlay/state.rs:943-1016`) lädt **jedes** UI-Feld aus `cfg` — inklusive Cloudflare-Account/Token (`state.rs:968-971`) — und `save_action()` (`state.rs:1629-1684`) schreibt dieselbe Menge zurück. Es gibt auf `main` **kein** vergessenes UI-Feld, das ein Öffnen-und-Speichern zurücksetzt. Felder ohne Settings-Zeile (`referer`, `title`, `request_timeout_secs`, `first_token_timeout_secs`, `egress`, `models.curator`, `account`, `onboarded` — vgl. `SField` in `src/app/flows/settings_defs.rs:18-74` vs. `AppConfig` in `src/model/config.rs:29-190`) überleben einen Save, solange der Load gelang, weil `save_settings` `self.cfg` in-place mutiert (`mod.rs:3307-3387`) statt einen frischen Struct zu bauen.

---

## 2. Hypothesen (gerankt; Symptom-Profil + Falsifikation je Hypothese)

### H1 — Ganz-oder-gar-nicht-Load nach kaputtem Save (nicht-atomares Schreiben)  · Mechanismus belegt, Auslöser [INFERENCE]

- **Mechanismus:** `save_to` trunciert per `fs::write` auf dem Zielpfad (`config.rs:90`). Abbruch mitten im Write (Kill, Crash, Stromausfall, volle Platte, zweiter Prozess schreibt gleichzeitig) hinterlässt trunkiertes JSON. Nächster Start: Parse-Fehler ⇒ komplette Default-Config (`config.rs:71-74`) ⇒ `mark_onboarded`-Save zementiert sie beim Start (s. §1). Die `.bak` enthält dann die trunkierten Bytes — Wiederherstellung nur von Hand.
- **Symptom-Profil:** **Alle** Settings weg (Keys, Modelle, Theme, System One), `config.json.bak` existiert mit unvollständigem JSON, `config.json` danach wieder valide (Defaults).
- **Falsifikation:** `.bak` parsen: Syntaxfehler/abgeschnittenes letztes Feld ⇒ H1 statt H2. Ohne `.bak` und mit valide parsender `.bak` ist H1 unwahrscheinlich.
- **Wahrscheinlichkeit:** [INFERENCE] hoch als **Verstärker** jeder Reset-Ursache, mittel als alleiniger Auslöser — ein einzelner kleiner Write auf lokaler Platte bricht selten ab; plausibler sind Abbruch per `kill`/Crash während eines Saves oder gleichzeitige Schreiber (H6).

### H2 — Schema-Bruch: entfernte Enum-Variante killt die ganze Datei  · konkret belegt (Codex)

- **Mechanismus:** `AppConfig` ist ein einzelnes `#[derive(Deserialize)]` ohne Schema-Version (`src/model/config.rs:28-190`). Unbekannte **Felder** werden toleriert, unbekannte **Enum-Varianten** und Typfehler in bekannten Feldern nicht — ein einziger falscher Wert ⇒ Parse-Fehler der Gesamtdatei ⇒ Default wie H1. Konkret: Commit `de61d23` (2026-12-03, „drop Codex") entfernte `Provider::Codex` ersatzlos aus `src/model/models.rs` (heute 5 Varianten, `models.rs:25-35`), **ohne `#[serde(alias)]`**. Jede vor `de61d23` geschriebene `config.json`, in der irgendein Agent `"provider": "codex"` stehen hat, parst auf aktuellem `main` nicht mehr.
- **Symptom-Profil:** Wie H1 (Total-Reset), aber `.bak` ist syntaktisch valides JSON; der Fehler wäre „unknown variant `codex`". Betrifft nur Nutzer, die Codex je als Provider gewählt hatten; seit `de61d23` sind 61 Commits auf `main` vergangen.
- **Migrations-Stand heute (gemischt):** Gut migriert sind u. a. `SystemOne` (eigener `Deserialize` mit Legacy-`mode`/`review_gate`-Alias, `src/model/settings.rs:176-220`, Alias in `config.rs:134`), `AgentModel` als Bare-String (Legacy, `models.rs:210-248`), `preferred_language` als Alias von `target_language` (`config.rs:64`), serde-Defaults für fast alle Skalare (`config.rs:31-181`). **Nicht** migriert: entfernte Provider-Varianten (Codex) — und strukturell jede künftige Entfernung/Umbenennung in `Provider` (kebab-case, `models.rs:24`), `ThemeId`/`GlyphId` (kebab-case, `settings.rs:310-341`), `Effort` (lowercase, `models.rs:74`), `DecisionsProvider` (`models.rs:325-332`), `ReviewMode`/`OrchestratorMode`/`ReviewGateMode` (`settings.rs:8-80`).
- **Falsifikation:** `.bak`/`config.json` per `jq` nach `"codex"` (oder unerwarteten Varianten) durchsuchen; `python3 -c`/Serde-Fehlermeldung beim Probe-Parse zeigt die Variante.
- **Wahrscheinlichkeit:** [INFERENCE] **hoch für betroffene Nutzer** — deterministisch reproduzierbar, kein Zufall nötig. Falls der gemeldete Reset zeitlich zum Update über `de61d23` passt, ist dies die erste prüfbare Spur.

### H3 — Settings-Roundtrip überschreibt Zahlen-/Listenfelder bei jedem Save  · belegt

- **Mechanismus:** `save_action()` (`state.rs:1663-1682`) parst **sämtliche** numerischen Textfelder bei jedem Speichern neu — auch die, die der Nutzer nicht angefasst hat. Die `*_value()`-Helfer (`state.rs:1527-1624`) klemmen und fallen bei leer/nicht-numerisch auf **hartcodierte Literale** zurück, die teils **nicht** den `AppConfig`-Defaults entsprechen:

  | Feld | Leer-Fallback im Settings-Save | `AppConfig`-Default | Klammer |
  |---|---|---|---|
  | `retry_attempts` | 3 (`state.rs:1543`) | 2 (`config.rs:246-248`) | 1..=10 |
  | `retry_cooldown_secs` | 20 (`state.rs:1551`) | 5 (`config.rs:250-252`) | 1..=120 |
  | `chunk_target_tokens` | 1000 (`state.rs:1561`) | 2500 (`config.rs:223-225`) | 200..=8000 |
  | `chunk_hard_cap_tokens` | 1200 (`state.rs:1571`) | 3400 (`config.rs:227-229`) | 200..=16000, ≥ target |
  | `max_attempts` | 1 (0 geklemmt, `state.rs:1533-1534`) | 2 (`config.rs:219-221`) | 1..=20 |
  | `parallel_workers` | 3 | 3 | 1..=8 (auch beim Öffnen geklemmt, `state.rs:976`) |
  | `continuity_sentences`/`loop_stall`/`retranslates` | korrekt aus `AppConfig::default()` (`state.rs:1581-1609`) | — | — |

  Dazu: `system_one.confidence` fällt bei Nicht-Zahl auf 80 % (`state.rs:1689-1695`); `fallback_models`/`extra_lanes` round-trippen über CSV-Join/Parse (`config.rs:331-383`) — Werte mit `,`/`;`/`|` gehen verloren oder zerfallen; **leere Secret-Felder löschen den gespeicherten Key** (`save_settings` macht aus `Some("")` ein `None`, `mod.rs:3343-3384` — gilt auch für Cloudflare, s. H4).
- **Symptom-Profil:** **Teil-Reset**: einzelne Zahlen-/Listen-/Key-Felder stehen nach Neustart (oder schon nach dem Save) auf ungewohnten Werten, der Rest bleibt. Handeditierte oder aus älteren Versionen stammende Werte außerhalb der Klammern (z. B. `chunk_target_tokens: 10000`) werden beim nächsten beliebigen Settings-Save still auf 8000 normalisiert — selbst bei einem reinen Theme-Wechsel.
- **Falsifikation:** Feld für Feld `config.json` vor/nach einem Settings-Save diffen (nur ein Feld ändern): alle anderen Felder müssen bytegleich bleiben — auf aktuellem `main` ist das für die obigen Felder widerlegbar.
- **Wahrscheinlichkeit:** [INFERENCE] hoch, **sobald überhaupt ein Settings-Save im Spiel war** und ein Zahlenfeld leer/außerhalb der Klammer war. Das ist der einzige Mechanismus, der „einige Settings resettet, andere nicht" erklärt, ohne dass ein Load-Fehler nötig wäre.

### H4 — Cloudflare: Env-Shadowing, Paar-Zwang und Leer-Wert löscht  · belegt

- **Mechanismus (drei Teilstücke):**
  1. **Env gewinnt immer** (`resolve_key`, `config.rs:122-124`; Vars `config.rs:104-109`: `HONYA_CLOUDFLARE_ACCOUNT_ID`/`CLOUDFLARE_ACCOUNT_ID`/`CF_ACCOUNT_ID` bzw. `HONYA_CLOUDFLARE_API_TOKEN`/`CLOUDFLARE_API_TOKEN`/`CLOUDFLARE_API_KEY`/`CF_API_TOKEN`). Ist die Env in der Start-Shell gesetzt, zeigt die Settings-UI das Feld als read-only/env (`state.rs:968-971`, `settings_secret` `state.rs:875-878`) und `save_action` emittiert `None` (`state.rs:1653-1656`) — der gespeicherte Wert bleibt, ist aber unsichtbar und wirkungslos. **Env in der einen Shell gesetzt, in der nächsten nicht gestartet ⇒ scheinbarer Reset** auf den (alten/leeren) Datei-Wert.
  2. **Paar-Zwang:** `resolve_cloudflare_credentials` (`config.rs:309-313`) verlangt Account **und** Token; nur eines gespeichert ⇒ kein Cloudflare-Client (`ClientSet` baut ihn nur bei Paar, `src/llm/client/client_set.rs:196-201`) — wirkt wie „Setting verloren", obwohl ein Teil in der Datei steht.
  3. **Leer löscht:** `Some("")` → `None` beim Save (`mod.rs:3367-3378`, `trim()` inklusive). Versehentlich geleertes oder per Paste nur halb gefülltes Feld (Bracketed Paste fehlt weiterhin, `ideas-tui` #4 — kein `Event::Paste` im Tree) löscht den gespeicherten Stand still.
- **Einordnung der Cloudflare-Änderungen:** Die Felder kamen mit `91b3767` („Add Cloudflare Workers AI support", 2026-06-30) ins Schema (`config.rs:116-125`, beide `#[serde(default, skip_serializing_if = "Option::is_none")]` — alte Configs ohne die Felder laden sauber als `None`, das ist migrations-sicher). Ein Reset **durch** das Hinzufügen der Felder selbst ist damit ausgeschlossen; verdächtig sind nur Env-Wechsel zwischen Starts und Teil-Paare.
- **Symptom-Profil:** Nur Cloudflare-Account/Token „weg" oder Provider wirkungslos, übrige Settings intakt. Prüfen: `env | grep -i cloudflare` in der Start-Shell; in `config.json` beide Felder vorhanden?
- **Wahrscheinlichkeit:** [INFERENCE] hoch, wenn der Reset **nur** Cloudflare betrifft; das Muster Env-Shadow ist der häufigste Fehlalarm in dieser Kategorie.

### H5 — Falsches Config-Verzeichnis je nach Startkontext  · belegt

- **Mechanismus:** `config_dir()` (`config.rs:16-49`) entscheidet pro Prozess neu: absolutes `XDG_CONFIG_HOME` schlägt alles; ohne `HOME` fällt alles auf `./.config/honya` **relativ zum CWD** (der „Shelf"). Startkontexte mit anderem `HOME`/`XDG_CONFIG_HOME`/CWD — Systemd-Dienst, `sudo`, tmux-Server von früher Session, Desktop-Eintrag vs. Shell, `cargo run` aus dem Repo vs. installiertes Binary vom Shelf — lesen und schreiben **verschiedene Dateien**. Der Pfad wird nirgends geloggt (`main.rs:123` ruft `load()` stumm; `config_path()` wird außerhalb von Load/Save/Tests nicht angezeigt) — der Nutzer kann nicht sehen, welche Datei gerade gilt. Dieselbe Abhängigkeit trifft `keybindings.json` (H5 erklärt auch „meine Keybindings waren weg").
- **Symptom-Profil:** Komplett-Reset (frische Defaults inkl. leerer Keys) bei **wechselndem** Startweg; die „alte" Config liegt noch unverändert im anderen Verzeichnis. Verifikation: `ls -la ~/.config/honya/config.json ./.config/honya/config.json "$XDG_CONFIG_HOME/honya/config.json"` + mtimes vergleichen.
- **Wahrscheinlichkeit:** [INFERENCE] mittel — braucht zwei Startkontexte mit abweichendem Env/CWD; bei reinem Shell-Start aus demselben Shelf unwahrscheinlich.

### H6 — Lost-Update: zwei Prozesse, eine Datei, kein Abgleich  · Mechanismus belegt, Szenario [INFERENCE]

- **Mechanismus:** `cfg` wird einmalig beim Start geladen (`main.rs:123`) und danach bei jedem Save komplett zurückgeschrieben. Es gibt weder Config-Lock noch Mtime-/Hash-Vergleich noch Reload-vor-Save. Das vorhandene Lockfile (`src/lockfile.rs:1-8`) sperrt nur **Runs pro Projektverzeichnis**, nicht `config.json` und nicht das bloße Öffnen der App. Zwei gleichzeitige Instanzen (zwei TUI-Fenster, TUI + Headless-Server, GUI-Reste aus älteren Builds): Instanz A (alt geladen) speichert zuletzt und revertet die Änderungen von B.
- **Symptom-Profil:** Einstellungen springen auf einen älteren Stand zurück, obwohl gespeichert wurde; „settings saved"-Toast war sichtbar. Passt zu „nach Neustart weg", wenn die zweite Instanz noch lief.
- **Wahrscheinlichkeit:** [INFERENCE] niedrig–mittel — setzt parallele Instanzen voraus; als Erklärung für Einzelplatz-Reports schwach.

### H7 — Stille Save-Fehler auf Nebenpfaden  · belegt

- **Mechanismus:** Drei Save-Pfade schlucken Fehler mit `let _ =` (`mod.rs:1327` Remote-Sign-in, `mod.rs:3004` Logout, `mod.rs:3481` Onboarding) — der Nutzer sieht „signed in as @login" bzw. einfach einen normalen Start, während der Save (z. B. bei vollem oder read-only Config-Dir, Rechteproblem nach `0600`-Verschärfung) fehlschlug. Die Werte leben nur in der Session; nächster Start liest den alten Datei-Stand. Der Settings-Hauptpfad ist hier vorbildlich (`mod.rs:3409-3412` toastet `save failed: {e}`) — Inkonsistenz ist der Befund.
- **Symptom-Profil:** Geänderte Werte (v. a. `account`/Relay-Token, Refine-Modell mit nur Log-Warnung `mod.rs:1699-1704`) überleben den Neustart nicht; sonst nichts auffällig.
- **Wahrscheinlichkeit:** [INFERENCE] mittel für „Account nach Sign-in weg", niedrig für generelle Settings-Resets (Hauptpfad toastet).

### H8 — Default-Divergenzen Serde vs. `Default`-Impl (Kleinbefund)  · teils [INFERENCE]

- `referer`/`title` (`config.rs:98-99`) haben **keine** `#[serde(default = …)]`-Funktion; `impl Default` setzt `Some(…)` (`config.rs:292-293`). Fehlt das Feld in einer handgeschriebenen oder alten Config, liefert Serde für `Option` [INFERENCE] `None` statt des Default-Texts — nächster Save zementiert `null`. Wirkung klein (nur Ranking-Header), aber das Muster „Default nur in `impl Default`, nicht in Serde" ist genau die Fehlerquelle, die `app.md`/#7-Umfeld und `llm.md` #15 (F15, in `36564f0`/`d01a401` konsolidiert) an anderen Feldern bereits beseitigt haben.
- `SystemOne`-Deserialize: fehlendes `enabled` ⇒ `true` (non-legacy) bzw. Gate-Stand (legacy), während `SystemOne::default()` `enabled: false` hat (`settings.rs:195-220` vs. `222-239`) — laut Kommentar absichtlich („upgrade keeps behaviour"), aber ein Upgrade kann System One Features **aktivieren**, die vorher aus waren. Kein Reset im engeren Sinn, gehört aber zur Migrations-Wahrnehmung.
- **Wahrscheinlichkeit:** niedrig als Reset-Ursache; als Muster-Kandidat fürs Pattern (§3) relevant.

### H9 — Historisch erledigt, nicht mehr als Ursache führen

- Test-Suite schrieb früher die echte Config (Fixes `715c21b`, `9b112b8`; heute `cfg(test)`-Sandbox in `config_dir()`, `config.rs:23-27`) und die entfernte egui-GUI (`5c4ccbd` „remove egui GUI") hatte eine eigene, unvollständige Settings-Fläche (AGENTS.md-Historie: Pipeline-Tab ließ sechs Settings weg). Beides ist auf `main` beseitigt — wer heute reset meldet, ist nicht durch diese Pfade erklärbar, es sei denn, ein alter GUI-Build läuft noch parallel (→ H6).

### Diagnose-Reihenfolge (für Support/Report, billig → teuer)

1. `config.json.bak` vorhanden? → Parsen: trunkiert/Syntaxfehler = H1; valides JSON mit unbekannter Variante (z. B. `codex`) = H2. Keine `.bak` = Load war zuletzt ok ⇒ H3/H4/H5/H6.
2. Nur Einzelfelder betroffen? → `config.json` vor/nach Save diffen = H3; nur Cloudflare = H4 (+ `env | grep -i cloudflare` in der Start-Shell).
3. Zweites Config-Verzeichnis mit passender jüngerer Datei? = H5 (`$XDG_CONFIG_HOME`, `$HOME`, CWD durchprobieren).
4. Lief eine zweite Instanz parallel? = H6. Betrifft es nur Account/Refine-Modell? = H7.

---

## 3. Persistenz-Pattern-Vorschlag (nur Vorschlag, kein Fix in diesem Task)

Gerankt nach Schutzwirkung ÷ Aufwand; alle Punkte halten sich an repo-interne Muster (kein neues Framework):

1. **Atomar speichern + nie Defaults über intakte Datei zementieren (S).** `save_to` auf die vorhandene `atomic_write`-Maschinerie umstellen (Temp-Sibling im selben Dir → `sync_all` → `0600` aufs Temp → Rename → Dir-Sync; Vorbild `data_block.rs:125-182`, Crash-Test `309-325` existiert). Bei Load-Fehler: `.bak` **mit Zeitstempel** (`config.json.bak.<ts>`, nicht überschreiben), Fehler+Pfad in den Activity-Log/`doctor`-Ausgabe, und **kein automatischer Save eines degradierten Stands** — `mark_onboarded` darf in degradiertem Zustand nicht speichern (Bedingung am Call-Site, nicht in `load`).
2. **Feldweises tolerantes Laden statt Ganz-oder-gar-nicht (M).** Zweistufig: erst `serde_json::Value`, dann pro Top-Level-Feld (und pro Enum-Variante) einzeln deserialisieren mit Fallback `Default` **für dieses Feld** + Warn-Log. Entfernte Varianten bekommen `#[serde(alias = "codex")]`-Brücken auf einen Ersatz-Provider (Codex→OpenRouter) statt einen Hard-Fail — ein Alias ist eine Zeile und hätte H2 verhindert. Optional `version: u32` ins Schema aufnehmen, sobald eine zweite Migration nötig wird; bis dahin reichen Aliases + feldweises Laden.
3. **Save als Patch statt Vollsnapshot (M).** `SettingsState` trackt geänderte Felder (dirty-Set); `save_action` emittiert nur diese, `save_settings` patcht nur sie in `self.cfg`. Damit entfallen H3-Klammern für unberührte Felder, CSV-Roundtrip-Verluste und das Löschen von Keys durch leer stehende, nie angefasste Felder. Fallback-Literale kommen aus **einer** Quelle (`default_*()` in `model/config.rs`) — die heutigen Divergenzen (3-vs-2, 20-vs-5, 1000-vs-2500, 1200-vs-3400) verschwinden strukturell statt per Zahlpflege.
4. **Ein Save-Weg mit sichtbarem Fehler (S).** Helper `save_or_toast(&cfg, was)`; die drei `let _ =`-Stellen (`mod.rs:1327,3004,3481`) laufen darüber — gleiche Semantik wie der Settings-Hauptpfad (`mod.rs:3409-3412`).
5. **Sichtbarkeit des Pfads (S).** `honya doctor` um Config-Check erweitern (existiert: `src/ops/doctor.rs`): aktiver `config_path`, Parse-Status oder Parse-Fehler, `.bak`-Existenz mit Zeitstempel, Liste der Env-Vars, die Datei-Werte schatten (alle `*_from_env()`-Helfer existieren bereits). Dazu eine Log-Zeile beim Start in den Debug-Bus (nicht ins TUI-Log, um Starts nicht zu verändern).
6. **Lost-Update-Bremse (S–M, optional).** Vor Save: Datei-Hash/Mtime gegen den Load-Stand vergleichen; bei Fremdänderung frisch laden und nur das eigene Patch (Punkt 3) anwenden oder den Nutzer per Toast entscheiden lassen. Config-Lockfile analog `RunLock` ist die schwerere Alternative — bei Patch-Saves unnötig.

**Akzeptanz-Tests (Vorschlag, würden die Hypothesen falsifizieren/abdecken):** trunkierte Datei → Defaults + timestampierte `.bak` + kein Save beim Start; Config mit `"codex"` → lädt mit Ersatz-Provider, übrige Felder (Keys!) erhalten; Theme-only-Save lässt `chunk_target_tokens: 10000` und leere Zahlenfelder unverändert; Cloudflare-Env gesetzt → Save ändert gespeicherte CF-Werte nicht, UI benennt die Quelle (Env/Datei); zwei Instanzen → jüngeres Feld überlebt.


---

## 4. Inventur `ai-guide/research/*` — stale/superseded (nur Liste, nichts gelöscht)

Urteil-Skala: **aktiv** = als Backlog brauchbar (Zeilenanker ggf. veraltet), **teilweise superseded** = erledigte + offene Punkte gemischt, **superseded** = als Ist-Aussage überholt (historisch korrekt zum Basis-Stand). „Umgesetzt"-Belege sind Commits auf `main` nach dem jeweiligen Basis-SHA; nur Stichproben geprüft, keine Voll-Auditierung jedes Findings.

| Datei (Zeilen) | Basis | Auf `main` erledigt (Beleg) | Offen (Stichprobe) | Urteil |
|---|---|---|---|---|
| `problems-scan-2026-12-11-B.md` (251) | `f243a01` | §1 „main baut nicht" (6 Blocker) durch `36564f0` + Impl-1/2 behoben — Gates danach mehrfach grün gemeldet (S2 `69bb560`: test/clippy/build EXIT 0; M1 `d8b4729`: 1566 Tests grün); §2-Duplikate per `1256160` (research dedup) + kanonische Verweise (`pipeline.md` §2.3 als D1-Ziel) entschärft; `llm.md` #8 (`drive_bounded` fehlte) existiert jetzt (`src/llm/client/retry.rs:178`) | §3 Branch-Tabelle ist Momentaufnahme 2026-12-11 (45+14 Refs) — inzwischen u. a. S1/S2/S3/M1-M3-Merges gelandet, Liste veraltet; §4-Ownership unverändert historisch | **superseded** als Ist-Stand; als methodischer Snapshot behalten |
| `problems-scan-2026-12-11-A.md` (169) | `f243a01` (Zählung) | Teile der Tot-Code-Liste erledigt (`app.md` #13: `src/error.rs` in `36564f0` gelöscht, Datei fehlt auf `main`); >700-LOC-Liste durch `36564f0`-Splits/`worker.rs`-Schrumpfung überholt | Zählungen (unwrap/expect-Listen, Testlos-Liste) gelten für `f243a01`; ohne Neu-Zählung nicht als aktueller Backlog nutzbar | **superseded** als Ist-Liste; Methodik-Abschnitt weiterverwendbar |
| `app.md` (125) | pre-`36564f0` (`ffafd8b`/`c7b3b82`-Umfeld) | #13 error.rs gelöscht (`36564f0`); #7 `resolve_key`-Kern existiert (`src/config.rs:122-124`, `3fe44a9`); #9 `SettingsTab` = `Group` (`ecf488c`, `state.rs` nutzt `Group` direkt); #5 Remote-Projektion extrahiert (`src/app/remote_projection.rs` neu in `36564f0`); #4 Bindings-Parse-Cache vorhanden (`keys.rs:40-45` `resolved`-Map) | #10 Glyph-Doppelquelle nur teilweise via M3 (`76e9532`: Status-Glyphen über `ui::glyphs`, Theme-Tabellen-Reste offen); #1/#2/#6/#11–15 nicht als erledigt verifizierbar — Zeilenanker durch `36564f0` (u. a. `app/mod.rs` −663 Zeilen) großteils stale | **teilweise superseded** |
| `llm.md` (251) | `c7b3b82` (Kopf vermerkt Dirty-Tree-Warnung) | #8 `drive_bounded` implementiert (`ed3b4a3`, `retry.rs:178`); #6 60-s-Decke konsolidiert (`ed3b4a3`); #15 Single-Defaults (`d01a401`: `default_*` in `model/config.rs:217-270`); #13/#14 Effort/Cycle-Tabellen (`d01a401`, `cycle_in` in `models.rs:9-18`) | #1/#2 Doppelfahrer/Klassifikation in `36564f0` angefasst (openrouter.rs −355/+… im Diff) — Restumfang nicht verifiziert; Anker pre-Refactor | **teilweise superseded** |
| `pipeline.md` (482) | pre-`36564f0` | F15 test-only `FakeBackend` konsolidiert (`src/agents/test_support.rs` neu in `36564f0`); F1/F2/F8-Regionen in `36564f0` stark umgearbeitet (`worker.rs` jetzt 792 Zeilen statt ~1.035-Zeilen-Funktion laut F5; `commit.rs`/`pool.rs` neu geschnitten) | F3–F14 im Einzelnen nicht als erledigt nachgewiesen; §2.3-Inventar bleibt **kanonisch** (app/llm/data verweisen hierher, Scan B D1) — nicht ohne Ersatz-Verweis streichen | **teilweise superseded**, §2.3 weiter maßgeblich |
| `data.md` (336) | pre-`36564f0` | F9 Helfer (`ensure_parent_dir` zentral in `src/fs.rs:13-20`); F5/F15-Regionen durch `36564f0`/`224c5ec` berührt | F1–F4, F6–F8, F10–F14 stichprobenartig nicht als erledigt belegt; Crash-Safety §15 bleibt aktuell (u. a. Vorlage für §3 Punkt 1 hier) | **teilweise superseded** |
| `ideas-pipeline-2026-12-11.md` (324) | `f243a01` | P1 Ordered-Commit umgesetzt (`a5c66eb`, Merge S1 `22793ae`); P2 Continuity-Chaining umgesetzt (`d8b4729`, Merge M1 `65e8fe8`) | P3–P9 offen (LPT, AIMD-Epoche, Commit-Lane, Permit-Hold, Abort-Salvage, Selective-Review, Drain-Barrier) | **aktiv** (2/9 erledigt) |
| `ideas-llm-2026-12-11.md` (345) | `f243a01` | L1 Cache-Metering umgesetzt (`69bb560`, Merge S2 `db08953`): `src/llm/metering.rs` + `cached_tokens` in `src/llm/mod.rs`. Ironie am Rand: Der S2-Commit vermerkt, die Datei sei im damaligen Worktree „absent" gewesen und L1 sei aus Titel+AGENT abgeleitet worden — der Report lag zu dem Zeitpunkt noch nicht auf dessen Basis | L2–L9 offen (Messbasis L1 ist jetzt da, Reihenfolge-Empfehlung des Reports greift) | **aktiv** (1/9 erledigt) |
| `ideas-chunking-2026-12-11.md` (385) | `f243a01` | C1 hard_cap-Shape-Rule (`5e57af8`, Merge S3 `9e4bc68`); C2 Prescan-Excerpts (`3834460`, Merge M2 `6920c58`: `src/agents/context/excerpt.rs`, stratified_excerpt in Presync/Bible/Prepass verdrahtet) | C3–C13 offen (Bible-Staleness, Resume-Hash, Budget-Manager u. a.) | **aktiv** (2/13 erledigt) |
| `ideas-epub-2026-12-11.md` (302) | `f243a01` | E1 sichtbare Path-A-Fallbacks (`3834460`: `fallback_reason`/`missing_hrefs`-Telemetrie, Warnings im Export-Log) | E2–E8 offen (Modified-Stempel, Reparse-Gate, Teilkapitel, Container-Mapping u. a.) | **aktiv** (1/8 erledigt) |
| `ideas-tui-2026-12-11.md` (201) | `83b6209` (Repo-Map-Anhang) | #1 Settings-Suche (`7e068d8`, Merge S3); #2 Breakpoints in Project/Reader (`76e9532`, Merge M3); #3 Glyph-Repertoire weitgehend verdrahtet (Settings-Zeile `GlyphSet` + `CycleGlyphs`-Save `actions.rs:527-540`, Status-Glyphen via `ui::glyphs` in M3) | #4 Bracketed Paste **nicht** umgesetzt (kein `BracketedPaste`/`Event::Paste` im Tree) — u. a. relevant für H4; #5–#11 offen (Stichprobe) | **teilweise superseded** (#1–3 erledigt), Rest aktiv |

**Was „stale" hier nicht heißt:** Kein Finding ist wörtlich doppelt (Verdict von Scan B §2, durch die Lektüre bestätigt — Überschneidungen sind nur die dort benannten D1–D7-Grenzfälle). Die vier Basis-Reports wurden in `1256160` bereits dedupt (Verweise statt Wiederholung). Empfehlung statt Löschung (Vorschlag, nicht ausgeführt): erledigte Dateien/Reports mit einem `SUPERSEDED`-Kopfvermerk (Basis-SHA + Erledigt-in-Commit) versehen oder nach `ai-guide/research/archive/` verschieben — erst nach Neu-Zählung für Scan A. Löschen würde die Verweis-Kette (`pipeline.md` §2.3 ist kanonisches Ziel von drei anderen Reports) brechen.

---

## 5. Screenshot-Feedback — Konventionsvorschlag (`ai-guide/feedback/`, Bilder nicht ausliefern)

**Befund heute:** Kein Feedback-Ordner, keine Screenshot-Konvention in `ai-guide/` (nur skills/styleguide/research). `.gitignore` schließt bereits sensible Artefakte aus (`config.json`, `*.key`, `*.epub`, `bookshelf/`), aber keine Bilddateien; `Cargo.toml:15` schließt `web/`, `CLAUDE.md` u. a. aus dem Crate aus — **nicht** `ai-guide/`, ein PNG im Repo würde also ins published crate rutschen (Bloat) und dauerhaft in der Git-Historie liegen.

**Vorschlag (Entscheidungsvorlage, nichts davon umgesetzt):**

1. **Ordner lokal, Notizen im Repo:** `ai-guide/feedback/` existiert nur auf der lokalen Maschine. Im Git landen ausschließlich `*.md`-Notizen (gleichnamig zur Bilddatei) und eine kurze `README.md` mit dieser Konvention. Das Bild selbst wird extern geteilt (Linear-Issue `ALT` im Workspace `altq` — Issue-Tracker laut `docs/agents/issue-tracker.md` — als Anhang), die Notiz verlinkt dorthin.
2. **Naming (flach, Datum voran wie die research-Dateien):** `YYYY-MM-DD_<screen>-<slug>.png`, z. B. `2026-12-12_settings-cloudflare-empty.png`. Screen-Slug aus der `Screen`-Reihenfolge (shelf/project/translate/reader/lexicon) plus Overlay-Suffix (`-settings`, `-help`). Sidecar-`.md` gleichen Stamms mit: was man sehen soll (ein Satz), Terminalgröße (Spalten×Zeilen), Kurz-SHA des Builds, Theme/Glyph-Set, Terminal-Emulator. Ohne diese Metadaten ist ein Screenshot für UX-Feedback wertlos.
3. **Redaction-Pflicht vor jeder Ablage/Weitergabe:** keine sichtbaren Keys/Tokens (Settings-Provider-Tabs!), keine `config.json`-Screenshots (Klartext-Keys), keine Pfade mit Nutzername (HOME-Anteil schwärzen/kürzen), kein Buchtext über das für den Befund nötige Minimum, Relay-/Account-Anzeigen unkenntlich. Im Zweifel kleinerer Ausschnitt statt Vollbild.
4. **Ignore-Regeln (Vorschlag, noch nicht eingetragen):** `.gitignore`: `ai-guide/feedback/*.png`, `*.jpg`, `*.jpeg`, `*.gif`, `*.webp` (Ausnahme `!ai-guide/feedback/*.md` ist unnötig, da nur Bilder gematcht werden). `Cargo.toml`-`exclude` um `"ai-guide/feedback/"` ergänzen — sonst shippt das Crate lokale Bilder mit. Release-Binaries sind davon ohnehin unberührt (kein `include_str!` auf den Ordner).
5. **Abwägung der Alternativen:** Nur Linear-Anhänge (kein Ordner) = null Repo-Bloat, aber Agenten in frischen Worktrees haben keinen Bild-Kontext (Worktrees teilen die lokale Ablage nicht sicher). Ordner + Notizen = lokaler Kontext für den Bearbeiter, schlanke Historie. Volle Bilder im Repo (wie teils in anderen Projekten üblich) scheidet wegen Klartext-Key-Risiko in Screenshots und Crate-Bloat aus. **Empfehlung: Variante Ordner+Notizen wie oben; Bilddateien nie ausliefern.**

---

## 6. Verifikation: Liegen die Alt-Reports auf `main`?

Gezählt wie im Auftrag benannt: die fünf `ideas-*-2026-12-11.md` (pipeline/llm/chunking/epub/tui) **plus** `problems-scan-A/B` = **7 Dateien**. Prüfung per `git ls-tree -r main -- ai-guide/research` gegen lokalen `main` @ `32a764f`:

| Datei | Auf lokalem `main` | Zeilen | Eingeführt (Commit) |
|---|---|---|---|
| `ai-guide/research/ideas-pipeline-2026-12-11.md` | ja | 324 | `23f003b` |
| `ai-guide/research/ideas-llm-2026-12-11.md` | ja | 345 | `23f003b` |
| `ai-guide/research/ideas-chunking-2026-12-11.md` | ja | 385 | `c4027e5` |
| `ai-guide/research/ideas-epub-2026-12-11.md` | ja | 302 | `c4027e5` |
| `ai-guide/research/ideas-tui-2026-12-11.md` | ja | 201 | `74b80da` |
| `ai-guide/research/problems-scan-2026-12-11-A.md` | ja | 169 | `0a4fc30` |
| `ai-guide/research/problems-scan-2026-12-11-B.md` | ja | 251 | `9404199` |

- **Remotes:** Auf `origin/main` (`83b6209`, Fork-Stand 2026-09-29) liegt **keiner** der Reports (`ai-guide/` existiert dort nicht); auf `shoya/main` (`ffafd8b`) ebenso wenig. „Auf `main`" gilt also nur für den lokalen Branch — bis zu einem Push/Merge beim Koordinator ist das so zu melden, nicht als veröffentlicht zu lesen.
- **Dieser Report** (`ideas-settings-inventory-2026-12-12.md`) wird lokal auf denselben `main`-Stand committet (Branch s. Commit); Push ausdrücklich nicht Teil des Auftrags.

## Methode & Caveats

- Read-only Lektüre + `git log/show/ls-tree`-Belege; **kein Build/Test/Start ausgeführt** (kein Code geändert; Aussagen über grüne Gates stammen aus den Commit-Messages der S/M-Merges). Wahrscheinlichkeiten und Szenarien sind als `[INFERENCE]` markiert, Mechanismen mit `pfad:zeile` belegt. Serde-`Option`-Semantik (H8) ist nicht per Test verifiziert.
- Die Inventur-Urteile beruhen auf Stichproben gegen die Commits `36564f0`, `1256160`, S1–S3, M1–M3 — nicht auf einer Vollprüfung jedes einzelnen Findings der Basis-Reports. Vor einer Archivierung/Löschung wäre pro Datei eine eigene Vollprüfung nötig; dieser Report löscht nichts.
