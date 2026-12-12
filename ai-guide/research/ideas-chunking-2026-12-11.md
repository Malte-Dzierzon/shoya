# Ideen: Chunking · Volume-Bible · PreSync-Qualität

- **Scope:** Chunk-Grenzen (`src/agents/context/chunk.rs`, `tokenize.rs`,
  `budget.rs`), Volume-Prescan/Bible (`src/workspace/domain/volume_bible.rs`,
  `src/agents/context/prepass.rs`) und Chapter-PreSync
  (`src/agents/pipeline/presync.rs`, `presync_structured.rs`) — nur als
  *Qualitäts-Ideen mit Experimenten*, kein Produktions-Code geändert.
- **Basis:** `main` @ `f243a01027bbba9ac976cc7563bc88e7f4c6b75e`. Alle
  `pfad:zeile` beziehen sich auf diesen Commit.
- **Abgrenzung (kein Problemscan-Duplikat):** Die Cleanup-Findings aus
  `ai-guide/research/data.md` (u. a. F1 Scan-Reads, F7 O(n²)-Scanner,
  F13 Marker-Parser, F14 Clones) und `pipeline.md` (u. a. F3
  `filter_character_roster`-Lowercase, F11 Glossar-Blurb-Länge,
  F12 doppelte Token-Schätzung in `chunk_chapter`) werden hier **nicht**
  wiederholt. Diese Ideen setzen auf deren Fixes auf bzw. behandeln
  Outcome-Qualität (Grenzen, Recall, Staleness), nicht Code-Duplikate.
  Wo eine Idee einen dortigen Fix voraussetzt, ist das benannt.
- **Regeln, die jede Idee einhalten muss** (AGENT.md §2/§3, Styleguide):
  ≤700 pure LOC/Datei, kein `unwrap`/`expect` in Prod, atomare Writes,
  Bible bleibt statisches `system`-Präfix (KV-Cache) — jede
  Bible-Änderung invalidiert den Prefix bewusst und muss das sagen.
- **Aufwand:** S ≤ ½ Tag, M 1–3 Tage, L > 3 Tage. **Nutzen:** Wirkung auf
  Übersetzungsqualität/Kosten pro Kapitel, nicht auf LOC.

## Kosten-Nutzen-Ranking (Nutzen ÷ Aufwand)

| # | Idee | Aufwand | Nutzen | Kern-Fundstelle |
|---|------|---------|--------|-----------------|
| C1 | Shape-Rule darf `hard_cap` nicht verletzen | S | hoch | `context/chunk.rs:70-79` |
| C2 | Stratified Excerpts statt Head-only (Bible/PreSync/Prepass) | M | hoch | `volume_bible.rs:176`, `presync_structured.rs:159-161`, `prepass.rs:337` |
| C3 | Bible-Fingerprint statt `is_file`-Treffer | S–M | hoch | `volume_bible.rs:149-171` |
| C4 | Resume-Hash auf *effektive* Chunk-Params | S | mittel | `translation/markers.rs:64-84` vs. `pipeline/flow.rs:508-515` |
| C5 | Balanced Packing statt Greedy mit Mini-Tail | M | mittel | `context/chunk.rs:81-143` |
| C6 | Truncation-Feedback + `allow_wider` im Token-Budget | M | mittel–hoch | `context/budget.rs:176-204`, `pipeline/flow.rs:508-514` |
| C7 | Zeilen-Einheiten für Single-`\n`-Quellen | M | mittel | `context/chunk.rs:455-512` |
| C8 | Strukturierter Bible-Reduce mit Coverage-Quote | M | mittel | `volume_bible.rs:100,122-137,269-276` |
| C9 | PreSync-Delta um Register-/Identitätsfelder reichern | S–M | mittel | `presync_structured.rs:54-89,289-307` |
| C10 | Token-Schätzer gegen Telemetry kalibrieren | S (Analyse) + M | mittel–niedrig | `context/tokenize.rs:5-15` |
| C11 | Satzgrenzen härten (Dezimal/Abbrev./Dash-Dialog) | S–M | niedrig–mittel | `context/chunk.rs:31-33,640-663` |
| C12 | Scene-aware SourceWindow (POV-Break leert `prev_tail`) | S | niedrig–mittel [INFERENCE] | `context/continuity.rs:94-109` |
| C13 | PreSync-Prefilter-Lücken schließen (also_called, Kanji-Namen) | S (Teil a) / M (Teil b) | mittel | `pipeline/presync.rs:401-423,160-175` |

