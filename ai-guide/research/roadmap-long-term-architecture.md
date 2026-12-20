# Shoya – Long-Term Architecture & Research Roadmap

**Ziel:** Eine langfristige, wissenschaftlich und technisch fundierte Weiterentwicklung von Shoya planen. Dieses Dokument ist ein Forschungs- und Review-Plan, kein Auftrag, alle genannten Funktionen unmittelbar zu implementieren.

Die Arbeit soll schrittweise erfolgen: zuerst den aktuellen Zustand der Codebase und vorhandener Research-Dokumente prüfen, danach Probleme und Chancen priorisieren, anschließend Hypothesen mit Quellen und Experimenten untersuchen. Bestehende Lösungen sollen erweitert werden, statt parallele Systeme ohne nachgewiesenen Bedarf aufzubauen.

## 1. Arbeitsweise und Evidenzstandard

Jede Untersuchung muss klar zwischen folgenden Aussagen unterscheiden:

- **[EVIDENCE]** Durch aktuellen Code, Tests, Messungen oder eine belastbare Quelle belegt.
- **[HYPOTHESIS]** Eine prüfbare Annahme, für die noch ein Experiment erforderlich ist.
- **[INFERENCE]** Eine begründete Schlussfolgerung aus vorhandenen Informationen, aber nicht direkt nachgewiesen.
- **[UNVERIFIED]** Noch nicht ausreichend überprüft.

Vor jeder Implementierung:

1. Betroffene Module und Aufrufpfade im aktuellen Repository untersuchen.
2. Vorhandene Implementierungen, Teilimplementierungen und offene Probleme unterscheiden.
3. Bestehende Research-Dokumente und frühere Entscheidungen abgleichen.
4. Den konkreten Engpass oder Qualitätsmangel mit reproduzierbaren Beispielen belegen.
5. Mindestens eine einfachere Alternative prüfen.
6. Erst danach einen kleinen, messbaren Änderungsvorschlag formulieren.

Nicht aus einer interessanten Forschungsarbeit automatisch eine Implementierungsanforderung ableiten. Eine Methode ist nur dann sinnvoll, wenn sie zu Shoyas Aufgabenprofil passt und einen messbaren Vorteil erwarten lässt.

## 2. Architekturüberblick

Die folgende Darstellung ist ein konzeptionelles Modell der bestehenden Pipeline. Vor Änderungen muss jeder Knoten anhand des aktuellen Codes verifiziert werden.

```mermaid
flowchart TD
    A[Import / Workspace] --> B[Chapter PreSync]
    B --> C[Context Snapshot]
    C --> D[Chunking]
    D --> E[Bounded Dispatcher]
    E --> F[Parallel Translator Worker Pool]
    F --> G[LLM Translation]
    G --> H[Deterministic Quality Guards]
    H --> I[Targeted Span Repair]
    I --> J[Ordered Commit]
    J --> K[Glossary / Character Sync]
    K --> L[Persistence / Recovery]
    L --> M[Export]

    N[Provider Scheduler / AIMD] --> E
    N --> F
    O[Telemetry / Evaluation] --> N
    O --> H
```

### Architekturprinzipien

- **UI und Engine entkoppeln:** Die Solid-Web-UI (`web/`, `shoya web`) bleibt eine Bedienoberfläche. Übersetzung, Modellverwaltung und Hintergrundverarbeitung dürfen nicht von einer laufenden UI-Session abhängen.
- **Begrenzte Parallelität:** Keine unbeschränkten Tasks oder unkontrollierte Modellaufrufe.
- **Deterministische Zustandsübergänge:** Chunk-Reihenfolge, Commit, Resume und Persistenz müssen nachvollziehbar und reproduzierbar bleiben.
- **Qualität vor Durchsatz:** Optimierungen dürfen die Übersetzungsqualität nicht stillschweigend verschlechtern.
- **Eine Quelle der Wahrheit:** Glossar, Figurenwissen, Kontext und Projektzustand nicht unnötig in parallelen Datenbeständen duplizieren.
- **Messbarkeit:** Performance- und Qualitätsänderungen benötigen Baselines und Regressionstests.
- **Abwärtskompatibilität:** Bestehende Workspace-Formate und Nutzerdaten nicht ohne Migrationskonzept brechen.

