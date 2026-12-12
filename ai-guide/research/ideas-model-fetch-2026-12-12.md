# Ideen: Modell-Fetch für die Modellauswahl — Listen-APIs, TTL-Cache, Offline-Fallback

- **Scope:** Alle im Code angebundenen Provider (`src/model/models.rs:25-44`
  `Provider::ALL` = OpenRouter, Tokenrouter, Google, Cloudflare, OpenCodeGo)
  plus die beiden Decisions-Routen (`src/model/models.rs:320-347`,
  `DecisionsProvider`) und generische Extra-Lanes (`AppConfig.extra_lanes`,
  `src/model/config.rs:167`). Gefragt: wie stellt jeder Provider seine
  verfügbaren Modelle per API bereit (Endpoint, Auth, Pagination, Filter),
  plus ein Cache-/Refresh-Entwurf für eine Modellauswahl-Liste.
- **Basis:** `main` @ `32a764f` (2026-12-12). Alle Code-Zitate gegen diesen
  Stand geprüft. **Kein Code geändert, kein Live-Key benutzt** — externe
  Angaben stammen aus der Primärdoku der Anbieter (OpenAPI-/API-Referenz,
  s. „Quellen“ unten) bzw. aus dem bereits im Baum liegenden Live-Test
  (`src/llm/client/tests.rs:62-89`); alles Ungeprüfte ist als
  `[INFERENCE]` markiert.
- **Abgrenzung (was dieses Dokument nicht doppelt):**
  - `ideas-llm-2026-12-11.md` L1–L9 handelt vom **Prompt-/KV-Cache**
    (`cached_tokens`, Prefix-Stabilität). Der hier entworfene Cache speichert
    **Modelllisten**, nichts an Prompts — anderer Cache, anderes Problem.
  - `llm.md` (Findings 1–15) ist Cleanup-Bestand an Client/Retry/Wire;
    ein Modell-Fetch kommt dort nicht vor.
  - `ideas-tui-2026-12-11.md` Idee 1 ist die **Settings-Feldsuche** über
    `picker::filter` — sie findet Felder, nicht Modelle. Die Picker-
    Maschinerie selbst (`src/ui/kit/picker.rs:1-5,30-51`) wird hier
    wiederverwendet, nicht neu erfunden.
  - `app.md` (Befund zu den `resolve_*`-Key-Funktionen in `src/config.rs`)
    ist die Auth-Quelle dieses Entwurfs: dieselben Funktionen, keine zweite
    Key-Auflösung.

## Ist-Zustand im Code (Basis `main` @ `32a764f`)

Modellwahl ist heute **reiner Freitext**: jedes Agent-Modellfeld ist
`Kind::Text` in der einen Deklaration (`src/app/flows/settings_defs.rs:194-221`
Orchestrator/Translator, analog Reviewer/Refine/Repair), Provider jeweils
`Kind::Select` über `Provider::ALL`. Es gibt im ganzen Baum **keinen**
`/models`-Fetch außer dem ignorierten Live-Smoke-Test für OpenCodeGo
(`src/llm/client/tests.rs:69-89`: `GET {OPENCODEGO_BASE_URL}/models` mit
Bearer + `x-opencode-session`, nur Key-Akzeptanz geprüft, kein Parser).
Fehlerfolge ist bereits sichtbar: ein totes Modell meldet der Client erst
beim Chatten als 410 mit dem Hinweis „Modell-ID in Settings wechseln“
(`src/llm/client.rs:410-416`, `GONE_410_HINT`) — genau die Stelle, an der
eine Liste vorher hätte warnen können.

Jeder Agent erinnert sich seine Modell-ID je Provider
(`AgentModel.provider_models: BTreeMap<Provider, String>`,
`src/model/models.rs:131-137`) — das ist ein fertiger Offline-Seed, s. M4.

## Ranking-Übersicht

| Rang | Idee | Nutzen | Aufwand | Risiko | Erster Schritt (Kosten) |
|---|---|---|---|---|---|
| M1 | Ein OpenAI-Shape-Adapter `{base}/models` für OpenRouter, Tokenrouter, OpenCodeGo (+ Extra-Lanes) | hoch | M | niedrig | E3+E1 (Probes, s. u.) |
| M2 | Modell-Picker an die `Kind::Text`-Felder hängen (Freitext bleibt) | hoch | M | mittel | `picker::filter` auf Cache-Liste |
| M3 | Disk-Cache `models-cache.json` mit TTL + Stale-While-Revalidate (24 h / 7 d) | hoch | M | niedrig | Schema + atomares Schreiben |
| M4 | Offline-Fallback-Stufen: Cache → `provider_models` → `default_model()`; konfigurierte ID immer sichtbar | hoch | S | niedrig | Merge-Regel im Picker |
| M5 | Cloudflare-Adapter über v4-Model-Search (separater Parser, Pagination-Loop) | mittel | M | mittel (Token-Permission) | E2 |
| M6 | Google-Adapter mit `pageToken`-Loop, ID-Mapping `name → baseModelId` | mittel | M | niedrig | E4 |
| M7 | Refresh-Trigger ohne Polling (Picker-Open, Provider-Wechsel, Key-Wechsel, 410) | mittel | S–M | niedrig | Single-Flight-Flag |
| M8 | Größen-/Fehler-Leitplanken (Body-Cap, flacher Retry, Teil-Pagination nie cachen) | mittel | S | niedrig | — |
| M9 | TypeSafe-`GET /v1/models` nur für das Gate-Modellfeld | niedrig | S | niedrig | — |

