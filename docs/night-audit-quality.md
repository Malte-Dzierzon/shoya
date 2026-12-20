# Nachtschicht-Audit W3 — Übersetzungsqualität & Korrektheit

Read-only-Audit (zweiter Blick neben W2/Tempo). Keine Code-Edits, keine Läufe,
keine API-Calls. Alle Buchprojekt-Beobachtungen sind als Muster + Häufigkeit
beschrieben; es werden keine Buchtexte zitiert.

- **Datum:** 2026-12-20
- **Code-Basis:** Branch `Malte-Dzierzon/night-audit-quality` @ `4c01a7a`.
  Auftrag nennt `main` @ `66ae789` als Basis; der Branch-HEAD ist Vorfahr von
  `main`, und `git diff HEAD main` ist für alle auditierten Pfade
  (`src/agents/pipeline|guard|lexicon|runtime|context`, `src/workspace/domain`)
  leer. Alle Zeilenverweise gelten daher für beide Stände.
- **Empirie-Basis:** Projekt
  `/home/xealom/bookshelf/volume-2-faceless-cuttlefish-that-loves-diving/Vol_01`
  (273 Rohkapitel, 53 übersetzte Kapitel-Dateien), `review-reasons-*.json`,
  `telemetry.jsonl`, `GLOSSARY.md`/`CHARACTERS.md`/`STYLE.md`/`VOLUME_BIBLE.md`
  (nur Struktur/Zählungen), Stichproben gegen `raw/`.

## Kurzfazit

Die Ausgabeform der fertigen Kapitel ist überwiegend gesund (siehe „Gesund“),
aber der NeedsReview-Bestand wird von zwei systematischen False-Positive-
Mechanismen dominiert, nicht von echten Übersetzungsfehlern: (1) Substring-
Termmatching auf der Quellseite erzeugt Stem-Findings für Begriffe, die im
Chunk gar nicht als Term vorkommen (≥ 67 % der Stem-Findings, s. P0-1);
(2) im Deutschen macht der Stem-Guard ausnahmslos jede Glossar-`preferred`-
Richtlinie zu einem harten Lock — bei einem Glossar, das zu 100 % aus
`preferred`-Einträgen besteht (P0-2). Registerqualität (Sie/Du) wird faktisch
nicht vom präzisen Guard geprüft (0 Treffer), sondern nur vom groben
Chunk-weiten Adress-Mix-Guard (17 Findings, P0-3). Dazu kommen
Vollständigkeits-Lücken an den Kapitelenden (P0-4) und mehrere totgeschaltete,
JP-annahmende Guards für diese EN→DE-Quelle (P1-2). Größter Hebel für die
Folgewelle: Token-basiertes Matching + Policy-Kohärenz (Top-3).

**Prämissen-Korrektur zum Auftrag:** „61 geflaggte Kapitel“ sind im Bestand
nicht reproduzierbar. Beobachtet: **48** Sidecar-Dateien zu 53 übersetzten
Kapiteln, **129** geflaggte Chunks, **148** Finding-Zeilen (s. u.).

## Empirische Basis (Zahlen)

### NeedsReview-Bestand (Sidecars, vollständig ausgezählt)

48 Dateien (`review-reasons-04..47, 49..52`), 129 Chunk-Einträge, 148 Zeilen.
Verteilung nach Finding-Kategorie (Startwort-Klassifikation, 148 = 100 %):

| Kategorie | Zeilen | Anteil |
|---|---|---|
| `missing glossary stem(s)` (DE-Stem-Guard) | 112 | 75,7 % |
| `mixed formal/informal address` (DE-Adress-Mix) | 17 | 11,5 % |
| Stall (`stall watchdog` 11 + `repair stalled` 2) | 13 | 8,8 % |
| Paragraphenzahl ≠ Quelle | 5 | 3,4 % |
| Bold-Marker-Parität | 1 | 0,7 % |
| **Alle übrigen Guard-Kategorien** (Dialog-Register, Hard-Lock, Residue, Delimiter, HTML, Ratio, Bild, Szenentrenner, Gloss) | **0** | 0 % |

5 Kapitel ohne Sidecar: ch_001, ch_002, ch_003, ch_048, ch_053 — davon ist
ch_001 ein 44-Byte-Stub (byte-identisch zu raw) und ch_053 faktisch leer
(s. P0-4); substanziell sauber-geprüft ist mindestens ch_048 (Stichprobe).

Stem-Findings im Detail (112 Zeilen, maschinell gegen `raw/` geprüft):

- Nur **23 distinkte Quellterme**; die drei häufigsten Terme erzeugen
  31 + 25 + 22 = **78 Findings (69,6 %)**.
- Median-Termlänge **4 Zeichen**; 91/112 Terme ≤ 6 Zeichen.
- **75/112 (67,0 %)**: Term kommt kapitelweit **nicht als eigenständiges
  Token** vor, nur als Substring in anderen Wörtern/Phrasen → quellseitiges
  Substring-False-Positive (chunkgenau noch höher, da kapitelweit geprüft).
- 37/112: Term kommt irgendwo im Kapitel als Token vor — kann zusätzlich
  sinn-fremde Vorkommen (Alltagsphrase statt Terminus) enthalten (Stichprobe
  ch_004, s. P0-1). Substring-Abwesenheit kapitelweit: 0/112.
- `glossary-conflicts.json`: 6 offene Konflikte (etablierte vs. versuchte
  Renderings). `translation-memory.json`: 153 Einträge.

### Telemetrie desselben Laufs

