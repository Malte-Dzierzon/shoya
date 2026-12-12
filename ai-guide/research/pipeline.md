# Research: Pipeline-Code (`src/agents/**`) — Cleanup-Potenzial

- **Scope:** `src/agents/**` (pipeline inkl. presync/worker/commit/repair/style_refine,
  guard/audit, lexicon/prompts+tools, context/chunk, refine, runtime/subagent+translator)
  plus `benches/m9_baselines.rs` als Referenz. Andere Zonen (llm, workspace/epub/export,
  app/ui) wurden nur zum Kontext (Aufrufer-Signaturen) gelesen und nicht bewertet.
  Reine Analyse — kein Produktionscode wurde geändert.
- **Stand:** `main` @ `c7b3b82e5168b1b1e0b9a508076c2724a6cae6a8`.
- **Methode:** AGENT.md §1–§3 gelesen; Zone vermessen (34.926 Zeilen inkl. Tests;
  größte Produktionsdateien nach pure LOC, s.u.); Hot Paths (Worker, Pool, Presync,
  Audit, Chunking, Refine-Tools) zeilenweise gelesen; Muster-Suche nach
  `clone()`/`to_string()`/`collect()`/`format!`, duplizierten Funktionsnamen und
  -körpern über Module hinweg; §2.3-Funde (unwrap/expect/Mutex/Timeouts) nur
  inventarisiert, nicht bewertet-gefixt. Kein `cargo` nötig (lesend).
- **Vermessung (pure LOC ≈ ohne Kommentare/Blanks, vor erstem `#[cfg(test)]`):**
  `pipeline/worker.rs` 1029, `refine/tools.rs` 796, `pipeline/flow.rs` 656,
  `pipeline/presync.rs` 593, `context/chunk.rs` 534, `pipeline/pool.rs` 511.
  AGENT.md §2.2-Grenze: ≤700.

Findings sind nach Ersparnis × Risiko sortiert (Ersparnis zuerst, Risiko als
Aufwand/Risiko je Finding). Alle Skizzen halten AGENT.md-Regeln ein (kein
`unwrap`/`expect` neu, kein `std::Mutex` über `.await`, atomare Writes unverändert).
---

## F1 — Translator-Fehlerklassifikation & Salvage: dieselbe Logik zweimal (seriell vs. parallel)

- **Fundstelle:** `src/agents/pipeline/worker.rs:253-435` und
  `src/agents/pipeline/pool.rs:443-467,485-544`
- **Befund:** Beide Pfade klassifizieren `TranslatorStreamError` (Rate-Limit,
  Infra-Hold, Content-Policy, Length-Cutoff, Partial-Salvage mit
  Continuity-Echo-Strip) und wählen Retry-Feedback, aber jeder in eigener Kopie —
  die Kommentare sagen es selbst (`pool.rs:446-449` „same salvage-or-flagged rule
  as the serial worker", `pool.rs:501-502` „Mirror the serial path"). Feedback-Auswahl
  (`REFUSAL_/LENGTH_/PARTIAL_STREAM_RETRY_FEEDBACK`, Fallback
  `format!("translator error, retrying: {e}")`) steht in `worker.rs:303-314,360-402`
  und `pool.rs:505-511`. Fehler in der Klassifikation müssen heute an zwei Stellen
  gefixt werden und fallen still auseinander (seriell hält bei Infra-Faults,
  parallel bricht ab — das ist gewollt und muss erhalten bleiben).
- **Vorher/Nachher (Skizze):**

  ```rust
  // neu in pipeline/attempt.rs — reine Klassifikation, kein I/O
  pub(super) enum TranslatorFail {
      Retry { feedback: String, cause: &'static str },
      RateLimited,
      InfraHold,
      SalvageNeedsReview, // partial nicht leer → seriell: commit s. u.
      EmptyNeedsReview,
  }
  pub(super) fn classify_translator_fail(e: &TranslatorStreamError) -> TranslatorFail { /* … */ }

  // worker.rs (seriell): Klassifikation nutzen, InfraHold → hold_for_network wie gehabt
  match classify_translator_fail(&e) {
      TranslatorFail::Retry { feedback: fb, cause } => { /* emit + span.add_retry_cause(cause) */ }
      TranslatorFail::InfraHold => { /* unverändert: hold_for_network */ }
      TranslatorFail::RateLimited => return Ok(abort_on_rate_limit(..)),
      TranslatorFail::SalvageNeedsReview => { /* unverändert: strip + commit_chunk_needs_review */ }
      TranslatorFail::EmptyNeedsReview => { /* unverändert */ }
  }
  // pool.rs (parallel): dieselbe Klassifikation, InfraHold → aborted statt Hold
  ```
