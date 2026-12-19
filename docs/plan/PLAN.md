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
> **Fortschreibung U6 (2026-12-19):** Stand `main` @ `8e48c4c`. P0 und P4
> sind vollständig erledigt, P1 in den Scheiben U1–U5 teilweise (§0 belegt
> jede Scheibe mit Merge-Commit + Tests); offen ist nur, was §4–§8
> ausdrücklich als offen führt. Test-Beleg der U6-Scheibe:
> `cargo test --all-targets --locked` = 1886 passed, EXIT=0 (Lib
> 1875 passed/5 ignored + `main` 1 + `m9_fuzz_markers` 2 + `m9_paths` 8).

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

## 0. Erledigt-Stand (U6-Fortschreibung, 2026-12-19)

Alle Merge-Referenzen per `git log` gegengeprüft (existiert, Titel passt);
Testnamen aus den Merge-Diffs. Reihenfolge chronologisch nach Merge.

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

**Stand nach U6:** P0 (§3) und P4 (§7) sind vollständig erledigt; P1 (§4)
ist in U1–U5 teilweise erledigt — der ehrliche Rest steht dort explizit.
Die Begründung oben bleibt als Rationale der ursprünglichen Reihenfolge
stehen; die operative Folge für das Verbleibende steht in §9.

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
Verhaltensgleichheit für die engagierten Sprachen (`th, en, de, fr, ja,
zh, ko`) ist je Scheibe per Test belegt. Was offen bleibt, steht in
P1.1/P1.2 explizit; JP-Naming wird nur bei Berührung angefasst (P1.3) —
kein Rename-Wave.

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
- **Offen — Phase B `ScannerKind` (in U1 explizit aufgeschoben):** kein
  `ScannerKind`-Profilfeld (Grep in `src/` = 0 Treffer); der Dispatch in
  `agents/context/entity_scan.rs:40-51` bleibt ein Literal-`match` auf
  `primary_subtag()` mit pro-Sprach-Algorithmen (`scan_jp/zh/ko/th/de`,
  Latin-Titel für fr/en, generischer Fallback). Ein neuer dedizierter
  Scanner braucht weiterhin einen Algorithmus + eine Dispatch-Zeile;
  nur die Eligibility (window-scan) kommt aus der Registry. Zielbild
  unverändert: Scanner-Eligibility aus `profile_for` ableiten,
  algorithmische Scanner bleiben Beschleuniger ohne Gate-Funktion
  (GOAL.md Axiom 3) — der Dispatch selbst wird profilgesteuert erst in
  Phase B.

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
- **Offen (ehrlicher Rest — nichts davon ist in U1–U5 angefasst):**
  - **Thai-Sanitization hart:** `agents/pipeline/attempt.rs:241,260`
    (`TargetLanguage::Thai` + `contains_thai_script`),
    `style_refine.rs:17`.
  - **DE-Branch in der Charakter-Darstellung:**
    `workspace/domain/characters/render.rs:95` (`== German`).
  - **Seed-/Style-Daten (`workspace/io/scaffold.rs`):** TH-Titelprefix
    (`:93`), `render_style_body_german` (`:455,:482`). Erledigt darin
    nur der tote DE-Starter-Terms-Branch (`20398a3`:
    `german_starter_terms()` war immer leer; TH/DE-Template-Bodies
    unberührt).
  - **Export-Reste:** Test-only-`gather()` in `export/book.rs:90` hart
    auf Thai verdrahtet (Produktivpfad `gather_for_language` ist
    parametrisiert); DE Quote/Dash in `localize_plain` hart
    `lang == "de"` (`epub/transform/patch/inline.rs:105`, Test
    `localize_plain_only_localizes_german`); **NeedsReview-
    Warnstring-Kopplung (R-7) weiterhin offen:**
    `export/epub/render.rs:105-119` filtert per `contains("NeedsReview")`
    auf Warnstrings — nicht auf ein typisiertes Ergebnis entkoppelt.
  - **UI-Kataloge (App-Sprache):** `agents/language/ui/{en,de,th}.json`
    weiterhin nur drei Kataloge, `th.json` leer (EN-Fallback). Davon
    unberührt: die Zielsprachen-Auswahl (U2/U4 oben).
  - **WebUI-Anzeige-Default Thai:** `web_ui/components/fs.py:262-273`
    (`_project_lang` fällt auf `"Thai"` zurück; Rust-Default ist DE) —
    Anzeige-, kein Auswahl-Gate; in U4 nicht angefasst.
  - **Morphologien weiterer Sprachen:** Profilfeld existiert (U3), aber
    nur DE = `German`; alle übrigen Profile `Exact`. Weitere
    Morphologie-Klassen sind offen.
  - **DOCX `w:lang`:** offen/vertagt. U5 hat EPUB-`xml:lang` aus dem
    Profil; DOCX schreibt kein `w:lang` (Grep in `export/docx.rs` = 0
    Produktiv-Treffer). Bewusst nicht in U5: byte-ändernde Änderung
    ohne funktionalen Bedarf — nur bei Bedarf nachziehen.
- **Verifikation (Rest-Scheiben):** je Berührungspunkt Positive-Tests
  für die betroffene Sprache *und* ein generischer-Code-Test (neutrales
  Verhalten, kein Fehlabbruch); Export-Gather-Fälle DE/FR/generisch
  ergänzen P3.3 (Unit-Belege aus U5 vorhanden, E2E offen).