**Empfehlung:** M1+M2+M3+M4 als ein Paket (Schnitt: ein Fetch-Service,
ein Cache-File, ein Picker-Einstieg an den bestehenden Textfeldern);
M5/M6 danach je Provider, sobald deren Probe (E2/E4) grün ist; M7/M8 sind
keine Extras, sondern die Leitplanken, ohne die M1–M3 im Offline-Start der
App schaden würden. Bewusst **kein** Fetch beim App-Start und **kein**
Polling (s. „Verworfen“).

---

## API-Tabelle: Wie die Provider ihre Modelle bereitstellen

Base-URLs und Auth sind Code-Befund (`src/llm/client/wire_flags.rs:3-12`,
`src/config.rs:99-114,129-173`, `src/llm/client/client_set.rs:154-217`);
Endpoint/Pagination/Filter sind Anbieter-Doku (Quellen unten).

| Provider (Code-Base) | Listen-Endpoint | Auth | Pagination | Server-Filter | ID- + Zusatzfelder in der Antwort |
|---|---|---|---|---|---|
| **OpenRouter** (`https://openrouter.ai/api/v1`) | `GET /models` | optional: ohne Key der öffentliche Katalog, mit Bearer die für den Caller verfügbaren Modelle **plus Presets** | `limit` (Default 500, max 1000) + `offset`; beide weglassen = volle Liste | `q`, `output_modalities` (Default `text`), `input_modalities`, `supported_parameters`, `sort`, `category` (nur Top-20-Shortlist, nicht mit `limit/offset` kombinierbar) | `data[]` mit `id`, `context_length`, `pricing`, `supported_parameters`, `architecture.*` — ungefiltert „mehrere hundert KB JSON“ |
| **Tokenrouter** (`https://api.tokenrouter.com/v1`) | `GET /v1/models` auf der Code-Base | Bearer; Antwort ist laut Doku der **per Key gefilterte** Katalog (Provider-Keys + Team-Allowlist des Kontos) | keine dokumentiert → volle Liste annehmen `[INFERENCE]` | keine dokumentiert `[INFERENCE]` | OpenAI-Shape `data[].id` angenommen `[INFERENCE]`; Pseudo-Modelle `auto`, `auto:cost|latency|quality|balanced` existieren, sind aber keine echten IDs (s. M1) |
| **OpenCodeGo / Zen Go** (`https://opencode.ai/zen/go/v1`) | `GET /models` auf der Code-Base | Bearer (Live-Test `tests.rs:74-88` beweist: gespeicherter Key wird akzeptiert) **plus** `x-opencode-session`-Header wie im Chat-Pfad (`wire_flags.rs:9`, `openrouter.rs:576-577`); ob der Header für `/models` Pflicht ist: ungeprüft → E1 | keine dokumentiert `[INFERENCE]` | keine dokumentiert `[INFERENCE]` | OpenAI-Shape `data[]` mit `id`, `name`, `canonical_id` (Live-Antwort im Suchindex sichtbar); Kosten-/Kontextfelder je nach Modell |
| **Google** (`https://generativelanguage.googleapis.com/v1beta`, Code nutzt davon `/interactions`) | `GET /v1beta/models` | `x-goog-api-key`-Header (Code: `src/llm/providers/google.rs:121-127`) oder `?key=` (Doku-Beispiel) | `pageSize` (Default 50, max 1000/Seite) + `pageToken` → `nextPageToken` bis leer | kein Server-Filter dokumentiert → clientseitig über `name`/`baseModelId`/`supportedGenerationMethods` filtern | `models[]` mit `name` = `models/<id>`, **`baseModelId`** (genau das will der Chat-Pfad: Code-Default ist `gemini-3.5-flash` ohne Prefix, `models.rs:65`), `displayName`, `inputTokenLimit`, `supportedGenerationMethods`, `thinking` |
| **Cloudflare Workers AI** (Chat: `…/accounts/{id}/ai/v1`, `src/llm/client.rs:380-389`) | **nicht** unter `/ai/v1` `[INFERENCE]` (OpenAI-Compat-Doku listet nur Chat/Embeddings); Katalog liegt auf der v4-Api: `GET https://api.cloudflare.com/client/v4/accounts/{account_id}/ai/models/search` | Bearer mit Permission **„Workers AI Metadata Read“** (alternativ Workers AI Read/Write u. a.) — der Inferenz-Token des Nutzers kann das fehlen → 403-Fallback nötig (M5) | `page`/`per_page` (Default 100); Envelope `{success, result[], errors[]}`, Pagination im v4-Rahmen | `task` (z. B. `Text Generation`), `author`, `search`, `source`, `hide_experimental`, `include_deprecated`, `format=openrouter` (dann `{data}` im Marketplace-Shape) | `result[]` (Shape `unknown` in der Referenz — Feldmapping auf `@cf/<author>/<name>` muss E2 klären; Code-Default `@cf/meta/llama-3.1-8b-instruct`, `models.rs:66`) |
| **TypeSafe** (Decisions, `https://api.typesafe.ai/v1/systemone`, `decisions.rs:26`) | `GET https://api.typesafe.ai/v1/models` | Bearer (eigener TypeSafe-Key, `config.rs:102`) | keine (winzige Liste) | keine | `{models: [{name, description, release_date}]}` — Namen direkt als `model` im SystemOne-Request verwendbar |
| **OpenRouter-Decisions** (Jev via OpenRouter, `decisions.rs:25`) | kein eigener Endpoint; Jev-Modelle erscheinen im OpenRouter-Katalog mit `output_modalities=decisions` `[INFERENCE]` | OpenRouter-Key | wie OpenRouter | `output_modalities=decisions` | Code-Default `typesafe/jev-1.13` (Gate-Feld, kein Agent-Provider, `models.rs:342-346`) |
| **Extra-Lanes** (beliebiges `base_url` aus der Config) | generisch `GET {base}/models` (best effort) | Bearer, falls Lane-Key gesetzt | — | — | OpenAI-Shape angenommen; Fehler → Freitext-Fallback |

