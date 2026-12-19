# PLAN.md — Priorisierte Entwicklungsstrategie (operative Steuerung)

> **Status:** lebendes Steuerungsdokument; ersetzt die Root-`PLAN.md` als
> Arbeitsgrundlage (s. Verhältnis-Absatz unten). Neu angelegt 2026-12-19 —
> eine Vorgängerversion unter `docs/plan/PLAN.md` existierte nicht.
> Wird diese Datei künftig ersetzt, ist am Kopf zu vermerken:
> „Ersetzt am <Datum> durch diese Fassung" (Konvention wie
> `PIPELINE_CURRENT_STATE.md` §2.3).
> **Basis:** Audit `docs/analysis/PIPELINE_CURRENT_STATE.md` (2026-12-19)
> auf `main` @ `a32ca7a` (Audit-Stand `5d57016` + Merge `a32ca7a`);
> Zielbild und Axiome: `GOAL.md`; harte Regeln: `AGENT.md` §2/§5.

**Verhältnis zu `PLAN.md` (Repo-Root).** Die Root-`PLAN.md` (456 Zeilen,
Verifikationsstand `main` @ `7eccea5`, 2026-12-17) ist mit Status
„UMGESETZT — Freeze-Record, keine Arbeitsgrundlage mehr" abgeschlossen:
Phase 1 (U1–U21 inkl. Follow-ups), Phase 2 (S5 umgesetzt, S6/S7 mit Evidenz
geparkt) und Phase 3 (Q1–Q4) sind integriert; sie bleibt unverändert als
historisches Record stehen und wird von dieser Datei nicht angefasst. Diese
`docs/plan/PLAN.md` ist die neue operative Priorisierung auf dem
Audit-Stand vom 2026-12-19 und ersetzt die Root-Datei ausschließlich als
Arbeitsgrundlage; wo Freeze-Entscheidungen der Root-Datei weiter gelten
(z. B. Leitplanken §1), wird auf sie verwiesen statt sie zu wiederholen.

---

## 1. Prinzipien

- **Fine-Tunes statt Neusysteme.** Bestehende Pipeline bleibt
  (`Volume → Chapter → Chunk`, Ordered Commit, Resume-Hash, Budgets);
  jede Scheibe ist die kleinste Änderung, die das Problem schließt.
- **Kritische Fehler dürfen ersetzt werden** (Owner-Regel): wo ein
  Mechanismus nachweislich falsch/bypassbar ist (P0.1, P0.2), wird er
  ersetzt statt umgangen — mit Paritäts-Tests zum Altverhalten.
- **Jede Scheibe mit Tests + Bench-Beleg.** Keine Änderung ohne
  deterministischen Test (Regressionsschutz) und, wo Laufzeit/Kosten
  betroffen sind, Bench-Vergleich nach dem Standard in P3.4.
- **Keine Scope-Creep-Refactorings.** Berührte Dateien werden nur im
  Umfang der Scheibe mitgezogen; JP-Naming u. Ä. wird nur bei Berührung
  angefasst (P1.3). Modulgrenze ≤700 pure LOC (`AGENT.md` §2.2) gilt
  je Scheibe neu.
- **Code gewinnt gegen Doku.** Widersprüche werden in derselben Scheibe
  korrigiert (P0.6, P0.7), nicht als „später" notiert.

## 2. Priorisierungsbegründung

**Stabilität vor Universalität vor Features.** Ein unbegrenztes
Ausgaben- oder Wachstumsverhalten (P0.1–P0.4) kostet bei jedem Lauf Geld
und kann Volumen unbrauchbar machen; es muss geschlossen sein, bevor
neue Sprachen oder Textsorten die Flächen vergrößern, auf denen diese
Fehler wirken. Umgekehrt blockieren Cat-4-Hartcodierungen (§10) keine
Läufe — sie begrenzen nur die Erweiterbarkeit — und sind deshalb P1,
nachdem die Basis steht. Domain-Erweiterung (P2) und Testexpansion
(P3) setzen stabile Schnittstellen voraus; der ops-Rückbau (P4) ist
organisatorisch entkoppelt und läuft parallel, ohne die Engine-Priorität
zu verschieben. Alles mit unklarer Evidenz oder eigenem Designbedarf
landet in P5 statt die P0–P3-Folge zu verwässern.

