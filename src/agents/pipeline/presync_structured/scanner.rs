//! Scanner-B LLM enrichment (S2): algorithmic `entity_scan` candidates are
//! adjudicated and attributed by one structured call per batch, then written
//! through the single presync apply path (`super::apply_delta_detailed`).
//!
//! Budget: at most [`SCANNER_MAX_BATCHES`] primary batches of
//! [`SCANNER_BATCH_SIZE`] candidates per chapter, and at most
//! [`SCANNER_VOLUME_MAX_BATCHES`] volume-wide for the S4 volume-first scan
//! (see [`run_volume_scan`]), each batch at most one re-batch of its
//! missing candidates. Candidates past a cap stay deferred — counted in
//! the log (never silently dropped) and picked up by the next presync
//! run that re-scans their chapter: the chapter presync re-scans its raw
//! text, so a volume-deferred surface re-enters enrichment at its own
//! chapter's presync (at the latest).
//!
//! Failure discipline mirrors the scanner chain: an LLM error or a
//! window lapse aborts enrichment (`failed`), logs, and resolves idle — no
//! retries beyond the single reconciliation re-batch and no hold loop. The
//! ≤2-tool-round metadata-turn budget (guarantee #6) is untouched: these
//! are single-shot calls in the presync phase, like the window extraction
//! in `super::window_scan` (the former G8 single-shot pre-sync was removed
//! in R1; scanner enrichment is the only enrichment path now).

use std::collections::{BTreeMap, HashSet};
use std::time::Duration;

use super::super::style_refine::style_block_for;
use super::super::{PipelineCtx, bible_for};
use super::{PreSyncDelta, apply_delta_detailed, presync_schema};
use crate::agents::context::entity_scan::{ScannedCandidate, aggregate_volume, scan_chapter};
use crate::agents::prompts::{orchestrator_system_for_source_domain, with_style_bible_block};
use crate::llm::client::LlmClient;
use crate::llm::structured::chat_structured;
use crate::llm::translation_memory::hash_fields;
use crate::llm::{ChatRequest, Message, Usage};
use crate::model::{AgentModel, AppEvent, GlossaryTerm, LogLevel, TranslatorOut};
use crate::workspace::{Workspace, characters, glossary};

/// Candidates per scanner LLM call.
pub(in crate::agents::pipeline) const SCANNER_BATCH_SIZE: usize = 40;
/// Primary batches per chapter (S4: the per-chapter scanner keeps its
/// 40×3 ceiling for late arrivals the volume scan did not see).
pub(in crate::agents::pipeline) const SCANNER_MAX_BATCHES: usize = 3;
/// Primary batches for the volume-wide S4 scan: 13 × 40 = 520 candidates
/// (~500) per volume. A typical volume's unique name surface stays well
/// below that; volumes past it defer the surplus (counted, then picked
/// up by the per-chapter presync re-scan) instead of spending unbounded
/// calls before chapter 1.
pub(in crate::agents::pipeline) const SCANNER_VOLUME_MAX_BATCHES: usize = 13;
/// Primary windows for the volume-first window scan (E2): 50 × 6000 chars
/// ≈ 300k chars of extraction before chapter 1 — the window analogue of
/// [`SCANNER_VOLUME_MAX_BATCHES`]. Windows past the budget are never
/// called; they count as `windows_deferred` and re-enter when their
/// chapter's presync window-scans it again (batch-deferred semantics).
pub(in crate::agents::pipeline) const SCANNER_VOLUME_MAX_WINDOWS: usize = 50;
/// Per-presync total-call guardrail (P2) for the volume scan: the sum of
/// the stage caps above (50 windows + 13 classification batches + 13
/// enrichment primary batches = 76) as a pure safety ceiling in counted
/// `ScannerOutcome.calls`. Stages past the ceiling defer their rest
/// (never a failure; re-entry via the chapter presync), so the ceiling
/// only stops pathological spend, never clean work.
pub(in crate::agents::pipeline) const SCANNER_VOLUME_MAX_CALLS: usize = 76;
/// Chapter-presync analogue: the chapter path caps classification and
/// enrichment at 3 batches each and window-only extraction at
/// [`SCANNER_CHAPTER_MAX_WINDOWS`] windows, so 20 counted calls bound
/// one chapter presync to the same order of magnitude as the volume
/// guardrail instead of a single chapter's window count. Deferred
/// windows/candidates re-enter on the next presync of that chapter
/// (the S3 done-cache keeps the successes).
pub(in crate::agents::pipeline) const SCANNER_CHAPTER_MAX_CALLS: usize = 20;
/// Windows per window-only chapter presync (E1 chapter path): the
/// per-chapter share of the [`SCANNER_VOLUME_MAX_WINDOWS`] volume
/// budget — the volume scan seeds the whole volume up front, a
/// chapter presync only tops up its own chapter, so it gets the
/// smaller cap (the union chapter path's 20-counted-call order).
/// Windows past the cap count as `windows_deferred`, never called;
/// the S3 done-cache re-enters them on the next presync run.
pub(in crate::agents::pipeline) const SCANNER_CHAPTER_MAX_WINDOWS: usize = 20;
/// Format version bound into [`volume_scan_fingerprint`] (`DIGEST_VERSION`
/// pattern): bumping it invalidates every stored scan fingerprint once.
const VOLUME_SCAN_VERSION: u32 = 2;
/// Evidence snippets forwarded per candidate (the scanner keeps ≤3).
const SCANNER_EVIDENCE_PER_CANDIDATE: usize = 2;

/// Per-batch reconciliation counters (primary batch + its one re-batch).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::agents::pipeline) struct BatchReport {
    /// Candidates sent in the primary batch.
    pub sent: usize,
    /// Sent candidates the LLM returned an entry for (any confidence).
    pub returned: usize,
    /// Entries written (primary + re-batch).
    pub applied: usize,
    /// Returned entries withheld below the confidence threshold.
    pub below_confidence: usize,
    /// Returned entries the apply path refused (either store).
    pub refused: usize,
    /// Candidates sent in the single re-batch.
    pub rebached: usize,
    /// Candidates still missing after the re-batch (counted, dropped here;
    /// a later presync run re-scans the chapter text).
    pub discarded: usize,
}

