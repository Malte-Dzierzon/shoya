# Plan `src/llm/` + `src/model/` + `src/config.rs` + `src/debug/` (Item 62, Phase 1)

Nur Plan, kein Code. Basis: `9db7d70` (`merge: pipeline simplification R1+R2+R10+R5+R8+R9+R3 (item 61)`),
Branch `Malte-Dzierzon/plan-llm-model`. Haupt-Checkout `/home/xealom/Projects/shoya`.

## 0. Methode, Zählung, Belegdisziplin

- **pure LOC** = Zeilen ohne Leerzeilen, Kommentare und Test-Code. Zählung per Skript über
  alle `.rs`-Dateien: Block-/Zeilenkommentare entfernt, `#[cfg(test)]`- bzw. `#[test]`-attributierte
  Items (inkl. `mod tests`) übersprungen. Zahlen sind auf ±wenige Zeilen genau; sie dienen dem
  Größenvergleich, nicht der Buchhaltung.
- Aufrufer-Zahlen per Volltext-Suche über `src/` (alle `.rs`), Treffer inkl. Import- und
  Re-Export-Zeilen; ich nenne nur Stellen, die ich selbst gezählt habe.
- Bereichsgrenze dieses Plans: `src/llm/**`, `src/model/**`, `src/config.rs`, `src/debug/**`,
  `src/model.rs`. `agents/`, `app/`, `workspace/` usw. werden nur als Nutzer gelesen, nie geplant.
- Fremde Entwürfe (agents-Plan) sind als solche zitiert: `/home/xealom/orca/workspaces/shoya/plan-agents/docs/plan/agents.md`.

## 1. Ist-Zustand je Modul

### 1.1 Größentabelle (pure LOC, Produktion)

