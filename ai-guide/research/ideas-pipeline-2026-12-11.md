# Ideen: Pipeline-Parallelität mit Ordered-Commit — Experimente statt Problemscan

- **Scope:** `src/agents/pipeline/**` (pool/commit/flow/worker/attempt/lookahead),
  `src/agents/runtime/{aimd,translator}.rs`, `src/agents/context/chunk.rs`,
  Telemetrie (`pipeline/telemetry.rs`), Benches (`benches/m9_baselines.rs`).
  Aufbauend auf `ai-guide/research/pipeline.md` (Cleanup-Findings F1–F15 dort;
  dieser Stand wiederholt sie nicht, sondern schlägt Vorwärts-Experimente vor).
  Reine Analyse — kein Produktionscode wurde geändert.
- **Stand (Basis):** `main` @ `f243a01` (Code = `c7b3b82`, die Basis von
  `pipeline.md`, plus die Research-Docs). Alle Zeilenangaben gegen diesen Baum
  gelesen.
- **Methode:** Hot Paths zeilenweise gelesen (Dispatcher, Commit, Worker,
  Serial-Pfad, Snapshot, AIMD). Jede Idee nennt die verifizierte Fundstelle,
  die Hypothese, einen konkreten Experiment-Ablauf mit Falsifikationskriterium
  und ein Kosten-Nutzen-Ranking. Reihenfolge = Ranking (Nutzen × Kosten).
- **Leitplanken (AGENT.md §1–§2, styleguide):** Commit-Reihenfolge und atomare
  Writes (`temp → flush → rename`) bleiben unangetastet; kein `Mutex` über
  `.await`; Spaß an Parallelität darf nie die Idempotenz des Resume-Pfads
  (hash-verifizierte `clean_committed`) brechen.

## Ranking-Übersicht

| Rang | Idee | Nutzen | Aufwand | Risiko | Erster Schritt (Kosten) |
|---|---|---|---|---|---|
| P1 | Positionsbasierter Ordered-Commit (Middle-Skip-Loch) | Hoch (Korrektheit + doppelter Spend) | S | Niedrig | Unit-Test-Fall (0 LLM) |
| P2 | Continuity-Chaining für Pool-Worker | Hoch (Qualitäts-Parität zum Seriell-Pfad) | M | Mittel | Telemetrie-Baseline auslesen (0 LLM) |
| P3 | LPT-Dispatch im Fenster gegen Tail-Straggler | Mittel | S–M | Niedrig | Offline-Simulation aus `telemetry.jsonl` (0 LLM) |
| P4 | AIMD-Epoche + Stagger-Decay | Mittel | M | Mittel | Bench-Simulation über `m9_baselines.rs` erweitern (0 LLM) |
| P5 | Commit-Lane vom Dispatcher entkoppeln | Mittel (nur PerChunk/needs-review) | M | Mittel | Commit-Dauer-Messung an Logs (0 LLM) |
| P6 | Permit-Hold verkürzen (Scope/Repair) | Niedrig–Mittel | S–M | Niedrig | Repair-Anteil aus Telemetrie (0 LLM) |
| P7 | Abort-Salvage des contiguous Prefix | Mittel (selten, dann teuer) | M | Mittel | Abort-Zählung aus Logs (0 LLM) |
| P8 | Selective-Review in den Pool holen | Hoch, falls Selective genutzt wird | L | Mittel–Hoch | Bypass-Rate aus Telemetrie (0 LLM) |
| P9 | Kapitel-übergreifender Flow statt Drain-Barrier | Mittel | L+ | Hoch | Nur Skizze; erst P5/P8 |

---

## P1 — Positionsbasierter Ordered-Commit statt Index-Arithmetik (S / niedrig)

- **Fundstelle:** `src/agents/pipeline/commit.rs:173-183` (`pop_contiguous_ready`
  inkrementiert `*next` um 1 pro Pop), `:305` (`next_commit_idx = min(pending)`),
  `:443-465` + `:469-491` (Flush-Schleifen); Aufrufer-Kontext
  `flow.rs:555-561` (`clean_committed` aus Hash-Verifikation), `:637-641`
  (Refresh nur bei `drained == true`). Chunk-Indizes sind lückenlos `0..n-1`
  (`context/chunk.rs:207`, `index = chunks.len()`).
