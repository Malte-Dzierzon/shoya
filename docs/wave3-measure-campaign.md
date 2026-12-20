# Welle 3 · W14 — Effort-/Workers-Messkampagne (READ-ONLY, keine Läufe)

Datenlage aus dem Debug-Bus für die Welle-4-Entscheidung zu zwei Config-Hebeln:
`parallel_workers` (Audit P0-3) und Reasoning-Effort je Rolle (Audit P1-5).
Keine Code-Edits, keine Config-Änderungen, keine Bench-/API-Läufe für diesen
Report. Nur IDs, Zahlen und Code-Verweise — keine Buchtexte, keine Secrets.

- Basis: `bb079c8` (Arbeitsbaum war per Fast-Forward von `4c01a7a` darauf
  gebracht, weil `think_ms`/`call_stats` und die Audit-Doku erst dort liegen).
- Gelesen: `AGENT.md` §2/§3, `docs/night-audit-perf.md` (P0-3, P1-5),
  `docs/night-audit-quality.md` (Qualitätsgrenze), Skill `shoya-bus-forensics`.
- Snapshot-Zeitpunkt der Rohdaten: 2026-12-20 ~02:47 CET
  (`debug-bus.jsonl` 4 005 662 B, `.1` 5 242 980 B; `debug.log` analog;
  `debug-snapshot.json` 9 666 B, Stand 02:26 — leerer `call_stats`-Stand aus
  den Mini-Läufen um 02:xx, für S2 **nicht** retrospektiv brauchbar; Quelle
  für S2 ist ausschließlich der JSONL-Bus).

## 1. Messbasis und Segmentierung

Der Bus ist global (`~/.config/honya/debug-bus.jsonl` + `.1`, kein
Per-Projekt-Bus; im Bookshelf-Projektverzeichnis liegt kein Bus). Segmentiert
wurde über >120 s Lücken zwischen `llm_finished`-Zeitstempeln (ID-Resets sind
bei parallelen Calls nicht monoton, Skill §Segment). Alle S2-Zahlen unten
replizieren die Audit-Werte exakt (993 Calls, 0 Fehler):

| Segment | Zeit (19.12.) | Calls | Fehler | Einordnung |
|---|---|---|---|---|
| S0 | 15:59–16:13 | 44 | 0 | Fremdstart (nur window-scan), verworfen |
| S1 | 17:00–17:39 | 380 | 0 | Bookshelf Session 1 (abgebrochen, nur 5 Translator-Calls) |
| **S2 (Hauptfenster)** | **18:53–21:17** | **993** | **0** | **Bookshelf Session 2, sauberer Hauptlauf** |
| Tail (S3–S18) | 21:20–22:32 | 41 | 41 | 429-/Quota-Fenster (s. §2), alle Calls tot |
| 20.12. 02:05–02:24 | 17 | 0 | Mini-Läufe (Kap. 3), verworfen |

S2 komplett auf **einem** Modell/Provider: `beam-contributor` /
`opencode-go` (993/993). Die Tabellen „je Agent/Modell“ kollabieren daher zu
„je Agent“; ein Modellvergleich ist aus S2 nicht möglich.

Kompagnons: `Vol_01/telemetry.jsonl` (218 Zeilen; Haupt-`run_id` 214 Zeilen,
Kap. 2–53, 19.12. 19:22–22:26, plus 4 Zeilen aus S1) und `debug.log`(+`.1`)
für `think=`/`status=429`-Transportzeilen. Mock-Zeilen (`127.0.0.1`,
Modell `m`, 767 `think=`-Zeilen über alle Tage) wurden per Modell gefiltert.

### Korrekturen zu den Prämissen im Audit-Auftrag

1. **`queue_wait` Σ8071s ist der Gesamtwert inkl. Tail.** Hauptfenster allein:
   Σ 2489 s (41,5 min). Der Audit-Wert „p95 94 s“ ist in dieser Segmentierung
   das **Maximum** des Hauptfensters (94 s); der p95 liegt bei 52 s
   (§4). Beides wird unten getrennt ausgewiesen.
2. **Ein expliziter 429 steht nicht im Bus und nicht in der Telemetrie**
   (`count_429 = 0` in allen 218 Zeilen; Bus-Fehlertexte im Tail sind nur
   `request deadline exceeded after 180s` und `abandoned before the transport
   returned`). Der 429-Nachweis steht **nur** in `debug.log`
   (`status=429`-Wire-Zeilen, §2). Wer nur Bus/Telemetrie liest, sieht das
   Quota-Fenster nicht.
