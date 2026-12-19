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
> **Fortschreibung 2 (2026-12-19):** Stand `main` @ `01fb8e0`. P0 und P4
> sind vollständig erledigt, P1 in U1–U5 plus B1/S1/E1/E2/S4 und der
> DOCX-Scheibe teilweise, P2-Minimalcut erledigt, P3.1–P3.3 erledigt
> (§0 belegt jede Scheibe mit Merge-Commit); offen/vertagt ist nur, was
> §4–§9 ausdrücklich als offen oder vertagt mit Grund führt.
> Test-Beleg Fortschreibung 2: `cargo test --all-targets --locked` =
> 1916 passed, EXIT=0 (Lib 1905 passed/5 ignored + `main` 1 +
> `m9_fuzz_markers` 2 + `m9_paths` 8). Die U6-Fortschreibung führte
> `main` @ `8e48c4c` mit 1886 passed (Lib 1875/5 ignored).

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

## 0. Erledigt-Stand (Fortschreibung 2, 2026-12-19; U6-Basis mitgeführt)

Alle Merge-Referenzen per `git log` gegengeprüft (existiert, Titel passt);
Testnamen aus den Merge-Diffs bzw. dem Gesamtlauf. Reihenfolge
chronologisch nach Merge.

| Scheibe | Merge | Beleg |
|---|---|---|
| Fundament: `GOAL.md` + diese `PLAN.md` (P0–P5) angelegt | `5a175ec` | `GOAL.md` (89 Z.) + `docs/plan/PLAN.md` (401 Z.) |
| P4 ops-Rückbau: `ops/` (Python/systemd) gelöscht, `src/llm/failover_state.rs` gelöscht, WebUI-Rotation/Watchdog-Konsumenten entfernt, −1752 Zeilen | `612d52b` | Sub-Commits `987fafd`, `7645100`, `47537d4`; Rust-Fassade `src/ops.rs` bleibt bewusst (§7); Lockfile-`kill(pid,0)`-Selbstheilung existierte bereits (`src/lockfile.rs:131`) |
| U1 Profil-Gates: Pool-Speaker profilgetrieben (`resolve_pool_speaker`), Scannerless-Set = `!has_dedicated`, toter DE-Starter-Branch gelöscht | `011aee6` | Tests `scannerless_set_matches_dedicated_registry`, `pool_speaker_gate_is_register_driven_fr_flags_tu_and_en_resolves_none`; `20398a3` (`german_starter_terms()` war immer leer) |
| P0 Härtung: Seed-Killswitch + Prepass-Attempt-Budget (2), Scanner-Window-Cap 20 mit `windows_deferred`, Volume-Sample (3 Kapitel), Done-Cache-Cap 8192, Doku-Korrekturen | `1fdd5dc` | Sub-Commits `428d32f` (S1), `8b7f549` (S2–S4), `76680e9` (S5); Tests in §3 je Unterpunkt |
| U3 MorphologyKind: `MorphologyKind::{Exact,German}` als Profilfeld; rules/repair/risk profilgelesen; DE byte-identisch | `3c1bf7a` | Tests `registry_morphology_kind_is_german_only_for_de`, `non_german_morphology_skips_stem_derivation`, `preferred_non_german_exact_morphology_requires_exact_substring` |
| U2 TargetLanguage-Zyklus: `TargetLanguage::ALL` de→en→fr→ja→zh→ko→th, `cycled(forward)` beidseitig verdrahtet | `b07d750` | Test `target_language_cycle_walks_dedicated_languages_both_ways`; TH-Ausschluss war Alt-UI-Entscheidung (`90c43f4`), ohne funktionalen Grund (Kommentar in `settings.rs`) |
| U5 Export-Labels: `ExportLabels`-Profilfeld; DE→Band/Klappentext/Inhalt, FR→Tome/Résumé/Sommaire, EN/generisch Fallback byte-identisch | `630551b` | Tests `registry_export_labels_come_from_profiles_with_generic_fallback`, `french_book_head_uses_french_profile_labels_and_lang`, `generic_language_falls_back_to_default_labels_without_crashing` |
| U4 WebUI-Parität: WebUI-`LANGUAGES` = 7 dedizierte | `8e48c4c` | Nebenfund gefixt: Rust-`legacy_code` kannte `french` nicht (Parse-Bug) → `french→fr`; Tests `code_canonicalizes_and_maps_legacy_forms`, `code_serde_round_trips_short_form_and_legacy_input` (erweitert) |
| S4 WebUI-`_project_lang` Zwei-Defaults: kein Block/korrupt = `de`, valider Block ohne Sprach-Key = `Thai` | `4beab3e` | `web_ui/components/fs.py` (`_project_lang`, Docstring mit Rust-Ankern: `data_block.rs`, `scaffold.rs`, `settings.rs`) |
| B1 Phase-B `ScannerKind`-Profilfeld: `entity_scan`/`window_scan` profilgetrieben; `has_dedicated` bleibt wegen Prompt-Pack-Semantik; `scan_generic`-Script-Dispatch bleibt | `0f4107f` | `ScannerKind` in `model/language.rs`; Dispatch in `agents/context/entity_scan.rs`, Eligibility in `presync_structured/window_scan.rs` (Stichprobe Fortschreibung 2) |
| S1 Thai-Legacy-Cleanup script-getrieben: `profile.script == ScriptClass::Thai` statt `TargetLanguage::Thai`-Literal | `d601efa` | `agents/pipeline/attempt.rs`, `style_refine.rs` |
| E1 NeedsReview typisiert (`needs_review_chapters`-Feld statt String-Contains-Gate) + E2 `localize_plain` via `MorphologyKind` | `9011e8b` | `export/book.rs`, `export/epub/render.rs`, `epub/transform/patch/inline.rs`; Gegenprobe: `contains("NeedsReview")`-Gate in Prod = 0 (Rest = Test-Asserts auf den Meldungstext) |
| P3.1 Writer/Bus/Monitor-Tests mit injizierbarem Snapshot-Intervall | `5f07dc8` | `src/debug/writer.rs`, `src/debug/monitor.rs` |
| DOCX `w:lang` auf allen Text-Runs (EPUB unberührt) | `30b53aa` | `src/export/docx.rs` (`<w:lang w:val="…"/>` je Text-Run) |
| P3.2 Scheduler/Deadline-Tests (Semaphore/Registry, Zero-Timeout) | `021aef8` | `llm/client/rate_limit.rs`, `llm/client/client_set.rs` |
| P2 DomainProfile-Minimalcut: `DomainProfile::{Literary,Generic}`, Legacy-Bool wird gelesen (fehlend = Literary), Prompt-/Gate-Parität bewiesen | `3c1bf10` | Tests `gates_match_legacy_bool_parametrized`, `project_meta_legacy_bool_true_reads_literary`, `project_meta_legacy_bool_false_reads_generic`, `project_meta_missing_field_reads_literary`; Gegenprobe: `literary_profile` in Prod nur noch Serde-Alias/Kommentare, Bool-Fälle nur in Legacy-Tests (`workspace/io/scaffold.rs`) |
| P3.3 Export-Gather DE/FR/generisch + FR-Target-E2E + ZH/KO-Source-Fixtures; E2E-Tests auf `DomainProfile`-API gefixt | `d19787e` + `4815cc3` | `src/tests_e2e/pipeline.rs`, `src/llm/providers/mock.rs` |
| P3.2b try_lock-Fix: std-Deadline-Mutex, Gate-Bump überlebt Contention, deterministischer Test | `01fb8e0` | `llm/client/rate_limit.rs` |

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