- **Aufwand/Risiko: L / M.** ~150 Zeilen Duplikat, aber die Pfade unterscheiden sich
  bewusst (Hold vs. Abort, Candidate-Präferenz, `result.out` vs. direkter Commit).
  Nur die Klassifikation + Feedback-Wahl extrahieren, die Steuerung bleibt je Pfad.
  Tests: `pipeline/tests.rs` deckt beide Pfade ab (vorher/nachher grün als Gate).

## F2 — Commit-Flush-Schleife wortwörtlich zweimal in `process_chapter_parallel`

- **Fundstelle:** `src/agents/pipeline/commit.rs:443-465` und `:469-491`
- **Befund:** Die Streaming-Flush-Schleife (`pop_contiguous_ready` → `gate` →
  Usage-Fold → `commit_parallel_chunk` → Abort-Bail) steht zweimal identisch im
  Code; der zweite Block ist nur der Drain nach Pool-Ende. Jede Änderung an der
  Commit-Semantik (z. B. Gate-Verhalten) muss doppelt gepflegt werden.
- **Vorher/Nachher:**

  ```rust
  async fn flush_ready(
      ctx: &PipelineCtx, acc: &mut Acc, chapter: u32,
      done: &mut BTreeMap<usize, ParallelChunkResult>, next: &mut usize,
      committed: &mut usize, commit_wd: &Watchdog,
  ) -> anyhow::Result<bool> { /* bisherige Schleife; false = Gate zu */ }

  // in der Pool-Loop:
  if !flush_ready(ctx, acc, chapter, &mut done, &mut next_commit_idx,
                  &mut committed, &commit_wd).await? {
      // ChapterStateChanged(Partial) + return Ok(false) unverändert an einer Stelle
  }
  // nach der Loop: derselbe Aufruf für den Tail-Drain
  ```
- **Aufwand/Risiko: S / niedrig.** Reine Extraktion, keine Semantikänderung;
  `pop_contiguous_ready` (commit.rs:173) bleibt unverändert.

## F3 — `filter_character_roster`: `to_lowercase()` pro Charakter statt einmal pro Chunk

- **Fundstelle:** `src/agents/pipeline/presync.rs:109-118` (Aufrufer:
  `src/agents/pipeline/snapshot.rs:96`, pro Chunk über
  `build_scoped_reference_ctx`)
- **Befund:** Die `mentions`-Closure ruft `text.to_lowercase()` bei **jedem**
  Charakter erneut auf — bis zu 40 Charaktere × 2 Texte (Chunk + Prev-Chunk) =
  80 Full-Text-Lowercasings pro Chunk, obwohl `filter_glossary_terms`
  (presync.rs:94) es korrekt einmal vormacht. Das ist der klarste vermeidbare
  Hot-Path-Aufwand in der Zone (wird pro Chunk/Attempt-Pfad gerechnet).
- **Vorher/Nachher:**

  ```rust
  // Vorher: mentions(c, text) lowercased text per c
  // Nachher:
  let chunk_lower = chunk_text.to_lowercase();
  let prev_lower: Option<String> = prev_chunk_text.map(str::to_lowercase);
  let mentions = |c: &Character| {
      let hit = |lower: &str, form: &str| term_in_chunk(lower, form.trim());
      let any = |lower: &str| {
          hit(lower, &c.jp_name)
              || c.aliases.iter().any(|a| hit(lower, a))
              || c.also_called.iter().any(|a| hit(lower, &a.jp))
      };
      any(&chunk_lower) || prev_lower.as_deref().is_some_and(any)
  };
  chars.iter().cloned().partition(|c| mentions(c))
  ```
- **Aufwand/Risiko: S / niedrig.** Identisches Ergebnis (Lowercase ist idempotent
  über denselben Text), nur die Closure-Form ändert sich. Verifiziert per
  `cargo test --locked pipeline` (Snapshot-Filter-Tests).