/// What one scanner-enrichment run did, for the presync wiring + logs.
#[derive(Debug, Clone, Default)]
pub(in crate::agents::pipeline) struct ScannerOutcome {
    pub applied: usize,
    /// Unique candidates actually sent (primary batches only).
    pub sent: usize,
    /// Candidates filtered before any LLM spend (already known surfaces).
    pub deduped: usize,
    /// Unknown candidates past the batch budget, left for the next run.
    pub deferred: usize,
    /// Lowercased surfaces the LLM resolved this run (returned in a
    /// batch, applied or below the confidence threshold, or still
    /// missing after the single re-batch): resolved for the covered
    /// gate, unlike deferred/failed candidates which stay unresolved.
    /// Applied surfaces are also known via the roster; listing them is
    /// harmless.
    pub adjudicated_surfaces: Vec<String>,
    pub below_confidence: usize,
    /// Entries refused by the apply path (both stores).
    pub refused: usize,
    pub rebached: usize,
    pub discarded: usize,
    /// Window-scan (E1) spans rejected by verbatim reconciliation.
    pub dropped_hallucinated: usize,
    /// Window-scan entries with a verbatim span but an empty lemma.
    pub dropped_invalid: usize,
    /// Window-scan entries past the per-window cap of 64.
    pub truncated: usize,
    /// Window-scan windows processed (E1 paths only).
    pub windows: usize,
    /// Window-scan windows past the volume budget, never called (E2).
    pub windows_deferred: usize,
    /// Window-scan windows skipped because their salted hash is already
    /// persisted as done (S3); they consume no volume budget and no call.
    pub windows_cached: usize,
    /// Salted hashes of windows whose extraction completed this run,
    /// per chapter (S3 persist set; failed windows are excluded).
    pub window_done: BTreeMap<u32, Vec<String>>,
    /// Window-scan windows that failed after their one retry.
    pub failed_windows: usize,
    /// NFC-casefolded keys of every accepted extraction span + lemma
    /// (E3 union reconciliation set; duplicates possible).
    pub window_surfaces: Vec<String>,
    /// Algorithmic candidates the extraction already delivered (E3).
    pub union_confirmed: usize,
    /// Neutral classification calls made (E3, subset of `calls`).
    pub classification_calls: usize,
    /// Candidates the classification accepted into enrichment (E3).
    pub classification_accepted: usize,
    /// Candidates dropped by classification: `entity=false`, missing
    /// answer, or a span failing the verbatim check (E3).
    pub dropped_classification: usize,
    /// Candidates past the classification batch budget (E3); also
    /// folded into `deferred`.
    pub classification_deferred: usize,
    /// Classification verdicts replayed from the restart cache (W4):
    /// resolved candidates that spent no classification call.
    pub classification_cached: usize,
    /// Salted hashes of windows that completed successfully this run
    /// (S3; plan-time hashes of failed/deferred windows are not kept).
    pub window_hashes: Vec<String>,
    /// LLM calls made (primary + re-batches).
    pub calls: usize,
    pub usage: Usage,
    /// An LLM error/timeout aborted enrichment (idle semantics).
    pub failed: bool,
    pub batches: Vec<BatchReport>,
}

impl ScannerOutcome {
    /// Whether this run should fold into the presync outcome as spent:
    /// any call that was not a failure, or any applied entry (earlier
    /// batches may have landed before a later failure).
    pub(in crate::agents::pipeline) fn spent(&self) -> bool {
        self.calls > 0 && (self.applied > 0 || !self.failed)
    }
}

/// Lowercased known surfaces: roster `jp_name`/aliases + glossary `jp_term`.
pub(super) fn known_surfaces(ws: &Workspace) -> Vec<String> {
    glossary::load(ws)
        .into_iter()
        .map(|t| t.jp_term)
        .chain(
            characters::load(ws)
                .into_iter()
                .flat_map(|c| std::iter::once(c.jp_name).chain(c.aliases)),
        )
        .map(|k| k.trim().to_lowercase())
        .filter(|k| !k.is_empty())
        .collect()
}

/// Inverted `covered_candidates` inner loop: a candidate is known when a
/// known surface equals it (lowercased) or matches it as a chunk term
/// (the same inflection-tolerant test the G5 gate uses).
pub(super) fn surface_known(surface: &str, known: &[String]) -> bool {
    let lower = surface.trim().to_lowercase();
    if lower.is_empty() {
        return true;
    }
    known
        .iter()
        .any(|k| k == &lower || glossary::term_in_chunk(&lower, k))
}

fn batch_prompt(batch: &[ScannedCandidate]) -> String {
    let mut lines = String::new();
    for (i, c) in batch.iter().enumerate() {
        let evidence = c
            .evidence
            .iter()
            .take(SCANNER_EVIDENCE_PER_CANDIDATE)
            .cloned()
            .collect::<Vec<_>>()
            .join(" / ");
        lines.push_str(&format!(
            "{}. surface={:?} frequency={} first_chapter={:?} evidence={:?}\n",
            i + 1,
            c.surface,
            c.frequency,
            c.first_chapter,
            evidence
        ));
    }
    format!(
        "Adjudicate each candidate surface below and return strict JSON (no prose) in the presync_delta shape (new_characters / new_terms). Include ONLY candidates that are real named entities; omit every candidate that is not a real name. For each included candidate fill every schema field: kind (character|deity|religion|location|organization|item|title|other), confidence (0..1, your certainty this is a real entity with these attributes), translated_name/translated_term in the target language (carry the surface over only when that is the correct rendering), romaji, gender, honorific, speech_style, notes, gloss and aliases (variants incl. the bare given name; empty when none). Person kinds (character, deity) go in new_characters, all other kinds in new_terms. Use each surface verbatim as name/jp_term and return exactly one entry per real candidate.\nCandidates:\n{lines}"
    )
}

/// One structured scanner call + apply. `Err(())` is the idle shape: parse
/// failure, client error, or window lapse — the caller stops enrichment.
async fn send_batch(
    client: &dyn LlmClient,
    model: &AgentModel,
    ws: &Workspace,
    chapter: u32,
    batch: &[ScannedCandidate],
    system: &str,
    window: Duration,
) -> Result<(super::ApplyReport, Usage), ()> {
    let req = ChatRequest {
        model: model.model.clone(),
        messages: vec![
            Message::system(system.to_string()),
            Message::user(batch_prompt(batch)),
        ],
        temperature: Some(0.2),
        reasoning: model.reasoning_param(),
        ..ChatRequest::default()
    };
    let capped = tokio::time::timeout(
        window,
        crate::debug::calls::with_scope(
            Some(crate::debug::bus::DebugScope::new("scanner-enrichment").with_chapter(chapter)),
            chat_structured::<PreSyncDelta>(client, req, "scanner_delta", presync_schema(), 0),
        ),
    )
    .await;
    match capped {
        Ok(Ok((delta, usage))) => Ok((apply_delta_detailed(ws, chapter, &delta), usage)),
        _ => Err(()),
    }
}

fn missing_candidates<'a>(
    batch: &'a [ScannedCandidate],
    returned: &HashSet<String>,
) -> Vec<&'a ScannedCandidate> {
    batch
        .iter()
        .filter(|c| !returned.contains(&c.surface.trim().to_lowercase()))
        .collect()
}