### C1 — Shape-Rule („nie splitten“) verletzt `hard_cap` systematisch — Aufwand S, Nutzen hoch

- **Fundstelle:** `src/agents/context/chunk.rs:64-79`. Ein Kapitel bleibt
  *ein* Chunk, wenn `total ≤ 2200` **oder** `paragraph_count ≤ 6` **oder**
  `total ≤ target` **oder** (`total ≤ hard_cap` ohne Structural Break).
  Nur der vierte Arm respektiert `hard_cap`. Der Absatz-Arm zählt zudem
  Absätze *vor* dem Oversize-Split (`:42`, Kommentar `:40-41` sagt das
  ausdrücklich): Ein Kapitel mit 5 Riesen-Absätzen à ~1.500 Tokens
  (Defaults `target=2500`, `hard_cap=3400`, `model/config.rs:223-229`)
  ergibt **einen Chunk mit ~7.500 Source-Tokens** — Output-Cap
  `translator_max_tokens` klemmt bei 16.384 inkl. Thinking-Spill
  (`src/llm/client.rs:453-456`), Truncation-Retries sind die Folge; der
  Fehlertext existiert schon als Symptom (`pipeline/worker.rs:425`:
  „lower chunk_target_tokens“). Der Test pinnt das Verhalten sogar ein:
  `context/chunk/tests.rs:199-200` ruft `chunk_chapter(&md, 10, 50)` mit
  ~64 Tokens auf und verlangt 1 Chunk **über** dem Cap.
- **Vorher:** `if total <= 2200 || paragraph_count <= 6 || …`
- **Nachher:** Override nur unterhalb des Caps:
  `(total <= 2200.min(hard_cap) || (paragraph_count <= 6 && total <= hard_cap)) || …`.
  Der Anti-Fragmentationszweck (kleine Kapitel = 1 Roundtrip) bleibt für
  alle realen `hard_cap ≥ 2200` unverändert; nur die Cap-Verletzung
  verschwindet. Der bestehende Test ist auf das neue Verhalten zu ziehen
  (2 Assertions), kein neuer Vertrag wird erfunden.
- **Risiko:** L. Einziges Risiko: mehr Chunks bei Wandtext-Kapiteln —
  das ist der Preis, den `hard_cap` ohnehin verspricht.
- **Experiment E-C1:** Offline-Harness über echte `raw/ch_NNN.md` eines
  Testbands (kein LLM): Verteilung `est_tokens` pro Chunk vorher/nachher;
  Metriken: % Chunks > `hard_cap`, max. `est_tokens`, Chunk-Anzahl.
  Erfolg: 0 Chunks > `hard_cap` (außer atomare Protected-Spans) bei
  ≤ +15 % Roundtrips auf dem Korpus. Live-Gegenprobe: Length-Cutoff-
  Retries pro Kapitel aus `debug.log`/`telemetry.jsonl` vor/nach.

### C2 — Alle Prescan-Pfade sehen nur den Kapitelkopf — Aufwand M, Nutzen hoch

- **Fundstelle:** Drei Stellen, ein Muster:
  - Bible-Map: `volume_bible.rs:176` — `text.chars().take(MAP_CLIP_CHARS)`
    mit `MAP_CLIP_CHARS = 6000` (`:32`), nur Kopf.
  - PreSync structured: `presync_structured.rs:159-161` — 8.000 Zeichen
    HEAD, `truncated`-Hinweis im Prompt (`:164-168`), aber keine
    Auswahl. Identisch im Tool-Loop-Fallback `presync.rs:544-546`.
  - Prepass: `prepass.rs:336-339` — pro Kapitel Kopf-Sample unter
    48.000-Zeichen-Budget (`:20-25`); Positionen im Kapitel sind immer
    „Anfang“.
