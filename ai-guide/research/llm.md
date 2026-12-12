# Research LLM-Code (`src/llm/**`, `src/model.rs`, `src/model/**`) — Cleanup-Potenzial

- **Scope:** `src/llm/**` (client + client/{retry,wire_flags,sse,client_set,openrouter,rate_limit,rate_source}, client/tests_wire + policy/replay, debug_log, providers/{google,mock}, structured, tool_loop, decisions, egress/{config,health,pool}) plus `src/model.rs` + `model/{project,models,settings,config,types,events}.rs`. Außerhalb nur für Aufrufer-Signaturen gelesen. Keine Produktionsänderung, kein Patch.
- **main-SHA (Basis):** `c7b3b82e5168b1b1e0b9a508076c2724a6cae6a8` (`main` in `Malte-Dzierzon/shoya`). Achtung: Der lokale Arbeitsbaum in `/home/xealom/Projects/shoya` hat uncommittete Änderungen an u. a. `llm/client.rs`/`llm/client/openrouter.rs` — alle Zeilenangaben hier sind gegen den Commit `c7b3b82`, nicht gegen jenen Dirty-Tree geprüft (stichprobenartig per `git show main:` verifiziert).
- **Methode:** `AGENT.md` §1–§3 gelesen; Zone lesend vermessen (`wc`/rein-LOC-Zählung), alle Hot-Path-Dateien vollständig gelesen, Pattern-Grep (`clone`, `scheduler_for`, `sleep`/`Retry-After`, `Mutex`/`timeout`, `Effort`). Kein `cargo` nötig/laufend (rein statisch). Ranking = Ersparnis × Risiko.
- **Dateigrößen (inkl. Tests):** `providers/google.rs` 876, `client/client_set.rs` 845, `client/openrouter.rs` 804, `structured.rs` 751 Zeilen. Nach Abzug der In-File-Tests liegt kein Prod-Code über der 700er-Grenze aus `AGENT.md` §2.2 — die Größe ist Test-/Facade-getrieben, kein Split-Befund an sich.

## Findings (nach Impact)

### 1. `send_once` vs. `send_stream_once` in OpenRouter fast deckungsgleich — inkl. doppelter Debug-Zeile
- **Wo:** `src/llm/client/openrouter.rs:204-335` vs. `:371-573`.
- **Befund:** Gate-Warten, 400-Minimal-Retry, 429-Behandlung (inkl. Body-Lesen vor Klassifikation), Fehlerklassifikation und der Transport-Fehler-Closure (4× wortgleich, `:216`, `:249`, `:391`, `:418`) sind kopiert statt geteilt; nur der Erfolgszweig (Body vs. SSE) differiert. Im Non-Stream-Pfad werden zudem zwei fast gleiche Debug-Zeilen ausgegeben (`:237-240` mit Message und `:241-244` ohne) — eine ist überflüssig. Jede Änderung der Klassifikation muss heute zweimal gepflegt werden (genau die Drift, die `RetryPolicy::drive` laut Kommentar in `retry.rs:141-147` schon einmal beseitigt hat).
- **Vorher/Nachher:**
  ```rust
  // Vorher: 2× (Gate, 400-Retry, 429, Fehlerzweig, Transport-Closure)
  async fn send_once(...) { /* 130 Zeilen */ }
  async fn send_stream_once(...) { /* 200 Zeilen, ~110 dupliziert */ }

  // Nachher: ein Skeleton, nur der Success-Zweig ist transport-spezifisch
  async fn roundtrip(&self, http: &Client, req: &ChatRequest, minimal_ok: bool)
      -> Result<RoundtripOutcome> { /* Gate + 400 + 429 + Api-Fehler einmal */ }
  async fn send_once(...) { match self.roundtrip(&self.http, req, true).await? { ... } }
  ```
- **Aufwand/Risiko:** M / M. Wire-Verhalten (400-Minimal-Retry, 429-vor-Body) muss bitgenau erhalten bleiben; `tests_wire/policy.rs` + `replay.rs` decken die Pfade ab.

