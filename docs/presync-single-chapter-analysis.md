# Warum ein Einzelkapitel-Start den vollen Presync/Window-Scan auslöst

Stand: `main` @ `1663010` (v0.16.0). **Nur Analyse — kein Code geändert, nichts umgebaut.**
Frage: „Kapitel 50 übersetzen starten“ → erst Pre-Sync + Window-Scan
(~8 min), dann erst Übersetzung. Braucht es das in diesem Umfang?

**Kernantwort:** Der Volumen-Scan kennt die ausgewählte Kapitelmenge
nicht. Er läuft bei *jedem* Pipeline-Start volumenweit ab Kapitel 1 —
unabhängig davon, ob die Queue ein Kapitel oder das ganze Volumen
enthält. Bei einem frischen/geänderten Volumen ist das der
8-Minuten-Block; die für Kapitel 50 selbst nötige Arbeit (Kapitel-
Presync, gecappt auf 20 Calls) ist ein Bruchteil davon. Zusätzlich
kann der Volumen-Fingerprint bei großen Volumen *nie* „done“ werden
(Deferred-Surplus blockiert das Marker-Setzen), sodass auch
Wiederstarts erneut in den Scan einlaufen.

## 1. Startpfad Einzelkapitel: was vor dem ersten Translator-Call läuft

Alle Einstiege konvergieren auf dieselben Hooks — die Solid-Web kein
Übersetzungs-Start (in `src/web/` existiert kein `run_pipeline`-Aufruf,
nur Requeue/Aktionen); TUI und CLI schon:

| Einstieg | Pfad |
|---|---|
| TUI Einzel-/Mehrfachkapitel | `request_translation` → `begin_translation_with_checkpoint` (`src/app/screens/translation.rs:23,121`) → `run_pipeline(ctx, chapters)` (`:252`) |
| TUI Projektlauf / Batch | `run_project_pipeline` (`src/app/screens/translation.rs:527`) |
| CLI headless `--chapters …` | `HeaderlessSelection` (`src/headless.rs:77-93`) → `run_project_pipeline` (`src/headless.rs:614`) |

`run_pipeline` seedet die Queue und ruft dann **unbedingte**
Volumen-Hooks, *bevor* irgendein Kapitel startet
(`src/agents/pipeline.rs:442-446`; identisch pro Volumen im
Projektlauf, `pipeline.rs:484-510`):

1. `ensure_bible_before_volume` (`src/agents/pipeline/flow/volume.rs:41-74`)
2. `maybe_run_prepass` (`flow/volume.rs:110-119`) — dessen **erster**
   Schritt ist `maybe_run_volume_scan`, vor jedem Prepass-Gate
   (`flow/volume.rs:111-119`, `scanner.rs:822-830`)
3. Erst danach `run_volume_chapters` → pro Kapitel `process_chapter`

`maybe_run_volume_scan` ist nur durch Kill-Switch
(`SHOYA_STRUCTURED_PRESYNC=0`, `presync_structured.rs:40-49`) oder
Stop deaktivierbar — **nicht** durch die Kapitel-Queue, nicht durch
Orchestrator-Modus/Profil, nicht durch `prepass_done`
(`scanner.rs:808-830`). Die Queue (`[50]`) ist zu diesem Zeitpunkt
längst geseedet (`pipeline.rs:442-443`), wird vom Volumen-Scan aber
nie gelesen.

Innerhalb des Kapitels läuft die Presync-Kette (Scanner-Sprachen:
Union; scannerlose Sprachen: nur Window-Scan) **vor** dem
Context-Snapshot und damit vor dem ersten Chunk-Call
(`src/agents/pipeline/flow/chapter.rs:824-844`):
`prepare_chapter` (Chunking + Resume-Scan) → `run_chapter_presync`
(Seed-Guard → Window-Extraction → Union-Klassifikation →
Enrichment/Apply, `src/agents/pipeline/presync.rs:684-781`) →
Snapshot einfrieren → Pool/Serial-Phase. Bei vollständig
committetem Kapitel (`skipped == total`) fällt nur dieser
Kapitel-Presync weg (`chapter.rs:824`) — Bible- und Volumen-Scan
davor laufen trotzdem.