## 3. P0 — Stabilität / Resume-Härtung

Reihenfolge innerhalb P0: Medium-Risiken zuerst (P0.1, P0.2), danach
Verhaltens-Härtung (P0.3, P0.4), kosmetische/dokumentarische Punkte
(P0.5–P0.7) als begleitende Mitläufer der jeweiligen Scheiben.

### P0.1 Seed-Prepass-Bypass schließen (Q2 / R-1)

- **Anker:** Audit §13 R-1, §14 Q2 [VERIFIED] —
  `ensure_new_project_seed` (`presync_structured.rs:307-336`) inkrementiert
  weder `prepass_attempts` noch prüft es
  `structured_presync_enabled()` (`:40`) oder Caps; ein persistenter
  Seed-Fehler wird pro Kapitel neu bezahlt, bis `prepass_done` kippt.
- **Ziel:** Attempts-Killswitch-Parität mit dem P2-Pfad: gleicher
  Zähler, gleicher Killswitch, gleiche Cap-Semantik für Seed wie für
  Prepass.
- **Dateien:** `src/agents/pipeline/presync_structured.rs`;
  Tests in `src/agents/pipeline/tests.rs` (bzw. Inline-Tests des Moduls).
- **Verifikation:** Unit-Tests — (a) fehlschlagender Seed inkrementiert
  `prepass_attempts`, (b) Killswitch aus ⇒ kein Seed-Call, (c) Cap
  erreicht ⇒ kein Re-Pay auf Folgekapiteln. Volle Suite grün
  (1.876 Tests, Audit §11).
- **Abhängigkeit:** keine; erste Scheibe in P0.

### P0.2 Window-only-Gesamtcap (Q3 / R-2)

- **Anker:** Audit §13 R-2, §14 Q3, PK-4 [VERIFIED] —
  Window-only-Kapitelpfad übergibt `max_windows=None`
  (`window_scan.rs:733`), Union-Kapitelpfad cappt bei 20 gezählten Calls
  (`union_scan.rs:468`); der P2-Kommentar (`scanner.rs:62-68`) behauptet
  den 20er-Cap für „one chapter presync" inkl. Windows und überzeichnet.
- **Ziel:** Gesamtcap für den Window-only-Presync mit derselben Semantik
  wie der Union-Pfad; Kommentar auf den tatsächlichen Geltungsbereich
  korrigieren.
- **Dateien:** `src/agents/pipeline/presync_structured/window_scan.rs`,
  `union_scan.rs` (Parität), `scanner.rs` (Kommentar).
- **Verifikation:** Test mit scannerlosem (Window-only) Kapitel —
  Presync stoppt am Gesamtcap; Union-Pfad-Verhalten unverändert
  (Bestandstests). Bus-Zählung der Presync-Calls als Bench-Beleg (P3.4).
- **Abhängigkeit:** vor P0.3 und P1.1 (gleiche Pfade, ein Testlauf).

### P0.3 Volume-Branch-Entscheidung härten (Q5 / R-4)

- **Anker:** Audit §13 R-4, §14 Q5 [SCOUT] — Volume-Scan wählt
  Window- vs. algorithmischen Pfad allein nach Kapitel-1-Text
  (`scanner.rs:649-669`); Mixed-Script-Volumes routen spätere Kapitel
  möglicherweise falsch (Folge ist degradiertes Seeding, kein Abbruch).
- **Ziel:** Explizite Entscheidung treffen und im Code festzurren:
  entweder Branch-Entscheidung pro Kapitel (bzw. Fingerprint-verankert)
  oder dokumentierte Nicht-Unterstützung gemischter Skripte mit
  sichtbarer Bus-Warnung. Keine stille Fehlroute.
- **Dateien:** `src/agents/pipeline/presync_structured/scanner.rs`,
  `window_scan.rs`.
- **Verifikation:** Fixture mit Mixed-Script-Volume (Kapitel 1
  scannerlos / Kapitel 2 Scanner-Sprache und umgekehrt) — Routing
  entspricht der getroffenen Entscheidung (Test oder Bus-Warn-Assert).