## 3. Relevante bestehende Integrationspunkte

Die folgenden Pfade sind konkrete Einstiegspunkte aus der bisherigen Repository-Prüfung. Vor einer Änderung muss geprüft werden, ob Namen, Zuständigkeiten und Implementierungsstand im aktuellen Branch unverändert sind.

### Pipeline und Scheduling

- `src/agents/pipeline.rs`
- `src/agents/pipeline/presync.rs`
- `src/agents/pipeline/presync_structured.rs`
- `src/agents/pipeline/snapshot.rs`
- `src/agents/pipeline/attempt.rs`
- `src/agents/pipeline/pool.rs`
- `src/agents/pipeline/worker.rs`
- `src/agents/pipeline/commit.rs`
- `src/agents/pipeline/repair.rs`
- `src/agents/pipeline/review.rs`
- `src/agents/pipeline/flow.rs`
- `src/agents/pipeline/telemetry.rs`
- `src/agents/pipeline/lookahead.rs`
- `src/agents/runtime/aimd.rs`

### Kontext, Kontinuität und Chunking

- `src/agents/context.rs`
- `src/agents/context/chunk.rs`
- `src/agents/context/continuity.rs`
- `src/agents/context/excerpt.rs`
- `src/agents/context/prepass.rs`
- `src/agents/context/synopsis.rs`
- `src/agents/context/budget.rs`
- `src/agents/context/coherence.rs`

### Qualitätssicherung und Lexikon

- `src/agents/guard.rs`
- `src/agents/guard/audit.rs`
- `src/agents/guard/audit_judge.rs`
- `src/agents/guard/reviewer.rs`
- `src/agents/guard/review_gate.rs`
- `src/agents/lexicon.rs`
- `src/agents/lexicon/entity_align.rs`
- `src/agents/lexicon/entity_candidates.rs`
- `src/agents/lexicon/lore_curator.rs`
- `src/agents/lexicon/reference_scope.rs`

### LLM, Persistenz und Anwendung

- `src/llm/`
- `src/llm/translation_memory.rs`
- `src/llm/metering.rs`
- `src/app/`
- `src/workspace/`
- `src/model/`
- `src/config.rs`
- `benches/`

## 4. Nicht verhandelbare technische Randbedingungen

Vor jeder Architekturänderung müssen die jeweils aktuellen Vorgaben aus `AGENT.md`, `docs/architecture.md` und den relevanten Modulen geprüft werden. Aus der bisherigen Architekturprüfung ergeben sich insbesondere diese Schutzregeln:

- Bestehenden Binary-/Crate-Namen `shoya` nicht ohne zwingenden Grund ändern.
- Laufzeit- und Konfigurationsdaten unter `~/.config/honya/` berücksichtigen; bestehende Pfade nicht beiläufig umbenennen.
- Workspace-Formate, Marker und vorhandene Nutzerdaten erhalten.
- Persistenz atomar und absturzsicher gestalten.
- Keine synchronen Mutex-Guards über `.await` halten.
- Keine unbeschränkten Hintergrund-Tasks oder unbegrenzte LLM-Parallelität einführen.
- Bestehendes SSE-Verhalten und Streaming-Semantik erhalten.
- Statische und dynamische Prompt-Anteile sauber trennen; KV-Cache-relevante Prompt-Präfixe nicht ohne Messung verändern.
- Ordered Commit, Resume und Hash-/Fingerprint-Invarianten schützen.
- Keine zweite Implementierung für bereits vorhandene Glossar-, Kontext- oder Scheduler-Funktionen schaffen, bevor die Grenzen des bestehenden Systems verstanden sind.