`telemetry.jsonl`: 218 Records — `committed` 77, `needs_review` **129**
(deckt sich exakt mit den 129 Sidecar-Chunks), `unknown` 12; Attempts-Verteilung: 12× 0, 42× 1, 133× 2, 29× 3, 2× 4.
`review_verdict` ist in **218/218 Records `null`** → der LLM-Reviewer lief in
diesem Lauf **nie**; der Lauf ist der Pool-/Guard-Fallback-Pfad.

### Kapitel-Statistik (53 Paare raw↔translated)

- Zeichenverhältnis DE/EN: Median **1,15**, IQR 1,13–1,17 (stabil);
  Ausreißer < 0,85: ch_050 (0,70), ch_051 (0,09), ch_052 (0,07), ch_053 (0,00).
- Satzzeichen-Verhältnis (`.!?`): Median 0,97; Ausreißer < 0,8 außer den
  Truncations: ch_007 (0,78), ch_020 (0,71), ch_043 (0,62) bei sonst
  typischen ~10–12 k Zeichen.
- Paragraphen-Delta (Dateiebene, inkl. Chunk-Marker-Blöcke): Modalwert +3
  (19×); negativ auffällig: ch_020 −8, ch_043 −19, ch_044 −7, ch_050 −36,
  ch_051 −63, ch_052 −81, ch_053 −68.
- Bilder `![`: raw 7 vs. translated 6 (Verlust plausibel in den
  Teil-Kapiteln; nicht lokalisiert). Fußnoten-Marker `[^`: 0/0 (im Bestand
  kein Vorkommen).

### Lexikon-/Projektstruktur (nur Zählungen)

- `GLOSSARY.md`: 462 Zeilen-Einträge, **462/462 Richtlinie `preferred`**
  (kein einziger `hard-locked`/`forbidden`/`context-dependent`-Eintrag).
- `CHARACTERS.md`: 117 Einträge; Anrede-Form gefüllt 26/117, Stimme/
  Sprechstil gefüllt 8/117; Notizen überwiegend englische Freitexte.
- `STYLE.md`: 26 Zeilen; die Abschnitte Ton/Konventionen enthalten weiterhin
  unveränderte Scaffold-Platzhalter; keine angehängten Refine-Regeln erkennbar.
- `VOLUME_BIBLE.md`: 6 Zeilen; die letzte Zeile bricht mitten im Satz ab
  (Datei endet satzhalbsatz), 40-Zeilen-Cap nicht erreicht.

---


## P0 — vor jeder Tempo-Optimierung zu beheben

### P0-1 Substring-Termmatching erzeugt die Mehrheit aller Findings

- **Muster:** Kurze Quellterme (Median 4 Zeichen) matchen per
  Case-insensitivem Substring-Test auch mitten in anderen Wörtern. Jeder
  Match zieht (a) den Term in Prompt-Blurb des Translators, (b) in die
  Guard-Termliste des Chunks und (c) eine harte Stem-Forderung nach sich —
  obwohl der Term als Terminus gar nicht vorkommt. Stichprobe ch_004: alle
  drei Chunk-Findings entfallen auf zwei solche Kurzbegriffe (ein
  Titelbegriff nur als Teil einer Wetter-Phrase, ein Rangwort nur in
  Adverbien wie „nearly/clearly“); ch_026 analog in Chunks 0/1/3. Die Repair
  hat in der Stichprobe nichts Unpassendes eingefügt (kein Beleg für
  Textkorruption) — der Schaden ist vergeudeter Repair-Call,
  NeedsReview-Rauschen und Verdrängung echter Findings aus der Triage.
- **Beleg:** `term_in_chunk` = `contains` auf Lowercase-Text, plus
  `s/es/ed/ing`-Anhänge, **ohne Wortgrenzen**:
  `src/workspace/domain/glossary.rs:518-551`. Consumers: Snapshot-Filter
  (`src/agents/pipeline/presync.rs:48-57`), Prompt-Top-K-Blurb
  (`src/workspace/domain/glossary.rs:582-596`), Character-Roster-Filter
  (`src/agents/pipeline/presync.rs:62-78`, gleiche Primitive für Namen/
  Aliase). Der Stem-Guard selbst prüft die Quelle **nicht erneut**:
  `missing_glossary_stems_for_source` iteriert nur die übergebene Termliste
  (`src/agents/pipeline/repair.rs:597-642`, insb. 610-620). Empirie:
  75/112 substring-only, 23 Terme, Top-3 = 78.
  Sekundär-Lücke auf der Zielseite: Artikel-geführte Mehrwort-Renderings
  verlangen aufeinanderfolgende Token-Fenster
  (`src/workspace/domain/glossary/morphology.rs:50-56`) — eine
  Kompositum-Realisierung ohne Artikel („…strahlung“ statt „die …“)
  verfehlt das Fenster (Stichprobe ch_004, Chunk 0).
- **Auswirkung:** 75,7 % aller Findings sind Stem-Zeilen, davon ≥ 67 %
  quellseitig falsch ausgelöst. Jeder dieser Chunks zahlt einen Repair-Call
  (164/218 Telemetrie-Records mit Attempts ≥ 2, davon 133 genau 2 = ein Repair) und wird menschlich zu
  sichten als „fehlerhaft“ markiert, obwohl der Text in der Stichprobe
  korrekt war. Umgekehrt verwässern sie die Statistik so stark, dass echte
  Kategorien (Paragraphen, Stall) unsichtbar werden.
- **Vorschlag:** (1) `term_in_chunk` für alphabetische Latein-Terme auf
  Token-Matching umstellen (Chunk einmal tokenisieren, Term-Tokenfolge
  suchen; interne Apostrophe/Bindestrich tolerant normalisieren); Substring-
  Semantik nur für skriptlose/kana-kanji-Termini ohne Leerzeichen/Trennung
  behalten. (2) Defense-in-Depth: `missing_glossary_stems_for_source`
  erhält dieselbe Token-Prüfung auf `source` (ersetzt nicht (1),
  fängt künftige Aufrufer ab). (3) Regressionstests mit den beobachteten
  Kollisionsmustern (Term als Wortteil, als Alltagsphrase). (4) Artikel-
  Fenster im Morphology-Matcher: Artikel-Token optional behandeln
  (Fenster ab erstem Inhaltswort, Kompositum-Präfix zählt).
