//! Scanner E3 union (Phase 3): for source languages with an algorithmic
//! scanner (`ja/zh/ko/th/de/en/fr`), window extraction and the
//! `scan_chapter` candidates now both run and their union is written
//! once. Scannerless languages keep the E1 window-only path (their
//! callers in `presync.rs` / `scanner.rs` branch before this module).
//!
//! Order per chapter/volume: (1) LLM window extraction as in E1;
//! (2) algorithmic candidates (computed by the caller, unchanged);
//! (3) reconciliation — a candidate whose surface (NFC, casefold)
//! matches an accepted extraction span or lemma counts as
//! LLM-confirmed and needs no further treatment (roster-known
//! candidates are likewise skipped before any spend, mirroring the
//! enrichment dedup); (4) for the remaining candidates only, a neutral
//! classification call (≤40 candidates, batch-ceiling budget with a
//! deferred counter) over each candidate's sentence/evidence excerpt —
//! never a suggestive prompt, never the full chapter per candidate.
//! Accepted means `entity=true` plus a span passing the same
//! NFC-verbatim check as extraction, against the candidate's chapter
//! text; everything else is dropped and counted. (5) Accepted
//! candidates go through the existing batch enrichment
//! (`scanner::enrich_candidates_capped`) — no new upsert path.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use futures::{StreamExt, stream};
use serde::Deserialize;

use super::super::style_refine::style_block_for;
use super::super::{PipelineCtx, bible_for};
use super::class_cache::{CachedVerdict, ClassCache};
use super::scanner::{
    SCANNER_BATCH_SIZE, SCANNER_CHAPTER_MAX_CALLS, SCANNER_MAX_BATCHES, ScannerOutcome,
    enrich_candidates_capped, known_surfaces, log_batch_reports, surface_known,
};
use super::window_scan::{
    dedup_key, extract_and_apply, nfc, persist_window_done, sentence_ranges, window_done_hashes,
    window_system_prompt,
};
use crate::agents::context::entity_scan::ScannedCandidate;
use crate::agents::prompts::{orchestrator_system_for_source_domain, with_style_bible_block};
use crate::llm::client::LlmClient;
use crate::llm::structured::chat_structured;
use crate::llm::translation_memory::hash_fields;
use crate::llm::{ChatRequest, Message, Usage};
use crate::model::{AgentModel, AppEvent, LogLevel};
use crate::workspace::Workspace;

/// In-flight cap for parallel classification calls, mirroring
/// `window_scan`'s window parallelism: classification calls are
/// latency-bound (measured Ø ~27 s), so overlapping up to three keeps
/// the slowest batch — not the sum — on the stage's critical path.
const CLASSIFY_PARALLELISM: usize = 3;

/// Structured payload of one classification call (E3 step 4).
#[derive(Debug, Clone, Default, Deserialize)]
struct ClassificationPayload {
    #[serde(default)]
    answers: Vec<ClassificationAnswer>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct ClassificationAnswer {
    #[serde(default)]
    candidate: String,
    #[serde(default)]
    entity: bool,
    #[serde(default)]
    span: String,
}

/// What the classification stage did, merged into [`ScannerOutcome`] by
/// the union core.
#[derive(Debug, Clone, Default)]
pub(super) struct ClassificationReport {
    /// Candidates accepted into enrichment (`entity=true`, valid span).
    pub accepted: Vec<ScannedCandidate>,
    /// Surfaces dropped (false / missing answer / invalid span).
    pub dropped_surfaces: Vec<String>,
    /// Candidates past the batch budget or past a failed batch; they
    /// re-enter via their chapter's presync re-scan.
    pub deferred: usize,
    pub calls: usize,
    pub usage: Usage,
    /// A classification call failed; the run resolves failed (the
    /// screening for the remaining candidates did not happen).
    pub failed: bool,
    /// Candidates resolved from the restart verdict cache (W4):
    /// no call spent, verdict replayed under its key.
    pub cache_hits: usize,
}

/// Neutral classification system prompt (no suggestive framing).
fn classification_system_prompt() -> &'static str {
    "For each candidate string, decide whether it denotes a named entity \
(person, place, organization, deity, religion, item, or title) in the \
excerpt. Answer per candidate: entity: true/false, and span: the exact \
verbatim occurrence in the excerpt supporting your answer (required if \
true). Return strict JSON with exactly one answer per candidate."
}

/// Strict schema for [`ClassificationPayload`].
fn classification_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "answers": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "properties": {
                        "candidate": { "type": "string" },
                        "entity": { "type": "boolean" },
                        "span": { "type": "string" }
                    },
                    "required": ["candidate", "entity", "span"]
                }
            }
        },
        "required": ["answers"]
    })
}

/// Sentence containing the candidate's first occurrence in its chapter
/// text (evidence fallback when the surface is not locatable).
fn candidate_context(chapters: &[(u32, &str)], cand: &ScannedCandidate) -> String {
    let text = chapters
        .iter()
        .find(|(ch, _)| Some(*ch) == cand.first_chapter)
        .map(|(_, t)| *t)
        .or_else(|| chapters.first().map(|(_, t)| *t))
        .unwrap_or("");
    if let Some(pos) = text.find(&cand.surface)
        && let Some((s, e)) = sentence_ranges(text)
            .into_iter()
            .find(|(s, e)| pos >= *s && pos < *e)
    {
        return text[s..e].trim().to_string();
    }
    cand.evidence
        .first()
        .cloned()
        .unwrap_or_else(|| cand.surface.clone())
}

fn classification_user_prompt(batch: &[ScannedCandidate], chapters: &[(u32, &str)]) -> String {
    let mut out = String::from("Candidates and their excerpts:\n");
    for (i, c) in batch.iter().enumerate() {
        out.push_str(&format!(
            "{}. candidate={:?}\ncontext: {}\n",
            i + 1,
            c.surface,
            candidate_context(chapters, c)
        ));
        if !c.evidence.is_empty() {
            out.push_str(&format!("evidence: {}\n", c.evidence.join(" / ")));
        }
    }
    out
}

/// One structured classification call (no retry: a failure aborts the
/// screening stage, like a failed enrichment batch).
async fn classify_batch(
    client: &dyn LlmClient,
    model: &AgentModel,
    chapter: u32,
    chapters: &[(u32, &str)],
    batch: &[ScannedCandidate],
    timeout: Duration,
) -> Result<(ClassificationPayload, Usage), ()> {
    let req = ChatRequest {
        model: model.model.clone(),
        messages: vec![
            Message::system(classification_system_prompt().to_string()),
            Message::user(classification_user_prompt(batch, chapters)),
        ],
        temperature: Some(0.2),
        reasoning: model.reasoning_param(),
        ..ChatRequest::default()
    };
    match tokio::time::timeout(
        timeout,
        crate::debug::calls::with_scope(
            Some(crate::debug::bus::DebugScope::new("union-classification").with_chapter(chapter)),
            chat_structured::<ClassificationPayload>(
                client,
                req,
                "union_classification",
                classification_schema(),
                0,
            ),
        ),
    )
    .await
    {
        Ok(Ok(pair)) => Ok(pair),
        _ => Err(()),
    }
}