3. **`think_ms` steht im Bus erst ab dem neuen Binary.** In S2 (altes Binary)
   ist das Feld in 993/993 Records **abwesend** (0 non-null); `think_ms`
   non-null existiert nur in 13 Records der verworfenen 20.12.-Mini-Läufe
   (4× Translator mit Wert). Die S2-Think-Zahlen unten kommen deshalb aus
   `debug.log` (`think=`, gleicher Messpunkt, `openrouter.rs:503-514`),
   per Zeit-Join auf Bus-Records (§3) — nicht aus `LlmFinished.think_ms`.
   Für künftige A/B-Läufe auf `bb079c8`-Binary ist `think_ms` dagegen direkt
   im Bus segmentierbar (`src/debug/bus.rs:130-136`).

## 2. Das 429-Fenster (Tail) — was die Daten wirklich zeigen

- Erste `status=429`-Zeile: **19.12. 21:17:02**, 1½ min vor S2-Ende.
  178 solcher Zeilen bis 22:31 (146 in der 21h-Stunde, 32 in der 22h-Stunde;
  Baseline an anderen Tagen gleicher Stunde: einzelne Zeilen).
- `retry_after` (Wire-Log, `source=unknown`): 13 378 s um 21:17, fallend mit
  der Wanduhr (8914 s um 22:31) ⇒ impliziter Quota-Reset **01:00** (über alle
  Stichproben konsistent, Δ = 0). Fensterlänge und Verbrauchsgrenze (Requests
  vs. Tokens, Konto- statt App-Limit?) sind aus den Daten **nicht** ableitbar.
- Bus-Folge im Tail: 41/41 Calls Fehler — 180-s-Deadlines und
  Watchdog-Abandons, kein einziger sauberer 429-Fehlertext. Mechanismus:
  ein 429-Call verbrennt lokal bis zu 10 Versuche
  (`RATE_LIMIT_MIN_ATTEMPTS`, `llm/client/retry.rs:28,110-112`) bzw. bis zu
  12 Infra-Holds ≈ 8 min (`MAX_INFRA_HOLDS`, `retry.rs:43-48`), während
  `Retry-After` je Schritt auf 60 s gedeckelt wird (`HOLD_MAX_SECS`,
  `retry.rs:38,69-72`) — der 13 378-s-Hinweis wird also **nicht** ausgewartet,
  der Call stirbt am 180-s-Requestbudget bzw. wird vom Watchdog abgebrochen.
  Genau diese sterbenden Calls blockieren die Permits (§4, Tail-`queue_wait`).
- **Kopplung zu W11 (429-Breaker):** Vor W11 ist der einzige Dämpfer die
  AIMD-Lane (halbiert bei 429/Stall, `agents/runtime/aimd.rs:1-5`) plus das
  Scheduler-Gate. Ein Breaker, der bei `status=429`-Häufung fail-fast bzw.
  mit echtem `Retry-After`-Cooldown pausiert, würde die Tail-Verschwendung
  (25 Chunk-Zeilen, Σ 93 min `queue_wait`, §4) weitgehend abschneiden.
  **Reihenfolge-Empfehlung:** Workers-Anhebung erst mit (oder nach) W11
  messen — sonst misst das Workers-A/B primär den Tail-Schaden, nicht die
  Durchsatzwirkung (§6.2).

## 3. Kennzahlen S2 je Agent (alle `beam-contributor`/`opencode-go`)

Call-Summe 376,1 min bei 144,6 min Wall (Intervall-Spanne) ⇒ Ø-Concurrency
2,60. `ttft_ms` (Bus) existiert nur für Streaming-Calls (Translator);
Definitionen: Bus = bis erstes Delta **inkl.** Reasoning, Log/Telemetrie =
bis erstes **Content**-Delta (Skill §TTFT).

| Agent | n | Ø | p50 | p95 | Σ min | Bus-TTFT p50 (n) | Prompt-Tok/Call | Compl.-Tok Ø | tok/s p50* | Cached % |
|---|---|---|---|---|---|---|---|---|---|---|
| translator | 385 | 22,8 s | 21,9 s | 36,9 s | 146,4 | 0,53 s (385) | 3 939 | 5 272 | 232 | 51,9 |
| union-classification | 141 | 26,8 s | 26,3 s | 53,6 s | 62,9 | n/a (nicht-stream) | 1 943 | 6 517 | 243 | 8,3 |
| curator | 91 | 35,7 s | 34,5 s | 55,4 s | 54,2 | n/a | 4 099 | 7 736 | 217 | 60,9 |
| window-scan | 71 | 43,5 s | 42,5 s | 68,0 s | 51,5 | n/a | 1 711 | 10 883 | 252 | 36,9 |
| coherence | 47 | 49,3 s | 43,2 s | 89,2 s | 38,6 | n/a | 5 232 | 10 620 | 217 | 13,4 |
| scanner-enrichment | 117 | 7,6 s | 5,3 s | 24,3 s | 14,9 | n/a | 2 140 | 1 644 | 202 | 81,3 |
| orchestrator | 132 | 2,7 s | 2,0 s | 5,2 s | 5,9 | n/a | 2 551 | 408 | 124 | 91,3 |
| prepass | 1 | 88,0 s | — | — | 1,5 | n/a | 17 267 | 32 768 (= Cap) | 372 | 0 |
| style-refine | 8 | 1,6 s | 1,5 s | 1,7 s | 0,2 | n/a | 266 | 300 | 195 | 3,0 |