- **Abhängigkeit:** nach P0.2.

### P0.4 `window_scan_done`-Pruning (Q6 / R-3)

- **Anker:** Audit §13 R-3, §14 Q6 [VERIFIED] — `window_scan_done` merged
  nur (`workspace/domain/volume.rs:60-77`, Typ
  `model/types.rs:245`); Einträge editierter/gelöschter Kapitel werden
  nie geprunt (unbegrenztes Wachstum, Hash-Gate bleibt korrekt).
- **Ziel:** Pruning an der Volume-Persistenzstelle: Einträge ohne
  korrespondierendes Kapitel bzw. mit veralteten Hashes entfernen.
- **Dateien:** `src/workspace/domain/volume.rs`, `src/model/types.rs`;
  Bestandstest `src/agents/pipeline/tests.rs:8492`.
- **Verifikation:** Unit-Test — editiertes/gelöschtes Kapitel ⇒ seine
  `window_scan_done`-Einträge verschwinden beim nächsten Persist;
  unveränderte Einträge bleiben (kein Re-Scan-Effekt).
- **Abhängigkeit:** keine; unabhängig von P0.1–P0.3 parallelisierbar.

### P0.5 G7-Label korrigieren (Q4 / R-5, kosmetisch)

- **Anker:** Audit §13 R-5, §14 Q4 [VERIFIED] — Log-Label
  `outcome=disabled` (`presync.rs:801-812`) beschreibt den entfernten
  G8-Dispatch und suggeriert ein lebendes Gate.
- **Ziel:** Label auf das tatsächliche Ergebnis (uncovered/idle)
  umbenennen; keine Verhaltensänderung.
- **Dateien:** `src/agents/pipeline/presync.rs`.
- **Verifikation:** Bestehende Tests grün; Log-Zeile gegen Code-Outcome
  gelesen (kein `disabled` mehr für den entfernten Pfad).
- **Abhängigkeit:** keine; als Mitläufer in P0.2/P0.3-Scheibe erlaubt.

### P0.6 `repair_model`-Doc-Mismatch (R-9 / Q14)

- **Anker:** Audit §2.3 Punkt 3, §13 R-9, §14 Q14 [VERIFIED] —
  Doc-Kommentar `model/models.rs:310-311` verspricht
  Reviewer→Translator-Fallback, Code (`:312-314`) fällt nur auf den
  Reviewer zurück; der Translator-Schritt ist unerreichbar, solange der
  Reviewer im `ModelSet::default` nicht-optional ist (`:296-306`).
- **Ziel:** Entscheidung festhalten: Kommentar auf das tatsächliche
  Verhalten korrigieren (falls Dead-by-Design) oder Fallback für
  handgebaute `ModelSet`s implementieren — nicht beides halb.
- **Dateien:** `src/model/models.rs`.
- **Verifikation:** Re-Read von Kommentar/Code nach der Änderung;
  `model/tests.rs` grün; falls Fallback umgesetzt: Test mit
  Reviewer-losen `ModelSet`.
- **Abhängigkeit:** keine; kleine Dokumentations-Scheibe.

### P0.7 Stale `docs/pipeline.md` korrigieren (G8 / 120 s, R-8)

- **Anker:** Audit §2.3 Punkte 1–2, §13 R-8 [VERIFIED] —
  `docs/pipeline.md:283-291,314-316` beschreibt den entfernten
  G8-Single-Shot-Presync und 120-s-Default; tatsächlich: G8 entfernt
  (R1), Request-Timeout-Default 180 s (`model/config.rs:276-278`),
  unabgedeckte Kapitel laufen uncovered/idle, Per-Chunk-Metadaten-Turns
  fangen auf (`presync.rs:797-821`).
- **Ziel:** Beide Stellen auf den Ist-Zustand korrigieren; Code gewinnt.
- **Dateien:** `docs/pipeline.md` (nur diese Datei).
- **Verifikation:** Re-Read der korrigierten Abschnitte gegen die
  genannten Code-Anker; `git diff` zeigt keine Code-Änderung.
- **Abhängigkeit:** keine; jederzeit, ideal als Mitläufer der ersten
  P0-Scheibe.

