# Backlog-Scan C — Provider/Model-Auswahl + Settings-Persistenz (2026-12-12)

- Scope: **read-only**, Basis `main` @ `32a764f` (der Worktree-Checkout hing als Ancestor `83b6209` 378 Dateien zurück; auf `main` gebrancht, sonst fehlt `web_ui/` komplett). Einzige Schreiboperation: diese Datei. Keine Überschneidung mit Scan D (TUI-Parität/Live-Tab/Screenshots/Research-Ordner).
- Frontends, die `models`/Provider schreiben (drei, nicht zwei): Rust-TUI (`src/app/overlay/`, `src/app/flows/settings_defs.rs`), Streamlit (`web_ui/views/settings.py` + `web_ui/components/config_store.py`) und `ops/model_rotator.py` (schreibt `config.json` bei Rotation). `src/gui/` existiert auf `main` nicht mehr (entfernt in `5c4ccbd`).

## Top-Tabelle nach Schweregrad

| # | Schweregrad | Datei:Zeile | Befund (Einzeiler) | Empfehlung |
|---|---|---|---|---|
| 1 | **Hoch** | `src/config.rs:64-74` | All-or-nothing-Parse: **ein** ungültiger Enum-Wert irgendwo in `config.json` → `AppConfig::default()` + `.bak` (überschreibt sich bei jedem Fehl-Load) = Total-Reset aller Settings | Per-Root-Feld degradieren statt Gesamt-Default; `.bak` nicht überschreiben, bis Parse wieder geht |
| 2 | **Hoch** | `web_ui/views/settings.py:124` (Top-Save `:96`); `ops/model_rotator.py:108,111,255,260,264` | Legacy-Wire-Wert `"openrouter"` wird unverändert zurückgeschrieben (statt kanonisch `"open-router"`) → Rust-Parse scheitert → #1. Der Agents-Tab normalisiert (`settings.py:173-174`), Top-Save + Rotator nicht | Normalisierung an **die eine** Schreibstelle (`save_config`/`apply_roles`), nicht pro UI-Pfad |
| 3 | **Hoch** | `web_ui/components/fs.py:40-49` vs `src/config.rs:16-49` vs `ops/model_rotator.py:58-65` | Drei Config-Dir-Rezepte: `HONYA_CONFIG_DIR` nur Python; relatives `XDG_CONFIG_HOME` nur Python akzeptiert; Windows `%APPDATA%` nur Rust → Frontends lesen/schreiben **verschiedene Dateien** = gefühlter Reset je nach Frontend | Eine Spezifikation, drei Implementierungen angleichen + Roundtrip-Test |
| 4 | **Hoch** | `src/app/mod.rs:1327,1699,3004,3409,3481`; `src/app/input/actions.rs:532,545`; Load `src/main.rs:123` | TUI lädt einmal beim Start und speichert die **ganze** `cfg` bei jedem Save — auch bei Theme-/Glyph-Wechsel → überschreibt seither in Streamlit/Rotator gemachte Änderungen lautlos (Python merget dagegen Patch-weise, `config_store.py:69-76`) | Vor Save Re-Read+Merge wie Python, oder Save nur auf geänderte Subtrees |
| 5 | Mittel | `web_ui/components/config_store.py:52-56,69-76` | Korrupte `config.json` → Python lädt `{}` und schreibt nur den Patch → Rest der Settings weg, **ohne** `.bak` (Rust sichert dagegen, `src/config.rs:71-73`) | Bei Parse-Fehler nicht schreiben / Backup wie Rust |
| 6 | Mittel | `web_ui/views/settings.py:61-65,46` | `_idx()` mappt unbekannte Enum-Werte auf Index 0; `REVIEW_MODES` kennt kein `"selective"` (Rust: `src/model/settings.rs:52,64`) → Speichern degradiert `selective` still zu `guard-fallback` | Unbekannte Werte als Extra-Option führen (wie Provider `:175`) oder Save blocken |
| 7 | Mittel | `web_ui/views/settings.py:266,268,302,304,309,311,315,172,500-501` vs `src/model/config.rs:223-270`; `src/model/settings.rs:480-481`; `src/model/models.rs:26-27` | Streamlit-Fallback-Defaults ≠ Rust-Defaults (u. a. `parallel_workers` 4≠3, `chunk_target_tokens` 1200≠2500, `loop_stall_secs` 600≠180, Provider-Fallback `opencode-go`≠`open-router`, Sprache `english`≠`german`) → Tab öffnen+Save überschreibt Unberührtes | Defaults aus einer Quelle (generiert) oder fehlende Felder gar nicht mitschreiben |
| 8 | Mittel | `web_ui/views/settings.py:131-147` | `_save_agents`: Legacy-String-Eintrag (`models[role]="id"`) → `dict(str)`-Crash (`:139`; die String-Konvertierung existiert nur in `_agents_tab:167-168`); leeres Model-Feld behält altes Model, übernimmt aber neuen Provider (`:137-147`) | Eintrag vor `dict()` normalisieren (wie Tab); leeres Model = Provider nicht übernehmen |
| 9 | Mittel | s. Abschnitt 2 | **Kein** Prod-Modell-Listen-Fetch in TUI/Streamlit/Rotator — überall Freitext; einziger `/models`-Call ist ein `#[ignore]`-Live-Test für Zen Go (`src/llm/client/tests.rs:67-89`). Tippfehler fallen erst zur Laufzeit auf | Fetch hinter `Provider`-Trait/Session-Seam, Start mit Zen Go + OpenRouter |
| 10 | Niedrig | `src/model/models.rs:38-68`; `web_ui/views/settings.py:35-50`; `ops/model_rotator.py:34,105` | Provider-/Effort-/Rollen-Tabellen dreifach dupliziert (Reihenfolge weicht ab: Rust `ALL` beginnt OpenRouter, Python `PROVIDERS` beginnt `opencode-go`); `MODEL_PLACEHOLDERS` derzeit byte-identisch zu Rust-`default_model()`, ungetestet gegen Drift | Generierte Wire-Tabelle aus Rust als Fixture für Python-Tests |
| 11 | Niedrig | `web_ui/views/settings.py` (519 LOC), `web_ui/components/config_store.py` (155), `web_ui/components/fs.py` (1007), `ops/model_rotator.py` (500) | **0 Tests** für alle drei Python-Schreiber — genau die Persistenz-Pfade #2/#5/#7/#8 sind ungetestet | Contract-Tests: Python schreibt → Rust parst (Fixture-Roundtrip) |
| 12 | Niedrig | `.github/CODEOWNERS:3,51,31` | `* @Malte-Dzierzon` macht alle Pfadregeln dekorativ; keine eigene Zuordnung für `web_ui/`-Persistenz, `ops/`-Rotator oder `ai-guide/` (alle nur Wildcard). Alle gelisteten Pfade existieren (geprüft) | Entweder Wildcard ehrlich als Single-Owner dokumentieren oder pro Zone Owner eintragen |
| 13 | Niedrig | `src/model/config.rs:116-125` (Commit `91b3767`) | Cloudflare-Felder sind **additiv** mit `#[serde(default)]` eingeführt — alte Dateien laden fehlerfrei; Schema-Change ist *kein* Reset-Grund. Umgekehrt gefährlich: neuere Datei (neuer Enum-Wert) in altem Binary → #1 (kein `deny_unknown_fields`, aber unbekannte **Varianten** sind fatal) | Vorwärtskompat: unbekannte Provider-Variante → Platzhalter statt Gesamt-Fail |
| 14 | Niedrig | `src/agents/refine/prompts.rs:16-24`; `src/model/models.rs:63` | Modell-Familien-Heuristik per Substring (`gpt-5`/`gpt-4.1`/`claude`…) stale-prone, zweite Familie in `budget.rs`-Fixtures; `glm-5`-Fallback nur Kommentar, kein Code | Aus Fetch-Metadaten (Context-Limits) statt Namens-Raten speisen, sobald #9 existiert |