- **Risiko/Nebenwirkung:** Token-Matching verliert Fälle mit Satzzeichen-
  Klebung („term,“) — durch Punctuation-Trim in der Tokenisierung adressiert;
  echte Vorkommen mit Flexion bleiben über die `+s/es/ed/ing`-Varianten als
  Tokenformen abgedeckt. Kein Qualitätsrisiko zu erwarten, eher umgekehrt.

### P0-2 Drei Regelquellen widersprechen sich: `preferred` ist im DE-Pfad faktisch `hard-locked`

- **Muster:** Das Glossar markiert 462/462 Einträge als `preferred`
  (Variation erlaubt). Der DE-Stem-Guard behandelt aber **jeden** Eintrag
  außer `Forbidden` als harte Stem-Pflicht — inkl. `Preferred` und
  ungetriggerter `ContextDependent`-Defaults. Gleichzeitig verlangt
  `STYLE.md` (Grundsatz 3), alle Glossar-Einträge erschienen exakt in ihrer
  gesperrten Form. Der Translator bekommt beide Signale (Exaktheit aus
  STYLE + Preferred-Blurb ohne Härtevermerk), der Guard erzwingt eine
  dritte, strengere Semantik. Die Code-Kommentare begründen beide
  Lesarten ausdrücklich (Preferred bewusst nur advisory,
  `rules.rs:372-396`; DE-Stem als „hard superset“,
  `repair.rs:125-144`) — die Unvereinbarkeit ist also gewollt dokumentiert,
  aber projektweit wirksam wie ein Fehlerbündel.
- **Beleg:** `src/agents/pipeline/repair.rs:604-609` (nur `Forbidden`
  übersprungen), `:637-639`; Supersede-Logik `:87-100` (exakte
  Hard-Lock-Findings der Audit werden durch Stem-Fehler ersetzt),
  Gegenpol: `src/agents/guard/audit/rules.rs:372-396,397-451` (Preferred/
  ContextDependent bewusst advisory). Empirie: 462/462 `preferred`,
  0 Hard-Lock-Findings im Bestand (Kategorie existiert in den Daten nicht).
- **Auswirkung:** Auch nach P0-1 bleiben legitime Synonym-/Flexionswahlen
  des Translators harte Fehler. Der Repair-Call bekommt die Stem-Liste als
  Befehl („use the listed rendering(s)“) und drückt ggf. die kanonische
  Form an Stellen, an denen Variation stilistisch besser wäre — genau das
  Ergebnis, vor dem der Advisory-Kommentar warnt („eventually commit worse
  text as NeedsReview“). Zusätzlich ist die 129er-NeedsReview-Quote ohne
  diese Lesart nicht erklärbar.
- **Vorschlag:** Eine der beiden Semantiken zur Projektwahrheit machen und
  die dritte streichen: (a) bevorzugt — Stem-Härte nur für `HardLocked`,
  `Forbidden` und getriggerte Context-Branches; `Preferred` bleibt DE-auch
  advisory (Reviewer-/Repair-Kontext, kein Blocker). Dazu (b)
  Datenmigration: echte Serien-Locks im Glossar explizit als `hard-locked`
  markieren (Kurator-/Presync-Schritt, nicht stillschweigend alles),
  (c) STYLE.md-Grundsatz 3 auf die Policy-Semantik umschreiben (exakt nur
  für Locked/Protected), damit Prompt und Guard dieselbe Regel lehren.
- **Risiko/Nebenwirkung:** Ohne Stem-Härte kann Terminologie-Drift bei
  Preferred-Termen unbemerkt bleiben — Gegenmittel ist (b) plus der
  bestehende Advisory-Pfad an Reviewer/Repair. Tempoeffekt positiv
  (weniger Repair-Loops), Qualitätsrisiko klein und messbar (Drift-Rate
  über Stem-*Advisory*-Zähler in der Telemetrie weiter beobachtbar).

### P0-3 Registerprüfung: präziser Guard leer, grober Guard laut

- **Muster:** 0 Dialog-Register-Findings im gesamten Bestand, aber 17
  `mixed formal/informal address`-Findings. Der präzise, sprecherbezogene
  Guard feuert nie, weil seine Datengrundlage fehlt: `expected_register`
  findet fast nie eine Regel (Anrede 26/117, Stimme 8/117 gefüllt; Notizen
  englisch, Marker-Sets deutsch). Übrig bleibt der chunk-weite
  Sie/du-Mix-Scan, der bei jedem Szenen-/Sprecherwechsel mit legitimer
  Registerdifferenz anschlägt — und im Pool-Pfad **hart** ist.
- **Beleg:** Sprecherbezogener Guard
  `src/agents/guard/audit/span.rs:125-185` mit Fallback-Kette
  `src/workspace/domain/characters/match.rs:513-528`; Marker-Suche in
  Freitext `match.rs:466-499` (DE-Marker wie „per du“, „ansprache: sie“).
  Pool lässt den Adressaten grundsätzlich weg (`addressee=None`,
  `src/agents/pipeline/pool.rs:423-433`; Kommentar `repair.rs:178-179`) —
  Beziehungsregeln sind im Pool also strukturell unerreichbar. Grober
  Guard: `src/agents/pipeline/repair.rs:663-679` (ganzer Chunk,
  Tokenliste, keine Sprecher-/Stellenbindung), hart eingebunden ebd.
  `:223-227`. Inkonsistente zweite Register-Kodierung: Curator liest
  Register nur aus Notizzeilen mit Präfix `register:`
  (`src/agents/pipeline/curator.rs:289-297`), der Guard aus
  speech_style/honorific/notes — Wissen akkumuliert an keiner der beiden
  Stellen konsistent.