**Stand nach Fortschreibung 2 (`01fb8e0`):** P0 (§3) und P4 (§7) sind
vollständig erledigt; P1 (§4) ist in U1–U5 plus B1/S1/E1/E2/S4 und der
DOCX-Scheibe teilweise erledigt; P2-Minimalcut ist erledigt (§5, nur der
UI-Setter ist offen); P3.1–P3.3 sind erledigt (§6). Die Begründung
oben bleibt als Rationale der ursprünglichen Reihenfolge stehen; die
operative Folge für das Verbleibende steht in §9.

## 3. P0 — Stabilität / Resume-Härtung ✅ erledigt (Merge `1fdd5dc`)

Erledigt in den Sub-Scheiben S1–S5 (`428d32f`, `8b7f549`, `76680e9`);
Details je Unterpunkt. Zwei Punkte wurden in abgewandelter Form umgesetzt
(P0.3: Sample statt Per-Chapter-Routing; P0.4: Cap statt Pruning) — die
Abweichung ist unten festgehalten, nicht stillschweigend.

### P0.1 Seed-Prepass-Bypass schließen (Q2 / R-1) ✅

- **Umsetzung (S1 `428d32f`):** `ensure_new_project_seed` prüft jetzt den
  Killswitch (`structured_presync_enabled`, vom Caller übergeben) und
  teilt sich das `prepass_attempts`-Budget (`PREPASS_MAX_ATTEMPTS = 2`,
  `flow/volume.rs`); der Attempt wird vor dem LLM-Call gezählt.
  Dokumentierte Abweichung im Code: past the ceiling stoppt der Seed
  auch bei leerem Roster (die Scanner-Kette füllt kapitelweise auf).