## 4. P1 — Universalisierung (Cat-4-Abbau, Audit §10)

Jede Teil-Scheibe ist verhaltensgleich für die heute engagierten
Sprachen (`th, en, de, fr, ja, zh, ko`); der Gewinn ist, dass
nicht-engagierte/generische Sprachen und Registry-Erweiterungen ohne
Code-Eingriff korrekt laufen. JP-Naming wird nur bei Berührung
angefasst (P1.3) — kein Rename-Wave.

### P1.1 Geschlossene Scanner-Liste aus der Registry ableiten

- **Anker:** Audit §10 Cat 4 [VERIFIED] — Scanner-Subtag-Menge ist
  literal geschlossen (`ja|zh|ko|th|de|en|fr`,
  `window_scan.rs:55-61`); `entity_scan.rs:42-51` dispatched pro Subtag
  mit generischem Fallback; engagierte Liste der Registry unter
  `language.rs:1010-1021` (Audit §10 Cat 2).
- **Ziel:** Scanner-Eligibility aus `profile_for`/`has_dedicated`
  ableiten statt aus einer zweiten Literal-Liste; algorithmische
  Scanner bleiben Beschleuniger ohne Gate-Funktion (GOAL.md Axiom 3).
- **Dateien:** `src/agents/pipeline/presync_structured/window_scan.rs`,
  `entity_scan.rs`, `src/model/language.rs` (nur falls ein
  Eligibility-Hook im Profil fehlt).
- **Verifikation:** Test — aktuell nicht gelistete, aber engagierte
  Sprache erhält Scanner-Eligibility ohne Änderung an der
  Window-Scan-Liste; Bestandstests der Scanner-Pfade grün.
- **Abhängigkeit:** nach P0.2/P0.3 (gleiche Pfade).

### P1.2 Harte Target-/Sprach-Branches in Profile/Daten überführen

- **Anker:** Audit §10 Cat 4 [VERIFIED/SCOUT] — harte Branches:
  DE-Morphologie im Audit (`guard/audit/rules.rs:451-462`), Thai
  Sanitization (`attempt.rs:241,260`; `style_refine.rs:17`),
  deutsches Pool-Register (`pool.rs:412`; `characters/render.rs:95`),
  de/th Seed-Daten (`scaffold.rs:325,396,455,458`), Thai-hartes Export
  Gathering (`export/book.rs:49,57`), DE Quote/Dash im Export
  (`export/html.rs:23-31`; `epub/xhtml.rs:36,70`), UI-Kataloge nur
  `en/de/th` (`agents/language.rs:11-61`), `TargetLanguage::cycled`
  nur DE↔EN (`settings.rs:279-288`; Thai per Cycle nicht wählbar).
  Profilfelder existieren bereits (`language.rs:224-300`, Audit §10
  Cat 2).
- **Ziel:** Je Berührungspunkt die Regel in `LanguageProfile`-Felder
  bzw. Profildaten überführen (Morphologie, Register-Terme,
  Typografie-/Sanitization-Daten, Seed-Daten); UI-Kataloge und
  Cycle-Reihenfolge aus der Registry ableiten (sichtbarer generischer
  Fallback statt stiller Einschränkung). Im selben Export-Schnitt:
  die NeedsReview-Warnstring-Kopplung (`export/epub/render.rs:105-122`,
  Audit §13 R-7) auf ein typisiertes Ergebnis entkoppeln — das Gate
  darf weder an Prosa hängen noch durch Umformulieren verschwinden.
- **Dateien:** `guard/audit/rules.rs`, `agents/pipeline/attempt.rs`,
  `style_refine.rs`, `pool.rs`, `characters/render.rs`,
  `workspace/io/scaffold.rs`, `export/{book,html,epub/render}.rs`,
  `epub/xhtml.rs`, `agents/language.rs` (+ `web_ui`-Kataloge),
  `model/settings.rs`, `model/language.rs`.
- **Verifikation:** Je Punkt Positive-Tests für die betroffene Sprache
  *und* ein generischer-Code-Test (neutrales Verhalten, kein
  Fehlabbruch); Cycle-Test über alle wählbaren Zielsprachen;
  Export-Gather-Tests für DE/FR/generisch ergänzt P3.3.
