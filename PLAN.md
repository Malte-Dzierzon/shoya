# Entwicklungsplan: Universelle Shoya Translation Engine

> **Status:** UMGESETZT — Phase 1 (U1–U21 inkl. Follow-ups), Phase 2 (S5 umgesetzt;
> S6/S7 mit Evidenz geparkt, s. Freeze-Record in §11) und Phase 3 (Q1–Q4) sind auf
> `main` integriert (2026-12-17). Dieser Plan ist ab jetzt Freeze-Record, keine
> Arbeitsgrundlage mehr.
> **Stand der ursprünglichen Verifikation:** `main` @ `7eccea5` (2026-12-17), sauberer Baum.
> **Methode:** 4 parallele Read-only-Scouts (Pipeline-Verträge, Sprach-Audit,
> Domänen/Config, Doku/Garantien/Tests) + Stichproben des Coordinators.
> Jede Aussage unten ist **BESTÄTIGT** (Code gelesen, Datei:Zeile), **DOC**
> (nur Doku) oder **HYPOTHESE** (abgeleitet, nicht direkt belegt).
> **Welle 4 gemergt** (2026-12-17, `3accd4a`): `flow.rs` →
> `flow/{volume,chapter}.rs`, `translation_memory.rs` →
> `translation_memory/`, `llm/models.rs` → `models/`, `tests_e2e.rs` →
> `tests_e2e/`; R9.2 Serial-Tail-Cache umgesetzt (S4 erfüllt);
> Q5-Befund präzisiert (U8 unten). Zeilenangaben zu `flow.rs`/
> `translation_memory.rs` meinen die neuen Modul-Verzeichnisse;
> Funktionsnamen sind die stabile Referenz.
> **Gemini-Deep-Research-Bericht:** im Repo (`docs/`, `ai-guide/research/`)
> und in der Langzeit-Erinnerung nicht auffindbar (geprüft 2026-12-17).
> Externe Befunde werden daher **nicht** übernommen. Falls der Bericht
> nachgereicht wird, ist er vor Phase 1 gegen den Code zu verifizieren und
> als Nachtrag einzuarbeiten — keine Aussage dieses Plans hängt von ihm ab.

---

## 1. Ziel und strategische Ausrichtung

Shoya wird eine **universelle, mehrsprachige Translation Engine** — keine
Englisch→Deutsch-Novel-Engine mit universeller Fassade.

Verbindliche Leitplanken:

1. **Keine feste Sprachrichtung.** Ausgangs- und Zielsprache werden pro
   Übersetzungsauftrag (Projekt) festgelegt und zur Laufzeit in jeden
   Prompt, jeden Guard und jede Identität (Resume/TM) einbezogen.
2. **Sprachregeln sind Profildaten, keine Kernlogik.** Grammatik, Anrede,
   Dialogzeichen, Tokensätze und Stilkonventionen einer Sprache leben in
   einem Sprachprofil. Der Kern kennt keine `match`-Kaskaden über
   Sprach-Enums.
3. **Domänenprofile sind optional.** Literarische Übersetzung (Bible,
   Curator, Charakter-Roster, POV-Carry, Style-Refine) ist ein optionales
   Profil über einem schlanken generischen Kern, nicht dessen Voraussetzung.
4. **Dynamische Prompt-Komposition ohne Extra-LLM-Call.** Prompts werden
   kontrolliert aus Vorlagen + Sprachprofil + Auftragsdaten zusammengesetzt
   (Ist-Zustand bestätigt: reine String-Konkatenation, kein LLM pro Chunk
   zur Prompt-Erzeugung). Weitere LLM-Aufrufe nur mit nachgewiesenem Nutzen.
5. **Bestehende Pipeline bleibt.** `Volume → Chapter → Chunk`, Ordered
   Commit, Resume-Hash, Snapshot-Arc, AIMD, Watchdog — Stabilisierung statt
   Umbau. Größere Architekturänderungen nur mit konkretem, belegtem Nutzen.
6. **Ehrlichkeit über Abdeckung.** Nicht unterstützte Sprache/Schrift wird
   transparent gemeldet (Fallback sichtbar), statt still auf EN/JP zurückzufallen.
7. **UI/Export/`refine/`/Cleanup bleiben außerhalb** dieses Plans, soweit
   sie die Pipeline-Garantien (§3) nicht berühren.

Prioritäten (Auftrag §5): Phase 0 Ist-Stand (dieses Dokument) → Phase 1
Universalität+Stabilität → Phase 2 belegte Verschlankung → Phase 3
sprachübergreifende Qualität + Freeze. Jede Maßnahme: **MUST** (blockiert
Universalität/Korrektheit), **SHOULD** (Risiko/Qualität), **COULD** (Nutzen
ohne Blockade). Großes explizit Geparktes: §10.

## 2. Verifizierter Ist-Stand der Pipeline

Tatsächliche Stage-Reihenfolge (BESTÄTIGT, `flow.rs`/`pipeline.rs`):

```
Pro Volume : Volume-Bibel (best-effort, No-op <2 Kapitel) → optionaler Prepass (Flag, Default aus)
Pro Kapitel: Chunking → Resume-Scan (Hash-verifiziert) → Presync (nur bei Restarbeit)
             → Snapshot (Arc, 1×/Kapitel) → Worker
Pro Chunk  : Translation (TM-Exact-Replay / fuzzy nur Referenz) → Guard (mechanisch)
             → Pool: 1× Repair (Span oder Volldraft)  |  Seriell: Reviewer-Loop
             → Ordered Commit (kontiguous, atomar, NeedsReview+Sidecar statt Blockade)
Danach     : Post-Passes (Curator-Join → Coherence [Default aus] → Style-Refine alle 6 Kap. → Curator-Spawn)
Export     : kein Pipeline-Schritt (On-demand)
```

Ausführungsmodi (BESTÄTIGT): `guard-fallback` = paralleler Pool (Default,
kein LLM-Reviewer, 1 Repair); `always`/`selective` = seriell mit
Reviewer-Loop (≤`max_attempts`, Default 2) + optionalem Lookahead.
Beide teilen `attempt.rs`-Helfer, divergieren aber in POV-Carry,
Echo-Strip und Repair-vs-Reviewer (Details §5.D) — der Code markiert die
Angleichung selbst als offenen Schritt B/C (`attempt.rs:377-380`).