- **Test:** `failing_seed_stops_at_prepass_attempt_ceiling`
  (`agents/pipeline/tests.rs`, `prepass_attempts == 2`).

### P0.2 Window-only-Gesamtcap (Q3 / R-2) ✅

- **Umsetzung (S2 in `8b7f549`):** `SCANNER_CHAPTER_MAX_WINDOWS = 20`
  (`presync_structured/scanner.rs`); der Window-only-Kapitelpfad übergibt
  jetzt `Some(cap)` statt `None`, Überschuss zählt als `windows_deferred`
  und re-entert beim nächsten Presync via Done-Cache. Der überzeichnende
  Kommentar in `scanner.rs` ist auf den tatsächlichen Geltungsbereich
  korrigiert.
- **Test:** `scanner_chapter_window_cap_defers_surplus_windows`.

### P0.3 Volume-Branch-Entscheidung härten (Q5 / R-4) ✅ (Entscheidung getroffen)

- **Umsetzung (S3 in `8b7f549`):** Die Branch-Entscheidung sampled die
  ersten bis zu 3 Kapitel — Window-only nur, wenn alle sampled Kapitel
  scannerlos sind; Mixed-Script-Volumes fallen in den Union-Pfad (dessen
  Fenster-Extraktion ohnehin für alle Kapitel läuft). Kein Per-Chapter-
  Routing; die Entscheidung ist im Code-Kommentar festgezurrt.
- **Test:** `scanner_mixed_sample_takes_union_branch_not_window_only`.

### P0.4 `window_scan_done`-Pruning (Q6 / R-3) ✅ (als Cap umgesetzt)

- **Umsetzung (S4 in `8b7f549`):** statt explizitem Edit/Delete-Pruning
  ein Gesamtcap: `add_window_scan_done` (`workspace/domain/volume.rs`)
  hält maximal 8192 Hashes pro Volumen, älteste (Vec-Front, Kapitel in
  Map-Reihenfolge) fallen zuerst raus. Stale Einträge altern damit durch
  Cap-Druck heraus statt beim Persist des editierten Kapitels; die
  Korrektheit bleibt hash-gated (Fallout ist nur Re-Extraktion).
- **Test:** `window_scan_done_capped_newest_remain`.

### P0.5 G7-Label korrigieren (Q4 / R-5, kosmetisch) ✅

- **Umsetzung (S5 `76680e9`):** Log-Label auf das tatsächliche Outcome
  (uncovered/idle) korrigiert; keine Verhaltensänderung.

### P0.6 `repair_model`-Doc-Mismatch (R-9 / Q14) ✅

- **Umsetzung (S5 `76680e9`):** Entscheidung „Dead-by-Design" —
  Doc-Kommentar in `model/models.rs` auf das tatsächliche Verhalten
  korrigiert (expliziter `repair`-Slot, sonst Reviewer; kein
  Translator-Fallback).

### P0.7 Stale `docs/pipeline.md` korrigieren (G8 / 120 s, R-8) ✅

- **Umsetzung (S5 `76680e9`):** `docs/pipeline.md` auf den Ist-Zustand
  korrigiert (Scanner-Kette statt entfernter G8-Single-Shot,
  Request-Timeout-Default 180 s); nur Doku, keine Code-Änderung.

## 4. P1 — Universalisierung (Cat-4-Abbau, Audit §10) — teilweise erledigt

Erledigt in U1–U5 (s. §0): Registry-Scannerless-Set (U1), Pool-Speaker
(U1), DE-Morphologie als Profilfeld (U3), TargetLanguage-Zyklus in beiden
Richtungen (U2), WebUI-Zielsprachenliste (U4), Export-Labels (U5).
Fortschreibung 2 ergänzt: Phase-B `ScannerKind` (B1), Thai-Legacy-
Cleanup script-getrieben (S1), NeedsReview typisiert + `localize_plain`
über `MorphologyKind` (E1/E2), DOCX-`w:lang`, WebUI-`_project_lang`-
Zwei-Defaults (S4). Verhaltensgleichheit für die engagierten Sprachen
(`th, en, de, fr, ja, zh, ko`) ist je Scheibe per Test belegt. Was offen
bleibt, steht in P1.1/P1.2 explizit als vertagt mit Grund; JP-Naming
(P1.3) ist vertagt — kein Rename-Wave.

### P1.1 Geschlossene Scanner-Liste aus der Registry ableiten — teilweise erledigt