## F4 — Volltext-Klone auf Dispatch- und Event-Pfad (parallel) + `thought_process`-Klone

- **Fundstelle:** `src/agents/pipeline/commit.rs:319-335`,
  `src/agents/pipeline/pool.rs:92-93,145,258`, `src/agents/pipeline/worker.rs:581`
- **Befund:** Jeder parallel dispatchte Chunk kopiert seinen Volltext dreimal:
  `prev`/`next`-Text (`commit.rs:319-324`), der ganze `Chunk` (`commit.rs:335`),
  und der Worker klont den Chunk erneut in `ParallelChunkResult.chunk`
  (`pool.rs:145`). Zusätzlich klonen beide Pfade `thought_process` ins
  `TranslatorReturned`-Event (`pool.rs:258`, `worker.rs:581`), obwohl danach
  kein Pipeline-Code das Feld mehr liest (nur das Event trägt es) —
  `ThoughtProcess` ist `Default` (`src/model/types.rs:28-29`, nur gelesen).
- **Vorher/Nachher:**

  ```rust
  // commit.rs: Texte + Chunk als Arc einmal pro Chapter bauen,
  // Worker-Signaturen von Option<String>/Chunk auf Arc<str>/Arc<Chunk> umstellen
  // (nur pub(super) in pool.rs:88-122 betroffen):
  let texts: Vec<Arc<str>> = chunks.iter().map(|c| Arc::from(c.text.as_str())).collect();
  // … spawn mit texts[pos-1].clone(), texts[pos+1]…, Arc::new((*chunk).clone()) einmal statt pro Worker

  // pool.rs:258 / worker.rs:581 — Take statt Clone (Binding ggf. `mut` machen):
  thought_process: std::mem::take(&mut out.thought_process),
  ```
- **Aufwand/Risiko: M / M.** Arc-Umstellung berührt Worker-Signaturen und
  `ParallelChunkResult` (Feld `chunk` wird in `commit.rs:35,63,69` gelesen —
  `Arc<Chunk>` bleibt dort transparent nutzbar). Das `mem::take` ist S/niedrig,
  aber vorab grep-verifizieren, dass `result.out.thought_process` downstream
  wirklich niemand liest (Stand dieser Analyse: nur die zwei Events).
  Ehrliche Einordnung: Die Klone sind KB-Memcpys gegenüber Sekunden LLM-Zeit —
  Gewinn ist Allokations-Churn im Pool, kein Latenz-Wunder.

## F5 — `worker.rs` sprengt die 700-pure-LOC-Grenze (§2.2) mit einer ~1.035-Zeilen-Funktion

- **Fundstelle:** `src/agents/pipeline/worker.rs:105-1139`
  (`process_chunk_with_lookahead_inner`), Modul pure ≈1029 LOC;
  zweiter Verstoß: `src/agents/refine/tools.rs` pure ≈796 LOC (`dispatch_refine_tool`, tools.rs:17-838)
- **Befund:** Die serielle Attempt-Funktion enthält Translator-Fehlerbehandlung
  (~180 Z.), Gate + Selective-Review (~90 Z.), die komplette Reviewer-Retry-Loop
  (~185 Z., `worker.rs:760-943`) und den Commit-Pfad in einem Rumpf. AGENT.md §2.2
  verlangt ≤700 pure LOC und Submodule für Monolithen; `flow.rs` (656) und
  `presync.rs` (593) sind die nächsten Kandidaten. `worker.rs` ist der einzige
  harte Verstoß in der Pipeline-Zone.
- **Vorher/Nachher:**

  ```rust
  // pipeline/review.rs: Reviewer-Loop als eigene pub(super)-Funktion
  pub(super) async fn run_reviewer_attempts(
      ctx: &PipelineCtx, snapshot: &ChapterContextSnapshot, wd: &Watchdog,
      chapter: u32, chunk: &Chunk, attempt: u32, translated: &str,
      audit_findings: &[String], advisory: &[String], reference_ctx: &str,
      previous_translation: &[String], style_md: &str, bible_md: &str,
  ) -> anyhow::Result<(ReviewerOut, Usage)> { /* worker.rs:762-943 */ }
  // worker.rs:760 wird zu einem Aufruf; F1 nimmt zusätzlich den Fehlerblock auf.
  ```