Was es **wirklich** gibt (entgegen älterer Doku-Vorstellungen):

- **Source-Erkennung existiert** (`SourceLanguage::detect`, lokale
  Skript-Heuristik, am Import angewandt) — aber nur für JP/KO/ZH/DE/EN;
  Thai als Quelle ist **nicht erkennbar**, andere lateinische Sprachen
  fallen auf EN, Skriptloses auf Auto→JP (`settings.rs:301-363`, Scout C).
- **Zielsprache pro Projekt** vorhanden (`Project.target_language`), aber
  das Enum ist geschlossen (nur TH/EN/DE) und Thai im UI nicht mehr wählbar.
- **Prompt-Komposition**: statische System-Kerne mit `{LANG}`/`{RULES}`-
  Slots + 3 statische Sprach-Packs (TH/EN/DE) + angehängte Source-Note für
  Nicht-JP (`entity.rs:46-152`, `language.rs:31-135`).
- **TM**: Exact-Key ist sprach-/modell-/kontextgebunden (vorbildlich);
  Fuzzy-`suggest()` dagegen **ohne** Sprach-/Modell-/Prompt-Bindung.
- **Guard** ist rein mechanisch-lokal (bestätigt); die sog.
  Semantic-Findings laufen **heuristisch-lokal**, kein LLM (Welle 2a hat
  SystemOne entfernt; `configuration.md` behauptet Gegenteil, s. §5.A).
- **Resume**: `ChunkResumeKey` bindet nur Index, Modell-ID, STYLE-FP
  (Rohdatei), Zielsprache (`markers.rs:77-82` — selbst verifiziert).

## 3. Die acht verbindlichen Kern-Garantien

Aus `docs/pipeline.md:223-246`, per Testsuche verifiziert (Scout D; alle
Tests existieren auf `main@7eccea5`, nur Testnamen in der Doku teils
ungenau — Doku-Drift, kein Garantie-Verlust):

| # | Garantie | Erzwingender Test (Ist) | Ort |
|---|---|---|---|
| 1 | **Order** — kontiguierliches Flush inkl. Resume-Mittel-Löcher; Dispatch `workers+2` | `streaming_flush_skips_clean_committed_middle_hole`, `parallel_m2_dispatch_bound_never_holds_n_tasks` | `pipeline/tests.rs:3553,7804`; `commit.rs:239` |
| 2 | **Atomicity** — jeder Persistenz-Write temp→flush→rename; Kill-mid-Write hinterlässt Altstand | `append_leaves_old_or_new_never_torn` | `workspace/io/translation/io.rs:407` |
| 3 | **Resume honesty** — nur Hash-/Modell-/Style-/Sprach-gleiche, review-saubere Chunks skippen | `audit_hash_verified_skips_only_hash_equal_clean_chunks` | `pipeline/tests.rs:8928` |
| 4 | **Chunk shape** — kurze Kapitel splitten nie; ≤6-Absatz-/breakfreie Kapitel bleiben ganz | `short_chapter_never_splits` u. a. (4) | `context/chunk/tests.rs:335-375` |
| 5 | **Bible freshness** — 40-Zeilen-Cap, stale Quelle baut nur geändertes Kapitel, Failed-Reduce behält stale Bible | 4 Tests | `volume_bible.rs:585-776` |
| 6 | **Presync budget** — ≤2 Tool-Runden + Prefilter (Testnamen in Doku historisch) | `phase3_metadata_turn_capped_at_two_rounds`, `phase3_stopword_prefilter_needs_repeat_or_speech_verb` | `pipeline/tests.rs:6644,6660,6729` |
| 7 | **Cache layout** — statischer STYLE+Bible-Präfix im System; TM-Feedback-Retries umgehen Exact+Fuzzy | `style_block_wraps_complete_style_up_front`, `tm_hit_skips_call_and_feedback_bypasses_cache` u. a. | `scope.rs:186,198`; `translator.rs:896,1029` |
| 8 | **Repair locality** — Span-Splice lässt Rest byte-identisch; Selective-Bypass nur Score 0 + leere Findings | `splice_paragraph_replaces_only_target_paragraph` u. a. | `pipeline/tests.rs:6484,6887,6899` |

Keine dieser Garantien darf durch die Universalierung aufgeweicht werden;
jede Phase-1-Maßnahme muss die zugehörigen Tests unverändert grün halten
(bzw. mitziehen, wo sie Sprachannahmen pinnen — s. U16).

## 4. Audit: Sprach- und Domänenabhängigkeiten

44 Fundstellen klassifiziert (Scout B, vollständig): **2× Klasse 1**
(neutraler Kern), **22× Klasse 2** (muss dynamisch werden), **6× Klasse 3**
(optionales Profil ok), **14× Klasse 4** (unbeabsichtigte Spezialisierung).
Die 5 schwersten Blockierer (BESTÄTIGT, tlw. selbst verifiziert):

1. **P1 — DE bekommt einen EN-Auftrag** (`continuity.rs:260,413`):
   `English|German → build_translator_user_msg_english`, Tasktext
   „translate only SOURCE_JP into final **English** Markdown“. DE ist der
   Default-Zielpfad — aktive Falschsteuerung im Live-Pfad, kein Legacy.
   Analog: Coherence (`coherence.rs:74-78`), Synopsis/Titel
   (`synopsis.rs:34-36,86-88`), Prepass (`prepass.rs:103-105`) etikettieren
   DE als EN.
2. **D1+D2 — geschlossene Sprach-Enums** (`settings.rs:232-313`):
   `TargetLanguage{Thai,English,German}` (Default DE),
   `SourceLanguage{Auto,En,De,Zh,Ja,Ko}` mit `Auto.effective()=Japanese`.
   Jede neue Sprache = Serde-Migration + Compile-Kaskade an ~8
   Prompt-Dispatches (`lexicon/prompts/language.rs:52-135`, `entity.rs`,
   `scope.rs`) und 3 Audit-Matches (`guard/audit.rs:160-173,246-252`).
   Unaufgelöste Altprojekte laufen still als JP. (Selbst gelesen.)
