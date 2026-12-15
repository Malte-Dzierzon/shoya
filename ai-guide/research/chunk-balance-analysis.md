# 6.2 Chunk-Balancing — Analyse (B2, READ-ONLY)

Basis `c5b8022`, AGENT.md §2/§5. Reine Analyse, kein Prod-Code. Daten:
`/home/xealom/bookshelf/lotm-de/Vol_01/telemetry.jsonl` (Schema v3, 57 Zeilen)
+ `src/agents/context/chunk.rs` (Greedy-Packing, Anti-Fragmentierung,
Structural Breaks) + Dispatcher `src/agents/pipeline/commit.rs`.

## Verdikt

| Hebel | Effekt (strukturell bzw. modellierte Projektion) | Empfehlung |
|---|---|---|
| **B1 LPT-Dispatch** (Fenster-Sortierung nach `est_tokens`) | **0,0 %** Makespan auf allen auswertbaren Kapiteln (strukturell: s. Befund 3) | **Nein.** Kein Code-Umbau. Fällt klar durch das >10 %-Gate aus `ideas-pipeline-2026-12-11.md` P3. |
| **Balancierteres Packing** (Remainder-Rebalance) | **Nicht gemessen, nur modelliert:** −6…−9 % (per-Chunk-Skalierung) bis −22,6 % (summen-erhaltend), nur 2-Chunk-Kapitel | **Optional, nur eng begrenzt** (s. u.). Nicht als Perf-Maßnahme freigeben; nur falls ohnehin an `chunk.rs` gearbeitet wird. |

Der dominante Varianz-Treiber ist **nicht** das Packing: TTFT (~36 % der
`gen_duration_ms`, Median 30 s), das 2-Calls-pro-Chunk-Protokoll
(`attempts=2` in der großen Mehrheit der deduplizierten Spans; `length_truncation` dominiert mit 17×) und
Provider-Varianz (gleicher Chunk, identischer Prompt: Laufzeit-Ratio
1,01–1,32) schlagen die Token-Balance. Alle Balancing-Prozentwerte unten sind **modellierte Projektionen, keine Messungen** (s. Befund 3). Beides liegt außerhalb von B2.

## Daten & Methode

- 57 v3-Zeilen, Kapitel 2–21 (17 Kapitel), 11 Runs, Modelle
  `beam-contributor` (47) / `muse-ember-1.1-free` (10), `aimd_slots=3`
  soweit gesetzt (48× `aimd_slots=3`, Rest `None` auf kontaminierten Spans), 0× 429/5xx/Stall.
- **v3 enthält kein `est_tokens`-Feld** (weder `est_tokens` noch
  `source_est_tokens`; Letzteres ist v4, `telemetry.rs:28,55,234-238`).
  `est_tokens` wurde aus `raw/ch_*.md` mit der Logik aus `chunk.rs`
  (Defaults Target 2500 / Hard-Cap 3400, `model/config.rs:256-262`)
  rekonstruiert. Validierung: Spearman(`est_recon`,`prompt_tokens`) = 0,76
  (n=27). Ausnahmen: ch02 (Raw seither ersetzt, 101 Zeichen) von der
  est-Auswertung ausgeschlossen; 8 Rohzeilen mit `prompt_tokens > 6000`
  (7 nach Dedupe, Reviewer-Rekonstruktion; bis 18 745,
  `needs_review`/Review-verdächtig) sind kontaminiert und
  werden getrennt als Sensitivität geführt („clean“ = dedupliziert,
  `0 < prompt_tokens ≤ 6000`, n=19; Reviewer-Rekonstruktion n=18 — Tie-Differenz ±1).
- Dedupe pro `(chapter, chunk)`: bevorzugt `committed` mit Prompt, sonst
  neueste Span. `gen_duration_ms` summiert alle Translator-Calls inkl.
  Repair (`telemetry.rs:240-248`), enthält also TTFT + Retries.
- Simulation: ideale List-Scheduling-Makespan aus `gen_duration_ms`,
  W = 2/3 Slots, Dispatch-Reihenfolge FIFO vs. LPT-Fenster
  (`bound = workers + 2`, `commit.rs:236-241,393,425`) vs. balancierte
  hypothetische Dauern (proportional skaliert bzw. TTFT-erhaltend skaliert).

## Befund 1: Die Chunk-Form ist systematisch unausgeglichen — aber fix klein

Alle Kapitel haben nur **1–2 Chunks** (Gesamt-est 3 068–3 910):

- Gesamt ≤ Hard-Cap 3400 und kein Structural Break → Anti-Fragmentierung
  (`chunk.rs:80-88`) liefert **genau 1 Chunk** (ch09, ch11,
  ch12, ch13: est 3 068–3 401).
- Gesamt > 3400 → Greedy (`chunk.rs:137-149`) füllt Chunk 0 bis ~Target
  und lässt den Rest als **kurzen Endchunk**: `[~2 480, ~950–1 420]`,
  est-Ratio Median **2,39**, est-CV 0,27–0,45.