## 2. Window-Scan-Scope: was „Window“ bedeutet und warum Kapitel 50 nicht bei 50 beginnt

- **Window** = Textfenster von max. **6.000 Zeichen** an Satzgrenzen,
  **1 Satz Überlappung** zum Folgew Fenster, Einzel-Sätze ggf.
  hart geschnitten (`window_scan.rs:41,131-171`). Pro Window genau
  **1 strukturierter LLM-Call** (+1 Retry), max. 64 Einträge,
  Completion-Cap 16.384 (`window_scan.rs:44-49`).
- **Volumen-Scan-Scope:** alle `raw/ch_*.md` des Volumens, gelesen
  ab Kapitel 1 (`scanner.rs:641-656`), algorithmisch im CPU-Scan
  aggregiert (`scanner.rs:706-710`), Fenster in Kapitelreihenfolge
  geplant. Budget: **50 Windows** ≈ 300k Zeichen, **13×40=520**
  Klassifikations-/Enrichment-Kandidaten, **76 Calls gesamt**
  (`scanner.rs:43-61`). Darüber hinausgehendes wird als
  `deferred` gezählt und soll per Kapitel-Presync nachgeholt werden.
- Die Reihenfolge ist hart: `extract_and_apply` plant Windows in
  Kapitelreihenfolge und verbraucht das Budget auf die **ersten**
  uncached 50 (`window_scan.rs:509-524`). **Ein Scan für Kapitel 50
  beginnt daher bei Kapitel 1** und erreicht Kapitel 50 bei einem
  Normalvolumen (viele Kapitel × mehrere Windows) im Volumen-Scan
  gar nicht — dessen Windows holt erst der Kapitel-Presync nach.
- Kette im Volumen-Scan (`union_scan_capped`, `union_scan.rs:475-608`):
  Window-Extraction (`buffered(3)`, `window_scan.rs:530-541`) →
  Reconciliation gegen Roster → Klassifikation der Unbestätigten
  (`buffered(3)` seit W9, `union_scan.rs:384-390`) →
  Enrichment/Apply (**weiterhin strikt seriell**,
  `scanner.rs:324-407`).
- Kapitel-Presync desselben Kapitels ist dagegen begrenzt:
  Union-Verdrahtung mit **20 Calls gesamt** (`union_scan.rs:665-680`),
  Window-only-Pfad mit **20 Windows** (`scanner.rs:69-77`,
  `window_scan.rs:742`).

## 3. Cache-Zustand: wann ein Neustart spart — und wann nicht

Drei getrennte Caches, drei verschiedene Granularitäten:

| Cache | Key / Granularität | Datei | Invalidiert durch |
|---|---|---|---|
| **Volumen-Fingerprint** (S4) | Hash über **alle** (Kapitelnummer, Kapiteltext-Hashes) + Version (`scanner.rs:581-592`) | `Vol_NN/VOLUME.md`-Datenblock (`workspace/domain/volume.rs:99-105`) | **Jede** Textänderung/Addition/Entfernung irgendeines Kapitels; gelesen `scanner.rs:661-670` |
| **Window-Done-Cache** (S3) | Salted Hash pro Window: Prompt-Version + System-Prompt + Modell + Windowtext (`window_scan.rs:58-62,173-176`); pro Kapitel in `VOLUME.md` (Cap 8.192) | `VOLUME.md` (`workspace/domain/volume.rs:57-97`) | Text-/Prompt-/Modell-/Systemänderung des jeweiligen Windows; fehlgeschlagene Windows nie eingetragen (`window_scan.rs:549-554`) |
| **Class-Cache** (W17/W4) | Pro Kandidat: System/Schema-Hash, Kontext-Salt (= Enrichment-System inkl. STYLE+Bible), Provider/Modell/Reasoning, Temp 0.2, **Ganzkapitel-Hash**, Surface, Kontext, Evidence (`class_cache.rs:172-211`) | `Vol_NN/class-cache.json`, Cap 8.192 (`workspace/mod.rs:79-83`, `class_cache.rs:45-50`) | U. a. Bible-/Style-Änderung (konservativer Salt, `class_cache.rs:26-32`), Kapiteltextänderung; Enrichment wird **nie** gecacht (`class_cache.rs:9-12`) |
| **Bible/Digests** | Pro Kapitel `source_hash` über Volltext; Envelope-Fingerprint über alle Kapitel (`volume_bible.rs:79-99`) | `Vol_NN/digests.json`, `VOLUME_BIBLE.md` | Geänderte Kapitel werden einzeln neu gemappt (Clip 6.000 Zeichen, Breite 8, `volume_bible.rs:43-49,296-330`), Reduce (1 Call) nur bei Fingerprint-Mismatch (`volume_bible.rs:285-305`) |