- **Anker:** Audit §10 Cat 4 [VERIFIED] — Scanner-Subtag-Menge war literal
  geschlossen (`ja|zh|ko|th|de|en|fr`, `window_scan.rs:55-61`);
  `entity_scan.rs:42-51` dispatched pro Subtag mit generischem Fallback;
  engagierte Liste der Registry unter `language.rs:1010-1021` (Audit §10
  Cat 2).
- **Erledigt (U1, Merge `011aee6`):** `is_scannerless_code` =
  `!profile_for(code).has_dedicated` statt zweiter Literal-Liste;
  Mengen-Gleichheit mit der früheren Siebener-Liste per Test
  `scannerless_set_matches_dedicated_registry` (inkl. Regionalvarianten
  `de-DE` und scannerloser Codes ru/ar/es/und).
- **Erledigt Phase B (B1, Merge `0f4107f`):** `ScannerKind` ist
  Profilfeld (`model/language.rs`); der Dispatch in
  `agents/context/entity_scan.rs` und die Eligibility in
  `presync_structured/window_scan.rs` sind profilgetrieben
  (dedizierte Kinds + `Generic{uppercase_harvest}`-Fallback).
  `has_dedicated` bleibt wegen der Prompt-Pack-Semantik bestehen
  (`agents/lexicon/prompts/language.rs`); der Script-Dispatch im
  `scan_generic`-Fallback bleibt unverändert. Ein neuer dedizierter
  Scanner braucht Algorithmus + Profil-Eintrag; algorithmische
  Scanner bleiben Beschleuniger ohne Gate-Funktion (GOAL.md Axiom 3).
- **Phase-B-Reste verworfen:** `has_dedicated` streichen /
  `TITLE_BASES` ins Profil (`agents/lexicon/entity_candidates.rs`,
  weiterhin Code-Konstanten) / `PresyncProfile`-Umbau — verworfen
  (Semantik/Layer/Byte-Freeze); erst nach B1-Bewertung neu
  entscheiden, nichts davon ist offen angelegt.

### P1.2 Harte Target-/Sprach-Branches in Profile/Daten überführen — teilweise erledigt

- **Anker:** Audit §10 Cat 4 [VERIFIED/SCOUT]; Profilfelder existierten
  bereits (`language.rs:224-300`, Audit §10 Cat 2).
- **Erledigt:**
  - **DE-Morphologie (U3, `3c1bf7a`):** `MorphologyKind::{Exact,German}`
    als Profilfeld (`model/language.rs`), nur DE = `German`; gelesen in
    `guard/audit/rules.rs` (`rendering_present`), `agents/pipeline/
    repair.rs` (`assess`) und `risk.rs` statt `TargetLanguage::German`-
    Vergleichen. Tests: `registry_morphology_kind_is_german_only_for_de`,
    `non_german_morphology_skips_stem_derivation`,
    `preferred_non_german_exact_morphology_requires_exact_substring`.
    DE-Verhalten byte-identisch; `Exact` = bisheriger Else-Pfad.
  - **Deutsches Pool-Register (U1, `011aee6`):** `pool.rs` löst den
    Speaker über `resolve_pool_speaker` profilgetrieben
    (`profile.register`), statt `== TargetLanguage::German`. Test:
    `pool_speaker_gate_is_register_driven_fr_flags_tu_and_en_resolves_none`.
  - **`TargetLanguage::cycled` (U2, `b07d750`):** `TargetLanguage::ALL`
    in fester Reihenfolge de→en→fr→ja→zh→ko→th (exakt die
    dedizierten Profile), `cycled(forward)` beidseitig verdrahtet
    (Overlay-State + beide Richtungen im TUI). TH-Ausschluss war eine
    Alt-UI-Entscheidung (`90c43f4`, DE/EN-only), ohne funktionalen
    Grund — im Code-Kommentar (`settings.rs`) belegt. Tests:
    `target_language_cycle_walks_dedicated_languages_both_ways`,
    E2E in `tests_e2e/settings_ui.rs`.
  - **Export-Labels (U5, `630551b`):** `ExportLabels`-Profilfeld;
    DE→Band/Klappentext/Inhalt, FR→Tome/Résumé/Sommaire, JA/ZH/KO/TH
    eigene Wörter, EN und generisch über `DEFAULT_EXPORT_LABELS`
    byte-identisch zum früheren Else-Zweig. Genutzt in
    `export/book.rs` (Titel/Synopsis) und `export/epub/xhtml.rs`
    (Inhalts-Titel). Tests:
    `registry_export_labels_come_from_profiles_with_generic_fallback`,
    `french_book_head_uses_french_profile_labels_and_lang`,
    `generic_language_falls_back_to_default_labels_without_crashing`.
  - **WebUI-Zielsprachen (U4, `8e48c4c`):** `web_ui/views/settings.py`
    `LANGUAGES` = die 7 dedizierten Sprachen in `ALL`-Reihenfolge
    (Legacy-Langformen) plus `LANGUAGE_CODES`/`_stored_language` zum
    Lesen der Rust-Kurzcodes. Nebenfund: Rust-`legacy_code` kannte
    `french` nicht (die WebUI schrieb es, Rust konnte es nicht parsen)
    — mitgefixt (`french→fr`), Tests
    `code_canonicalizes_and_maps_legacy_forms` und
    `code_serde_round_trips_short_form_and_legacy_input` erweitert.
  - **Thai-Legacy-Cleanup script-getrieben (S1, `d601efa`):** Die
    Thai-Sanitization in `agents/pipeline/attempt.rs` und
    `style_refine.rs` gatet jetzt auf
    `profile.script == ScriptClass::Thai` (Profilfeld) statt auf das
    `TargetLanguage::Thai`-Literal.
  - **NeedsReview typisiert + `localize_plain` (E1/E2, `9011e8b`):**
    `needs_review_chapters`-Feld am Export-Ergebnis statt des
    String-Contains-Gates auf Warnstrings (`export/book.rs`,
    `export/epub/render.rs`); `localize_plain` liest die
    DE-Lokalisierung (Quote/Dash) jetzt über `MorphologyKind`
    (`epub/transform/patch/inline.rs`) statt `lang == "de"`.
  - **DOCX `w:lang` (DOCX-Scheibe, `30b53aa`):** Alle Text-Runs im
    DOCX-Export tragen die Buchsprache via `<w:lang w:val="…"/>`
    (`export/docx.rs`); der EPUB-Pfad bleibt unberührt.
  - **WebUI-`_project_lang` Zwei-Defaults (S4, `4beab3e`):**
    `web_ui/components/fs.py` spiegelt jetzt die Rust-Semantik — kein
    Block/korrupt = `de`, valider Block ohne Sprach-Key = `Thai`
    (zwei verschiedene Defaults, im Docstring mit Rust-Ankern belegt;
    Anzeige-Default, kein Auswahl-Gate).
