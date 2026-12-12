# Research: App-Core Cleanup-Potenzial (`app/` · `ui/` · `main` · `config` · `ops` · `remote` · Debug-Bus)

- **Scope:** `src/app/**`, `src/ui/**`, `src/main.rs`, `src/lib.rs`, `src/config.rs`, `src/ops/**`, `src/debug_*.rs`, `src/remote/**`, `src/headless.rs`, `src/theme/**`, `src/error.rs` (98 Dateien, 54.743 Zeilen). Andere Zonen nur lesend für Aufrufer-Signaturen.
- **Basis:** `main` @ `c7b3b82e5168b1b1e0b9a508076c2724a6cae6a8` (lokales shoya-`main`, 5 Commits über `shoya/main` `ffafd8b`; der dirty Haupt-Checkout `/home/xealom/Projects/shoya` wurde nicht angefasst, alle Zeilenanker = committed Stand).
- **Methode:** Reine Lektüre + Musterzählung (`rg`: `.clone()`/`format!`/`collect()`/`unwrap()`, bereinigt um `#[cfg(test)]`), Funktionsgrenzen per Skript vermessen, AGENT.md §1–§3 als Maßstab (§2.2 ≤700 pure LOC, §2.3). Kein Build, keine Tests, kein Patch.
- **Ranking:** Impact = Ersparnis × Risiko. Aufwand/Risiko je Finding S/M/L.
- **Kein Befund (geprüft, gut so):** Das Action-Table-Modell (`app/input/action_table.rs`: ein `Act` je Kommando, von Dispatch/Toolbar/Menü/Hilfe gelesen) ist bereits die saubere Form; `ui/markdown.rs` hat mit `RenderCache` (Z.80) eine echte Render-Memoisierung; die Overlay-Kit-Migration (`render_*_kit` über `kit::Modal`) ist durchgezogen. `unwrap()`/`expect()` in prod ≈ 0 (nur Tests) — §2.3-konform.

## Findings (nach Impact)

### 1. Remote-Snapshot macht Disk-I/O auf dem UI-Thread — pro Pipeline-Event
`src/app/mod.rs:1876` (`volume::load`), `:1916` (`characters::load`), `:1928` (`glossary::load`); Trigger `:2111-2119` und `:1330,1340` (`push_remote_snapshot`).
**Befund:** `remote_snapshot()` parst bei jedem Aufruf zwei komplette Lexikon-Dateien + `VOLUME.md` von Disk und klont Roster/Projekte/Log komplett. Ausgelöst wird er nicht nur manuell, sondern automatisch bei `CharacterUpserted`/`GlossaryUpserted` (kann im Orchestrator-Turn mehrfach pro Chunk feuern), `VolumeStarted`, `VolumeRecapUpdated` (pro Kapitelende), `PipelinePaused/Resumed`. Alles auf dem Render-Thread, nur wenn Remote verlinkt ist — dort aber Dauerlast mitten im Run.
**Vorher:** `send(D::Lexicon(self.remote_lexicon()))` // 2× Disk-Parse pro Upsert
**Nachher:** Lexikon/Volume-Daten aus dem bereits gecachten App-State bauen (LexiconScreen hält sie geladen) + `lexicon_dirty: bool` beim Upsert setzen, Snapshot-Lexikon nur bei Flush neu aufbauen; `remote_volumes()` aktive Vol-Daten aus `ActiveProject` statt `volume::load`.
**Aufwand/Risiko:** M / Mittel (Cache-Invalidierung an den Upsert-Stellen sauber setzen; durch `remote`-Tests abgedeckt).