\* `tokens_per_sec` aus dem Bus-Record; Completion-Tokens inkl. Reasoning-
Tokens (s. Korrelation unten) — tok/s ist daher **kein** reine
Output-Geschwindigkeit.

Translator nach Attempt (Bus-`attempt`; att≥2 = Feedback-/Repair-Runden):

| Attempt | n | Dauer Ø | Dauer p50 | Prompt Ø | Compl. Ø | ct == 4096 |
|---|---|---|---|---|---|---|
| 1 | 191 | 24,7 s | 24,9 s | 3 483 | 5 604 | 3 |
| 2 | 161 | 20,2 s | 19,2 s | 4 359 | 4 813 | 3 |
| 3 | 31 | 24,3 s | 21,3 s | 4 489 | 5 539 | 0 |
| 4 | 2 | 26,8 s | 26,8 s | 5 072 | 6 368 | 0 |

Keine Cap-Pileups (ct == 4096: 6/385; Maximum im Korpus < 16 000) — die auf
`bb079c8` inzwischen auf Faktor 5 angehobene Output-Budgetierung
(`night-backend-perf`) war in S2 noch nicht der Engpass.

### 3.1 Reasoning (`think=`) — nur Translator messbar

Join: `debug.log`-`think=`-Zeilen (S2-Fenster **n = 368**, Median **17,6 s**,
Mittel 17,9 s, p95 31,4 s, Σ 1,83 h) wurden per nächstem Bus-Finish (±2,5 s,
gleiches Modell) zugeordnet: **356/368 gematcht, alle auf `translator`**,
39 davon mehrdeutig (zweiter Finish < 1 s entfernt — Nearest-Neighbour,
Aggregat-Median davon unberührt). 12 Null-`think=`-Zeilen ohne Match.
Nicht-Translator-Agenten sind nicht-streamend (kein Bus-TTFT, keine
Log-Zeile) ⇒ deren Reasoning-Zeit ist aus S2 **grundsätzlich nicht**
messbar, nur ihre Gesamtdauer (Tabelle oben).

- Auditorische Replikation: Der Audit-Wert „n=425, Median 17,6 s, Σ 2,08 h“
  ist so nicht reproduzierbar. Eigene Zählung: S2-Fenster n=368 (Median
  identisch 17,6 s, Σ 1,83 h); alle `beam-contributor`-Zeilen am 19.12.
  n=431, Median 18,6 s, Σ 2,35 h (inkl. 66 Zeilen eines Morgenlaufs 02–03h).
  Der Median ist robust; n/Σ hängen von der Fensterwahl ab.
- **Think-Anteil am Translator-Call: Σ think / Σ duration = 84 %**
  (Median des Einzelverhältnisses ebenfalls 84 %). Bus-TTFT (erstes Delta)
  p50 0,53 s vs. Log-TTFT (erstes Content) p50 18,1 s vs. Telemetrie-TTFT
  p50 21,1 s (Hauptfenster, n=193) — die Differenz ist die Reasoning-Zeit
  vor dem ersten Inhalt, kein Datenfehler.
- **Korrelation `think` ↔ Completion-Tokens (Translator, n=356):**
  Pearson **0,91**, Spearman **0,92** — Reasoning-Zeit skaliert fast linear
  mit den (Reasoning inkl.) Completion-Tokens. Vorsicht bei der Lesart:
  das ist zum Teil tautologisch (längeres Denken → mehr Reasoning-Tokens in
  ct), beweist aber: wer Reasoning kürzt, kürzt zeit- **und** tokenmäßig
  proportional; umgekehrt ist `think` kein fixer Overhead.
- Nach Attempt (Join): att1 `think` p50 **20,7 s** (Dauer p50 24,5 s),
  att2 **13,8 s** (18,1 s), att3 18,1 s (21,2 s). Repair-Runden denken
  messbar weniger als Erstversuche — die Fehlerliste fokussiert offenbar
  (kein Qualitätsurteil daraus ableitbar, s. §7).

## 4. `queue_wait` — Hauptfenster vs. Tail getrennt

