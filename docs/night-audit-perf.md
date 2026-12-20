# Nachtschicht W2 — Pipeline-Audit A: Performance / Durchsatz (READ-ONLY)

Unabhängiger zweiter Blick auf die Hauptpipeline, Winkel **Geschwindigkeit/Durchsatz**
(Qualität prüft W3 parallel; Überschneidungen nur markiert). Keine Code-Edits, keine Läufe,
keine API-Calls. Messdaten read-only aus dem echten Bookshelf-Lauf; im Report nur IDs,
Zeiten, Zähler, Datei:Zeile — keine Buchtexte, keine Secrets.

- Arbeitsbaum-Basis bei der Durchsicht: `4c01a7a` (Merge webui-tweak3) auf
  `Malte-Dzierzon/night-audit-perf`. Der Dispatch nannte `66ae789`; Zeilennummern unten
  gelten für den vorgefundenen Baum.
- Gelesene Verträge: `AGENT.md` §2/§3, Skills `shoya-bus-forensics`, `shoya-pipeline-bench`.
- Code-Pfad: `run_volume_chapters[_parallel]` → `process_chapter_watched` →
  `prepare_chapter` → `run_chapter_presync[_inner]` (structured Scanner-Kette) →
  Snapshot → Pool (`process_chapter_parallel` / `translate_chunk_parallel_worker`) →
  Guard + Repair → geordneter Flush/Commit → `finish_chapter` (Coherence, Curator).

## 1. Messbasis (und ihre Grenzen)

Datenquellen:

| Quelle | Was |
|---|---|
| `~/.config/honya/debug-bus.jsonl` + `.1` (global, kein Per-Projekt-Bus) | Pro LLM-Call: Agent, Modell, Kapitel/Chunk/Attempt, `duration_ms`, `ttft_ms`, Tokens, ok/Error |
| `…/Vol_01/telemetry.jsonl` im Bookshelf-Projekt | Pro Chunk-Zeile: Gen-/Repair-/Guard-/Queue-Zeiten, Attempts, Retry-Ursachen, AIMD-Slots, Findings-Zähler |
| `session-*.log` (2 Stück, 19.12.) | nur Keyword-Zähler (keine Inhalte zitiert) |
| `tm-stats.jsonl` | TM-Hits/Misses/Fuzzy-Queries |
| `~/.config/honya/debug.log` | `think=`-Zeilen des OpenRouter-Transports (Reasoning-Dauer pro Streaming-Call) |

Segmentierung: Der globale Bus enthält Fremdstarts (u. a. ein reiner Window-Scan-Start
15:59–16:13, 44 Calls, ohne Kapitelbezug zum Bookshelf-Lauf). Segmentiert wurde über
>120 s Lücken zwischen `llm_finished`-Zeitstempeln (ID-Resets sind bei parallelen
fertigwerdenden Calls nicht monoton und taugen hier nicht):

| Segment | Zeit (19.12.) | Wall | Calls | Fehler | Einordnung |
|---|---|---|---|---|---|
| S0 | 15:59–16:13 | 14,5 min | 44 | 0 | Fremdstart (nur window-scan), **nicht** Bookshelf — verworfen |
| S1 | 17:00–17:39 | 38,4 min | 380 | 0 | Bookshelf Session 1 (`pid2189246`), nach ~7 min Bible-Map abgebrochen; nur ~5 Translator-Calls |
| S2 | 18:53–21:17 | 143,9 min | 993 | 0 | Bookshelf Session 2 (`pid2301733`), der saubere Hauptlauf (Kapitel ~4–52) |
| Tail | 21:20–22:32 | ~72 min | 41 | 41 | Alle verbliebenen Calls schlagen fehl (Kapitel 50–54); abgebrochener Restlauf |

Alle Zahlen unten stammen, wenn nicht anders markiert, aus **S2** (sauber, 0 Fehler,
0× 429/5xx in der Telemetrie) plus Telemetrie-Haupt-`run_id` (214 Chunk-Zeilen,
Kapitel 2–53, Spanne 3,06 h inkl. Tail). Concurrency wurde aus Call-Intervallen
`[ts−duration, ts]` rekonstruiert. **Call-Summe ≠ Wall:** S2 Call-Summe ≈ 376 min bei
143,9 min Wall → mittlere Concurrency 2,6 (max 6).

Messwiderspruch TTFT (aufgelöst, kein Widerspruch): Bus-`ttft_ms` (Mittel 0,57 s) misst
bis zum ersten Delta **inkl. Reasoning** (`debug/bus.rs:500-505`, `first_delta`).
Telemetrie-`ttft_ms` (Median 21,1 s) misst bis zum ersten **Content**-Delta
(Watchdog-`feed_stream` nur auf Content-/Thought-Deltas,
`agents/pipeline/attempt.rs:721-731`; Reasoning-Deltas pingen nur, Z. 725-727).
Differenz ≈ Reasoning-Zeit vor dem ersten Inhalt — unabhängig bestätigt durch die
Transport-`think=`-Instrumentierung (`llm/client/openrouter.rs:417-431,501-514`):
`debug.log` Median **17,6 s** `think=` über 425 Streaming-Calls, Summe **2,08 h**.
Wo Code-Verdacht und Messung widersprächen, steht das ausdrücklich dabei (§4, P2-10).

### S2-Aggregat pro Agent (Call-Summe 376 min, Wall 143,9 min)