### 2. `present()`-Busy-Loop bei EventStream-Ende + wirkungsloses Dirty-Gating
`src/main.rs:201-222` (Select), `:196-199` (dirty), `:240-245` (Full-Repaint).
**Befund:** Zwei Fehler in einem: (a) `Some(Err(_)) | None => {}` schluckt das Ende des Key-Streams — `events.next()` ist dann sofort ready, die Schleife dreht ohne zu schlafen und präsentiert weiter (100 % CPU, falls der Stream je endet). (b) `dirty = true` (Z.199) wird *vor* dem Select bedingungslos gesetzt und macht das versprochene Mouse-Motion-Skippen (`dirty = app.on_mouse(me)`, Z.209) wirkungslos: jeder Maus-Event präsentiert trotzdem. Zusätzlich klont jeder Full-Repaint das komplette Terminal-Buffer + füllt ein Sentinel-Buffer gleicher Größe (Z.241-245) — bei jedem Key/App-Event.
**Vorher:** `Some(Err(_)) | None => {}` … `dirty = true;` vor dem Select
**Nachher:** `None => break` (bzw. `return Ok(())`); `dirty` nur in den Branches setzen, die etwas geändert haben (Tick/Key/App-Event setzen `dirty = true`, Mouse übernimmt den Rückgabewert); Sentinel-Buffer als Scratch im `run()` wiederverwenden statt pro Frame zu allokieren.
**Aufwand/Risiko:** S–M / Niedrig–Mittel (Present-Logik hat eigene Tests `present_tests`, Z.359; Resize-Verhalten gegentesten).

### 3. Per-Frame-Allokationen aus rein statischen Daten (10 fps Ticker + jedes Event)
`src/ui/kit/shortcuts.rs:25-55`, `src/ui/chrome.rs:50-56`, `src/app/mod.rs:4075-4097,4145,4239,4309-4325`, `src/app/input/action_table.rs:85-105,219-243`, `src/ui/kit/form.rs:379,386`.
**Befund:** `footer_hints()` baut pro Frame `Vec<Hint>` aus `&'static str`-Paaren — `Hint { key: String, label: String }` allokiert 2 Strings je Hint, `global_hints()` baut seine 3 statischen Hints ebenfalls pro Aufruf neu. Gleiches Muster bei Actions: `Act::control_label/menu_label/icon_label` und `Accel::shown` geben `String` zurück, obwohl der No-Count-Fall ein `&'static str` wäre (`with_count` macht immer `base.to_string()`). Dazu `toast.msg.clone()` (mod.rs:4097), `update_available.clone()` (4075), `menu.clone()` (4145), Crumb-Titel-Clone (4239) und nicht nötige `g.as_str().to_string()`/`format!(" {}", …)` im Form-Toggle (form.rs:379,386; `as_str()` liefert bereits `&'static str`).
**Vorher:** `pub struct Hint { pub key: String, pub label: String }` + `pairs.iter().map(|(k,l)| Hint::new(*k,*l)).collect()` pro Frame
**Nachher:** `Hint { key: Cow<'static,str>, label: Cow<'static,str> }` (alle heutigen Quellen sind statisch; dynamische Aufrufer bleiben mit `Cow::Owned` kompatibel), `const GLOBAL_HINTS: &[Hint]`; `with_count`/`Accel::shown` → `Cow<'_,str>` mit `Borrowed` im Common Case; Span-Styles mit `&'static str` direkt statt `to_string()`.
**Aufwand/Risiko:** S–M / Niedrig (reine Typänderung an einer Nahtstelle; Toolbar/Footer-Tests pinnen das Layout).
### 4. `screen_actions()` + `Bindings::apply` parsen Keybindings pro Frame neu
`src/app/mod.rs:2852-2868` (Aufruf in `render_body`, Z.4194 — also pro Frame), `src/app/input/keys.rs:73-89`, `src/app/input/keys.rs:118-122,141-191`.
**Befund:** Jede Screen-Actions-Tabelle ist ein `vec![…]`-Neubau (pro Screen 5–15 `Act`s, z. B. `screens/shelf.rs:419-425`, `screens/translate.rs:561-577`) — das ist klein. Teuer wird es erst mit User-Keybindings: `Bindings::apply` baut pro `Act` und pro Frame einen `command_id`-String (`format!` + `slug()`-Allokation) und parst per `rfind` + `parse_key` (inkl. `to_lowercase`-Allokation) die Regel erneut — obwohl sich die Datei nur beim Start lädt (`main.rs:130`).
**Vorher:** `let id = command_id(screen, act); rules.iter().rfind(…command == id…).and_then(|r| parse_key(&r.key))` — pro Act, pro Frame
**Nachher:** Beim Laden einmalig auflösen: `HashMap<(Screen, u16), Accel>` bzw. fertige `Accel`es in den Regeln cachen (`parse_key` beim `Bindings::load`, `command_id` nur dort). `apply` wird zum Map-Lookup. Schritt 2 (optional, erst nach Messung): `actions()`-Tabellen als `const`-Basis + nur Live-Felder (`enabled/value/count`) pro Frame setzen.
**Aufwand/Risiko:** S (Parse-Cache) / Niedrig; Schritt 2 M / Mittel (Enabled-Flags sind der Grund, warum heute dynamisch gebaut wird — Cache-Invalidierung pro Selektion nötig).