**Zen (ohne „Go“) ist nicht verdrahtet:** die App kennt nur die Go-Base
(`wire_flags.rs:6`). Ein `https://opencode.ai/zen/v1/models` existiert als
URL, Shape/Auth sind ungeprüft, und es gibt keinen `Provider`-Eintrag dafür —
außerhalb dieses Entwurfs, bis ein Zen-Provider gebaut wird.

**Tokenrouter-Host-Diskrepanz (vor M1 klären, E5):** der Code zielt auf
`api.tokenrouter.com/v1` (`wire_flags.rs:4`), die aktuelle Doku
(`tokenrouter.io/docs/models`) nennt `api.tokenrouter.io/v1` und
katalog-gefilterte Antwort. Ob `.com` und `.io` derselbe Dienst mit
Migration sind, ist aus der Doku allein nicht sicher `[INFERENCE]` — der
Adapter muss gegen die **Code-Base** sprechen und E5 klärt Host + Shape.

## Der Ablauf (Picker-Open bis Liste)

```mermaid
flowchart TD
    A[Modellfeld in Settings oder GUI] --> B{Cache-Stand je Provider}
    B -->|frisch < 24 h| C[Cache-Liste direkt zeigen]
    B -->|stale 24 h – 7 d oder leer| D[Cache-/Seed-Liste sofort zeigen]
    D --> E[Background-Fetch, single-flight je Provider]
    E -->|OK, alle Seiten vollständig| F[Atomar in Cache schreiben]
    F --> G[AppEvent ModelsFetched]
    G --> C
    E -->|Fehler / 401 / 403 / Timeout| H[Toast + Log-Zeile, Liste bleibt]
    B -->|expliziter Refresh-Key / Provider- oder Key-Wechsel / 410| E
```

## M1 — Ein OpenAI-Shape-Adapter für drei Provider (M, Nutzen hoch)

- **Fundstelle:** OpenRouter, Tokenrouter und OpenCodeGo teilen bereits
  denselben Client und Wire (`OpenRouterClient`,
  `src/llm/client/client_set.rs:161-184`); alle drei Bases sind
  OpenAI-kompatibel (`wire_flags.rs:3-6`). Ein `GET {base}/models` reicht.
- **Parser-Kontrakt (minimal, tolerant):** `{data: [{id, name?, context_length?,
  supported_parameters?, pricing?}]}` — fehlende Felder sind `None`, nie
  Fehler. IDs sind der einzige Pflichtwert; alles andere ist Anzeige-Extra
  für den Picker (`label`/`detail` an `picker::Item`,
  `picker.rs:30-51`). OpenRouter zusätzlich mit
  `?output_modalities=text` anfragen (Default der API ist ohnehin `text`;
  explizit schützt vor Image-/Audio-Modellen in der Liste).
- **OpenRouter-Pagination hart kappen:** `limit=1000&offset=`-Loop, aber
  Body-Größe und Seitenzahl deckeln (M8); die Doku warnt selbst vor der
  ungefilterten Komplettliste (mehrere hundert KB). Wer nur die ersten
  1000 braucht, paginiert nie weiter, solange der Picker clientseitig
  filtert.
- **Tokenrouter-Sonderfall:** `auto` / `auto:<strategie>` sind Routing-
  Anweisungen, keine Modell-IDs. Entweder gar nicht in die Picker-Liste
  aufnehmen oder als eigenes, markiertes Item mit Detail „Auto-Routing“.
  (Ob der `.com`-Katalog sie überhaupt liefert: E5.)
