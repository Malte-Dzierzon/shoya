# Roadmap-Integrationsplan (Stand main@9231982)

Quelle: `roadmap-long-term-architecture.md` (liegt noch untracked im Arbeitsbaum —
vor allen Schritten committen, sonst bleibt jede Verifikation Rekonstruktion).
Alle 14 Roadmap-Punkte wurden von 4 Read-only-Workern gegen `main@9231982`
verifiziert (Reports auf Item 44). Ergebnis: **nichts ist Greenfield, kein
paralleles System nötig** — die Roadmap-Annahmen sind teils überholt.

## 1. Bereits implementiert — kein Neubau

| Punkt | Status auf main |
|---|---|
| 5.2 Stratified Retrieval | implementiert (`excerpt.rs`, C2 erledigt) — nur noch Recall-Experiment |
| 6.5 Selective Review (Kern) | implementiert (`risk.rs`, `prescreen.rs`, M5) — Reste: Web-Parität (S), Pool-Risiko-Gate (L) |
| 6.1 Ordered Commit/Resume | in 9231982 gelandet — Rest: Audit-Tests + Bible-Blindheit des Resume-Hash |
| 5.8 Terminology Constraints | Tiers existieren (`TermPolicy`, `audit_terminology`) — Reste: DE-Morphologie, `context_rule` maschinenprüfbar, Advisory→Repair |
| 5.9 Prompt/KV-Cache | Prefix-Order + Metering gelandet — Reste: `CacheMeter::snapshot` ohne Prod-Caller, keine Cache-Felder in `telemetry.rs` |

## 2. Echte Lücken (priorisiert)

1. **6.4 Token-Schätzer unkalibriert** (`context/tokenize.rs` fix 1.05/0.30) — höchster ROI,
   Offline-Kalibrierung aus Telemetrie (= ideas-chunking C10, nicht duplizieren). S/M.
2. **6.3 Bible-Invalidierung** (`ensure_volume_bible` gibt bei `is_file()` sofort Ok zurück,
   Digests ohne Source-Hash) — Fingerprint nach TM-`context_version`-Muster. S-M, hoch prior.
3. **5.3 Eval-Harness fehlt komplett** — Offline-Ebene (Korpus, BWS, Fehlerklassen),
   NIE `reviewer`/`review_gate` aufblähen. L, Gate für 5.4/6.5-Tuning/5.2-Experiment.
4. **6.2 Greedy-Packing** — erst Analyse aus `telemetry.jsonl`, Code nur nach Simulations-Gate.
5. **5.7 Scene-Chunking** — inkrementell pro Signal in `chunk.rs` (S je Signal), keine LLM-Vorverarbeitung.
6. **5.6 Fuzzy-TM** — nur vorschlagend-lexikalisch (M); semantischer Auto-Hit bleibt Research
   (widerspräche der Roadmap-Sicherheitsregel; braucht neues Source-Metadatenformat).

**Reines Research (kein Integrations-Sinn):** 5.1 Hierarchical Memory (kein neues
Memory-System ohne nachgewiesene Lücke), 5.4 COMET/QE (bis 5.3-Gold existiert).

## 3. Korrekturen an Roadmap-§3 (einpflegen)

Dispatcher sitzt in `commit.rs:233-239` (nicht `pool.rs`); `context/tokenize.rs`,
`commit/`-Submodule, `pipeline/{risk,prescreen,curator,watchdog,style_refine}.rs`,
`lexicon/{worker,prompts,tools}.rs` fehlen in §3; `synopsis.rs` übersetzt nur
Titel/Synopsis (kein Memory); Primär-UI ist TUI (`app/`), Streamlit nur Dashboard;
`metering.rs` ist kein Token-Schätzer; §2-Mermaid O→H im Code nicht belegt.
§2/§4 sind deckungsgleich mit AGENT.md §2 — in der Roadmap auf Verweis schrumpfen
(Restament-Drift ist das Hauptrisiko). Keine neuen Research-Docs — `ideas-*` fortschreiben
(P3=5.5, P8=6.5, C10=6.4, L-Serie=5.9, P1=6.1 erledigt).

## 4. Vorgeschlagene Worker-Wellen

- **Welle A (je S, disjunkt, parallel):** 6.4-Kalibrierung (`tokenize.rs`/`budget.rs`)
  + 6.3-Fingerprint (`volume_bible.rs`) + 6.5a-Web-Parität (`settings.py`)
  + 6.1-Audit-Tests (`commit/`). Danach Review + Integration mit Gates pro Merge.
- **Welle B (offline, kein LLM):** 5.5-LPT-Simulation in `benches` (P3, >10%-Gate)
  + 6.2-Analyse + 5.9-Telemetrie-Surfacing (`snapshot()`→`telemetry.rs`).
- **Welle C (nach 5.3-Korpus):** 5.3-Harness (L) → 5.7-Signale → 5.8-Reste → 5.6-lexikalisch.
- Abhängigkeiten: 5.1/5.2-Experimente und 5.9-Umbauten erst nach Phase-1-Baseline (B);
  Kontext-Änderungen (A) dürfen den 5.9-Präfix nicht brechen; `chunk.rs` teilen sich
  5.7 und 6.2 (Kollisionsrisiko → sequenzieren).

Schritt 0 vor allem: Roadmap-Datei + diesen Plan committen (Phase-0-Artefakt fehlt).