### 5. `app/mod.rs` (3.830 pure LOC @ ~4.555 Zeilen) in drei unabhängigen Schnitten verkleinern
`src/app/mod.rs:898-1377` (`on_app_event`, 482 Zeilen), `:1793-2122` (Remote-Projektion, ~330 Zeilen), `:4328-4555` (freie Funktionen am Dateiende, ~227 Zeilen).
**Befund:** Drei klar abgrenzbare Blöcke haben mit dem App-Kern nichts zu tun: (a) Der Schwanz ab Z.4328 (`rewrite_markdown_image_*`, `count_internal_xhtml_links`, `collect_img_srcs`, `extract_attr`, `base_name`, `insert_metadata`) wird ausschließlich von `flows/import_flow.rs:13-14` benutzt. (b) Die `remote_*`-Methoden (1801–2122) sind eine reine Projektion `App → protocol` und als eigener `impl App`-Block in `app/remote_projection.rs` ohne Sichtbarkeitsänderung verschiebbar. (c) `on_app_event` ist ein 482-Zeilen-Match, in dem fast jeder Arm `format!` zweimal baut (Toast + Log, oft mit nur minimal anderem Wortlaut, z. B. Z.931-932, 967-975) — ein `toast_and_log(level, msg)`-Helper halbiert diese Arme und macht die Aufteilung in Domänen-Handler (Run/Prepass/Chapter/Recovery) mechanisch.
**Vorher:** `self.toast = Some(Toast::info(format!(…))); self.push_log(LogLevel::Info, format!(…));` × ~15
**Nachher:** `self.toast_and_log(LogLevel::Info, format!(…))`; plus die zwei Datei-Schnitte (a)+(b) — zusammen ~560 Zeilen raus, ohne eine Zeile Logik zu ändern. Refine-Session-Methoden (Z.1380–1792, ~410 Zeilen) sind der nächste Kandidat als `app/refine_bridge.rs`.
**Aufwand/Risiko:** S je Schnitt / Niedrig (reines Verschieben + Helper; `cargo test` action_table/overlay-Suiten als Netz).