- **Offen / vertagt (ehrlicher Rest — mit Grund, nichts gestrichen):**
  - **characters/glossary-Render-Lokalisierung: vertagt (L).**
    `workspace/domain/characters/render.rs:95` verzweigt weiterhin auf
    `== German`; eine Lokalisierung ist Aufwandsgröße L und berührt
    die Byte-Stabilität des KV-Cache — nur den DE-Branch herauszulösen
    würde die DE-Bytes brechen. Erst als geschlossene Scheibe mit
    Paritäts-Beleg angehen.
  - **Seed-/Style-Daten (`workspace/io/scaffold.rs`): legitim
    sprachspezifisch, kein Fix.** TH-Titelprefix und
    `render_style_body_german` bleiben Profildaten im Effekt; nur bei
    Bedarf an FR/JA-Templates als Profil-Daten nachziehen. Erledigt
    darin bleibt nur der tote DE-Starter-Terms-Branch (`20398a3`).
  - **UI-Kataloge (App-Sprache): vertagt.** `agents/language/ui/
    {en,de,th}.json` weiterhin nur drei Kataloge, `th.json` leer
    (EN-Fallback) — das ist Content-Arbeit, kein Code-Gate. Davon
    unberührt: die Zielsprachen-Auswahl (U2/U4, S4 unten).
  - **Morphologien weiterer Sprachen: vertagt bzw. begründet
    `Exact`.** Profilfeld existiert (U3), nur DE = `German`, alle
    übrigen Profile `Exact` (Stichprobe `model/language.rs`).
    EN-Morphologie erst mit FP-Evidenz aus echten Läufen; FR bleibt
    `Exact` (Gewinn klein/Risiko), JA/ZH/KO/TH bleiben `Exact`
    (fachlich korrekt).
- **Verifikation (Rest-Scheiben):** je Berührungspunkt Positive-Tests
  für die betroffene Sprache *und* ein generischer-Code-Test
  (neutrales Verhalten, kein Fehlabbruch); Export-Gather-Fälle
  DE/FR/generisch sind mit P3.3 erledigt (§6).

### P1.3 JP-Naming nur bei Berührung — vertagt (opportunistisch, nur Schicht (c))