- **Auswirkung:** Falsche Sie/Du-Wahl einer Figur (der in
  `STYLE.md` ausdrücklich geregelte Fall) wird vom System praktisch nie
  erkannt; stattdessen werden 17 Chunks wegen legitimer Mischung geflaggt
  und müssen repariert/reviewt werden. Repair auf Adress-Mix-Basis zwingt
  den Chunk auf *ein* Register — bei zwei Figuren mit verschiedener
  Anrede ist das eine Textverschlechterung per Anweisung.
- **Vorschlag:** (1) Register-Datenmodell auf **ein** Encoding vereinigen
  (z. B. `Register: Sie|Du`-Zeile als einzige Wahrheit; Curator, Presync
  und Guard lesen/schreiben genau dieses Feld; englische Notiz-Freisemantik
  nicht als Registerquelle werten). (2) Bis Daten existieren:
  `german_address_mix` von hart auf advisory stufen (im Pool-Pfad) oder
  auf Dialog-Spannen pro Absatz begrenzen (wie `audit_dialogue_register`,
  aber ohne Sprecherannahme: Mischung **innerhalb** einer Spanne zweier
  Anredeformen). (3) Adressaten-Auflösung im Pool nachziehen (POV-Tag des
  Translators trägt aktuell nur den Sprecher) oder Beziehungsregeln im
  Pool explizit als nicht geprüft dokumentieren.
- **Risiko/Nebenwirkung:** Kurzfristig weniger Register-Findings —
  ehrlich, da die Trefferquote heute überwiegend falsch ist; echte
  Registerfehler fängt erst das befüllte Datenmodell. Kein Tempo-Risiko.

### P0-4 Nie gestartete / trunkierte Kapitel erscheinen als „sauber“

- **Muster:** ch_053 enthält nur die `chunks-total`-Markizeile (31 Zeichen,
  0 Sätze) und **kein** Sidecar — QA-/Sidecar-Sicht: sauber. ch_050–052 sind
  trunkiert (Zeichenverhältnisse 0,70 / 0,09 / 0,07; Satzverhältnisse
  0,53 / 0 / 0); ch_051/052 haben je nur ~1 Chunk Text. Die
  Vollständigkeit eines Kapitels wird nirgends gegen die Rohfassung
  geprüft; „kein Sidecar“ wird implizit als „fertig“ gelesen.
- **Beleg:** Bestandszahlen oben; Sidecar entsteht nur aus
  Guard-Findings committeter Chunks
  (`src/workspace/io/translation/io.rs:99-116`). Im Pool werden
  NeedsReview-Chunks samt Fehlerliste committet
  (`src/agents/pipeline/pool.rs:258-263,590-633`); für nie gestartete
  Chunks gibt es keinen Eintrag. Die Telemetrie kennt 12 `unknown`-Records
  (Attempts 0), die im Dateibestand keine Spur hinterlassen.
- **Auswirkung:** Mensch und QA-Sicht können ein leeres Kapitel nicht von
  einem fertigen unterscheiden (sofern sie nicht die Dateilänge öffnen).
  Export auf dieser Basis erzeugte ein leeres Kapitel ohne jede Warnung.
  Umgekehrt drückt die 129er-Quote die tatsächlich fertigen Kapitel optisch
  nach unten.
- **Vorschlag:** Vollständigkeits-Gate auf Projektebene: pro Kapitel
  `chunks-total` vs. vorhandene Chunk-Blöcke und Zeichenkorridor (z. B.
  < 50 % der Rohzeichen) → Status `incomplete` in QA/Reader sichtbar
  machen (eigene Statusdatei oder QA-Diagnose, kein Fake-Finding in
  Sidecars). Zusätzlich 0-Attempt-Records (aborted) als Kapitel-Diagnose
  aggregieren.
- **Risiko/Nebenwirkung:** Gering; reine Sichtbarkeitsänderung. Einziges
  Risiko: falsche `incomplete`-Flags bei legitimen Mini-Kapiteln —
  über absolute Chunk-Zahl statt nur Längenratio abfedern.

---

## P1 — Qualitätsrisiken mit systematischem Effekt

### P1-1 Keine Satz-Paritäts- oder Auslassungskontrolle im Pool-Pfad

- **Muster:** Satz-Verschmelzungen/-Auslassungen **innerhalb** eines
  Absatzes sind für beide Pool-Guards unsichtbar: Paragraphenzahl bleibt
  gleich, Zeichenratio bleibt über der 0,85-Untergrenze. Bestand:
  ch_043 Satzverhältnis 0,62 bei Paragraphen-Delta −19, ch_020 0,71/−8,
  ch_007 0,78 — in sonst vollständigen Kapiteln. Ob Auslassung oder nur
  legitime Satzfusion, ist aus dem Bestand nicht unterscheidbar — gerade
  deshalb gehört ein Signal ins System.
- **Beleg:** Pool-Struktur-Guards kennen nur Paragraphen und Zeichenratio
  (`src/agents/pipeline/repair.rs:201-237`). Der Advisory-Kürze-Guard ist
  serial-extra **und** an japanische Zeichenzählung gekoppelt
  (`jp >= 80` über `japanese_char_count(source)`) — für EN-Quelle stets 0,
  also tot (`src/agents/guard/audit.rs:237-252`); serial-only-Gating
  `src/agents/pipeline/repair.rs:132-136`. Committed wird der (ggf.
  reparierte) Draft auch bei verbleibenden Fehlern, nur geflaggt
  (`pool.rs:617-633`) — Kompression steht also im Text, nicht nur im Log.