- **Abhängigkeit:** nach P0; Teil-Scheiben untereinander unabhängig
  (je ein Berührungspunkt pro Scheibe, nicht als Wave).

### P1.3 JP-Naming nur bei Berührung

- **Anker:** Audit §10 Cat 4 (Ende), §13 R-10 [INFERENCE] —
  `source_jp` (Watchdog), `jp_name`/`jp_term` (Curator) in einer
  mehrsprachigen Pipeline; Konfusions-, kein Funktionsrisiko.
- **Ziel:** Kein eigener Rename; wird ein Berührungspunkt in P0/P1/P2
  angefasst, Naming im selben Diff sprachneutral benennen.
- **Dateien:** je Berührung (Watchdog/Curator-Felder).
- **Verifikation:** Verhaltensneutrale Umbenennung — Bestandstests
  grün, keine Persistenz-/Marker-Brüche (`AGENT.md` §2.1: `honya`-Tags
  und Runtime-Pfade bleiben unangetastet).
- **Abhängigkeit:** keine; opportunistisch.

## 5. P2 — Domain Profiles (Design-Scheibe zuerst)

- **Anker:** Audit §10 Cat 3 [SCOUT-RECONSTRUCTED] — einziger
  Domänen-Schalter ist `literary_profile: bool` (PROJECT.md,
  Legacy-Default `true`, `scaffold.rs:20-45,161-177`; gelesen in
  `pipeline.rs:325-332`); er gated Bible (`flow/volume.rs:42-46`),
  Prepass (`:120`), Coherence/POV (`flow/chapter.rs:681-706`) und
  Scanner-Prompt-Varianten (`scanner.rs:469,679`). Die
  Prompt-Komposition kennt bereits `domain_for(literary_profile)`
  (`lexicon/prompts/language.rs:54`).
- **Zielbild:** Erweiterbares Domain-Profil-Konzept (Typ + Profile
  `literary`/`generic` mit identischem Verhalten) —
  kleinster Schnitt zuerst: neuer Typ (Enum/Struct) an genau den
  heutigen Bool-Gate-Stellen, Legacy-Bool in PROJECT.md bleibt
  parsebar (Migrationsmuster wie bei `LanguageCode`,
  `language.rs:69-169`). Design-Frage vor Code: Kompositionsordnung
  Sprachprofil × Domain-Profil in Prompts/TM-/Resume-Kontext.
- **Dateien:** `workspace/io/scaffold.rs` (Persistenz),
  `agents/pipeline.rs` (`literary_profile()`-Zugriff),
  `lexicon/prompts/language.rs` (`domain_for`),
  Gate-Stellen `flow/{volume,chapter}.rs`, `scanner.rs`;
  Konsumenten `guard/reviewer.rs`, `runtime/translator.rs`
  (nur falls Signaturen den Typ durchreichen müssen).
- **Verifikation:** (a) Legacy-PROJECT.md-Round-trip-Tests (Bool →
  Profil), (b) Verhaltensparität: `literary`/`generic` gaten
  Bible/Prepass/Coherence/Scanner identisch wie heute Bool
  `true`/`false`, (c) volle Suite grün.
- **Abhängigkeit:** Design-Scheibe (kurzes Design-Dokument im PR bzw.
  in dieser Datei) vor Implementierung; nach P0 (stabile Gates),
  unabhängig von P1 — bei Berührung der Prompt-Komposition P1.2
  einplanen.

## 6. P3 — Testexpansion (Audit §11)

### P3.1 Debug-Bus- und Theme-Tests

- **Anker:** Audit §11 Gaps [SCOUT] — keine dedizierten Testdateien für
  `debug/{bus,writer,monitor}` und `theme/quantize` (Inline-Bestand
  [UNVERIFIED] — zuerst inventarisieren). `ops/doctor` entfällt:
  nach P4-Rückbau gibt es den Ops-Code nicht mehr (s. P4).
- **Dateien:** `src/debug/{bus,writer,monitor}.rs`,
  `src/theme/quantize.rs`.
- **Verifikation:** Neue Testdateien laufen in
  `cargo test --all-targets --locked`; Rotation/Drop-Verhalten des
  Bus (5-MiB-Dateigrenze, `try_send`-Drop, Audit §12) per Test gepinnt.