- **Hypothese (per Test zu falsifizieren):** Ist ein mittlerer Chunk bereits
  hash-clean committed und fehlt er daher in `pending`, bleibt der Buffer
  hinter dem Loch für immer liegen: `clean = {0,2}`, `pending = [1,3]` →
  Pop liefert `[1]`, `next = 2`, Chunk 3 strand­et im `done`-Map — auch im
  Tail-Flush (`:469`). Folge: `committed < total_pending` → `Ok(false)` →
  `flow.rs` aktualisiert `clean_committed` nicht und die Serial-Schleife
  übersetzt Chunk 1 **erneut** (Pool-Commit war schon auf Disk, das stale Set
  kennt ihn nicht), während das fertige Pool-Ergebnis von Chunk 3 verworfen
  wird. Der bestehende Test `streaming_flush_commits_contiguous_prefix_only`
  (`tests.rs:3633-3646`) deckt nur das „Loch wird später gefüllt“ ab, nicht
  das permanente Loch.
- **Experiment (0 LLM-Kosten, entscheidet die Hypothese):**
  1. Unit-Test: `buf = {1:…, 3:…}`, `next = 1`, kein Insert von `2` →
     Erwartung heute: erster Pop `[1]`, zweiter Pop leer, `buf` nicht leer.
  2. Mock-e2e-Resume-Fixture (Vorbild der Pool-Tests in `pipeline/tests.rs`):
     Chunk 0+2 hash-clean auf Disk, Chunk 1 Source editiert, Chunk 3 fehlt →
     Translator-Call-Zähler des `MockClient` auswerten.
  3. Fällt beides wie vorhergesagt aus: Fix = Map-Key auf **Pending-Position**
     statt `chunk.index` (Dispatcher nummeriert `pending` selbst durch,
     `pop_contiguous_ready` bleibt unverändert), plus Regressionstest.
- **Entscheidkriterium:** Test 1 rot oder Mock zählt >1 Übersetzung von
  Chunk 1 → umsetzen (S). Bleibt alles grün (z. B. weil ein Aufrufer die
  Lücke anders schließt — im gelesenen Code nicht sichtbar), Idee verwerfen
  und Befund im Test pinnen.
- **Warum zuerst:** kleinster Aufwand, schützt den Resume-Pfad (Geld + Zeit),
  und der Fix ist eine reine Dispatcher-interne Umnumerierung — Commit-
  Reihenfolge per Index bleibt bitgleich.

## P2 — Continuity-Chaining: Pool-Worker sehen den Vorgänger-Chunk (M / mittel)

- **Fundstelle:** `commit.rs:278-286` initialisiert
  `ParallelSnapshot.previous_translation` einmal aus `existing_translation`;
  danach existiert **kein einziger Write** auf das Feld (Pool-Worker lesen es
  nur, `pool.rs:185`). Der Serial-Pfad dagegen liest pro Chunk frisch von Disk
  (`worker.rs:149-150`, `last_translated_sentences`), sieht also die
  committeten Vorgänger-Sätze. Default `continuity_sentences = 3`
  (`model/config.rs:231-233`).
- **Hypothese:** Alle Pool-Chunks eines Kapitels (ab Chunk 1) werden mit
  derselben Kapitelstart-Continuity übersetzt. Pronomen-/Flow-Fehler an
  Chunk-Grenzen häufen sich gegenüber dem Serial-Pfad; GuardFallback (Pool)
  und Always/Selective (seriell) divergieren in der Qualität nicht wegen
  Review, sondern wegen fehlender Kontinuität.
- **Experiment:**
  1. **Baseline (0 LLM):** aus vorhandenen `telemetry.jsonl` je Modus
     (`review_verdict`, `outcome`, `retry_causes`) `needs_review`-Quote und
     Retry-Rate pro Chunk-Position vergleichen. Zeigt der Pool keinen
     Positions-Effekt, Hypothese verwerfen.
  2. **Prototyp:** Dispatcher übergibt beim Spawn für Chunk `k` die letzten
     `continuity_sentences` Sätze aus dem Vorgänger-Ergebnis, wenn `k-1`
     bereits in `done` liegt oder committet ist; sonst Snapshot-Fallback
     (heutiges Verhalten). Nur abgeschlossene Vorgänger — nie spekulative
     Drafts (das bleibt Lookahead im Serial-Pfad).
  3. **A/B:** gleiches Kapitel, GuardFallback, beide Varianten, je 3 Läufe;
     Metriken: `needs_review`-Quote, `retry_count` (`telemetry.jsonl`),
     Kapitel-Wall. Optional Qualitäts-Stichprobe: fertige Kapitel beider
     Varianten offline per Always-Reviewer bewerten (1× LLM-Kosten, klein).