### 2. Status-Klassifikation existiert 3× — und Google weicht ab (kein Debug, keine Egress-Health, kein Stream-Watchdog)
- **Wo:** `src/llm/client/openrouter.rs:262-289` (×2), `src/llm/providers/google.rs:42-56` und `:80-93`, `src/llm/decisions.rs:359-370`.
- **Befund:** OpenRouter (2×), Google (2×) und Decisions klassifizieren 429/Fehlerstatus jeweils selbst. Google ist dabei die ärmere Kopie: kein `WireCtx`/Debug-Log, kein `note_health` an der Egress-Pool-Health, kein Minimal-Payload-Retry nach 400, Fehlertexte per `resp.text().await.unwrap_or_default()` (Decode-Fehler werden still zu `""`), und der Stream-Loop (`google.rs:99-105`) hat **gar keinen** Idle-/First-Token-Watchdog — ein stiller Stream hängt bis zum Client-Total-Timeout (der Non-Stream-Client hat `cfg.timeout`, `:30`). Decisions fehlt der zentrale Scheduler-Gate ganz (nur `parse_retry_after`).
- **Vorher/Nachher:**
  ```rust
  // Vorher: pro Transport 429-Zweig + Fehlerzweig von Hand
  if status == TOO_MANY_REQUESTS { let ra = parse_retry_after(&resp); /* … */ }

  // Nachher: eine Klassifikation, Transport liefert nur Body/Headers
  enum Classified { Ok(Response), RateLimited(LlmError), Api(LlmError) }
  fn classify(status: StatusCode, headers: &HeaderMap, body: &[u8], ctx: &WireCtx) -> Classified
  ```
- **Aufwand/Risiko:** L / M. Zentrale Stelle für Gate-Feeding + Debug-Log; Google muss dabei bewusst „nachgerüstet" (Watchdog/Health) oder die Abweichung kommentiert werden.
- **Report-only (§2.3):** Googles fehlender Stream-Watchdog ist kein Cleanup, sondern ein Timeout-Befund — siehe Report-Abschnitt unten.

### 3. Tiefe Clones und Doppel-Serialisierung pro Request-Versuch
- **Wo:** `src/llm/client/openrouter.rs:27-35` (`wire_payload`), `:41-61` (`minimal_payload`), `:380-381` (Stream-Clone), `:609-614` (`request_builder_with`).
- **Befund:** Für jeden Versuch wird (a) der komplette `ChatRequest` tief geklont, nur um `service_tier` zu setzen (`wire_payload`), (b) beim Streamen erneut tief geklont, nur um `stream = Some(true)` zu setzen (`:380`), und (c) das Ergebnis als `serde_json::Value` gebaut, das reqwest dann ein zweites Mal serialisiert (`.json(&payload)`). `minimal_payload` serialisiert `messages` separat in ein `Map` und danach die ganze `Value` noch einmal. Bei jedem Chunk-Versuch (inkl. Retries) sind das 1–2 Deep-Clones von Messages/Tools/Schemata plus eine doppelte Serialisierung.
- **Vorher/Nachher:**
  ```rust
  // Vorher
  let mut req = req.clone(); req.service_tier = tier;
  builder.json(&serde_json::to_value(&req).unwrap_or(Value::Null))

  // Nachher: einmal serialisieren, Tier in die Map stempeln; Stream-Flag als Parameter wie bei Google
  let mut v = serde_json::to_value(req)?;
  if let (Some(t), None) = (tier, req.service_tier) { v["service_tier"] = json!(t); }
  builder.json(&v)
  // send_stream_once: request_builder(http, req, stream=true) statt req.clone()
  ```