- **Anker (historisch):** Audit §10 Cat 4 (Ende), §13 R-10 [INFERENCE] —
  `source_jp` (Watchdog), `jp_name`/`jp_term` (Curator) in einer
  mehrsprachigen Pipeline; Konfusions-, kein Funktionsrisiko.
- **Vertagt mit Grund (Fortschreibung 2): kein eigener Rename.** Ein
  Rename berührt die Persistenz-JSON-Keys dieser Felder und würde
  Prompt-Hashes invalidieren (Resume/TM) — deshalb wird nur
  Schicht (c) opportunistisch bei Berührung angefasst, kein Rename-
  Wave. Wird ein Berührungspunkt in P0/P1/P2 angefasst, Naming im
  selben Diff sprachneutral benennen.
- **Dateien:** je Berührung (Watchdog/Curator-Felder).
- **Verifikation:** Verhaltensneutrale Umbenennung — Bestandstests
  grün, keine Persistenz-/Marker-Brüche (`AGENT.md` §2.1: `honya`-Tags
  und Runtime-Pfade bleiben unangetastet).
- **Abhängigkeit:** keine; opportunistisch. Stand Fortschreibung 2:
  `jp_name`/`jp_term`/`source_jp` weiterhin breit vorhanden (z. B.
  `agents/context/prepass.rs`, `agents/guard/audit.rs`) — kein Rename
  erfolgt, nichts gestrichen.

## 5. P2 — Domain Profiles — Minimalcut ✅ erledigt (Merge `3c1bf10`), UI-Setter offen

- **Status (P2-Minimalcut, Merge `3c1bf10`):** Enum
  `DomainProfile::{Literary, Generic}` (`src/model/language.rs`)
  statt `literary_profile: bool` — Persistenz als `domain`-String,
  Legacy-Bool wird gelesen (`true` → Literary, `false` → Generic),
  fehlend = Literary; Generic = Literary-minus-Gates wie bisher,
  kein Policy-Bündel. Prompt-/Gate-Parität per Test bewiesen
  (`gates_match_legacy_bool_parametrized`, s. Verifikation unten).
  TUI/WebUI-Domain-Auswahl (UI-Setter) ist eine Folgescheibe (§9)
  und wurde in dieser Scheibe bewusst nicht gebaut.
- **Anker (historisch, vor dem Minimalcut):** Audit §10 Cat 3
  [SCOUT-RECONSTRUCTED] — einziger Domänen-Schalter war
  `literary_profile: bool` (PROJECT.md, Legacy-Default `true`,
  `scaffold.rs:20-45,161-177`; gelesen in `pipeline.rs:325-332`); er
  gatete Bible (`flow/volume.rs:42-46`), Prepass (`:120`),
  Coherence/POV (`flow/chapter.rs:681-706`) und Scanner-Prompt-
  Varianten (`scanner.rs:469,679`). Die Prompt-Komposition kannte
  bereits `domain_for(literary_profile)`
  (`lexicon/prompts/language.rs:54`).
- **Zielbild (im Minimalcut erreicht, ohne Policy-Bündel):**
  Erweiterbares Domain-Profil-Konzept (Typ + Profile
  `literary`/`generic` mit identischem Verhalten) — kleinster Schnitt
  zuerst: neuer Typ (Enum) an genau den Bool-Gate-Stellen,
  Legacy-Bool in PROJECT.md bleibt parsebar (Migrationsmuster wie
  bei `LanguageCode`, `language.rs:69-169`).
- **Dateien:** `workspace/io/scaffold.rs` (Persistenz),
  `agents/pipeline.rs` (`literary_profile()`-Zugriff),
  `lexicon/prompts/language.rs` (`domain_for`),
  Gate-Stellen `flow/{volume,chapter}.rs`, `scanner.rs`;
  Konsumenten `guard/reviewer.rs`, `runtime/translator.rs`
  (nur falls Signaturen den Typ durchreichen müssen).
- **Verifikation (erledigt):** (a) Legacy-PROJECT.md-Round-trip-Tests
  (`project_meta_legacy_bool_true_reads_literary`,
  `project_meta_legacy_bool_false_reads_generic`,
  `project_meta_missing_field_reads_literary`,
  `domain_string_round_trips_literary_and_generic`), (b)
  Verhaltensparität per `gates_match_legacy_bool_parametrized`
  (Prompt-/Gate-Parität), (c) Gesamtlauf grün (Zahlen im Kopf).
- **Abhängigkeit / Rest:** Minimalcut ist ohne Policy-Bündel gelandet;
  offen ist nur der UI-Setter (TUI/WebUI-Domain-Auswahl) als
  Folgescheibe (§9). Bei Berührung der Prompt-Komposition P1.2
  einplanen.