Strukturelle Divergenzen: **0** Scene-Divider/Illustrationen in allen
ausgewerteten Kapiteln — die Break-Arme (`chunk.rs:114-122`) und die
Break-Bedingung der Anti-Fragmentierung werden in dieser Stichprobe nie
aktiv. Chunkzahl ist damit keine Packing-Varianz, sondern eine direkte
Folge von „Kapitel ≈ Hard-Cap“.

## Befund 2: Laufzeitvarianz pro Kapitel

Clean (n=19; Reviewer-Rekonstruktion n=18, Tie-Differenz ±1): `gen_duration_ms` CV **0,50** bei est-CV 0,44.
Korrelation est→Dauer clean praktisch **null**
(Pearson 0,16 / Spearman 0,19, R² = 0,03); das unbereinigte 0,47/0,45 wird
allein von den kontaminierten >6000-Prompt-Spans getragen.

Gepaart innerhalb des Kapitels (clean, 2-Chunk, n=7): Chunk 0 ist in 6/7
Fällen langsamer, gen-Ratio Median **1,83** (Spanne 0,97–4,15; Ausreißer
ch03: TTFT 53 s vs. 16 s). Gleiche Chunks mit identischem Prompt in
Wiederholungsläufen streuen nur mit Ratio 1,01–1,32 — die intra-Kapitel-
Varianz ist also echt (Größe + TTFT), nicht bloß Provider-Rauschen,
aber über Kapitel/Modelle hinweg erklärt `est_tokens` die Dauer kaum.

Weitere Zerlegung (clean):

- TTFT: Median 36 % der `gen_duration_ms` (p90 ≈ 47 s absolut).
- `toks_per_sec` (Completion ÷ Dauer): CV 0,34–0,39, Median 84 tok/s.
- Retries: `length_truncation` 17×, `guard_repair` 7–8× (dedupe-abhängig),
  `translator_error` 2×. Kleine Chunks truncaten **genauso** oft wie
  große (clean: est<2000 in 11/11 Fällen mit Truncation) — die
  Retry-Kosten sind Protokoll-/Modell-Cap, kein Packing-Effekt.
  Konsequenz: „kleinere Chunks ⇒ weniger Truncation-Retry“ ist in diesen
  Daten **nicht** belegt.

Per-Kapitel (dedupliziert, est rekonstruiert; gen in Sekunden):

| Kapitel | est je Chunk | gen je Chunk (s) | gen-Ratio max/min |
|---|---|---|---|
| ch03 | 2487 / 946 | 160 / 39 | 4,15 |
| ch04 | 2489 / 1422 | 127 / 82 | 1,55 |
| ch05 | 2481 / 993 | 606* / 61 | 9,99 |
| ch06 | 2470 / 1031 | 239* / 149 | 1,61 |
| ch07 | 2494 / 1170 | 155 / 140 | 1,11 |
| ch10 | 2485 / 1019 | 104 / 53 | 1,99 |
| ch14 | 2491 / 1044 | 73 / 61 | 1,20 |
| ch15 | 2488 / 1194 | 162 / 76 | 2,13 |
| ch16 | 2451 / 1334 | 171 / 91 | 1,88 |
| ch17 | 2501 / 1039 | 66 / 36 | 1,83 |
| ch18 | 2490 / 1237 | 364* / 176 | 2,07 |
| ch21 | 2499 / 983 | 55 / 57 | 1,04 |
| ch09/11/12/13 | je 1 Chunk (3068–3401) | 248* / 221* / 29 / 310* | — |

\* kontaminierte Spanne (Prompt > 6000); in der Clean-Simulation nur die
jeweils saubere Gegenseite bzw. gar nicht enthalten.

## Befund 3: Simulation — LPT 0 % (strukturell), Balancing nur modelliert

Clean gepaarte 2-Chunk-Kapitel (n=7), Summe der Kapitel-Makespans.
**Wichtig:** Die Balancing-Werte sind **Projektionen zweier
Skalierungsmodelle, keine Messungen** — echte Counterfactual-Dauern
bräuchten neue Calls (tps/TTFT werden pro Chunk neu gezogen, CV
0,34–0,39). Das Skalieren unterstellt Dauer ∝ est pro Chunk, was
Befund 2 (clean Spearman 0,19, R² = 0,03) gerade nicht stützt; die
Spanne zwischen den Modellen (Reviewer-Gegenprobe unten) zeigt die
Modellabhängigkeit.

| Politik | Makespan-Summe | Δ vs. FIFO |
|---|---|---|
| FIFO (Ist, Index-Reihenfolge) | 759 s | — |
| LPT im Fenster (`bound = W+2`) | 759 s | **0,0 %** |
| Balanciert, per-Chunk proportional skaliert (Modell A) | 712 s | −6,2 % |
| Balanciert, TTFT-erhaltend skaliert (Modell A′) | 691 s | −8,9 % |
| Balanciert, summen-erhaltend umverteilt (Modell B, Reviewer) | 588 s | −22,6 % |