3. **P4+G4 — JP als universeller Default in Prompts *und* Guards:**
   System-Kerne sagen „Japanese-to-{LANG} light-novel“ für **alle**
   Quellen; Nicht-JP wird nur per angehängter Cancel-Note korrigiert
   (`entity.rs:12,46,128-139`). Audit-Längen-/Residue-Checks nehmen
   JP-Zeichenzahl/Punktuation als universelle Basis (`audit.rs:111-123`,
   `rules.rs:107-145`) — für EN/DE-Quellen falsch kalibriert bzw. tot.
4. **C7 — Presync-Namenerkennung für DE-Quellen konzeptionell falsch**
   (`presync.rs:114-336`): EN-Klein-/Großschreib-Heuristik + EN-Noise-Liste.
   DE-Substantive sind großgeschrieben → Kandidaten-Flut, `Der/Die/Das`
   nicht in der Noise-Liste. Verwandte: `entity_candidates.rs` (Titel nur
   EN), `excerpt.rs` (C9).
5. **D3 — Source-Erkennung schließt Universalität aus** (`settings.rs:319-363`):
   FR/ES/IT/… → EN; Thai/Arabisch/Devanagari → Auto(=JP); Kanji-only-JP →
   mögliches ZH-Fehlurteil. Dazu: **Thai als Quelle gar nicht wählbar**
   (kein Enum-Wert).

Weitere belegte Klasse-2-Punkte (Auswahl, voll in §5 referenziert):
P2 TH-Template-Baum als Code-Branch statt Sprachdaten; P3/P10 verstreute
EN/DE-Sonderwege; G2/G3 Längen-Ratios + Skriptzählung als Code-Konstanten
(EN-Zählung ignoriert Nicht-ASCII); G6/G7 Dialog-Register nur DE/Sie-Du
bzw. nur `„“"`-Quotes; G8 `GERMAN_STOPWORDS`/EN-Residue als Universal-Fehlerbild;
C1 Token-Gewichte nur CJK=1.05/sonst 0.30 (Hangul/Thai/Arabisch systematisch
falsch); C2/C3 Satzende nur `。！？.…` + EN-Abkürzungen; C4–C6
POV-/Speech-/Location-Signale nur JP/EN; G10 Marker `<<SOURCE_JP>>` benennt
falsch. Klasse-3-Beispiele (korrekt isoliert, als Profile zu erhalten):
P9 Pack-Inhalte, G5 DE-Register, G11 DE-Morphologie. Klasse-4-Kosmetik:
G12 EN-Inflektions-Matching als Kern deklariert, D8 TH-Legacy-Strip im
generischen Pfad, T1/T3 Tests, die Prompt-Prosa bzw. Auto=JP bytegleich pinnen.

**Domänen-Audit (Scout C):** Novel-Elemente sind heute **harte**
Kernbestandteile ohne Ausschalter: CHARACTERS/GLOSSARY-Anlage beim Scaffold,
Translator-Schema mit Pflichtfeldern `pov`/`new_characters{jp_name,…}`,
POV-Carry, Break-Signale, Curator (kein Aus-Flag), Style-Refine alle 6
Kapitel. Lediglich Prepass (`prepass_extract`, Default aus), Coherence
(Default aus) und Style-Exemplars sind optional. Workspace-Layout ist
novel-hart: nur `Vol_<n>/raw/ch_<n>.md` wird entdeckt (`scan.rs:44,364-375`);
ein generischer Text funktioniert nur als Fake-Projekt in diesem Layout.
Erste Bruchstellen bei Doku/Artikel: Layout-Discovery → Schema-Zwang →
Prompt-Framing (`light-novel`, `character voices`) → Signale/`hard_split`
mitten im Wort bei Sprachen ohne Satzterminatoren (`chunk.rs:716-719`).

## 5. Konkrete Probleme und Risiken (mit Pfaden)

### A. Pipeline-Verträge & Doku-Konsistenz
- **architecture.md driftet**: falsche Stage-Reihenfolge (`:29-42`),
  falsche Hash-Bindung an Chunking-Params (`:65-67`), Telemetrie
  „Schema v3" statt Ist v4 (`telemetry.rs:28`) (Scout D, BESTÄTIGT).
- **configuration.md**: SystemOne-Abschnitt komplett überholt (in Welle 2a
  entfernt); Thai als wählbares Ziel suggeriert, ist aber Legacy-parsbar.
- **pipeline.md**: Presync-„45 s / ≤2 Runden“ beschreibt den Ist-Pfad
  falsch — aktiv ist Single-Shot-JSON mit `cfg.timeout()` (Default 120 s),
  explizit **kein** 45-s-Cap (selbst verifiziert,
  `presync_structured.rs:11-12,194`). Serialer Repair-Pfad wird im
  Diagramm als Pool-Pfad (`GD→RP→CM`) dargestellt; seriell gehen
  Guard-Findings in den Reviewer (Scout A §1). Zweiter Abort-Pfad
  (Pool-Dispatcher-Stall → `Aborted` mit **0** Retranslates,
  `flow.rs:1180-1192`) fehlt in der Doku.
- **AGENT.md §1**: „overlap tails“ existiert nicht; Vier-Stufen-Bild endet
  falsch beim Export (pipeline.md nennt das selbst, §1 nie korrigiert).

### B. Resume & Translation Memory
- **Resume-Identität zu schmal** (selbst verifiziert, `markers.rs:77-82,103-111`):
  gebunden: Index, exakter Slice-Text, Modell-ID (inkl. Provider-Label),
  STYLE-FP (Rohdatei), Zielsprache. **Nicht** gebunden: Source-Sprache,
  Effort, Prompt/Schema-Version, Bible, Glossar/Charaktere, Continuity,
  POV. (Bewusst nicht gebunden, korrekt: konfigurierte Chunk-Targets —
  realisierter Slice ersetzt sie; `Chunk.start`.) Risiko: nach
  Prompt-Umbau (Phase 1!) oder Kontextwechsel werden stale Chunks still
  übersprungen — Phase 1 **muss** U6 mitziehen, sonst wird die
  Universalierung durch Resume maskiert.