- **Folge:** Entities/Terms, die erst in Kapitelmitte/-ende auftreten
  (cliffhanger Charakter, neuer Ort), werden vom Presync nicht geseedet;
  Chunk 1 wird blind übersetzt, die Per-Chunk-Turns fangen es erst ab
  dem ersten Auftreten auf — die genaueste Fehlerstelle (Erstnennung mit
  Pronomen/Titel) bleibt ungeschützt.
- **Nachher:** Ein gemeinsamer Excerpt-Helfer (z. B.
  `context/excerpt.rs`): Fenster um die Treffer dichter
  `proper_noun_candidates`-Cluster (`presync.rs:158-239`) plus
  Kopf/Schluss-Anker, bis zum Budget gefüllt, Reihenfolge im Text
  erhalten, `truncated`-Vermerk mit Fensterbeschreibung statt
  „head excerpt“. Deterministisch (kein Zufall), testbar ohne LLM.
  Drei Aufrufer, ein Mechanismus — die Budgets (6000/8000/48k) bleiben
  pro Pfad konfigurierbar.
- **Risiko:** M. Fenster-Logik muss bei winzigen Kapiteln byte-identisch
  zum Volltext bleiben (Regression-Test: ≤ Budget ⇒ Excerpt == Input).
- **Experiment E-C2 (ohne LLM-Kosten machbar):** Proxy-Recall des
  Excerpts: `proper_noun_candidates(Volltext)` als Grundmenge, Anteil
  darin, die im Excerpt (head-only vs. stratified) vorkommen — über
  ≥ 20 echte Kapitel. Erfolg: stratified ≥ +20 Prozentpunkte Recall bei
  gleichem Budget. Danach Live-Stufe: Anteil der Entities, die trotz
  PreSync erst per Per-Chunk-Turn als neu angelegt werden
  (`first_seen_chapter` vs. PreSync-Log) — muss sinken.

### C3 — Bible wird nie aktualisiert (Staleness im statischen Prefix) — Aufwand S–M, Nutzen hoch

- **Fundstelle:** `volume_bible.rs:149-155` — existiert `VOLUME_BIBLE.md`,
  ist `ensure_volume_bible` sofort fertig; Digests werden nur pro
  Kapitelnummer ergänzt (`:168-171` `!digests.contains_key(ch)`), ohne
  Source-Hash. Re-Import/Relink mit geänderten `raw/`-Dateien, ergänzte
  Kapitel oder editierte Quellen ändern die Bible nie — sie steht aber
  als *statisches* `system`-Präfix in jedem Translator-/Reviewer-Prompt
  des Bands (`prompts/scope.rs:84`, `runtime/translator.rs:337`) und
  prägt damit das ganze Volumen falsch.
- **Nachher:** Fingerprint-Block im Bible-File (HTML-Kommentar außerhalb
  der sichtbaren Zeilen, z. B. `<!-- honya:bible {chapters, chars, sha256(first..last)} -->`)
  plus Digest-Eintrag `source_hash` pro Kapitel (gleiches Muster wie
  `translation::source_chunk_hash`, `markers.rs:64-84`). `ensure_volume_bible`:
  Hash-Mismatch ⇒ nur betroffene Digests neu mappen, Reduce bei
  jeder Änderung neu (ein Refine-Call) oder — billiger — Reduce nur,
  wenn sich die Digest-Menge geändert hat. KV-Cache-Preis ist einmalig
  pro Änderung, kein Dauerzustand.
- **Risiko:** L–M. HTML-Kommentar darf nicht als Prompt-Zeile mitlaufen
  (`volume_bible_text` muss ihn strippen — ein Filter auf eine Zeile).
- **Experiment E-C3:** Mock-Client zählt Calls: (a) unveränderter Bestand
  ⇒ 0 Calls (Regression), (b) `raw/ch_003.md` editiert ⇒ genau 1
  Map-Call + 1 Reduce, (c) Kapitel hinzugefügt ⇒ nur neues Kapitel
  gemappt.

### C4 — Resume-Hash prüft Konfig-Params, nicht die entscheidenden — Aufwand S, Nutzen mittel