- **Vorschlag:** Pool-seitig ein Satz-Terminator-Korridor als Finding
  (z. B. Verhältnis < 0,8 oder > 1,25 ab Mindestlänge 20 Sätzen) auf
  Chunk-Ebene, primär in den Span-Repair-Pfad (fokussierter Absatz) statt
  Full-Repair; Kürze-Guard quellenunabhängig auf Gesamt-Source-Zeichen
  umstellen (`source_jp_chars` → Profil-Zählung). Ratio-Untergrenze 0,85
  für EN→DE ist empirisch grob (Median 1,15, IQR schmal) — EN/DE-spezifisch
  auf ≥ 0,95 anheben prüfbar machen.
- **Risiko:** FP bei Dialogfragmenten/Listen/Gedichten → Mindestlänge +
  nur als span-reparierbares Finding, nicht als Full-Repair-Auslöser.

### P1-2 JP-annehmende Guards sind für EN→DE wirkungslos (Namen, Zielsprache, Copy-through)

- **Muster:** Drei Schutzrichtungen hängen an Japanisch-Bedingungen:
  kanonische Figurnamen werden nur hart geprüft, wenn die Quelloberfläche
  Japanisch enthält; „kein Zieltext vorhanden“ nur, wenn die Quelle
  japanische Zeichen enthält; „fast komplett Englisch statt Deutsch“ ist
  Advisory und läuft nur im Serial-Pfad (`semantic`-Flag). Für diese
  EN-Quelle heißt das: falscher kanonischer Name und (bei termlosen
  Chunks) unveränderte Übernahme des Quelltexts passieren den Pool-Guard
  ohne Signal. Mechanismus bewiesen an ch_001 (44-Byte-Stub byte-identisch
  übernommen, kein Sidecar) — bei Prosa wäre derselbe Pfad offen.
- **Beleg:** `contains_japanese_text`-Gate in
  `src/agents/guard/audit/rules.rs:296` (Hard-Layer) und `:356`
  (Advisory-Layer); Zieltext-Gate `src/agents/guard/audit.rs:158-172`; Englisch-Detektor
  ebd. `:262-269`, nur über Advisory-/Semantic-Pfad erreichbar
  (`src/agents/pipeline/repair.rs:44-57,132-136`). Korreliert mit 0
  Treffern in diesen Kategorien im Bestand.
- **Auswirkung:** Namens-Kanon (für EN-Quellen sind das die häufigsten
  „Locked“-Identitäten überhaupt) ist guardseitig ungeschützt; Fehler
  fallen erst im Export/Lektorat auf. Copy-through-Risiko ist bei
  termlosen Chunks real (Paragraphengleichheit + Ratio 1,0 ⇒ PASS).
- **Vorschlag:** Gates profilbasiert statt JP-basiert: Namens-Härte an
  Token-Präsenz der kanonischen Renderings binden (unabhängig vom Skript),
  Zielsprachen-Präsenz für Latein-Quellen über Token-Overlap
  Source↔Draft (Schwelle hoch, nur Prosablöcke, Eigennamen herausrechnen),
  Englisch-Detektor als Pool-Finding ergänzen (nicht nur serial-advisory).
- **Risiko:** Overlap-FP bei namendominierten Chunks (Listen, Briefe mit
  vielen Eigennamen) → Schwelle + Kontextausschlüsse aus den Guards der
  vorhandenen Profile ableiten.

### P1-3 Reviewer: in diesem Lauf nie ausgeführt; selbst im Serial-Pfad korrelierte Blindheit + FP-Veto

- **Muster:** (a) Der Lauf lief vollständig im Pool-Modus
  (`review_verdict` 218/218 `null`) — die gesamte Qualitätsentscheidung
  lag bei deterministischen Guards + einem Repair. (b) Wo der Reviewer
  läuft, sieht er dieselbe gefilterte Referenz wie der Translator
  (inkl. desselben Substring-Filters aus P0-1) — Filter-Blindstellen sind
  für beide Rollen identisch. (c) Deterministische Findings werden dem
  Reviewer als „non-negotiable“ präsentiert, und Commit verlangt Freigabe
  **und** leere Findings: ein FP-Finding kann vom Reviewer nicht überstimmt
  werden. (d) Ablehnung darf höchstens zwei kurze Bullets tragen — bei
  Mehrfachdefekten bleibt der Rest für die nächste (letzte) Runde liegen.
- **Beleg:** (a) Telemetrie. (b)
  `src/agents/guard/reviewer.rs:11-12` („reference_ctx matches the
  Translator context“), Übergabe ebd. `:31-40`. (c)
  `src/agents/lexicon/prompts/align.rs:30-39` + Commit-Regel
  AGENT.md §1.5. (d) `src/agents/guard/reviewer.rs:73-80`
  (Feedback-Truncierung auf 2). System-Prompt-Komposition:
  `src/agents/lexicon/prompts/scope.rs:145-157` (englischsprachiger
  Verdict-Contract als Anhang; STYLE/Bible-Präfix ebd. `:111-131`
  vorhanden und sinnvoll statisch).
- **Auswirkung:** Im Serial-Modus propagieren P0-1/P0-2-FPs bis in den
  Commit-Block, selbst bei korrekter Reviewer-Freigabe. Im Pool-Modus
  (hier real) ersetzt gar kein Urteil die Regeln — was die Guards
  durchlassen (P1-1, P1-2), geht ohne semantische Kontrolle in den Text.