/// Enrichment core over already-scanned candidates (client injected, like
/// the prepass mock pattern): dedup against the workspace surfaces first,
/// then primary batches of ≤40 (at most `max_batches`) with one
/// reconciliation re-batch each. Batches never mix `first_chapter`
/// values, so the apply path stamps each entry with its own first-seen
/// chapter (the volume scan feeds mixed chapters in one run).
#[allow(clippy::too_many_arguments)]
pub(super) async fn enrich_candidates_capped(
    client: &dyn LlmClient,
    model: &AgentModel,
    ws: &Workspace,
    chapter: u32,
    candidates: &[ScannedCandidate],
    system: &str,
    window: Duration,
    max_batches: usize,
) -> ScannerOutcome {
    let mut outcome = ScannerOutcome::default();
    let known = known_surfaces(ws);
    let mut unknown: Vec<ScannedCandidate> = Vec::with_capacity(candidates.len());
    for c in candidates {
        if surface_known(&c.surface, &known) {
            outcome.deduped += 1;
        } else {
            unknown.push(c.clone());
        }
    }
    let unknown_total = unknown.len();
    // Group consecutive candidates by first-seen chapter into ≤40
    // batches (candidates arrive ordered by first chapter from
    // `aggregate_volume`, or single-chapter from a chapter scan).
    let mut batches: Vec<(u32, Vec<ScannedCandidate>)> = Vec::new();
    for cand in unknown {
        let ch = cand.first_chapter.unwrap_or(chapter);
        match batches.last_mut() {
            Some((last_ch, group)) if *last_ch == ch && group.len() < SCANNER_BATCH_SIZE => {
                group.push(cand);
            }
            _ => batches.push((ch, vec![cand])),
        }
    }
    batches.truncate(max_batches);
    outcome.sent = batches.iter().map(|(_, b)| b.len()).sum();
    outcome.deferred = unknown_total.saturating_sub(outcome.sent);

    for (batch_chapter, batch) in &batches {
        let mut report = BatchReport {
            sent: batch.len(),
            ..BatchReport::default()
        };
        let (applied_report, usage) =
            match send_batch(client, model, ws, *batch_chapter, batch, system, window).await {
                Ok(pair) => pair,
                Err(()) => {
                    outcome.failed = true;
                    outcome.batches.push(report);
                    break;
                }
            };
        outcome.calls += 1;
        outcome.usage.add(&usage);
        let returned: HashSet<String> = applied_report.returned_surfaces.iter().cloned().collect();
        report.returned = batch
            .iter()
            .filter(|c| returned.contains(&c.surface.trim().to_lowercase()))
            .count();
        report.applied = applied_report.applied;
        report.below_confidence = applied_report.below_confidence;
        report.refused = applied_report.refused;
        outcome.applied += report.applied;
        outcome.below_confidence += report.below_confidence;
        outcome.refused += report.refused;
        for c in batch {
            let lower = c.surface.trim().to_lowercase();
            if returned.contains(&lower) {
                outcome.adjudicated_surfaces.push(lower);
            }
        }

        // Reconciliation: candidates the LLM never returned get exactly
        // one bounded re-batch; still-missing ones are counted discarded.
        let missing: Vec<ScannedCandidate> = missing_candidates(batch, &returned)
            .into_iter()
            .cloned()
            .collect();
        if !missing.is_empty() {
            report.rebached = missing.len();
            outcome.rebached += report.rebached;
            match send_batch(client, model, ws, *batch_chapter, &missing, system, window).await {
                Ok((rebatch_report, usage)) => {
                    outcome.calls += 1;
                    outcome.usage.add(&usage);
                    report.applied += rebatch_report.applied;
                    report.below_confidence += rebatch_report.below_confidence;
                    report.refused += rebatch_report.refused;
                    outcome.applied += rebatch_report.applied;
                    outcome.below_confidence += rebatch_report.below_confidence;
                    outcome.refused += rebatch_report.refused;
                    let returned2: HashSet<String> =
                        rebatch_report.returned_surfaces.iter().cloned().collect();
                    let still_missing: Vec<&ScannedCandidate> =
                        missing_candidates(&missing, &returned2);
                    let still_missing_len = still_missing.len();
                    for c in &missing {
                        let lower = c.surface.trim().to_lowercase();
                        if returned2.contains(&lower) {
                            outcome.adjudicated_surfaces.push(lower);
                        }
                    }
                    for c in still_missing {
                        outcome
                            .adjudicated_surfaces
                            .push(c.surface.trim().to_lowercase());
                    }
                    report.returned += missing.len() - still_missing_len;
                    report.discarded = still_missing_len;
                    outcome.discarded += report.discarded;
                }
                Err(()) => {
                    outcome.failed = true;
                    report.discarded = missing.len();
                    outcome.discarded += report.discarded;
                    outcome.batches.push(report);
                    break;
                }
            }
        }
        outcome.batches.push(report);
    }
    outcome
}

/// Per-chapter enrichment core (40×3 ceiling, Scanner B semantics).
#[allow(clippy::too_many_arguments)]
#[allow(dead_code)] // E3: production goes through the union; tests pin this core.
pub(super) async fn enrich_candidates(
    client: &dyn LlmClient,
    model: &AgentModel,
    ws: &Workspace,
    chapter: u32,
    candidates: &[ScannedCandidate],
    system: &str,
    window: Duration,
) -> ScannerOutcome {
    enrich_candidates_capped(
        client,
        model,
        ws,
        chapter,
        candidates,
        system,
        window,
        SCANNER_MAX_BATCHES,
    )
    .await
}
/// Per-batch reconciliation counter lines shared by the enrichment,
/// union and volume wrappers (`{prefix} batch N: ...`).
pub(super) fn log_batch_reports(ctx: &PipelineCtx, prefix: &str, batches: &[BatchReport]) {
    for (i, b) in batches.iter().enumerate() {
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Info,
            msg: format!(
                "{prefix} batch {}: sent={} returned={} applied={} below_confidence={} refused={} rebached={} discarded={}",
                i + 1,
                b.sent,
                b.returned,
                b.applied,
                b.below_confidence,
                b.refused,
                b.rebached,
                b.discarded
            ),
        });
    }
}