- **Fundstelle:** Der Hash soll laut Doku die Grenzen definierenden
  Parameter binden (`workspace/io/translation/markers.rs:61-63,72-79`),
  geschrieben wird aber mit `cfg.chunk_target_tokens`/
  `chunk_hard_cap_tokens` (`pipeline/commit.rs:80-85`,
  `pipeline/worker.rs:982-987`) und geprüft ebenfalls mit den
  CFG-Werten (`pipeline/flow.rs:555-561`). Die Grenzen selbst erzeugt
  aber `budget.propose_chunk_target(...)` (`flow.rs:508-515`), dessen
  Ergebnis vom gelernten Budget abhängt (`context/budget.rs:176-204`).
  Ändert sich das gelernte Budget zwischen Runs, stimmen Hash und
  Grenzen nicht mehr überein — der Hash prüft dann eine Größe, die an
  der Entscheidung nicht beteiligt war (funktional meist harmlos, weil
  der Chunk-Text selbst im Hash steckt; semantisch falsch geführt).
- **Nachher (eine von zwei ehrlichen Varianten):** (a) effektives
  `(target, hard_cap)` aus dem Chunking-Lauf durch `PipelineCtx` bis zu
  `append_chunk_with_hash`/Resume-Check durchreichen, oder (b) Hash auf
  `(text, language)` reduzieren und Doku anpassen — Variante (a) erhält
  die heutige Invalidierungssemantik bei Param-Änderungen.
- **Risiko:** L. Bestehende `translated/`-Dateien verfallen einmalig
  (kein Hash matcht mehr) — Penalty ist ein Re-Run, kein Datenverlust;
  im Changelog zu nennen.
- **Experiment E-C4:** Test mit zwei Lernständen des Budget-Managers:
  Run 1 committet mit geschrumpftem Target, Run 2 (anderes Budget)
  muss betroffene Chunks neu übersetzen bzw. — je nach gewählter
  Variante — gezielt wiederverwenden; Assertion auf Skip-Zahl.

### C5 — Greedy Packing erzeugt Mini-Tails — Aufwand M, Nutzen mittel

- **Fundstelle:** `context/chunk.rs:81-143` füllt bis `target`, der Rest
  wird ein Tail-Chunk beliebig klein (z. B. 2500+2500+300). Der Tail
  zahlt den vollen System-/Bible-/Snapshot-Overhead pro Request für
  wenige Source-Tokens und hat die schwächste Kontinuität (letzte
  Sätze ohne Folgechunk als `next_head`-Anker).
- **Nachher:** Balanced Packing: `n = ceil(total / target)`,
  Sollgröße `ceil(total / n)`, Packen mit Soll statt `target` —
  Structural Breaks bleiben harte Grenzen (`:107-115`), nur die
  Füllregel ändert sich. Gleiche Chunk-Anzahl wie greedy (bis auf
  Divider-erzwungene Sprünge), aber ohne Mini-Tail.
- **Risiko:** M. Interaktion mit `has_prose`/Break-Klebung (`:119-128`)
  bleibt; Satzsplit-Pfad (`split_sentences_capped:535`) nutzt dieselbe
  Regel — beide Stellen oder gar keine.
- **Experiment E-C5:** Korpus-Harness wie E-C1: Metriken mittlere
  Chunk-Füllung (`est_tokens/target`), Tail-Anteil < 25 % von `target`,
  Chunk-Anzahl-Delta. Erfolg: Median-Füllung ↑, kein Chunk-Anzahl-
  Zuwachs > 5 %. Qualitätsproxy danach: Audit-Findings pro Chunk im
  Live-Lauf (Tail-Chunks heute vs. balanced).

### C6 — Budget-Manager lernt nie aus Truncation und wächst nie — Aufwand M, Nutzen mittel–hoch

- **Fundstelle:** `context/budget.rs:176-204`: `propose_chunk_target`
  schrumpft nur, wenn gelernte Prompt+Completion-Mittel das
  Context-Fenster (85 %, `:37,193-194`) sprengen würden — bei
  128k-Fenstern praktisch nie. Wachsen erlaubt nur `allow_wider`, und
  der einzige Aufrufer übergibt hart `false` (`pipeline/flow.rs:513`).
  Beobachtete Length-Cutoff-Retries (das reale Signal für „Chunk zu
  groß“) fließen nicht in den Manager zurück; `observe` (`budget.rs:80-94`)
  zählt nur erfolgreiche Usage-Zeilen aus `telemetry.jsonl`.