## 6. P3 — Testexpansion (Audit §11) — teilweise erledigt (P3.1–P3.3 ✅, P3.4-Standard bleibt)

- **Status Fortschreibung 2:** P3.1, P3.2 (+ Nachfix P3.2b) und P3.3
  sind mit den in §0 geführten Merges erledigt und abgehakt; offen
  bleibt nur der Bench-Vergleichsstandard P3.4 als Dauerregel für
  Scheiben mit Laufzeit-/Kostenwirkung.

### P3.1 Debug-Bus- und Theme-Tests ✅ erledigt (Merge `5f07dc8`)

- **Anker (historisch):** Audit §11 Gaps [SCOUT] — keine dedizierten
  Testdateien für `debug/{bus,writer,monitor}` und `theme/quantize`
  (Inline-Bestand [UNVERIFIED] — zuerst inventarisieren). `ops/doctor`
  entfällt nach dem P4-Rückbau (§7, erledigt).
- **Erledigt (`5f07dc8`):** Writer-Loop-, Bus-Drop- und
  Monitor-Finish-Tests mit injizierbarem Snapshot-Intervall
  (`src/debug/writer.rs`, `src/debug/monitor.rs`); Rotation/Drop-
  Verhalten des Bus (5-MiB-Dateigrenze, `try_send`-Drop, Audit §12)
  per Test gepinnt. Der Theme-Anteil war bereits inline getestet
  (`src/theme/quantize.rs`; Inventar-Stichprobe Fortschreibung 2) —
  die Scheibe schloss die Debug-Lücke, kein Theme-Umbau nötig.
- **Verifikation:** Neue Tests laufen im Gesamtlauf im Kopf
  (`cargo test --all-targets --locked` grün auf `01fb8e0`).

### P3.2 ProviderScheduler-Kantenfälle + DeadlineClient-Stream ✅ erledigt (Merges `021aef8` + `01fb8e0`)

- **Anker (historisch):** Audit §11 Gaps [UNVERIFIED] — ProviderScheduler-
  Notation (Starvation) und DeadlineClient-Stream-Ausnahme ohne
  Tiefen-Tests. Standorte: `llm/client/rate_limit.rs:48`
  (`ProviderScheduler`), `llm/client/client_set.rs:42`
  (`DeadlineClient`; Replay-Tests als Ausgangspunkt).
- **Erledigt (`021aef8`):** Scheduler-Semaphore/Registry- und
  Deadline-Zero-Timeout-Tests (`llm/client/rate_limit.rs`,
  `llm/client/client_set.rs`) — deterministische Kantenfälle statt
  Starvation-Notation. **Nachfix P3.2b (`01fb8e0`):** std-Deadline-
  Mutex statt `try_lock`-Pfad; der Gate-Bump überlebt Contention,
  deterministischer Test (`llm/client/rate_limit.rs`).
- **Verifikation:** Deterministische Scheduler-/Deadline-Tests;
  Gesamtlauf im Kopf grün auf `01fb8e0`.

### P3.3 Mehrsprachige E2E-Fixtures ✅ erledigt (Merges `d19787e` + `4815cc3`)

- **Erledigt (`d19787e`):** Export-Gather DE/FR/generisch, FR-Target-E2E
  und ZH/KO-Source-Fixtures (`src/tests_e2e/pipeline.rs`,
  `src/llm/providers/mock.rs`) — (a) Scanner-Sprache über die
  ZH/KO-Sources, generischer Code auf der Export-Seite über den
  generischen Gather-Fall. (c) Die generic-Domäne ist über die
  `DomainProfile::Generic`-E2E in `tests_e2e/pipeline.rs` abgedeckt
  (Gesamtlauf grün). **API-Fix (`4815cc3`):** E2E-Tests auf die
  `DomainProfile`-API nach dem P2/P3.3-Merge gezogen.
- **Anker (historisch):** Audit §11 [SCOUT] — E2E über Mock-Clients/
  Temp-Workspaces (`tests_e2e/`); Export-Gather war Thai-only
  (+1 EN-Metadata), Zielsprachen jenseits DE/EN/TH ohne E2E-Beleg.
- **Dateien:** `src/tests_e2e/` (pipeline/export_epub), Fixture-Texte
  synthetisch (keine echten Buchtexte/Keys im Repo, `AGENT.md` §2.4).
- **Verifikation:** E2E läuft mit Mock-Clients ohne echte Keys; Beleg
  ist der Gesamtlauf im Kopf (`cargo test --all-targets --locked`
  grün auf `01fb8e0`).