Telemetrie-`queue_wait_ms` (Semaphore-Warten vor dem Stream), Haupt-`run_id`
(n=214) plus S1-Rest (n=4). Fenster per `ts_unix_ms` (≤ 21:17 = Hauptfenster;
Bus-S2 endet 21:17:43, erster 429 um 21:17:02):

| Fenster | Chunk-Zeilen | Σ | p50 | p95 | Max | >10 s | >60 s |
|---|---|---|---|---|---|---|---|
| Hauptfenster (≤ 21:17) | 193 | 2489 s (41,5 min) | 0,4 s | 52,4 s | 94 s | 69 | 6 |
| Tail (> 21:17) | 25 | 5582 s (93,0 min) | 0,1 s | 904,8 s | 1448 s | 9 | 9 |
| Gesamt (alle 218) | 218 | **8071 s (134,5 min)** | 0,4 s | 86,5 s | 1448 s | 78 | 15 |

Lesart: Die Verteilung ist bimodal — Median ~0,4 s (die meisten Chunks
warten nie), aber eine Minderheit steht lange. Im Hauptfenster sind das
die Permit-Staus am Cap 3 (§5); im Tail denselben Effekt um Größenordnungen
verstärkt, weil sterbende 429-Calls die Permits minutenlang halten.
`gen_duration_ms` Σ: Hauptfenster 148,0 min (davon `repair_ms` 51,5 min =
35 %), Tail 104,6 min für 25 Zeilen (Restarbeit ohne jeden Commit:
Tail-Outcomes 13× `needs_review`, 12× `unknown`, 0× `committed`;
Hauptfenster 77× `committed`, 116× `needs_review`).

## 5. Effektive Concurrency (Intervall-Rekonstruktion)

Intervalle `[ts_ms − duration_ms, ts_ms]` aus S2; „spanneigen“ = nur Zeit,
in der die Gruppe überhaupt aktiv ist:

| Gruppe | Concurrency Ø (eigene Spanne) | Ø (aktiv) | Max | Leerlauf in eigener Spanne |
|---|---|---|---|---|
| translator | 1,28 | **2,43** | **3** | 47 % |
| Presync (window+union+scanner) | 0,89 | 1,30 | 4 | 31 % |
| curator+coherence | 0,81 | — | 3 | 48 % |
| orchestrator | 0,05 | — | 3 | 96 % |
| alle Agenten | 2,60 | — | 6 | 0,1 % |

Translator-Zeitverteilung (eigene Spanne 6866 s): Level 0 = 3243 s (47 %),
1 = 762 s, 2 = 558 s, **3 = 2303 s (64 % der aktiven Zeit am Cap)**.
Überlappung mit ≥1 Translator-Call: Presync nur 117/329 Calls (36 %),
Curator/Coherence nur 25/138 (18 %) — repliziert Audit-Werte.

Zwei getrennte Befunde, nicht vermischen:

1. **In der aktiven Translator-Phase bindet die Decke:** Ø 2,43 bei Cap 3
   (81 % Auslastung), Telemetrie-`aimd_slots` (= `available_permits()` bei
   Spawn, `src/agents/pipeline/pool.rs:231`) ist im Hauptfenster in
   64/193 Spawns (33 %) `0`, nur 51× (26 %) `3`. Worker stehen auf Permits
   (`queue_wait` §4).
2. **47 % der Translator-Spanne ist Leerlauf** — das ist nicht
   Permit-Mangel, sondern Lane-Semantik (Presync zuerst, Kapitelende-
   Calls am Stück; Audit P0-1/P1-6). `parallel_workers` ↑ kürzt nur
   Phase (1), nicht Phase (2). Wer beides in einem A/B mischt, misst
   Rauschen.

Gesamt-Concurrency bis 6 (inkl. Background-Lanes) lief in S2 fehlerfrei —
der Provider **trug** zeitweise 6 parallele Calls. Das ist Evidenz gegen
eine harte „3er-Grenze“ des Providers, aber kein Beweis für 6
*Translator*-Streams über Stunden (Rate-Limits sind zeitfensterbasiert,
§2).

## 6. Ist-Zustand der beiden Hebel (Code + Live-Config gelesen, nichts geändert)

### 6.1 Effort je Rolle

`Effort` hat **keine** `Off`-Variante: `Off` = `None` = Label (`src/model/models.rs:80-113`).
`reasoning_param()` sendet `{"effort": …}` nur bei `Some(_)` (`models.rs:166-169`);
`None` ⇒ Feld `reasoning` wird gar nicht serialisiert
(`src/llm/mod.rs:47-48`, Test `off_effort_omits_reasoning_fields`,
`src/llm/client/tests_wire/replay.rs:117-141`) — das **Gateway entscheidet**,
und für `beam-contributor` auf opencode-go denkt es gemessen ~18 s/Call
(§3.1), obwohl live in allen Slots `effort` **nicht gesetzt** (= `None`, aus
`~/.config/honya/config.json` nur die Modell-/Effort-Felder gelesen):