Zählung: 4× Hoch, 5× Mittel, 5× Niedrig (14 Findings).

## 1. Wo Provider + Model-ID heute per Hand eingetragen werden

### 1a. TUI (Rust) — Settings-Overlay, deklarativ aus `settings_defs.rs`

Provider ist ein zyklisches Select über `Provider::ALL` (5 Werte), Model-ID ist **Freitext** (`Kind::Text`), Effort ein Select-Zyklus. Pro Rolle drei Felder:

| Rolle | Provider | Model (Freitext) | Effort |
|---|---|---|---|
| Orchestrator | `src/app/flows/settings_defs.rs:188` | `:195` (`Kind::Text` `:198`) | `:202` |
| Translator | `:209` | `:216` | `:223` |
| Reviewer | `:230` | `:237` | `:244` |
| Refine | `:251` | `:258` | `:265` |
| Repair | `:272` | `:279` | `:286` |

- Zyklus-Logik: `src/app/overlay/state.rs:1126-1134` (`cycle_field` → `provider.cycled()` über `Provider::ALL`, `src/model/models.rs:38-58`). Kein List-Picker, keine Validierung der Model-ID gegen irgendeine Liste.
- System-One-Gate daneben: `GateProvider`/`GateModel` in `settings_defs.rs:498,505` (Modell-Freitext `:505`), Gate-Schlüssel `:512`, Konfidenz `:519`.
- Weitere Freitext-Model-Listen: `FallbackModels` (`settings_defs.rs:336-340`, komma-getrennt) und `ExtraLanes` (`:343`, CSV `base_url|model,…` geparsed in `src/model/config.rs:337-377`).
- Provider-Keys als `Kind::Secret`: `settings_defs.rs:294,301,315,322,329`, TypeSafe-Schlüssel am Gate-Block `:512` (Übernahme in `src/app/mod.rs:3382-3383`).
- Refine-Chat: Freitext-Modelwechsel `Action::RefineSetModel` (`src/app/input/actions.rs:140-142`) → `refine_set_model` persistiert sofort (`src/app/mod.rs:1682-1699`).
- Persistenz beim Settings-Save: `save_action` übernimmt das ModelSet (`src/app/mod.rs:3306-3307,3391`) und schreibt die ganze Config (`:3409`).