**Der entscheidende Defekt für Wiederstarts:** Der
Volumen-Fingerprint wird nur gesetzt, wenn der Scan **komplett ohne
Deferred** durchlief (`scanner.rs:594-608`:
`windows_deferred == 0 && deferred == 0 && !failed`). Jedes Volumen
mit mehr als 50 Windows bzw. 520 Kandidaten **deferred per Design**
— der Fingerprint wird dort nie gespeichert, das 0-Call-Gate
(`scanner.rs:662-670`) kann nie treffen. Jeder Neustart läuft dann
erneut in den Volumen-Scan ein: Fenster, die bereits done sind,
kosten nichts (und verbrauchen kein Budget, `window_scan.rs:512-515`),
aber der Scan arbeitet sich auf die **nächsten** 50 uncached Windows
vor und zahlt Klassifikation (Class-Cache-Hits helfen nur bei
unverändertem Salt/Kapiteltext) plus Enrichment frisch nach. Erst
wenn Roster vollständig und nichts mehr deferred ist, kann der
Marker je gesetzt werden.

**Erklärt das die 8 Minuten?** Für ein frisches Volumen (kein
Done-Cache) ja, als Größenordnung: 50 Windows × Ø 43,5 s / Breite 3
≈ 12 min Worst-Case-Schätzung [INFERENCE aus den Bus-Ø-Werten §4],
dazu Klassifikation (13 Batches × Ø 26,8 s / Breite 3 ≈ 2 min) und
serielles Enrichment. Für ein reifes Volumen mit vollem Roster
müsste der Neustart dagegen fast gratis sein — die
Fingerprint-Lücke (§6b) verhindert genau den sauberen 0-Call-Pfad.

## 4. Bus-Evidenz (read-only)

Quellen: `docs/night-audit-perf.md` (19.12., Bus-Aggregate vor
W9/W17) + heutiger Bus-Stand nach Rotation (20.12., nur noch
17 `llm_finished`-Records übrig: 1,1 MB aktuell + 5,2 MB `.1` ohne
einen einzigen `llm_finished` — Rotationsverlust).

**Historisch (S2, sauberer Volumen-Hauptlauf, 993 Calls):**

| Scope | Calls | Ø | p50 | Call-Summe |
|---|---|---|---|---|
| window-scan | 71 | 43,5 s | 42,5 s | 51,5 min |
| union-classification | 141 | 26,8 s | 26,3 s | 62,9 min |
| scanner-enrichment | 117 | 7,6 s | 5,3 s | 14,9 min |

(`night-audit-perf.md:59-70`.) Presync-Kette gesamt 329 Calls /
129,3 min Call-Summe = 34,6 % des Laufs; pro Kapitel ≈ 165 s
Call-Summe (Window 66 s + Union 80 s + Scanner 19 s); Überlappung
mit Translator nur 117/329 Calls (`night-audit-perf.md:85-94,145-149`).
Extremwert Kapitel 1: 13 Union-Calls seriell ≈ 452 s reine
Wartezeit vor der ersten Übersetzung (heute durch W9-`buffered(3)`
abgefedert, `night-wave2-report.md:12`). Session 1 (abgebrochen):
55 Fenster-Calls Ø 44,8 s „vorweightig“ — das ist der Volumen-Scan
vor Kapitel 1 (`night-audit-perf.md:149`).

**Heute übrig (20.12.):** 17 window-scan-Calls, Kapitel 52–58,
Ø 53,7 s, p50 45,6 s, p95 ≈ 129 s, Σ 15,2 min, in zwei reinen
Window-Segmenten ohne jeden Translator-Call dazwischen (Segmente
über >120-s-Lücken getrennt, Methode `night-audit-perf.md:29-32`).
Konsistent mit volumenweitem Window-Scan vor Kapitelstart,
n = 17 aber dünn.