- **Aufwand/Risiko: M / M.** Extraktion mit vielen Parametern (`#[allow(too_many_arguments)]`
  ist im Modul schon üblich); Watchdog-Pings (`wd.ping()`, `external_wait`) müssen
  positionsgleich bleiben. Gateway: bestehende Serien-Tests in `pipeline/tests.rs`.

## F6 — `german_stem_hit` normalisiert bei jedem Glossar-Term den ganzen Chunk neu (`ß→ss`)

- **Fundstelle:** `src/agents/pipeline/repair.rs:365-391` (Aufrufschleife `:334-360`),
  Endungsliste doppelt in `:379` und `:406`, Vec-Aufbau `:404-415`
- **Befund:** `missing_glossary_stems` läuft pro Term in `german_stem_hit` und
  erzeugt dort `hay_lower.replace('ß', "ss")` (repair.rs:390) — eine komplette
  Chunk-Kopie **pro Term** (bis 80 Terme/Changelog-Audit, <1-ms-Budget lt.
  AGENT.md §1). Dazu `stem.replace('ß',"ss")` zweimal (376, 382) und zwei
  `format!`-Vecs mit je 8 Strings pro Aufruf in `german_compound_hit`.
- **Vorher/Nachher:**

  ```rust
  const GERMAN_ENDINGS: &[&str] = &["e", "en", "em", "er", "es", "n", "s"];

  pub fn missing_glossary_stems(translated: &str, terms: &[GlossaryTerm]) -> Vec<String> {
      let hay = translated.to_lowercase();
      let hay_ss = hay.replace('ß', "ss"); // EINMAL pro Chunk
      // … german_stem_hit(&hay, &hay_ss, expected)
  }
  // german_stem_hit nimmt hay_ss als Parameter; german_compound_hit iteriert
  // GERMAN_ENDINGS lazy statt Vec<String> aufzubauen:
  let words_hit = std::iter::once(stem.as_str())
      .chain(GERMAN_ENDINGS.iter().map(|e| /* Prefix-Check ohne format! */));
  ```
  (Prefix-Check ohne `format!` gehe über `w.strip_prefix(stem)` + Endungs-Suffix-
  Prüfung — Semantik der Fugen-s-Liste in repair.rs:412-415 bleibt unverändert.)
- **Aufwand/Risiko: S–M / M.** ß/ss ist verhaltensrelevant (Audit-Genauigkeit);
  die Normalisierung darf nur gehoisted, nicht ersetzt werden. Bestehende
  Repair-Tests in `pipeline/tests.rs`/`guard`-Tests als Gate.

## F7 — AIMD-Druck wird über String-Präfixe signalisiert statt typisiert

- **Fundstelle:** `src/agents/pipeline/pool.rs:498,524` (Schreiben),
  `pool.rs:581-590` (`aimd_pressure_kind`), `src/agents/pipeline/commit.rs:350,371-387` (Lesen)
- **Befund:** `ParallelChunkResult.aborted: Option<String>` (pool.rs:81) trägt
  gleichzeitig die menschenlesbare Abort-Begründung (wird in `commit.rs:426` als
  `anyhow!` zum Kapitel-Abbruch) und das Maschinensignal: Der AIMD-Wrapper parst
  per `contains("rate-limited")` + `contains("rate limited")` aus dem Display-Text
  des Fehlers, ob 429- oder Stall-Druck vorliegt. Umbenennen des Präfixtexts in
  `pool.rs:498/524` bricht die AIMD-Steuerung still.
- **Vorher/Nachher:**

  ```rust
  pub(super) enum PressureKind { RateLimited429, Stall }
  pub(super) struct ParallelChunkResult {
      // …
      aborted: Option<String>,
      pressure: Option<PressureKind>, // neu, wird an der Fehlerquelle gesetzt
  }
  // pool.rs:496-498: if e.is_rate_limited() { result.pressure = Some(RateLimited429) }
  //                 else if e.is_infra_hold() { result.pressure = Some(Stall) }
  // commit.rs:350: if let Some(kind) = r.pressure { /* unverändert */ }
  ```
- **Aufwand/Risiko: S–M / M.** Die 429-vs-Stall-Unterscheidung muss an der Quelle
  aus `e.is_rate_limited()`/`is_infra_hold()` gesetzt werden (genau die Info, die
  heute erst aus dem gerenderten Fehlertext zurück-parsed wird). `aimd_pressure_kind`
  entfällt; der Reasoning-Text in `aborted` bleibt fürs Log/Abbruch-Anyhow.