- **STYLE-FP-Divergenz**: Resume hasht die Rohdatei (`commit/hash.rs:19`),
  TM/Snapshot die transformierte Fassung (`snapshot.rs:89`,
  `style_refine.rs:15-34`). Eine Änderung kann Resume invalidieren, ohne
  TM zu invalidieren — oder umgekehrt. Mid-Chapter-Edit spaltet Hash-
  Stände **innerhalb** eines Kapitels (FP wird pro Chunk neu gelesen,
  `commit/hash.rs:27`).
- **TM-Exact ist vorbildlich** (Source+Target+Provider+Modell+Effort+
  Prompt-Version+Context-Version im Key, `translation_memory.rs:197-219`).
  **Fuzzy dagegen ungebunden**: Signatur nur `(source, context_version)`
  (`:485`, selbst verifiziert), Prompt-Version wird am Caller verworfen
  (`translator.rs:351`). Sprachwechsel ⇒ fremde Vorschläge als
  Referenz-Injektion (kein Replay, aber Bias). HYPOTHESE: Auto-Projekte
  kollidieren zusätzlich (`source_code(Auto)="ja"` fix, `:189`).
- **Q5-Messbarkeit** (präzisiert durch W4-llm, verifiziert): `suggest()`-
  Counter sind auslesbar — Run-Ende-Zeile `tm stats … fuzzy_queries=…`
  im `debug.log` (`agents/pipeline.rs`) plus `TmSuggestions`-Records auf
  dem Debug-Bus pro Query — aber nicht strukturiert persistiert, kein
  Reset/Version, und beide Wege hängen an `debug::enabled()` (Default an).
  Die 5%-Regel ist daher aus Logzeilen über Läufe aggregierbar; eine
  strukturierte Persistenz ist Komfort, keine Voraussetzung (U8 → SHOULD).

### C. Qualitätssicherung
- Ist-Ebenen (BESTÄTIGT): mechanischer Guard (deterministisch) →
  heuristisch-lokale „Semantic Candidates" → LLM-Reviewer nur seriell →
  Mensch via NeedsReview. Ein Guard-PASS ist **kein** semantisches Urteil;
  Doku/UI dürfen das nie vermischen (Ziel U15).
- Sprachspezifische QS-Regeln sind hart verdrahtet: DE-Register (Sie/Du)
  als eigenes Audit-Modul mit Global-Registrierung (`rules.rs:15-27`),
  `PersonaRegister::Du/Sie` im Workspace-Kern (`characters/match.rs`),
  Dialog-Spans nur `„“"`. Als DE-Profil korrekt, als Universalschranke falsch.
- **Semantic Reviewer im Pool**: mögliche Erweiterung (serialer Reviewer
  existiert), aber **keine** Vorentscheidung — Nutzen/Kosten erst messen
  (OQ3). Pool-Default bleibt bis dahin Guard+Repair.

### D. Serial- vs. Parallelpfad (BESTÄTIGT, Scout A §5)
Divergenzen bei gleichen Eingaben: Pool ohne POV-Carry (`pool.rs:341`)
und ohne Echo-Strip auf dem Clean-Pfad (`pool.rs:428,633` nur Salvage);
seriell POV-Carry + Echo-Strip immer (`worker.rs:518-532`), Continuity-
Tail frisch von Platte vs. Pool-Dispatcher-Kette. Angleichung = R4 Stufe
B/C (bekannt, code-seitig markiert). Leitlinie dieses Plans: Pfade
erhalten, Verträge benennen, Verbesserungen zuerst im Pool (Default),
keine Zusammenlegung ohne belegte Regressionstests.

### E. Fehlerbehandlung & Budgets (BESTÄTIGT, Scout A §6)
20 Budget-Mechanismen inventarisiert; Komposition seriell worst-case ≈
(1+Kapitel-Retranslates) × `max_attempts` × Transport (429 ≥10 Sends +
bis 12 Infra-Holds) × Failover-Faktor + Reviewer-Loop **pro** Attempt.
Drei belegte Lücken: (1) **kein globales Call-/Kostenbudget** oberhalb der
Ebenen; (2) **Metadata-Hold-Loop ohne Zähler-Limit** im Pool-Commit
(`commit.rs:118-156`, Watchdog wird per `ping()` ruhig gehalten — Stop ist
der einzige Ausstieg); (3) **Dispatcher-Stall umgeht das
Retranslate-Budget** (0 statt ≤2, Run-Halt). Bestätigte Chunks bleiben in
allen Pfaden geschützt (Ordered Commit + Resume-Honesty, §3).

### F. Tests & Messung
- Faktische Abdeckung: **JP→DE dominant, JP→TH breit (Legacy-Live-Ziel),
  1× EN→DE-Bench**. Arabisch/RTL: **0 Fixtures**. KYR/KO/VI nur als
  Guard-Negativ-fixtures. Keine TH-**Quelle** (Scout D, gezählt).
- **Ein Test ist auf clean HEAD rot**: `resume_uses_the_projects_language_not_the_current_preference`
  panikt („no reactor running“, `app/screens/translation.rs:251`) —
  selbst im Baum gefunden, von W4-tests auf `7eccea5` reproduziert,
  vorbestehend. Ausgerechnet der sprachbezogene Resume-Test. → U12.
- Curator-Wirkverzug: Delta von Kapitel N wirkt auf Prompts erst ab
  Snapshot von N+2 (`flow.rs:1097,1315,1345`; Input = Kapitelstart-
  Snapshot von N ohne N-Discoveries) — struktureller Kontext-Verzug.

## 6. Priorisierter Phasenplan

### Phase 0 — Ist-Stand (abgeschlossen mit diesem Dokument)
Verifiziert: Stage-Karte (§2), 8 Garantien an Tests gebunden (§3),
Sprach-/Domänen-Audit (§4), Problemfelder (§5). Kein Code geändert.

### Phase 1 — Universalität & Stabilität herstellen