**Ehrliche Grenze:** Eine saubere Trennung „(a) Volumen-Start“ vs.
„(b) Einzelkapitel-/Resume-Start“ gibt der Bus **nicht** her.
Window-Calls tragen Agent + Kapitel (`window_scan.rs`-Scope), aber
Volumen-Scan- und Kapitel-Presync-Windows sind im Bus
ununterscheidbar; die historischen Segmente S1/S2 sind
Volumen-Queues ab Kapitel 1, kein isolierter Einzelkapitel-Start
ist im Bus auffindbar. Die 8-Minuten-Wahrnehmung wird durch
Code-Budgets × gemessene Ø-Dauern gestützt (§3), nicht durch einen
einzelnen gemessenen Einzelkapitel-Lauf — der existiert im
vorhandenen Datenmaterial nicht. p95-Werte historisch: aus den
Audit-Aggregaten liegen nur Ø/p50 vor; der heutige Rest-Bus liefert
p95 ≈ 129 s (n = 17, s. o.).

## 5. Notwendigkeit je Schritt für EIN Kapitel

Was die Übersetzung von Kapitel X wirklich braucht, bestimmt der
Snapshot: Er wird **nach** dem Kapitel-Presync eingefroren
(`chapter.rs:835-844`) und pro Chunk nur mit den zum Chunktext
passenden Einträgen gefiltert (Caps: `glossary_terms_for_chunk`/`characters_for_chunk`,
`snapshot.rs:122-156`, Anwendung `attempt.rs:148-149`). Einträge
aus Kapitel 1–49, die in Kapitel 50 nicht matchen, landen nie im
Prompt — ihre Vorab-Extraktion ist für Kapitel 50 wirkungslos.

| Schritt | Für Kapitel X nötig? |
|---|---|
| Bestehendes Roster/Glossar auf Disk | Ja — aber schon bezahlt, Snapshot liest nur (0 Calls) |
| Kapitel-Presync von X (Windows von X + Klassifikation + Enrichment) | **Ja, der eigentliche Wert:** kanonische Namen/Terme von X stehen vor Chunk 1 im Snapshot. Ohne ihn fängt Chunk 1 blind an; Per-Chunk-Metadata-Turns holen erst nach dem Commit nach (inkonsistente Erstformen möglich) |
| Volumen-Scan Kapitel 1..X−1 | **Nein** für Korrektheit. Nutzen nur: Alias-/Form-Reichtum früherer Kapitel für Namen, die auch in X vorkommen (X-Presync deckt die in X *vorkommenden* Formen ab), und Roster-Vollständigkeit für spätere Queue-Kapitel — die bei ihrem eigenen Presync ohnehin nachgezogen werden (Deferred-Re-Entry ist Design, `scanner.rs:9-13`) |
| Bible-Map über alle Kapitel | Für X nur als Kontext (≤40 Zeilen, statischer Prefix). Resumierbar pro Kapitel; bei frischem Volumen einmal ~1,7 min Wall (274 Calls, `night-audit-perf.md:379`) — aber der *Map*-Anteil ist volumenweit, während X nur die fertige Bible liest. Ausfall ist best-effort: Lauf geht ohne Bible weiter (`flow/volume.rs:69-72`) |
| Prepass | Nur bei leerem Roster (Seed); sonst durch `prepass_done`/Versuchs-Cap/Scan-Seed meist übersprungen (`flow/volume.rs:120-142`) |

Qualität hängt an der **Vollständigkeit des Rosters für die in X
vorkommenden Surfaces** — die liefert der Kapitel-Presync. Der
Volumen-Scan ist Volumen-Vorbereitung auf Vorrat, sinnvoll für
einen Volumendurchlauf ab Kapitel 1 („chapter 1 is translated nearly
blind“ ohne Seed, `prepass.rs:3-9`), aber für einen
Einzelkapitel-Start reine Wiederholung des… bzw. Vorwegnahme
späterer Kapitel-Presyncs.

## 6. Optionen (Bewertung, nichts umgesetzt)