/// Presync wiring (Scanner B): enrich already-scanned candidates, log
/// per-batch + summary counters. `enabled` is the caller's
/// `structured_presync_enabled()` result — the same kill switch as the
/// structured pre-sync, passed in so the gate is testable without
/// mutating process env in the parallel test binary; off means zero
/// calls. The caller owns the scan so the covered gate (S5) can reuse
/// the same candidate list instead of re-deriving it.
#[allow(dead_code)] // E3: production goes through the union; tests pin this wiring.
pub(in crate::agents::pipeline) async fn run_scanner_enrichment_for(
    ctx: &PipelineCtx,
    chapter: u32,
    candidates: &[ScannedCandidate],
    enabled: bool,
) -> ScannerOutcome {
    if !enabled {
        return ScannerOutcome::default();
    }
    let orch_client = match ctx.client_for(&ctx.models.orchestrator) {
        Ok(c) => c,
        Err(e) => {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!("chapter {chapter}: scanner-enrichment skipped: {e}"),
            });
            return ScannerOutcome {
                failed: true,
                ..ScannerOutcome::default()
            };
        }
    };
    let system = with_style_bible_block(
        &orchestrator_system_for_source_domain(
            ctx.target_language,
            ctx.source_language,
            ctx.domain_profile(),
        ),
        &style_block_for(&ctx.ws, ctx.target_language),
        &bible_for(ctx),
    );
    // Background lane, like the structured pre-sync: never head-blocks,
    // and bounded by `cfg.timeout()` — a lane held past the budget
    // resolves to the same failed/skip outcome as a missing client.
    let Some(_lane_guard) =
        crate::llm::client::background_guard_timeout(orch_client.as_ref(), ctx.cfg.timeout()).await
    else {
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Warn,
            msg: format!(
                "chapter {chapter}: scanner-enrichment skipped after {}s (background lane busy); structured pre-sync / per-chunk turns catch up",
                ctx.cfg.timeout().as_secs()
            ),
        });
        return ScannerOutcome {
            failed: true,
            ..ScannerOutcome::default()
        };
    };
    let outcome = enrich_candidates(
        orch_client.as_ref(),
        &ctx.models.orchestrator,
        &ctx.ws,
        chapter,
        candidates,
        &system,
        ctx.cfg.timeout(),
    )
    .await;
    log_batch_reports(
        ctx,
        &format!("chapter {chapter}: scanner-enrichment"),
        &outcome.batches,
    );
    if outcome.failed {
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Warn,
            msg: format!(
                "chapter {chapter}: scanner-enrichment unusable (applied={}); structured pre-sync / per-chunk turns catch up",
                outcome.applied
            ),
        });
    }
    ctx.tx.send(AppEvent::Log {
        level: LogLevel::Info,
        msg: format!(
            "chapter {chapter}: scanner-enrichment: candidates={} deduped={} sent={} applied={} below_confidence={} refused={} rebached={} discarded={} deferred={} calls={}",
            candidates.len(),
            outcome.deduped,
            outcome.sent,
            outcome.applied,
            outcome.below_confidence,
            outcome.refused,
            outcome.rebached,
            outcome.discarded,
            outcome.deferred,
            outcome.calls
        ),
    });
    outcome
}

/// Chapter numbers with a `raw/ch_NNN.md` source in this volume, ascending.
fn volume_raw_chapters(ws: &Workspace) -> Vec<u32> {
    let raw_dir = ws.vol_dir.join("raw");
    let Ok(entries) = std::fs::read_dir(&raw_dir) else {
        return Vec::new();
    };
    let mut chapters: Vec<u32> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name();
            let digits = name.to_str()?.strip_prefix("ch_")?.strip_suffix(".md")?;
            if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            digits.parse::<u32>().ok()
        })
        .collect();
    chapters.sort_unstable();
    chapters.dedup();
    chapters
}

/// Item-91 S4 fingerprint over the scan-scope chapters ((number,
/// content hash) pairs, ascending — the `digests_fingerprint` Bible
/// pattern applied to the texts read for this scan). V2: the hash
/// covers the queue-scoped chapter set, not the whole volume, so a
/// stored v1 marker (whole-volume scope) never compares equal and
/// invalidates itself once.
fn volume_scan_fingerprint(texts: &[(u32, String)]) -> String {
    let mut owned: Vec<String> = vec![
        "shoya-volume-scan-v2".to_string(),
        VOLUME_SCAN_VERSION.to_string(),
    ];
    for (chapter, text) in texts {
        owned.push(chapter.to_string());
        owned.push(hash_fields(&["shoya-volume-scan-chapter-v2", text]));
    }
    let fields: Vec<&str> = owned.iter().map(String::as_str).collect();
    hash_fields(&fields)
}

/// S4 marker: only a clean, complete outcome may mark the current
/// fingerprint done. Failed or partially deferred runs (batch, window
/// or classification surplus re-enters via chapter presync by design)
/// and runs with an unreadable chapter never mark — the next run
/// re-scans instead of trusting a partial result. Item 91: the
/// fingerprint covers the whole queue scope; a delta run (covered
/// chapters partitioned out before the scan) marks it when the delta
/// run itself is deferred-free, the covered remainder already having
/// persisted window progress. A fully covered scope returns before
/// any run and never marks here.
fn mark_volume_scan_done(
    ws: &Workspace,
    fingerprint: &str,
    incomplete: bool,
    outcome: &ScannerOutcome,
) {
    if !incomplete && !outcome.failed && outcome.windows_deferred == 0 && outcome.deferred == 0 {
        let _ = crate::workspace::volume::set_volume_scan_fingerprint(ws, fingerprint);
    }
}