/// One original classification batch (≤[`SCANNER_BATCH_SIZE`]
/// candidates, order preserved) split by the W4 verdict cache into
/// replayed hits and LLM misses.
struct ClassBatchPlan {
    orig: Vec<ScannedCandidate>,
    /// (surface, cached verdict) per hit, in batch order.
    hits: Vec<(String, CachedVerdict)>,
    misses: Vec<ScannedCandidate>,
    /// Cache keys parallel to `misses` (stored on consumption).
    miss_keys: Vec<String>,
}

/// Resolve one original batch into `report.accepted` /
/// `report.dropped_surfaces`: the payload answers (misses, when the
/// batch phoned home) merged with the cached verdicts (hits), then
/// the unchanged acceptance test — `entity=true` plus a non-empty
/// span passing the NFC-verbatim check against the candidate's
/// chapter text (current text, so a hit against edited context
/// re-validates instead of trusting the stored span blindly).
#[allow(clippy::too_many_arguments)]
fn resolve_classified_batch(
    report: &mut ClassificationReport,
    plan: &ClassBatchPlan,
    payload: Option<&ClassificationPayload>,
    nfc_texts: &HashMap<u32, String>,
    fallback: u32,
    default_chapter: u32,
) {
    let mut by_key: HashMap<String, ClassificationAnswer> = HashMap::new();
    if let Some(payload) = payload {
        for a in &payload.answers {
            by_key
                .entry(dedup_key(&a.candidate))
                .or_insert_with(|| a.clone());
        }
    }
    for (surface, verdict) in &plan.hits {
        by_key
            .entry(dedup_key(surface))
            .or_insert_with(|| ClassificationAnswer {
                candidate: surface.clone(),
                entity: verdict.entity,
                span: verdict.span.clone(),
            });
    }
    report.cache_hits += plan.hits.len();
    for cand in &plan.orig {
        let ch = cand.first_chapter.unwrap_or(default_chapter);
        let hay = nfc_texts
            .get(&ch)
            .or_else(|| nfc_texts.get(&fallback))
            .map(String::as_str)
            .unwrap_or("");
        let accepted = matches!(
            by_key.get(&dedup_key(&cand.surface)),
            Some(a) if a.entity
                && !a.span.trim().is_empty()
                && hay.contains(&nfc(a.span.trim()))
        );
        if accepted {
            report.accepted.push(cand.clone());
        } else {
            report.dropped_surfaces.push(cand.surface.clone());
        }
    }
}

/// Classification core over the unconfirmed candidates (client
/// injected): batches of ≤[`SCANNER_BATCH_SIZE`], at most
/// `max_batches` calls; the surplus counts deferred. The presync total
/// budget (`max_calls` = calls this stage may still make) additionally
/// breaks the loop with the rest deferred. Acceptance is `entity=true`
/// plus a non-empty span passing the NFC-verbatim check against the
/// candidate's chapter text.
/// Batch calls overlap (bounded `buffered`, consumed in batch order
/// below); prompts and per-batch timeouts are unchanged.
/// W4: candidates with a cached verdict (see `class_cache`) resolve
/// without a call and consume no call budget; only misses are phoned
/// home, in ≤40-candidate sub-batches of their original batch.
/// Verdicts of consumed miss batches are stored on consumption —
/// failed or never-fetched candidates store nothing and re-enter on
/// the next run. `context_salt` is the enrichment system text (embeds
/// style+bible+orchestrator system at both call sites): a conservative
/// context version folded into every key.
#[allow(clippy::too_many_arguments)]
pub(super) async fn classify_candidates(
    client: &dyn LlmClient,
    model: &AgentModel,
    default_chapter: u32,
    chapters: &[(u32, &str)],
    candidates: &[ScannedCandidate],
    timeout: Duration,
    max_batches: usize,
    max_calls: Option<usize>,
    cache: &mut ClassCache,
    context_salt: &str,
) -> ClassificationReport {
    let mut report = ClassificationReport::default();
    if candidates.is_empty() {
        return report;
    }
    let nfc_texts: HashMap<u32, String> = chapters.iter().map(|(ch, t)| (*ch, nfc(t))).collect();
    let fallback = chapters
        .first()
        .map(|(ch, _)| *ch)
        .unwrap_or(default_chapter);
    let n_batches = candidates.len().div_ceil(SCANNER_BATCH_SIZE);
    let taken = n_batches.min(max_batches);
    report.deferred = candidates.len().saturating_sub(taken * SCANNER_BATCH_SIZE);
    // Cache keys (W4): whole-chapter hashes by chapter number,
    // resolved per candidate exactly as `candidate_context` resolves
    // its text (the `first_chapter` chapter, else the first chapter).
    let schema_hash = hash_fields(&[&classification_schema().to_string()]);
    let chapter_hashes: HashMap<u32, String> = chapters
        .iter()
        .map(|(ch, t)| (*ch, hash_fields(&["shoya-union-classify-chapter-v1", t])))
        .collect();
    let empty_hash = hash_fields(&["shoya-union-classify-chapter-v1", ""]);
    let key_for = |cand: &ScannedCandidate| -> String {
        let resolved = chapters
            .iter()
            .find(|(ch, _)| Some(*ch) == cand.first_chapter)
            .or_else(|| chapters.first());
        let chapter_hash = resolved
            .and_then(|(ch, _)| chapter_hashes.get(ch))
            .unwrap_or(&empty_hash);
        super::class_cache::verdict_key(
            model,
            classification_system_prompt(),
            &schema_hash,
            context_salt,
            chapter_hash,
            &cand.surface,
            &candidate_context(chapters, cand),
            &cand.evidence,
        )
    };
    // Split the eligible prefix (the first `taken` original batches,
    // exactly the candidates a fresh run could fetch) into hits and
    // misses per original batch, preserving batch + candidate order.
    let eligible = candidates.len().min(taken * SCANNER_BATCH_SIZE);
    let mut plans: Vec<ClassBatchPlan> = Vec::new();
    for chunk in candidates[..eligible].chunks(SCANNER_BATCH_SIZE) {
        let mut plan = ClassBatchPlan {
            orig: chunk.to_vec(),
            hits: Vec::new(),
            misses: Vec::new(),
            miss_keys: Vec::new(),
        };
        for cand in chunk {
            let key = key_for(cand);
            match cache.get(&key) {
                Some(verdict) => plan.hits.push((cand.surface.clone(), verdict.clone())),
                None => {
                    plan.misses.push(cand.clone());
                    plan.miss_keys.push(key);
                }
            }
        }
        plans.push(plan);
    }
    // Miss batches phone home under the same call budget a fresh run
    // pre-applies (`max_calls`); hits-only batches consume none.
    let call_budget = max_calls.unwrap_or(usize::MAX);
    let mut miss_fetch: Vec<(usize, Vec<String>, Vec<ScannedCandidate>)> = plans
        .iter()
        .enumerate()
        .filter(|(_, plan)| !plan.misses.is_empty())
        .map(|(idx, plan)| (idx, plan.miss_keys.clone(), plan.misses.clone()))
        .collect();
    let truncated_by_budget = miss_fetch.len() > call_budget;
    miss_fetch.truncate(call_budget);
    // Owned miss-batch clones (the `refine::subagent` buffered
    // pattern): classification calls overlap at up to
    // [`CLASSIFY_PARALLELISM`]; each prompt is a pure function of its
    // batch slice, so overlap cannot change a request. `buffered`
    // yields in batch order and the resolution loop below consumes
    // exactly the serial sequence. A failed batch still aborts the
    // stage: consumption stops there and already-started later
    // batches drop uncounted/unapplied/unstored.
    let mut pending = stream::iter(miss_fetch)
        .map(|(idx, keys, batch)| async move {
            let result =
                classify_batch(client, model, default_chapter, chapters, &batch, timeout).await;
            (idx, keys, batch, result)
        })
        .buffered(CLASSIFY_PARALLELISM);
    let mut processed = 0usize;
    let mut next_orig = 0usize;
    let mut failed = false;
    while let Some((idx, miss_keys, miss_batch, result)) = pending.next().await {
        match result {
            Ok((payload, usage)) => {
                report.calls += 1;
                report.usage.add(&usage);
                // Resolve every original batch up to and including
                // this miss batch (hits-only batches between miss
                // batches resolve from the cache alone, in order).
                while next_orig <= idx {
                    let plan = &plans[next_orig];
                    let batch_payload = if next_orig == idx {
                        Some(&payload)
                    } else {
                        None
                    };
                    resolve_classified_batch(
                        &mut report,
                        plan,
                        batch_payload,
                        &nfc_texts,
                        fallback,
                        default_chapter,
                    );
                    processed += plan.orig.len();
                    next_orig += 1;
                }
                // Store-on-consume: only verdicts this consumption
                // actually adjudicated enter the cache.
                for (cand, key) in miss_batch.iter().zip(&miss_keys) {
                    let verdict = payload
                        .answers
                        .iter()
                        .find(|a| dedup_key(&a.candidate) == dedup_key(&cand.surface))
                        .map(|a| CachedVerdict {
                            entity: a.entity,
                            span: a.span.clone(),
                        })
                        .unwrap_or(CachedVerdict {
                            entity: false,
                            span: String::new(),
                        });
                    cache.put(key.clone(), verdict);
                }
            }
            Err(()) => {
                report.failed = true;
                failed = true;
                report.deferred += candidates.len() - processed;
                break;
            }
        }
    }
    if !failed && !truncated_by_budget {
        // Trailing hits-only batches (no miss batch follows them).
        while next_orig < plans.len() {
            let plan = &plans[next_orig];
            resolve_classified_batch(
                &mut report,
                plan,
                None,
                &nfc_texts,
                fallback,
                default_chapter,
            );
            processed += plan.orig.len();
            next_orig += 1;
        }
    }
    if !report.failed && truncated_by_budget {
        // The call budget cut the stage short: the rest counts
        // deferred exactly as the serial loop's break-at-budget did.
        report.deferred += candidates.len() - processed;
    }
    report
}