| Rolle (Bus-Agent) | Modell-Slot (Code) | Live-Effort | Wire bei `None` |
|---|---|---|---|
| translator | `translator` (`agents/runtime/translator.rs:628`) | `None` | kein `reasoning`-Feld → Gateway-Default „denkt“ |
| repair (= att≥2-Translator-Calls im Pool) | `repair_model()`: `repair` → `reviewer` → (`models.rs:267-314`, `pool.rs:544`) — live faktisch Reviewer-Slot, gleiches Modell | `None` | dto. |
| presync-Stufen window/union/scanner | `orchestrator` (`presync.rs:937-963`, `window_scan.rs:701-803`, `union_scan.rs:169`, `scanner.rs:249`) | `None` | dto. (nicht-streamend) |
| curator | `curator_or_orchestrator()` (`models.rs:316-322`, `lore_curator.rs:246`) | `None` | dto. (nicht-streamend) |
| coherence | Orchestrator-Modell (`agents/context/coherence.rs:98`) | `None` | dto. (nicht-streamend) |
| reviewer (nur Serial-Pfad, in S2: 0 Calls) | `reviewer` (`agents/guard/reviewer.rs:65`) | `None` | dto. |
| orchestrator (Tool-Loop) / refine | `orchestrator` / `refine` | `None` live (Code-Default Refine wäre `Low`, `models.rs:289-294` — Live-Config überschreibt auf `None`) | dto. |

Achtung Code-Kommentar-Widerspruch (bei der Umsetzung zu bereinigen, hier
nur vermerkt): `models.rs:290-292` behauptet, `openrouter()` pinne
Zero-Thinking auf dem Wire. Der aktuelle Wire-Pfad tut das **nicht**
(`openrouter.rs:18-21,36-40`: Feld fehlt schlicht; Gateway-„none“-
Platzhalter wird bewusst vermieden, weil opencode-go unbekannte Werte
ablehnt). Für OpenRouter als Provider mag ein separater Pfad existieren —
live läuft opencode-go, und dort ist `None` nachweislich „Gateway denkt“.

Wo ist `think` mutmaßlich Output-kritisch?

- **Presync-Klassifikation (union/window):** entscheidet Term-Locks und
  Kandidaten — Fehler wirken kapitelweit (Qualitäts-Audit P1-4). Reasoning
  hier ist plausibel tragfähig; Wirkung von Effort-Reduktion **nicht**
  messbar (nicht-streamend, §3.1). → In Welle 4 **nicht** anfassen.
- **Translator att1:** reine Generierung aus vollem Kontext; Reasoning ist
  zu 84 % der Call-Zeit, aber ob der **Text** ohne Nachdenken schlechter
  wird, sagt der Bus nicht (§7). Genau dafür ist das A/B-Protokoll da.
- **Repair (att≥2):** fokussierte Fehlerkorrektur mit Fehlerliste; denkt
  heute schon weniger (§3.1). Geringeres Restrisiko, Guard-Ergebnis ist
  direkt messbar → als **zweite** Stufe nach att1 testen.
- **Curator/Coherence:** große ct (7,7k/10,6k), eher „viel schreiben“ als
  „tief schließen“; Hebel gehört zu Audit P1-6 (Länge deckeln), nicht zu
  dieser Kampagne. → Nicht anfassen.

### 6.2 Workers / Concurrency

Code-Defaults `parallel_workers = 3` (Clamp 1–8) und
`parallel_chapters = 2` (Clamp 1–4) (`src/model/config.rs:243-249,333-340`),
Stagger 400 ms (`config.rs:251-253`). Live-Config setzt beide Felder
**nicht** ⇒ effektiv 3/2. Semantik: **ein** volume-weites AIMD-Permitbudget,
Startwert = `workers`, zwei Kapitel teilen sich dieselben Permits;
Dispatch-Bound = `workers + 2` (Audit P0-3, `commit.rs`). AIMD halbiert bei
429/Stall, Regrowth nach 45-s-Fenster bzw. Clean-Streak
(`aimd.rs:1-17,26-44`). Live-Verhalten in S2: §5 (Cap bindet in der aktiven
Phase, 0× 429 bis 21:17, Gesamt-Concurrency 6 fehlerfrei).

## 7. Empfehlung Welle 4 (ein Hebel nach dem anderen, sequenziell)

### 7.1 Effort: Translator `None → Minimal` (zuerst att1-Slot, Repair als Stufe 2)

- **Wert:** `models.translator.effort: None → "minimal"` (vorhandener
  Schalter `Effort::cycled`, `models.rs:125-133`; `Minimal` ist die erste
  Stufe über Off). Sonst nichts ändern.