| Datei | pure | Zeilen | Zweck |
|---|---:|---:|---|
| `llm/mod.rs` | 381 | 600 | OpenAI-kompatible Wire-Structs (`ChatRequest`, `Message`, `Usage`, `ResponseFormat` …) |
| `llm/client.rs` | 406 | 462 | Facade: `LlmError`, `Result`, `ClientConfig`, `LlmClient`, Re-Exports |
| `llm/client/client_set.rs` | 381 | 799 | `ClientSet`: Provider→Client, `FailoverClient`, `system_one_from_config` |
| `llm/client/openrouter.rs` | 728 | 781 | OpenRouter/Tokenrouter/OpenCodeGo/Cloudflare-Transport (Payload, 429, SSE, Debug-Log) |
| `llm/client/rate_limit.rs` | 252 | 398 | zentraler `ProviderScheduler`: Gate, Lane-Priorität, In-Flight-Cap |
| `llm/client/rate_source.rs` | 288 | 489 | 429-`limit_source`-Klassifikation, `parse_reset`, `route_for` |
| `llm/client/retry.rs` | 233 | 339 | `RetryPolicy`, `drive`/`drive_while`, Backoff/Jitter, Hold-Deckel |
| `llm/client/sse.rs` | 309 | 452 | SSE-Parsing/Delta-Zustellung für den Chat-Stream |
| `llm/client/wire_flags.rs` | 80 | 175 | Provider-Base-URLs, Session-Header, Zen-Go-Session-Ids |
| `llm/egress/config.rs` | 69 | 124 | `EgressConfig`/`EgressStrategy` (Proxies, Cooldown) |
| `llm/egress/health.rs` | 98 | 155 | per-Endpoint Health (429/5xx/Stalls, Cooldown) |
| `llm/egress/pool.rs` | 273 | 465 | `EgressPool`, globale Registry, `route_client`, `install_pool`, `FailureKind` |
| `llm/egress/mod.rs` | 7 | 8 | Re-Exports |
| `llm/providers/google.rs` | 604 | 881 | Google-Gemini-Interactions-Transport (eigener Body-/SSE-Mapper) |
| `llm/providers/mock.rs` | 130 | 141 | test-only Canned-Response-Client (`cfg(test)`) |
| `llm/providers.rs` | 3 | 6 | Modul-Facade |
| `llm/models.rs` | 700 | 1006 | Provider-`/models`-Fetch, Datei-Cache (`~/.cache/honya/models-<provider>.json`), Picker-API |
| `llm/structured.rs` | 496 | 755 | striktes `json_schema`-Chat, Fence-Stripping, Retry, Schemas |
| `llm/tool_loop.rs` | 96 | 217 | generischer Tool-Call-Treiber (`run_tool_loop`, `ToolExecutor`) |
| `llm/decisions.rs` | 405 | 727 | System-One-Transport (OpenRouter-TypeSafe-Wire), `SystemOneHandle`, `DecisionsBackend` |
| `llm/translation_memory.rs` | 738 | 1242 | TM v2: Key, Fuzzy-Suggest, Datei/Journal, Registry, Stats |
| `llm/metering.rs` | 157 | 263 | Präfix-Fingerprint + `CacheMeter` (Korrelat zu `usage.cached_tokens`) |
| `llm/debug_log.rs` | 180 | 229 | Wire-Debug-Log nach `<config>/debug.log` (0600, 5 MiB Rotation) |
| `llm/failover_state.rs` | 31 | 68 | liest `failover_state.json` des ops-Rotators (Readout im Translate-Screen) |
| `debug/bus.rs` | 626 | 791 | Recorder/Records/Snapshot des Debug-Bus |
| `debug/calls.rs` | 159 | 264 | RAII-Guards + `DebugClient`-Dekorator um `LlmClient` |
| `debug/events.rs` | 306 | 365 | Projektion `AppEvent` → Debug-Feed |
| `debug/feed.rs` | 279 | 334 | JSONL-Tail + Record→Row-Projektion für den Monitor |
| `debug/monitor.rs` | 581 | 650 | TUI-Monitor (`shoya debug-monitor`) |
| `debug/session.rs` | 285 | 442 | pro Run ein menschenlesbares Session-Log im Projektordner |
| `debug/writer.rs` | 79 | 84 | Datei-Sink: JSONL, Snapshot, Session-Log; Rotation/0600 |
| `debug/keys.rs` | 73 | 116 | Tastatursteuerung des Monitors |
| `debug/mod.rs` | 15 | 16 | Facade |
| `model/config.rs` | 376 | 490 | `AppConfig`, `ExtraLane`, Defaults, CSV-Helfer |
| `model/settings.rs` | 549 | 754 | `ReviewGateMode`, `ReviewMode`, `OrchestratorMode`, `SystemOne`, Themes, Sprachen, `ServiceTier` |
| `model/types.rs` | 496 | 530 | Translator-/Reviewer-/Glossar-/Workspace-Typen |
| `model/models.rs` | 328 | 362 | `Provider`, `Effort`, `AgentModel`, `ModelSet`, `DecisionsProvider` |
| `model/events.rs` | 404 | 424 | `AppEvent`, `EventTx`, Refine-Frage-Typen |
| `model/project.rs` | 268 | 287 | `Project`/`Volume`/`Chapter`, Status-Enums |
| `model/memory.rs` | 229 | 336 | Hierarchie-Metadaten (`Provenance`, `CanonTier`, `MemoryMeta`) |
| `model.rs` | 15 | 20 | Facade über `model/*` |
| `config.rs` | 584 | 1243 | `AppConfig` laden/speichern (Merge, Salvage, Backup), `config_dir`, alle Provider-Key-Resolver, Env-Helfer |
| test-only | — | — | `llm/client/tests.rs`, `llm/client/tests_wire{,/policy,/replay}.rs`, `model/tests.rs`, `providers/mock.rs`, `debug/*`-Tests |

Gruppensummen (Produktion, ohne test-only Dateien): `src/llm/` ≈ 7.200, `src/model/` ≈ 2.650,
`src/debug/` ≈ 2.400, `src/config.rs` 584, `src/model.rs` 15.

### 1.2 Zweck, Schnittstellen, Nutzer

**`src/llm/`** ist die Transport- und Protokollschicht: Wire-Typen (`mod.rs`), ein `LlmClient`-Trait
(`client.rs`) mit zwei Implementierungen (OpenRouter-kompatibel in `client/openrouter.rs`,
Google in `providers/google.rs`), ein separater System-One-Transport (`decisions.rs`, bewusst kein
`LlmClient`), strukturierter Output (`structured.rs`), Tool-Loop (`tool_loop.rs`), Rate-Limiting
(`client/rate_limit.rs`, `client/rate_source.rs`), Retry (`client/retry.rs`), TM
(`translation_memory.rs`), Modellkatalog (`models.rs`), Metering (`metering.rs`), Wire-Log
(`debug_log.rs`) und der optionale Egress-Pool (`egress/`).