Keiner dieser Balancing-Werte ist eine Messung; schon die Wahl des
Skalierungsmodells bewegt das Ergebnis um >15 Prozentpunkte. Ein
Volumen-Proxy wird hier bewusst **nicht** berichtet (Subset aus den
Tabellen oben nicht reproduzierbar definiert). Die optimistische
OLS-Obergrenze (−30 %, alle Spans) ist durch die kontaminierten Zeilen
getrieben, gegen die Clean-Korrelation (R² = 0,03) nicht haltbar —
und ebenfalls Modell, keine Messung.

**Warum LPT hier exakt 0 % liefert:** Der Dispatcher löst in
Index-Reihenfolge auf (`pending[next_spawn]`, `commit.rs:425-426`), aber
mit `chunks ≤ 2 ≤ parallel_workers (Default 3)` werden beide Chunks
sofort eingelöst — jede Reihenfolge ergibt Makespan = max(Chunk-Dauern).
LPT wirkt erst bei `chunks > bound`, d. h. Gesamtkapitel ≳ 3× Target
(≳ 7 500 est-Tokens); kein Kapitel der Stichprobe erreicht das
(Maximum 3 910). Synthetische lange Kapitel (6 000/10 000/15 000 est,
OLS-Dauermodell) zeigen ebenfalls 0 % für LPT und Balanciert, weil
Greedy-Chunks bis auf den Remainder gleich groß sind und `bound = W+2`
den Remainder meist noch ins Fenster zieht. Hinzu kommt: selbst wo LPT
griffe, sortierte `est_tokens` bei Spearman 0,19 (clean) nur schwach —
est-basiertes LPT wäre gegenüber FIFO kaum verlässlich besser.

## Empfehlung

1. **B1 (LPT): nicht umbauen.** Dispatcher in `commit.rs` unverändert
   lassen. Wiederaufnahme-Kriterium (falsifizierbar): Eine v4-Telemetrie
   (die `source_est_tokens` jetzt schreibt, `telemetry.rs:234-238`) mit
   p90 ≥ 4 Chunks/Kapitel **und** Spearman(est, gen) ≥ 0,5 auf sauberen
   Spans. Erst dann lohnt die Fenster-Sortierung am Spawn-Loop
   (`commit.rs:425`) — Commit-Ordnung (`BTreeMap` + `pop_contiguous_ready`)
   bliebe unangetastet.
2. **Balancing: nur als schmaler Post-Pass, nicht als Perf-Feature.**
   Falls ohnehin an `chunk.rs` gearbeitet wird: nach dem Greedy-Pack
   (`chunk.rs:152-154`) den letzten Chunk mit dem vorletzten
   **verschmelzen und an der Paragraphengrenze nahe der Hälfte neu
   schneiden**, nur wenn (a) letzter Chunk < 50 % von Target, (b) ≥ 2
   Chunks, (c) keine Structural-Break-Unit zwischen beiden
   (`is_structural_break`, `chunk.rs:174-176`), (d) Anti-Fragmentierung
   (`chunk.rs:80-88`) und Hard-Cap unverändert bleiben. Erwartung nur
   modellhaft (Befund 3: −6…−9 % bzw. −22,6 % je nach Skalierungsmodell)
   und nicht als gesicherter Gewinn zu verbuchen; **keine** Änderung an
   1-Chunk-Kapiteln (Anti-Fragmentierung ist Qualitätsentscheidung, kein Bug).
   §2.4-Konformität: gleiche Chunkzahl ⇒ gleiche Callzahl und
   Prompt-Overhead, nur Grenzen verschoben; kein dynamischer Text im
   System-Prompt. §2.2: `chunk.rs` bleibt lesbar ≤ 700 pure LOC prüfen.
3. **Größerer Hebel liegt woanders** (außerhalb B2, an Koordinator):
   `attempts≈2` via `length_truncation` und TTFT-Anteil von ~36 % sind
   die eigentlichen Makespan-Treiber in dieser Stichprobe. Vor jedem
   Chunking-Umbau gehört die Max-Completion-/Retry-Konfiguration
   (`attempt.rs:413-462`) auf den Prüfstand.

## Grenzen

Eine Volume, 17 Kapitel, 2 Modelle, 57 v3-Zeilen, davon 8 Rohzeilen mit
`prompt_tokens > 6000` kontaminiert;
`est_tokens` rekonstruiert statt gemessen (ch02 ausgeschlossen). Keine
Kapitel mit > 2 Chunks oder Structural Breaks in der Stichprobe — alles
über 2-Chunk-Kapitel Hinausgehende ist synthetisch gerechnet und als
solches markiert. Nach einem Lauf mit Schema v4 ist diese Analyse mit
direkt gemessenem `source_est_tokens` zu wiederholen, bevor eine der
beiden Empfehlungen kippt.