/// Item-91 S4 volume-first scan over the queue-scoped chapters (see
/// `super::scan_scope`): algorithmically scan the scope's
/// `raw/ch_*.md` texts (CPU-only, no sampling loss), aggregate by
/// surface with `first_seen_chapter`, dedup against roster/glossary,
/// then LLM-enrich the scope-unique unknown candidates under the
/// volume-wide batch ceiling ([`SCANNER_VOLUME_MAX_BATCHES`]).
/// Survivors past the ceiling stay deferred (counted here + in the
/// summary log) and re-enter via their own chapter's presync re-scan.
/// Best-effort: any failure logs and resolves to the partial outcome
/// — the caller folds spend and the first queued chapter proceeds
/// with the existing roster. `enabled` is the caller's kill-switch
/// result (off = zero calls, zero scan).
pub(in crate::agents::pipeline) async fn run_volume_scan(
    ctx: &PipelineCtx,
    enabled: bool,
) -> ScannerOutcome {
    if !enabled {
        return ScannerOutcome::default();
    }
    let vol = ctx.vol_number();
    let orch_client = match ctx.client_for(&ctx.models.orchestrator) {
        Ok(c) => c,
        Err(e) => {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!("volume {vol}: volume-scan skipped: {e}"),
            });
            return ScannerOutcome {
                failed: true,
                ..ScannerOutcome::default()
            };
        }
    };
    // Item 91: only the queued chapters enter the scan (a complete
    // queue = every raw chapter, unchanged behaviour; an empty queue
    // falls back to the full volume — see `super::scan_scope`).
    let scope_chapters = super::scan_scope::scope_chapters(
        &super::scan_scope::queue_chapters_for_volume(ctx),
        &volume_raw_chapters(&ctx.ws),
    );
    let mut texts: Vec<(u32, String)> = Vec::new();
    let mut incomplete = false;
    for chapter in scope_chapters {
        match std::fs::read_to_string(ctx.ws.raw(chapter)) {
            Ok(text) => texts.push((chapter, text)),
            Err(e) => {
                incomplete = true;
                ctx.tx.send(AppEvent::Log {
                    level: LogLevel::Warn,
                    msg: format!(
                        "volume {vol}: volume-scan: chapter {chapter} unreadable ({e}), skipped"
                    ),
                });
            }
        }
    }
    // S4 fingerprint gate: the marker is only ever stored after a clean,
    // non-deferred outcome (see `mark_volume_scan_done`), so equality
    // with the fingerprint of the texts just read means the last
    // complete scan already covered exactly these raws — skip, 0 calls.
    let fingerprint = volume_scan_fingerprint(&texts);
    if crate::workspace::volume::load(&ctx.ws).volume_scan_fingerprint == fingerprint {
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Info,
            msg: format!(
                "volume {vol}: volume-scan skipped: raw chapters unchanged since last scan"
            ),
        });
        return ScannerOutcome::default();
    }
    // Item 91 progress partition: the S3 done-cache already persists
    // every completed window (per chapter, atomic VOLUME.md write via
    // `persist_window_done`/`flush_chapter`), so resume progress is
    // derived from it — chapters whose windows are all done never
    // re-enter this scan (no window, classification or enrichment
    // spend for them), and only the uncovered delta runs. Deferred
    // windows are by construction not in the cache, so they re-enter
    // here; the fingerprint gate above keeps its semantics (only a
    // deferred-free run marks), and a fully covered scope returns
    // before any mark — partial progress alone never sets it.
    let done_hashes = super::window_scan::window_done_hashes(
        &ctx.ws,
        &texts
            .iter()
            .map(|(chapter, _)| *chapter)
            .collect::<Vec<_>>(),
    );
    let covered = super::scan_scope::covered_chapters(ctx, &texts, &done_hashes);
    // Horizon: contiguous covered prefix within this scope (derived
    // from the same persisted progress; the per-chapter partition
    // below is the decision, the horizon is its human-readable
    // summary — a resume inside the horizon scans nothing, a queue
    // past it scans only its uncovered chapters, never from 1).
    let scope_numbers: Vec<u32> = texts.iter().map(|(chapter, _)| *chapter).collect();
    let horizon = super::scan_scope::horizon_prefix(&scope_numbers, &covered);
    let horizon_label = horizon.map_or_else(|| "none".to_string(), |h| h.to_string());
    let texts: Vec<(u32, String)> = texts
        .into_iter()
        .filter(|(chapter, _)| !covered.contains(chapter))
        .collect();
    if texts.is_empty() && !covered.is_empty() {
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Info,
            msg: format!(
                "volume {vol}: volume-scan skipped: queued chapters covered by persisted window progress ({} chapter(s), scope horizon {horizon_label}); deferred surplus re-enters via chapter presync",
                covered.len()
            ),
        });
        return ScannerOutcome::default();
    }
    if !covered.is_empty() {
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Info,
            msg: format!(
                "volume {vol}: volume-scan: {} chapter(s) already covered by persisted window progress (scope horizon {horizon_label}), scanning {} uncovered chapter(s)",
                covered.len(),
                texts.len()
            ),
        });
    }
    // Run-phase marker: past the fingerprint gate this pass really
    // spends window/union calls (potentially minutes) before any
    // chapter event exists, so the TUI/debug status must show an
    // active scan instead of idle. The guard pairs Started/Finished
    // on every return below (scannerless, lane-busy, abort).
    let _phase_guard = super::super::presync::PresyncPhaseGuard::new(ctx, None);
    // E1: scannerless languages have no algorithmic candidates;
    // extract from the raw texts by LLM windows instead (the same
    // entry point, gating and outcome shape as the scan below).
    // P0/S3 (Q5): the branch decision samples the first up to 3
    // chapters — scannerless only when every sampled chapter is
    // scannerless. A mixed-script volume falls through to the union
    // path, whose first step (window extraction) runs for all
    // chapters anyway, so union is the mixed-script-safe default;
    // deciding by chapter 1 alone would misroute later chapters.
    let scannerless_sample = !texts.is_empty()
        && texts
            .iter()
            .take(3)
            .all(|(_, text)| super::window_scan::is_scannerless_text(ctx.source_language, text));
    if scannerless_sample {
        drop(orch_client);
        let outcome = super::window_scan::run_window_scan_volume(ctx, enabled, &texts).await;
        if outcome.failed {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!(
                    "volume {vol}: volume-scan unusable (applied={}); chapter presync proceeds with the existing roster",
                    outcome.applied
                ),
            });
        }
        mark_volume_scan_done(&ctx.ws, &fingerprint, incomplete, &outcome);
        return outcome;
    }
    let per_chapter: Vec<(u32, Vec<ScannedCandidate>)> = texts
        .iter()
        .map(|(chapter, text)| (*chapter, scan_chapter(text, ctx.source_language, *chapter)))
        .collect();
    let candidates = aggregate_volume(per_chapter);
    let system = with_style_bible_block(
        &orchestrator_system_for_source_domain(
            ctx.target_language,
            ctx.source_language,
            ctx.domain_profile(),
        ),
        &style_block_for(&ctx.ws, ctx.target_language),
        &bible_for(ctx),
    );
    // E3: scanner languages run the union — window extraction over
    // every raw text (E2 window budget), algorithmic candidates
    // reconciled against it, unconfirmed candidates screened by the
    // neutral classification (volume batch ceiling), accepted ones
    // enriched below. Scannerless languages returned above.
    let window_system = match texts.first() {
        Some((_, text)) => {
            let code = ctx.source_language.resolve_for_text(text);
            super::window_scan::window_system_prompt(&code, ctx.target_language.label())
        }
        None => String::new(),
    };
    // Background lane, like the structured pre-sync: never head-blocks,
    // bounded by `cfg.timeout()` like the chapter scanner above.
    let Some(_lane_guard) =
        crate::llm::client::background_guard_timeout(orch_client.as_ref(), ctx.cfg.timeout()).await
    else {
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Warn,
            msg: format!(
                "volume {vol}: volume-scan skipped after {}s (background lane busy); chapter presync proceeds with the existing roster",
                ctx.cfg.timeout().as_secs()
            ),
        });
        return ScannerOutcome {
            failed: true,
            ..ScannerOutcome::default()
        };
    };
    let first_chapter = candidates
        .iter()
        .filter_map(|c| c.first_chapter)
        .min()
        .unwrap_or(1);
    let refs: Vec<(u32, &str)> = texts.iter().map(|(ch, t)| (*ch, t.as_str())).collect();
    let outcome = super::union_scan::union_scan_capped(
        orch_client.as_ref(),
        &ctx.models.orchestrator,
        &ctx.ws,
        first_chapter,
        &refs,
        &candidates,
        &window_system,
        &system,
        ctx.cfg.timeout(),
        Some(SCANNER_VOLUME_MAX_WINDOWS),
        SCANNER_VOLUME_MAX_BATCHES,
        SCANNER_VOLUME_MAX_BATCHES,
        Some(SCANNER_VOLUME_MAX_CALLS),
    )
    .await;
    log_batch_reports(ctx, &format!("volume {vol}: volume-scan"), &outcome.batches);
    if outcome.failed {
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Warn,
            msg: format!(
                "volume {vol}: volume-scan unusable (applied={}); chapter presync proceeds with the existing roster",
                outcome.applied
            ),
        });
    }
    ctx.tx.send(AppEvent::Log {
        level: LogLevel::Info,
        msg: format!(
            "volume {vol}: volume-scan: candidates={} deduped={} sent={} applied={} below_confidence={} refused={} rebached={} discarded={} deferred={} calls={} windows={} windows_deferred={} confirmed={} classification_calls={} dropped_classification={} classification_deferred={} classification_cached={}",
            candidates.len(),
            outcome.deduped,
            outcome.sent,
            outcome.applied,
            outcome.below_confidence,
            outcome.refused,
            outcome.rebached,
            outcome.discarded,
            outcome.deferred,
            outcome.calls,
            outcome.windows,
            outcome.windows_deferred,
            outcome.union_confirmed,
            outcome.classification_calls,
            outcome.dropped_classification,
            outcome.classification_deferred,
            outcome.classification_cached,
        ),
    });
    mark_volume_scan_done(&ctx.ws, &fingerprint, incomplete, &outcome);
    outcome
}