- **Vorschlag:** FP-Override-Mechanik: Reviewer kann ein deterministisches
  Finding mit Begründung als FP markieren (geloggt + telemetriert, Commit
  dann möglich, Finding bleibt in der QA-Historie). Referenz für Reviewer
  um eine **un­gefilterte** Kurzfassung ergänzen (z. B. alle Locked-Terme
  des Kapitels statt nur Chunk-Treffer), damit Filterfehler sichtbar
  werden. Feedback-Limit auf z. B. 4 Bullets heben oder Priorisierung
  verlangen („schwerster Defekt zuerst“).
- **Risiko:** Reviewer überstimmt echte Funde → Override nur mit
  Pflichtbegründung und Auswertung der Override-Quote in der Telemetrie;
  Schwelle: FP-Quote > X % ⇒ Regel nachschärfen statt Overrides häufen.

### P1-4 Presync erreicht Common-Noun-Terme nicht; Lock entsteht erst nach der Erstnennung

- **Muster:** Der Presync-Scanner ist Proper-Noun-zentriert (Kapitalisierung,
  Satzanfang-Ausnahmen, Speech-Verbs). Die Glossar-Masse dieses Projekts sind
  aber Common-Noun-„item“-Terme. Für nicht abgedeckte Kapitel endet der
  Presync als „uncovered“ — der ehemalige Single-Shot-Fallback wurde entfernt;
  die Begriffe entstehen erst aus Translator-Discoveries im Metadata-Turn
  **nach** dem Chunk. Der Kapitel-Snapshot friert den Stand zusätzlich ein:
  ein in Chunk K entdeckter Term erreicht Worker-Prompts erst im nächsten
  Kapitel. Die Erstnennung wird also ad hoc übersetzt und danach ggf. auf
  eine andere kanonische Form „korrigiert“ — Intra-Kapitel-Drift genau an
  der definitionsbildenden Stelle.
- **Beleg:** Kandidatenlogik `src/agents/pipeline/presync.rs:245-457`
  (Scanner), G8-Entfernung/Uncovered-Pfad ebd. `:791-863`
  („per-chunk turns catch up“), Snapshot-Freeze inkl. Staleness-Notiz
  `src/agents/pipeline/snapshot.rs:17-29,92-105`. Glossar-Kategorien
  (Bestand): überwiegend `item`.
- **Auswirkung:** Erste (definierende) Vorkommen sind am schlechtesten
  abgesichert; Stem-Guard (P0-2) verlangt danach die post-hoc-Form auch
  rückwirkend in späteren Chunks — Inkonsistenz wird eher erzeugt als
  verhindert, wenn Metadata-Turn die Rendering-Wahl nachträglich ändert.
- **Vorschlag:** (1) Deterministischer Frequenzscan im Presync für
  wiederkehrende nominale Komposita/Phrasen des Kapitels (ohne LLM),
  Vorschläge als Presync-Kandidaten. (2) Retrofit-Pfad: ändert der
  Metadata-Turn ein Rendering, dem ein bereits committeter Chunk
  widerspricht, wird dieser Chunk für Re-Guard/Repair markiert (hash-
  gestützt vorhanden). (3) Varianten für scannerlose Sprachen existieren
  (Window-Scan) — für EN explizit als `scanner`-Profil verifizieren.
- **Risiko:** Mehr Presync-Rauschen bei (1) → Frequenzschwelle + bestehende
  Noise-/Stopwordlisten wiederverwenden; (2) kann Repair-Läufe erzeugen —
  auf genau die geänderten Terme begrenzt.

### P1-5 Volume-Bible trunkiert übernommen und kapitelübergreifend eingefroren

- **Muster:** `VOLUME_BIBLE.md` hat 6 Zeilen und endet satzhalbsatz
  (EOF mitten im Satz) — ein trunkiertes LLM-Ergebnis wurde als gültige
  Bible persistiert und steht nun im statischen System-Präfix **jedes**
  Chunks. Das 40-Zeilen-Cap wird nicht erreicht; die Truncation ist also
  kein Cap-Effekt. Zusätzlich invalidiert eine neue Bible-Version
  spekulativ abgeleitete Lexikon-Einträge im Snapshot-Filter — Re-
  Generierung kann mitten im Band Renderings „abschalten“, ohne dass das
  in QA sichtbar wäre.
- **Beleg:** Bestandsdatei (6 Zeilen, letzte unvollständig); Präfix-Einbau
  `src/agents/lexicon/prompts/scope.rs:123-127`, Snapshot-Ladung
  `src/agents/pipeline/snapshot.rs:92-105` (`is_live_term/character` mit
  Memory-Version).
- **Auswirkung:** Generische/verstümmelte Weltzusammenfassung als
  Dauerkontext (Tokenkosten + falsche Prämisse in jedem Chunk); stiller
  Lock-Verlust bei Bible-Versionwechsel.
- **Vorschlag:** Bible-Write nur bei vollständigem Output akzeptieren
  (endet auf Satzzeichen/Absatz; sonst Retry oder Altstand behalten +
  Log). Bible-Version + verworfene Eintragsanzahl als QA-/Log-Signal pro
  Kapitel ausweisen.
- **Risiko:** Retry kostet einen Call — gegenüber Dauerkontext über
  hunderte Chunks vernachlässigbar.

---

## P2 — beobachten / kleine Korrekturen

### P2-1 Stall ersetzt die eigentliche Fehlerursache im Sidecar

13/148 Zeilen sind Stall-Texte. Im Repair-Stall wird die Guard-Fehlerliste
durch `repair stalled: …` **ersetzt** (`src/agents/pipeline/pool.rs:671-678`);
der Mensch sieht „stall“, nicht den Defekt, der repariert werden sollte.
Vorschlag: Original-Findings behalten, Stall-Notiz anhängen. Risiko: keins.