Öffentliche Kern-APIs: `ClientSet::{build,for_provider,for_agent,decisions}`,
`ClientConfig::for_endpoint`, `OpenRouterClient::{new,new_with_proxy,with_egress_health}`,
`LlmClient::{chat,chat_stream}`, `chat_structured`, `run_tool_loop`,
`TranslationMemory::{for_project,get,store,store_with_source,suggest,flush}`,
`SystemOneHandle`, `parse_limit_source`/`route_for`, `RetryPolicy`.

Nutzer nach Bereich (Treffer `crate::llm::` je Bereich): **agents 386**, llm 105, **app 40**,
tests_e2e 28, debug 20, workspace 14, epub 6, model 2, headless 1.

**`src/model/`** ist die Domänen- und Datenschicht: persistierte `AppConfig`, Enums für Provider,
Effort, Sprachen, Themes, System One, Projekt-/Kapitel-/Glossar-/Charakter-Typen, `AppEvent`.
Nutzer (`crate::model::`): **agents 270**, **app 185**, tests_e2e 45, workspace 34, llm 29, ui 28,
headless 13, ingest 9, epub 9, export 4.

**`src/config.rs`** ist die Persistenz- und Secret-Schicht zu `AppConfig`: tolerantes Laden
(per-Feld-Salvage, `config.json.bak`), merge-sicheres atomares Speichern (Diff gegen Baseline,
WebUI-Edits überleben), `config_dir()` inkl. Test-Sandbox, und alle Provider-Key-Resolver
(Env `SHOYA_*` vor `HONYA_*` vor gespeichertem Feld; `opencode.key`-Datei-Sonderweg).
Nutzer (`crate::config::`): app 28, llm 22, workspace 7, tests_e2e 3, debug 3, ops 2.

**`src/debug/`** ist das zweite, kuratierte Debug-System: der laufende Prozess schreibt
`debug-bus.jsonl` + `debug-snapshot.json` (0600, 5 MiB Rotation) und ein Session-Log pro Run in den
Projektordner; ein separater Prozess (`shoya debug-monitor`) liest das per Datei-Tail. Erreichbar
über `main.rs:48`, gespeist aus agents/app/workspace/llm. Nutzer von `crate::debug::`:
**agents 28**, llm 4, workspace 2, app 1.

### 1.3 Abhängigkeitsrichtung (Ist)

- `model` → `llm`: `model/config.rs:11` importiert `llm::egress::EgressConfig`;
  `model/events.rs:350` hält `Vec<llm::Message>`.
- `llm` → `model`: `AppConfig`, `Provider`, `ServiceTier`, Sprachen (29 Treffer).
- `llm` → `debug`: `ChatRequest.debug_scope` (`llm/mod.rs:52`), `DebugClient`
  (`client_set.rs:12`), `start_llm` (`decisions.rs:340`).
- `debug` → `llm`: `ChatRequest`/`StreamDelta`/`Usage` (`debug/bus.rs:27`), `metering::PrefixStats`
  (`bus.rs:235`), `LlmClient`-Trait (`calls.rs:15`).

Es gibt also einen Modul-Zyklus `llm ↔ debug` und `llm ↔ model`. Innerhalb einer Crate kompiliert
das, verhindert aber saubere Schichten und macht jede Verschiebung teuer.

## 2. Befunde

### 2.1 Zu groß (> 700 pure LOC, AGENT.md §2.2)

| Datei | pure | Status |
|---|---:|---|
| `llm/translation_memory.rs` | 738 | **nicht** in der AGENT.md-Liste der bekannten Monolithen |
| `llm/client/openrouter.rs` | 728 | **nicht** in der Liste |
| `llm/models.rs` | ≈ 700 | exakt an der Grenze; Messungenauigkeit ±5 → prüfen und splitten oder dokumentieren |

AGENT.md §2.2 nennt `llm/client.rs` (+`tests_wire.rs`) als bekannt; die eigentliche Masse liegt
inzwischen in `openrouter.rs`. `config.rs` (584) und `debug/*` (max. 626) sind einzeln unter der
Grenze, duplizieren aber Verantwortung (2.4).