- **Nachher:** Truncation/Length-Retry als negatives Sample
  (`observe_truncation(model)` ⇒ Completion-Mean als „≥ Cap“ werten bzw.
  separater `truncations`-Zähler, der das nächste `propose` um einen
  Faktor (z. B. ×0,8, Floor `MIN_CHUNK_TOKENS`) drückt). Umgekehrt nach
  N fehlerfreien Chunks desselben Modells `allow_wider` aktivieren.
  Alles innerhalb der bestehenden harten Guarantees (`budget.rs:11-16`:
  nie über `hard_cap`/Context).
- **Risiko:** M. Feedback-Schleifen (Schrumpfen ⇒ mehr Chunks ⇒ andere
  Completion-Mittel) brauchen Floor + EMA-Dämpfung wie vorhanden.
- **Experiment E-C6:** Mock-E2E mit truncierendem Stub (bestehende
  Mock-Infrastruktur): Kapitel 1 viele Retries ⇒ Kapitel 2+ kleineres
  Target (Log-Zeile `flow.rs:501-506` als Beobachtungspunkt), Retries
  pro Kapitel sinken über den Lauf. Live: Retry-Rate aus Telemetry
  vor/nach.

### C7 — Nur Leerzeilen sind Absatzgrenzen (Single-`\n`-Quellen) — Aufwand M, Nutzen mittel

- **Fundstelle:** `group_paragraphs` trennt ausschließlich an
  Blank-Line-Läufen (`chunk.rs:471-485`, `find_blank_line:488-512`).
  Quellen mit einer Zeile pro Satz/Dialogzeile (manche LN-Rohfassungen,
  manche DOCX-/MD-Importe) werden zu *einem* Pseudo-Absatz; der
  ≤6-Absatz-Arm (C1) greift, und auch sonst packt der Satzsplit-Pfad
  (`:515-553`) zeilenblind. Überschneidung mit C1 beachten: dort wird
  der Cap-Arm behoben, hier die Einheitenbildung selbst.
- **Nachher:** Pack-Einheiten zusätzlich an `\n` bilden, wenn die Zeile
  satzterminal endet (gleiche Terminator-Menge wie `SENTENCE_END`
  `:31-33`) oder eine Dialogzeile ist — Umbruch ohne Terminal bleibt
  harter Zeilenumbruch im selben Absatz (Verse/Webnovel-Prosaformate
  unverändert). Bildet `units`, nicht `paragraphs` neu (Shape-Rule
  zählt danach Einheiten).
- **Risiko:** M. Falsche Zeilen-Einheiten zerhacken Lyrik/Formate mit
  Terminal-Zeilenenden (Briefe, Zwischentitel) — Fixture-Abdeckung nötig.
- **Experiment E-C7:** Synthetische Formate (blank-line vs.
  single-line, gleiche Textbasis): Metrik = Satzenden-Quote an
  Chunk-Grenzen + Chunk-Anzahl. Erfolg: single-line erreicht ≥ 90 % der
  Grenzqualität des blank-line-Formats, blank-line unverändert.

### C8 — Bible-Reduce: 40-Zeilen-Kappung ohne Coverage — Aufwand M, Nutzen mittel

- **Fundstelle:** Drei Verluste hintereinander: Map deckelt Entities auf
  8/Kapitel und Persona-Shifts auf 4 (`volume_bible.rs:98`); Reduce ist
  Freitext (`:100`, ein Chat-Call ohne Schema, `:243-259`) und wird auf
  die *ersten* 40 Zeilen gekappt (`:269-276`) — was das Modell spät
  platziert, fällt weg; der deterministische Fallback kappt ebenso
  sequentiell (`:122-137`), späte Kapitel haben gar keine Zeile.
  Kein Schritt prüft, ob Digest-Entities in der Bible überleben.
- **Nachher:** Strukturierter Reduce (Schema wie PreSync:
  `arc/faction/persons/shifts` als Arrays, `chat_structured` existiert),
  deterministisches Rendern auf ≤ 40 Zeilen mit *Quoten pro Sektion*
  (z. B. Namen nie unter 8 Zeilen, wenn Digests sie hergeben), Späte-
  Kapitel-Schutz über Round-Robin der Digest-Zeilen im Fallback.
  Prompt-Text-Änderung ist bewusst (KV-Cache-Invalidierung einmalig).