- **Entscheidkriterium:** `needs_review` + Retries sinken sichtbar bei
  Wall ±10 % → behalten. Kein Unterschied → verwerfen (Continuity ist dann
  im Pool-Kontext schwächer gewichtet als befürchtet).
- **Aufwand/Risiko: M / mittel.** Berührt Spawn-Signatur + Snapshot-Semantik
  (`pool.rs:185`); Abort-/Reorder-Fälle müssen auf den Snapshot-Fallback
  zurückfallen. Kein Prompt-Byte-Umzug nötig (gleiche Sätze, nur frischer).

## P3 — LPT-Dispatch im Fenster gegen den Kapitel-Tail (S–M / niedrig)

- **Fundstelle:** Spawn strikt in Pending-Reihenfolge (`commit.rs:317-342`),
  In-flight-Cap `dispatch_bound = workers + 2` (`commit.rs:188-193`), Default
  `parallel_workers = 3`, Clamp 1..8 (`model/config.rs:235-237,321-322`).
  Jeder Chunk trägt `est_tokens` (`chunk.rs:209-214`); Commit-Reihenfolge ist
  davon unabhängig (`BTreeMap` + `pop_contiguous_ready`).
- **Hypothese:** Die Kapitel-Wall wird vom zuletzt gestarteten Chunk dominiert
  (Tail-Straggler). `est_tokens` korreliert mit der Generationsdauer
  (`gen_duration_ms` in der Telemetrie). Längste Chunks zuerst **innerhalb des
  Dispatch-Fensters** zu starten (Longest-Processing-Time) verkürzt den Tail,
  ohne die Commit-Ordnung anzutasten; Prev/Next-Source-Fenster bleiben
  index-basiert unverändert.
- **Experiment (0 LLM zuerst):**
  1. Offline-Simulation: aus `telemetry.jsonl` mehrerer Kapitel
     `gen_duration_ms` je Chunk ziehen, Dispatch-Politiken (Index wie heute
     vs. LPT im Fenster `bound`) mit `workers` parallelen Slots nachspielen →
     predicted Makespace-Vergleich. Korrelation `est_tokens` ↔
     `gen_duration_ms` direkt aus denselben Records prüfen.
  2. Nur wenn Simulation >10 % Gewinn zeigt: Live-A/B (1 Kapitel, 3 Läufe).
- **Entscheidkriterium:** Simulationsgewinn ≤10 % → verwerfen (Tail ist dann
  Provider-Varianz, kein Scheduling-Problem).
- **Aufwand/Risiko: S (Fenster-Sortierung) / niedrig.** Einzige Semantik-
  Änderung: Startreihenfolge; Commits, Continuity-Fenster und Telemetrie
  bleiben index-stabil.

## P4 — AIMD-Epoche: eine Halbierung pro Druck-Episode, Stagger mit Decay (M / mittel)

- **Fundstelle:** `runtime/aimd.rs:64-87` — `on_pressure` halbiert **pro
  Ereignis** (CAS-serialisiert); `on_clean_chunk` wächst +1 je 4. sauberem
  Abschluss (`:32-58`). Der Commit-Wrapper ruft `on_pressure` je aborted
  Worker (`commit.rs:350-351`). Parallel dazu: `pressure_delay_ms` wird per
  `fetch_max` gesetzt (`commit.rs:375-387`) und nur beim Slot-Wachstum auf 0
  zurückgesetzt (`:388-396`) — bleibt der Limiter am Floor, bleibt der
  Stagger dauerhaft auf der Decke. (Dasselbe „verfällt nie“-Muster wie
  `last_retry_after` in `llm.md` F7.)
- **Hypothese:** Eine 429-Episode mit W gleichzeitigen Workern erzeugt W
  Halbierungen (8→4→2→1), obwohl es **ein** Kongestionsereignis ist. Die
  Erholung dauert 4 saubere Abschlüsse je zurückgewonnenem Slot. Ist der
  Limiter am Floor, bleibt `pressure_delay_ms` zusätzlich für immer auf der
  Decke (`fetch_max` ohne Decay, Reset nur bei Wachstum).