## 5. Forschungsfelder und mögliche Weiterentwicklungen

Die Themen sind Forschungsrichtungen, keine bereits bestätigten Defizite. Für jedes Thema gilt: aktuellen Ist-Zustand feststellen, Nutzen nachweisen und erst dann eine Implementierung vorschlagen.

### 5.1 Hierarchical Context Memory

**Ziel:** Langfristiges Wissen über Projekt, Band, Kapitel, Szene und Chunk konsistent organisieren.

Mögliche Hierarchie:

- Projektwissen: Weltregeln, grundlegende Stilvorgaben und globale Konventionen.
- Bandwissen: übergreifende Entwicklungen und relevante Zustände.
- Kapitelwissen: Ereignisse, Figurenstatus und neu eingeführte Informationen.
- Szenenwissen: lokale Beziehungen, Perspektive und situativer Kontext.
- Chunk-Kontext: unmittelbar notwendige Informationen für die aktuelle Übersetzung.

Mögliche Bestandteile:

- stabile Entity-IDs für Figuren, Orte, Gegenstände und Konzepte;
- Beziehungen und Ereignisse mit Quellenverweisen;
- Herkunft/Provenienz jeder Information;
- Zeit- und Versionsbezug;
- explizite Unterscheidung zwischen bestätigtem Kanon, Vermutung und veraltetem Wissen.

**Integration:**

- `src/agents/pipeline/snapshot.rs` als möglicher konsistenter Snapshot-Punkt;
- `src/agents/context/continuity.rs`;
- `src/agents/context/synopsis.rs`;
- `src/agents/context/prepass.rs`;
- bestehende Lexikon- und Entity-Module.

**Prüffragen:**

1. Welche Informationen werden bereits gespeichert und wo?
2. Gibt es widersprüchliche oder doppelte Quellen der Wahrheit?
3. Welche Informationen müssen über Kapitelgrenzen hinweg stabil bleiben?
4. Wie werden Änderungen und Korrekturen invalidiert?
5. Kann die Struktur ohne zusätzliche LLM-Aufrufe gepflegt werden?

**Leitplanke:** Kein separates „Memory-System“ aufbauen, bevor nicht nachgewiesen ist, dass die bestehenden Snapshots, Synopsis- und Lexikonmechanismen die Anforderungen nicht erfüllen.

### 5.2 Stratified Context Retrieval

**Problemhypothese:** Ein einfacher Ausschnitt am Kapitelanfang oder ein gleichförmiges Kontextfenster könnte wichtige Informationen aus späteren Kapiteln oder Szenen übersehen.

Untersuchte Ansätze:

- Kapitelanfang und Kapitelende kombinieren;
- relevante Szenen statt ausschließlich zusammenhängender Textbereiche auswählen;
- Figuren- und Entity-Dichte berücksichtigen;
- neue Begriffe und erstmalige Erwähnungen priorisieren;
- Szenen-, POV- und Ortswechsel als Kontextsignale verwenden;
- Relevanz und Tokenkosten gegeneinander abwägen.

**Integration:**

- `src/agents/context/excerpt.rs`;
- `src/agents/context/prepass.rs`;
- `src/agents/context/synopsis.rs`;
- `src/agents/pipeline/presync.rs`;
- `src/agents/pipeline/snapshot.rs`;
- `src/agents/context/budget.rs`.

**Experiment:**

Einen festen Satz repräsentativer Kapitel auswählen. Das bisherige Retrieval gegen mehrere Retrieval-Varianten vergleichen. Messen:

- Recall relevanter Figuren, Begriffe und Ereignisse;
- ausgelassene oder falsch zugeordnete Fakten;
- Tokenverbrauch;
- zusätzliche Latenz;
- Auswirkungen auf Terminologie- und Kontinuitätsfehler.

Die Auswahl muss innerhalb eines klaren Tokenbudgets bleiben.

### 5.3 Literary Translation Evaluation