| Option | Idee | Effekt bei Einzelkapitel | Qualitäts-/Konsistenzrisiko | Aufwand | Bricht |
|---|---|---|---|---|---|
| **(a) Scan-Scope auf Queue einschränken** | `run_volume_scan`scoped auf die bereits geseedete Queue (`pipeline.rs:442-443`) statt `volume_raw_chapters` ab 1 | **Größter Hebel:** frisches Volumen zahlt nur Kapitel-X-Scan statt 50 Windows ab Kapitel 1; ~8–12 min → ~1–3 min [INFERENCE §3/§4] | Gering: Alias-Reichtum früherer Kapitel fehlt bis zu deren eigenem Presync (der bei Queue-Start ohnehin läuft); Form-Konsistenz für X bleibt durch X-Presync gewahrt | klein–mittel (Chapter-Liste durchreichen, Fingerprint-Scope anpassen) | Annahme „Volumen-Scan seedet alles vor Kapitel 1“; bei Queue ab Kapitel 1 / Vollvolumen unverändert |
| **(b) Fingerprint-/Cache-Lücke schließen** | Teilfortschritt persistieren: Marker für „alle Windows bis Budget done“ bzw. Fingerprint des gescannten Teilumfangs; Wiederstart = echtes 0-Call-Gate | Neustarts auf reifem Volumen → ~0 s Scan; verhindert die 50-Windows-pro-Start-Wanderung (§3) | Gering, wenn Key weiter alle Texte hasht; Risiko nur Stale-Roster bei falschem Scope | klein | Aktuelle Semantik „done nur bei deferred-frei“ (`scanner.rs:605`) |
| **(c) Lazy/Hintergrund** | Übersetzung startet sofort; Scan läuft im Hintergrund und landet vor dem *nächsten* Kapitel-Snapshot | Erster Translator-Call nach ~0 s Presync | Mittel: Chunk 1 von X ohne X-eigene Namen (Metadata-Turn fängt erst nachinstanzlich); Background-Lane wartet heute, solange Translation aktiv ist (`night-audit-perf.md:130-140`) — der „Hintergrund“ müsste erst permit-fähig werden | mittel–groß | Snapshot-Freeze-Garantie „Presync vor Snapshot“ (`snapshot.rs:17-22`) |
| **(d) Status quo** | Volumen-Scan wie heute für jeden Start | Einzelkapitel zahlt Volumenpreis; Vollvolumen profitiert (Kapitel 1 nicht blind) | Keins — aber Zeitpreis pro Einzelstart und pro Restart (Fingerprint-Lücke) | 0 | Nichts; nur die Nutzerwahrnehmung bleibt |
| **(e) Scope-Schwelle (a)+(b) kombiniert** | Voller Volumen-Scan nur bei Queue, die bei Kapitel 1 beginnt oder einen Schwellwert (Anzahl/Anteil) erreicht; sonst Queue-Scope; dazu (b) | Einzelstart schnell **und** Wiederstart gratis; Volldurchlauf behält den Seed-Gewinn | Wie (a), durch Schwelle gedeckelt | mittel | Wie (a), plus Schwellen-Heuristik als neue Tuning-Stelle |

## 7. Empfehlung

**Zuerst (a), direkt gefolgt von (b).** Entscheidender Tradeoff:
Roster-**Vollständigkeit auf Vorrat** (Volumen-Scan ab Kapitel 1)
gegen **Zeit bis zum ersten übersetzten Chunk** bei
Einzelkapitel-Starts. Der Vorrat ist für Kapitel 50 nachweislich
wirkungslos (§5: Snapshot filtert pro Chunk; X-Presync deckt die
in X vorkommenden Formen ab; Deferred-Re-Entry ist ohnehin das
Design für alles, was Budget/Queue nicht erreicht). (a) ist klein,
weil die Queue im `PipelineCtx` beim Scan längst feststeht
(`pipeline.rs:442-443` vs. `scanner.rs:641-656`). (b) ist die
unabhängige, noch kleinere Reparatur der Restart-Lücke (§3):
Ohne sie zahlt auch ein korrekt gescanntes Volumen bei jedem
Start erneut. (c) ist später möglich, braucht aber
Lane-Permits und opfert die Snapshot-Garantie — erst nach
(a)+(b) lohnt sich die Messung, ob überhaupt noch Bedarf besteht.