### 2.2 Tot / verwaist (belegt)

Kein Modul ist komplett tot; mehrere Pfade haben aber nur eine Produktions-Callsite:

- **Egress** (`llm/egress/`, 447 pure + `EgressConfig`-Feld + Install-Branch in
  `client_set.rs:253-300`): `route_client` → **1** Prod-Aufruf (`agents/pipeline/pool.rs:355`),
  `install_pool` → **1** (`client_set.rs:282`), `FailureKind::from_llm_error` → **1**
  (`agents/pipeline/pool.rs:669`), `pool_registry` → nur intern. Default `proxies: []`; Repair,
  Serial, Reviewer und Metadaten umgehen den Pool (Health-Signale dieser Pfade erreichen ihn nie).
  Kein UI-Schreiber (siehe 2.7). Ein Halbzustand: gewartet, aber im Default nie wirksam.
- **`llm/failover_state.rs`** (31 pure): genau **1** Prod-Nutzer (`app/screens/translate.rs:1268`).
  Klein und billig, aber sachlich ops-State, nicht LLM.
- **`llm/tool_loop.rs`** (96 pure): 2 Prod-Callsites, beide in `agents/pipeline/presync.rs`
  (558, 684); `refine/turns.rs` nutzt nur die Typen.
- **`llm/client/rate_limit.rs::retry_after_secs`**: 1 Leser (M2-Stagger via
  `pressure_delay_ms_capped`); `note_rate_limited_with_source` wird über den AIMD-Follow-up
  (agents) hinaus nicht mit `LimitSource` versorgt (Peer-Fund, agents-seitig).

Nicht tot: `metering` (Telemetry/Translator/Debug), `models` (Model-Picker, 2 + 1 Callsites),
`decisions` (System One, 5 Feature-Callsites in agents), `structured` (7 Prod-Callsites),
`debug/*` (Monitor + Session-Log + `DebugScope` in ~25 Dateien).

### 2.3 Veraltet / Drift

- **AGENT.md §3 Nav-Map unvollständig**: `llm/models.rs`, `llm/metering.rs`,
  `llm/failover_state.rs`, `model/memory.rs` fehlen; `llm/client/tests.rs` fehlt.
- **AGENT.md §2.4/§3 nennt nur `HONYA_DEBUG=0`**, Code und Docs sagen `SHOYA_DEBUG=0`
  (HONYA nur deprecated Fallback; `config.rs:52-60` macht `SHOYA_*` primär).
- **Egress ist in `docs/` nirgends dokumentiert** (0 Treffer für `egress` in `docs/*.md`),
  obwohl es ein `AppConfig`-Feld ist.
