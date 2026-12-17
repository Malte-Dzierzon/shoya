# Codebase-Plan `src/` — Gesamtbild, Pipeline-Zielbild, offene Entscheide

Phase 1 (Item 62): vier parallele Bereichs-Audits, alle mit Belegen (Grep-Aufrufer,
pure-LOC-Zaehlung). Dieser Text fuehrt sie zusammen; die Details stehen in den
Bereichs-Plaenen unter `docs/plan/`. Keine Codeaenderung in Phase 1 — Umsetzung
(Welle 2) folgt Bereich fuer Bereich nach den Owner-Entscheiden unten.

| Bereich | Plan | Umfang (pure LOC) |
|---|---|---|
| `src/agents/` + Pipeline-Zielbild | [plan/agents.md](plan/agents.md) | 19.410 (77 Dateien) |
| `src/app/` + `src/ui/` | [plan/app-ui.md](plan/app-ui.md) | 30.899 (82 Dateien) |
| `src/llm/` + `src/model/` + `src/config.rs` + `src/debug/` | [plan/llm-model.md](plan/llm-model.md) | ~12.800 |
| `src/workspace/` + `export/` + `ingest/` + `epub/` + `ops/` + `theme/` + Root | [plan/workspace-rest.md](plan/workspace-rest.md) | 19.123 (87 Dateien) |

Gesamt `src/`: ~82.000 pure LOC.

## Bereichsuebergreifende Muster (alle vier Audits unabhaengig denselben Befund)

1. **`AGENT.md` §2.2/§3 ist stale.** Die >700-pure-LOC-Liste und die
   Navigationskarte stimmen in jedem Bereich nicht mehr mit dem Baum ueberein
   (15+ Module fehlen in §3, `theme/` gar nicht verankert, `pipeline.rs` ist
   497 pure Logik statt „thin facade", `audit/rules.rs` real 655 < 700).
   Real ueber 700: `app/mod.rs` 3.163, `overlay/*` 1.731/1.573/1.443,
   `screens/{translate,reader,lexicon,project}` 1.489/1.485/1.398/1.224,
   `flow.rs` 1.049, `ui/markdown.rs` 834, `worker.rs` 717, `tests_e2e.rs` 2.702,
   `translation_memory.rs` 738, `openrouter.rs` 728.
2. **Schichtinversionen / Zyklen statt sauberer Grenzen:** `ui/` importiert
   `app`-Typen; `agents/` importiert `app::refine::scope` und `ui::text`;
   `model/config.rs` importiert `llm::egress`; `model/events.rs` haelt
   `llm::Message`; `llm <-> debug` zyklisch ueber `ChatRequest.debug_scope`;
   `agents <-> workspace` bidirektional (91 Referenzen, `volume_bible` ist
   eine Pipeline-Stufe, kein Domaenentyp). `data_block` liegt in
   `workspace/domain`, wird aber von 21 Stellen ausserhalb genutzt.
3. **Doppelte Helfer mit „keep in sync"-Kommentaren:** zwei `atomic_write`
   (`fs::` 3 Callsites vs. `workspace::data_block::` 30), doppeltes
   `percent_decode`, `human_size`/`working_root`/`render_scrollbar`/
   `accel_style`/`find_chapter` je 2x, HTML-Helfer `import_flow` vs.
   `epub/transform/relink` je 2x. Dazu zwei Debug-Systeme (Sink, Rotation,
   0600, Gate doppelt) und Provider-Identitaet an 5 Stellen.
4. **Compat-Fassaden verdoppeln Modulpfade:** `agents::chunk` zeigt auf
   16 Dateien (kanonisch 0), `crate::cleanse` 18x genutzt vs.
   `crate::ingest::cleanse` 0x. `lib.rs:78-79` traegt die Doppelung.
5. **Test-tote APIs + Settings ohne Schreiber:** `on_pressure_with_source`
   und `GOLDEN_FOLLOW_UP` 0 Prod-Aufrufer, `AppEvent::ChapterQueued` ohne
   Producer, Egress ohne UI-Schreiber. Kein totes Enum in app/ui gefunden.
6. **Config-Wahrheit zersplittert:** `config.rs` (584 pure) vs.
   `model/config.rs`, Settings-UI ueber 6 Dateien in `app/` — die TUI- und
   WebUI-Settings sind unterschiedliche Teilmengen derselben Felder.

## Pipeline-Zielbild (Kurform; Details plan/agents.md §3)

`Chunk → Volume-Bible → Prepass nur als Empty-Roster-Guard → PreSync
(structured-only nach Q4) → Snapshot → Pool als einzige Engine
(assess() + 1 Repair + Ordered Commit; Reviewer nur als optionale Stufe,
falls Q1 = behalten) → Curator (R8-Gate) → Style-Refine → Export`.
TM-`suggest()` parallel zur Pool-Stufe (nach Q5: geloesscht oder indexiert).
Die „Nicht anfassen"-Invarianten (Report §6, Item 61) bleiben gueltig.
Bereits gemerged: R1/R2/R3/R8/R9.1/R9.3/R10 (Item 61). Offen: R9.2
(Serial-Tail in-memory, klein, unabhaengig von Q1 machbar).

## Owner-Entscheide (blockieren Welle 2; Preisen aus plan/agents.md §3.3)

- **Q1 Serialpfad** (`always`/`selective`, heute live inkl. Pool-Partial-Fallback):
  A) loeschen (Pool-only) ≈ −2.200 pure, Partial-Fallback braucht Ersatz —
  B) behalten + mit Pool vereinen, vom Reviewer entkoppeln. *Empfehlung: B.*
  Haengt mit ab: Lookahead (faellt bei A mit, −418; bei B Default aus).