- **Risiko:** L–M. Schema-Call kann auf manchen Endpunkten scheitern ⇒
  Fallback auf heutigen Freitext-Pfad behalten.
- **Experiment E-C8:** Golden-Digests (20 Kapitel, bekannte Entities):
  Entity-Survival-Rate Digest→Bible vorher/nachher; Erfolg ≥ 90 % der
  Unique-Entities aus Digests auffindbar, Zeilencap eingehalten.

### C9 — Structured PreSync verwirft Register-/Identitätsdaten — Aufwand S–M, Nutzen mittel

- **Fundstelle:** Das Schema kennt nur `name/aliases/register`
  (`presync_structured.rs:54-67,99-135`); `apply_delta` setzt
  `gender/honorific/relationships/also_called = None/leer` und
  `translated_name := jp_name` (`:289-307`). Der Prepass dagegen
  extrahiert gender/honorific/speech_style/relationships wohlhabend
  (`prepass.rs:37-67,162-180`). Presync-geseedete Charaktere tragen
  also keine Register-Evidenz in die Sie/Du-Audits; falsche
  `translated_name`-Seeds können (je nach Upsert-Pfad) spätere
  korrekte Renderings blockieren.
- **Nachher:** Schema um `gender`, `honorific`, `also_called` (hart
  gedeckelt, z. B. ≤ 3) erweitern, `apply_delta` durchreichen;
  `translated_name` leer lassen, sofern das Modell keine Übersetzung
  liefert (Upsert-Semantik wie im Prepass, `prepass.rs:181-191`).
- **Risiko:** L. Mehr Felder = mehr Ablehnungen bei strikt-schema-
  schwachen Modellen; Fehlerpfad ist bereits `UseToolLoop` (`:205-212`).
- **Experiment E-C9:** Golden-Kapitel mit bekannten Charakteren:
  Feld-Vollständigkeit der geseedeten Roster-Einträge; Live-Proxy:
  Sie/Du-/Register-Findings pro Kapitel für presync-geseedete
  Charaktere vor/nach (aus `review-reasons-*.json` zählbar).

### C10 — Token-Schätzer ist für nichts kalibriert — Aufwand S (Analyse) + M, Nutzen mittel–niedrig

- **Fundstelle:** `tokenize.rs:5-15`: CJK 1,05 Tok/Zeichen, alles andere
  pauschal 0,30 — unabhängig von Zielsprache. Output-Expansion
  (DE-Fachtext, TH-Kombinationszeichen) geht nur über die grobe
  4×-Cap-Heuristik ein (`llm/client.rs:453-456`), nicht in die
  Chunk-Größe. Die `telemetry.jsonl` des Bands enthält echte
  Prompt-/Completion-Werte pro Modell (Schema v3, `budget.rs:4-6`) —
  die Kalibrierungsdaten liegen also schon vor.
- **Nachher:** Offline-Fit: pro Script-Klasse (CJK, Latin, Thai-Quelle)
  Gewicht + zielsprachlicher Expansionsfaktor aus Telemetry schätzen;
  nur übernehmen, wenn der Fehler (MAPE Prompt-Schätzung vs. echt)
  auf Hold-out-Bänden klar fällt. Kein BPE-Dependency-Zuwachs.
- **Risiko:** L (reine Multiplikatoren in einer Funktion).
- **Experiment E-C10:** Replay vorhandener `telemetry.jsonl`: MAPE
  von `estimate_tokens(source)` gegen reale Completion-Tokens (bzw.
  Prompt-Überhang über Source-Anteil) — vorher (0,30) vs. gefittet.
  Erfolg: MAPE-Halbierung **und** keine Verschlechterung des
  statisch schlechtesten Bands; sonst verwerfen.

### C11 — Satzsplit trifft Dezimalen, Abkürzungen, Dash-Dialoge — Aufwand S–M, Nutzen niedrig–mittel

