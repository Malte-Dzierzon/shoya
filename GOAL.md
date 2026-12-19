# GOAL.md — Shoya: Zielbild und Architektur-Axiome

> **Status:** Fundament-Doku (Vision, Axiome, Nicht-Ziele, Arbeitsweise).
> Keine operative Aufgabenliste — die Priorisierung steht in
> `docs/plan/PLAN.md`. Engineering-Vertrag und Konventionen bleiben
> `AGENT.md` (Single Source of Truth, §2 Hard Rules, §3 Navigationskarte).
> **Stand:** 2026-12-19, `main` @ `01fb8e0` (Fortschreibung 2, s.
> PLAN.md §0); Evidenzbasis ist der Read-only-Audit
> `docs/analysis/PIPELINE_CURRENT_STATE.md` (2026-12-19).

---

## 1. Vision

Shoya ist eine **universelle, öffentliche Translation Engine**: beliebige
unterstützte Sprachen, Bücher, Dokumente und Textsorten — Quelle wird beim
Import automatisch erkannt, Zielsprache ist pro Projekt festgelegt
(Importformate EPUB/DOCX/PDF/MD, Sprachebenen siehe `AGENT.md` §1).

Sie ist **nicht** auf EN→DE, nicht auf japanische Webnovels und nicht auf
Literary Translation spezialisiert — auch wenn der Owner die Engine für
sein eigenes Buch nutzt. Das ist ein Anwendungsfall, keine
Architekturachse: was für dieses eine Buch gilt, muss als Profil- oder
Projektdatum ausdrückbar sein, nicht als Code-Pfad.

## 2. Architektur-Axiome

1. **Sprachneutraler Core, Sprachspezifisches nur über Profile.**
   Der Kern (`Volume → Chapter → Chunk`, Ordered Commit, Resume-Hash,
   Guards, Budgets) kennt keine Sprach-`match`-Kaskaden. Alle
   sprachspezifischen Prompts und Regeln werden aus dynamischen
   `LanguageProfile`s komponiert (Registry in `model/language.rs`:
   `profile_for` liefert für nicht-engagierte Codes ein generisches
   Fallback-Profil; engagiert sind `th, en, de, fr, ja, zh, ko`).
   Eine neue Sprache ist ein Registry-Eintrag, kein Pipeline-Umbau.
   Wo der Code heute noch hart verzweigt (Audit §10, Kategorie 4),
   ist das ein abzubauender Ist-Zustand, kein Muster (Abbau: PLAN.md P1).
2. **Optionale Domain Profiles für Textsorten.**
   Über der Sprachebene liegt eine Domänenebene: Schalter ist das
   `DomainProfile`-Enum (`literary`/`generic`, PROJECT.md-Feld
   `domain`; fehlend oder Legacy-Bool `true` = literary).
   Zielbild ist ein profilbasiertes, erweiterbares Domain-Profil-Konzept
   (z. B. literary / generic / weitere Textsorten) mit gleichem
   Pipeline-Verhalten pro Profil — Erweiterung ohne Umbau der
   Gate-Stellen in Bible/Prepass/Coherence/Scanner (PLAN.md P2).
3. **Qualitätsprüfungen sind sprachübergreifend; Scanner sind
   Beschleuniger, kein Gate.** Die sprachunabhängige Basis ist die
   Fenster-Extraktion plus Union-Pfad (Window-Scan + Union-Scan) und
   die deterministischen Guards. Algorithmische Scanner pro Sprache
   dürfen das Seeding beschleunigen, aber ihr Ausbleiben oder
   Scheitern darf nie den Lauf blockieren: unabgedeckte Kapitel laufen
   als uncovered/idle weiter, die Per-Chunk-Metadaten-Turns fangen auf
   (Ist-Verhalten, Audit §2.3/§4; Absicherung der Budgets: PLAN.md P0).
4. **Qualität, Stabilität, Erweiterbarkeit, OSS-Tauglichkeit.**
   Korrektheit vor Tempo (hash-gebundenes Resume, atomare Writes,
   begrenzte LLM-Ausgaben an jeder Stelle — `AGENT.md` §2.3/§2.4);
   Erweiterbarkeit über Registry und Profile statt neuer Branches;
   öffentliche Tauglichkeit heißt: keine Secrets/Keys in Repo oder
   Config-Defaults, dokumentierte Schnittstellen (`AGENT.md` §3),
   Tests als Regressionsnetz (Stand Fortschreibung 2: Lib 1.905 +
   übrige Targets = 1.916 Tests grün am 2026-12-19,
   `cargo test --all-targets --locked` EXIT=0). Architektur-freie
   Aussagen wie „schneller um jeden Preis" sind kein Ziel; jede
   Scheibe braucht einen Bench-Beleg.

## 3. Nicht-Ziele (explizit)

- **Keine Automation/Scheduling in diesem Entwicklungsstrang.**
  Der ops/-Rückbau (PLAN.md P4, Merge `612d52b`) hat die damalige
  Automatisierungsoberfläche; ein späteres Automation-Feature ist ein
  separates Design (PLAN.md P5), kein stiller Mitläufer.
- **Keine Engine-Spezialisierung auf ein Buch.** Owner-spezifische
  Begriffe, Konventionen oder Workflows gehören in Projekt-/Profildaten,
  nie in `src/` (vgl. `AGENT.md` §2.4: keine Lore-Namen im Code).
- **Kein Pipeline-Neubau.** Die bestehende Pipeline bleibt; Änderungen
  sind Fine-Tunes und gezielte Härtungen mit Test- und Bench-Beleg,
  keine Scope-Creep-Refactorings (Prinzipien in `docs/plan/PLAN.md`).

## 4. Arbeitsweise

Entwicklung folgt **Recursive Safe Improvement** — jede Scheibe durchläuft:
Analysieren → Problem → Recherche → Tests → Implementieren → Testen →
Vergleichen → Dokumentieren.

- Die **operative Priorisierung** (P0 Stabilität vor P1 Universalität
  vor P2/P3 Features und Tests) führt `docs/plan/PLAN.md`.
- Die **harten Gates** (Test/Clippy/Release-Build, Modulgrenze
  ≤700 pure LOC, Atomic Writes, keine Secrets) stehen in `AGENT.md`
  §2 und §5 und bleiben für jede Scheibe unverändert verbindlich.
- Der **Ist-Zustand** ist gegen den Audit
  `docs/analysis/PIPELINE_CURRENT_STATE.md` zu lesen; wo Doku und Code
  auseinanderlaufen, gewinnt der Code — und die Doku wird in derselben
  Scheibe korrigiert (PLAN.md P0).