- **Aufwand/Risiko:** S–M / L. Nebenbei entfallen die `unwrap_or(Value::Null)`-Stellen (`:32`, `:34`, `:49`), die einen Serialisierungsfehler still als Body `null` senden würden (widerspricht „clean Result propagation", `AGENT.md` §2.3) — `?` mit `LlmError` genügt, der Struct ist praktisch infallibel serialisierbar.

### 4. SSE-Linienpuffer ist quadratisch im Chunk (sofortiges `drain` pro Zeile)
- **Wo:** `src/llm/client/openrouter.rs:547-550`; `src/llm/providers/google.rs:101-104`.
- **Befund:** Pro ankommendem Chunk wird ab Pufferbeginn nach `\n` gesucht und bis zur Zeile gedraint (`line_buf.drain(..=pos)` verschiebt bei jeder Zeile den Rest); Google sammelt die Zeile zusätzlich in einen neuen `Vec<u8>` (`collect()`). Bei einem Chunk mit vielen SSE-Zeilen (Tool-Argument-Deltas, lange Kapitel) ist das O(n²) im Chunk plus ein Alloc pro Zeile bei Google.
- **Vorher/Nachher:**
  ```rust
  // Vorher
  while let Some(pos) = line_buf.iter().position(|b| *b == b'\n') {
      handle_sse_line(&line_buf[..=pos], …)?;
      line_buf.drain(..=pos);
  }

  // Nachher: Cursor über dem Puffer, ein Drain am Chunk-Ende
  let mut start = 0;
  while let Some(rel) = line_buf[start..].iter().position(|b| *b == b'\n') {
      let end = start + rel + 1;
      handle_sse_line(&line_buf[start..end], …)?;
      start = end;
  }
  line_buf.drain(..start);
  ```
- **Aufwand/Risiko:** S / L. Reine Puffer-Mechanik, kein Wire-Verhalten; gut per Unit-Test auf `handle_sse_line`-Sequenz prüfbar.

### 5. `scheduler_key()` allokiert pro Aufruf einen `String` — im Hot Path mehrfach
- **Wo:** `src/llm/client.rs:427-429` (Trait-Default `format!("anon:{:p}", …)`), `src/llm/client/openrouter.rs:633-635` und `src/llm/providers/google.rs:130-132` (`base_url.clone()`), `src/llm/providers/mock.rs:68-73` (`format!("mock:{:p}", …)` pro Aufruf).
- **Befund:** Jeder Aufruf allokiert. Aufgerufen wird pro Guard-Acquire (`rate_limit.rs:236`, `:244`), pro Pool-Routing (`egress/pool.rs:251`) und in `FailoverClient::lane_targets` pro Lane und Chat-Call (`client_set.rs:50-58`, inkl. `Vec<Arc>`-Allokation pro Failover-Call). Die Keys sind unveränderlich (Base-URL bzw. Pointer bei Konstruktion) — sie gehören einmalig in ein Feld statt pro Aufruf neu gebaut zu werden. Der Trait-Default mit `format!` ist zudem der einzige Aufrufer, der gar keinen gespeicherten Key haben kann.
- **Vorher/Nachher:**
  ```rust
  // Vorher
  fn scheduler_key(&self) -> String { self.cfg.base_url.clone() }          // alloc pro Call
  fn scheduler_key(&self) -> String { format!("mock:{:p}", self as *const Self) }

  // Nachher (ohne Trait-Bruch): Key in new() einmal berechnen und speichern
  pub struct OpenRouterClient { /* … */ scheduler_key: String }
  fn scheduler_key(&self) -> String { self.scheduler_key.clone() }       // oder -> &str, s. u.
  // Mock: `key: String` im Konstruktor aus dem Pointer ableiten.
  ```
- **Aufwand/Risiko:** S / L (Feld-Variante). Die sauberere `-> &str`-Signatur wäre ein Trait-Bruch (alle Impls inkl. `DebugClient` außerhalb der Zone, plus Test-Helfer) — als M/L-Risiko separat zu entscheiden; die Feld-Variante allein halbiert die Allokationen nicht, beseitigt aber die `format!`-Kosten im Default/Mock. Ehrliche Grenze: ohne Signaturwechsel bleibt ein `String`-Clone pro Call.

### 6. Die 60-s-Hold-Decke ist fünfmal definiert
- **Wo:** `src/llm/client/retry.rs:37` (`NETWORK_HOLD_MAX: Duration`), `src/llm/client/rate_limit.rs:29` (`SCHEDULER_HOLD_MAX_SECS: u64`, pub), `src/llm/egress/health.rs:6` (privat, gleicher Name), `src/llm/egress/config.rs:12` (privat, gleicher Name), `src/llm/client/openrouter.rs:21` (`EGRESS_HOLD_CAP: Duration`).
- **Befund:** Fünf Konstanten, ein Wert (60 s), teils `Duration`, teils `u64`, teils privat dupliziert (`SCHEDULER_HOLD_MAX_SECS` existiert 3× unter diesem Namen, nur eine davon `pub`). Ändert jemand die Decke an einer Stelle, driften Scheduler, Egress-Health, Egress-Config und Transport-Health still auseinander — genau die Art Doppelpflege, die das Kommentar in `openrouter.rs:19-21` („mirrors the central scheduler ceiling") als Risiko benennt, ohne es zu beseitigen.
- **Vorher/Nachher:**
  ```rust
  // retry.rs — die eine Definition
  pub const HOLD_MAX: Duration = Duration::from_secs(60);
  // rate_limit.rs / health.rs / config.rs: use crate::llm::client::retry::HOLD_MAX_SECS;
  // openrouter.rs: EGRESS_HOLD_CAP streichen, HOLD_MAX direkt nutzen.
  ```
- **Aufwand/Risiko:** S / L. Rein mechanisch; Sichtbarkeiten (`pub` in `rate_limit`, privat anderswo) verraten, dass die Streuung historisch gewachsen ist.

### 7. Drei Hold-Gates mit überlappender Semantik; `last_retry_after` verfällt nie
- **Wo:** `src/llm/client/rate_limit.rs:52` (`not_until: tokio::Mutex<Instant>`), `src/llm/egress/health.rs:10` (`cool_until: tokio::Mutex<Instant>`), `src/llm/egress/pool.rs:194-202` (Cooldown-`Duration` pro Slot).
- **Befund:** Scheduler-Gate, Egress-Health-Cool_until und Pool-Cooldown sind drei Mechanismen für „nicht vor Zeitpunkt X versuchen", mit leicht unterschiedlicher Semantik (Scheduler: `try_lock`-Bump + Schleifen-Wait in `wait_retry_gate`; Health: `try_lock`-Set, schweigend verworfen wenn gesperrt, `health.rs:66-71`). Beide führen zudem ein `last_retry_after` per `fetch_max` (Rate-Limit `:89-90`, Health `:34`), das durch einen Erfolg nie zurückgesetzt wird — `pressure_delay_ms_capped` (`rate_limit.rs:221-232`) liefert damit für den Rest des Prozesses das Maximum aller jemals gesehenen Hints, auch nach Stunden gesunder Läufe. Das ist ein Semantik-Bug-Kandidat, kein reiner Stilpunkt.
- **Vorher/Nachher:**
  ```rust
  // Ein geteilter Gate-Typ (Atomics statt Mutex<Instant> genügt: Deadline als AtomicU64 Unix-Millis)
  struct HoldGate { until_ms: AtomicU64, last_hint: AtomicU64 }
  impl HoldGate { fn bump(&self, secs: u64); fn wait(&self) -> Duration; fn clear_on_success(&self); }
  // Scheduler und EndpointHealth halten je einen HoldGate; Pool nutzt denselben Duty.
  ```
- **Aufwand/Risiko:** M / M. Berührt Timing-Semantik aller Transports; braucht die bestehenden Rate-Limit-Tests (`rate_limit.rs:249+`, `tests_wire/policy.rs`) als Guard.

### 8. `RetryPolicy::drive_bounded` wird aufgerufen, existiert auf `main` aber nicht
- **Wo:** Aufruf `src/llm/decisions.rs:390-392`; Definition fehlt in `src/llm/client/retry.rs:148-204` (nur `drive`/`drive_while`). Verifiziert per `git show main:src/llm/client/retry.rs` (kein Treffer) gegen `git show main:src/llm/decisions.rs:391`.
- **Befund:** `DecisionsClient::decide` setzt eine harte Zwei-Send-Grenze inkl. Holds (`MAX_SEND_ATTEMPTS`, `decisions.rs:28-34`, Kommentar „holds included") über eine Methode, die es auf dem Basis-Commit nicht gibt — der Baum kompiliert so nicht (die uncommitteten Änderungen im lokalen `shoya`-Checkout fügen sie offenbar lokal hinzu; das ist nicht Teil von `main`). Inhaltlich ist die Lücke echt: `drive_while` (`retry.rs:161-204`) zählt Sends und Infra-Holds getrennt und kann 12 Holds à bis 60 s — für den Chat-Pfad gewollt, für Decisions explizit nicht. Es braucht eine Policy-Form, die Sends+Holds gemeinsam budgetiert, statt zwei Fahrer mit unterschiedlicher Zählung.
- **Vorher/Nachher:**
  ```rust
  // drive_while um ein Budget-Feld erweitern statt Parallel-Methode:
  pub async fn drive_bounded<'a, T>(…, max_sends_incl_holds: u32) -> Result<T> {
      // zählt jeden send_once-Versuch (inkl. Hold-Wiederholung) gegen ein Budget
  }
  // oder: RetryPolicy { max_total_sends: Option<u32> } als Parameter von drive_while.
  ```
- **Aufwand/Risiko:** M / M. Zuerst klären, ob die lokale (uncommittete) Fassung als Vorlage taugt; Zähl-Semantik per Test pinnen (Hold darf kein Gratis-Send sein).

### 9. `structured.rs`: zwei fast identische Fahrer + Payload-Clone pro Attempt
- **Wo:** `src/llm/structured.rs:34-70` (`chat_structured`) vs. `:78-143` (`chat_structured_stream_fields`); Payload `:340-350`.
- **Befund:** Request-Vorbereitung (Schema-Setzen, `tool_choice = None`, `:42-49` vs. `:91-98`), Attempt-Loop, `EmptyChoices`-Check, `decode_structured` und `last_err`-Führung sind kopiert; differiert wird nur im Transport (chat vs. chat_stream mit Feld-Streams). `structured_payload` klont den Content-String (`:341`, `.clone().unwrap_or_default()`), obwohl `resp` owned ist, und jeder Attempt klont `finish_reason` (`:57`, `:130`), obwohl er nur im Fehlerpfad gebraucht wird — `decode_structured` nimmt ihn per Wert entgegen.
- **Vorher/Nachher:**
  ```rust
  // Vorbereitung + Attempt-Rumpf einmal, Transport als Closure
  fn prepare(req: &mut ChatRequest, schema_name: &'static str, schema: Value) { … }
  async fn attempts<T>(mut call: impl FnMut() -> Fut<Result<(T, Usage)>>, retries: usize) -> Result<(T, Usage)>
  // structured_payload(msg) -> Cow<str> oder owned Message hereinnehmen;
  // finish_reason erst im Err-Zweig aus decode_structured-Fehler ziehen (Option<&str>).
  ```
- **Aufwand/Risiko:** M / L. `structured.rs` ist mit 751 Zeilen (inkl. Feld-Stream-Parser + Tests) die zweitgrößte Zone-Datei; Zusammenlegung senkt das Risiko, Schema-/Retry-Fixes nur halb zu landen.

### 10. `tool_loop`: Tool-Calls werden zweimal geklont, obwohl die Response owned ist
- **Wo:** `src/llm/tool_loop.rs:51-70`.
- **Befund:** `let tool_calls = choice.message.tool_calls.clone().unwrap_or_default()` (`:52`) klont die Vec samt Argument-Strings, danach wird sie für die Assistant-Nachricht erneut geklont (`Some(tool_calls.clone())`, `:67`), plus `content.clone()` (`:66`) — obwohl `resp` owned vorliegt und der Choice per `into_iter()` konsumiert werden könnte. Executor-Fehler landen als `json!({..}).to_string()` im Tool-Result (`:76-80`), was beim Fehlerpfad pro Call einen String baut (klein, aber der einzige `anyhow`-Pfad der Zone, s. Report).
- **Vorher/Nachher:**
  ```rust
  // Vorher: resp.choices.first() (borrow) + 2 Clones
  let choice = resp.choices.first().ok_or(EmptyChoices)?;
  let tool_calls = choice.message.tool_calls.clone().unwrap_or_default();
  req.messages.push(Message { content: choice.message.content.clone(), tool_calls: Some(tool_calls.clone()), … });

  // Nachher: Choice konsumieren, einen Clone sparen
  let mut choices = resp.choices; let choice = choices.into_iter().next().ok_or(EmptyChoices)?;
  let ResponseMessage { content, tool_calls, .. } = choice.message;
  ```
- **Aufwand/Risiko:** S / L. Reine Ownership-Umstellung; `ToolLoopOutcome.response` bleibt unberührt (der Early-Return-Zweig bei leeren Tool-Calls braucht `resp` weiterhin — dort per `is_empty`-Check vor dem Destructure entscheiden).

### 11. Debug-Log (`src/llm/debug_log.rs` — Wire-Log, nicht `src/debug_writer.rs`): Formatierung und Secret-String entstehen auch wenn das Logging aus ist
- **Wo:** `src/llm/debug_log.rs:18-22` (`enabled()`), `:63-74` (`headers_summary`), `:128-144` (eager `format!`); `src/llm/client/openrouter.rs:716-747` (`WireCtx::log_request`, Bearer-String `:737`).
- **Befund:** `append()` prüft `enabled()` erst innen (`debug_log.rs:112`) — `log_request`/`log_head`/`log_body_fault` bauen vorher aber schon `headers_summary`-Strings (Vec<String> + `format!` pro Header) und `WireCtx` baut pro Request eine `HeaderMap` inklusive `format!("Bearer {}", cfg.api_key)` (`openrouter.rs:737`), die dann maskiert wird. Mit `HONYA_DEBUG=0` ist das alles umsonst; auch mit Logging an wird das Secret als String materialisiert, nur um es anschließend zu maskieren. `enabled()` selbst macht pro Log-Zeile einen `env::var`-Lookup (mehrere Zeilen pro Request).
- **Vorher/Nachher:**
  ```rust
  // enabled() einmal cachen
  pub fn enabled() -> bool {
      static ON: OnceLock<bool> = OnceLock::new();
      *ON.get_or_init(|| env::var("HONYA_DEBUG").map(|v| v != "0").unwrap_or(true))
  }
  // log_request/log_head: Früh-Return statt format!-Argument (Guard vor dem Bauen)
  if !enabled() { return; }
  // WireCtx: maskiertes Authorization-Paar direkt aus cfg ableiten statt Bearer-Header zu bauen.
  ```
- **Aufwand/Risiko:** S / L. Achtung Semantik: `enabled()` liest heute pro Aufruf die Env — Tests, die `HONYA_DEBUG` zur Laufzeit setzen, würden mit Cache nicht mehr greifen (Sandbox-Pfad-Vertrag in `AGENT.md` §3 bleibt unberührt, wenn der Cache test-seitig ignoriert wird; zu entscheiden).

### 12. 429-Parsing parst denselben Body zweimal und allokiert eine Lowercase-Kopie
- **Wo:** `src/llm/client/rate_source.rs:70-98` (`parse_limit_source`/`classify_marker`), `:109-111` + `:133-151` (`parse_reset`/`body_reset_secs`); Aufrufpaar `src/llm/client/openrouter.rs:183-184`.
- **Befund:** `note_429` ruft nacheinander `parse_limit_source(raw)` und `parse_reset(headers, raw)` — Ersteres parst den Body komplett als `serde_json::Value` (`:71`) und legt danach eine `to_ascii_lowercase()`-Kopie des ganzen Bodys an (`:90`, was dem Modul-Kommentar „allocation-light" widerspricht); Letzteres parst denselben Body noch einmal (`:134`). Ein Pass, der `(LimitSource, Option<u64>)` gemeinsam liefert, halbiert Parse- und Alloc-Kosten des 429-Pfads. Zusätzlich enthält die Datei einen handgeschriebenen IMF-fixdate-Parser (`:202-245`, ~44 Zeilen Datumsarithmetik); `chrono` ist bereits Dependency (siehe `model/types.rs:5`) und kann RFC2822-Daten parsen — die Handversion müsste nur noch die Gate-Fälle (Sekunden-`60`, ungültige Felder) abbilden.
- **Vorher/Nachher:**
  ```rust
  // Einmal parsen, beides herauslesen; Substring-Scan ohne Lowercase-Kopie
  pub fn parse_429(headers: &HeaderMap, body: &str) -> (LimitSource, Option<u64>) { … }
  fn contains_ci(haystack: &str, needle: &str) -> bool { // ascii-insensitiv auf Bytes
      haystack.as_bytes().windows(needle.len()).any(|w| w.eq_ignore_ascii_case(needle.as_bytes()))
  }
  ```
- **Aufwand/Risiko:** M / L–M. Die Zeit-Parser-Tests in `rate_source.rs:284+` pinnen Epoch-/HTTP-Date-Verhalten; `chrono`-Ersatz ist der riskante Teil (RFC2822 akzeptiert mehr Formen als IMF-fixdate) — getrennt von der Doppel-Parse-Behebung angehen.

### 13. `Effort::Off` existiert nicht — der Google-Pfad macht aus `Option<Effort>` einen String-Roundtrip
- **Wo:** `src/model/models.rs:61-71` (Enumma ohne `Off`), `:134-138` (`reasoning_param`); `src/llm/providers/google.rs:308-330` (`generation_config`/`google_thinking_level`).
- **Befund:** „Off" ist überall `None` (`Effort::label(None) == "Off"`, `models.rs:85-90`) — das ist konsistent und kein Sonderpfad-Befund; einen `Effort::Off`-Varianten-Pfad gibt es nicht zu vereinfachen. Unsauber ist nur die Google-Seite: Der Effort wird als `{"effort": "high"}` in `ChatRequest.reasoning: Option<Value>` serialisiert (`models.rs:137`), und Google liest ihn per `reasoning.get("effort").and_then(Value::as_str)` zurück (`google.rs:311-313`) und matcht dann dieselbe String-Domain zum zweiten Mal (`google_thinking_level`, `:321-330`, inkl. `xhigh → high`-Sonderregel). Die Domain „minimal/low/medium/high/xhigh" ist damit an zwei Orten definiert.
- **Vorher/Nachher:**
  ```rust
  // Domain einmal im Enum-Typ bündeln (google.rs matcht dann auf dem Typ statt auf Strings)
  impl Effort {
      pub fn google_thinking_level(self) -> &'static str {
          match self { Effort::Xhigh => "high", e => e.as_str() }
      }
  }
  // generation_config: Reasoning-Value via serde in Option<Effort> zurücklesen
  //   .and_then(|v| serde_json::from_value::<Effort>(v.clone()).ok())
  //   .map(Effort::google_thinking_level)
  ```
- **Aufwand/Risiko:** S / L. Kein Wire-Change; die `xhigh→high`-Regel wandert nur an den Definitionsort (Modell-Enum in `model/`, Zone).
- **Report-only:** Kein `Effort::Off`-Sonderpfad-Befund — `None` bedeutet durchgängig „kein `reasoning`-Feld" (OpenRouter-Kommentar `openrouter.rs:23-26` bestätigt: kein `"none"`-Platzhalter). Nicht „fixen".

### 14. Cycle-Tabellen in `model/` sind von Hand ausgeschriebene Nachbarschafts-Matches
- **Wo:** `src/model/models.rs:35-48` (`Provider::cycled`, 10 Arme), `src/model/settings.rs:29-43`, `:60-79`, `:92-108` (drei weitere 4–6-armige `cycled`), `src/model/models.rs:93-102` (`Effort::cycled`).
- **Befund:** Vier Enums schreiben Forward/Backward-Nachbarschaft von Hand; ein neuer Provider/Effort muss an der Match-Stelle, am Label-Match und ggf. an der Default-Model-Stelle (`models.rs:50-58`) synchron geändert werden. Das Muster „`const ALL: &[Self]` + Position" existiert in derselben Zone bereits (`SystemOneFeature::ALL`, `settings.rs:130-136`) — die anderen Enums nutzen es nicht.
- **Vorher/Nachher:**
  ```rust
  // Vorher: 10-armiges Match (Provider::cycled), je Enum ein eigenes.
  // Nachher: eine Tabelle pro Enum + ein generischer Helper
  impl Provider { pub const ALL: [Self; 5] = [Self::OpenRouter, /* … */]; }
  fn cycle<E: PartialEq + Copy>(all: &[E], v: E, forward: bool) -> E {
      let i = all.iter().position(|e| *e == v).unwrap_or(0);
      all[(i + all.len() + if forward { 1 } else { all.len() - 1 }) % all.len()]
  }
  ```
- **Aufwand/Risiko:** S / L (für `Effort`/`Provider`); bei `ReviewMode`/`OrchestratorMode`/`ReviewGateMode` gleich mit. Nebeneffekt: `label()`-Matches (`settings.rs:21-27` u. a.) bleiben nötig (serde-Namen) — kein Gewinn dort.

### 15. Kleine Literal-Duplikate: `AppConfig::default` und `SystemOneHandle::state_fits` (`src/model/config.rs` — ≠ `src/config.rs` in app #7, Scan B D4)
- **Wo:** `src/model/config.rs:208-270` (`default_*`-Funktionen) vs. `:272-317` (`impl Default`, teils Literal-Wiederholung: `max_attempts: 2`, `chunk_target_tokens: 2500`, `chunk_hard_cap_tokens: 3400`, `continuity_sentences: 3`); `src/llm/decisions.rs:268-270` (`state_fits`), `:292-315` (`ask`).
- **Befund:** Die serde-Defaults und `AppConfig::default()` sind zwei Wahrheiten für dieselben Zahlen (die `default_*`-Fns werden in `Default` nur teilweise gerufen) — driftet eine Zahl, lädt eine alte Config anders als eine frische. `state_fits` serialisiert den kompletten State zu einem String und zählt dann `chars()` (`decisions.rs:269`) — Allokation in voller State-Größe pro Judgement-Aufruf, obwohl `ask` den State danach ohnehin serialisiert sendet; `ask` klont außerdem `config.model` zweimal (`:295`, `:304`) und ruft `usage.to_usage()` zweimal (`:310`, `:313`).
- **Vorher/Nachher:**
  ```rust
  // Default: ausschließlich die default_*-Fns rufen (keine Literale im impl Default)
  Self { max_attempts: default_max_attempts(), chunk_target_tokens: default_chunk_target_tokens(), … }
  // state_fits ohne Allokation: rekursiv über Value zählen (String-Längen summieren) oder
  // serde_json::to_string einmal in ask() und für Request + Zählung wiederverwenden.
  let usage = resp.usage.to_usage(); call.finish(Some(&usage), None); … usage
  ```
- **Aufwand/Risiko:** S / L. Bei `state_fits` Semantik pinnen: „≤24000 Zeichen" (Chars, nicht Bytes) — CJK-relevant, Tests in `decisions.rs` vorhanden.

## Report-only (§2.3 Crash-Safety/Async, §2.4 Secrets) — keine Fixes vorgeschlagen

> Kanonisches §2.3-Inventar: `pipeline.md` §2.3-Inventar (Scan B, D1) — unten nur LLM-zonenlokale Befunde.

- **Timeouts:** OpenRouter-Stream: korrekt kein Total-Timeout, dafür Idle-/First-Token-Watchdog (`openrouter.rs:494-499`). **Google-Stream hat keinen Watchdog** (`google.rs:95-112`) — stiller Stream hängt bis zum reqwest-Timeout des Non-Stream-Clients; das ist der einzige echte Timeout-Befund. Decisions: `DECISIONS_TIMEOUT` 15 s (`decisions.rs:38`, gesetzt in `client_set.rs:467`).
- **Mutex über `.await`:** Kein Befund in der Zone. `ProviderScheduler::wait_retry_gate` gibt den Lock vor dem `sleep` frei (`rate_limit.rs:129-135`), `registry()`-Lock wird nie über Await gehalten (`:207-215`). `EndpointHealth::cool_until` und Scheduler-`not_until` nutzen `try_lock` in Sync-Pfaden (`health.rs:66-71`, `rate_limit.rs:93-98`) — kein Await unter Lock, aber der Bump bzw. das stille Verwerfen bei gesperrtem Mutex ist still (s. Finding 7). `DeltaSink` ist ein `std::sync::Mutex` um den Callback, der pro Delta synchron gelockt wird (`sse.rs:18-42`) — dokumentiert „never held across an await", der Callback ist sync `FnMut`, kein Await darunter. Egress-`RwLock` nur für Pointer-Clone/Swap (`pool.rs:260-287`).
- **Secrets:** `ClientConfig` (`client.rs:323-352`) und `AppConfig` (`model/config.rs:28`, sieben Key-Felder `:103-130`) leiten beide `Debug` ab — ein `{:?}`-Log eines Configs würde Klartext-Keys ausgeben; in der Zone selbst kein solcher Log gefunden (Wire-Log maskiert via `mask_authorization`, `debug_log.rs:29-47`, inkl. Letzte-4-Zeichen per Design). `WireCtx::log_request` materialisiert den Bearer-String pro Request (Finding 11). Config-Datei `0600` und `debug.log` 0600 sind dokumentiert (`AGENT.md` §3) und in `append_to` gesetzt (`debug_log.rs:102-106`). Kein Secret im Code gefunden.
- **Crash-Safety-Einzelfund (§2.3):** `debug_log::snippet` schneidet mit `&text[..text.len().min(2048)]` (`debug_log.rs:50-61`) — trifft die Byte-Grenze 2048 einen mehrbyte-digen UTF-8-Char (Thai/Japanisch im Body-Tail ist der Normalfall), panict der Fehlerpfad genau dort, wo er diagnostizieren soll. Nur Befund, Fix gehört in einen Safety-Change (z. B. `floor_char_boundary`-Muster wie `openrouter.rs:75-81`).

## Was bewusst NICHT als Finding zählt

- `Effort::Off` existiert nicht; `Option<Effort>`/`None` = kein `reasoning`-Feld ist durchgängig konsistent (Finding 13).
- `anyhow` nur an der `ToolExecutor`-Grenze (`tool_loop.rs:12-19`), sonst `thiserror::LlmError` durchgängig (`client.rs:52-135`) — die Grenze ist vertretbar; allenfalls zu dokumentieren, kein Umbau-Befund. (Fehlermodell kanonisch: `app.md` #13, Scan B D2.)
- Facade-Aufteilung selbst (`client.rs` 461 Zeilen, `llm/mod.rs` 511 inkl. Tests) ist schlank; die `pub use`-Re-Exports (`client.rs:17-45`) mit einem toten `#[allow(unused_imports)]` (`:24-25`, `ProviderGuard`/`ProviderScheduler`) sind Kosmetik — ggf. mit Finding 6/7 mitbereinigen.
- `Provider::label`/`Effort::as_str` und die `cycled`-Matches verdoppeln die serde-Namen; ohne neue Abhängigkeit (`strum` o. ä.) ist die Tabelle in Finding 14 der pragmatische Schritt.