- **Abhängigkeit:** unabhängig; parallel zu P0/P1 möglich.

### P3.2 ProviderScheduler-Kantenfälle + DeadlineClient-Stream

- **Anker:** Audit §11 Gaps [UNVERIFIED] — ProviderScheduler-Notation
  (Starvation) und DeadlineClient-Stream-Ausnahme ohne Tiefen-Tests.
  Standorte: `llm/client/rate_limit.rs:48` (`ProviderScheduler`),
  `llm/client/client_set.rs:42` (`DeadlineClient`; Replay-Tests in
  `llm/client/tests.rs:640,677` als Ausgangspunkt).
- **Verifikation:** Deterministische Scheduler-Tests (keine
  Starvation bei gemischten Endpoints, AIMD-Pfad unberührt);
  DeadlineClient-Test — Stream bleibt von der Budget-Kill-Semantik
  ausgenommen wie spezifiziert, Non-Stream-Calls nicht.
- **Abhängigkeit:** keine fachliche; nach P0 einplanbar.

### P3.3 Mehrsprachige E2E-Fixtures

- **Anker:** Audit §11 [SCOUT] — E2E über Mock-Clients/Temp-Workspaces
  (`tests_e2e/`); Export-Gather-Tests heute Thai-only (+1 EN-Metadata)
  ; Zielsprachen jenseits DE/EN/TH ohne E2E-Beleg.
- **Ziel:** Mindestens je eine Fixture für (a) eine
  Scanner-Sprache (engagiert, algorithmischer Pfad), (b) eine
  Window-only-Sprache (generischer Code ohne dediziertes Profil),
  (c) eine nicht-literarische Textsorte (`generic`-Domäne, P2) —
  plus Export-Gather-Fälle DE/FR/generisch (Anbindung an P1.2).
- **Dateien:** `src/tests_e2e/` (pipeline/corpus/export_epub),
  Fixture-Texte unter `tests_e2e/` bzw. `benches/fixtures/` (keine
  echten Buchtexte/Keys im Repo, `AGENT.md` §2.4).
- **Verifikation:** E2E läuft mit Mock-Clients ohne echte Keys;
  je Fixture ein klarer Erwartungs-Assert (Import-Erkennung, Pfad,
  Export-Gate).
- **Abhängigkeit:** (b) nach P0.3-Entscheidung, (c) nach P2;
  Export-Fälle nach P1.2-Export-Scheibe.

### P3.4 Bench-Vergleichsstandard pro Scheibe

- **Anker:** Audit §11/§12 — `pipeline_bench` fährt echte CLI über
  ≤4 Kapitel per Bus-Poll; `cargo test` läuft nur Fixtures, nie echte
  Läufe; Endbericht `benches/results/20261219-035202.json` in diesem
  Worktree nicht vorhanden (Q15); Bench-Gates melden im Debug-Build
  „timings not compared".
- **Standard (ab hier verbindlich):** Baseline *vor* der Scheibe auf
  der Ziel-Fixture erfassen; Vergleich über Debug-Bus-Metriken
  (`llm_started/finished`-Dauern, Call-Zahlen, §12) statt reiner
  Wall-Clock; gleiche Fixture/Konfig vor/nach; Ergebnis (JSON) im
  Scheiben-Commit bzw. Report referenzieren. Fixture-Selbsttests
  (`--self-test`) sind Parser-/Synthetik-Tests, kein Bench-Beleg.
- **Dateien:** `benches/pipeline_bench.rs` (nur falls der Standard
  Formatänderungen braucht), Ergebnisartefakte je Scheibe.
- **Verifikation:** Jede P0/P1-Scheibe mit Laufzeit-/Kostenwirkung
  trägt Baseline + Vergleichs-Zahlen im Report; Scheiben ohne
  Wirkungspfade nennen den Zähler-Beleg (z. B. Call-Caps) statt Zeiten.
- **Abhängigkeit:** Standard gilt ab P0; P0.1/P0.2-Baselines werden
  in ihren Scheiben erstmals erfasst (Vorhandenes liegt nicht vor).