**Ziel:** Übersetzungsqualität systematischer messen, statt Verbesserungen nur anhand einzelner subjektiver Beispiele zu beurteilen.

Literarische Übersetzung benötigt mehr als allgemeine Fluency- oder Ähnlichkeitsmetriken. Relevante Dimensionen sind beispielsweise:

- Bedeutungstreue;
- Stimme und Stil;
- Figurenstimmen;
- Register und Ton;
- Terminologiekonsistenz;
- idiomatische Natürlichkeit;
- narrative Kontinuität.

Mögliche Evaluationsmethoden:

- menschliche paarweise Vergleiche;
- Best-Worst Scaling (BWS);
- verblindete A/B-Vergleiche;
- Fehlerklassen mit annotierten Beispielen;
- getrennte Bewertung von Bedeutung, Stil und Konsistenz.

**Integration:**

Zunächst eine unabhängige Evaluationsebene aufbauen, die mit Telemetrie und Benchmarks verbunden werden kann. `reviewer.rs` und `review_gate.rs` sollten nicht automatisch mit einem neuen Bewertungsmodell überladen werden.

**Wichtig:** Ein LLM-Judge ist kein objektiver Goldstandard. Judge-Bias, Prompt-Sensitivität und Sprach-/Domänenabhängigkeit müssen berücksichtigt werden.

### 5.4 COMET und referenzfreie Quality Estimation

**Forschungsfrage:** Können Modelle wie COMET oder COMETKiwi als zusätzliche Signale problematische Übersetzungen erkennen?

Mögliche Verwendung:

- Risikoindikator für auffällige Chunks;
- Priorisierung einer menschlichen oder modellgestützten Review;
- Vergleich verschiedener Modell- und Promptvarianten;
- Offline-Evaluation gegen annotierte Beispiele.

**Integration:**

- Telemetrie und Evaluationsdaten;
- optionaler Review-/Risk-Score;
- gegebenenfalls `src/agents/guard/reviewer.rs` und `review_gate.rs`.

**Nicht tun:**

- Ein QE-Score darf nicht allein über die Annahme einer literarischen Übersetzung entscheiden.
- Einen allgemeinen Score nicht mit Stilqualität gleichsetzen.
- Keine zusätzliche Python-/Sidecar-Abhängigkeit einführen, bevor Laufzeit, Speicherbedarf, Modellkompatibilität und Betriebsaufwand gemessen sind.

Zu prüfen ist insbesondere, ob die Modelle für die konkrete Sprachrichtung und literarische Domäne ausreichend geeignet sind.

### 5.5 Adaptive Scheduling und Lastverteilung

**Ziel:** Worker und Provider effizient auslasten, ohne Providerlimits, Speicher oder die Reihenfolge der Ergebnisse zu gefährden.

Mögliche Forschungsrichtungen:

- LPT (Longest Processing Time) oder andere Chunk-Zuweisungsstrategien;
- dynamische Admission Control;
- Provider-spezifische Parallelitätsgrenzen;
- AIMD-Regelung anhand von Latenz, Fehlern und Rate Limits;
- getrennte Behandlung von Queue-Wartezeit und tatsächlicher Modelllaufzeit.

**Integration:**

- `src/agents/pipeline/pool.rs`;
- `src/agents/pipeline/worker.rs`;
- `src/agents/pipeline/commit.rs`;
- `src/agents/pipeline/telemetry.rs`;
- `src/agents/runtime/aimd.rs`.

**Schutzregeln:**

- Ergebnisse müssen weiterhin in der erforderlichen Reihenfolge committed werden.
- Scheduler-Zustand muss bei Fehlern und Resume konsistent bleiben.
- AIMD darf nicht auf verrauschte Einzelmessungen überreagieren.
- Admission Control muss begrenzt und nachvollziehbar sein.

**Experiment:** Zunächst Offline-Simulationen und reproduzierbare Benchmarks mit realistischen Chunk-Längen und Provider-Latenzen durchführen. Erst danach Scheduling-Verhalten verändern.