### P2-2 Advisory-Findings reisen im Repair-Befehl mit

Der Repair-User-Text sagt „Fix ONLY the flagged defects“, bekommt aber
zusätzlich eine Advisory-Sektion der Draft-Assessment
(`src/agents/pipeline/pool.rs:473-479`;
Prompt `src/agents/lexicon/prompts/entity.rs:231-235`). Bei Span-Repair ist
das besonders ungünstig: der enge Paragraphen-Fix soll Nachbardefekte gar
nicht anfassen. Vorschlag: Advisory nur im Full-Repair mitschicken, im
Span-Repair weglassen (oder als „nur falls sichtbar falsch“ getrennt
ausweisen). Risiko: minimale Zusatzlast für die knappe Span-Prompts.

### P2-3 TM-Fuzzy „falsche Freunde“ sind möglich, aber gut eingerüstet

Fuzzy-Vorschläge werden mit Score, Quell- und Alt-Übersetzung an den
Translator gegeben (`src/agents/runtime/translator.rs:286-301`) — bei
ritualisierten Formelsätzen (Begrüßung, Vertrag, Titelanrede) kann ein
trigramm-hoher Kandidat an einer Stelle falsch sein (Pronomen/Register),
die der Score nicht abbildet. Gut: exakter Replay nur bei identischem
Kontext-Fingerprint (`:303-318,363-373`), Feedback-Retries sehen keine
Suggestions (`:380-391`), Framing + 600-Zeichen-Caps. Vorschlag (Messung
vor Maßnahme): die vorhandene TM-Telemetrie (`record_tm_suggestions`,
`:397`) pro Chunk mit Guard-Outcome korrelieren; erst bei belegtem
Zusammenhang Schwelle einziehen. Risiko der Maßnahme sonst:
Überkorrektur zulasten legitimer Wiederholungen.

### P2-4 Sidecars werden nie bereinigt (insert-only)

`write_review_reason` fügt Chunk-Einträge ein, löscht aber nie
(`src/workspace/io/translation/io.rs:105-116`); eine Clear-Funktion für
Chunks existiert workspaceweit nicht. Wird ein Kapitel sauber neu
übersetzt, bleiben alte Gründe stehen — QA überzählt NeedsReview. Da
`append_guarded` geflaggte Blöcke bei Re-Run ersetzt (ebd. `:148-153`),
gehört zur Symmetrie das Löschen des Chunk-Eintrags beim sauberen Commit
(gerne als `.cleared.bak`-Historie statt physischem Löschen, wie es die
QA-Ansicht andernorts bereits kennt). Risiko: Verlust der Fehlerhistorie
ohne Bak-Mechanik; mit Bak keines.

### P2-5 Style-Refine lernt im Pool-Betrieb nicht nachweisbar

`STYLE.md` enthält nach 53 Kapiteln weiterhin Scaffold-Platzhalter und
keine angehängten Regeln. Der Refine läuft alle 6 Kapitel, aber nur über
die Hintergrund-Lane mit Timeout-Skip (`src/agents/pipeline/style_refine.rs:81-92`)
— unter Pool-Sättigung ein plausibler struktureller Skip-Grund [INFERENCE;
die Ursache ist aus dem Bestand nicht bewiesen]. Zusätzlich ist der
Mechanismus append-only (nie Platzhalter-Bereinigung,
`ebd. :119-131`), jeder Chunk zahlt also Scaffold-Token im Präfix.
Vorschlag: Platzhalter-Status im STYLE-Header explizit führen und beim
ersten erfolgreichen Refine Kopf+Platzhalter ersetzen; Refine-Skip-Grund
in QA-Zählern ausweisen. Risiko: Foreground-Refine kostet Tempo — erst
messen (Skip-Quote), dann entscheiden.

### P2-6 Snapshot-Cap schneidet in Dateireihenfolge statt nach Policy

`glossary_terms_for_chunk` filtert und trunkiert auf 80
(`src/agents/pipeline/snapshot.rs:130-134`) ohne die vorhandene
Policy-Priorisierung (`sort_terms_by_policy_priority`,
`src/workspace/domain/glossary.rs:567-573`), die der Prompt-Blurb nutzt.
Bei aufgeblähter Trefferliste (P0-1) fallen alphabetisch späte Terme aus
dem *Guard* — ausgerechnet kontrollierte Terme ohne Queue-Priorität.
Vorschlag: vor Truncate policy-sortieren (eine Zeile, gleiche Funktion wie
Blurb). Risiko: keins erkennbar.

### P2-7 Repair- und Reviewer-Modell ohne Perspektivwechsel (Konfiguration)

Repair läuft über den Repair-Slot bzw. Translator-Modell
(`src/agents/pipeline/pool.rs:537`); in diesem Projekt sind
Orchestrator/Translator/Reviewer auf dasselbe Modell konfiguriert
(`PROJECT.md`-Modelltabelle) [Metadaten, keine Inhalte]. Selbstprüfung
desselben Modells findet systematische Fehlannahmen (z. B. Register-
Lesart) nicht. Vorschlag ist Konfigurations-Hygiene, kein Code: für
Serial-Läufe Reviewer-Modell ≠ Translator-Modell empfehlen; im Pool ist
der Repair-Gewinn trotzdem real (Fokuswechsel durch Fehlerliste), aber
kein unabhängiges Urteil. Risiko: Modellwechsel erhöht Latenz/Kosten —
Abwägung gegen W2-Befund.

---

## Gesund — was nachweislich gut läuft

- **Ausgabeform der fertigen Kapitel:** 0 Findings für Prompt-Delimiter,
  HTML-Reste, JP-Zeichenresiduen, Übersetzungsetiketten, Bild-/Szenen-
  Zähler (außer 1 Bold). Die Form-Guards (`src/agents/guard/audit.rs:73-156`)
  sind wirksam; die Prompt-Disziplin des Translators stimmt.