### 1b. Streamlit — Settings-Tabs „Agents & Models" / „Providers & Keys" / Pipeline

- Agents-Tab (`web_ui/views/settings.py:157-189`): je Rolle (`ROLES` `:45`) `selectbox` Provider aus fixer Liste `PROVIDERS` (`:35`, Auswahl `:176-178`), **`text_input` Model-ID** (`:179-181`, nur Placeholder aus `MODEL_PLACEHOLDERS` `:39-43`), `selectbox` Effort (`:183-184`; Liste inkl. `"off"` `:44`). Save via `_save_agents` (`:131-154`).
- Top-Save-Button (`:89-96`) speichert dieselben Felder aus Widget-State — aber über `_agents_picks_from_state` (`:116-128`) mit **abweichender Normalisierung** (Finding #2).
- Rotation-Tab: Pool-Eintrag per `selectbox` Provider (`:381-382`) + `text_input` Model-ID (`:383-384`), geschrieben nach `free_models.json` (`_persist_pool:429-433` → `save_pool` in `config_store.py:122-132`).
- Keys/Cloudflare: Passwort-Felder (`settings.py:213-214`), Cloudflare-Account-ID als Textfeld aus `TEXT_FIELDS` (`web_ui/components/config_store.py:46-49`, gerendert in der Schleife `settings.py:199`); Env-Overrides schlagen Config (Overlay-Hinweis `:202-203`, `env_override` `config_store.py:146-151`).
- Pipeline/General: keine Model-Felder, aber die Default-Divergenzen aus Finding #7 (`settings.py:260-335,492-511`).

### 1c. `ops/model_rotator.py` (dritter Schreiber, kein UI-Feld)

- Pool-Seed aus `config.json`-ModelSet (`:102-116`), Rotation schreibt Provider+Model direkt in `config.json` (`apply_roles:237-267`) und leere `role_map`-Strings werden per `partition(":")` ungeprüft übernommen (`:243-248`).
- Rotator liest `free_models.json`-Einträge ungeprüft (Provider-Strings aus beliebiger Herkunft, `:98-99,142-152`).

### 1d. Datenebene (kein Eingabe-UI im Scope gefunden)

- Per-Projekt-Override `project.models` (Fallback-Kette `src/headless.rs:399,560`) lebt im `PROJECT.md`-Data-Block; ein UI-Feld dafür wurde im gescannten Scope nicht gefunden `[INFERENCE]` (nur App-Settings-Propagation `src/app/mod.rs:3390-3391` geprüft).
- Legacy-Formate, die manuelle/alte Einträge erlauben: bare String-Model (`AgentModel`-Deserialize `src/model/models.rs:208-248`) und Legacy-Provider `"openrouter"` (normalisiert in `settings.py:173-174`, sonst nirgends).

## 2. Modell-Listen-Fetch: wer könnte, was existiert

**Existiert heute: nichts im Prod-Pfad.** Die einzige `/models`-Abfrage im Baum ist ein `#[ignore]`-Live-Test (`src/llm/client/tests.rs:67-89`, GET `{OPENCODEGO_BASE_URL}/models` `:74-76`). Suche nach `list_models`/`fetch.*model`/`/models` in `src/`, `web_ui/`, `ops/` liefert sonst nur Test-/Kommentar-Treffer. Alle Provider-Base-URLs stehen in `src/llm/client/wire_flags.rs:3-12`.

| Provider (Rust-Variante) | Base-URL im Repo | Fetch-Endpunkt (extern) | In-Repo-Beleg |
|---|---|---|---|
| OpenRouter (`open-router`) | `wire_flags.rs:3` `openrouter.ai/api/v1` | `GET /models` (öffentlich, ohne Key) `[INFERENCE]` | keiner |
| Tokenrouter (`tokenrouter`) | `wire_flags.rs:4` | `[INFERENCE]` OpenAI-kompatibel, `/models` unverifiziert für diesen Anbieter | keiner |
| Google (`google`) | `wire_flags.rs:10` …/v1beta, Interactions-API (`src/llm/providers/google.rs`) | `[INFERENCE]` `GET /v1beta/models` mit Key — separater Pfad zum Chat-Weg | keiner |
| Cloudflare (`cloudflare`) | `wire_flags.rs:11-12`, konto-scoped `…/accounts/{id}/ai/v1` (`src/llm/client.rs:380`) | `[INFERENCE]` `GET /ai/models/search` o. ä., konto-abhängig | keiner |
| OpenCodeGo/Zen (`opencode-go`) | `wire_flags.rs:6` `opencode.ai/zen/go/v1` | `GET {base}/models` mit Bearer + `x-opencode-session`-Header | **bewiesen**: Live-Test `client/tests.rs:69-89` |
| OpenAI | **keine Variante** in `Provider` (`src/model/models.rs:25-35` ist exklusiv 5 Werte) | nur über `extra_lanes` (`src/model/config.rs:163-167`) oder OpenRouter-IDs `openai/…` erreichbar | kein Fetch, kein Client |
| Anthropic | keine Variante, kein Client (nur Fixture-Strings `anthropic/claude-…`, z. B. `src/agents/context/budget.rs:279`) | — | — |
| Ollama | **gar nicht vorhanden** (0 Treffer `ollama`/`11434` in `src/`, `web_ui/`, `ops/`) | — | — |

Folge: Jede Model-ID ist heute Freitext in drei UIs; ein Tippfehler erzeugt erst zur Laufzeit einen Fehler (Routing/404), nicht schon beim Speichern. Zen Go ist der einzige Provider mit bewiesenem `/models`-Zugriff — natürlicher Startpunkt für einen Fetch-Seam; OpenRouter folgt als zweiter (öffentliche Liste).

## 3. Settings-Persistenz: Pfad, Format, Migration, Reset-Ursachen

### 3a. Wo gespeichert/geladen wird

- **Pfad (Rust):** `<config_dir>/config.json`; `config_dir()` = absolutes `$XDG_CONFIG_HOME/honya`, sonst `$HOME/.config/honya`, Windows `%APPDATA%/honya`, letzter Fallback `./.config/honya` (`src/config.rs:16-54`); unter `cfg(test)` Temp-Sandbox (`:24-25`). Laden beim Start einmalig (`src/main.rs:123`).
- **Pfad (Python):** `HONYA_CONFIG_DIR` → `$XDG_CONFIG_HOME/honya` (auch relativ) → `~/.config/honya` (`web_ui/components/fs.py:40-49`); Rotator: XDG nur absolut, `$HOME`, sonst `./.config/honya` (`ops/model_rotator.py:58-65`) — **drei verschiedene Rezepte** (Finding #3).
- **Format:** Pretty-JSON der `AppConfig` (`src/model/config.rs:27-190`), atomar? Rust: `std::fs::write` + `0600` (`src/config.rs:86-97`); Python: `atomic_write_text` + `chmod 0600` (`config_store.py:59-66`). Unbekannte **Felder** werden von serde ignoriert (kein `deny_unknown_fields` in `src/`); unbekannte **Enum-Varianten** lassen den Gesamt-Parse fehlschlagen.
- **Migration:** Fast alle Felder tragen `#[serde(default)]` bzw. feldspezifische Defaults (`src/model/config.rs:31-189`, Defaults `:217-270`); Keys env-override (`src/config.rs:99-124`), OpenCodeGo zusätzlich Fallback-Datei `opencode.key` mit Backfill beim Laden (`src/config.rs:185-236`); Legacy-Aliase `target_language`→`preferred_language` (`model/config.rs:64`) und `review_gate`→`system_one` mit Legacy-Shape (`src/model/settings.rs:179-220`); `AgentModel` akzeptiert bare Strings (`src/model/models.rs:208-248`). Cloudflare-Felder additiv ohne Bruch (`91b3767`; `model/config.rs:116-125`) — **Schema-Change-Cloudflare als Reset-Ursache ausgeschlossen**, solange kein Typwechsel.
- **Fehlerpfad (Rust):** Datei existiert, Parse schlägt fehl → Bytes nach `config.json.bak` (überschreibt vorheriges Backup) → `AppConfig::default()` (`src/config.rs:64-74`). Datei fehlt → still Default (`:76`).
- **Fehlerpfad (Python):** fehlt/korrupt → `{}` ohne Backup (`config_store.py:52-56`); nächster Save schreibt nur den Patch über `{}` (`:69-76`) = Verlust zementiert (Finding #5).

### 3b. Warum „Reset nach Restart" — belegte Mechanismen, gerankt

1. **Gesamt-Parse-Fail durch einen fremden Enum-Wert (Findings #1+#2).** Konkrete Schreiber: Streamlit-Top-Save mit unnormalisiertem `"openrouter"` (`settings.py:124`) und Rotator mit Legacy-Seed aus String-Einträgen (`model_rotator.py:108,111,255`), der Provider-Werte inkl. `provider_models`-Keys ungeprüft in `config.json` schreibt (`:260-264`). Sobald Rust lädt: Default + `.bak`; der nächste Rust-Save (z. B. Theme) cementiert den Verlust in `config.json`, die `.bak` ist die einzige Rettung. **Falsifizierender Check vor Ort:** existiert `~/.config/honya/config.json.bak` mit dem alten Inhalt, war es dieser Pfad.
2. **Verschiedene Datei je Frontend (Finding #3).** Wer `HONYA_CONFIG_DIR` für Streamlit setzt (oder auf Windows läuft), sieht in der TUI einen „Reset", obwohl die andere Datei intakt ist.
3. **Stale-Whole-File-Overwrite (Finding #4).** TUI-Start → Streamlit-Edit → beliebiger TUI-Save (selbst Glyph-Zyklus `actions.rs:532`) → Streamlit-Edit weg, beim nächsten Neustart „reset".
4. **Korrupt-Datei-Kaskade Python (Finding #5)** und **Default-Divergenz (Finding #7)** erzeugen Teil-Resets (Pipeline-Felder, Sprache, Provider), die wie ein Voll-Reset wirken können.
5. **Nicht belegt / ausgeschlossen:** Cloudflare-Feld als Schema-Bruch (additiv migriert, s. 3a); fehlender Persist-Pfad im engeren Sinn — Rust legt Elternverzeichnis an (`src/config.rs:87`) und Python schreibt atomar; was fehlt ist Pfad-**Übereinstimmung** (#2), nicht die Anlage. Ob der konkret gemeldete Reset-Fall #1, #2 oder #3 war, ist ohne die `.bak`/Pfad-Lage auf dem Gerät nicht entscheidbar `[INFERENCE]` — alle drei sind code-seitig reproduzierbar.

## 4. Stale / Duplikat / Unowned

- **Doppelte Provider-Definitionen (3 Schreiber):** Rust-Enum+`ALL`+Labels+Defaults (`src/model/models.rs:25-68`), Python-Listen (`web_ui/views/settings.py:35-50`), Rotator-Rollen/Defaults (`ops/model_rotator.py:34,105,107-108`). Reihenfolge und Fallbacks weichen ab; Python `REVIEW_MODES` fehlen `"selective"` (Finding #6/#10). Wire-Werte aktuell überall gleich **außer** Legacy `"openrouter"` im Rotator (Finding #2).
- **Tote/verdächtige Model-ID-Konstanten:** Keine ungenutzten Prod-Konstanten gefunden; die Fundstellen sind (a) die Defaults selbst (`models.rs:60-68,272-288`) plus deren Python-Spiegel (`settings.py:39-43`, inhaltsgleich), (b) Test-Fixtures (`src/model/tests.rs:105-309`, `src/llm/providers/google.rs:691-867`, `src/app/screens/translate.rs:2010-2012`), (c) die Substring-Heuristik `src/agents/refine/prompts.rs:16-24` (Finding #14). Der `glm-5`-Hinweis in `models.rs:63` ist nur Kommentar.
- **Module ohne Tests (im Scope):** Alle Python-Schreiber 0 Tests (Finding #11). Rust: `src/model/models.rs` und `src/model/settings.rs` ohne Inline-`#[test]`, aber abgedeckt über `src/model/tests.rs`; `src/llm/client/wire_flags.rs` (69 LOC, nur Konstanten/Helfer) ohne Tests; dagegen `src/config.rs` (12), `src/app/flows/settings_defs.rs` (10), `src/llm/decisions.rs` (6), `src/llm/providers/google.rs` (7) mit Inline-Tests (Zählung `#[test]`-Vorkommen).
- **CODEOWNERS:** `.github/CODEOWNERS:3` (`*` an eine Person) deckt alles ab; die Pfadregeln (`:6-51`, inkl. `/web_ui/` `:51` und `/ops/` `:31`) ändern daran nichts. Alle referenzierten Pfade existieren auf `main` (stichprobenartig alle 12 `src/`-Datei-Regeln + `/sha` geprüft) — das Problem ist nicht Stale, sondern dass **niemand spezifisch** für Persistenz-/Provider-Code verantwortlich ist; `ai-guide/` steht nicht in der Datei. Empfehlung in Finding #12.

## Methode & Caveats

- Alle Zeilenangaben gegen `main` @ `32a764f` gelesen (Worktree war stale, s. Kopfzeile). Vollbaum-Suchen (`find`/`grep`) über `src/`, `web_ui/`, `ops/` für `Provider`, `/models`, `list_models`, `ollama|11434|codex`, `anthropic`, `deny_unknown_fields`, `HONYA_CONFIG_DIR`, Cloudflare-Felder; Persistenz-Pfade in `config.rs`/`model/config.rs`/`config_store.py`/`fs.py`/`model_rotator.py` komplett nachgelesen.
- Externe Fetch-Endpunkte (außer Zen Go, in-repo bewiesen) sind als `[INFERENCE]` markiert und **nicht** gegen die jeweiligen Anbieter-APIs verifiziert — für die Implementierung gegen die jeweilige Doku zu bestätigen.
- LOC-/Test-Zählungen: Zeilen eines `head`-Exports plus `#[test]`-Zählung je Datei (Heuristik; `src/model/tests.rs` ist das Testmodul für `models.rs`/`settings.rs`).
- Keine Runtime-Reproduktion (kein Start der TUI/des Streamlit-UI in diesem Scan); Finding #1/#2-Kette ist aus Code + Serde-Semantik (`kebab-case`: `OpenRouter`→`"open-router"`, s. Test `src/model/tests.rs:128-134`) abgeleitet, der konkrete gemeldete Reset-Fall braucht die `.bak`-Prüfung vor Ort (s. 3b).
- Datei-Existenz in `.github/CODEOWNERS` per `ls`-Abgleich geprüft; CODEOWNERS-Semantik selbst nicht gegen GitHub-Regeln validiert.