### 5.6 Semantic / Fuzzy Translation Memory

**Ausgangslage:** Die vorhandene Translation Memory in `src/llm/translation_memory.rs` ist als bestehender Mechanismus zu untersuchen. Bisherige Prüfung deutete auf exakte bzw. hashbasierte Wiederverwendung hin, unter anderem mit normalisiertem Quelltext und Sprach-/Provider-/Modell-/Kontextbezug. Der aktuelle Code muss diese Annahme bestätigen.

Mögliche Erweiterungen:

1. Normalisierte exakte Treffer robuster behandeln.
2. Lexikalische Ähnlichkeit als zusätzliche Suche untersuchen.
3. Character-N-Grams oder fuzzy matching als günstige Baseline testen.
4. Embeddings nur dann ergänzen, wenn einfachere Verfahren nicht ausreichen.
5. FAISS oder eine andere Vektorsuche nur bei nachgewiesenem Skalierungsbedarf erwägen.

**Wichtige Sicherheitsregel:** Semantische Treffer dürfen zunächst nur Referenzen oder Vorschläge liefern. Sie dürfen nicht ungeprüft als direkte Übersetzungscache-Treffer verwendet werden. Kleine Quelltextänderungen können Bedeutung, Sprecher, Zeitform oder Kontext verändern.

**Integration:**

- `src/llm/translation_memory.rs`;
- vorhandene Kontext- und Entity-Metadaten;
- Evaluations- und Telemetriepfade.

### 5.7 Scene-Aware Chunking

**Ziel:** Chunk-Grenzen stärker an narrativen Einheiten orientieren, ohne bestehende harte technische Grenzen zu verletzen.

Mögliche Signale:

- Absatz- und Kapitelstruktur;
- Szenenwechsel;
- Sprecher- oder POV-Wechsel;
- Orts- und Zeitwechsel;
- Dialogblöcke;
- geschützte Textbereiche und strukturelle Marker.

**Integration:**

- `src/agents/context/chunk.rs`;
- Tokenizer-/Tokenbudget-Logik;
- `src/agents/pipeline/attempt.rs`;
- Continuity-Kontext.

**Leitplanken:**

- Bestehende harte Tokenlimits bleiben verbindlich.
- Geschützte Atome und Marker dürfen nicht beschädigt werden.
- Chunking muss deterministisch und testbar bleiben.
- Scene-Awareness darf nicht zu einer unkontrollierten LLM-Vorverarbeitung werden.

### 5.8 Terminology Constraint Validation

**Ziel:** Terminologie nicht nur als Prompt-Hinweis behandeln, sondern die Einhaltung wichtiger Begriffe systematisch prüfen.

Mögliche Unterscheidung:

- harte Constraints: festgelegte Namen oder zwingende Schreibweisen;
- weiche Constraints: bevorzugte Übersetzungen mit kontextabhängigen Ausnahmen;
- kontextuelle Constraints: unterschiedliche Übersetzungen je nach Bedeutung, Sprecher oder Situation.

**Integration:**

- bestehende Lexikonmodule;
- Entity Alignment und Candidate-Logik;
- deterministische Guards;
- gezielte Repair-Pfade.

Keine zweite Glossar-Datenbank einführen. Zuerst untersuchen, welche Constraint-Typen das bestehende Lexikon bereits abbildet und wo tatsächlich eine Lücke besteht.

### 5.9 Prompt- und KV-Cache-Optimierung

**Ziel:** Tokenkosten und Prefill-Latenz reduzieren, ohne Qualität oder Kontext zu verschlechtern.

Untersuchen:

- stabile statische Prompt-Präfixe;
- dynamische Kontextanteile klar abtrennen;
- unnötige Wiederholungen in Prompts finden;
- Provider-Cache-Metadaten und Cache-Hit-Raten erfassen;
- Prompt-Versionen und Hashes in Telemetrie aufnehmen;
- Token-Schätzungen gegen tatsächliche Providerwerte kalibrieren.