| ID | Maßnahme (Dateien) | Pri | Grund / Risiko | Fertig-Kriterium |
|---|---|---|---|---|
| U12 | Roten Sprach-Test fixen (`app/screens/translation.rs`, Test in `tests_e2e`→`tests_e2e/recovery.rs` nach W4) | MUST | Resume-Steuerung per Projektsprache ist Kern der Universalität; rot = keine Vertrauensbasis. Klein. | Test + volle Suite grün |
| U1 | Sprach-Identität als Daten: BCP-47-artige Codes statt geschlossener Enums; Serde-Migration (`th/en/de`, `auto`) mit Altprojekt-Kompatibilität (`model/settings.rs`, `model/config.rs`, `model/project.rs`, alle Matches) | MUST | D1/D2 sind die Universalitäts-Schranke. Risiko: verstreute Matches (§4.2) — schrittweise pro Dispatch-Stelle. | Neue Sprache `fr` als Ziel ohne Kern-Codeänderung lauffähig (Profil-Fallback sichtbar); Altconfigs laden; Tests |
| U3 | **Ein** Sprachprofil-Mechanismus (Registry/Profildaten: Label, Code, Pack-Texte, Längen-Ratios, Skriptklassen, Register-Daten, Quotes, Terminatoren) ersetzt exhaustive Matches (`lexicon/prompts/*`, `guard/audit.rs`, `attempt.rs`-Labels, `translator.rs`-Framing) | MUST | P3/G1/G2: heute Compile-Kaskade pro Sprache. Risiko mittel (viele Stellen), durch Snapshot-Tests je Profil beherrschbar. | Profil = 1 Ort; fehlendes Profil ⇒ expliziter Hinweis statt Compile-Fehler; DE/EN/TH-Outputs bytegleich zu vorher (Snapshot-Tests) |
| U2 | Ein datengetriebener User-Message-Renderer (M10 zu Ende): TH/EN-Codebäume → Profil-Template; **P1-Fix** (DE bekommt korrekten Tasktext), P5–P7 mitziehen (`continuity.rs`, `coherence.rs`, `synopsis.rs`, `prepass.rs`) | MUST | §4.1: Default-Pfad lügt über die Zielsprache. Risiko klein-mittel (Prompt-Textänderungen → KV-Cache/Snapshots). | Kein Prompt nennt falsche Zielsprache (Test je Profil); EN/TH unverändert oder begründet geändert |
| U4 | Sprachneutrale System-Kerne: „Japanese-to-{LANG} light-novel“ → Auftragsdaten (Quelle/Ziel/Domäne interpoliert); JP-Regeln ins JP-Quellprofil; Source-Note aus Kern entfernt oder als Profiltext (`entity.rs`, `scope.rs`, Reviewer/Prepass analog) | MUST | P4: Kern widerspricht der Note; JP ist Default, nicht Profil. | EN→DE-Prompt ohne JP-Kernwiderspruch (Inhaltstest je Quellprofil); JP→DE Snapshot unverändert-beabsichtigt |
| U5 | Auto-Semantik ehrlich machen: Import-Detection persistiert konkrete Sprache; `Auto` läuft nicht still als JP (Meldung/Blockade oder explizites „unbekannt/generisch“-Profil — OQ1); `detect()` um TH + weitere Schriften (AR/Hebr/Deva je nach OQ9) | MUST | D2/D3 falsch klassifizieren lautlos. Risiko klein (Import + Projekt-Load), Altprojekte: Legacy-Marker statt stilles JP. | Kein Projekt läuft unbeabsichtigt als JP; Detect-Tests je Skript |
| U6 | Resume-Identität vervollständigen: `ChunkResumeKey` + Source-Sprache + Effort + Prompt/Schema-Version (Profil-Version aus U3); STYLE-FP auf **eine** Quelle (transformierte Fassung) vereinheitlichen (`markers.rs`, `commit/hash.rs`, `snapshot.rs`) | MUST | §5.B: sonst maskiert Resume die Universalierung; FP-Divergenz pfadabhängig. Bewusst **nicht** hashen: Bible/Glossar/Continuity/POV (Kosten/Invalidierungs-Flut — begründet in OQ5 mitdokumentieren). | Sprachwechsel/Promptwechsel invalidiert exakt Betroffenes; FP-Konsistenztest; Garantie #3 grün |
| U7 | TM-Fuzzy sprachbinden: `suggest()` mit Source/Target/Modell/Prompt-Version filtern wie Exact; Auto über effektive Sprache statt Fix-`ja` (`translation_memory.rs:485`, `translator.rs:351`) | MUST | §5.B: Fremdvorschläge bei Sprachwechsel. Risiko klein (Signatur + Filter). | Sprachwechsel ⇒ 0 Fremdvorschläge (Test) |
| U8 | Q5-Aggregation: suggest-Counter aus den Run-End-Logzeilen (`tm stats … fuzzy_queries/fuzzy_candidates`, `agents/pipeline.rs`) über 2–3 echte Läufe aggregieren; optional strukturierte Persistenz/Anzeige (`translation_memory/types.rs`) | SHOULD | Messung ist aus Logzeilen möglich (W4-llm verifiziert), strukturierte Persistenz ist Komfort. Erst aggregieren, dann Q5. | Hit-Quote je Sprache aus Logzeilen belegt; Q5-Entscheid (OQ6) treffbar |
| U9 | Presync-/Entity-Namenerkennung profilbasiert je Quellsprache (`presync.rs:114-336`, `entity_candidates.rs`, `excerpt.rs`): DE-Substantiv-Problem gelöst, Noise-/Titel-Listen als Profildaten | MUST | C7: für DE-Quellen wertlos bis schädlich (Kandidaten-Flut). | DE-Quelle ohne Flut (Fixture-Test); EN/JP-Verhalten unverändert |
| U10 | Chunking-Skriptprofile: Satzterminatoren/Schließer/Quotes als Profildaten (inkl. `„“‚‘«»`), Token-Gewichte je Skriptklasse (TH/Hangul/AR ≠ 0.30), No-Space-Fallback ohne Wort-Mittelschnitt (Unicode-Segment-Grenzen), POV-/Speech-/Location-Signale je Quellprofil (`chunk.rs`, `tokenize.rs`, `signals.rs`, `continuity.rs`) | MUST | C1–C6 + Scout C #5–#8: TH/CJK/KO heute falsch gewichtet/geschnitten. | Fixture-Tests je Skript (Split-Verhalten, keine Wortbrüche) |
| U11 | Doku-Wahrheit herstellen: architecture.md (Reihenfolge, Hash, Telemetrie-v4), configuration.md (SystemOne raus, TH-Legacy markieren), pipeline.md (Presync-Ist, Serial-Repair-Darstellung, Dispatcher-Stall-Pfad), AGENT.md §1 (Overlap-Tails/4-Stufen korrigieren) | MUST | §5.A. Nach W4-Merge ausführen (Zeilenanker stabil). | Null bekannte Code↔Doku-Widersprüche im Kern-Scope (Re-Scout D) |
| U15 | QS-Ebenen typisiert ausweisen: Finding-Typ (mechanisch/heu­ristisch-semantisch/LLM-semantisch) in Telemetrie + Banner-Sprache; „Guard PASS ≠ semantisch korrekt“ in Doku/UI | SHOULD | §5.C: Fehldeutung des Guards ist ein Marketing-/Vertrauensrisiko nach außen. | Telemetrie-Feld + Doku konsistent |
| U18 | STYLE.md-mid-volume-Politik festlegen + umsetzen (OQ5): z. B. Wirksamkeit ab nächstem Volume **oder** Kapitel-Schnitt mit explizitem Hinweis; FP-Konsistenz aus U6 vorausgesetzt | SHOULD | Heute: Mid-Chapter-Spaltung + Divergenz (§5.B). | Dokumentierte Semantik + Test |
| U16 | Fehlervertrags-Glättung: Metadata-Hold-Loop mit Limit; Stall-Ort-unabhängiges Retranslate-Budget; optionale globale Call-Decke (`commit.rs:118-156`, `flow.rs:880-891,1180-1192`) | SHOULD | §5.E Lücken 1–3. Verhaltensaenderung → Tests je Pfad Pflicht. | Budget-Tabelle in pipeline.md; keine unbegrenzte Schleife |
| U17 | Curator-Wirkung ab N+1: Input mit N-Discoveries statt Kapitelstart-Snapshot (`flow.rs:1315,1345`, `curator.rs`) | SHOULD | §5.F Kontext-Verzug. Berührt Snapshot-Vertrag — nur mit Äquivalenztests. | Delta von N im Prompt von N+1 (Test) |
| U13 | **Literary-Profil** als Option: Bible/Curator/Style-Refine/Roster/POV-Carry/Break-Signale bündeln; generischer Modus ohne Schema-Zwang (`pov`/`new_characters` optional bzw. generische Metadaten), Roster-Dateien im Generic-Modus nicht angelegt/gefordert (`structured.rs:391-434`, `flow.rs`, `scaffold.rs`) | SHOULD | §4 Domänen-Audit: Novel ist heute Pflicht. Nach U2/U4 (Prompt-Profil) kleiner. | Generischer Doku-E2E gegen Mock-LLM ohne erfundene Charaktere |
| U14 | Layout generalisieren **oder** als Konvention festschreiben (OQ4): freie Dokumentnamen/Ordner entdecken *oder* `Vol_NN/ch_NNN` als dokumentierte Projekt-Konvention mit Import-Pfad | SHOULD | Scout C #1: Discovery ist die erste generische Bruchstelle. | Entscheid dokumentiert; generischer Text ohne Fake-Namen lesbar (falls generalisiert) |
| U19 | `detect()` weitere Schriften/Konfidenz (AR/Hebr/Deva/TH) | COULD | Nach U5/OQ9. | Detect-Tests |
| U20 | Register als Profildaten über DE hinaus (FR tu/vous, ES tú/usted) | COULD | G5/G6: T/V ist universelles Konzept, Wortlisten nicht. Erst mit U3-Profilen sinnvoll. | Profil-Test je Sprache |
| U21 | Mojibake-/Alien-Glyph-Schutz profilbasiert ausweiten | COULD | G9: DE-only heute; Abdeckungslücke, kein Fehlverhalten. | — |