/// Union core (client injected): extraction → reconciliation →
/// classification of the unconfirmed rest → existing enrichment of the
/// accepted rest. `candidates` are the caller's algorithmic results
/// for the same `chapters` (chapter scan or volume aggregate).
#[allow(clippy::too_many_arguments)]
pub(super) async fn union_scan_capped(
    client: &dyn LlmClient,
    model: &AgentModel,
    ws: &Workspace,
    default_chapter: u32,
    chapters: &[(u32, &str)],
    candidates: &[ScannedCandidate],
    window_system: &str,
    enrich_system: &str,
    timeout: Duration,
    max_windows: Option<usize>,
    max_class_batches: usize,
    max_enrich_batches: usize,
    max_calls: Option<usize>,
) -> ScannerOutcome {
    // P2 total budget: windows count against it through the existing
    // `max_windows` path — the tighter of the stage cap and the total.
    let effective_max_windows = [max_windows, max_calls].into_iter().flatten().min();
    let chapter_numbers: Vec<u32> = chapters.iter().map(|(ch, _)| *ch).collect();
    let done = window_done_hashes(ws, &chapter_numbers);
    let mut outcome = extract_and_apply(
        client,
        model,
        ws,
        chapters,
        window_system,
        timeout,
        effective_max_windows,
        &done,
    )
    .await;
    let extraction_failed = outcome.failed;
    let accepted_keys: HashSet<String> = outcome.window_surfaces.iter().cloned().collect();
    // Roster state after extraction seeded its entries: known surfaces
    // (incl. freshly seeded) skip classification spend entirely.
    let known = known_surfaces(ws);
    let mut unconfirmed: Vec<ScannedCandidate> = Vec::new();
    for cand in candidates {
        if accepted_keys.contains(&dedup_key(&cand.surface)) {
            outcome.union_confirmed += 1;
            outcome
                .adjudicated_surfaces
                .push(cand.surface.trim().to_lowercase());
        } else if surface_known(&cand.surface, &known) {
            outcome.deduped += 1;
        } else {
            unconfirmed.push(cand.clone());
        }
    }
    // P2 total budget: exhausted before classification ⇒ skip the stage
    // and defer every unconfirmed candidate (never a failure).
    let report = if max_calls.is_some_and(|budget| outcome.calls >= budget) {
        ClassificationReport {
            deferred: unconfirmed.len(),
            ..ClassificationReport::default()
        }
    } else {
        let mut class_cache = ClassCache::load(ws);
        let report = classify_candidates(
            client,
            model,
            default_chapter,
            chapters,
            &unconfirmed,
            timeout,
            max_class_batches,
            max_calls.map(|budget| budget - outcome.calls),
            &mut class_cache,
            enrich_system,
        )
        .await;
        class_cache.store(ws);
        report
    };
    outcome.classification_calls = report.calls;
    outcome.calls += report.calls;
    outcome.usage.add(&report.usage);
    outcome.classification_accepted = report.accepted.len();
    outcome.dropped_classification = report.dropped_surfaces.len();
    outcome.classification_deferred = report.deferred;
    outcome.classification_cached = report.cache_hits;
    outcome.deferred += report.deferred;
    for surface in &report.dropped_surfaces {
        outcome
            .adjudicated_surfaces
            .push(surface.trim().to_lowercase());
    }
    let mut enrich_failed = false;
    if !report.accepted.is_empty() && max_calls.is_some_and(|budget| outcome.calls >= budget) {
        // P2 total budget: exhausted before enrichment ⇒ defer the
        // accepted rest (never a failure).
        outcome.deferred += report.accepted.len();
    } else if !report.accepted.is_empty() {
        let enrich = enrich_candidates_capped(
            client,
            model,
            ws,
            default_chapter,
            &report.accepted,
            enrich_system,
            timeout,
            max_enrich_batches,
        )
        .await;
        enrich_failed = enrich.failed;
        outcome.applied += enrich.applied;
        outcome.sent += enrich.sent;
        outcome.deduped += enrich.deduped;
        outcome.deferred += enrich.deferred;
        outcome.below_confidence += enrich.below_confidence;
        outcome.refused += enrich.refused;
        outcome.rebached += enrich.rebached;
        outcome.discarded += enrich.discarded;
        outcome.calls += enrich.calls;
        outcome.usage.add(&enrich.usage);
        outcome
            .adjudicated_surfaces
            .extend(enrich.adjudicated_surfaces);
        outcome.batches = enrich.batches;
    }
    // Later stages rescue an all-windows-failed extraction; a failed
    // classification/enrichment stage fails the run.
    outcome.failed = if report.failed || enrich_failed {
        true
    } else if report.calls > 0 || outcome.classification_accepted > 0 {
        false
    } else {
        extraction_failed
    };
    // S3: persist phase-3 window successes (cached windows contributed
    // none) so the next chapter/volume run skips their extraction calls.
    persist_window_done(ws, &outcome);
    outcome
}