**Integration:**

- `src/llm/metering.rs`;
- Prompt-Aufbau in den Agent-/Pipeline-Modulen;
- Provideradapter;
- Telemetrie.

**Wichtig:** Prompt-Reihenfolge nicht aus ästhetischen Gründen ändern. Erst messen, ob ein Umbau Cache-Hits, Prefill oder Qualität tatsächlich verbessert.

## 6. Zusätzliche technische Audits

Diese Punkte sollten als gezielte Code-Reviews behandelt werden. Sie sind keine bestätigten Fehler.

### 6.1 Ordered Commit und Resume

Prüfen, ob bei abgebrochenen oder teilweise fehlgeschlagenen Läufen alle Zustandsübergänge korrekt bleiben:

- Können spätere Chunks committed werden, obwohl ein früherer Chunk noch offen ist?
- Wie werden Lücken und fehlgeschlagene Chunks dargestellt?
- Sind Commit und Resume idempotent?
- Stimmen persistierte Fingerprints mit dem tatsächlichen Kontext überein?
- Werden Wiederholungen und Reparaturen korrekt in den Zustand übernommen?

### 6.2 Chunk-Balancing

Prüfen, ob die Chunk-Aufteilung unnötig große Laufzeitunterschiede verursacht. Neben der Anzahl der Chunks auch Tokenzahl, erwartete Modelllaufzeit und strukturelle Komplexität berücksichtigen.

### 6.3 Kontext- und Bible-Invalidierung

Prüfen, wann Snapshots, Synopsis, Figurenwissen und abgeleitete Kontextdaten ungültig werden. Eine Änderung an einem früheren Kapitel darf keine veralteten Informationen unbemerkt in spätere Übersetzungen tragen.

### 6.4 Token-Schätzer

Schätzwerte mit tatsächlichen Provider-Metadaten vergleichen. Abweichungen nach Modell, Provider und Prompt-Typ aufschlüsseln. Budgetentscheidungen sollten nicht auf einem unkalibrierten globalen Schätzer beruhen.

### 6.5 Selective Review

Prüfen, ob Review-Aufrufe anhand eines kalibrierten Risikos priorisiert werden können. Einfache, bereits zuverlässig geprüfte Chunks sollten nicht unnötig zusätzliche LLM-Aufrufe auslösen. Gleichzeitig dürfen schwer erkennbare Fehler nicht systematisch durch das Raster fallen.

## 7. Empfohlene Reihenfolge

Die Reihenfolge ist bewusst konservativ. Ein späterer Schritt darf übersprungen oder umpriorisiert werden, wenn die vorherige Untersuchung zeigt, dass er nicht benötigt wird.

### Phase 0 – Architektur- und Bestandsaufnahme

- Aktuellen Repository-Stand und relevante Branches erfassen.
- `AGENT.md`, `docs/architecture.md`, `docs/development.md` und bestehende Research-Dokumente lesen.
- Die oben genannten Integrationspunkte anhand des Codes verifizieren.
- Bestehende Funktionalität, Teilimplementierungen, technische Schulden und offene Fragen dokumentieren.
- Widersprüche zwischen Dokumentation und Code festhalten.
- Einen priorisierten Backlog mit Belegen erstellen.

**Ergebnis:** Ein aktueller Ist-Zustand. Noch keine größere Implementierung.

### Phase 1 – Evaluation und Baselines

- Repräsentativen Korpus und feste Testfälle definieren.
- Qualitätsdimensionen und Fehlerklassen festlegen.
- Reproduzierbare Performance-Benchmarks einrichten.
- Ausgangswerte für Tokenverbrauch, Latenz, Durchsatz, Fehler und Review-Aufwand erheben.

**Ergebnis:** Änderungen können später objektiver verglichen werden.

### Phase 2 – Kontextarchitektur