## F8 — Pool-Guard-Repair: `errors.join` zweimal + volle Draft-Kopie ohne Not

- **Fundstelle:** `src/agents/pipeline/pool.rs:314-356` (Join `:319` und `:322`,
  Clone `:321`; Draft-Nutzung danach `:339-355` und `:410`)
- **Befund:** `errors.join("\n")` wird zweimal berechnet (ChunkRetry-Event und
  `findings`), und `let draft = out.translated_text.clone()` (pool.rs:321) kopiert
  den Volltext, obwohl `out` erst in den Repair-Ergebnis-Zweigen bewegt wird
  (pool.rs:429,457-463) — alle Nutzungen von `draft` (Span-Target, Repair-Prompt,
  Splice) liegen vor bzw. der Borrow endet vor dem Move (NLL).
- **Vorher/Nachher:**

  ```rust
  // Vorher:
  //   feedback: errors.join("\n") … let draft = out.translated_text.clone();
  //   let findings = errors.join("\n");
  // Nachher:
  let findings = errors.join("\n");
  ctx.tx.send(AppEvent::ChunkRetry { …, feedback: findings.clone() });
  let draft: &str = &out.translated_text;
  ```
- **Aufwand/Risiko: S / niedrig.** Ein Join statt zwei (die Event-Kopie bleibt,
  da das Event `String` besitzt); Borrow statt Clone des Drafts. Kompilierbarkeit
  von `splice_span_repair(&draft, …)` (pool.rs:410) vor dem `result.out = Some(out)`-Move
  sicherstellen (Borrow endet mit dem Call).

## F9 — Refine-Tools: sechs identische Ok/Err-Arme + zweimal derselbe atomare Schreibtail

- **Fundstelle:** `src/agents/refine/tools.rs:448-530` (Muster),
  `:583-595` und `:641-653` (identischer Tail)
- **Befund:** `set_recap`, `set_chapter_summary`, `set_synopsis`, `append_style_note`,
  `add_style_example`, `add_continuity_note` wiederholen wortgleich
  `match … { Ok(()) => { emit_edit(…); ToolResult::ok("…".to_string()) },
  Err(e) => ToolResult::err(format!("{tool} failed: {e}")) }`.
  Der `archive_chapter` + `spawn_blocking(atomic_write)`-Tail steht identisch in
  `edit_chapter` und `multi_edit_chapter` (inkl. Kommentar und Fehlertexten).
- **Vorher/Nachher:**

  ```rust
  fn finish(tx: &EventTx, kind: &str, summary: &str, label: &str,
            r: Result<(), impl std::fmt::Display>) -> ToolResult {
      match r {
          Ok(()) => { emit_edit(tx, kind, summary); ToolResult::ok(label.to_string()) }
          Err(e) => ToolResult::err(format!("{label} failed: {e}")),
      }
  }
  // Arme werden zu: finish(tx, "recap", "updated running recap", "set_recap", volume::set_recap(&w, &a.recap))
  async fn write_chapter_atomic(w: &Workspace, ch: u32, path: &Path, content: &str)
      -> Result<(), ToolResult> { /* archive + spawn_blocking, unverändert */ }
  ```
- **Aufwand/Risiko: S / niedrig.** Reine Textverdichtung (~60–80 Zeilen), Fehlertexte
  bleiben bytegleich (Tests in `refine/tests.rs` pinnen teils ToolResult-Texte).

## F10 — `TranslatorInput` klont Style/Bible/Referenz/Kontext bei jedem Attempt neu

- **Fundstelle:** `src/agents/pipeline/attempt.rs:450-464` (Konstruktor),
  Felddefinitionen `src/agents/runtime/translator.rs:19-39`
- **Befund:** `translator_input` wird pro Attempt (und pro Repair im Pool) gebaut
  und kopiert `style_md`, `bible_md`, `reference_ctx`, `prev/next`-Tails,
  `raw_chunk` und die `previous_translation`-Vec — alles Werte, die sich innerhalb
  eines Chunks nicht ändern (nur `feedback`/`attempt` variieren). Einziger
  Produktions-Konstruktor ist diese Funktion; `TranslatorInput` leitet
  `PartialEq/Eq` ab (Lookahead-Reuse-Vergleich, translator.rs:16-18).