### 6. Debug-Writer: 4+ Syscalls und Datei-Reopen pro Zeile, Snapshot alle 500 ms bedingungslos
`src/debug_writer.rs:33-56`, `src/debug_bus.rs:305-313,369` (Datei-Bus-Writer — nicht `src/llm/debug_log.rs`, das Wire-Log in llm #11; Scan B, D3).
**Befund:** `append_line` macht pro Record: `metadata()` (Rotation-Check, Z.43/59), `open()` (Z.45), `flush()` (Z.50), `chmod 0600` (Z.54) — der Recorder läuft bei jedem LLM-Call/Tool/Chunk-Event, also hunderte Male pro Kapitel. Zusätzlich schreibt `writer_loop` bei jedem 500-ms-Timeout (Z.33-35, `SNAPSHOT_INTERVAL` debug_bus.rs:39) den kompletten Snapshot neu, auch wenn nichts passiert ist (Serialize + `write` + `rename` + `chmod` alle 500 ms im Leerlauf). Kleinere Baustelle im selben Pfad: `emit()` serialisiert JSON und pushed in `feed_mem`, bevor es `enabled()` prüft (debug_bus.rs:306-317) — bei `HONYA_DEBUG=0` kostet jeder Call trotzdem Serialize+Clone, obwohl der Writer aus ist.
**Vorher:** `fn append_line(path,line){ rotate_if_needed(path); OpenOptions…open; writeln!; flush; set_permissions; }` — pro Zeile
**Nachher:** `File`-Handle im `writer_loop` offen halten, Byte-Zähler mitführen, Rotation nur beim Überschreiten auslösen, `chmod` einmalig beim Erstellen; Snapshot nur schreiben, wenn sich seit dem letzten Stand etwas geändert hat (Versionszähler im Recorder); `enabled()`-Check an den Anfang von `emit()` (mit `#[cfg(test)]`-Bypass für den In-Memory-Feed der Tests).
**Aufwand/Risiko:** M / Niedrig–Mittel (reine Writer-interne Änderung; Monitor-Verhalten per `debug`-Session gegentestbar).

### 7. `src/config.rs`: sechsmal derselbe `resolve_*_key`-Körper (230 Zeilen für 6 Provider) (≠ `src/model/config.rs`, llm #15 — Scan B, D4)
`src/config.rs:102-329`.
**Befund:** `resolve_api_key`, `resolve_tokenrouter_key`, `resolve_typesafe_key`, `resolve_google_key`, `resolve_cloudflare_account_id`, `resolve_cloudflare_api_token` sind wortgleich bis auf Feldname + Env-Variablen: `env().or_else(|| cfg.<feld>.as_deref().map(str::trim).filter(|v| !v.is_empty()).map(str::to_string))`, gefolgt von einer 1-Zeilen-`*_from_env()`-Hülle um `first_env`. Das sind ~140 Zeilen Duplikat für eine einzige Regel. (Der OpenCodeGo-Fall mit Zusatzdatei bleibt separat, nutzt aber denselben Kern.)
**Vorher:** 6× `pub fn resolve_x_key(cfg) -> Option<String> { x_from_env().or_else(|| cfg.x.as_deref()…) }` + 6× `pub fn x_from_env() { first_env(&[…]) }`
**Nachher:** Ein Kern: `fn resolve_key(vars: &[&str], saved: Option<&str>) -> Option<String> { first_env(vars).or_else(|| non_empty(saved)) }` — die 12 Public-Wrapper werden 1-Zeiler (`pub fn resolve_google_key(cfg) { resolve_key(GOOGLE_VARS, cfg.google_api_key.as_deref()) }`), Public-API unverändert. Nebenbei: `first_env` (Z.118-126) allokiert `trim().to_string()` für jeden Kandidaten, auch für leere/verworfenene — mit `filter_map(|v| v.trim())`… `find` zuerst, dann einmal `to_string()` spart die Allokationen im Reject-Pfad.
**Aufwand/Risiko:** S / Niedrig (Signaturen bleiben; Config-Tests in derselben Datei pinnen die Auflösungskette).

### 8. Dieselben Helper 2–4× geschrieben — und eine Drift ist schon passiert
`src/app/mod.rs:4261-4300` (`tally`), `src/app/screens/project.rs:1225-1233` (`human_num`), `src/app/screens/translate.rs:1636-1648` (`short_model`, `human_tok`), `src/app/refine/screen.rs:441-458` (`fmt_tokens`, `short_model`).
**Befund:** `human_num` und `human_tok` sind byte-identisch (`1.2k`/`3.0M`); `fmt_tokens` ist die dritte Variante mit anderem ≥10k-Format (`120k` statt `120.0k`) — ob gewollt, geht aus dem Code nicht hervor. `short_model` existiert zweimal (einmal `&str`, einmal `String` aus demselben `rsplit('/').next()`). Schwerer: `tally()` zählt Kapitel zweimal mit fast identischem Match — der aktive Zweig zählt `Paused` als `working` (Z.4277), der Shelf-Zweig (Z.4284-4297) hat den Arm nicht und zählt `Paused` als `pending`. Gleiche Daten, zwei Antworten [INFERENCE: Drift durch Duplikation, Absicht nirgends dokumentiert].
**Vorher:** zwei `for vol/for ch/match status`-Schleifen; drei Compact-Number-Former
**Nachher:** `fn count_chapters(t: &mut StatusTally, chapters: &[Chapter])` einmal, von beiden Zweigen aufgerufen (legt die Paused-Frage an einer Stelle fest); `ui::text::compact_num(n, style)` mit den zwei heute gelebten Formatvarianten als Parameter oder auf eine Form vereinheitlicht; `short_model` einmal in `ui::text` (`&str`-Rückgabe).
**Aufwand/Risiko:** S / Niedrig (bis auf die eine Paused-Semantik-Entscheidung, die ein Test pinnen sollte).

### 9. `SettingsTab` ist ein 1:1-Duplikat von `Group`; `fields()` allokiert `Vec<u8>` für einen Range
`src/app/overlay/state.rs:665-722`, `src/app/flows/settings_defs.rs:78-136`, `src/app/screens/lexicon_defs.rs:60-73`.
**Befund:** `SettingsTab { Agents, Providers, Pipeline, Appearance, Account }` bildet `settings_defs::Group` mit denselben fünf Varianten in derselben Reihenfolge ab — inkl. beidseitiger Mapping-Methoden (`group()`/`of_group()`, `cycled()` delegiert nur). Jede neue Gruppe muss an zwei Enums geändert werden. Verwandte Stelle: `Group::fields()` und `EntryKind::fields()` (lexicon_defs) sammeln per `collect()` einen `Vec<u8>` — die Gruppen sind per Test als zusammenhängende Runs gepinnt (settings_defs.rs:671-690), ein `Range<u8>` wäre die ehrliche Form und allokationsfrei.
**Vorher:** `enum SettingsTab` + `group()`/`of_group()`-Match-Arme; `fn fields(self) -> Vec<u8> { ORDER.iter().enumerate().filter(…).map(…).collect() }`
**Nachher:** `type SettingsTab = Group;` (oder direkt `Group` verwenden) und `fn fields(self) -> Range<u8>` aus erstem Index + Zählung; `field_range()` wird `first..first+len` ohne Vec.
**Aufwand/Risiko:** S / Niedrig (Contiguity-Tests existieren bereits und pinnen die Voraussetzung).

### 10. Spinner-/Status-Glyphen doppelt: `theme.rs` (roh) vs. `ui/glyphs.rs` (repertoire-aware)
`src/theme/mod.rs:610-663`, `src/ui/glyphs.rs:140-287`.
**Befund:** `theme::SPINNER`/`REFINE_SPINNER`/`agent_spinner_frame` (Z.610-633) und `status_glyph` (Z.636-655, liefert `char`) sind zweite, rohe Unicode-Tabellen für exakt die Frames, die `glyphs.rs` als `Glyph`-Konstanten mit ASCII-Fallback führt (`SPINNER` Z.244, `MOON_*` Z.140-152, `FLAG`/`CROSS`/`PAUSE`…). Die App nutzt beide Quellen: `overlay/render.rs:224` geht über `glyphs::frame_of`, aber Translate/Refine rufen `theme::spinner_frame`/`agent_spinner_frame` (`translate.rs:1201,1306`, `refine/panels.rs:149,288`, `refine/transcript.rs:253`) — im ASCII- oder Nerd-Repertoire zeigen diese Stellen trotzdem Braille/Unicode [INFERENCE: Inkonsistenz, da `Glyph::as_str` (glyphs.rs:107) genau dafür existiert].
**Vorher:** `pub const SPINNER: [&str; 10] = ["⠋",…]` in theme.rs + `pub const SPINNER: [Glyph; 10]` in glyphs.rs
**Nachher:** Theme-Tabellen streichen; Aufrufer nutzen `glyphs::frame_of(&glyphs::SPINNER, frame)` bzw. `&SPINNER_ORCHESTRATOR` etc.; `status_glyph` gibt `(Glyph, Color)` aus den `MOON_*`/`IMAGE_PAGE`/`FLAG`-Konstanten zurück. Nebeneffekt: `Glyph::as_str` macht im Nerd-Modus pro Glyphe einen Linear-Scan über 21 Einträge (`glyphs_nerd.rs:35-40`) — mit `match` auf dem Unicode-String ist das ein `const`-Dispatch.
**Aufwand/Risiko:** S–M / Niedrig–Mittel (einzige sichtbare Änderung: ASCII/Nerd-Modus zeigt danach an allen Stellen das gewählte Repertoire; Glyph-Tests pinnen Breiten).

### 11. `RemoteOutbound::encode` baut erst einen `serde_json::Value`-Baum — pro Delta, auch pro Stream-Token
`src/remote/protocol.rs:271-282`, `src/app/mod.rs:2071-2081`.
**Befund:** `encode()` erzeugt `json!({"type": …, "data": …})` als `Value` und serialisiert dann `.to_string()` — der Payload wird zweimal durch die Serde-Maschinerie geschickt (Baum-Allokation + String). Ausgerechnet `StreamDelta` (der heißeste Pfad, Token-Deltas) geht genau so durch, plus `delta.clone()` beim Bauen (mod.rs:2080). Zweiter Teil, größer: Die Delta-Felder `status`/`kind`/`state`/`level` sind `String`, obwohl `mod.rs` sie aus echten Enums (`ChapterStatus` etc.) über `remote_*`-Mapper erst zu `&str` und dann zu `String` macht — ein Enum mit `#[serde(rename_all = "snake_case")]` im Protokoll wäre typsicher, ist aber eine Wire-Änderung (Mitsprache honya-relay-PROTOCOL.md nötig).
**Vorher:** `let v = json!({"type":"snapshot","data": s}); v.to_string()`
**Nachher (Schritt 1, ohne Wire-Änderung):** `#[derive(Serialize)] struct Envelope<'a, T> { #[serde(rename="type")] kind: &'a str, data: &'a T }` + direkt `serde_json::to_string(&Envelope{…})` — ein Durchlauf, kein `Value`. **Aufwand/Risiko:** S / Niedrig. Schritt 2 (Enum-Felder statt String): L / Mittel (zwei Repos im Lockstep).

### 12. Overlay-Dispatch: drei parallele Match-Armeen + gespiegelte Scroll-Arme
`src/app/overlay/mod.rs:465-516` (`handle_key`), `:484-514` (Log/Help), `:586-815` (`zone_action`), `src/app/overlay/render.rs:42-66` (Render-Dispatch), `:80-83` ff. (Modal-Gerüst ×18).
**Befund:** Jeder Overlay-Typ erscheint in vier parallelen Matches (Konstruktoren Z.72-380, `handle_key`, `zone_action`, `render_static`) — das ist der Enum-Form geschuldet und für sich vertretbar. Konkrete Kleindubletten: Die `Log`- und `Help`-Arme in `handle_key` sind gespiegelte Kopien desselben Scroll-Musters (nur `j`/`k`-Richtung und Close-Keys anders, Z.484-514). Im Render laufen ~18 `render_*_kit` mit demselben 4-Zeilen-Gerüst `Modal::new(title).sizing(…).subtitle(…).render(ui, area)`. Analog klein: `refine/input.rs:232-243` sucht `subagent_id()` zweimal hintereinander für ein und denselben Enter-Guard.
**Vorher:** `Overlay::Log(off) => match key.code { Esc|'l'|'q' => Close, 'k'|Up => *off+=1, 'j'|Down => *off-=1, _ => None }` und `Overlay::Help(off) => match …` (Spiegelung)
**Nachher:** Helper `fn scroll_or_close(key, off: &mut u16, close: &[KeyCode]) -> Action` für beide Arme; `fn modal_frame(ui, area, title, sizing, subtitle) -> ModalFrame` für die Render-Gerüste. Kein Trait-Umbau (Risiko/Ertrag schlecht, die Kit-Fns sind schon der gemeinsame Pfad).
**Aufwand/Risiko:** M / Niedrig (Overlay-Tests in `app/tests/` decken die Pfade ab).

### 13. Toter Fehlertyp: `error.rs` hat null Aufrufer (anyhow/thiserror-Scheinmix)
`src/error.rs:1-19`, `src/lib.rs:20`.
**Befund:** `HonyaError` + `Result<T>` sind per `#[allow(dead_code)]` markiert und werden im ganzen Tree nicht benutzt (Grep über `src/`: nur die Definition selbst). Das ist der einzige thiserror-Derive-Kandidat im eigenen Code — weitere `thiserror`-Nutzungen existieren in `epub/mod.rs:35` und `llm/client.rs:52` (LlmError/EpubError, Fremdzonen), die Dependency `Cargo.toml:78` bleibt also, nur der tote Umbrella-Typ ist Ballast. Alles andere in der Zone geht über `anyhow::Result` — nach dem Löschen ist genau ein Fehlermodell sichtbar.
**Vorher:** `pub enum HonyaError { Epub, Llm, Io, Json, Other }` (ungenutzt)
**Nachher:** Datei + `pub mod error;` löschen (19+1 Zeilen, null Aufrufer).
**Aufwand/Risiko:** S / Niedrig (Reine Löschung, Kompilier-Check genügt).
**Stand `ai-guide/impl-all`:** umgesetzt — `src/error.rs` und die `mod error`-Deklaration sind entfernt; kein `HonyaError` mehr im Tree, die verbliebenen Doku-Verweise wurden bereinigt.

### 14. Headless: Exit-Wrapper ×3, Signal-Arme ×2, Event-Drains ×2
`src/headless.rs:296-304,410-427,500-511` (Wrapper), `:594-611` (SIGTERM/SIGINT), `:236-294,560-571` (Drains).
**Befund:** `run_headless`/`run_export_headless`/`run_import_headless` sind dreimal dasselbe `match … .await { Ok(()) => 0, Err(e) => { log; 1 } }`. Die beiden Signal-Arme in `run_until_done_or_signalled` sind bis auf den Log-Text identisch (inkl. `process::exit(130)` beim zweiten Signal). Und es gibt zwei Event-Drain-Tasks (`log_events` mit Summary, `log_import_events` ohne), die je ein Match über dieselbe `AppEvent`-Quelle sind.
**Vorher:** `async fn run_headless(...) -> i32 { match run_inner(…).await { Ok(()) => 0, Err(e) => { eprintln!(…); 1 } } }` ×3
**Nachher:** `async fn exit_code(fut: impl Future<Output = anyhow::Result<()>>) -> i32` einmal; Signalbehandlung als `on_signal(name, &mut stopped, ctl)`-Closure aus beiden Armen; ein Drain mit Handler-Closure (`log_events(rx, |ev| …)`) für beide Modi (Summary-Option als Parameter).
**Aufwand/Risiko:** S / Niedrig (Headless-Tests in derselben Datei).

### 15. Update-Downloads: Request-Plumbing doppelt, „Stream“ lädt alles in den RAM
`src/ops/update.rs:515-540`.
**Befund:** `download_to_file` und `download_text` duplizieren Client-Bau, User-Agent-Header, `send().error_for_status()` — nur der letzte Schritt (`bytes()` vs. `text()`) unterscheidet sich. Zusätzlich: `download_to_file` heißt „Stream a URL to a file“, lädt aber `.bytes()` komplett in den Speicher und schreibt dann einmalig (bei Release-Archiven unnötig, aber unschön dokumentiert/umgesetzt).
**Vorher:** 2× `let client = http_client(…)?; client.get(url).header(…).send().await?.error_for_status()?.bytes()/text().await?`
**Nachher:** Ein `async fn fetch(url, timeout) -> Response` (oder `fetch_bytes`/`fetch_text` als 2-Zeiler darauf); für die Datei `tokio::io::copy` über `bytes_stream()` → echtes Streaming, Doku und Code stimmen überein.
**Aufwand/Risiko:** S / Niedrig (Update-Pfad ist fail-closed; Checksumme bleibt der eigentliche Schutz, Netzwerkpfad nur Berührungspunkt).

## Nur berichtet (kein Cleanup-Vorschlag, Maßstab AGENT.md §2.3)

> Kanonisches §2.3-Inventar: `pipeline.md` §2.3-Inventar (Scan B, D1) — unten nur App-zonenlokale Befunde.

- **Terminal-Lifecycle (`src/main.rs:143-170`):** Panic-Hook stellt Terminal wieder her (Keyboard-Enhancement-Pop, Mouse-Capture aus, `ratatui::restore()`), danach läuft die normale Teardown-Sequenz erneut — doppelt, aber harmlos. Alle `execute!`-Fehler werden mit `let _ =` geschluckt (Z.156-169): schlägt `EnableMouseCapture`/`PushKeyboardEnhancementFlags` fehl, läuft die App still ohne dieses Feature weiter. Die `std::process::exit`-Aufrufe (Z.78, 82, 89, 102) stehen alle *vor* `ratatui::init()` (Z.155) und umgehen daher kein Terminal-Restore — korrekt. Echt offen: Die TUI hat keinen SIGTERM/SIGINT-Handler (Ctrl-C wird als Key mit Quit-Arming behandelt, `app/mod.rs:2697`); ein SIGTERM von außen lässt das Terminal im Raw-Modus zurück, während `headless.rs:576` Signale sauber in Stop übersetzt. [INFERENCE: übliches TUI-Risiko, kein akuter Defekt beobachtet.]
- **Mutex-über-await: kein Verstoß gefunden.** Heuristischer Scan (`.lock()` mit `.await` im selben Funktionsfenster) über alle 98 Zone-Dateien: 0 Treffer. Die drei `std::sync::Mutex`-Stellen sind sauber: Debug-Bus klont den Writer-Sender und droppt den Guard vor `try_send` (`debug_bus.rs:318-328`), `feed_mem`-Lock ist auf Push begrenzt (Z.309-314), Headless-Summary-`Mutex` wird nur in synchronen Abschnitten gehalten (`headless.rs:249-254,392`). Der Bus-Writer ist ein `std`-Thread mit `sync_channel` — per Design kein Async-Lock nötig.
- **§2.3 sonst:** `unwrap()`/`expect()` in prod ≈ 0 (Testzählung bereinigt); atomare Writes (`temp → write → rename`) in `install_launcher.rs:88-133` und `update.rs` eingehalten. Kein Handlungsbedarf.

## Vermessene Größen (§2.2-Kontext)

Größte Zone-Dateien (pure LOC ≈, ohne Kommentare/Leerzeilen, inkl. Tests in der Datei): `app/mod.rs` 3.830 · `app/overlay/mod.rs` 3.157 · `app/screens/translate.rs` 1.910 · `app/screens/project.rs` 1.790 · `app/screens/reader.rs` 1.782 · `app/screens/lexicon.rs` 1.724 · `app/overlay/state.rs` 1.712 · `app/overlay/render.rs` 1.438 · `ui/markdown.rs` 1.300 · `install_launcher.rs` 817 (davon ~770 Tests) · `ops/update.rs` 712. AGENT.md §2.2 akzeptiert `app/mod.rs` + `overlay/*` als `[MONOLITH]`; Finding 5 und die Overlay-Kandidaten in Finding 12 sind die konkreten Schnitte, die diese Liste abtragen, ohne die akzeptierte Struktur zu brechen.