/// Per-chapter union wiring (chapter presync path, scanner languages
/// only). `enabled` is the caller's kill-switch result: off means zero
/// calls on every path.
pub(in crate::agents::pipeline) async fn run_union_scan_for_chapter(
    ctx: &PipelineCtx,
    chapter: u32,
    raw: &str,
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
                msg: format!("chapter {chapter}: union-scan skipped: {e}"),
            });
            return ScannerOutcome {
                failed: true,
                ..ScannerOutcome::default()
            };
        }
    };
    let code = ctx.source_language.resolve_for_text(raw);
    let window_system = window_system_prompt(&code, ctx.target_language.label());
    let enrich_system = with_style_bible_block(
        &orchestrator_system_for_source_domain(
            ctx.target_language,
            ctx.source_language,
            ctx.domain_profile(),
        ),
        &style_block_for(&ctx.ws, ctx.target_language),
        &bible_for(ctx),
    );
    // Background lane, like the structured pre-sync: never head-blocks,
    // bounded by `cfg.timeout()` with the same failed/skip outcome as a
    // missing client when the lane stays busy past the budget.
    let Some(_lane_guard) =
        crate::llm::client::background_guard_timeout(orch_client.as_ref(), ctx.cfg.timeout()).await
    else {
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Warn,
            msg: format!(
                "chapter {chapter}: union-scan skipped after {}s (background lane busy)",
                ctx.cfg.timeout().as_secs()
            ),
        });
        return ScannerOutcome {
            failed: true,
            ..ScannerOutcome::default()
        };
    };
    let outcome = union_scan_capped(
        orch_client.as_ref(),
        &ctx.models.orchestrator,
        &ctx.ws,
        chapter,
        &[(chapter, raw)],
        candidates,
        &window_system,
        &enrich_system,
        ctx.cfg.timeout(),
        None,
        SCANNER_MAX_BATCHES,
        SCANNER_MAX_BATCHES,
        Some(SCANNER_CHAPTER_MAX_CALLS),
    )
    .await;
    log_batch_reports(
        ctx,
        &format!("chapter {chapter}: scanner-enrichment"),
        &outcome.batches,
    );
    ctx.tx.send(AppEvent::Log {
        level: LogLevel::Info,
        msg: format!(
                "chapter {chapter}: union-scan: windows={} confirmed={} classification_calls={} classification_accepted={} dropped_classification={} classification_deferred={} applied={} deduped={} refused={} deferred={} calls={} classification_cached={}",
            outcome.windows,
            outcome.union_confirmed,
            outcome.classification_calls,
            outcome.classification_accepted,
            outcome.dropped_classification,
            outcome.classification_deferred,
            outcome.applied,
            outcome.deduped,
            outcome.refused,
            outcome.deferred,
            outcome.calls,
            outcome.classification_cached,
        ),
    });
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::context::entity_scan::scan_chapter;
    use crate::llm::client::Result as LlmResult;
    use crate::llm::{ChatResponse, Choice, ResponseFormat, ResponseMessage};
    use crate::model::SourceLanguage;
    use crate::workspace::{characters, glossary};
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

    /// Three-schema mock transport: window extraction (queued),
    /// neutral classification (fixed body or echo-true), enrichment
    /// (fixed body); every call counted per schema.
    struct UnionMock {
        window_calls: AtomicU32,
        classification_calls: AtomicU32,
        scanner_calls: AtomicU32,
        window_responses: Vec<String>,
        classification_response: String,
        scanner_response: String,
    }

    #[async_trait]
    impl LlmClient for UnionMock {
        async fn chat(&self, req: &ChatRequest) -> LlmResult<ChatResponse> {
            let schema = match &req.response_format {
                Some(ResponseFormat::JsonSchema { json_schema }) => json_schema.name.as_str(),
                _ => "",
            };
            let content = match schema {
                "window_scan" => {
                    let idx = self.window_calls.fetch_add(1, Ordering::SeqCst) as usize;
                    self.window_responses
                        .get(idx.min(self.window_responses.len().saturating_sub(1)))
                        .cloned()
                        .unwrap_or_else(|| r#"{"entries":[]}"#.to_string())
                }
                "union_classification" => {
                    self.classification_calls.fetch_add(1, Ordering::SeqCst);
                    if self.classification_response.is_empty() {
                        let body = req
                            .messages
                            .iter()
                            .filter_map(|m| m.content.as_deref())
                            .collect::<Vec<_>>()
                            .join("\n");
                        let candidates: Vec<&str> = body
                            .split("candidate=\"")
                            .skip(1)
                            .map(|tail| tail.split('"').next().unwrap_or(""))
                            .filter(|s| !s.is_empty())
                            .collect();
                        let answers: Vec<_> = candidates
                            .iter()
                            .map(|s| serde_json::json!({"candidate": s, "entity": true, "span": s}))
                            .collect();
                        serde_json::json!({ "answers": answers }).to_string()
                    } else {
                        self.classification_response.clone()
                    }
                }
                "scanner_delta" => {
                    self.scanner_calls.fetch_add(1, Ordering::SeqCst);
                    self.scanner_response.clone()
                }
                _ => "{}".to_string(),
            };
            Ok(response(&content))
        }
    }

    fn window_entry(span: &str, lemma: &str) -> serde_json::Value {
        serde_json::json!({
            "span": span, "lemma": lemma, "kind": "character",
            "translated": lemma,
            "attrs": {"gender": "female", "aliases": [], "honorific": "", "speech_style": "", "romaji": ""},
            "note": "", "confidence": 0.9
        })
    }

    fn window_payload(entries: Vec<serde_json::Value>) -> String {
        serde_json::json!({ "entries": entries }).to_string()
    }

    fn scanner_char(surface: &str) -> String {
        serde_json::json!({
            "new_characters": [{"name": surface, "translated_name": surface, "kind": "character", "confidence": 0.9}],
            "new_terms": []
        })
        .to_string()
    }

    fn temp_ws(name: &str) -> (std::path::PathBuf, Workspace) {
        let dir = std::env::temp_dir().join(format!("shoya_union_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        (dir.clone(), Workspace::new(dir, 1))
    }

    async fn run_union(
        client: &dyn LlmClient,
        ws: &Workspace,
        text: &str,
        source: SourceLanguage,
        budget: Option<usize>,
    ) -> ScannerOutcome {
        let candidates = scan_chapter(text, source, 1);
        union_scan_capped(
            client,
            &AgentModel::openrouter("mock"),
            ws,
            1,
            &[(1, text)],
            &candidates,
            "test window system",
            "test enrich system",
            Duration::from_secs(5),
            None,
            3,
            3,
            budget,
        )
        .await
    }

    fn roster_names(ws: &Workspace) -> Vec<String> {
        let mut names: Vec<String> = characters::load(ws)
            .into_iter()
            .map(|c| c.jp_name)
            .collect();
        names.sort();
        names
    }

    #[tokio::test]
    async fn union_rescue_jp_name_missed_by_extraction() {
        let (dir, ws) = temp_ws("jp_rescue");
        let text =
            "鈴木花子は静かに笑った。鈴木花子は窓の外を見た。田中一郎も来た。田中一郎は笑った。";
        // Extraction delivers only 田中一郎; the algorithmic scanner
        // also finds 鈴木花子, which the echo classification accepts.
        let client = UnionMock {
            window_calls: AtomicU32::new(0),
            classification_calls: AtomicU32::new(0),
            scanner_calls: AtomicU32::new(0),
            window_responses: vec![window_payload(vec![window_entry("田中一郎", "田中一郎")])],
            classification_response: String::new(),
            scanner_response: scanner_char("鈴木花子"),
        };
        let outcome = run_union(&client, &ws, text, SourceLanguage::Japanese, None).await;
        assert!(
            client.classification_calls.load(Ordering::SeqCst) >= 1,
            "classification call ran for the unconfirmed candidate"
        );
        assert!(
            outcome.union_confirmed >= 1,
            "田中一郎 confirmed: {outcome:?}"
        );
        assert!(outcome.classification_accepted >= 1, "{outcome:?}");
        let names = roster_names(&ws);
        assert!(
            names.contains(&"鈴木花子".to_string()),
            "rescued: {names:?}"
        );
        assert!(
            names.contains(&"田中一郎".to_string()),
            "extracted: {names:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn union_de_junk_candidates_dropped_by_classification() {
        let (dir, ws) = temp_ws("de_precision");
        let text = "Der Bericht lag auf dem Tisch. Die Tür war offen. \
                    Zimmer blieb leer. Hoffmann sagte laut hallo.";
        let client = UnionMock {
            window_calls: AtomicU32::new(0),
            classification_calls: AtomicU32::new(0),
            scanner_calls: AtomicU32::new(0),
            window_responses: vec![r#"{"entries":[]}"#.to_string()],
            classification_response: serde_json::json!({
                "answers": [
                    {"candidate": "Bericht", "entity": false, "span": ""},
                    {"candidate": "Tür", "entity": false, "span": ""},
                    {"candidate": "Zimmer", "entity": false, "span": ""},
                    {"candidate": "Hoffmann", "entity": true, "span": "Hoffmann"}
                ]
            })
            .to_string(),
            scanner_response: scanner_char("Hoffmann"),
        };
        let outcome = run_union(&client, &ws, text, SourceLanguage::German, None).await;
        assert_eq!(outcome.classification_accepted, 1, "{outcome:?}");
        assert!(
            outcome.dropped_classification >= 3,
            "junk candidates dropped and counted: {outcome:?}"
        );
        let names = roster_names(&ws);
        assert!(
            names.contains(&"Hoffmann".to_string()),
            "real name written: {names:?}"
        );
        for junk in ["Bericht", "Tür", "Zimmer"] {
            assert!(!names.iter().any(|n| n == junk), "{junk} not a character");
            assert!(
                !glossary::load(&ws).iter().any(|t| t.jp_term == junk),
                "{junk} not a term"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn union_confirmed_candidate_skips_classification() {
        let (dir, ws) = temp_ws("confirmed");
        let text = "鈴木花子は笑った。鈴木花子は歩いた。";
        let client = UnionMock {
            window_calls: AtomicU32::new(0),
            classification_calls: AtomicU32::new(0),
            scanner_calls: AtomicU32::new(0),
            window_responses: vec![window_payload(vec![window_entry("鈴木花子", "鈴木花子")])],
            classification_response: String::new(),
            scanner_response: "{}".to_string(),
        };
        let outcome = run_union(&client, &ws, text, SourceLanguage::Japanese, None).await;
        assert_eq!(
            client.classification_calls.load(Ordering::SeqCst),
            0,
            "confirmed candidate costs no classification call"
        );
        assert_eq!(
            client.scanner_calls.load(Ordering::SeqCst),
            0,
            "confirmed candidate costs no enrichment call"
        );
        assert!(outcome.union_confirmed >= 1, "{outcome:?}");
        assert_eq!(
            roster_names(&ws),
            ["鈴木花子"],
            "exactly one entry: no duplicate from the union"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn union_classification_hallucinated_span_dropped() {
        let (dir, ws) = temp_ws("class_hallucination");
        let text = "鈴木花子は笑った。鈴木花子は歩いた。";
        let client = UnionMock {
            window_calls: AtomicU32::new(0),
            classification_calls: AtomicU32::new(0),
            scanner_calls: AtomicU32::new(0),
            window_responses: vec![r#"{"entries":[]}"#.to_string()],
            classification_response: serde_json::json!({
                "answers": [
                    {"candidate": "鈴木花子", "entity": true, "span": "高橋次郎"}
                ]
            })
            .to_string(),
            scanner_response: scanner_char("鈴木花子"),
        };
        let outcome = run_union(&client, &ws, text, SourceLanguage::Japanese, None).await;
        assert!(
            outcome.dropped_classification >= 1,
            "span not in the chapter text: dropped and counted: {outcome:?}"
        );
        assert_eq!(outcome.classification_accepted, 0, "{outcome:?}");
        assert_eq!(
            client.scanner_calls.load(Ordering::SeqCst),
            0,
            "hallucinated acceptance never reaches enrichment"
        );
        assert!(characters::load(&ws).is_empty());
        assert!(glossary::load(&ws).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// P2: with a total budget of 2, the window call + classification
    /// call spend it; enrichment is deferred (never a failure) and the
    /// accepted candidate counts in `deferred`.
    #[tokio::test]
    async fn union_total_budget_defers_enrichment() {
        let (dir, ws) = temp_ws("budget_enrich");
        let text = "鈴木花子は静かに笑った。鈴木花子は窓の外を見た。";
        let client = UnionMock {
            window_calls: AtomicU32::new(0),
            classification_calls: AtomicU32::new(0),
            scanner_calls: AtomicU32::new(0),
            window_responses: vec![r#"{"entries":[]}"#.to_string()],
            classification_response: String::new(),
            scanner_response: scanner_char("鈴木花子"),
        };
        let outcome = run_union(&client, &ws, text, SourceLanguage::Japanese, Some(2)).await;
        let total = client.window_calls.load(Ordering::SeqCst)
            + client.classification_calls.load(Ordering::SeqCst)
            + client.scanner_calls.load(Ordering::SeqCst);
        assert!(total <= 2, "total calls {total} over budget: {outcome:?}");
        assert_eq!(
            client.scanner_calls.load(Ordering::SeqCst),
            0,
            "enrichment deferred at the budget ceiling"
        );
        assert!(
            outcome.classification_accepted >= 1,
            "classification still accepted: {outcome:?}"
        );
        assert!(outcome.deferred >= 1, "accepted rest deferred: {outcome:?}");
        assert!(outcome.calls <= 2, "counted calls over budget: {outcome:?}");
        assert!(
            !outcome.failed,
            "budget deferral is not a failure: {outcome:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// P2: budget spent by the window call alone ⇒ the classification
    /// stage is skipped entirely and every unconfirmed candidate counts
    /// as classification-deferred.
    #[tokio::test]
    async fn union_total_budget_exhausted_before_classification() {
        let (dir, ws) = temp_ws("budget_class");
        let text = "鈴木花子は静かに笑った。鈴木花子は窓の外を見た。";
        let client = UnionMock {
            window_calls: AtomicU32::new(0),
            classification_calls: AtomicU32::new(0),
            scanner_calls: AtomicU32::new(0),
            window_responses: vec![r#"{"entries":[]}"#.to_string()],
            classification_response: String::new(),
            scanner_response: scanner_char("鈴木花子"),
        };
        let outcome = run_union(&client, &ws, text, SourceLanguage::Japanese, Some(1)).await;
        assert_eq!(
            client.classification_calls.load(Ordering::SeqCst),
            0,
            "classification stage skipped at the budget ceiling"
        );
        assert!(
            outcome.classification_deferred >= 1,
            "unconfirmed candidates deferred: {outcome:?}"
        );
        assert!(outcome.calls <= 1, "counted calls over budget: {outcome:?}");
        assert!(
            !outcome.failed,
            "budget deferral is not a failure: {outcome:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// P2: the classify loop breaks at the call budget with the rest
    /// deferred (mirrors the failure path), even when the batch budget
    /// would allow more batches. 45 candidates = 2 batches of ≤40.
    #[tokio::test]
    async fn classify_candidates_stops_at_call_budget() {
        let text: String = (0..45)
            .map(|i| format!("第{i}鈴木花子は静かに笑った。"))
            .collect();
        let candidates: Vec<ScannedCandidate> = (0..45)
            .map(|i| ScannedCandidate {
                surface: format!("鈴木花子{i}"),
                frequency: 1,
                evidence: vec![format!("鈴木花子{i}は静かに笑った。")],
                first_chapter: Some(1),
            })
            .collect();
        let client = UnionMock {
            window_calls: AtomicU32::new(0),
            classification_calls: AtomicU32::new(0),
            scanner_calls: AtomicU32::new(0),
            window_responses: vec![r#"{"entries":[]}"#.to_string()],
            classification_response: String::new(),
            scanner_response: "{}".to_string(),
        };
        let report = classify_candidates(
            &client,
            &AgentModel::openrouter("mock"),
            1,
            &[(1, &text)],
            &candidates,
            Duration::from_secs(5),
            3,
            Some(1),
            &mut ClassCache::new_empty(),
            "test-context-salt",
        )
        .await;
        assert_eq!(report.calls, 1, "one classification call under budget 1");
        assert!(!report.failed, "budget break is not a failure: {report:?}");
        assert_eq!(
            report.deferred, 5,
            "the second batch's candidates deferred: {report:?}"
        );
        assert_eq!(client.classification_calls.load(Ordering::SeqCst), 1);
    }

    /// Deterministic classification probe for the overlap tests:
    /// echoes every candidate parsed from the prompt as accepted
    /// (span = surface, present verbatim in the test texts). Calls
    /// sleep inversely to batch index (batch 0 slowest, so completion
    /// order differs from batch order), track peak in-flight calls,
    /// and fail when a batch contains `fail_marker` exactly.
    struct ClassifyProbe {
        calls: AtomicU32,
        inflight: AtomicU32,
        peak: AtomicU32,
        fail_marker: Option<String>,
    }

    #[async_trait]
    impl LlmClient for ClassifyProbe {
        async fn chat(&self, req: &ChatRequest) -> LlmResult<ChatResponse> {
            let schema = match &req.response_format {
                Some(ResponseFormat::JsonSchema { json_schema }) => json_schema.name.as_str(),
                _ => "",
            };
            if schema != "union_classification" {
                return Ok(response("{}"));
            }
            self.calls.fetch_add(1, Ordering::SeqCst);
            let body = req
                .messages
                .iter()
                .filter_map(|m| m.content.as_deref())
                .collect::<Vec<_>>()
                .join("\n");
            let candidates: Vec<&str> = body
                .split("candidate=\"")
                .skip(1)
                .map(|tail| tail.split('"').next().unwrap_or(""))
                .filter(|s| !s.is_empty())
                .collect();
            if self
                .fail_marker
                .as_deref()
                .is_some_and(|m| candidates.contains(&m))
            {
                return Err(crate::llm::client::LlmError::Api {
                    status: 500,
                    message: "classify probe failure".to_string(),
                });
            }
            let first_idx: usize = candidates
                .first()
                .and_then(|s| s.strip_prefix("Name"))
                .and_then(|n| n.parse().ok())
                .unwrap_or(0);
            let batch_idx = (first_idx / SCANNER_BATCH_SIZE) as u64;
            let now = self.inflight.fetch_add(1, Ordering::SeqCst) + 1;
            self.peak.fetch_max(now, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis((3 - batch_idx.min(2)) * 100)).await;
            self.inflight.fetch_sub(1, Ordering::SeqCst);
            let answers: Vec<_> = candidates
                .iter()
                .map(|s| serde_json::json!({"candidate": s, "entity": true, "span": s}))
                .collect();
            Ok(response(
                &serde_json::json!({ "answers": answers }).to_string(),
            ))
        }
    }

    fn probe_candidates(n: usize) -> (String, Vec<ScannedCandidate>) {
        let text: String = (0..n)
            .map(|i| format!("Name{i} は静かに笑った。"))
            .collect();
        let candidates: Vec<ScannedCandidate> = (0..n)
            .map(|i| ScannedCandidate {
                surface: format!("Name{i}"),
                frequency: 1,
                evidence: vec![format!("Name{i} は静かに笑った。")],
                first_chapter: Some(1),
            })
            .collect();
        (text, candidates)
    }

    /// Overlap proof: 3 batches (40+40+40) with inverse delays
    /// (300/200/100 ms) run concurrently (peak in-flight ≥ 2, wall
    /// below the 600 ms serial sum) yet accepted surfaces come back
    /// in exact input order — the serial consumption sequence.
    #[tokio::test]
    async fn classify_batches_overlap_and_keep_batch_order() {
        let (text, candidates) = probe_candidates(120);
        let client = ClassifyProbe {
            calls: AtomicU32::new(0),
            inflight: AtomicU32::new(0),
            peak: AtomicU32::new(0),
            fail_marker: None,
        };
        let started = std::time::Instant::now();
        let report = classify_candidates(
            &client,
            &AgentModel::openrouter("mock"),
            1,
            &[(1, &text)],
            &candidates,
            Duration::from_secs(5),
            3,
            None,
            &mut ClassCache::new_empty(),
            "test-context-salt",
        )
        .await;
        let elapsed = started.elapsed();
        assert!(
            client.peak.load(Ordering::SeqCst) >= 2,
            "classification calls overlapped: peak={}",
            client.peak.load(Ordering::SeqCst)
        );
        assert!(
            elapsed < Duration::from_millis(550),
            "wall {elapsed:?} below the 600 ms serial sum"
        );
        assert_eq!(client.calls.load(Ordering::SeqCst), 3);
        assert_eq!(report.calls, 3, "{report:?}");
        assert!(!report.failed, "{report:?}");
        assert_eq!(report.deferred, 0, "{report:?}");
        assert!(report.dropped_surfaces.is_empty(), "{report:?}");
        let accepted: Vec<&str> = report.accepted.iter().map(|c| c.surface.as_str()).collect();
        let expected: Vec<String> = (0..120).map(|i| format!("Name{i}")).collect();
        assert_eq!(
            accepted,
            expected.iter().map(String::as_str).collect::<Vec<_>>(),
            "accepted in exact serial batch order"
        );
    }

    /// Failure semantics preserved: batch 1 (first candidate Name40)
    /// fails ⇒ only batch 0's candidates were accepted, the rest
    /// (including the speculatively fetched batch 2) is deferred and
    /// the stage reports failed — exactly the serial loop's outcome.
    #[tokio::test]
    async fn classify_failure_discards_later_batches_and_defers_rest() {
        let (text, candidates) = probe_candidates(120);
        let client = ClassifyProbe {
            calls: AtomicU32::new(0),
            inflight: AtomicU32::new(0),
            peak: AtomicU32::new(0),
            fail_marker: Some("Name40".to_string()),
        };
        let report = classify_candidates(
            &client,
            &AgentModel::openrouter("mock"),
            1,
            &[(1, &text)],
            &candidates,
            Duration::from_secs(5),
            3,
            None,
            &mut ClassCache::new_empty(),
            "test-context-salt",
        )
        .await;
        assert!(report.failed, "{report:?}");
        assert_eq!(report.calls, 1, "only the consumed batch counted");
        assert_eq!(report.accepted.len(), 40, "{report:?}");
        assert_eq!(
            report.accepted.first().map(|c| c.surface.as_str()),
            Some("Name0")
        );
        assert_eq!(
            report.accepted.last().map(|c| c.surface.as_str()),
            Some("Name39")
        );
        assert!(report.dropped_surfaces.is_empty(), "{report:?}");
        assert_eq!(report.deferred, 80, "{report:?}");
    }

    /// W4: a warm verdict cache replays the exact accepted/dropped
    /// structure of the fresh run with zero calls; changed source,
    /// changed context salt (bible/style stand-in), or changed model
    /// each miss.
    #[tokio::test]
    async fn classify_cache_hit_replays_and_key_changes_miss() {
        let (text, candidates) = probe_candidates(3);
        let echo = || UnionMock {
            window_calls: AtomicU32::new(0),
            classification_calls: AtomicU32::new(0),
            scanner_calls: AtomicU32::new(0),
            window_responses: vec![r#"{"entries":[]}"#.to_string()],
            classification_response: String::new(),
            scanner_response: "{}".to_string(),
        };
        let mut cache = ClassCache::new_empty();
        let first_client = echo();
        let first = classify_candidates(
            &first_client,
            &AgentModel::openrouter("mock"),
            1,
            &[(1, &text)],
            &candidates,
            Duration::from_secs(5),
            3,
            None,
            &mut cache,
            "bible-v1",
        )
        .await;
        assert_eq!(first.calls, 1, "{first:?}");
        assert_eq!(first.cache_hits, 0, "{first:?}");
        assert_eq!(first.accepted.len(), 3, "{first:?}");

        let second_client = echo();
        let second = classify_candidates(
            &second_client,
            &AgentModel::openrouter("mock"),
            1,
            &[(1, &text)],
            &candidates,
            Duration::from_secs(5),
            3,
            None,
            &mut cache,
            "bible-v1",
        )
        .await;
        assert_eq!(second.calls, 0, "warm cache spends no call: {second:?}");
        assert_eq!(second.cache_hits, 3, "{second:?}");
        assert_eq!(second_client.classification_calls.load(Ordering::SeqCst), 0);
        assert_eq!(
            second.accepted, first.accepted,
            "loaded structure identical to the fresh run"
        );
        assert_eq!(second.dropped_surfaces, first.dropped_surfaces);

        // Changed source text (one sentence edited) misses wholesale
        // (whole-chapter hash); the original keys stay intact.
        let changed_text = text.replace("Name1 は静かに笑った", "Name1 は激しく叫んだ");
        assert_ne!(changed_text, text);
        let miss_client = echo();
        let miss = classify_candidates(
            &miss_client,
            &AgentModel::openrouter("mock"),
            1,
            &[(1, &changed_text)],
            &candidates,
            Duration::from_secs(5),
            3,
            None,
            &mut cache,
            "bible-v1",
        )
        .await;
        assert_eq!(miss.calls, 1, "changed source re-classifies: {miss:?}");
        assert_eq!(miss.cache_hits, 0, "{miss:?}");
        let again_client = echo();
        let again = classify_candidates(
            &again_client,
            &AgentModel::openrouter("mock"),
            1,
            &[(1, &text)],
            &candidates,
            Duration::from_secs(5),
            3,
            None,
            &mut cache,
            "bible-v1",
        )
        .await;
        assert_eq!(
            again.calls, 0,
            "original keys intact after the miss: {again:?}"
        );
        assert_eq!(again.cache_hits, 3, "{again:?}");

        // Changed context salt (bible/style stand-in) misses; a
        // changed model misses too.
        let salt_client = echo();
        let salt_miss = classify_candidates(
            &salt_client,
            &AgentModel::openrouter("mock"),
            1,
            &[(1, &text)],
            &candidates,
            Duration::from_secs(5),
            3,
            None,
            &mut cache,
            "bible-v2",
        )
        .await;
        assert_eq!(
            salt_miss.calls, 1,
            "changed context salt re-classifies: {salt_miss:?}"
        );
        assert_eq!(salt_miss.cache_hits, 0, "{salt_miss:?}");
        let model_client = echo();
        let model_miss = classify_candidates(
            &model_client,
            &AgentModel::openrouter("other-mock"),
            1,
            &[(1, &text)],
            &candidates,
            Duration::from_secs(5),
            3,
            None,
            &mut cache,
            "bible-v1",
        )
        .await;
        assert_eq!(
            model_miss.calls, 1,
            "changed model re-classifies: {model_miss:?}"
        );
        assert_eq!(model_miss.cache_hits, 0, "{model_miss:?}");
    }

    /// W4: dropped verdicts replay too — a junk surface stays dropped
    /// across restarts without a new call, structure-identical.
    #[tokio::test]
    async fn classify_cache_replays_dropped_verdicts_identically() {
        let (text, candidates) = probe_candidates(3);
        let body = serde_json::json!({
            "answers": [
                {"candidate": "Name0", "entity": false, "span": ""},
                {"candidate": "Name1", "entity": true, "span": "Name1"},
                {"candidate": "Name2", "entity": true, "span": "Name2"}
            ]
        })
        .to_string();
        let mock = || UnionMock {
            window_calls: AtomicU32::new(0),
            classification_calls: AtomicU32::new(0),
            scanner_calls: AtomicU32::new(0),
            window_responses: vec![r#"{"entries":[]}"#.to_string()],
            classification_response: body.clone(),
            scanner_response: "{}".to_string(),
        };
        let mut cache = ClassCache::new_empty();
        let first_client = mock();
        let first = classify_candidates(
            &first_client,
            &AgentModel::openrouter("mock"),
            1,
            &[(1, &text)],
            &candidates,
            Duration::from_secs(5),
            3,
            None,
            &mut cache,
            "salt",
        )
        .await;
        assert_eq!(first.calls, 1, "{first:?}");
        assert_eq!(first.dropped_surfaces, ["Name0".to_string()], "{first:?}");
        assert_eq!(first.accepted.len(), 2, "{first:?}");
        let second_client = mock();
        let second = classify_candidates(
            &second_client,
            &AgentModel::openrouter("mock"),
            1,
            &[(1, &text)],
            &candidates,
            Duration::from_secs(5),
            3,
            None,
            &mut cache,
            "salt",
        )
        .await;
        assert_eq!(
            second.calls, 0,
            "dropped verdict replays call-free: {second:?}"
        );
        assert_eq!(second.cache_hits, 3, "{second:?}");
        assert_eq!(second_client.classification_calls.load(Ordering::SeqCst), 0);
        assert_eq!(second.accepted, first.accepted);
        assert_eq!(second.dropped_surfaces, first.dropped_surfaces);
    }

    /// W4/P1-7 end-to-end over the union core: a second run over the
    /// same workspace (restart) replays the classification verdicts
    /// from `class-cache.json` (0 classification calls, junk still
    /// dropped, roster unchanged); a corrupt cache file is a
    /// transparent miss that re-classifies without panicking.
    #[tokio::test]
    async fn union_classification_cache_survives_restart_and_corruption_is_miss() {
        let (dir, ws) = temp_ws("class_cache_restart");
        let text = "Der Bericht lag auf dem Tisch. Die Tür war offen. \
                    Zimmer blieb leer. Hoffmann sagte laut hallo.";
        let client = UnionMock {
            window_calls: AtomicU32::new(0),
            classification_calls: AtomicU32::new(0),
            scanner_calls: AtomicU32::new(0),
            window_responses: vec![r#"{"entries":[]}"#.to_string()],
            classification_response: serde_json::json!({
                "answers": [
                    {"candidate": "Bericht", "entity": false, "span": ""},
                    {"candidate": "Tür", "entity": false, "span": ""},
                    {"candidate": "Zimmer", "entity": false, "span": ""},
                    {"candidate": "Hoffmann", "entity": true, "span": "Hoffmann"}
                ]
            })
            .to_string(),
            scanner_response: scanner_char("Hoffmann"),
        };
        let first = run_union(&client, &ws, text, SourceLanguage::German, None).await;
        assert_eq!(first.classification_calls, 1, "{first:?}");
        assert_eq!(client.classification_calls.load(Ordering::SeqCst), 1);
        assert_eq!(roster_names(&ws), ["Hoffmann"], "{first:?}");

        let second = run_union(&client, &ws, text, SourceLanguage::German, None).await;
        assert_eq!(
            second.classification_calls, 0,
            "restart replays verdicts: {second:?}"
        );
        assert!(
            second.classification_cached >= 3,
            "junk verdicts replayed: {second:?}"
        );
        assert!(second.dropped_classification >= 3, "{second:?}");
        assert_eq!(
            client.classification_calls.load(Ordering::SeqCst),
            1,
            "no new classification call after restart"
        );
        assert_eq!(roster_names(&ws), ["Hoffmann"]);

        std::fs::write(ws.class_cache(), "not json {{{").unwrap();
        let third = run_union(&client, &ws, text, SourceLanguage::German, None).await;
        assert_eq!(
            third.classification_calls, 1,
            "corrupt cache re-classifies: {third:?}"
        );
        assert_eq!(client.classification_calls.load(Ordering::SeqCst), 2);
        assert!(third.dropped_classification >= 3, "{third:?}");
        assert_eq!(roster_names(&ws), ["Hoffmann"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