- **Abhängigkeit:** (b) nach P0.3 (erledigt), (c) nach P2 (Minimalcut
  erledigt, §5), Export-Fälle nach P1.2-Export-Scheibe (erledigt).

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
- **Verifikation:** Jede künftige Scheibe mit Laufzeit-/Kostenwirkung
  trägt Baseline + Vergleichs-Zahlen im Report; Scheiben ohne
  Wirkungspfade nennen den Zähler-Beleg (z. B. Call-Caps) statt Zeiten.
- **Abhängigkeit:** Standard gilt weiter; in den P0-Merge-Diffs
  (`1fdd5dc`) liegen keine Bench-Artefakte vor — für Rest-Scheiben
  beachten.

## 7. P4 — ops-Rückbau ✅ erledigt (Merge `612d52b`)

- **Umfang umgesetzt:** Repo-Root-`ops/` (Python-Ops-Helfer
  `model_rotator.py`/`health_watchdog.py` + systemd-Units + README,
  6 Dateien/1338 Zeilen, `987fafd`), `src/llm/failover_state.rs`
  (68 Zeilen) und die WebUI-Rotation/Watchdog-Konsumenten (`7645100`),
  Doku-Sweep (`47537d4`). Netto −1752 Zeilen (27 Dateien, +32/−1752);
  Engine, CLI, TUI, Web-UI und Headless verhaltensgleich.
- **Explizite Entscheidung (kein stiller Scope-Schnitt):** Die
  Rust-Fassade `src/ops.rs` + `src/ops/{doctor,update,
  install_launcher}.rs` bleibt als CLI-Oberfläche bestehen; gefallen
  ist nur die Python/systemd-Oberfläche. `WEB_FILES`↔`web_ui/`-Parität
  (`AGENT.md` §3, M4) gewahrt.
- **Lockfile:** Die `kill(pid,0)`-Selbstheilung existierte bereits vor
  P4 (`src/lockfile.rs:131`) — keine P4-Änderung, hier nur vermerkt.
- **Gegenproben (U6 verifiziert):** `ops/` im Repo-Root existiert nicht;
  Grep `failover_state` in `src/` + `web_ui/` = 0 Treffer;
  `ops/`-Referenzen in `src/`, `web_ui/` und den aktiven Docs = 0 außer
  den legitimen `src/ops/`-Pfaden. Übrige Erwähnungen stehen nur in der
  Historie (CHANGELOG, Audit, Root-`PLAN.md`, diese Datei).

## 8. P5 — Später / außerhalb des Scopes

- **Automation/Schedule-Feature für beide UIs** — eigenes Design,
  separates Feature (GOAL.md Nicht-Ziel). Auslöser: explizite
  Produktentscheidung nach P4 (inzwischen erledigt, §7).
- **Release/CHANGELOG für den Gesamtstand `01fb8e0`** — separater
  Schritt (Version/CHANGELOG) direkt im Anschluss an diese
  Fortschreibung; nicht Teil dieser Doku-Scheibe und in keiner der
  hier geführten Scheiben enthalten.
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

## 9. Reihenfolge im Überblick (Stand Fortschreibung 2, `01fb8e0`)

1. **P1-Reste — vertagt, je mit Grund in §4:** EN-Morphologie erst mit
   FP-Evidenz aus echten Läufen (FR/JA/ZH/KO/TH bleiben begründet bei
   `Exact`); characters/glossary-Render-Lokalisierung (L;
   Byte-Stabilität/KV-Cache); Scaffold-Daten ohne Fix (legitim
   sprachspezifisch); UI-Kataloge als Content-Arbeit; P1.3 JP-Naming
   nur Schicht (c) opportunistisch (Persistenz-JSON-Keys +
   Prompt-Hash-Invalidierung). Phase-B-Reste (`has_dedicated`
   streichen / `TITLE_BASES` ins Profil / `PresyncProfile`-Umbau) sind
   verworfen und werden erst nach B1-Bewertung neu entschieden.
2. **P2-UI-Setter** (TUI/WebUI-Domain-Auswahl) als Folgescheibe nach
   dem Minimalcut (§5). **P3.4:** Der Bench-Vergleichsstandard bleibt
   für Scheiben mit Laufzeit-/Kostenwirkung verbindlich (§6).
3. **Release/CHANGELOG** für den Gesamtstand `01fb8e0` als separater
   Schritt direkt im Anschluss — nicht Teil dieser Fortschreibung.

Jede Scheibe endet mit dem Gate aus `AGENT.md` §5
(`cargo test --all-targets --locked`, Clippy `-D warnings`,
Release-Build) plus ihrem P-spezifischen Verifikationsnachweis oben.