- **Erwarteter Effekt [INFERENCE, begründet]:** Wenn das Gateway
  `reasoning.effort=minimal` respektiert, fällt der Reasoning-Anteil
  (heute 84 % der Translator-Dauer, §3.1) deutlich. Bei −50…−80 %
  Reasoning-Zeit (Annahme, **nicht gemessen**) läge die Translator-Dauer
  p50 bei ~9–14 s statt 21,9 s und die Call-Summe bei ~75–105 min statt
  146 min. Weil `think`↔ct mit r=0,91 gekoppelt ist, sinkt parallel der
  Token-Verbrauch je Kapitel — das entlastet mutmaßlich auch das
  Quota-Fenster (§2), ist aber erst im A/B zu belegen.
- **Risiko:** (a) Das Gateway ignoriert `effort` für dieses Modell ⇒
  `think` bleibt ~18 s, der Hebel ist tot, die Kampagne hat das in einem
  Kapitel billig bewiesen (Frühabbruch-Kriterium §8). (b) Das Gateway
  lehnt den Parameter ab (400) ⇒ Fallback sendet Minimal-Payload ohne
  Reasoning-Feld (`openrouter.rs:59-74`) — dann wäre `Minimal` faktisch
  doch „aus", mit anderem Qualitätsprofil; im A/B an 400-Zählern im
  Wire-Log erkennbar und **gesondert** zu entscheiden, nicht still
  mitzunehmen. (c) Qualität: weniger Nachdenken bei Erstgenerierung
  (Register, Terminologie, Vollständigkeit — Qualitäts-Audit P0/P1
  zeigt, dass der Bestand dort ohnehin fragil ist). Darum Schwellen in
  §8 vor der Umsetzung festschreiben.
- **Nicht** in derselben Welle: Presync/Curator/Coherence-Effort (§6.1),
  `thought_process`-Feldlänge (Audit P1-5, zweiter Hebel — erst wenn
  Effort-Wirkung bekannt ist).

### 7.2 Workers: `parallel_workers 3 → 6`, `parallel_chapters` bleibt 2 (danach, mit W11-Guard)

- **Wert:** nur `parallel_workers: 3 → 6` (Clamp 8). `parallel_chapters`
  bewusst **nicht** mit anfassen: die Permits sind volume-weit geteilt,
  Kapitel ↑ ändert an der Translator-Decke nichts, verwässert aber das
  A/B. Dispatch-Bound steigt auf 8 — im Blick behalten.
- **Erwarteter Effekt [INFERENCE, begründet]:** Aktive Translator-Phase
  heute 60,4 min bei Ø 2,43 (64 % der aktiven Zeit am Cap 3, §5). Bei
  Ø ~4,5–4,8 (nicht vollen 6: Phasenmix, Dispatch, Presync-Lücken)
  schrumpft sie auf ~30–36 min ⇒ **Gesamtwall −12…−20 %**, wenn der
  Provider 6 Streams trägt (S2-Beleg: Gesamt-Concurrency 6 fehlerfrei,
  aber nur punktuell — Stunden-Beleg fehlt). Die 47 % Leerlauf-Phase
  (§5, Befund 2) kürzt dieser Hebel **nicht**; wer mehr will, braucht
  Audit P0-1/P1-6, nicht mehr Permits.
- **Risiko (Kopplung zu W11, §2):** Pro Kapitel verbraucht Workers ↑ keine
  zusätzlichen Requests/Tokens — das Quota-Fenster (Reset 01:00) wird nur
  **früher in der Wanduhr** leer, nicht voller. Das eigentliche Risiko ist
  die **Burst-Rate**: doppelt so viele parallele Calls ⇒ bei
  Fenster-Schließung doppelt so viele Calls gleichzeitig in der
  10-Versuche/12-Holds-Verbrennung (bis ~8 min/Call), und `queue_wait`
  im Tail (§4: 9/25 Zeilen >60 s, Max 1448 s) potenziert sich mit der
  Permit-Zahl. Ohne W11-Breaker ist das der Schaden, den das A/B sofort
  sichtbar machen muss (Stop-Kriterien §8). AIMD halbiert zwar bei
  429/Stall (`aimd.rs:1-5`), reagiert aber erst **nach** dem ersten
  Druck-Signal — die ersten 6 Calls sind dann schon unterwegs.
- **Sequenz:** Effort-A/B (§7.1) zuerst — bei Erfolg sinken Token-/Zeit-
  verbrauch je Kapitel und das Workers-A/B startet mit entlastetem
  Quota. Workers-A/B erst, wenn W11 gelandet ist **oder** mit den
  harten Stop-Kriterien aus §8 und Start im frischen Quota-Fenster
  (nach 01:00-Reset, kein `status=429` in der letzten Stunde).
  Erwartungen **nicht addieren**: Effort ↓ senkt die Call-Dauer und
  damit die Zeit, in der Concurrency überhaupt wirkt.