/// S4 volume-scan hook (called at the top of `flow::volume::maybe_run_prepass`,
/// before every prepass gate — the existing volume-start anchor after
/// bible/build setup in the pipeline callers, so both serial and
/// concurrent drivers get it). E2 gating: only the kill switch
/// (`enabled` false) or a stopped run mean zero calls — orchestrator
/// mode and literary profile no longer gate the scanner, and the
/// anchor is reached in every mode/profile. Never sets
/// `prepass_done`; `prepass_done=true` never blocks it — the prepass
/// stays an independent fallback path and roster dedup makes any
/// double work cheap. S4 fingerprint gate: unchanged raws resolve to
/// the default outcome with zero calls (see `run_volume_scan`). Spend
/// folds into the run total only (like the prepass), never a chapter
/// meter. Best-effort: [`run_volume_scan`]
/// failures resolve to a partial/failed outcome and chapter 1 proceeds.
pub(in crate::agents::pipeline) async fn maybe_run_volume_scan(
    ctx: &PipelineCtx,
    acc: &mut super::super::Acc,
    enabled: bool,
) -> ScannerOutcome {
    if !enabled || ctx.ctl.is_stopped() {
        return ScannerOutcome::default();
    }
    let outcome = run_volume_scan(ctx, enabled).await;
    if outcome.calls > 0 && outcome.spent() {
        acc.run.add(&super::super::stats_from_usage(&outcome.usage));
        super::super::note_served_tier(ctx, acc, &ctx.models.orchestrator, &outcome.usage);
        super::super::emit_usage(ctx, acc);
    }
    outcome
}

/// G11 (Scanner C): routing for an approved chunk's translator discoveries
/// on the zero-call commit path (`ChapterPreSync` skips the metadata turn).
/// With the scanner active the translator already paid for the discoveries,
/// so they apply directly with no extra LLM call. Kill switch off keeps
/// the Scanner-A discard. `PerChunk` never reaches this decision on the
/// pool path (`should_skip_orchestrator_turn` is false there) — its
/// metadata-turn semantics and 2-round cap stay untouched. (Lives here,
/// not in `presync.rs`, to keep that module under the LOC cap.)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::agents::pipeline) enum ApprovedDiscoveryRoute {
    ApplyDirectly,
    Discard,
}

pub(in crate::agents::pipeline) fn approved_discovery_route(
    mode: crate::model::OrchestratorMode,
    scanner_enabled: bool,
) -> ApprovedDiscoveryRoute {
    if mode == crate::model::OrchestratorMode::ChapterPreSync && scanner_enabled {
        ApprovedDiscoveryRoute::ApplyDirectly
    } else {
        ApprovedDiscoveryRoute::Discard
    }
}

/// What one direct discovery apply wrote (merged/inserted successes only).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::agents::pipeline) struct DiscoveryApplyReport {
    pub(in crate::agents::pipeline) characters: usize,
    pub(in crate::agents::pipeline) terms: usize,
}

/// Apply a translator's discoveries straight through the orchestrator-safe
/// upserts (dedup built in, protected terms refused by the conflict
/// guard) — the same write mechanic the metadata turn's tools use, without
/// spending a call. Mirrors the presync apply path: an established
/// character rendering is never overwritten by a re-report.
pub(in crate::agents::pipeline) fn apply_translator_discoveries(
    ctx: &PipelineCtx,
    chapter: u32,
    out: &TranslatorOut,
) -> DiscoveryApplyReport {
    let mut report = DiscoveryApplyReport::default();
    let existing = characters::load(&ctx.ws);
    for c in &out.new_characters {
        let surface = c.jp_name.trim();
        if surface.is_empty() {
            continue;
        }
        let established = existing.iter().any(|e| {
            (e.jp_name.trim() == surface || e.aliases.iter().any(|a| a.trim() == surface))
                && !e.translated_name.trim().is_empty()
        });
        let gender = c.gender.trim();
        let character = crate::model::Character {
            jp_name: surface.to_string(),
            translated_name: if established {
                String::new()
            } else {
                c.translated_name.trim().to_string()
            },
            gender: (!gender.is_empty() && !gender.eq_ignore_ascii_case("unknown"))
                .then(|| gender.to_string()),
            notes: (!c.notes.trim().is_empty()).then(|| c.notes.trim().to_string()),
            first_seen_chapter: Some(chapter),
            ..Default::default()
        };
        match characters::upsert_aligned(&ctx.ws, character, &characters::Alignment::default()) {
            Ok(_) => report.characters += 1,
            Err(e) => ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!("chapter {chapter}: discovery upsert_character {surface} failed: {e}"),
            }),
        }
    }
    for t in &out.new_terms {
        let surface = t.jp_term.trim();
        if surface.is_empty() {
            continue;
        }
        let term = GlossaryTerm {
            jp_term: surface.to_string(),
            translated_term: t.translated_term.trim().to_string(),
            category: (!t.category.trim().is_empty()).then(|| t.category.trim().to_string()),
            gloss: (!t.gloss.trim().is_empty()).then(|| t.gloss.trim().to_string()),
            policy: t.policy,
            forbidden_translations: t.forbidden_translations.clone(),
            context_rule: t.context_rule.clone(),
            do_not_translate: t.do_not_translate,
            first_seen_chapter: Some(chapter),
            ..Default::default()
        };
        match glossary::upsert_from_orchestrator(&ctx.ws, term) {
            Ok(
                glossary::GlossaryUpsertOutcome::Inserted
                | glossary::GlossaryUpsertOutcome::Updated,
            ) => report.terms += 1,
            Ok(_) => {}
            Err(e) => ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!(
                    "chapter {chapter}: discovery upsert_glossary_term {surface} failed: {e}"
                ),
            }),
        }
    }
    report
}