- Hierarchical Context Memory gegen bestehende Snapshot-/Synopsis-Logik abgrenzen.
- Retrieval-Qualität und Tokenbudget untersuchen.
- Kontextinvalidierung und Provenienz prüfen.
- Erst kleine Verbesserungen am bestehenden System testen.

**Ergebnis:** Weniger Kontextverluste und widersprüchliche Informationen, ohne ein paralleles Memory-System aufzubauen.

### Phase 3 – Performance und Scheduling

- Chunk-Laufzeiten und Worker-Auslastung messen.
- Scheduler und AIMD anhand realistischer Lastprofile testen.
- Queueing, Admission Control und Providerlimits getrennt betrachten.
- Ordered Commit und Resume als harte Invarianten testen.

**Ergebnis:** Nachweisbare Performanceverbesserung bei unveränderter Korrektheit.

### Phase 4 – Qualitätssicherung

- Deterministische Guards und Review-Pfade auditieren.
- Literary Evaluation aufbauen.
- COMET/QE nur als ergänzendes Signal evaluieren.
- Selective Review anhand annotierter Fälle kalibrieren.

**Ergebnis:** Weniger vermeidbare Fehler und gezieltere Review-Kosten.

### Phase 5 – Wiederverwendung und Terminologie

- Bestehende Translation Memory vollständig verstehen.
- Fuzzy-Verfahren gegen exakte Baseline testen.
- Semantische Suche nur bei messbarem Zusatznutzen ergänzen.
- Terminologie-Constraints auf Basis des bestehenden Lexikons erweitern.

**Ergebnis:** Höhere Konsistenz und weniger wiederholte Arbeit ohne riskante automatische Übernahme ähnlicher Übersetzungen.

### Phase 6 – Feinschliff und Betrieb

- Prompt-/KV-Cache-Optimierung messen.
- Telemetrie, Diagnose und Recovery vervollständigen.
- Dokumentation und Betriebsabläufe aktualisieren.
- Veraltete oder doppelte Logik gezielt entfernen.

**Ergebnis:** Ein wartbares System mit nachvollziehbarem Verhalten.

## 8. Forschungs- und Dokumentationsstruktur

Neue Untersuchungen sollten unter `ai-guide/research/` abgelegt werden. Vorhandene Dokumente zuerst prüfen und fortschreiben, statt parallele Dateien zum gleichen Thema anzulegen.

Mögliche Struktur:

```text
ai-guide/
└── research/
    ├── architecture-audit.md
    ├── evaluation-framework.md
    ├── context-memory.md
    ├── context-retrieval.md
    ├── scheduling-and-aimd.md
    ├── literary-translation-quality.md
    ├── translation-memory.md
    ├── scene-aware-chunking.md
    └── prompt-and-kv-cache.md
```

Jedes Research-Dokument sollte mindestens enthalten:

1. Fragestellung und Motivation;
2. aktuellen Shoya-Ist-Zustand mit konkreten Codepfaden;
3. relevante wissenschaftliche und technische Quellen;
4. bestehende Alternativen;
5. Hypothesen und erwartete Vorteile;
6. Risiken und mögliche Regressionen;
7. Experimentdesign und Messgrößen;
8. Ergebnis mit Evidenzstatus;
9. Entscheidung: verwerfen, später untersuchen oder als kleines Inkrement umsetzen.

## 9. Wissenschaftliche und technische Ausgangsquellen

Die folgenden Quellen sind Startpunkte für die Recherche. Sie ersetzen keine Prüfung, ob eine Methode auf Shoyas Sprachrichtung, literarische Texte und konkrete Modell-/Providerkonfiguration übertragbar ist.

### Literarische Übersetzung und Evaluation

- Zhang, Zhao und Eger (2025), *How Good Are LLMs for Literary Translation, Really?*  
  https://aclanthology.org/2025.naacl-long.548/

### Kontext in maschineller Übersetzung

- Castilho und Knowles (2025), Survey zu Kontext in Machine Translation.  
  https://doi.org/10.1017/nlp.2024.7