- **Auth exakt wie der Chat:** dieselben `resolve_*`-Funktionen
  (`src/config.rs:129-173` inkl. `opencode.key`-Datei für OpenCodeGo,
  Env gewinnt immer). Kein neuer Key-Pfad, keine Keys im Cache-File, kein
  Key im Log (Anschluss an `debug_log`-Header-Behandlung, vgl. `llm.md` #11).
  OpenCodeGo schickt denselben `x-opencode-session`-Header wie der
  Chat-Pfad — Session-ID kommt deterministisch aus `ClientConfig`
  (`client.rs:347-361`), wird also wiederverwendet statt neu erfunden.
- **Aufwand/Risiko:** M / niedrig. Der Adapter ist ein GET mit flachem
  Retry (M8), kein SSE, kein Streaming — die ganze Wire-Komplexität aus
  `llm.md` #1–#3 bleibt unberührt.

## M2 — Picker an die Textfelder hängen, Freitext bleibt (M, Nutzen hoch)

- **Fundstelle:** Modellfelder sind `Kind::Text`
  (`settings_defs.rs:194-200` u. a.); `Def`-Deklaration ist die einzige
  Quelle, beide Fronten rendern daraus (AGENT.md §4 „Config/settings
  field“-Rezept, `AGENT.md:136-139`).
- **Vorschlag:** Ein Öffnen-Gestus am Modellfeld (Enter/Tab aus dem Feld
  heraus oder dedizierter Key — Kollision mit Bestand prüfen) öffnet die
  vorhandene Picker-Maschinerie (`ui/kit/picker.rs`, subsequence-Filter
  `score`/`filter`, `Item{label, detail}`) über der Cache-Liste des
  **aktuell gewählten Providers dieses Agenten**. Auswahl schreibt exakt
  dieselbe `model`-ID wie Freitext heute — kein neues Settings-Feld, kein
  Schemawechsel in `AgentModel`, keine Migration.
- **Freitext bleibt Pflicht:** unbekannte/retired/private IDs, die kein
  Katalog kennt, muss der Nutzer weiter tippen können. Der Picker ist ein
  Angebot über dem Feld, kein Ersatz. In der Liste immer sichtbar: die
  aktuell konfigurierte ID (M4).
- **Detail-Spalte als Nutzenhebel:** `detail` zeigt Kontextlänge/Preis
  (OpenRouter), `tools`-Support als Badge für Orchestrator/Repair (aus
  `supported_parameters`, wenn geliefert), sonst nur die ID. Nichts davon
  blockiert die Auswahl.
- **GUI-Parität:** weil die Deklaration (`SField`/`ORDER`) die eine Quelle
  bleibt, bekommt die zweite Front dieselbe Liste aus demselben
  Fetch-Service — kein zweiter Parser, keine zweite Cache-Datei.
- **Aufwand/Risiko:** M / mittel. Das Risiko ist UX, nicht Wire: eine
  1000er-Liste muss im Picker scrollbar/Filter-schnell bleiben (E6);
  Aktionen laufen über das bestehende Overlay-State-Muster,
  Background-Fetch nie aus dem Render heraus.

## M3 — Disk-Cache mit TTL + Stale-While-Revalidate (M, Nutzen hoch)

- **Datei:** eine neue Datei neben der Config:
  `<config_dir>/models-cache.json` (`config_dir()` in `src/config.rs:16-53`;
  test-sandbox-fähig wie dort). **Nicht** in `config.json` einbetten
  (s. „Verworfen“). Modus 0600 wie `config.json` (`config.rs:91-95`):
  Key-gefilterte Kataloge verraten Konto-Rechte, das File ist kein Public
  Artifact.
- **Schema je Provider** (`Provider`-Serde-Name als Schlüssel):
  `fetched_at` (Unix-Sekunden), optional `etag`, `source_url`,
  `models: [{id, label?, context_length?, supports_tools?, pricing_note?}]`.
  Nur Anzeige-Felder cachen, keine Roh-JSONs (Größe, Privacy).
- **TTL-Stufen (Vorschlag, Zahlen sind Entwurfswerte):** **Frisch (< 24 h):**
  Picker zeigt die Cache-Liste, kein Fetch. **Stale (24 h – 7 d):** Picker
  zeigt die Cache-Liste sofort, der Fetch läuft im Hintergrund
  (single-flight, M7); die neue Liste ersetzt die alte lautlos.
  **Tot (> 7 d oder leer):** Picker zeigt Cache/Seed (M4) und startet
  einen Fetch mit kurzer Sichtbarkeitsfrist; schlägt er fehl, bleibt es
  bei der alten Liste plus Log-Zeile. Nie ein leerer Picker, nie ein
  Blockieren des Settings-Öffnens auf Netzwerk.
- **Warum 24 h/7 d:** Kataloge ändern sich üblicherweise wöchentlich,
  nicht minütlich; der Schmerz heute ist nicht „um Stunden alt“, sondern
  „Modell retired, erst beim Chatten 410“ (`client.rs:415-416`). 24 h
  hält die Picker-Qualität hoch, 7 d verhindert, dass ein Offline-Monat
  die Liste wertlos macht — und SWR macht die TTL für den Nutzer
  unsichtbar, weil der Refresh nicht wartet.
- **Schreibregel:** erst alle Seiten vollständig holen, dann **ein**
  atomares Schreiben `temp → flush → rename` (AGENT.md §2.3,
  `AGENT.md:92-94`; Styleguide `README.md:43`). Eine abgebrochene
  Pagination überschreibt nie einen guten Cache (M8). Bei Parse-Fehler:
  alte Datei behalten, Fehler loggen.
- **ETag:** falls der Provider `ETag` liefert (OpenRouter zu prüfen, E3),
  bedingtes `If-None-Match` — 304 ist der billigste Refresh-Pfad. Wo die
  Doku nichts sagt, nicht annehmen.

## M4 — Offline-Fallback-Stufen und die „immer sichtbar“-Regel (S, Nutzen hoch)

- **Fundstelle:** `AgentModel.provider_models` erinnert je Provider die
  zuletzt benutzte ID (`models.rs:131-191`); `Provider::default_model()`
  (`models.rs:60-68`) ist der Built-in-Seed je Provider.
- **Merge-Regel (Picker-Liste, von oben nach unten):**
  1. aktuell konfigurierte ID des Agenten (auch wenn kein Katalog sie kennt),
  2. frische/stale Cache-IDs des Providers,
  3. `provider_models`-Erinnerungen dieses Agenten,
  4. `default_model()` des Providers.

  Duplikate fallen weg; fehlender Katalog degradiert die Liste auf
  Stufen 1+3+4 — das ist exakt der heutige Zustand, nur sichtbar gemacht.
- **Markieren statt verbieten:** eine konfigurierte ID, die im frischen
  Katalog **nicht** vorkommt, bekommt ein Detail wie „nicht im aktuellen
  Katalog“ — Warnung ja, Überschreiben/Auto-Wechsel nein. Das ist der
  410-Fall aus `client.rs:415-416`, nur eine Stunde früher erzählt.
- **Kein Fetch beim Start (Offline-Promise):** App-Start und Welcome-
  Pfad bleiben netzfrei. Der erste Fetch passiert frühestens beim Öffnen
  eines Modell-Pickers — oder nie, wenn der Nutzer nie einen öffnet.
- **Aufwand/Risiko:** S / niedrig. Reine Merge-Logik am Picker-Eingang,
  unit-testbar ohne Netzwerk (Mock-Liste genügt).

## M5 — Cloudflare-Adapter über die v4-Model-Search (M, mittel, Permission-Risiko)

- **Fundstelle:** Inferenz läuft über die OpenAI-kompatible Base
  (`client.rs:380-389`); die Katalog-API ist ein anderer Pfad auf
  derselben Host-Familie (`api.cloudflare.com/client/v4`). Token +
  Account-ID liegen bereits in der Config (`model/config.rs:116-125`,
  Env-Kette `config.rs:104-114`) — der Adapter braucht **keine** neuen
  Credential-Felder, aber möglicherweise eine **weitere Permission** auf
  demselben Token („Workers AI Metadata Read“).
- **Request-Form:** `GET /accounts/{account_id}/ai/models/search` mit
  `task=Text Generation` (sonst stehen Embeddings/Images in der Chat-
  Modellliste), `per_page=100`, `page=`-Loop bis `result` kürzer als
  `per_page` ist oder eine Seitenobergrenze erreicht ist. Ob
  `hide_experimental=true` der richtige Default ist, entscheidet E2
  (eine zu aggressive Vorauswahl versteckt Modelle, die der Nutzer will).
- **ID-Mapping ungeklärt:** die Referenz deklariert die Item-Form als
  `unknown`; erst E2 zeigt, ob `name`/`author` direkt `@cf/<author>/<name>`
  ergeben oder ob `format=openrouter` die passenden IDs gleich mitliefert.
  Bis dahin kein Mapping raten — das ist der einzige harte Parser-Unbekannte
  im ganzen Paket.
- **Fehlerpfad zuerst bauen:** 401/403 (Permission fehlt) ist hier der
  Normalfall auf falsch scopierten Inferenz-Tokens, kein Ausnahmefall.
  Verhalten: Cache/Seed zeigen (M4), eine Log-Zeile „Cloudflare-Katalog
  nicht lesbar (Permission Workers AI Metadata Read fehlt?)“, kein
  Modal, kein Retry-Sturm.
- **Aufwand/Risiko:** M / mittel — mittel wegen Permission **und** Shape,
  nicht wegen der Mechanik. Deshalb nach M6, nicht davor.

## M6 — Google-Adapter mit PageToken-Loop und ID-Mapping (M, Nutzen mittel)

- **Fundstelle:** Code-Base `…/v1beta` (`wire_flags.rs:10`) wird heute nur
  für `POST /interactions` genutzt (`google.rs:129-132`); `GET /v1beta/models`
  liegt auf derselben Base.
- **Loop:** `pageSize=1000` (Maximum), danach `pageToken=nextPageToken`
  bis das Feld fehlt; Seitenobergrenze als Leitplanke (M8). Auth über
  denselben Header wie der Chat-Pfad (`x-goog-api-key`, `google.rs:124`) —
  kein `?key=` in URLs, wo es sich vermeiden lässt (URLs landen in Logs).
- **ID-Mapping ist der eigentliche Befund:** die Liste liefert
  `name=models/<id>` **und** `baseModelId=<id>`; der Code-Default
  (`gemini-3.5-flash`, `models.rs:65`) ist die nackte Form. Der Adapter
  muss `baseModelId` als ID übernehmen (Fallback: `models/`-Prefix von
  `name` strippen) und `displayName` als Picker-Label.
- **Filter clientseitig:** `supportedGenerationMethods` enthält u. a.
  `generateContent`-Familien; ob die Interactions-API dort als eigene
  Methode auftaucht, klärt E4. Bis dahin **nicht** hart filtern — alle
  Modelle mit `baseModelId` listen, der Picker-Filter des Nutzers tut den
  Rest. Zusatzfelder (`inputTokenLimit`, `thinking`) sind wertvolle
  `detail`-Texte, aber optionale.
- **Aufwand/Risiko:** M / niedrig. Standard-Pagination, ein Mapping.

## M7 — Refresh-Trigger ohne Polling (S–M, Nutzen mittel)

- **Grundsatz:** kein Timer, kein Polling, kein Fetch beim Start (M4).
  Die Liste ist ein Anzeige-Artefakt; sie muss nie „aktuell sein“, sie
  muss nur **beim Öffnen gut genug** sein.
- **Trigger im Einzelnen:**
  1. **Picker-Open bei stale/leer** (SWR, M3) — der Hauptpfad.
  2. **Expliziter Refresh-Key im Picker** — Nutzeraktion schlägt jede TTL;
     Key-Kollision mit bestehenden Belegungen vorher prüfen (Settings-
     Overlay hat eigene Shortcuts).
  3. **Provider-Wechsel** am Agenten (`Provider::cycled`/
     `switch_provider`, `models.rs:56-58,179-191`): Ziel-Provider zählt
     ab da als stale, egal wie frisch sein Cache ist — der Nutzer signalisiert
     „ich will dies sehen“.
  4. **Key-Wechsel** (Secret-Feld geändert/gesetzt): Cache dieses
     Providers verwerfen. Env-Keys kann die UI nicht sehen (sie zeigt
     „read-only“, `settings_defs.rs:292-299`) — Env-Wechsel wirkt erst
     nach Neustart, das ist akzeptabel und wird so dokumentiert.
  5. **410 im Chat** (`GONE_410_HINT`-Pfad): Cache des Providers auf
     stale setzen + Toast. Nächster Picker-Open aktualisiert; der Lauf
     selbst ändert kein Modell.
- **Concurrency-Vertrag:** Fetch ist Background-Arbeit — `tokio::spawn`,
  Rückmeldung ausschließlich über eine neue `AppEvent`-Variante
  (AGENT.md §4-Rezept `AGENT.md:143-144`: Variante in `model.rs`,
  Handling in `app/mod.rs`). Spiegelt das Update-/Auth-Muster der App:
  Worker-Senders berühren kein `App`-Feld, die UI faltet das Event ein.
  Erstausbau **ohne** Remote-Protokoll-Erweiterung (lokale
  Settings-Anzeige; kein Lockstep mit Relay nötig).
- **Single-Flight:** ein In-Flight-Flag je Provider im App-State. Picker-
  Open bei laufendem Fetch startet keinen zweiten; expliziter
  Refresh-Key währenddessen ist ein No-Op mit Sichtbar-Feedback
  („aktualisiere …“). Kein `std::sync::Mutex` über `.await` (AGENT.md
  §2.3) — Flag + Event genügen.
- **Scheduler-Trennung:** Katalog-Fetches laufen **nicht** über den
  Provider-Scheduler der Chat-Requests (`rate_limit`-Gate, vgl. `llm.md`
  #6/#7) und nicht über eine `ClientSet`-Lane. Ein eigener schlanker
  reqwest-Call pro Provider; sonst blockiert ein Update-Stecker einen
  Übersetzungs-Lauf oder umgekehrt.

## M8 — Größen- und Fehler-Leitplanken (S, Nutzen mittel)

- **Body-Cap:** Antwort > ca. 2 MB verwerfen (OpenRouter warnt selbst vor
  „several hundred KB“ ungefiltert; 2 MB ist großzügige Oberkante, Entwurfswert).
  Kein Streaming-Parser für eine Liste.
- **Flacher Retry:** maximal 2 Versuche mit kurzem festem Abstand —
  Vorbild ist der Decisions-Transport (`decisions.rs:34`,
  `MAX_SEND_ATTEMPTS = 2` mit der Begründung „Fallback liegt gleich daneben“).
  Die tiefe Chat-Retry-Leiter (`RetryPolicy`) ist für Kataloge falsch:
  sie würde einen Settings-Klick in einen Minuten-Fetch verwandeln.
  429: `Retry-After` einmal respektieren, dann aufgeben und Cache zeigen.
- **Timeout:** 10 s Gesamtbudget je Provider-Fetch (Entwurfswert);
  Picker blockiert nie (M3), also darf der Fetch langsam scheitern.
- **Teil-Pagination nie cachen:** HTTP-Fehler, Parse-Fehler oder
  Body-Cap auf Seite 2 verwerfen die **gesamte** frische Antwort; der alte
  Cache bleibt (M3-Schreibregel). Eine halbe Liste ist schlechter als eine
  alte ganze.
- **Fehler sichtbarkeitsarm melden:** eine Log-Zeile (Activity Log) +
  optionaler Picker-Hinweistext („Katalog vom <Datum>, Aktualisierung
  fehlgeschlagen: 403“). Kein Modal, kein Toast-Sturm pro Provider.
- **Aufwand/Risiko:** S / niedrig — fast alles Konstanten + ein
  Abbruch-Pfad im Adapter.

## M9 — TypeSafe-Liste nur fürs Gate-Feld (S, Nutzen niedrig)

- **Fundstelle:** `GET https://api.typesafe.ai/v1/models` liefert
  `{models: [{name, description, release_date}]}` — winzig, stabil,
  Bearer-Auth mit dem vorhandenen TypeSafe-Key (`config.rs:102`).
- **Platzierung:** ausschließlich als Quelle für das System-One-Gate-
  Modellfeld (`GateModel`, `settings_defs.rs:60-61`), **nicht** im
  Agenten-Picker: Decisions-Modelle sind `Provider`-fremd mit Absicht
  (`models.rs:320-323`, „can never drive an agent“). Jev-via-OpenRouter
  (Default `typesafe/jev-1.13`) bleibt Freitext — `output_modalities=
  decisions` auf dem OpenRouter-Katalog ist eine `[INFERENCE]`-Quelle,
  nicht der Mühe wert, solange das Feld ein Zweit-Feld ist.
- **Aufwand/Risiko:** S / niedrig, aber auch niedriger Nutzen: ein
  Alias (`jev-latest`) genügt fast immer. Nur mitnehmen, wenn M1s
  Cache-Infrastruktur ohnehin steht (derselbe File, Eintrag
  `type-safe-decisions`).


## Experimente (vor dem Bauen, in dieser Reihenfolge)

Jedes Experiment ist klein, nutzt keine Keys außerhalb der lokalen
Config und hinterlässt nur Notizen (Status, Byte-Größe, Feldnamen —
nie Keys, nie volle Kataloge im Repo).

### E3 — OpenRouter-Katalog vermessen (kein Key nötig, S)

  `GET https://openrouter.ai/api/v1/models?output_modalities=text&limit=1000`
  ohne Auth und mit gespeichertem Key: Byte-Größe, Dauer, `ETag` vorhanden?,
  `data[].supported_parameters` enthält `tools`?, sind die Code-Defaults
  (`google/gemini-3.5-flash` u. a.) enthalten? Entscheidet `limit`-Strategie
  und ob ETags tragen (M1/M3).

### E1 — OpenCodeGo-Shape gegen den vorhandenen Live-Test (S)

  Den ignorierten Test `live_opencodego_lists_models_without_env_var`
  (`tests.rs:69-89`) in einer Session auf Body-Shape erweitern (nur
  Feldnamen/Anzahl ausgeben): `data[].id` vorhanden?, Session-Header für
  `/models` erforderlich oder optional?, Größenordnung, `auto`-Einträge?
  Entscheidet M1-Parser-Form für Zen Go.

### E5 — Tokenrouter-Host + Shape klären (S, braucht gespeicherten Key)

  `GET /v1/models` gegen `api.tokenrouter.com` (Code-Base) mit Bearer:
  200 + Shape? `auto`-Pseudo-Modelle enthalten? Danach dieselbe Frage an
  `api.tokenrouter.io` nur falls `.com` fehlschlägt. Klärt die
  Host-Diskrepanz (s. API-Tabelle) vor jeder Code-Zeile. Ohne Key:
  Minimalprobe ohne Auth dokumentiert nur 401 — nicht genug; dann bleibt
  M1-Tokenrouter bis zum Owner-Test **ausgeklammert**, statt geraten.

### E4 — Google-Pagination + Methodennamen (S, braucht Google-Key)

  `GET /v1beta/models?pageSize=1000` mit Header: Seitenzahl bis
  `nextPageToken` leer, `baseModelId` für die Code-Defaults,
  `supportedGenerationMethods`-Werte (kommt „interactions“ o. ä. vor?).
  Entscheidet M6-Filterfrage.

### E2 — Cloudflare-Permission + Item-Shape (S, Owner-Aktion)

  Mit dem Inferenz-Token: `GET …/ai/models/search?task=Text%20Generation&per_page=5`
  → 200 oder 403? Falls 200: Feldnamen eines Items notieren, Mapping auf
  `@cf/<author>/<name>` gegen `@cf/meta/llama-3.1-8b-instruct` prüfen,
  `format=openrouter`-Gegenprobe. Entscheidet, ob M5 ein Adapter (M) oder
  eine Permission-Doku plus Fallback (S) ist.

### E6 — Picker mit 1000 Items (S, ohne Netzwerk)

  Synthetische 1000er-Liste (OpenRouter-Form) durch `picker::filter` +
  Render: Scroll-/Filter-Verhalten, Snapshot der `detail`-Spalte.
  Billigste Form: bestehende Snapshot-Tests der TUI mit Fixture-Liste.
  Entscheidet, ob M2 eine Obergrenze („erste 200 + Filterpflicht“)
  braucht oder nicht.

### E7 — 410-Stale-Markierung ohne Live-Lauf (S, Unit-Ebene)

  Mock-Client (Bestand, `src/llm/providers/mock.rs`) liefert 410 für ein
  Modell: wird der Provider-Cache als stale markiert und der Hinweis aus
  `client.rs:415-416` ausgelöst, ohne dass ein echter Chat startet?
  Prüft Trigger 5 aus M7 deterministisch und offline.


## Abhängigkeiten und empfohlene Reihenfolge

1. **E3 + E1 + E5** (drei billige Probes, entscheiden M1 komplett) —
   ohne sie wird der Parser geraten.
2. **M8 + M3 + M4** als Gerüst (Cache-File, TTL, Merge-Regel, Fehlerpfade)
   — testbar rein mit Fixtures/Mocks, ohne einen einzigen Live-Call.
3. **M1 + M2** (Adapter + Picker-Einstieg) — der sichtbare Nutzen.
4. **M7-Trigger** in der Reihenfolge 1→3→2→4→5 (410-Markierung zuletzt,
   weil sie E7 braucht).
5. **E4 → M6**, **E2 → M5** — je Provider ein eigenes, unabhängiges Paket;
   keines blockiert 2–4.
6. **M9** opportunistisch am Ende.

## Bewusst keine Idee (geprüft, verworfen)

- **Fetch beim App-Start / periodisches Polling:** bricht die Offline-
  Start-Eigenschaft (Welcome-/Sample-Pfad ohne Key), kostet bei jedem
  Start Latenz, und die Liste veraltet trotzdem zwischen den Starts.
  Lazy beim Picker-Open (M3/M7) ist strikt besser.
- **Katalog in `config.json` einbetten:** bläht die 0600-Datei mit
  Key-Nachbarschaft auf, erzeugt Migrations-Drift bei jedem
  Schemawechsel und vermischt Nutzer-Settings mit Fremddaten. Eigenes
  File, eigener Lebenszyklus (M3).
- **`category=translation` als OpenRouter-Vorfilter:** die Doku sagt
  selbst, `category` sei eine Top-20-Nutzungsshortlist und mit
  `limit/offset/supported_parameters` unkombinierbar — als Katalog-Ersatz
  ungeeignet. Clientseitig filtern statt serverseitig raten.
- **Startzeit-Validierung aller `ModelSet`-Modelle gegen den Katalog:**
  würde Offline-Starts fehlschlagen lassen und bei jedem Katalog-Hickup
  falsche Alarme erzeugen. Stattdessen: Sichtbarkeits-Badge im Picker
  (M4), Entscheidung bleibt beim Nutzer.
- **Decisions-Modelle in den Agenten-Picker mischen:** TypSafe/Jev sind
  kein `Provider` (`models.rs:320-323`) und können keinen Agenten treiben.
  Zwei Welten, zwei Felder (M9).
- **Einen generischen „alle Provider“-Batch-Fetch auf Settings-Open:**
  feuert bis zu acht Requests, deren Fehlerquellen (403 bei Cloudflare,
  fehlender Google-Key) der Nutzer nicht gewählt hat. Gefetcht wird der
  Provider des Feldes, das geöffnet wurde — nicht mehr.

## Offene Punkte, die nur ein Experiment oder der Owner klären kann

| # | Frage | Klärt |
|---|---|---|
| 1 | Tokenrouter: `.com` vs `.io`, Katalog-Shape, `auto`-Items | E5 |
| 2 | OpenCodeGo-`/models`: Header-Pflicht, Feldnamen, Pagination | E1 |
| 3 | Cloudflare-Item-Shape + Token-Permission „Metadata Read“ | E2 |
| 4 | Google-`supportedGenerationMethods` für den Interactions-Pfad | E4 |
| 5 | OpenRouter-`ETag`/304-Verhalten + tatsächliche Body-Größe | E3 |
| 6 | Picker-UX bei 1000 Items (Scroll, Filter-Lag) | E6 |
| 7 | Refresh-Key ohne Kollision mit Overlay-Shortcuts | M7 (Code-Lektüre im Bau) |

## Quellen

Code (Basis `main` @ `32a764f`): `src/model/models.rs`,
`src/llm/client/wire_flags.rs`, `src/llm/client.rs`,
`src/llm/client/client_set.rs`, `src/llm/client/tests.rs`,
`src/llm/decisions.rs`, `src/llm/providers/google.rs`, `src/config.rs`,
`src/app/flows/settings_defs.rs`, `AGENT.md` §2.3/§4.

Research: `ai-guide/research/llm.md`, `ideas-llm-2026-12-11.md`,
`ideas-tui-2026-12-11.md`, `app.md`. Styleguide:
`ai-guide/styleguide/README.md` + `rust-styleguide.md` (atomare Writes,
≤700-LOC-Grenze für den neuen Fetch-Service als eigenes Modul).

Externe Primärdoku (gelesen 2026-12-12): OpenRouter API-Referenz
„List all models and their properties“; Cloudflare API-Referenz
„Model Search“ (`GET /accounts/{id}/ai/models/search`); Google AI
Studio API-Referenz „Listing models“ (`GET /v1beta/models`, `pageSize`/
`pageToken`); TypeSafe-Doku „List models“ (`GET /v1/models`);
TokenRouter-Doku „Models & routing“ (`GET /v1/models`, key-gefilterter
Katalog; Host `.io` in der Doku vs. Code-Base `.com` — s. E5).