## 8. A/B-Protokoll (für die Umsetzung in Welle 4, hier nur präzisiert)

Beide A/Bs: **serielle** Läufe (nie zwei Benches parallel — Skill
§Bench-Discipline), auf `bb079c8`-Binary (damit `think_ms`/
`call_stats` im Bus stehen), gleiche Kapitel, genau **ein** Config-Key
anders pro Arm, Ausgangszustand = heutige Live-Config (`beam-contributor`/
opencode-go, Effort `None`, workers 3).

### 8.1 Setup (generisch, ohne Buchtext)

1. Temp-Shelf-Projekt anlegen (Kopie der Projekt-Assets in ein
   Wegwerf-Verzeichnis; **nie** am echten Bookshelf-Projekt drehen).
2. Feste Auswahl: **2 unbearbeitete Kapitel** mittlerer Länge (aus dem
   Temp-Shelf; Ziel n ≥ 40 Translator-Calls je Arm — S2-Schnitt:
   ~4 Chunks/Kapitel × ~2 Attempts ⇒ 2 Kapitel ≈ 16–20 Calls sind zu
   dünn; daher **3 Kapitel** oder 2 Kapitel mit hoher Chunkzahl, vor
   Start aus `raw/`-Zeichenzahlen schätzen).
3. Pro Arm frischer Lauf auf identischer Kopie (Determinismus der
   Eingaben, Reihenfolge Kapitel A vor B in beiden Armen).
4. Vor jedem Arm: Quota prüfen — kein `status=429` im `debug.log` der
   letzten 60 min, sonst Start verschieben (Reset 01:00, §2).
5. Config-Diff je Arm als Einzeiler protokollieren (Arm 0: unverändert;
   Arm E1: `translator.effort=minimal`; Arm W6: `parallel_workers=6`).

### 8.2 Metriken (alle aus Bus/Telemetrie/`debug.log` des Temp-Laufs)

E1 (Effort):

- Primär: `think_ms` p50/p95 + Σ (Bus, `LlmFinished`), Dauer p50/p95,
  Completion-Tokens Ø, `think`/Dauer-Anteil, Wall/Kapitel.
  Erwartung bei wirksamem Hebel: `think` p50 −≥30 % ⇒
  **Annahmeschwelle erreicht**; −<10 % ⇒ Gateway ignoriert `effort` ⇒
  Hebel verwerfen, kein zweiter Arm mit `low` (gleiche Ignoranz zu
  erwarten; statt dessen `thought_process`-Länge separat ansprechen).
- Wire-Kontrolle: 400-Zähler + `reasoning_fields` im `debug.log` des
  Arms (schließt Risiko b aus §7.1 aus oder macht es zum eigenen Befund).
- Qualität (maschinell, vor jeder Sichtprobe): Guard-Counting aus den
  Bus-`Guard`-Records (blocking vs. advisory je Klasse, `bus.rs:218-232`),
  Attempts/Chunk, `needs_review`-Quote und Mechanical-Findings/Chunk
  aus der Temp-Telemetrie.

W6 (Workers):

- Primär: Wall/Kapitel, Translator-Concurrency (Intervall-
  Rekonstruktion wie §5: Ø aktiv, Max, % Zeit am Cap), `queue_wait`
  p50/p95/Σ aus der Temp-Telemetrie, `aimd_slots`-Verteilung.
- Provider-Wache: `status=429`-Zeilen + `retry_after`-Minimum im
  `debug.log`, Bus-Fehlertexte (Deadline/Abandoned-Anzahl), Stall-Zähler.
  **Stop-Kriterium (Arm abbrechen, Wert verwerfen):** erster
  `retry_after` > 300 s in den Log-Zeilen, oder >2 % Deadline-/Abandon-
  Fehler, oder `queue_wait` p95 > 120 s — jeweils sofortiger Abbruch des
  Arms und Bericht statt Weiterdrehen.

### 8.3 Qualitäts-Stichprobe (die Grenze, ab der Tempo käme)

Der Bus enthält **kein** Qualitätsmaß für Prosa (§9). Ersatz, vorab
festgelegt, generisch:

1. **Maschinell vollständig** über alle Chunks beider Arme: Guard-Findings
   je Klasse (blocking/advisory getrennt), `needs_review`-Quote,
   Satzanzahl-Parität (Chunk-Quelle vs. Übersetzung, nur Zähler),
   Zeichenlängen-Verhältnis-Verteilung (Median/IQR wie im
   Qualitäts-Audit), Glossar-Lock-Trefferquote (deterministische
   Zählung, keine LLM-Instanz — der Reviewer lief in S2 nie).