- **Experiment (0 LLM):** `benches/m9_baselines.rs` (`bench_aimd_transitions`,
  Baseline `benches/baselines/m9.json`) um Episoden-Simulationen erweitern:
  Burst aus W Pressure-Events, dann Clean-Strom. Varianten: (a) Ist-Stand,
  (b) Epoche = max. 1 Halbierung je Fenster (Fenster endet beim nächsten
  Clean-Abschluss oder nach Zeit), (c) Stagger-Decay (Halbieren bei jedem
  erfolgreichen Spawn, Reset bei Clean-Streak). Metriken: Slot-Trajektorie,
  „time-to-recover“. Erst bei Bench-Sieg Live-A/B: Telemetrie-
  `aimd_slots`-Samples + `count_429`.
- **Entscheidkriterium:** Epoche-Variante erholt sich deutlich schneller,
  ohne bei simuliertem Dauer-429 (alle Events Pressure) langsamer zu
  drosseln. Floor 1 bleibt in jeder Variante.
- **Aufwand/Risiko: M / mittel.** `AimdLimiter` ist atomics-only und gut
  testbar; das Residuum ist Semantik („was ist eine Episode“), per Bench
  plus Live-Zähler zu pinnen.

## P5 — Commit-Lane vom Dispatcher entkoppeln (M / mittel, Messung zuerst)

- **Fundstelle:** Der Dispatcher-Loop (`commit.rs:408-465`) awaited
  `join_next`, committet dann jeden fertigen Chunk **sequentiell im selben
  Loop**: `append_chunk_with_hash` (`:86-94`), ggf. Orchestrator-Metadata-
  Turn mit Hold-Retry-Schleife (`:110-148`), bei needs-review
  `sync_lexicon_for_needs_review` (`:63-64`, ruft denselben Metadata-Turn,
  `presync.rs:640-662`). Währenddessen laufen weder neue Spawns noch
  Joins. Entlastung nur über die Skip-Pfade: ChapterPreSync überspringt
  den Turn immer (`pool.rs:567-572`), PerChunk nur ohne Discoveries
  (plus lokaler Prefilter im Turn selbst, `presync.rs:672-678`).
- **Hypothese:** In PerChunk-Betrieb mit vielen Discoveries (oder bei
  needs-review-Sync) frisst die Commit-Zeit einen relevanten Anteil der
  Kapitel-Wall; der Pool hungert, während der Dispatcher Metadata-Turns
  awaited. In ChapterPreSync ist der Effekt klein — die Idee ist
  modusabhängig.
- **Experiment:** Zuerst messen (0 LLM): Commit-Dauern aus Log-Zeitstempeln
  (`debug.log`) bzw. einen temporären Zähler `dispatcher_blocked_ms` je
  Chunk (nur Messung, kein Umbau). Anteil an der Kapitel-Wall bestimmen.
  Erst wenn >10 %: Prototyp — separater Commit-Task über mpsc-Kanal;
  Reihenfolge bleibt durch `pop_contiguous_ready` im Commit-Task
  garantiert, Acc-Fold + `gate()` (Pause/Stop) wandern mit.
- **Entscheidkriterium:** Gemessener Blockier-Anteil <10 % → verwerfen.
  Sonst A/B: Kapitel-Wall und mittlere `queue_wait_ms` (Telemetrie).
- **Aufwand/Risiko: M / mittel.** Hauptrisiko ist die Append-Reihenfolge
  (Datei-Reihenfolge der Marker) und das `Acc`-Threading; beides durch
  den sequentiellen Commit-Task gewahrt, aber alle Pool-Tests sind das
  Gate.

## P6 — Permit-Hold verkürzen: Scope vor Permit, Repair separat (S–M / niedrig)

- **Fundstelle:** Worker akquiriert das AIMD-Permit **vor** dem
  Reference-Scope (`pool.rs:156-162` vs. `:174-183`) und hält Permit +
  Translation-Lane-Guard (`:201`) über Attempts **und** Guard-Repair
  (`:378-390`). Der Scope-Call selbst ist konditional (nur bei
  fehlenden/überlaufenden Einträgen, `attempt.rs:44-56`) und ist ein
  Decisions-Roundtrip auf dem kritischen Pfad; im Pool läuft er unter
  dem Permit.
- **Hypothese:** Scope-Calls und Repairs verlängern den Permit-Hold
  messbar und verzerren die AIMD-Slots (`queue_wait_ms` steigt für
  wartende Chunks, ohne dass der Translator selbst Druck macht).
- **Experiment (0 LLM zuerst):** Aus `telemetry.jsonl`: Anteil
  `repair_ms` an `gen_duration_ms`; `queue_wait_ms`-Verteilung. Eine
  saubere Scope-Kennzeichnung fehlt im Record (Usage ist addiert) —
  falls nötig, ein additives Feld. Erst bei sichtbarem Anteil:
  Varianten (a) `build_scoped_reference_ctx` **vor** Permit-Acquire
  (Scope ist kein Translator-Druck), (b) Repair in eigene Permit-Klasse
  mit kleinerer Decke.