## 7. P4 — ops-Rückbau (eigene, parallele Scheibe)

- **Anker:** `AGENT.md` §3 (Ops) / Audit §§3, 11 — Python-Ops-Helfer
  und systemd-Oberfläche sind nicht Teil der Engine (GOAL.md
  Nicht-Ziele); `ops/doctor`-Tests entfallen hiermit (P3.1).
- **Umfang:** systemd-Units und Python-Ops unter `ops/` entfernen,
  Referenzen bereinigen (Doku, Skripte, `AGENT.md` §3-Zeile). Engine,
  CLI, TUI, Web-UI und Headless bleiben unberührt. Ob die Rust-Fassade
  `ops.rs` (doctor/update/install-launcher) mitfällt oder als
  CLI-Oberfläche bestehen bleibt, entscheidet die Rückbau-Scheibe
  explizit — kein stiller Scope-Schnitt in beide Richtungen.
- **Dateien:** `ops/` (Python/systemd), `ops.rs`-Fassade nur falls
  entschieden, `sha`-Launcher nur falls systemd-Bezug besteht
  (`WEB_FILES`↔`web_ui/`-Parität, `AGENT.md` §3, M4, bleibt gewahrt).
- **Verifikation:** `cargo test/clippy/build` grün; repo-weites Grep
  nach entfernten Pfaden leer (bis auf historische Erwähnungen in
  Audit/Root-PLAN); kein `main`-Verhaltenswechsel der Engine.
- **Abhängigkeit:** parallel zu P0–P3; P3.1 streicht danach
  `ops/doctor` ersatzlos.

## 8. P5 — Später / außerhalb des Scopes

- **Automation/Schedule-Feature für beide UIs** — eigenes Design,
  separates Feature (GOAL.md Nicht-Ziel). Auslöser: explizite
  Produktentscheidung nach P4.
- **Slow-Drip-Gesamtbudget** — erst bei Bus-Evidenz (§12-Metriken),
  nicht auf Verdacht. Anker: Per-Chunk-Tempo heute nur lokal begrenzt
  (Audit §9).
- **PerChunk-Metadata-Queue** — nur bei tatsächlicher PerChunk-Nutzung;
  heute fangen Per-Chunk-Metadaten-Turns unabgedeckte Kapitel auf
  (`presync.rs:797-821`), eine Queue ist dafür nicht belegt nötig.
- **Übrige §13-Punkte ohne P0-Priorität:** R-6 Aborted-vs-Err
  (by-design korrekt; allenfalls Operator-Doku), R-12/Q9
  `system_one`-Configschlüssel (Klärung: tot oder verstecktes Gate),
  R-13 Resume-Key ohne Bible-/Glossary-Bindung (bewusste OQ5-Abwägung,
  nur dokumentieren), R-14 TM strikter als Resume (Kosten-, kein
  Korrektheitsproblem). Offene Audit-Fragen Q1 (Live-Lanes),
  Q7 (Bible-Reduce-Routing), Q10 (Deadline-Verdrahtungstiefe),
  Q15 (Bench-Bericht-Ablageort) werden bei Berührung in der jeweiligen
  Scheibe mitgeklärt, nicht als eigene Arbeitspakete.

## 9. Reihenfolge im Überblick

1. **P0 stoppt** unbezahlte Wiederholkosten und unbegrenzte Flächen
   (P0.1 → P0.2 → P0.3/P0.4; P0.5–P0.7 als Mitläufer).
2. **P1 baut** auf den gehärteten Pfaden die Registry-basierte
   Erweiterbarkeit (P1.1 → P1.2 in Einzel-Scheiben; P1.3 opportunistisch).
3. **P2** (Design → kleinster Schnitt) und **P3** (Tests/Bench-Standard)
   vertiefen danach; P3-Fixtures für P1/P2-Schnittstellen terminieren
   deren Scheiben.
4. **P4** läuft durchgehend parallel; **P5** erst auf expliziten
   Auslöser.

Jede Scheibe endet mit dem Gate aus `AGENT.md` §5
(`cargo test --all-targets --locked`, Clippy `-D warnings`,
Release-Build) plus ihrem P-spezifischen Verifikationsnachweis oben.