### Phase 2 — Kontrolliert verschlanken (nur Belegtes, keine Semantik-Mischung)

| ID | Maßnahme | Pri | Bezug |
|---|---|---|---|
| S1 | flow.rs strukturell gliedern (volume/chapter) — läuft als W4-arbeit; nach Merge nur Verifikation (kein Verhaltensdiff) | MUST(Verif.) | M7 |
| S2 | tests_e2e-Split (W4 fertig, Branch `w4-tests`) — nach Merge bestätigen | MUST(Verif.) | 47 Tests, Anzahl gleich |
| S3 | TM-/Models-Splits hinter Fassaden (W4-llm läuft) | MUST(Verif.) | Pfade stabil halten |
| S4 | R9.2 Serial-Tail in-memory — **nur** bei bewiesener Backfill-Äquivalenz (W4-agents läuft mit dieser Auflage; bei STOPP: Design-Report → eigene Folgeentscheidung) | SHOULD | Garantie #1/#3 unberührt |
| S5 | Belegte Doppelarbeit: Telemetry-Replay 1×/Volume statt/Kapitel, Bible-Doppelread, Presync-Ist-Pfad (Single-Shot) als einziger dokumentierter Default | SHOULD | pipeline.md „leaner“ (§5.A) |
| S6 | R4 Stufe B/C Executor-Angleichung (POV-Carry/Echo-Strip) — **nur** mit belastbaren Regressionstests und eigenem Go (OQ8); sonst geparkt (§10) | COULD | §5.D |
| S7 | Lexicon-Seeding-Vereinheitlichung (3 Pässe → 1) | COULD | Owner-Entscheid OQ7, Qualitätsrisiko frühe Kapitel |

### Phase 3 — Qualität, Abschluss, Freeze