| Agent | Calls | Ø | p50 | Call-Summe | Anteil | Prompt-Tok (Σ) | Completion-Tok (Σ, Ø) | Cached |
|---|---|---|---|---|---|---|---|---|
| translator | 385 | 22,8 s | 21,9 s | 146,4 min | 38,9 % | 1.516.363 (Ø 3.938) | 2.029.826 (Ø 5.272) | 787.008 (52 %) |
| union-classification | 141 | 26,8 s | 26,3 s | 62,9 min | 16,7 % | 273.926 | 918.861 (Ø 6.516) | 22.848 |
| curator | 91 | 35,7 s | 34,5 s | 54,2 min | 14,4 % | 373.011 | 704.018 (Ø 7.735) | 227.264 |
| window-scan | 71 | 43,5 s | 42,5 s | 51,5 min | 13,7 % | 121.502 | 772.682 (Ø 10.884) | 44.800 |
| coherence | 47 | 49,3 s | 43,2 s | 38,6 min | 10,3 % | 245.903 | 499.127 (Ø 10.619) | 33.024 |
| scanner-enrichment | 117 | 7,6 s | 5,3 s | 14,9 min | 4,0 % | 250.395 | 192.397 | 203.584 |
| orchestrator | 132 | 2,7 s | 2,0 s | 5,9 min | 1,6 % | 336.788 | 53.904 | 307.456* |
| prepass | 1 | 88,0 s | — | 1,5 min | 0,4 % | 17.267 | 32.768 (= Cap) | 0 |
| style-refine | 8 | 1,6 s | 1,5 s | 0,2 min | 0,1 % | 2.129 | 2.400 | 64 |

\*Orchestrator-Prompt-Tokens enthalten große Cached-Anteile (Tool-Loop-Metadaten-Turns).

Telemetrie (Hauptlauf, Kapitel ≤49, 189 Chunk-Zeilen, 47 Kapitel, Ø 4,02 Chunks/Kapitel):

- Attempts: 1× bei 28 Chunks, **2× bei 130 (69 %)**, 3× bei 29, 4× bei 2.
- Outcomes: `needs_review` 116 vs. `committed` 73 — die Mehrheit endet trotz Repair im Review.
- `gen_duration_ms` Σ 145,8 min, davon **`repair_ms` Σ 51,5 min (35 %)**.
- Retry-Ursachen (alle 218 Zeilen): `guard_repair` in 149 Zeilen, `length_truncation`
  in 39, `stall` in 11. Mechanical-Findings Σ 200. 429/5xx je 0, Stalls 13.
- `queue_wait_ms`: Σ 41,2 min; >10 s bei 68/189 Chunks (Semaphore-Warten, s. P0-3).
- `guard_ms`: Median 1 ms, p95 4 ms → der mechanische Guard selbst ist **kein** Kostentreiber.
- Bus-Translator nach Attempt: att1 pt Ø 3.483 / ct Ø 5.604 / 24,7 s (n=191);
  att2 pt Ø **4.359** / ct Ø 4.813 / 20,2 s (n=161); att3 pt Ø 4.489 (n=31).

Concurrency-Rekonstruktion S2: Translator **max 3, zeitgewichtet Ø 2,43**;
Presync-Kette (window+union+scanner) Ø 1,30, max 3; Curator+Coherence Ø 1,56, max 2;
alle Agenten Ø 2,60, max 6. Überlappung mit ≥1 Translator-Call: Presync nur
**117/329 Calls**, Curator/Coherence nur **25/138 Calls**.

### Wall-Zerlegung pro Kapitel und Hochrechnung (Zielbild des Owners)

S2: 143,9 min / 47 Kapitel ≈ **184 s Wall pro Kapitel** (Call-Summe ≈ 480 s/Kapitel:
Translator 187 s, Union 80 s, Curator 69 s, Window 66 s, Coherence 49 s, Scanner 19 s,
Orchestrator 8 s).

- Owner-Ziel „~200 Kapitel in ~11 h deutlich unterbieten": 11 h / 200 = **198 s/Kapitel**.
  Sauber gefahren liegt der Ist-Wert (184 s) knapp darunter — **ohne jede Störungsreserve**.
  Mit Session-1-Verlust (38 min für ~0 Kapitel) und Tail (72 min für ~3 Kapitel) war der
  reale Bookshelf-Schnitt 52 Kapitel in ~5,5 h Brutto ≈ **380 s/Kapitel**.
- Zielinterpretation „deutlich unterbieten" (Annahme: ≤5,5 h für 200 Kapitel = 99 s/Kapitel)
  braucht ≈ **1,9×** gegen den sauberen Ist-Wert.
- 1618-Kapitel-Roman, sauber linear fortgeschrieben: 1618 × 184 s ≈ **82,7 h**.
  Nichtlineare Posten (TM-Quadratik P0-4, wachsende Glossar-/Charakterdateien beim
  Snapshot-Load) kommen dazu; Störungsrunden (P1-8) sind im linearen Wert nicht enthalten.

**Urteil in einem Satz:** Die Wandzeit eines Kapitels ist heute zu ~35–40 % Translator-Stream
(Modell-Latenz, hart durch 3 Permits gedeckelt) und zu ~45–55 % Presync-Kette
(window/union/scanner) plus Coherence/Curator am Kapitelende — und diese Blöcke laufen
gemessen weitgehend **nacheinander** statt überlappt (Lane-Semantik, s. P0-1), obwohl die
Treiber genau dafür Overlap-Mechanismen gebaut haben (Ahead-Presync, parallele Kapitel).

## 2. Priorisierte Fixliste

### P0 — gemessene Wandzeit, größter Hebel

#### P0-1 Presync-Kette seriell + Background-Lane erstickt den vorgesehenen Overlap