- **Fundstelle:** `SENTENCE_END` (`chunk.rs:31-33`) ist ein reiner
  Zeichensatz; `split_into_sentences` (`:640-663`) schneidet nach jedem
  `.` — `3.5`, `Mr.`, `z. B.`, Versionsnummern, Ellipsen in Dialogen
  werden zu Grenzen (nur im Oversize-Pfad wirksam, aber dort sind es
  genau die Wandtexte). JP-Dash-Dialoge (`――`) und `……` als
  Pausenende fehlen als Terminatoren.
- **Nachher:** Punkt-Guard: kein Split bei `Digit.Digit`, bekannte
  Abbrev-Liste pro Source-Sprache (klein, kuratiert), `…/……` als
  Terminator aufnehmen. Keine Regex-Kunstgriffe darüber hinaus.
- **Risiko:** L. Falsche *Nicht*-Splits sind harmlos (nächster Punkt
  trennt), falsche Splits sind es nicht — Guard ist einseitig sicher.
- **Experiment E-C11:** Fixture-Suite mit Punkt-Fällen (Dezimal, Mr./Dr.,
  z. B., `…`, `――`): Boundary-Precision/Recall vorher/nachher;
  Erfolg: Precision ↑ bei gleichem Recall, alle Bestandstests grün.

### C12 — SourceWindow kennt keine Szenengrenze — Aufwand S, Nutzen niedrig–mittel [INFERENCE]

- **Fundstelle:** `source_window` gibt fix 4 Sätze `prev_tail` + 1 Satz
  `next_head` (`continuity.rs:94-109`) — auch wenn der Chunk per
  Structural Break (`chunk.rs:167-169`) einen POV-Wechsel eröffnet:
  Der vorherige POV liefert dann Pronomen-/Register-Anker für den
  falschen Sprecher. Umgekehrt ist 1 Satz `next_head` bei
  Dialog-Split dünn. [INFERENCE] Nutzen angenommen aus der Bauform;
  kein Beleg im Code, dass dies heute Findings verursacht.
- **Nachher:** Chunk trägt seine Start-Art (Break ja/nein) als Metadatum
  (`Chunk` um ein Feld erweitern); bei Break-Start `prev_tail` leeren;
  bei Dialog-dichtem Ende (`」`/`“` im letzten Absatz) `next_head` auf
  2–3 Sätze. Nur Prompt-Anreicherung, keine Token-Kostenänderung bei
  Normalfall.
- **Risiko:** L. `Chunk`-Feld berührt Reader-/Progress-Pfade
  (`app/screens/reader.rs:746,771` nutzen `chunk_chapter` mit) —
  Feld mit `#[non_exhaustive]`-freiem Default versehen.
- **Experiment E-C12:** Golden-Kapitel mit POV-Break + Dialog-Split:
  A/B über 10 Kapitel, Metrik = auditierte Pronomen-/Register-Findings
  (`review-reasons`) und NeedsReview-Rate. Nur behalten, wenn klar
  besser; sonst verwerfen (reine Hypothesen-Idee).

### C13 — PreSync-Prefilter: still falsch-„covered“ — Aufwand S (a) / M (b), Nutzen mittel

- **Fundstelle:** `chunk_proper_nouns_covered` (`presync.rs:401-423`)
  entscheidet „0 Calls“ per String-Test. Drei Lücken:
  (a) `also_called`-Formen fehlen im Known-Set (`:410-413`), obwohl
  `filter_character_roster` sie als Mention zählt (`:112-114`) —
  Inkonsistenz, die unnötige PreSync-Calls auslöst (Kosten, keine
  Qualitätsgefahr).
  (b) Kandidaten sind nur Katakana-Läufe (`:160-175`,
  `\u{30A1}..=\u{30F6}`) und großgeschriebene Latin-Tokens (`:185,208`):
  Kanji-Namen (高橋陽菜) sind für den Prefilter unsichtbar — ein
  JP-Kapitel nur mit Kanji-Namen gilt als „covered“, PreSync entfällt
  still. Umgekehrt feuert der Prefilter bei DE-Quellen auf jedem
  Substantiv (Großschreibung, `:212-214`).
  (c) Der Abgleich ist richtungsasymmetrisch (`:421`:
  `term_in_chunk(&cand_lower, k)` — Known-Substring im Kandidaten),
  „Miss Justice“ (known) vs. „Justice“ (candidate) gilt als *nicht*
  covered ⇒ Präfix-Titel-Formen lösen Extra-Calls aus.