2. **Sichtprobe:** 2 zufällig gezogene Chunks je Kapitel, vom Owner
   **blind** (Arme A/B ohne Label) gelesen; Entscheidung nur „auffällig
   schlechter / gleich / auffällig besser", kein Punktesystem.
3. **Annahme-Regel E1:** `think` −≥30 % **und** `needs_review`-Quote
   nicht schlechter um >5 Prozentpunkte **und** blocking-Findings/Chunk
   relativ nicht +>10 % **und** Sichtprobe nicht „auffällig schlechter"
   in beiden Kapiteln. Sonst: `None` bleibt, Befund in den
   Welle-4-Report.
4. **Annahme-Regel W6:** Wall/Kapitel −≥10 % **und** kein Stop-Kriterium
   ausgelöst **und** Guard/`needs_review`-Zeilen wie E1 nicht
   verschlechtert (Concurrency darf Qualität nicht über
   Attempt-/Stall-Pfade verschlechtern).

## 9. Was weiterhin unentscheidbar bleibt

- **Übersetzungsqualität als solche.** Kein Bus-Feld, kein Telemetrie-Feld
  misst Prosa-Güte; Guard ist mechanisch, Reviewer lief in S2 0×. Jede
  Effort-Aussage über Qualität ist ohne §8.3-Protokoll Spekulation —
  die Kampagne liefert dafür nur die Zeit-/Token-Seite.
- **Ob das Gateway `reasoning.effort` für `beam-contributor` respektiert**
  (und ob `minimal` ≠ `none` semantisch garantiert). Aus Code + S2 nicht
  ableitbar; nur der E1-Arm beantwortet es.
- **Reasoning-Zeit der Presync-/Curator-/Coherence-Agenten.** Nicht-
  streamend ⇒ kein `think=`/`ttft=` in S2. Ihr Effort-Hebel ist heute
  weder messbar noch zu verantworten (§6.1) — ein Streaming-Umbau
  dieser Agenten wäre Voraussetzung, kein Config-Wert.
- **Provider-Limit-Form:** Fensterlänge (Reset 01:00 bekannt), aber nicht,
  ob Requests, Tokens oder Parallelität der knappe Rohstoff sind. Ob
  6 Translator-Streams über Stunden **ohne** 429 laufen, ist aus S2
  (punktuell 6 gesamt, erfolgreich) nicht belegbar — nur W6-Arm.
- **Interaktion beider Hebel:** Effort ↓ × Workers ↑ gleichzeitig (Quota-
  Verbrauch je Kapitel könnte mit Effort-Wirkung sinken) — die sequenzielle
  Reihenfolge in §7 ist eine bewusste Vereinfachung; ein kombinierter
  dritter Arm wäre erst nach zwei getrennten Befunden sinnvoll.
- Kleine Basis: S2 ist **ein** Lauf, **ein** Modell, **ein** Provider,
  **eine** Quota-Episode. Alle Hochrechnungen (81 h / 1618 Kapitel etc.)
  sind lineare Fortschreibungen dieses einen Laufs, keine garantierten
  Werte bei anderem Material (TM-Wachstum, Glossar-Größe — Audit P0-4).

## Anhang: Reproduktion (read-only)

- Dateien: `~/.config/honya/debug-bus.jsonl{,.1}` (1475 `llm_finished`
  gesamt; Segmente §1), `debug.log{,.1}` (1253 `think=`-Zeilen roh,
  davon 767 Mock-`m`), `debug-snapshot.json` (nur Stand 02:26, für S2
  wertlos), `…/Vol_01/telemetry.jsonl` (218 Zeilen).
- Segmentierung: sortiert nach `ts_ms`, Schnitt bei Lücke >120 s.
  S2 = 19.12. 18:53:50–21:17:43 CET (993 Calls).
- Concurrency: Intervalle `[ts_ms − duration_ms, ts_ms]`, Sweep-Line,
  Levels = gleichzeitige Calls der Gruppe.
- Think-Join S2: Log-Zeitstempel (Finish) ↔ Bus-`ts_ms`, nächstes Match
  ≤2,5 s, gleiches Modell; 356/368 gematcht (alle Translator), 39
  mehrdeutig (<1 s Zweit-Finish).
- `queue_wait`-Fenster: Telemetrie-`ts_unix_ms` ≤ 21:17 vs. > 21:17
  (Haupt-`run_id` 1797704573115468966 + S1-Rest in der Gesamtzeile).
- Live-Config-Lesung: nur Felder `provider`/`model`/`effort`/
  `parallel_*` aus `~/.config/honya/config.json` extrahiert; Exporte
  enthalten keine Keys/Secrets.