- **Stufe:** Kapitel-Presync (structured Scanner-Kette), vor der Chunk-Phase.
- **Code:**
  - Fenster-Extraktion ist parallel (`buffered(WINDOW_PARALLELISM=3)`,
    `presync_structured/window_scan.rs:55,530-541`) — gut.
  - **Klassifikation ist eine serielle Schleife** über Batches à 40 Kandidaten
    (`presync_structured/union_scan.rs:219-263`, `for batch in &batches[..taken]`),
    Ø 26,8 s pro Batch, ~3 Batches/Kapitel ⇒ ~80 s/Kapitel seriell.
  - **Enrichment ebenfalls strikt seriell**, inkl. Re-Batch pro Batch
    (`presync_structured/scanner.rs:321-404`, `send_batch` + Rebatch Z. 364);
    ein Fehlschlag bricht die ganze Stufe ab (Z. 329-333).
  - Die Kette selbst ist dreistufig seriell: Extraction → Klassifikation → Enrichment
    (`union_scan.rs:292-385`).
  - **Lane-Semantik:** Background-Calls warten, solange irgendein Translation-Call
    aktiv ist (`llm/client/rate_limit.rs:151-156`: Poll alle 5 ms auf
    `translation_active == 0`). Der Guard wird pro Presync-Lauf gehalten
    (`window_scan.rs:719-733`, analog `union_scan.rs:442`, `scanner.rs:496,732`) mit
    Timeout = `cfg.timeout()` (180 s); Timeout ⇒ ganzer Presync „skipped/failed".
    Damit kann der Ahead-Presync des Parallel-Treibers
    (`flow/volume.rs:660-676`, Kommentar „running for the next chapter behind the
    window") während der Chunk-Drain-Dauer praktisch nicht vorankommen — er läuft
    erst in den Lücken zwischen den Kapiteln. Der Translation-Guard wird im Pool pro
    Chunk über Attempts+Repair gehalten (`pool.rs:346`), sodass `translation_active>0`
    fast die ganze Drain-Zeit gilt.
  - Foreground-Wiederholung: Ist ein Background-Presync nicht `covered`, läuft die
    volle Kette im Kapitelvordergrund erneut (`flow/chapter.rs:824-833`,
    `presync.rs:791-862`). Häufigkeit im Lauf aus dem Bus nicht exakt zählbar
    (s. §5), Code-Pfad sicher vorhanden.
- **Messwert:** Presync-Kette Fenster+Union+Scanner = 329 Calls, 129,3 min Call-Summe
  (34,6 % von S2), Ø 165 s Call-Summe pro Kapitel; Überlappung mit Translator nur
  117/329 Calls (36 %). Extremwert Kapitel 1 in S2: 13 Union-Calls in Folge,
  Σ ≈ 452 s (~7,4 min Wandzeit allein für Union in Kapitel 1, danach erst Translation).
  In S1 (abgebrochene Session) dasselbe Muster: Fenster 55 Calls Ø 44,8 s vorweightig.
- **Fix (klein, ohne Qualitätsverlust):**
  1. `classify_candidates` und `enrich_candidates_capped` auf `buffered(k)` umstellen
     (Muster existiert bei der Fenster-Extraktion; Apply/Reconciliation bleibt seriell
     im konsistenten Merge-Schritt, Ergebnisse werden in Batch-Reihenfolge konsumiert).
  2. Background-Lane für Presync von „exklusiv warten, bis Translation 0 ist" auf ein
     permanentes Background-Budget umstellen: Presync bekommt z. B. 1–2 eigene
     Dauer-Permits (Concurrency-Cap statt Exklusivität), Translation behält Priorität
     nur über den In-Flight-Cap des Schedulers. Alternativ Guard-Timeout auf wenige
     Sekunden senken und bei Busy **nicht** als `failed` werten, sondern Ergebnis
     `uncovered` lassen (Foreground-Wiederholung existiert schon) — spart die
     180-s-Wartezeit pro blockiertem Presync.
- **Erwarteter Effekt:** Presync-Wandzeit −50…70 % ⇒ Kapitelwall S2 −30…45 %
  (Größenordnung aus Call-Summe 129 min bei heute ~⅓ Überlappung).
- **Risiko:** Lexikon-Schreibreihenfolge — durch serielles Apply im Merge beherrschbar;
  Provider-Contention steigt (Gesamt-Concurrency 6 wurde in S2 bereits fehlerfrei
  gefahren). Qualitätsrisiko: keines, solange Apply-Semantik identisch bleibt.

#### P0-2 Guard-Repair bezahlt einen zweiten Voll-Call pro Chunk (größte Einzelursache der Retry-Rate)

- **Stufe:** Chunk-Translation im Pool (GuardFallback) — nach dem Guard-Fehlschlag.
- **Code:** Bei Guard-Fehlern baut der Pool ein Repair-`TranslatorInput` über
  `translator_input(...)` mit **Volllchunk + vollem Reference-Kontext** und fährt einen
  kompletten zweiten Translator-Call (`pool.rs:526-562`), auch wenn der Repair-User-Text
  schmal ist: Der Span-Pfad (`pool.rs:497-525`, `dialogue_span_plan`/`span_repair_plan`)
  verengt nur die User-Nachricht, der Rest des Prompts (Stil/Bibel/Glossar-Referenz/Chunk)
  bleibt voll. Nur **ein** Repair pro Chunk (`return result` danach, `pool.rs:680`),
  bei weiterem Fehlschlag → `needs_review`. Span-Splice danach nur Paragraph `p_idx`.
  Das Repair-Modell fällt auf den Reviewer zurück (`model/models.rs:312-314`); im
  Bookshelf-Config ist das derselbe Beam-Slot wie der Translator.
- **Messwert:** Telemetrie: `guard_repair` in 149/218 Chunk-Zeilen, `repair_ms` Σ 51,5 min
  = 35 % der Gen-Zeit (Kapitel ≤49); Attempts = 2 bei 69 % der Chunks. Bus: Attempt-2-Prompt
  Ø **4.359 Tok > Attempt 1 Ø 3.483** (Repair-Prompts sind größer, nicht kleiner),
  Attempt-2-Dauer Ø 20,2 s ≈ Voll-Übersetzung. Outcomes: 116 `needs_review` vs. 73
  `committed` — die Mehrheit der Reparaturen beseitigt die Fehler nicht (Ursache der
  Guard-Fehler selbst ist W3-Thema; hier zählt nur: der zweite Call wird trotzdem voll bezahlt).
- **Fix (klein):** Repair-Input auf das Span-Fenster begrenzen: `chunk_text` = nur
  Source-/Draft-Absatz des Plans (±1 Nachbarabsatz), Reference-Kontext auf die im Fenster
  vorkommenden Terme filtern, System/Bibel wie gehabt. Der schmale Repair-User-Text und
  die Splice-Logik existieren bereits — nur der Request-Bau muss folgen. Als zweiter
  Schritt (mit W3 abzustimmen): Repair nur für blockierende Fehlerklassen, Advisory
  bereits ausgeschlossen (`pool.rs:458-459`).
- **Erwarteter Effekt:** Repair-Call-Dauer −40…60 % ⇒ Translator-Wandzeit −5…12 %
  (Repair-Wallanteil bei Concurrency 2,43 ≈ 21 min von 144 min). Zusätzlich sinkt
  Prompt-Tokenvolumen pro repariertem Chunk um ~2.500 Tok.
- **Risiko:** Qualität — Span ohne Vollkontext kann Register-/Kontinuitätsfehler
  verpassen; durch Nachbarabsatz-Kontext und Re-Guard (`pool.rs:593-609`) abgefedert.
  Vorher an 2–3 Kapiteln A/B messen (Guard-Fehlerquote + Wall), W3 gibt die Qualitätsgrenze vor.

#### P0-3 Concurrency-Decke: `parallel_workers=3` volume-weit (Default), Translator max_conc=3 gemessen

- **Stufe:** Chunk-Pool-Disposition + AIMD-Semaphore.
- **Code:** Default `parallel_workers = 3`, Clamp 1–8 (`model/config.rs:243-245,333-335`);
  `parallel_chapters` Default 2, Clamp 1–4 (`config.rs:247-249`); das volumeweite AIMD
  startet mit `workers` Permits (`pool.rs:41-63`, `commit.rs:391-402`) — zwei Kapitel
  teilen sich also dieselben 3 Stream-Permits (bewusst, `flow/volume.rs:540-541`).
  Dispatch-Bound = workers+2 (`commit.rs:283-288`). Zusätzlich Stagger 400 ms
  (`config.rs:251-253`, `dynamic_dispatch_stagger_ms` `commit.rs:344-363`) — bei
  20-s-Calls vernachlässigbar, aber er wirkt pro Spawn.
- **Messwert:** Translator-Concurrency max **3**, zeitgewichtet Ø 2,43 (Auslastung der
  3 Permits ≈ 81 % — die Decke bindet, nicht das Warten). Telemetrie-`queue_wait_ms`
  p95 94 s (Worker stehen auf Permits). **0× 429/5xx in 993 Calls**; Gesamt-Concurrency
  bis 6 (inkl. Background) fehlerfrei. AIMD-Slots am Spawn: verfügbar {0:63, 1:42, 2:34, 3:50}.
- **Fix (kleinster Eingriff, reine Konfiguration):** `parallel_workers` 3 → 6 (Clamp 8)
  und `parallel_chapters` 2 → 3 testen; AIMD halbiert bei Druck selbst
  (`agents/runtime/aimd.rs:1-17`, Regrowth 45-s-Fenster), Rate-Limit-Gate existiert.
  Default-Anhebung erst nach einem 2-Kapitel-A/B unter Real-App.
- **Erwarteter Effekt:** Translator-Wandzeit 146 min/2,43 ≈ 60 min → bei ~4,8 Ø ≈ 30 min
  ⇒ **−20 % Gesamtwall** (wenn der Provider 6 Streams trägt; [INFERENCE] aus 0 Fehlerraten
  bei Concurrency 6 inkl. Background).
- **Risiko:** Provider-Limits des Owner-Accounts unbekannt; 429-Verhalten wird dann durch
  Scheduler-Gate + AIMD abgefedert, muss aber im A/B beobachtet werden.

#### P0-4 TM-Fuzzy-Suggest ist quadratisch und war im Lauf reiner Overhead (Skalierungs-KIP)

- **Stufe:** Pro cachebarem Translator-Versuch, vor dem Stream.
- **Code:** `translate_chunk_streaming_cached` ruft `suggest()` für **jeden** Attempt ohne
  Feedback (`agents/runtime/translator.rs:380-391`). `suggest` klont unter Lock **alle**
  Sources desselben Kontexts (`llm/translation_memory/fuzzy.rs:90-99`) und baut pro
  Kandidat ein frisches Trigramm-Set (`fuzzy.rs:114`); die Längen-Ratio-Vorfilterung
  (Z. 111-113) greift bei gleich langem Chunk-Material kaum. Scoring läuft lockfrei
  (gut konstruiert, Z. 83-89), aber die Arbeit ist O(Queries × Einträge × Textlänge).
  Exaktes `get()` ist billig (kurzer Lock, `store.rs:19,76-91`) — das Problem ist nur Suggest.
- **Messwert:** `tm-stats.jsonl`: 206 Fuzzy-Queries, **0 Kandidaten, 0 Hits, 206 Misses**
  über beide Sessions — bei 52 Kapiteln messbar null Nutzen, Kosten bei ~200 Einträgen
  noch vernachlässigbar.
- **Hochrechnung [INFERENCE aus der Code-Komplexität, nicht gemessen]:** 1618 Kapitel ≈
  6.500 Chunks ≈ 6.500 Einträge und ~6.500 Suggest-Calls; pro Query ~17 MB Source-Klon
  plus 6.500 Trigramm-Bauten ⇒ Sekunden CPU pro Query ⇒ Stunden CPU über den Lauf,
  rein für Null-Kandidaten.
- **Fix (klein):** Trigramm-Sets beim `store_with_source` im Metadaten-Satz mitpersistieren
  und per invertiertem Index (Trigramm → Keys) nur plausibile Kandidaten scoren; oder
  Suggest hinter eine Einträge-Schwelle/Obergrenze legen (z. B. nur bei < 2.000 Einträgen
  oder nur für kurze Quellen mit Wiederholungschance). Erster Schritt kann die Schwelle sein.
- **Erwarteter Effekt:** Heute ~0; bei 1618 Kapiteln Vermeidung von Stunden reiner CPU-Warte
  in der kritischen Translator-Startphase (Suggest läuft synchron vor dem Stream).
- **Risiko:** gering — rein additive Indexierung; Suggestions-Verhalten bleibt identisch.

### P1 — substanziell, teils mit W3 abzustimmen

#### P1-5 Reasoning frisst ~18 s jedes Translator-Calls (Effort-Pfad für opencode-go prüfen)

- **Stufe:** Alle Streaming-Calls (Translator, Repair; auch strukturierte Agenten).
- **Code:** `reasoning_param()` sendet `effort` nur, wenn konfiguriert
  (`model/models.rs:166-169`); Bookshelf-„translator"-Slot hat kein Effort-Feld ⇒ `None`.
  Für OpenRouter pinnt der Null-Effort-Pfad explizit Zero-Thinking auf dem Wire
  (Kommentar `model/models.rs:290-292`, `Effort::Off`-Logik in
  `llm/client/openrouter.rs:19,38`); ob der opencode-go-Pfad (`beam-contributor`)
  bei `None` ebenfalls abschaltet, geht aus dem Code nicht hervor. Der Transport
  misst `think=` getrennt und warnt selbst: „a gateway default could silently think
  even at zero effort" (`openrouter.rs:417-419`).
- **Messwert:** `debug.log`: `think=` Median **17,6 s**, Mittel 17,6 s, n=425, Σ 2,08 h.
  Translator-Dauer Ø 22,8 s bei ct Ø 5.272 — selbst wenn der gesamte Zieltext ~1.100 Tok
  ausmachte, blieben ~4.000 Tok/Call Nicht-Text (Reasoning + `thought_process`-Feld +
  JSON-Metadaten) [INFERENCE zur Zerlegung; gemessen sind think-Zeit und Gesamt-ct].
  Telemetrie-TTFT (erster Content) Median 21,1 s bestätigt die Größenordnung.
- **Fix (Messkampagne statt Code-Eingriff):** 2 Kapitel A/B mit explizitem
  `Effort::Off`/`Minimal` auf dem Translator-Slot (vorhandener Schalter
  `Effort::cycled`, `model/models.rs:125-133`) und `think=`/Wall vergleichen;
  falls der Wire-Pfad für opencode-go bei `None` denkt, `None` im Streaming-Pfad auf
  explizites Off abbilden. Zweiter Hebel: `thought_process`- Feldlänge im Schema begrenzen.
- **Erwarteter Effekt:** Falls Reasoning abschaltbar: Translator-Dauer −30…60 %
  (think-Anteil an der Call-Dauer ist seriell vor dem ersten Content, `openrouter.rs:503-507`).
- **Risiko:** Qualität (W3 entscheidet die Grenze); ggf. bricht ein Modell ohne Reasoning
  auf dem opencode-go-Weg mit 400 (Fallback existiert in `llm::client`, s. models.rs-Kommentar).

#### P1-6 Coherence + Curator seriell am Kapitelende (24,7 % Call-Summe, join auf dem Treiber-Pfad)

- **Stufe:** `finish_chapter` (Coherence awaited, `flow/chapter.rs:681-683`) und
  Curator-Join im Ordered-Commit (`flow/volume.rs:763-765`).
- **Code:** Coherence ist **1 Call/Kapitel über das ganze Kapitel**, seriell im
  Kapitel-Task awaited (`review.rs:406-470`, inkl. 500-ms-Ping-Budget bis `cfg.timeout()`).
  Der Curator wird am Kapitelende gespawnt (`chapter.rs:707`), aber im Parallel-Treiber
  beim Commit des Kapitels gejoint (`volume.rs:764`) — der Treiber-Loop kann in der
  Zeit nicht harvesten/refillen, und gepufferte Kapitel zählen gegen das Fenster
  (`window_allows_refill`, `volume.rs:467-469`). Curator scope ohne Kapitelattribution
  (`lore_curator.rs:225`) — Bus nennt Kapitel = None bei allen 91 Curator- und
  47 Coherence-Calls (Attribution-Lücke, s. §5).
- **Messwert:** Coherence 47 Calls Ø 49,3 s, ct Ø **10.619** (Issues-JSON sehr wortreich);
  Curator 91 Calls (~2/Kapitel) Ø 35,7 s, ct Ø 7.735. Zusammen 92,8 min Call-Summe (24,7 %),
  aber nur 25/138 überlappen einen Translator-Call — sie laufen faktisch in den Lücken.
- **Fix (klein):** Coherence wie den Curator spawnen (eigener Task, Join spätestens am
  nächsten Kapitelende — Findings sind advisory, `chapter.rs:678-680`); Curator-Join vom
  Treiber-Loop in einen Apply-Task mit eigener Queue verlagern (Reihenfolge bleibt über
  die Apply-Queue gewahrt). Coherence-Output per Schema/`max_tokens` deckeln (ct 10,6k
  für eine Issues-Liste ist auffällig; Request-Bau in `agents/context/coherence.rs:102`).
- **Erwarteter Effekt:** −15…25 % Kapitelwall (92,8 min Call-Summe größtenteils überlappbar).
- **Risiko:** Findings treffen QA später (akzeptabel, advisory-only); Lexikon-Apply-Reihenfolge
  muss über die Queue strikt bleiben.

#### P1-7 Restart zahlt Klassifikation/Enrichment erneut (kein Done-Cache für Union-Stufen)

- **Stufe:** Presync über Session-Grenzen.
- **Code:** Fenster-Extraktion hat einen persistierten Done-Cache
  (`window_done_hashes`/`persist_window_done`, `window_scan.rs:511,746`; `union_scan.rs:291,397`).
  Klassifikation und Enrichment haben **keinen** Cache — ihr Ergebnis (adjudizierte Surfaces)
  wird nicht persistiert. `PresyncOutcome.covered` wirkt nur in-session
  (`presync.rs:549-554`, `chapter.rs:824-833`).
- **Messwert:** Session 1 (38,4 min, 55 Fenster-Calls) abgebrochen ⇒ Session 2 zahlte u. a.
  Kapitel 1 Union erneut mit 13 Calls (~7,4 min Wandzeit, s. P0-1). Volume-Bible ist dagegen
  resumierbar (`digests.json`, `volume_bible.rs:39-49`) — in S2 korrekt 0 Bible-Calls.
- **Fix (klein):** Done-Cache analog zum Fenster-Cache: Hash aus (Kandidaten-Surfaces +
  Kontext-Version) pro Kapitel persistieren; bei covered-Treffer Klassifikation/Enrichment
  überspringen. Alternative: `adjudicated_surfaces` der Union persistieren und im
  Covered-Gate lesen.
- **Erwarteter Effekt:** pro Restart −5…10 min Presync-Wiederholung (bei 0 Kapitelfortschritt
  der abgebrochenen Session).
- **Risiko:** Stale-Cache bei geändertem Roster — Hash muss Roster-Stand/Versions einfalten
  (Muster: `window_hash` + Modell/System-Salt, `window_scan.rs:511`).

#### P1-8 Fehlerpfad multipliziert Wartezeit (Tail: 72 min für ~3 Kapitel)

- **Stufe:** Querschnitt — Client-Retry × Pipeline-Attempts × Watchdogs.
- **Code:** Transport: Infra-Holds ≤12× 5→60 s pro Call (`llm/client/retry.rs:43-55,210-223`,
  Kommentar: „≈ up to ~8 min worst-case wait per call"); 429 bekommt mind. 10 Versuche
  (`retry.rs:28,110-116`); Backoff-Cap aus Config (Bookshelf: `retry_attempts=3`,
  `retry_cooldown_secs=20`). Darüber: Pipeline-`max_attempts=3` (+Repair), Fenster-Retry
  1× pro Fenster (`window_scan.rs:532-538`, auch bei Timeouts), Kapitel-Retranslates ≤2
  (`flow/chapter.rs:151-205`), Pool-Partial-Retry (`chapter.rs:451-542`).
  Aktiver Translator-Call wird erst bei `240 s × STALL_EXTERNAL_WAIT_GRACE(2)` = **480 s**
  ohne Progress abgeworfen (`watchdog.rs:40,458-459`, `attempt.rs:738-745`) — der
  Drop schreibt dann „abandoned" in den Bus (`debug/calls.rs:96-105`).
- **Messwert:** Tail 21:20–22:32: **41/41 Calls Fehler**. Window: 16× „deadline exceeded
  after 180s"; Translator: 13× exakt ~480,08 s „abandoned before the transport returned";
  dazu Union/Curator/Coherence je 180-s-Deadlines. Alle Agenten gleichzeitig tot ⇒
  [INFERENCE] Provider-/Netz-Ausfall, kein Code-Defekt im engeren Sinn — aber die Pipeline
  verbrannte ~72 min Wall in Retry-Ketten, statt auf Resume zu fallen.
- **Fix (klein):** Circuit Breaker auf Kapitel-/Laufebene: nach k aufeinanderfolgenden
  Deadline-/Infra-Fehlern (z. B. 3) Presync + Kapitel pausieren („Endpoint down — Resume
  möglich") statt weiter zu versuchen; Fenster-Retry nur bei Parse-Fehlern, nicht bei
  Timeouts. Second-order: Grace-Faktor für aktive Calls von 2×240 s auf z. B. 1× senken
  oder an `cfg.timeout()` koppeln (180 s).
- **Erwarteter Effekt:** Störungs-Verluste von ~72 min auf <10 min pro Ausfall begrenzt;
  im sauberen Lauf 0.
- **Risiko:** gering — Resume-Pfade existieren (committed Chunks bleiben auf Disk).

### P2 — klein oder latent (Code-Verdacht, Messung schwach/negativ)

#### P2-9 Prepass-Output trifft exakt das 32k-Cap (2× bezahlt, Ertrag unbekannt)

- **Code:** Prepass ist 1 Call/Volumen mit `PREPASS_MAX_ATTEMPTS=2`
  (`flow/volume.rs:99-103`); Persistenz über `prepass_done` (`volume.rs:105-110`).
- **Messwert:** Beide Sessions je 1 Prepass-Call Ø 88 s mit ct **exakt 32.768** (= vermutliches
  Output-Cap) — Cap-Treffer spricht für Truncation (Skill-Regel: exakte Cap-Häufung =
  Längen-Truncation-Redraws, nicht Modell-Langsamkeit). Ob der Seed appliziert wurde, ist
  aus Bus/Telemetrie nicht ablesbar.
- **Fix:** Ertrag erst messen (Seed-Apply-Zähler), dann Cap heben **oder** Prepass-Output
  bilateral begrenzen (Datums-/Entitätenlisten kappen), statt 2×88 s für unbekannten Ertrag.
- **Effekt:** ≤3 min pro Volumen; **Risiko:** gering.

#### P2-10 Metadata-Turn im Dispatcher kann Spawn-Loop blockieren — gemessen NICHT eingetreten

- **Code:** Pool-Commit führt den Orchestrator-Metadaten-Turn **im Dispatcher-Loop**
  aus (`commit.rs:149-198`; needs-review-Pfad ebenso via `sync_lexicon_for_needs_review`,
  `commit.rs:101-102` → `presync.rs:871-893`). Der Turn nimmt die Background-Lane mit
  Timeout `cfg.timeout()`=180 s (`presync.rs:955-962`); Ping-Budget 1500×120 ms = 180 s
  (`attempt.rs:51`, `commit.rs:153-170`). Währenddessen: keine neuen Spawns, kein Harvest
  (`commit.rs:479-564` Loop hängt am `await`).
- **Messwert:** **0×** „background lane busy"/„lexicon sync skipped" in beiden Session-Logs;
  Orchestrator-Calls Ø 2,7 s, nur 1,6 % Call-Summe. — Hier gewinnt die Messung gegen den
  Code-Verdacht: latent, heute kein Wandzeit-Posten. (Im Default-Modus ChapterPreSync wird
  der Turn für approved Chunks ohnehin übersprungen, `commit.rs:136-144`.)
- **Fix (falls angefasst):** Lane-Timeout für BG-Turns auf 5–10 s senken (Turn ist
  best-effort) oder Turn in eigenen Apply-Task auslagern. **Risiko:** klein.

#### P2-11 Volume-Bible-Map läuft über das ganze Volumen, bevor Kapitel 1 startet

- **Code:** 1 Map-Call pro Rohkapitel, Breite 8 (`workspace/domain/volume_bible.rs:39-45`;
  Kommentar zitiert selbst „274 map calls/690s wall at width 4" — bereits optimiert).
  Resumierbar über `digests.json` mit Source-Hashes (Z. 4-7).
- **Messwert:** S1: 274 Calls Ø 2,7 s, Call-Summe 12,5 min, Spanne 1,7 min (Breite 8 wirkt).
  In S2: 0 Calls (Datei vorhanden). Für 1618 Kapitel ⇒ ~73 min Call-Summe ≈ ~9 min Wall, einmalig.
- **Fix:** optional Map auf die ersten N Kapitel begrenzen und Rest lazy nachschieben —
  nur relevant für Kurz-/Abbruchläufe (S1 zahlte 1,7 min für ~3 übersetzte Kapitel).
- **Effekt/Risiko:** klein; Verdachtsfrei für den Normalfall (s. §3).

#### P2-12 Fenster-Output-Cap 16.384 wird exakt getroffen → Retry-Verbrennung

- **Code:** `WINDOW_MAX_COMPLETION_TOKENS = 16384`, `WINDOW_MAX_ENTRIES = 64`,
  `WINDOW_MAX_CHARS = 6000` (`window_scan.rs:41-49`); Cap-Treffer ⇒ Parse-Fehler ⇒
  1 Retry desselben Fensters (`window_scan.rs:532-538`).
- **Messwert:** 15/170 ok-Fenster-Calls (beide Bus-Dateien) mit ct **exakt 16.384**;
  Fenster-Ø ct 10.884 bei nur ≤64 Einträgen à Fenster — der Output ist pro Eintrag sehr
  wortreich (Span/Note/Attrs). ct==32.768 nur 1×.
- **Fix:** Bei Cap-Treffer Fenster halbieren statt identisch wiederholen (Split-Retry);
  alternativ Evidenz-/Notizfelder im Schema kürzen. **Effekt:** ~15 % der Fenster-Calls
  sparen je ~44 s Redraw ⇒ ~2–4 % Presync-Wall. **Risiko:** klein (Extraction-Qualität s. W3).

## 3. Verdachtsfrei (geprüft, unauffällig)

Explizit geprüft und **ok** befunden:

- **Mechanischer Guard (CPU):** Telemetrie-`guard_ms` Median 1 ms / p95 4 ms pro Chunk —
  kein Posten. (Die Kosten entstehen durch den **Repair-Call danach**, P0-2, nicht durch den Guard.)
- **Snapshot-Load:** `ChapterContextSnapshot::load_with_source_code` einmal pro Kapitel
  (Glossar/Charaktere parsen, `snapshot.rs:83-120`), danach In-Memory-Filterung pro Chunk
  mit Caps 80 Terme / 40 Charaktere (`presync.rs:20-21`). Kein Per-Chunk-Datei-Parse
  (M4-Kommentar `chapter.rs:835-837` stimmt mit dem Code überein). Bei 274 KB Glossar
  CPU-verinachlässigbar gegen 20-s-LLM-Calls; wächst linear mit der Datei.
- **Reviewer-LLM im Pool-Modus:** 0 Reviewer-Calls im gesamten S2 (Prescreen im
  GuardFallback-Modus, `prescreen.rs`/`worker.rs:628-677`) — der seriale
  `run_reviewer_attempts`-Pfad ist im gemessenen Modus kein Kostentreiber.
  (Im `always`/`selective`-Modus sähe das anders aus — nicht gemessen.)
- **Poll-/Tick-Intervalle:** Treiber-Poll 10 ms (`volume.rs:725`), Pool-Dispatch-Tick
  100 ms (`commit.rs:576`), Metadata-/Lookahead-Ping 120 ms, Watchdog-Poll ≤500 ms —
  alle ≤0,5 s Quantisierung gegen 20–45-s-Calls. Kein messbarer Beitrag.
- **Stagger:** 400 ms Ceiling (`config.rs:251-253`), dynamisch gedeckelt
  (`commit.rs:344-363`) — im Mittel ~133 ms pro Spawn. Vernachlässigbar.
- **Telemetrie-/Bus-Schreiber:** async Writer mit Drop-statt-Block-Semantik
  (`telemetry.rs:137`, `volume.rs:233-236`); Bus-Emissionen sind Kurz-Locks. Bei
  993 Calls/2,4 h kein Engpass.
- **Commit-Dateischreiben:** Append pro Chunk auf KB-Dateien (`commit.rs:120-128`,
  `commit/flush.rs`) — gegen LLM-Latenz nicht sichtbar. Die Ordered-Commit-Disziplin
  (nur kontiguöse Prefixe) verzögert allenfalls Sichtbarkeit, nicht die parallele Rechnung.
- **Style-Refine:** 8 Calls × 1,6 s in S2 (jedes 6. Kapitel, `chapter.rs:685-690`) — 0,1 %.
- **Volume-Bible-Map im Normalfall:** Breite 8, resumierbar, in S2 0 Calls (s. P2-11 für den Rest).
- **AIMD-Mechanismus:** Atomics, Halving bei Druck, Regrowth nach 45-s-Fenster
  (`aimd.rs:1-17`) — kein Lock-/Convoy-Verdacht; das Problem in P0-3 ist die **Decke** (3),
  nicht der Regler. Scheduler-Gate (`rate_limit.rs:128-141`) unauffällig (0× 429 in S2).
- **Chunking:** reine CPU-Funktion pro Kapitel (`chapter.rs:288`) auf ~11-KB-Texten —
  gegen Minuten-LLM-Zeit nicht messbar.
- **TM-Exaktpfad (`get`/`store`):** kurze Locks, Payload-Klon nur für Treffer;
  im Lauf 0 Hits ⇒ 0 Kosten außer Hash-Lookups. (Nur `suggest` ist P0-4.)
- **Lookahead:** Im gemessenen Pool-Modus (GuardFallback, Default) läuft kein
  Lookahead-Draft mit — die Discard-Kosten (`lookahead.rs`, `chapter.rs:896-898`)
  betreffen nur den serialen Modus und wurden hier nicht gemessen. Kein Befund in diesem Winkel.

## 4. Top-3-Empfehlung für die Folgewelle

1. **P0-1 — Presync-Kette parallelisieren + Lane-Overlap reparieren.**
   Größter gemessener Wall-Block (~35 % Call-Summe, nur ⅓ überlappt), kleine Eingriffe
   (`buffered`-Muster vorhanden), keine Semantikänderung am Apply. Erwartet −30…45 % Kapitelwall.
2. **P0-3 + P1-5 als eine 2-Kapitel-Messkampagne — Concurrency-Decke und Reasoning.**
   `parallel_workers` 3→6 / `parallel_chapters` 2→3 (Konfiguration, AIMD schützt) plus
   Effort-A/B (`Off`/`Minimal`) gegen `think=`- und Wall-Messung. Zusammen der
   Translator-Hebel (38,9 % Call-Summe; think allein 17,6 s/Call). Quality-Grenze von W3 vorgeben lassen.
3. **P0-2 — Repair-Input auf das Span-Fenster verschlanken.**
   Jeder zweite Call ist heute ein Voll-Repair mit größerem Prompt als das Original
   (att2 pt Ø 4.359 > att1 Ø 3.483); 35 % der Gen-Zeit ist Repair. Kleinster Schnitt:
   Request-Bau folgt dem bereits schmalen Repair-User-Text.

Danach: P0-4 (TM-Index/Schwelle — heute 0, bei 1618 Kapiteln kritisch), P1-6 (Coherence/Curator
entkoppeln), P1-8 (Circuit Breaker für den nächsten Provider-Ausfall).

## 5. Messlücken (für die Folgewelle mitmessen)

- **`think=` wird nicht in den Bus persistiert** — Reasoning-Zeit steht nur in `debug.log`
  (rotiert, nicht segmentiert). Empfehlung: `think_ms` als Feld in `LlmFinished`
  (`debug/bus.rs:525-544`) aufnehmen, sonst bleibt P1-5 nur indirekt messbar.
- **Guard-Fehlerklassen fehlen in der Telemetrie** (nur Zähler). Für P0-2 braucht W1 eine
  Fehlerklassen-Verteilung (welche Regel triggert die 149 Repairs) — ohne sie ist die
  Repair-Rate nicht gezielt senkbar.
- **Curator/Coherence ohne Kapitelattribution im Bus** (Scope ohne `with_chapter`,
  `lore_curator.rs:225`, `context/coherence.rs:102`) — Per-Kapitel-Zurechnung für P1-6
  war nur über Gesamtzählung möglich.
- **Presync-`covered`-Quote nicht zählbar:** Ob die Foreground-Wiederholung (P0-1) im
  Bookshelf-Lauf oft fehlte, lies sich aus Bus nicht belegen (keine Phase-Marker im Bus;
  Session-Log enthält die Presync-Gate-Zeilen im geflushed Format nicht wiederfindbar).
  Bei der Folgewelle `covered`/Wiederholung als Telemetrie-Zähler führen.
- **480-s-Abandoned-Mechanismus** ist aus dem aktuellen Baum abgeleitet
  (`loop_stall 240 × Grace 2`, `watchdog.rs:40,459`), aber der produzierte Binärstand vom
  19.12. kann von `4c01a7a` abweichen [INFERENCE]. W1 sollte das bei der nächsten
  Störung gegen den dann laufenden Stand verifizieren.
- S1/S2/Tail-Trennung beruht auf Zeitlücken im globalen Bus; Fremdstarts anderer Projekte
  im selben Fenster wären nur über Kapitel-/Agentenmuster ausschließbar (hier konsistent).