/// Route + apply (or discard) an approved chunk's discoveries per
/// `scanner_enabled` (the caller's `structured_presync_enabled()` result).
/// The Scanner-A discard counter log becomes the applied counter when the
/// scanner is active.
pub(in crate::agents::pipeline) fn route_and_apply_approved_discoveries(
    ctx: &PipelineCtx,
    chapter: u32,
    chunk_index: usize,
    out: &TranslatorOut,
    scanner_enabled: bool,
) -> DiscoveryApplyReport {
    if approved_discovery_route(ctx.cfg.orchestrator_mode, scanner_enabled)
        == ApprovedDiscoveryRoute::Discard
    {
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Warn,
            msg: format!(
                "chapter {chapter} chunk {chunk_index}: presync gate G11 discovery-discard: mode={:?} discoveries=discarded",
                ctx.cfg.orchestrator_mode
            ),
        });
        return DiscoveryApplyReport::default();
    }
    let report = apply_translator_discoveries(ctx, chapter, out);
    ctx.tx.send(AppEvent::Log {
        level: LogLevel::Info,
        msg: format!(
            "chapter {chapter} chunk {chunk_index}: presync gate G11 discovery-applied: mode={:?} characters={} terms={}",
            ctx.cfg.orchestrator_mode, report.characters, report.terms
        ),
    });
    report
}