- Maruf et al. (2021), *A Survey of Document-Level Neural Machine Translation*.  
  https://doi.org/10.1145/3441691

### Retrieval und Wissenszugriff

- Lewis et al. (2020), *Retrieval-Augmented Generation for Knowledge-Intensive NLP Tasks*.  
  https://arxiv.org/abs/2005.11401

### Qualitätsbewertung

- Rei et al. (2022), *COMETKiwi: IST-Unbabel 2022 Submission for the Quality Estimation Shared Task*.  
  https://aclanthology.org/2022.wmt-1.60/
- COMET-Dokumentation.  
  https://unbabel.github.io/COMET/

### Vektorsuche und Performance

- FAISS – Similarity Search and Clustering of Dense Vectors.  
  https://github.com/facebookresearch/faiss  
  https://faiss.ai/
- Tokio – Asynchronous Runtime for Rust.  
  https://tokio.rs/
- Criterion.rs – Statistics-driven Micro-benchmarking.  
  https://github.com/criterion-rs/criterion.rs

Bei jeder Quelle sind Veröffentlichungsjahr, konkrete Aussage, untersuchte Sprachen/Domänen und Grenzen zu dokumentieren. Keine Quelle als Beleg für eine konkrete Shoya-Codeeigenschaft verwenden.

## 10. Explizit vermeiden

Folgende Maßnahmen sind nicht grundsätzlich ausgeschlossen, sollen aber nicht ohne konkreten Nachweis eingeführt werden:

- ein separates Agentensystem für jede Pipeline-Stufe;
- zusätzliche Datenbanken oder SQLite nur aus Architekturästhetik;
- ein zweites Glossar oder ein paralleles Memory-System;
- Embedding-/Vektordatenbanken, bevor einfachere Retrievalverfahren getestet wurden;
- Rayon oder zusätzliche Threading-Abstraktionen ohne gemessenen Bedarf;
- unbeschränkte Worker- oder LLM-Parallelität;
- zusätzliche LLM-Aufrufe für Aufgaben, die deterministisch lösbar sind;
- ein QE-Modell als alleinige Qualitätsinstanz;
- große Refactorings, die mehrere unabhängige Risiken gleichzeitig verändern.

## 11. Auftrag an den Agenten

Arbeite iterativ und forschungsorientiert. Behandle dieses Dokument als langfristige Roadmap, nicht als Freigabe zur sofortigen Umsetzung aller Punkte.

Für den ersten Durchlauf gilt:

1. Führe ausschließlich Phase 0 durch.
2. Prüfe den aktuellen Code und die vorhandenen Research-Dokumente.
3. Kennzeichne für jedes Thema, was bereits vollständig, teilweise oder gar nicht umgesetzt ist.
4. Identifiziere konkrete Fehler, Redundanzen, ungenutzte Abstraktionen und Dokumentationsabweichungen.
5. Verifiziere alle genannten Dateipfade und aktualisiere sie bei Bedarf.
6. Erstelle einen priorisierten Backlog mit Problembeleg, Nutzen, Risiko, Aufwand und vorgeschlagenem Experiment.
7. Implementiere keine größeren Änderungen, bevor die Ergebnisse reviewed wurden.

Für spätere Phasen:

- kleine, isolierte Änderungen bevorzugen;
- vor und nach jeder Änderung messen;
- Tests für Fehlerfälle und Recovery ergänzen;
- bestehende APIs und Workspace-Kompatibilität erhalten;
- keine Annahme als Tatsache darstellen;
- bei fehlender Evidenz gezielt recherchieren oder ein Experiment vorschlagen.

**Leitprinzip:** Shoya soll nicht möglichst viele fortgeschrittene Komponenten besitzen. Es soll eine zuverlässige, schnelle und qualitativ hochwertige literarische Übersetzungspipeline sein. Jede zusätzliche Abstraktion muss einen belegbaren Nutzen gegenüber der bestehenden Architektur liefern.