- **Q2 SystemOne** je aktiviert? Falls nein: loeschen ≈ −550 (agents) −307
  (llm) −Settings. *Empfehlung: Nutzungsnachweis einfordern, sonst loeschen.*
- **Q3 Egress** je Proxy konfiguriert? Heute genau 1 Callsite, kein
  UI-Schreiber. Falls nein: loeschen ≈ −420 gesamt. *Empfehlung: loeschen.*
- **Q4 Presync-Fallback (R7)** streichen → structured-only, −95 pure,
  bis −2 Calls im Fehlerpfad. *Empfehlung: ja.*
- **Q5 TM-`suggest()`**: Counter laufen seit Item 61. Regel vorab:
  `fuzzy_candidates/fuzzy_queries < 5 %` nach 2–3 echten Laeufen →
  loeschen (~−200..250), sonst Trigram-Index statt O(Korpus)-Scan.

Kleinere offene Punkte aus den Bereichs-Plaenen (keine eigenen Entscheide
noetig, werden in Welle 2 je Bereich mitentschieden): EPUB Path-B-
Entfernung (rest), kanonischer Modulpfad `cleanse` (rest), Text-Helfer-Heimat
und `app/flows` als Core + `Act`-Modell + `tests_e2e`-Split (app-ui C1–C4),
`failover_state.rs` → `ops/` (llm), Prepass-Flag/`per-chunk`/Coherence
(agenten-abgeleitet, je Usage-Nachweis).

## Vorgeschlagene Reihenfolge Welle 2 (Backend zuerst, je Bereich ein Worker)

0. **Q1–Q5 entscheiden** (dieses Dokument, Item 62).
1. **Risiko-0-Loeschungen** bereichsuebergreifend: test-tote APIs,
   producerlose Events, je nach Q2/Q3 SystemOne-/Egress-Anteile,
   Helfer-Dubletten auf je eine Implementierung.
2. **`AGENT.md` §2.2/§3 auf Realitaet ziehen** (aus den vier Plaenen speist
   sich die neue Karte; klein, sofortiger Nutzen fuer jeden Folge-Worker).
3. **Grenzfixes:** `data_block` aus `domain/` heraus, Debug-Systeme zu
   einem zusammenfuehren (Design vor Umbau), Provider-Identitaet auf eine
   Registry, `volume_bible`-Zugehoerigkeit klaeren (Pipeline-Stufe).
4. **Grosse Splits** in dieser Reihenfolge: `agents/` (flow.rs, Pipeline-
   Zielbild-Schritte §3.4), `llm/` (translation_memory, models),
   `workspace/`+Root (tests_e2e), zuletzt `app/`+`ui/` (app/mod.rs-God-
   Objekt in ~10 Zuständigkeiten, overlay/screens, Settings aus 6 Dateien
   auf eine Stelle) — TUI zuletzt, weil sie auf allem anderen aufsetzt.