/// [`route_and_apply_approved_discoveries`] with the kill switch read from
/// the environment — the pool-commit call site.
pub(in crate::agents::pipeline) fn route_and_apply_approved_discoveries_auto(
    ctx: &PipelineCtx,
    chapter: u32,
    chunk_index: usize,
    out: &TranslatorOut,
) -> DiscoveryApplyReport {
    route_and_apply_approved_discoveries(
        ctx,
        chapter,
        chunk_index,
        out,
        super::structured_presync_enabled(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::client::Result as LlmResult;
    use crate::llm::{ChatResponse, Choice, ResponseFormat, ResponseMessage};
    use async_trait::async_trait;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn response(content: &str) -> ChatResponse {
        ChatResponse {
            id: None,
            model: None,
            usage: Some(Usage {
                prompt_tokens: 5,
                completion_tokens: 5,
                total_tokens: 10,
                ..Usage::default()
            }),
            service_tier: None,
            choices: vec![Choice {
                index: 0,
                message: ResponseMessage {
                    role: Some("assistant".to_string()),
                    content: Some(content.to_string()),
                    tool_calls: None,
                },
                finish_reason: Some("stop".to_string()),
            }],
        }
    }

    /// Quietly answers queued contents per call (index clamped at the
    /// last), counting scanner calls — the prepass-mock pattern.
    struct QueueScanner {
        calls: AtomicU32,
        responses: Vec<String>,
    }

    #[async_trait]
    impl LlmClient for QueueScanner {
        async fn chat(&self, req: &ChatRequest) -> LlmResult<ChatResponse> {
            let idx = self.calls.fetch_add(1, Ordering::SeqCst) as usize;
            let schema = match &req.response_format {
                Some(ResponseFormat::JsonSchema { json_schema }) => json_schema.name.as_str(),
                _ => "",
            };
            let content = if schema == "scanner_delta" {
                self.responses
                    .get(idx.min(self.responses.len().saturating_sub(1)))
                    .map(String::as_str)
                    .unwrap_or("{}")
            } else {
                "{}"
            };
            Ok(response(content))
        }
    }

    /// Echoes every prompted candidate back as a character entry.
    struct EchoScanner {
        calls: AtomicU32,
    }

    #[async_trait]
    impl LlmClient for EchoScanner {
        async fn chat(&self, req: &ChatRequest) -> LlmResult<ChatResponse> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let body = req
                .messages
                .iter()
                .filter_map(|m| m.content.as_deref())
                .collect::<Vec<_>>()
                .join("\n");
            let surfaces: Vec<&str> = body
                .split("surface=\"")
                .skip(1)
                .map(|tail| tail.split('"').next().unwrap_or(""))
                .filter(|s| !s.is_empty())
                .collect();
            let entries: Vec<_> = surfaces
                .iter()
                .map(|s| {
                    serde_json::json!({
                        "name": s, "translated_name": s, "kind": "character", "confidence": 0.9
                    })
                })
                .collect();
            let content = serde_json::json!({
                "new_characters": entries, "new_terms": []
            })
            .to_string();
            Ok(response(&content))
        }
    }

    fn candidate(surface: &str) -> ScannedCandidate {
        ScannedCandidate {
            surface: surface.to_string(),
            frequency: 2,
            evidence: vec![format!("…{surface}は歩いた…")],
            first_chapter: Some(1),
        }
    }

    fn temp_ws(name: &str) -> (std::path::PathBuf, Workspace) {
        let dir = std::env::temp_dir().join(format!("shoya_scanner_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        (dir.clone(), Workspace::new(dir, 1))
    }

    async fn run(
        client: &dyn LlmClient,
        ws: &Workspace,
        candidates: &[ScannedCandidate],
    ) -> ScannerOutcome {
        enrich_candidates(
            client,
            &AgentModel::openrouter("mock"),
            ws,
            1,
            candidates,
            "test system",
            Duration::from_secs(5),
        )
        .await
    }

    fn hikari_and_emeria() -> String {
        serde_json::json!({
            "new_characters": [{
                "name": "ヒカリ", "translated_name": "Hikari", "aliases": ["光"],
                "register": "unknown", "kind": "character", "gender": "female",
                "romaji": "Hikari", "honorific": "san", "speech_style": "formal",
                "notes": "protagonist", "confidence": 0.9
            }],
            "new_terms": [{
                "jp_term": "エメリア王国", "translated_term": "Kingdom of Emeria",
                "romaji": "Emeria", "gloss": "a kingdom", "kind": "location",
                "notes": "", "confidence": 0.9
            }]
        })
        .to_string()
    }

    #[tokio::test]
    async fn enrich_applies_attributes_from_mock_llm() {
        let (dir, ws) = temp_ws("attrs");
        let client = QueueScanner {
            calls: AtomicU32::new(0),
            responses: vec![hikari_and_emeria()],
        };
        let outcome = run(
            &client,
            &ws,
            &[candidate("ヒカリ"), candidate("エメリア王国")],
        )
        .await;
        assert_eq!(outcome.calls, 1);
        assert_eq!(outcome.sent, 2);
        assert_eq!(outcome.applied, 2);
        assert_eq!(outcome.batches.len(), 1);
        assert_eq!(outcome.batches[0].returned, 2);
        let roster = characters::load(&ws);
        let c = roster
            .iter()
            .find(|c| c.jp_name == "ヒカリ")
            .expect("character seeded");
        assert_eq!(c.gender.as_deref(), Some("female"));
        assert_eq!(c.notes.as_deref(), Some("protagonist"));
        assert_eq!(c.speech_style.as_deref(), Some("formal"));
        let terms = glossary::load(&ws);
        let t = terms
            .iter()
            .find(|t| t.jp_term == "エメリア王国")
            .expect("term seeded");
        assert_eq!(t.category.as_deref(), Some("location"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn enrich_dedups_second_run_zero_calls() {
        let (dir, ws) = temp_ws("dedup");
        let client = QueueScanner {
            calls: AtomicU32::new(0),
            responses: vec![hikari_and_emeria()],
        };
        let candidates = vec![candidate("ヒカリ"), candidate("エメリア王国")];
        let first = run(&client, &ws, &candidates).await;
        assert_eq!(first.applied, 2);
        assert_eq!(client.calls.load(Ordering::SeqCst), 1);
        let second = run(&client, &ws, &candidates).await;
        assert_eq!(second.calls, 0, "known surfaces cost no LLM spend");
        assert_eq!(second.applied, 0);
        assert_eq!(second.deduped, 2);
        assert_eq!(second.sent, 0);
        assert_eq!(
            client.calls.load(Ordering::SeqCst),
            1,
            "second run made no further call"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn enrich_rebatches_missing_exactly_once_then_applies() {
        let (dir, ws) = temp_ws("rebatch_ok");
        let only_a = serde_json::json!({
            "new_characters": [{"name": "アオイ", "kind": "character", "confidence": 0.9}],
            "new_terms": []
        })
        .to_string();
        let only_b = serde_json::json!({
            "new_characters": [{"name": "ミサキ", "kind": "character", "confidence": 0.9}],
            "new_terms": []
        })
        .to_string();
        let client = QueueScanner {
            calls: AtomicU32::new(0),
            responses: vec![only_a, only_b],
        };
        let outcome = run(&client, &ws, &[candidate("アオイ"), candidate("ミサキ")]).await;
        assert_eq!(outcome.calls, 2, "primary + exactly one re-batch");
        assert_eq!(outcome.rebached, 1);
        assert_eq!(outcome.discarded, 0);
        assert_eq!(outcome.applied, 2);
        assert_eq!(outcome.batches[0].returned, 2);
        assert_eq!(characters::load(&ws).len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn enrich_discards_missing_after_single_rebatch() {
        let (dir, ws) = temp_ws("rebatch_miss");
        let only_a = serde_json::json!({
            "new_characters": [{"name": "アオイ", "kind": "character", "confidence": 0.9}],
            "new_terms": []
        })
        .to_string();
        let empty = r#"{"new_characters":[],"new_terms":[]}"#.to_string();
        let client = QueueScanner {
            calls: AtomicU32::new(0),
            responses: vec![only_a, empty],
        };
        let outcome = run(&client, &ws, &[candidate("アオイ"), candidate("ミサキ")]).await;
        assert_eq!(outcome.calls, 2, "primary + exactly one re-batch, no more");
        assert_eq!(outcome.rebached, 1);
        assert_eq!(outcome.discarded, 1);
        assert_eq!(outcome.applied, 1);
        assert_eq!(outcome.batches[0].discarded, 1);
        assert_eq!(characters::load(&ws).len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn enrich_below_confidence_not_written_but_counted() {
        let (dir, ws) = temp_ws("below_conf");
        let content = serde_json::json!({
            "new_characters": [
                {"name": "アオイ", "kind": "character", "confidence": 0.2},
                {"name": "ミサキ", "kind": "character", "confidence": 0.9}
            ],
            "new_terms": []
        })
        .to_string();
        let client = QueueScanner {
            calls: AtomicU32::new(0),
            responses: vec![content],
        };
        let outcome = run(&client, &ws, &[candidate("アオイ"), candidate("ミサキ")]).await;
        assert_eq!(
            outcome.calls, 1,
            "below-confidence is returned, not missing: no re-batch"
        );
        assert_eq!(outcome.below_confidence, 1);
        assert_eq!(outcome.applied, 1);
        assert_eq!(outcome.discarded, 0);
        let roster = characters::load(&ws);
        assert!(roster.iter().any(|c| c.jp_name == "ミサキ"));
        assert!(!roster.iter().any(|c| c.jp_name == "アオイ"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn enrich_budget_defers_beyond_three_batches() {
        let (dir, ws) = temp_ws("budget");
        let client = EchoScanner {
            calls: AtomicU32::new(0),
        };
        let candidates: Vec<ScannedCandidate> =
            (0..130).map(|i| candidate(&format!("候補{i}"))).collect();
        let outcome = run(&client, &ws, &candidates).await;
        assert_eq!(outcome.sent, 120, "3 batches x 40");
        assert_eq!(
            outcome.deferred, 10,
            "surplus stays for the next presync run"
        );
        assert_eq!(outcome.calls, 3);
        assert_eq!(outcome.batches.len(), 3);
        assert!(
            outcome
                .batches
                .iter()
                .all(|b| b.sent == 40 && b.applied == 40)
        );
        assert_eq!(client.calls.load(Ordering::SeqCst), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn enrich_error_is_idle_without_retries() {
        let (dir, ws) = temp_ws("error_idle");
        let client = QueueScanner {
            calls: AtomicU32::new(0),
            responses: vec!["(not json)".to_string()],
        };
        let outcome = run(&client, &ws, &[candidate("アオイ")]).await;
        assert!(outcome.failed, "LLM error resolves idle, like G8");
        assert!(!outcome.spent());
        assert_eq!(outcome.applied, 0);
        assert_eq!(
            client.calls.load(Ordering::SeqCst),
            1,
            "no retry beyond the single call"
        );
        assert!(characters::load(&ws).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