| ID | Maßnahme | Pri | Fertig-Kriterium |
|---|---|---|---|
| Q1 | Sprachübergreifender Regressionstestkorpus: JP→DE, JP→TH (Legacy), EN→DE, DE→EN, TH→EN (Quelle!), je nach OQ9 weitere (z. B. FR→EN, ZH→EN); Eigenschaften: CJK ohne Leerzeichen, kurze/lange Texte, Dialog/Ambiguität, Markup-Erhalt, Eigennamen/Terminologie, RTL nur falls OQ9 AR/HE einschließt. Technische Tests (deterministisch) getrennt von menschlicher QS-Stichprobe; LLM-Judge nie alleinige Ground Truth | MUST | Korpus läuft in CI-Gates; je Paar mind. Chunk-/Guard-/Resume-Fälle |
| Q2 | Alle 8 Pinned Guarantees (§3) erneut verifiziert inkl. neuer U-Tests; volle Suite + Clippy + Release grün | MUST | Garantien-Tabelle ohne „fehlt“ |
| Q3 | Doku=Ist-Abgleich (Re-Scout wie Phase 0) für pipeline.md, architecture.md, configuration.md, AGENT.md §1/§3 | MUST | Null Drift im Kern-Scope |
| Q4 | Freeze: Plan-Status „umgesetzt“, Restliste (COULD/Geparktes) explizit weitergeführt; Release-Politik unverändert (CI nur bei Releases) | MUST | Tag/Release nach bestehender Pipeline |

## 7. Abhängigkeiten und Reihenfolge

```
U12 (sofort, unabhängig)
U1 ──► U3 ──► U2, U20        (Enum→Daten→Profil→Renderer)
U1 ──► U7, U5 ──► U9, U10    (Sprachidentität vor Heuristiken)
U3/U4 ──► U13                (Prompt-Profil vor Domänen-Profil)
U6 ──► U18                   (Fingerprint-Wahrheit vor STYLE-Politik)
U8 ──► Q5-Entscheid (OQ6)    (Messen vor Löschen/Indexieren)
W4-Merge ──► U11, Zeilenanker aller Doku-Fixes
Phase 1 (U1–U11) ──► Phase 2 (S5–S7) ──► Phase 3 (Q1–Q4)
U16/U17 parallelisierbar zu U1–U10 (disjunkte Dateien: commit.rs/flow.rs-Curator)
```

Empfohlene Reihenfolge Phase 1: U12 → U1 → U3 → U2 → U4 → U6 → U7 →
U5/U9/U10 (profilbasierte Heuristiken) → U8 → U11 → (U13/U14 nach OQ) →
U15/U16/U17/U18. Jede Stufe eigener Commit-Strang mit vollen Gates.

## 8. Akzeptanzkriterien

Pro Maßnahme stehen die Fertig-Kriterien in §6. Die **Abnahme der
universellen Engine** (Phase 3) gilt als erbracht, wenn alle Punkte aus
Auftrag §6 erfüllt sind — hier als prüfbare Matrix:

| # | Kriterium | Nachweis |
|---|---|---|
| 1 | Keine fest verdrahtete EN→DE-Richtung im Kern | grep-Audit: keine EN/DE-Literale in Dispatches außerhalb von Profilen (Re-Scout B) |
| 2 | Source/Target pro Auftrag festgelegt | Projekt-Config zeigt beide; Lauf nutzt sie (U1) |
| 3 | Prompts/Regeln dynamisch aus Sprachprofil | Profilwechsel ändert Prompt nachweislich (Snapshot-Tests, U2/U3/U4) |
| 4 | Neue Sprachpaare ohne Kern-Änderung | Beweis-Sprachpaar (OQ9, z. B. FR) läuft nur mit neuem Profil (U1–U3) |
| 5 | Nicht unterstützte Funktionen transparent | Fallback/Warnung sichtbar statt still (U3/U5) |
| 6 | Allgemeine Texte ohne Novel-Profil | Generic-E2E (U13/U14) |
| 7 | Literarisch bleibt optionales Profil | Bestandspfade JP→DE unverändert grün (§3) |
| 8 | Resume/TM respektieren Sprach-/Kontextidentität | U6/U7-Tests inkl. Sprachwechsel |
| 9 | Tests über mehrere Paare/Schriften | Q1-Korpus |
| 10 | Alle 8 Garantien erhalten | Q2-Tabelle |

## 9. Offene Architekturentscheidungen

| ID | Entscheidung | Optionen / Empfehlung | Blocker für |
|---|---|---|---|
| OQ1 | `Auto`-Semantik | (a) unbeabsichtigt-JP abschaffen: Import persistiert immer konkret, Unresolved blockiert mit Meldung; (b) explizites Profil „unbekannt/generisch“; (c) JP nur für Projekte mit Legacy-Marker. **Empfehlung: (a)+(c)** — Lauf liest nie still JP. | U5 |
| OQ2 | Profil-Mechanismus | Code-Registry (kompiliert, typsicher) vs. eingebettete Daten (TOML/JSON) vs. Verzeichnis je Sprache (extern erweiterbar). **Empfehlung: Code-Registry als Datenstrukturen** (ein Ort, Serde-stabil), extern später. | U3 |
| OQ3 | Semantic Reviewer im Pool | Erst Nutzen/Kosten messen (Stichprobe mit Reviewer auf Pool-Output, 2–3 Läufe), dann entscheiden. Keine Vorab-Implementierung. | Phase 3 (optional) |
| OQ4 | Workspace-Layout | `Vol_NN/ch_NNN` als dokumentierte Konvention behalten (Import materialisiert weiterhin) vs. generische Discovery (freie Pfade). **Empfehlung: Konvention behalten + Discovery toleranter machen** (Ordner ohne Nummer als Kapitel auffindbar). | U14 |
| OQ5 | STYLE.md mid-volume + Resume-Bindungen | Wirksamkeit ab nächstem Volume vs. pro Kapitel mit Hinweis; Bible/Glossary/Continuity/POV bewusst **nicht** im Resume-Key (begründet: Invalidierungs-Flut) vs. teilweise binden. **Empfehlung: Kapitel-scharf mit Hinweis, Kontextfelder ungebunden dokumentieren.** | U6/U18 |
| OQ6 | Q5 TM-Fuzzy | Löschen (−130…−250 LOC) vs. indexieren (Kosten bleiben) — **erst nach U8-Messung** (5%-Regel). | Phase 2/3 |
| OQ7 | Lexicon-Seeding (3 Pässe) | Prepass aus vorhandenen Digests seeden statt eigenem LLM-Pass; Qualitätsrisiko frühe Kapitel — Owner-Go nötig. | S7 |
| OQ8 | R4 Stufe B/C (Executor-Angleichung) | Zeitpunkt/Nutzen nach Phase 1 neu bewerten; nur mit Regressionstests. | S6 |
| OQ9 | Phase-1-Abnahme-Sprachen | Beweis-Set vorschlagen: DE/EN/TH (Bestand) **+ FR als erste neue Zielsprache**; AR/RTL erst mit Detect+Profil (U5/U19) und unterstütztem Modell. Owner wählt nach Modell-Support. | U1/U5/Q1 |