- **Vorher/Nachher:**

  ```rust
  pub struct TranslatorInput {
      pub style_md: std::sync::Arc<str>,       // war String
      pub bible_md: std::sync::Arc<str>,
      pub reference_ctx: std::sync::Arc<str>,
      pub prev_source_tail: std::sync::Arc<str>,
      pub next_source_head: std::sync::Arc<str>,
      pub raw_chunk: std::sync::Arc<str>,
      // … Rest unverändert
  }
  // attempt.rs: style_md: Arc::from(snapshot.style_block()), … Rest gleich.
  ```
- **Aufwand/Risiko: M / M.** `Arc<str>`-Clone ist ein Refcount-Bump; `Eq` vergleicht
  weiterhin den Inhalt (Lookahead-Semantik erhalten). Berührt alle Test-Fixtures
  in `runtime/translator.rs:554ff` (mechanisch `.into()`), keine Fremdzone.
  Gewinn ist Allokations-Vermeidung pro Attempt, kein Prompt-Byte ändert sich.

## F11 — Kompletter Glossar-Blurb wird nur für seine Byte-Länge gerendert und weggeworfen

- **Fundstelle:** `src/agents/pipeline/attempt.rs:169-178` (Render `:171-172`),
  Log-Ausgabe `:83-93`
- **Befund:** `render_reference_ctx` rendert pro Chunk den **vollen** Glossar-Blurb,
  um nur `full_blurb_bytes` (eine Zahl in der Top-K-Gauge-Logzeile) zu füllen; der
  String wird sofort verworfen. Rendering ist String-Arbeit über alle matchenden
  Terme, pro Chunk und Attempt-Pfad.
- **Vorher/Nachher:** Entweder Gauge auf `matched_terms → injected_terms` ohne
  Byte-Differenz stutzen (ein `format!`-Feld + Logtext weniger), oder — falls die
  Gauge gebraucht wird — eine Längen-Variante des Renderers in der Workspace-Zone
  (`render_context_blurb…_len`), was diese Zone überschreitet und mit deren Owner
  abzustimmen ist.
- **Aufwand/Risiko: S / niedrig** (Stutzen) bzw. **M / niedrig** (Len-Renderer,
  fremde Zone). Einzige Verhaltensänderung: der Wortlaut einer Logzeile.

## F12 — `chunk_chapter` schätzt Tokenzahlen zweimal über dieselben Units

- **Fundstelle:** `src/agents/context/chunk.rs:70` (Summe) und `:102` (erneut im Pack-Loop);
  das Re-Estimate in `push_chunk` (`:209`) ist dagegen korrekt (nach `trim()`)
- **Befund:** Vor dem Packen wird `estimate_tokens` über alle Units summiert
  (`:70`), dann im Pack-Loop (`:101-102`) jede Unit ein zweites Mal geschätzt.
  `estimate_tokens` ist ein O(n)-Char-Scan (tokenize.rs, nur gelesen); bei
  Serien-Chapters ist das reine Doppelarbeit im Import-Pfad.
- **Vorher/Nachher:**

  ```rust
  let counts: Vec<usize> = units.iter().map(|u| estimate_tokens(u)).collect();
  let total: usize = counts.iter().sum();
  // … Bedingungen wie gehabt …
  for (unit, &unit_tokens) in units.into_iter().zip(&counts) { /* … */ }
  ```
- **Aufwand/Risiko: S / niedrig.** `push_chunk` (chunk.rs:202-215) bleibt
  unverändert (trim-matched Schätzung). Kein Export-Verhalten ändert sich.

## F13 — `german_address_mix` existiert zweimal, byteidentisch

- **Fundstelle:** `src/agents/pipeline/risk.rs:144-159` und
  `src/agents/pipeline/repair.rs:427-442` (Aufrufe: `risk.rs:113`, `repair.rs:65`)
- **Befund:** Dieselbe 16-Zeilen-Funktion (Sie/du-Wortlisten, Early-Exit) steht in
  zwei Pipeline-Modulen; Wortlisten-Updates (z. B. neue Anredeformen) müssen
  doppelt gepflegt werden und können divergieren.
- **Vorher/Nachher:**

  ```rust
  // repair.rs: `pub(super) fn german_address_mix(…)` (Signatur unverändert)
  // risk.rs: private Kopie löschen, stattdessen
  use super::repair::german_address_mix;
  ```