- **Längen- und Satztreue der Masse:** Zeichenverhältnis Median 1,15 bei
  schmalem IQR (1,13–1,17), Satzverhältnis Median 0,97 — keine
  Padding-/Summary-Tendenz in den nicht-trunkierten Kapiteln.
- **Stichprobe ch_048 (ohne Sidecar):** absatztreue Übersetzung, Dialog-
  zeichen zielsprachlich konvertiert, Gedanken-Kursivierung erhalten,
  Titelstruktur quellengetreu. Passt zur „sauber“-Klassifikation.
- **Zielseitiger Stem-Matcher ist sorgfältig:** tokenbasiert, Flexion/
  Umlaut/Fugen-s/Komposita und Längenuntergrenzen gegen Stamm-Kollisionen
  (`src/workspace/domain/glossary/morphology.rs:11-69`). Die FP-Last
  entsteht quelseitig (P0-1), nicht hier.
- **Span-Repair mit kleinem Blast-Radius:** nur der betroffene Absatz
  wird ersetzt, Nachbarn byte-identisch (`src/agents/pipeline/repair.rs:541-551`),
  danach Re-Guard (`src/agents/pipeline/pool.rs:590-633`). In der
  FP-Stichprobe wurde dadurch kein falscher Term in den Text gedrückt.
- **Kontext-Disziplin:** Snapshot einmal pro Kapitel statt pro Chunk
  (`src/agents/pipeline/snapshot.rs:3-29`), STYLE/Bible als statischer
  KV-Cache-Präfix (`src/agents/lexicon/prompts/scope.rs:106-131`),
  TM-Replay nur bei identischem Kontext-Fingerprint
  (`src/agents/runtime/translator.rs:303-373`).
- **NeedsReview als Committed-with-Flag:** fehlerhafte Chunks werden
  inspizierbar committet statt verworfen (Pool-Doc
  `src/agents/pipeline/pool.rs:258-263`), und Re-Runs ersetzen geflaggte
  Blöcke gezielt (`src/workspace/io/translation/io.rs:148-153`) — die
  menschliche Nacharbeit hat eine intakte Basis.
- **Paragraphen-Guard feuert grundsätzlich:** 5 strukturelle Findings
  belegen, dass die 1:1-Absatzprüfung im Pool aktiv ist — sie wird nur
  von der Stem-Kategorie in der Wahrnehmung überdeckt.

## Top-3-Empfehlung für die Folgewelle

1. **Matching-Familie tokenbasiert machen (P0-1, kleinster Eingriff,
   größter Hebel).** `term_in_chunk` + Character-Filter auf Token-Suche
   umstellen, Source-Recheck im Stem-Guard, Artikel-Fenster im Morphology-
   Matcher lockern, Regressionstests mit den beobachteten Kollisionsmustern.
   Erwartung: ≥ 67 % der heutigen Findings entfallen an der Quelle —
   weniger Repair-Calls und ehrliche NeedsReview-Statistik zugleich.
2. **Policy-Kohärenz herstellen (P0-2 + Register-Encoding aus P0-3).**
   Stem-Härte nur für echte Locks; `preferred` im DE-Pfad advisory;
   Glossar-Datenmigration (Serien-Locks explizit markieren); STYLE-Wortlaut
   an die Policy angleichen. Parallel das Register-Encoding vereinigen
   (eine Wahrheit für Curator/Presync/Guard) und den Adress-Mix-Guard
   bis zur Datenreife auf Advisory/optische Dialogspannen begrenzen.
3. **Guard-Ehrlichkeit für Vollständigkeit und Auslassung (P0-4 + P1-1 +
   P1-2).** Kapitel-Vollständigkeitsstatus in QA (Chunks-total vs. Blöcke,
   Längenkorridor), Satz-Paritäts-Finding für den Pool-Pfad,
   JP-Gates in den Guards durch Profil-Bedingungen ersetzen
   (Namenskanon + Zielsprachenpräsenz + EN-Copy-Erkennung auch im Pool).

Reihenfolge ist bewusst qualitäts- vor tempo-getrieben: (1) und (2)
senken die Repair-Last als Nebeneffekt, ohne dass Tempo gegen Qualität
getauscht wird — die Leitplanke des Owners ist damit in beiden
Folgewellen-Schritten eingehalten.

## Grenzen / nicht geprüft

- Keine geschmackliche Bewertung einzelner Sätze (kein Zitieren von
  Buchtexten im Audit); Qualitätsaussagen zu Stil beruhen auf Struktur-
  metriken, Guard-Verhalten und einer internen Einzelstichprobe.
- Draft↔Repair-Diffs liegen im Bestand nicht vor; Aussagen zu
  Repair-Schäden sind Mechanismus-Begründungen plus zwei Stichproben,
  keine Vollerhebung.
- Der Serial-Pfad (Reviewer-Loop) wurde code-seitig gelesen, lief im
  empirischen Bestand aber nie (Telemetrie). Befunde zu ihm sind
  Code-Befunde, keine Lauf-Beobachtungen.
- Chunk-Grenzen wurden nicht rekonstruiert; kapitelweite Prüfungen
  (Token-Vorkommen, Satzverhältnisse) sind daher obere Schranken für
  Chunk-False-Positives — die Richtung der Befunde ist davon unabhängig.
- W2 (Tempo) parallel: Wechselwirkungen (z. B. Style-Refine-Lane,
  Repair-Calls) sind als Qualitätsrisiken benannt, Tempo-Kosten der
  Vorschläge sind dort zu bilanzieren.