- **Entscheidkriterium:** Repair+Scope <15 % der Hold-Zeit → verwerfen.
  Sonst A/B über `queue_wait_ms` und Kapitel-Wall.
- **Aufwand/Risiko: S–M / niedrig–mittel.** (a) ist eine Reihenfolge-
  Änderung zweier Blöcke; (b) berührt die Permit-Semantik des M6-Lane-
  Guards und braucht die Scheduler-Tests als Gate.

## P7 — Abort-Salvage: contiguous Prefix vor dem Kapitel-Abbruch committen (M / mittel)

- **Fundstelle:** Ein aborted Worker-Ergebnis beendet den Pool sofort
  (`commit.rs:425-427`, `return Err`); der `done`-Buffer wird verworfen,
  das fallengelassene `JoinSet` abortiert gesunde Siblings. Der
  Stall-Guard tut dasselbe (`:408-418`, `abort_all`). Eine
  NeedsReview-Shell für leere Ergebnisse existiert (`:38-52`), wird vom
  Abort-Pfad aber nie erreicht. Auf Disk committete Chunks überlebt der
  Rerun über `clean_committed` — verloren sind nur fertig-gerechnete,
  aber ungecommittete Buffer-Ergebnisse und In-flight-Siblings.
- **Hypothese:** Bei transienten Aborts (429 nach Retries, Transport-
  Abbruch) geht bezahlte Arbeit verloren, die der Rerun erneut kauft.
  Seltenes Ereignis, hohe Kosten pro Ereignis.
- **Experiment:** Zuerst zählen (0 LLM): `outcome=aborted` in der
  Telemetrie + Log-Häufigkeit; optional Buffer-Größe beim Abort mitloggen
  (1 Zeile, Messung). Ist der typische Verlust ≥1 fertiger Chunk:
  Implementierung — vor dem `Err` den contiguous Prefix aus `done`
  committen, abgebrochenen Chunk als NeedsReview-Shell behandeln
  (transiente Fälle) statt Kapitel-Abbruch. Run-Level-Abort bei
  Rate-Limit-Erschöpfung bleibt explizit bestehen (gewollte Semantik).
  Gate: Mock-Fixture mit injiziertem Abort in `pipeline/tests.rs`.
- **Entscheidkriterium:** Abort-Rate × Ø verlorene Chunks ≈ 0 → verwerfen.
- **Aufwand/Risiko: M / mittel.** Unterscheidung „transient vs. fatal/intentional“
  muss an der Fehlerquelle getroffen werden (Stichwort F1 aus `pipeline.md`:
  gemeinsame Klassifikation seriell/parallel), nicht am gerenderten Text.

## P8 — Selective-Review in den Pool holen (L / mittel–hoch)

- **Fundstelle:** Der Pool läuft nur in `ReviewMode::GuardFallback`
  (`flow.rs:624-641`). `Always` und `Selective` laufen seriell mit
  1-deep Lookahead-Speculation (`worker.rs`, `lookahead.rs`); Selective
  gated den Reviewer-Call per Risiko pro Chunk (M5) und spart Calls
  (`review_verdict = bypassed` in der Telemetrie).
- **Hypothese:** Selective-Nutzer zahlen den Preis des Serial-Pfads
  (Lookahead kompensiert nur einen Chunk Tiefe), obwohl die meisten
  Chunks gar keinen Reviewer-Call bekommen. Die Review-Entscheidung
  gehört in den Worker (Risiko-Gate lokal, Reviewer-Call nur bei
  Treffer), dann ist der Pool für alle Modi nutzbar.
- **Experiment:** Zuerst Baseline (0 LLM): aus `telemetry.jsonl`
  `bypassed`-Quote und Review-Anteil an der Wall im Selective-Modus.
  Dann Prototyp: Pool-Worker führt nach Draft + Guard dasselbe
  Risiko-Gate aus (`review.rs`/`risk.rs`-Logik) und ruft den Reviewer
  nur bei Bedarf — unter Permit oder eigener Permit-Klasse (Abhängigkeit
  P6). Qualitäts-Gate: Stichprobe der übersprungenen Chunks offline per
  Always-Reviewer nachbewerten (übersehene Rejects zählen).