- **Zwei Debug-Systeme mit überlappender Doku**: `llm/debug_log.rs` (`debug.log`, Wire-Ebene) und
  `debug/` (`debug-bus.jsonl`, Snapshot, Session-Log, Monitor). Beide sind „das Debug-Log" in
  AGENT.md §4 („Live diagnosis: `~/.config/honya/debug.log`").
- `model/config.rs` heißt `config`, `config.rs` heißt auch `config`: der Name erklärt die
  Aufteilung Schema vs. Persistenz/Secrets nicht.

### 2.4 Dupliziert

- **Zwei Datei-Sinks**: `llm/debug_log.rs:79-110` (`rotate_if_needed` + append + 0600 setzen) und
  `debug/writer.rs:41-67` (dasselbe für JSONL, plus Snapshot). Fast identische Logik, zwei
  Rotationskonventionen (`debug.log.1` vs `debug-bus.jsonl.1`).
- **Zwei Enabled-Gates für denselben Schalter**: `debug_log::enabled()` (`debug_log.rs:21-28`,
  gecacht) und `debug/bus.rs:339-344` (liest selbst `HONYA_DEBUG`).
- **Provider-Identität an 5 Stellen**:
  1. `model/models.rs` (`Provider`-Enum, Serde-Namen, `label`, `default_model`, `ALL`),
  2. `llm/models.rs:106` (`provider_slug` dupliziert die Serde-Namen manuell),
  3. `llm/client/wire_flags.rs` (Base-URLs),
  4. `config.rs` (5 Key-Resolver + Env-Listen),
  5. `llm/client/client_set.rs` (Felder, `build`, `for_provider`, `is_empty`).
  Ein neuer Provider erfordert Änderungen an allen fünf.
- **Config-Dir-Rezept in 3 Sprachen**: Rust (`config.rs:25-47`), `web_ui/components/fs.py`,
  `ops/model_rotator.py` (explizit im Kommentar genannt). Inhärent sprachübergreifend, aber nur
  Rust erzwingt es per Test.
- **SSE-Parser zweimal**: `llm/client/sse.rs` (OpenAI-kompatibel) und
  `llm/providers/google.rs:530` (Gemini `InteractionStep`). Legitim (anderes Wire-Format),
  aber Namensgleichheit `handle_sse_line` und getrennte Delta-Typen erschweren Vergleich.
- **Schemas an zwei Orten**: `translator_schema`/`reviewer_schema`/`prepass_schema`/
  `coherence_schema` in `llm/structured.rs:387-530` vs. `curator_schema` (`agents/lexicon/
  lore_curator.rs:108`), `presync_schema` (`agents/pipeline/presync_structured.rs:112`),
  `refine_tools_schema` (`agents/refine/schema.rs:5`).
- **Zwei `models.rs`**: `llm/models.rs` (Provider-Katalog) vs `model/models.rs` (Provider/Effort/
  ModelSet) — verschiedene Konzepte, gleicher Name.

### 2.5 Falsch platziert / falsche Richtung

- `model/config.rs` importiert `llm::egress::EgressConfig` → Domäne hängt an Transport.
- `model/events.rs` hält `llm::Message` → Domäne hängt an Wire-Typen.
- `ChatRequest.debug_scope` (`llm/mod.rs:49-52`) koppelt den Wire-Typ an den Debug-Bus
  (per `#[serde(skip_serializing)]` immerhin nicht ans Wire).
- Agent-Ausgabe-Schemas in `llm/structured.rs` (siehe 2.4).
- `llm/failover_state.rs` liest ops-Rotator-State, gehört fachlich zu `ops/`.
- `llm/models.rs::cache_dir` implementiert ein zweites XDG-Verzeichnis-Rezept neben `config_dir`.

### 2.6 Fehlend verankert (AGENT.md §3)

siehe 2.3: `llm/{models,metering,failover_state}.rs`, `model/memory.rs` fehlen in der Nav-Map;
`llm/egress` ist dort gelistet, inhaltlich aber nirgends dokumentiert. `debug_log` vs. `debug/`
wird nicht als zwei Systeme unterschieden.

### 2.7 Settings-Felder ohne UI-Schreiber (Abgleich `settings_defs`, nur als Fund)

| Feld | TUI (`settings_defs.rs`) | WebUI |
|---|---|---|
| `egress` (EgressConfig) | 0 | 0 |
| `parallel_lookahead` | 0 | 0 |
| `parallel_chapters` | 0 | 0 |
| `worker_stagger_ms` | 0 | 0 |
| `extra_lanes`, `fallback_models` | 1 | 0 |
| `service_tier`, `prepass_extract`, `coherence_check`, `bilingual_epub`, `retry_*`, `loop_stall_secs`, `first_token_timeout_secs`, `request_timeout_secs`, `max_chapter_retranslates` | 0 | vorhanden |

Kein `AppConfig`-Feld ist völlig ungenutzt (jedes hat ≥3 Code-Referenzen), aber TUI und WebUI
decken unterschiedliche Teilmengen ab; `egress` ist nur per Hand-Edit in `config.json` setzbar.
Details gehören dem Peer app-ui; ich melde es dort.

### 2.8 KV-Cache-Regel (AGENT.md §2.4)

In meinem Bereich kein Verstoß gefunden: `ChatRequest.debug_scope` ist `skip_serializing`,
`metering.rs` misst nur den statischen System-Präfix und verändert nie einen Request. Die
Prompt-Reihenfolge (STYLE+Bible in `system`) wird in `agents/` gebaut, nicht hier.

## 3. Zielbild

### 3.1 Soll-Struktur

```text
llm/
  mod.rs            Wire-Typen; debug_scope raus aus ChatRequest (CallMeta im DebugClient)
  client/
    mod.rs          Facade: ClientConfig, LlmClient, LlmError, Result, RetryPolicy-Re-Export
    openrouter/     aus openrouter.rs: payload.rs, error.rs, stream.rs, wire.rs
    retry.rs        RetryPolicy (unverändert)
    rate_limit.rs   ProviderScheduler (unverändert)
    rate_source.rs  429-Klassifikation (unverändert)
    sse.rs          OpenAI-SSE (unverändert)
    wire_flags.rs   Provider-Registry (Base-URLs + Session) ODER in provider_registry
    client_set.rs   Zusammenbau (unverändert, kleiner)
  providers/
    google.rs       eigener Wire + SSE (unverändert)
    mock.rs         test-only
  model_catalog.rs  umbenannt aus models.rs, ggf. gesplittet (fetch/cache)
  structured.rs     generisch (chat_structured, stream_fields, strip_fences)
  decision/         aus decisions.rs (Transport, Handle, Backend)
  translation_memory/  key.rs, fuzzy.rs, file.rs (Snapshot+Journal), store.rs, stats.rs
  metering.rs
  debug_log.rs → debug/wire.rs (ein Sink)
  failover_state.rs → ops/ (verschieben, mit Peer ops abstimmen)
  egress/           nur falls Q3 = „verdrahten", sonst gelöscht
model/
  config.rs         AppConfig-Schema + Defaults (die EINE Wahrheit)
  settings.rs …     unverändert
config/
  mod.rs            Laden/Speichern/Merge (aus config.rs)
  keys.rs           alle Provider-Key-Resolver
  env.rs            SHOYA_/HONYA_-Env-Helfer
debug/
  bus.rs, calls.rs, events.rs, session.rs, feed.rs, keys.rs, monitor.rs
  sink.rs           EIN gemeinsamer Datei-Sink (Rotation, 0600)
  wire.rs           ex-debug_log.rs (Wire-Log)
  monitor hinter `#[cfg(feature = "debug-monitor")]` (optional)
```

### 3.2 Config-Wahrheit: eine Stelle für das Settings-Schema

Heute: `AppConfig`-Felder in `model/config.rs`, TUI-Schema in `app/flows/settings_defs.rs`,
WebUI-Schema in `web_ui/`. Das sind drei Listen desselben Schemas. Vorschlag (an app-ui
weitergegeben): `model/config.rs` bleibt die einzige Struct-Wahrheit; dazu eine
maschinenlesbare Feldtabelle (z. B. `AppConfig::field_table()` oder ein abgeleitetes
`serde_json::Value`-Schema mit Gruppe/Label/Default), aus der TUI- und WebUI-Renderer generieren.
Bis dahin bleibt die Regel aus AGENT.md §4 (model.rs → config.rs → settings_defs → overlay) die
einzige Route; sie ist vollständig, aber manuell.

### 3.3 Debug: zwei Ausgaben, ein Gate, ein Sink

`debug.log` (Wire, für Menschen/Agenten) und `debug-bus.jsonl` (kuratiert, für den Monitor)
dürfen zwei Formate bleiben. Gemeinsam sein müssen: der `enabled()`-Gate (eine Quelle),
der Datei-Sink (Rotation/0600/Fehlerbehandlung) und die Doku. Empfehlung: `debug_log.rs` physisch
nach `debug/wire.rs` verschieben, `debug/sink.rs` für beide; `debug/mod.rs` wird die einzige
Debug-Grenze, `llm` hängt dann nur noch über `DebugScope`/`DebugClient` an `debug` (oder gar
nicht, siehe M4).

### 3.4 Entscheid-Vorlagen für offene Item-61-Punkte

> **Abhängig vom Pipeline-Zielbild (agents-Entwurf, Owner Q1/Q2/Q3 offen)** sind: Egress (Q3),
> SystemOne (Q2), TM-`suggest` (Q5), Lookahead/`parallel_lookahead` (Q1). Nichts davon
> priorisiere ich final; die Preise sind llm-seitig gezählt.

**E1/Q3 Egress: verdrahten oder löschen?**

| | Löschen (empfohlen, wenn kein Proxy-Nutzer) | Verdrahten |
|---|---|---|
| Umfang | `llm/egress/**` ≈ 447 pure, `EgressConfig`-Feld, Install-Branch (`client_set.rs:253-300`, ≈ 45 Zeilen), 1 Callsite in agents | `route_client` an allen Attempts (Pool/Serial/Repair/Reviewer/Metadaten), symmetrisches Health-Noting, UI-Feld, Tests |
| Aufwand | S | M-L |
| Risiko | 0 für Direct-only (Default); Proxy-Nutzer verlieren Cooldown-Routing. Entferntes Feld bleibt in `config.json` erhalten, weil der Baseline-Diff unbekannte Disk-Keys nicht löscht [`config.rs:388-411`; INFERENCE aus Code] | Routing-/Stream-Risiko mittel, doppelte Health-Pfade |
| Test | egress-Modultests entfallen; `client_set`-Tests decken Direct | neue Tests für jede geroutete Attempt-Art |
| Empfehlung | **Löschen ohne Nutzungsnachweis** (analog agents Q3). Halbzustand ist teurer als beides. | nur mit realem Proxy-Nutzer |

**E2/Q2 SystemOne: behalten oder löschen?**

- llm-seitiger Preis: `llm/decisions.rs` 405 pure (+ Tests), Konstante `DECISIONS_TIMEOUT`,
  `DecisionsBackend`/`DecisionsClient`/`SystemOneHandle`, 3 `system_one_from_config`-Callsites
  (headless, app/mod, projects-Screen) + Pipeline-Handle.
- Löschen (ohne Nutzungsnachweis): −405 pure hier, plus agents-seitige Callsites (Peer) und
  Settings-Zeilen (Peer app-ui). Das 5-Feature-Versprechen ohne belegte Nutzung ist das
  §2.2-Muster „gewarteter Deadcode mit API-Versprechen".
- Behalten: zweites Wire-Protokoll dauerhaft pflegen; Master default aus.
- **Empfehlung:** Nutzungsnachweis (`system_one.enabled=true` bzw. `typesafe_api_key` in realen
  Configs) befristet einfordern; danach entscheiden. Kein llm-interner Umbau vorher.

**E3/Q5 TM-`suggest`:**

- `suggest()` hat 1 Prod-Callsite (`agents/runtime/translator.rs:349`), Counter seit `bc61630`
  im Run-End-Log. Kosten: O(Korpus) Trigram+Edit pro Miss.
- Preis llm-seitig: `suggest` + Fuzzy-Helfer (`char_trigrams`, `trigram_dice_permille`,
  `edit_similarity_permille`, Konstanten/Felder) ≈ 200-250 pure; v2-Source-Metadaten
  (`TmSourceMeta`, `sources`, Journal-Felder) ≈ 40.
- **Empfehlung:** Messregel des agents-Entwurfs übernehmen (Schwelle 5 %, dann löschen oder
  Trigram-Index statt Scan), vorab festnageln; bis dahin nichts ändern.

**E4/Q1 Lookahead:** `parallel_lookahead` ist nur im Serial-Pfad wirksam (agents), im Default-Pool
wirkungslos, aber in Settings sichtbar (`app/overlay`). Fällt Serial (Q1=A), fällt das Feld mit;
bleibt Serial, Default aus + Discard-Aggregat. llm-seitig keine Änderung nötig.

## 4. Massnahmenliste

Aufwand S/M/L; Risiko relativ zur Verhaltensänderung; Testabdeckung = was nach der Massnahme laufen muss.

| ID | Massnahme | Prio | Aufwand | Risiko | Testabdeckung |
|---|---|---|---|---|---|
| M1 | AGENT.md §3 Nav-Map ergänzen (`llm/{models,metering,failover_state}.rs`, `model/memory.rs`); `HONYA_DEBUG` → `SHOYA_DEBUG` präzisieren | sofort sicher | S | 0 | keine (Doku) |
| M2 | `pub use providers::google` in `llm/mod.rs:21` entfernen; einziger Nutzer `client_set.rs:18` auf `llm::providers::google` umstellen | sofort sicher | S | 0 | `cargo check` |
| M3 | Agent-Schemas (`translator/reviewer/prepass/coherence`) aus `llm/structured.rs:387-530` in agents-Schema-Module verschieben (Cross-Area agents) | sofort sicher | S-M | niedrig | structured-Tests + agents-Schema-Tests |
| M4 | `debug_scope` aus `ChatRequest` in `DebugClient`/`CallMeta` ziehen; `llm` hängt dann nicht an `debug::bus` | Umbau | M | niedrig | client/tests, debug/calls-Tests |
| M5 | Einen Datei-Sink (`debug/sink.rs`) für `debug_log.rs` und `debug/writer.rs`; einen `enabled()`-Gate | sofort sicher | S-M | niedrig | debug_log-Tests, debug/writer-Tests |
| M6 | `debug_log.rs` nach `debug/wire.rs` verschieben (ein Debug-Modul) | sofort sicher | S | niedrig | Import-Fix, `cargo check` |
| M7 | `llm/models.rs` → `model_catalog.rs` umbenennen (Kollision entschärfen) | sofort sicher | S | 0 | `cargo check` |
| M8 | `llm/failover_state.rs` nach `ops/` verschieben (mit Peer ops abstimmen) | sofort sicher | S | 0 | translate-Screen-Test |
| M9 | `translation_memory.rs` (738) splitten: `{key,fuzzy,file,store,stats}.rs` | Umbau | M | niedrig (move-only) | vorhandene TM-Tests (≈460 Zeilen) wandern mit |
| M10 | `openrouter.rs` (728) splitten: `{payload,error,stream}.rs` | Umbau | M | niedrig (move-only) | `client/tests.rs` + `tests_wire/*` |
| M11 | `llm/models.rs` (≈700) nach M7 prüfen; bei >700 `fetch`/`cache` trennen | Umbau | S-M | niedrig | models-Tests |
| M12 | Provider-Registry: eine Tabelle `Provider → {serde-name, label, base_url, key-resolver, default_model}`; ersetzt 2.4/5 Stellen | Umbau | L | mittel | Round-Trip-Test über `Provider::ALL`; config-/client-/models-Tests |
| M13 | `config.rs` (584) splitten: `config/{mod,load,save,keys,env}.rs` | Umbau | M | niedrig (move-only) | config-Tests (≈660 Zeilen) wandern mit |
| M14 | Egress: Entscheid E1; danach löschen oder verdrahten | **abhängig vom Pipeline-Zielbild (agents-Entwurf, Owner Q1/Q2/Q3 offen)** | S (löschen) / M-L (verdrahten) | s. E1 | egress-Tests bzw. neue Routing-Tests |
| M15 | SystemOne: Entscheid E2; ohne Nachweis löschen | **abhängig vom Pipeline-Zielbild (agents-Entwurf, Owner Q1/Q2/Q3 offen)** | M | s. E2 | decisions-Tests + agents-Fallback-Tests |
| M16 | TM-`suggest`: Entscheid E3 nach Messregel | **abhängig vom Pipeline-Zielbild (agents-Entwurf, Owner Q1/Q2/Q3 offen)** | S-M | niedrig | TM-Tests + Run-End-Counter |
| M17 | Lookahead/`parallel_lookahead`: Entscheid E4; Settings-Sichtbarkeit an Wirksamkeit koppeln (Cross-Area app) | **abhängig vom Pipeline-Zielbild (agents-Entwurf, Owner Q1/Q2/Q3 offen)** | S | niedrig | app-Settings-Tests |
| M18 | Doku: `egress` in `docs/configuration.md` (oder nach M14 löschen); `debug.log` vs. `debug-bus` in `docs/architecture.md` trennen | sofort sicher | S | 0 | keine |

Reihenfolge: M1, M2, M5-M8, M18 (sofort, verhaltensfrei) → M9-M11, M13 (move-only Splits) →
M12 (Umbau) → M4 (Kopplung) → M14-M17 (nach Owner-Entscheiden).

## 5. Offene Fragen

1. **Q3 Egress:** Gibt es reale Nutzer mit konfigurierten Proxies? Ohne Nachweis löschen
   (Empfehlung); mit Nachweis an allen Attempts verdrahten.
2. **Q2 SystemOne:** Gibt es reale Configs mit `system_one.enabled=true` oder
   `typesafe_api_key`? Ohne Nachweis löschen.
3. **Q5 TM-`suggest`:** Ist die 5-%-Regel bestätigt? Ohne Auswertung keine Codeentscheidung.
4. **Q1 Serialpfad:** Bleibt Serial? Das entscheidet `parallel_lookahead` und die Settings-Sicht.
5. **Config-Schema-Generierung:** Will app-ui die eine Feldtabelle aus `model/config.rs`?
   (an app-ui gemeldet)
6. **`failover_state` nach `ops/`:** Einverstanden? (an workspace/ops-Peer gemeldet)