- **Nachher:** (a) `also_called` ins Known-Set aufnehmen (1 Zeile,
  symmetrisch zu `:112-114`). (c) Abgleich beidseitig (Substring in
  beide Richtungen) oder über `title_collocations` normalisiert
  (`:236-237` existiert bereits). (b) **Erst Shadow-Metrik**: Zähler
  „covered=true, aber Per-Chunk-Turn legte neue Entities an“ loggen
  (Catch-up-Rate); Kanji-Kandidaten-Heuristik (2–4-Zeichen-Kanji-Läufe
  vor `は/が/を`) nur bauen, wenn die Rate es rechtfertigt.
- **Risiko:** (a)/(c) L. (b) Heuristik ohne Messung wäre genau die
  Art von Firmen-Filter, die hier vermieden werden soll.
- **Experiment E-C13:** Phase 1 (nur Logging): Catch-up-Rate über
  ≥ 10 Kapitel/Band, getrennt JP/EN/DE-Quelle. Entscheidungsschwelle
  vorab festlegen (z. B. > 10 % der covered-Kapitel mit Catch-up ⇒
  (b) bauen). Phase 2: A/B der Heuristik auf Recall (E-C2-Metrik).

## Experiment-Übersicht

| ID | Aufbau | Primärmetrik | Erfolgskriterium | LLM-Kosten |
|----|--------|--------------|------------------|------------|
| E-C1 | Korpus-Harness auf echten `raw/`-Kapiteln | % Chunks > `hard_cap` | 0 % bei ≤ +15 % Roundtrips | keine |
| E-C2 | Excerpt-Recall offline, dann Live-Catch-up-Rate | Kandidaten-Recall des Excerpts | ≥ +20 pp vs. head-only | keine → klein |
| E-C3 | Mock-Client, Call-Zähler | Calls bei (un)geändertem Bestand | 0 bzw. exakt 1 Map + 1 Reduce | keine (Mock) |
| E-C4 | Zwei Budget-Lernstände, Resume-Test | Skip-Zahl nach Budgetwechsel | deterministisch korrekt | keine (Mock) |
| E-C5 | Korpus-Harness wie E-C1 | Tail-Füllung, Chunk-Anzahl | kein Mini-Tail < 25 %, ΔCalls ≤ 5 % | keine |
| E-C6 | Truncierender Mock-Stub, Mehr-Kapitel-Lauf | Retries/Kapitel über die Zeit | fallend, kein Oscillieren | keine (Mock) |
| E-C7 | Synthetische Formate (blank/single `\n`) | Satzenden-Quote an Grenzen | ≥ 90 % des blank-line-Niveaus | keine |
| E-C8 | Golden-Digests (20 Kap.) | Entity-Survival Digest→Bible | ≥ 90 %, ≤ 40 Zeilen | Mock/Klein |
| E-C9 | Golden-Kapitel + `review-reasons`-Zählung | Feld-Vollständigkeit; Register-Findings | Felder gesetzt; Findings ↓ | klein (Live-Stufe) |
| E-C10 | Telemetry-Replay (`telemetry.jsonl`) | MAPE Prompt-Schätzung | Halbierung auf Hold-out | keine |
| E-C11 | Punkt-Fixture-Suite | Boundary-Precision | ↑ bei gleichem Recall | keine |
| E-C12 | Golden-Kapitel A/B (POV-Break) | Pronomen-/Register-Findings | klar ↓, sonst verwerfen | mittel |
| E-C13 | Shadow-Logging, dann Heuristik A/B | Catch-up-Rate bei covered=true | Schwelle vorab festlegen | keine → klein |

**Reihenfolge-Empfehlung:** C1 + C3 + C4 zuerst (klein, schließen
Korrektheitslücken), dann E-C1/E-C2-Messungen als Basis für C2/C5/C7,
C6/C8/C9 danach, C10–C13 als kalibrierte Verbesserungen mit
Messpflicht. Nichts davon ändert Prompt-Statik außer C3/C8 (Bible) —
dort die KV-Invalidierung im Commit/Versionshinweis benennen.