- **Aufwand/Risiko: S / niedrig.** Verbatim-Duplikat (per Diff geprüft); Import-Richtung
  entspricht der bestehenden `pipeline.rs`-Re-Export-Struktur (repair-Funktionen
  sind dort bereits gesammelt, `pipeline.rs:585`).

## F14 — `chunk_proper_nouns_covered` klont das ganze Lexikon, um es danach zu lowercasen

- **Fundstelle:** `src/agents/pipeline/presync.rs:401-423`
  (Aufrufer: `:514` pro Kapitel und `:675` pro Chunk im Metadata-Skip-Check)
- **Befund:** Alle `jp_term`/`jp_name`/`aliases` werden erst in eine
  `Vec<String>` geklont (`:407-413`) und dann in einer zweiten Iteration
  `trim().to_lowercase()` in eine neue `Vec<String>` gemappt (`:414-418`) —
  zwei Allokationen pro Eintrag, obwohl `glossary::load`/`characters::load`
  bereits besessene Werte liefern, die man direkt konsumieren könnte.
- **Vorher/Nachher:**

  ```rust
  let known: Vec<String> = glossary::load(ws).into_iter().map(|t| t.jp_term)
      .chain(characters::load(ws).into_iter()
          .flat_map(|c| std::iter::once(c.jp_name).chain(c.aliases)))
      .map(|k| k.trim().to_lowercase())
      .filter(|k| !k.is_empty())
      .collect();
  ```
- **Aufwand/Risiko: S / niedrig.** Ein Pass, null Zwischen-Klone; die
  `term_in_chunk`-Inflektionslogik (`:419-422`) bleibt unverändert.

## F15 — Test-only: derselbe `FakeBackend` viermal kopiert (System-One-Judgements)

- **Fundstelle (nur Tests):** `src/agents/guard/audit_judge.rs:145-218`,
  `src/agents/guard/review_gate.rs:338-388`, `src/agents/lexicon/entity_align.rs:201-256`,
  `src/agents/lexicon/reference_scope.rs:167-224`
- **Befund:** Vier Test-Module implementieren denselben `FakeBackend`
  (`answers: BTreeMap`, `calls: AtomicUsize`, `broken()`/`calls()`/`decide()` mit
  503-Fehlerpfad) inklusive `SystemOneHandle`-Fixture — zusammen ~200 Zeilen
  Test-Gerüst. Eine Änderung am `DecisionsBackend`-Vertrag muss vierfach
  nachgezogen werden.
- **Vorher/Nachher:** Ein gemeinsames `#[cfg(test)]`-Helfermodul in der Zone
  (z. B. `src/agents/test_support.rs`, von `agents/mod.rs` unter `cfg(test)`
  eingebunden) mit `FakeBackend::answering(&[(&str, Answer)])`, `broken()`,
  `calls()` und `handle(backend, SystemOne) -> (SystemOneHandle, Arc<FakeBackend>)`;
  die vier Testmodule behalten nur ihre fachlichen Fixtures.
- **Aufwand/Risiko: M / niedrig.** Reiner Test-Code; `DecisionsBackend` liegt in
  der LLM-Zone (nur gelesen) — das Fake selbst bleibt in der Agenten-Zone, keine
  Fremdzonen-Änderung nötig. Spart ~120 Zeilen und verhindert Drift.

---

## §2.3-Inventar (nur berichtet, nichts geändert)

Maßstab AGENT.md §2.3: keine `unwrap`/`expect` in Prod, kein `Mutex` über `.await`,
nur Idle-Watchdogs, keine Total-SSE-Timeouts.

**Kanonisches §2.3-Inventar für alle Zonen** (Scan B, D1): die zonenlokalen
§2.3-Abschnitte in `llm.md`, `data.md` und `app.md` verweisen hierher und
führen nur ihre zoneneigenen Befunde (Timeouts, Dir-Sync, SIGTERM u. a.).

- **`unwrap()` in Produktionscode: 0 Treffer** (produktiver Teil vor erstem
  `#[cfg(test)]` je Datei). Durchgängig `unwrap_or_else(|e| e.into_inner())` auf
  Mutex-Locks (Poison-Recovery) — konsistent.