## 10. Bewusst zurückgestellte Erweiterungen

- Multi-Chapter-Rolling-Pool über den Ist-Stand hinaus; Multi-Span-Repair
  (>1 Paragraph je Turn) — kein belegter Bedarf, hohes Risiko.
- NMT-/NER-Backends als Ersatz für LLM-Stufen — NER allenfalls als
  Presync-Heuristik-Ergänzung nach U9, nicht als Architekturwechsel.
- Semantic Reviewer als Pflicht im Pool (siehe OQ3 — erst messen).
- EPUB Path-B-Ablösung (Owner-Entscheid 2026-12-16: behalten, Ablöseregel später).
- R4 Stufe B/C ohne Regressionstest-Netz (S6 bleibt COULD).
- app/ui-Großsplits (Welle 5) und Web-UI — außerhalb des Pipeline-Freeze,
  außer wo Garantien berührt sind (U12 ist eine solche Ausnahme).

## 11. Abschluss-Qualitätskriterien (Freeze)

Technisch (alle grün, sonst kein Freeze):
`cargo test --all-targets --locked`, `cargo clippy --all-targets --locked -- -D warnings`,
`cargo build --release --locked` — auf `main` nach Phase-2-Merge.

Sprachübergreifend (Q1/Q2):
- Korpus-Paare laufen deterministisch (Mock/Provider-freie Tests) **und**
  eine menschliche QS-Stichprobe je Paar (Lesbarkeit, Terminologie,
  Format-Erhalt) ist dokumentiert — LLM-Judge-Urteile zählen nur als
  Zusatzsignal, nie als alleinige Ground Truth.
- Jede der 8 Garantien (§3) hat mindestens einen grünen, benannten Test;
  die Tabelle in §3 wird in `docs/pipeline.md` synchron gehalten.
- Doku-Gleichstand: pipeline.md/architecture.md/configuration.md/AGENT.md
  beschreiben den Code ohne bekannten Widerspruch (Re-Scout D, Q3).

**Freeze-Record (2026-12-17, `main` nach Q4):**

- Technisch: `cargo test --all-targets --locked` (1836 Lib-Tests + E2E/Binaries),
  `cargo clippy --all-targets --locked -- -D warnings`,
  `cargo build --release --locked` — alle grün auf `main` nach Phase-2-Merge (S5) und
  Q1/Q3-Integration.
- Q2: Alle 8 Garantien (§3) haben grüne, benannte Erzwingungs-Tests (einzeln
  gegengefahren, u. a. `streaming_flush_skips_clean_committed_middle_hole`,
  `append_leaves_old_or_new_never_torn`,
  `audit_hash_verified_skips_only_hash_equal_clean_chunks`, `volume_bible`-Gruppe 10/10).
- Q1: Deterministischer Korpus über 6 Paare (JP→DE, JP→TH, JP→FR, EN→DE, DE→EN,
  TH→EN), je Chunk/Guard/Resume, 18 Fälle in `src/tests_e2e/corpus.rs`.
- Menschliche QS-Stichprobe je Paar (Lesbarkeit/Terminologie/Format mit echten
  Läufen): **OFFEN** — Owner-Aufgabe, kein CI-Ersatz. Paare: JP→DE, JP→TH, JP→FR,
  EN→DE, DE→EN, TH→EN.
- Q3: Doku-Gleichstand hergestellt (pipeline/architecture/configuration/AGENT §1+§3
  gegen Code geprüft, u. a. flow-Split-Pfade, Resume-Bindung, Leaner-Ist,
  Registry/Codes-als-Daten).
- Phase 2: S5 umgesetzt (Telemetry-Replay 1×/Volume per Äquivalenz-Pin-Test als
  bereits korrekt verifiziert; Bible-Doppelread im Snapshot-Load behoben;
  Single-Shot-Presync war bereits einziger Default). S6 (R4 B/C) und S7
  (Seeding-Vereinheitlichung) **geparkt** — Evidenz: kein Dual-Path-Testnetz
  (S6, §10-Sperre, OQ8-Owner-Go fehlt) bzw. „3→1“ als Zielbild falsch,
  Default-Ersparnis 0 Calls/Volume, Früh-Kapitel-Risiko (S7, OQ7-Owner-Go fehlt).

**Restliste (nach dem Freeze offen):**

1. Menschliche QS-Stichprobe je Korpus-Paar (s. o.).
2. S6-Unpark: OQ8-Owner-Go + Charakterisierungstests (serial vs. pool, gleiche
   Mocks); kleinste Scheibe danach: Echo-Strip auf Pool-Clean-Pfad oder POV-Carry
   über den Dispatcher, je einzeln.
3. S7-Unpark: OQ7-Owner-Go + Qualitätsmessung Kapitel 1–3; kleinste sichere
   Scheibe ohne OQ7: Covered-Check nach `ensure_new_project_seed` wiederholen
   (`presync.rs:586`).
4. `markers.rs:96` Doc-Kommentar nennt `effective()` — Caller nutzen
   `resolve_for_text` (nur Kommentar, kein Verhalten).
5. Optional: Fresh-Replay-Oracle `observe_volume_history` (seit S5 nur noch
   Test-Oracle) löschen; Bible-Threading in Presync/Metadata-Turns nur mit
   eigenem Scope-Entscheid.

---

*Erstellt 2026-12-17 aus dem verifizierten Code-Stand `main@7eccea5`.
Umsetzung 2026-12-17 abgeschlossen (Freeze-Record §11).*