### P1.3 JP-Naming nur bei Berührung — offen (opportunistisch)

- **Anker:** Audit §10 Cat 4 (Ende), §13 R-10 [INFERENCE] —
  `source_jp` (Watchdog), `jp_name`/`jp_term` (Curator) in einer
  mehrsprachigen Pipeline; Konfusions-, kein Funktionsrisiko.
- **Ziel:** Kein eigener Rename; wird ein Berührungspunkt in P0/P1/P2
  angefasst, Naming im selben Diff sprachneutral benennen.
- **Dateien:** je Berührung (Watchdog/Curator-Felder).
- **Verifikation:** Verhaltensneutrale Umbenennung — Bestandstests
  grün, keine Persistenz-/Marker-Brüche (`AGENT.md` §2.1: `honya`-Tags
  und Runtime-Pfade bleiben unangetastet).
- **Abhängigkeit:** keine; opportunistisch. Stand U6: `jp_name`/
  `jp_term`/`source_jp` weiterhin breit vorhanden (z. B.
  `agents/context/prepass.rs`, `agents/guard/audit.rs`) — kein Rename
  erfolgt, nichts gestrichen.

## 5. P2 — Domain Profiles (Design-Scheibe zuerst) — offen

- **Status (P2-Minimalcut):** Enum `DomainProfile { Literary,
  Generic }` statt `literary_profile: bool` gelandet — Persistenz
  als `domain`-String mit Legacy-Bool-Alias (fehlend = Literary),
  Generic = Literary-minus-Gates wie bisher (kein Policy-Bündel).
  TUI/WebUI-Domain-Auswahl (UI-Setter) ist eine Folgescheibe und
  wurde in dieser Scheibe bewusst nicht gebaut.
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
  in dieser Datei) vor Implementierung; nach P0 (stabile Gates —
  erledigt), unabhängig von P1 — bei Berührung der Prompt-Komposition
  P1.2 einplanen.

## 6. P3 — Testexpansion (Audit §11) — offen

- **Status U6:** unberührt/offen, bis auf Unit-Belege der U1–U5-Scheiben
  selbst (in §0/§4 zitiert) und den U5-Export-Unit-Tests (s. P3.3).

### P3.1 Debug-Bus- und Theme-Tests

- **Anker:** Audit §11 Gaps [SCOUT] — keine dedizierten Testdateien für
  `debug/{bus,writer,monitor}` und `theme/quantize` (Inline-Bestand
  [UNVERIFIED] — zuerst inventarisieren). `ops/doctor` entfällt:
  nach dem P4-Rückbau (§7, erledigt) gibt es den Ops-Code nicht mehr.
- **Dateien:** `src/debug/{bus,writer,monitor}.rs`,
  `src/theme/quantize.rs`.
- **Verifikation:** Neue Testdateien laufen in
  `cargo test --all-targets --locked`; Rotation/Drop-Verhalten des
  Bus (5-MiB-Dateigrenze, `try_send`-Drop, Audit §12) per Test gepinnt.
- **Abhängigkeit:** unabhängig; parallel zu P1/P2 möglich.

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
- **Abhängigkeit:** keine fachliche; einplanbar.

### P3.3 Mehrsprachige E2E-Fixtures

- **Anker:** Audit §11 [SCOUT] — E2E über Mock-Clients/Temp-Workspaces
  (`tests_e2e/`); Export-Gather-Tests heute Thai-only (+1 EN-Metadata)
  ; Zielsprachen jenseits DE/EN/TH ohne E2E-Beleg. Teil-Beleg aus U5:
  FR/generisch-Labels per Unit-Test in `export/epub/xhtml.rs` —
  E2E-Fixtures selbst bleiben offen.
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
- **Abhängigkeit:** (b) nach P0.3-Entscheidung (erledigt), (c) nach P2;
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
- **Release/CHANGELOG für den Gesamtstand `main` @ `8e48c4c`** —
  separater Schritt (Version/CHANGELOG), nicht Teil dieser
  Doku-Fortschreibung und in keiner der U1–U5/P0-Scheiben enthalten.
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

## 9. Reihenfolge im Überblick (Stand U6)

1. **P1-Reste:** Phase-B `ScannerKind` (P1.1) und die übrigen Cat-4-
   Punkte aus P1.2 (Thai-Sanitization, `characters/render.rs`,
   Scaffold-Daten, Export-Reste inkl. NeedsReview-Typisierung,
   UI-Kataloge, weitere Morphologien; DOCX `w:lang` nur bei
   Bedarf) — je Berührungspunkt eine Scheibe. P1.3 opportunistisch.
2. **P2** (Design → kleinster Schnitt) und **P3** (Tests/Bench-Standard)
   vertiefen danach; P3-Fixtures für P1/P2-Schnittstellen terminieren
   deren Scheiben.
3. **P5** erst auf expliziten Auslöser; **Release/CHANGELOG** für den
   Stand `8e48c4c` als separater Schritt.

Jede Scheibe endet mit dem Gate aus `AGENT.md` §5
(`cargo test --all-targets --locked`, Clippy `-D warnings`,
Release-Build) plus ihrem P-spezifischen Verifikationsnachweis oben.