- **`expect()` in Prod:** nur (a) statische Regex-`Lazy`-Initialisierer:
  `context/chunk.rs:32,178`, `context/continuity.rs:15,19`,
  `guard/audit/span.rs:13`, `guard/audit.rs:44,48,54`;
  (b) dokumentierte Invarianten: `context/chunk.rs:238` (Char-Boundary),
  `lexicon/entity_candidates.rs:124,127,136` („each slot visited once" —
  F15-artiges Slot-Muster, s. F15 ist davon getrennt zu sehen).
  Formal §2.3-widrig, faktisch Konstanten — kein Fix-Vorschlag in diesem Report.
- **`Mutex` über `.await`: kein Verstoß gefunden.** Alle geprüften
  `std::sync::Mutex`-Stellen (`pipeline/lookahead.rs:111-156` inkl. `poll_fn`
  mit explizitem Lock-Disziplin-Kommentar, `pipeline/watchdog.rs:247ff`,
  `refine/executor.rs:334`, `refine/session.rs:113-128`,
  `runtime/subagent.rs:270-373`) halten den Guard nur für synchrone
  Take/Push-Abschnitte; Sink-Locks in `lookahead.rs:55,75` ebenfalls.
- **Timeouts (Inventar):**
  - `pipeline/presync.rs:593-597` — Total-Cap 45 s über den ganzen
    Presync-Tool-Loop (`run_tool_loop`, mehrere Runden; Abbruch ist sauber,
    kein SSE-Stream-Timeout im engeren Sinn, AGENT.md §1 nennt die 45 s als
    Vertrag).
  - `pipeline/presync_structured.rs:192-202` — `tokio::time::timeout(cfg.timeout(), …)`
    über den gesamten strukturierten Call; der Kommentar (`:188-190`) nennt es
    „Idle guard", implementiert ist ein Total-Timeout über einen einzelnen
    Request. **Diskrepanz Kommentar/Implementierung — prüfen.**
  - `pipeline/commit.rs:408-418` — Stall-Guard (`max(30 s, loop_stall_secs)`)
    über `set.join_next()`; bei Auslösung `abort_all()` (killt gesunde Siblings,
    aber nur nach Ablauf ohne jeden Fortschritt — Pool-Ebene, kein Stream).
  - `refine/executor.rs:246` — Remaining-Deadline-Wait pro Subagent (bounded
    Collection, kein Stream-Timeout).
  - Serverseitig bleibt der SSE-Pfad selbst ohne Total-Timeout (Watchdog/Idle),
    konsistent zu AGENT.md §1.4.

## Bewusst kein Dedup (geprüft)

- **`slugify` ist zweimal NICHT dasselbe:** `lexicon/tools/ctx.rs:127-~150`
  (Unicode-`is_alphanumeric`, `trim()`, Fallback `"char"`) vs.
  `workspace::slugify` (`src/workspace/mod.rs:90-115`, nur ASCII), die
  `refine/tool_args.rs:248-250` nutzt. Character-IDs landen persistiert in
  `CHARACTERS.md` — ein Angleiche-Eingriff ändert neu erzeugte IDs (bzw. für
  JP-Namen bei der ASCII-Variante auf leer). Separates Thema mit
  Migrationsentscheidung, kein Cleanup nebenbei.
- Kleinere, unrankede Punkte (je 1–3 Zeilen, ohne eigenen Finding-Status):
  `parse_args` zweimal (`lexicon/tools/ctx.rs:236-242` vs.
  `refine/executor.rs:33-39`, nur Fehlerwortlaut verschieden);
  Distinct-Chars-Scan zweimal (`guard/audit/rules.rs:107-134`, Prädikat
  verschieden); `raw.chars().count()` über das ganze Kapitel zur
  Truncated-Prüfung (`pipeline/presync.rs:546` — `chars().nth(8000)` genügt);
  doppelte Listeneinträge `"deinem"` in `guard/audit/rules.rs:82-83`.

## Referenz

- `benches/m9_baselines.rs` misst AIMD-Transitions, Scheduler-Admission und
  Marker-/Prosa-Export — keinen der Hot Paths oben (Chunking/Audit/Presync).
  Falls F3/F6/F12 umgesetzt werden, wäre ein Audit-/Chunk-Bench-Baseline der
  natürliche Nachweis; heute existiert dafür kein Messpunkt in der Zone.