- **Entscheidkriterium:** Wall-Gewinn bei gleicher Reject-Abdeckung
  (Stichprobe) → Ablösung des Serial-Pfads für Selective prüfen.
  Übersehene Rejects >0 in der Stichprobe → verwerfen oder Gate schärfen.
- **Aufwand/Risiko: L / mittel–hoch.** Vereinheitlicht seriell/parallel
  (F1-Dedup aus `pipeline.md` ist Vorarbeit); größter Hebel, aber erst
  nach P2 (Continuity-Parität), sonst vergleicht man Äpfel mit Birnen.

## P9 — Kapitel-Flow: Drain-Barrier aufweichen (Fernidee, L+ / hoch)

- **Fundstelle:** Kapitel sind Barrieren: Pool-Drain (`flow.rs:624-641`),
  danach Snapshot-Neubau; Überlappung existiert nur für Presync des
  Folgekapitels (`:619-623`, `spawn_next_chapter_presync`) und den
  Lore-Curator (`:742-760`). Der Pool idelt am Kapitelende, während der
  letzte Chunk läuft und die Commits der letzten Chunks sequentiell
  durchlaufen.
- **Idee (kein Experiment in dieser Runde):** Erste Chunks von Kapitel
  N+1 dispatchen, sobald N+1-Snapshot + Presync stehen und der Pool
  Slots hat — Commit-Reihenfolge bleibt pro Kapitel, Append-Dateien je
  Kapitel getrennt. Voraussetzung: P5 (Commit-Lane) und P8 (Modus-
  Vereinheitlichung), sonst drei Steuerungslogiken gleichzeitig.
- **Vor-Messung (später, 0 LLM):** Leerlauf am Kapitelende aus Telemetrie
  (letzte Fertigstellung vs. Kapitelende, Slot-Auslastung der letzten
  10 % der Wall). Ohne sichtbaren Leerlauf keine Umsetzung.
- **Aufwand/Risiko: L+ / hoch.** Snapshot-/Workspace-Kontextwechsel im
  laufenden Pool, Fehler-Semantik über Kapitelgrenzen (Abort in N+1
  während N committet). Bewusst ans Ende des Rankings.

---

## Abhängigkeiten und empfohlene Reihenfolge

1. **P1 sofort** (S, unabhängig, 0-LLM-Test entscheidet).
2. **P3-Simulation und P4-Bench** parallel dazu (beide 0 LLM, nur
   Auswertung/Erweiterung bestehender Artefakte).
3. **P2 vor P8**: Continuity-Parität ist die Voraussetzung, um
   Selective im Pool fair zu bewerten.
4. **P5/P6/P7:** erst die 0-LLM-Messungen (Blockier-Anteil, Hold-Anteile,
   Abort-Verluste) — alle drei sind „messen, dann entscheiden“.
5. **P9** frühestens nach P5 + P8.

## Bewusst keine Idee (geprüft, verworfen)

- **Größere `dispatch_bound`:** `workers+2` (`commit.rs:188-193`) ist ein
  bewusster Bounded-Dispatcher-Deckel (M2); mehr In-flight-Tasks ohne
  Permit-Gewinn verlagert nur Queue-Zeit in die Tasks. Falls P3/P6
  Queue-Zeit als Problem zeigen, ist das der Hebel — nicht vorher.
- **Chunk-Größe nur für Parallelität verkleinern:** Der Token-Budget-
  Manager (`flow.rs:492-515`) lernt bereits und schrumpft nur; kleinere
  Chunks kaufen Parallelität mit mehr Calls und mehr System-Prefix-
  Overhead (s. `ideas-llm-2026-12-11.md` L1/L8). Kein eigenständiger Hebel
  ohne diese Messungen.
- **Semaphore durch unbegrenztes Spawnen ersetzen:** Der Bounded
  Dispatcher ist Crash-/Stop-Verhalten tragend (`abort_all` auf kleinem
  Set, `commit.rs:404-418`); ein Umbau bräuchte einen eigenen Nachweis.

## Referenz

- `ai-guide/research/pipeline.md` F1–F15 (Cleanup; F1-Klassifikation ist
  Vorarbeit für P7/P8, F4-Arc-Klone bleiben eigenständig).
- `ai-guide/research/ideas-llm-2026-12-11.md` L4 (Stagger/Cache-Warm ist
  dieselbe Stellschraube wie P4), L1 (Metering verbessert auch P5/P6).
- `benches/m9_baselines.rs` + `benches/baselines/m9.json` (P4);
  `telemetry.jsonl` je Volume (P2/P3/P5/P6/P7/P8-Baselines).