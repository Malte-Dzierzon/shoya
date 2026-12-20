//! Drives the per-chapter / per-chunk pipeline and emits the UI `AppEvent` stream.
//! Image-only chapters skip agents; prose runs translate → audit → review. Approved
//! Target-language text is appended app-side; exhausted retries are committed
//! with a review-needed marker so the chapter can finish.

use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::sync::Mutex;
#[cfg(test)]
use std::sync::atomic::{AtomicBool, AtomicU32};
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
#[cfg(test)]
use std::time::Duration;
#[cfg(test)]
use std::time::Instant;

#[cfg(test)]
use crate::agents::audit;
#[cfg(test)]
use crate::agents::chunk::Chunk;
#[cfg(test)]
use crate::agents::chunk::chunk_chapter;
#[cfg(test)]
use crate::agents::coherence;
#[cfg(test)]
use crate::llm::ChatRequest;
use crate::llm::Usage;
use crate::llm::client::{ClientSet, LlmClient};
#[cfg(test)]
use crate::llm::tool_loop::run_tool_loop;
#[cfg(test)]
use crate::model::ThoughtProcess;
use crate::model::{
    AgentModel, AppConfig, AppEvent, ChunkState, EventTx, LogLevel, ModelSet, ReviewerOut,
    ServiceTier, SourceLanguage, TargetLanguage, UsageStats,
};
#[cfg(test)]
use crate::model::{ChapterStatus, ReviewVerdict, TranslatorOut};
#[cfg(test)]
use crate::workspace::characters;
#[cfg(test)]
use crate::workspace::glossary;
#[cfg(test)]
use crate::workspace::translation;
#[cfg(test)]
use crate::workspace::volume;
use crate::workspace::{Workspace, volume_bible};
#[cfg(test)]
use std::collections::BTreeSet;

/// Shared, cheap-to-clone run control toggled by the UI (p pause / s stop) and
/// polled by the pipeline between chunks. 0 = running, 1 = paused, 2 = stopped.
///
/// Also carries the run-wide model-call counter + ceiling (U16 gap 1):
/// every clone shares the same atomics, so parallel pool workers, serial
/// chapters and later volumes of a project run aggregate into one total.
/// The ceiling itself is installed from `AppConfig::max_model_calls` when
/// a run starts; `None` there means unlimited (the fresh-control default).
#[derive(Clone)]
pub struct RunControl {
    state: Arc<AtomicU8>,
    model_calls: Arc<AtomicU64>,
    /// Ceiling stored as limit+1 so 0 can mean "unlimited" (`None`).
    model_call_limit: Arc<AtomicU64>,
}

impl RunControl {
    pub fn new() -> Self {
        Self {
            state: Arc::new(AtomicU8::new(0)),
            model_calls: Arc::new(AtomicU64::new(0)),
            model_call_limit: Arc::new(AtomicU64::new(0)),
        }
    }
    pub fn stop(&self) {
        self.state.store(2, Ordering::Relaxed);
    }
    /// Pause↔resume toggle (no effect once stopped).
    pub fn toggle_pause(&self) {
        let _ = self
            .state
            .compare_exchange(0, 1, Ordering::Relaxed, Ordering::Relaxed)
            .or_else(|_| {
                self.state
                    .compare_exchange(1, 0, Ordering::Relaxed, Ordering::Relaxed)
            });
    }
    pub fn is_paused(&self) -> bool {
        self.state.load(Ordering::Relaxed) == 1
    }
    pub fn is_stopped(&self) -> bool {
        self.state.load(Ordering::Relaxed) == 2
    }
    /// Install the per-run model-call ceiling (`None` = unlimited).
    /// Called once when a pipeline/project run starts, from
    /// `AppConfig::max_model_calls`.
    pub fn set_model_call_limit(&self, limit: Option<u64>) {
        let stored = limit.map_or(0, |n| n.saturating_add(1));
        self.model_call_limit.store(stored, Ordering::Relaxed);
    }
    /// The installed per-run model-call ceiling (`None` = unlimited).
    pub fn model_call_limit(&self) -> Option<u64> {
        match self.model_call_limit.load(Ordering::Relaxed) {
            0 => None,
            stored => Some(stored - 1),
        }
    }
    /// Model calls counted so far this run (all clones aggregate here).
    pub fn model_calls(&self) -> u64 {
        self.model_calls.load(Ordering::Relaxed)
    }
    /// Count one model call about to be made on the attempt path.
    /// Returns the new total, or `Err(limit)` when the call would exceed
    /// the installed ceiling — the caller must then refuse the call
    /// (no network spend) and stop the run; already-committed chunks
    /// stay on disk untouched.
    pub fn count_model_call(&self) -> Result<u64, u64> {
        let count = self.model_calls.fetch_add(1, Ordering::Relaxed) + 1;
        match self.model_call_limit() {
            Some(limit) if count > limit => Err(limit),
            _ => Ok(count),
        }
    }
}

impl Default for RunControl {
    fn default() -> Self {
        Self::new()
    }
}

/// Queue shared by the UI and pipeline. Items are `(vol, chapter)` because chapter
/// numbers repeat across volumes.
///
/// `running` is kept out of `pending`; UI mutations only touch `pending`, so the
/// active chapter cannot be reordered or removed.
#[derive(Clone, Default)]
/// M10 lock discipline (proof): every method below is synchronous and holds the
/// `std::sync::Mutex` only for a short in-memory queue edit, so no `.await`
/// can run while a guard is held. Poisoning recovers via `into_inner` (a panic
/// mid-edit only leaves the queue itself, which stays re-readable).
pub struct ChapterQueue(Arc<Mutex<QueueInner>>);

#[derive(Default)]
struct QueueInner {
    pending: VecDeque<(u32, u32)>,
    running: Option<(u32, u32)>,
}

impl ChapterQueue {
    pub fn new(items: Vec<(u32, u32)>) -> Self {
        Self(Arc::new(Mutex::new(QueueInner {
            pending: items.into_iter().collect(),
            running: None,
        })))
    }

    pub fn seed(&self, items: Vec<(u32, u32)>) {
        let mut g = self.0.lock().unwrap_or_else(|e| e.into_inner());
        for it in items {
            if g.running == Some(it) || g.pending.contains(&it) {
                continue;
            }
            g.pending.push_back(it);
        }
    }

    pub fn next(&self) -> Option<(u32, u32)> {
        let mut g = self.0.lock().unwrap_or_else(|e| e.into_inner());
        g.running = g.pending.pop_front();
        g.running
    }

    /// Pop the next item for `vol`, leaving other volumes queued.
    pub fn next_for(&self, vol: u32) -> Option<(u32, u32)> {
        let mut g = self.0.lock().unwrap_or_else(|e| e.into_inner());
        match g.pending.iter().position(|(v, _)| *v == vol) {
            Some(pos) => {
                let it = g.pending.remove(pos);
                g.running = it;
                it
            }
            None => {
                g.running = None;
                None
            }
        }
    }

    pub fn push_back(&self, vol: u32, ch: u32) -> bool {
        let mut g = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let it = (vol, ch);
        if g.running == Some(it) || g.pending.contains(&it) {
            return false;
        }
        g.pending.push_back(it);
        true
    }

    /// Move a pending item by identity, never by UI position.
    pub fn move_item_up(&self, vol: u32, ch: u32) {
        let mut g = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(pos) = g.pending.iter().position(|&it| it == (vol, ch))
            && pos > 0
        {
            g.pending.swap(pos, pos - 1);
        }
    }

    pub fn move_item_down(&self, vol: u32, ch: u32) {
        let mut g = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(pos) = g.pending.iter().position(|&it| it == (vol, ch))
            && pos + 1 < g.pending.len()
        {
            g.pending.swap(pos, pos + 1);
        }
    }

    pub fn sort_by_number(&self) {
        let mut g = self.0.lock().unwrap_or_else(|e| e.into_inner());
        g.pending.make_contiguous().sort_unstable();
    }

    pub fn remove_item(&self, vol: u32, ch: u32) -> bool {
        let mut g = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(pos) = g.pending.iter().position(|&it| it == (vol, ch)) {
            g.pending.remove(pos);
            true
        } else {
            false
        }
    }

    pub fn snapshot(&self) -> QueueSnapshot {
        let g = self.0.lock().unwrap_or_else(|e| e.into_inner());
        (g.running, g.pending.iter().copied().collect())
    }
}

pub type QueueSnapshot = (Option<(u32, u32)>, Vec<(u32, u32)>);

/// One volume's slice of an auto project-translate run: the volume number, its
/// optional label (for the `VolumeStarted` UI event), and the chapter queue.
#[derive(Clone, Debug)]
pub struct VolumePlan {
    pub vol: u32,
    pub label: Option<String>,
    pub chapters: Vec<u32>,
}

/// Running per-run chapter tallies, summed across every volume of a project run.
#[derive(Default)]
struct Totals {
    done: u32,
    failed: u32,
    need_review: u32,
}

/// How a volume's chapter loop ended.
enum Halt {
    /// All chapters processed; the run may continue to the next volume.
    Completed,
    /// The user stopped the run, or a chapter looped past its re-translate limit.
    /// Either way the whole run halts.
    Stopped,
}

/// How a chapter finished: ran to completion, completed with ≥1 chunk committed
/// unreviewed (flagged for a human), the user stopped the run, or it looped past
/// its re-translate limit (which aborts the whole run).
enum Outcome {
    Completed,
    NeedsReview,
    Stopped,
    Aborted { reason: String },
}

/// How a single chunk resolved: committed after approval, committed unreviewed
/// after exhausting its review attempts (the resilient path), or aborted without
/// writing when rate limits exhausted their retry budget.
enum ChunkOutcome {
    Committed,
    NeedsReview,
    Aborted { reason: String },
}

enum ReviewerAttemptRun {
    Finished(crate::llm::client::Result<(ReviewerOut, Usage)>),
    Stalled(LoopReason),
}

/// Everything one pipeline run needs: the per-provider clients, the project
/// workspace, the model set, the runtime config, the UI event channel, and the
/// shared pause/stop control. Each agent routes to the client for its configured
/// provider via [`ClientSet::for_agent`].
#[derive(Clone)]
pub struct PipelineCtx {
    pub clients: ClientSet,
    pub ws: Workspace,
    pub models: ModelSet,
    pub cfg: AppConfig,
    pub target_language: TargetLanguage,
    /// Detected language of the raw chapters (PROJECT.md, Auto when unknown).
    pub source_language: SourceLanguage,
    pub tx: EventTx,
    pub ctl: RunControl,
    /// The live chapter queue this run drains. Shared with the UI so chapters can be
    /// enqueued / reordered while the run is in flight (see [`ChapterQueue`]).
    pub queue: ChapterQueue,
}

impl PipelineCtx {
    /// Resolve the live client for an agent's configured provider, or an error
    /// naming the missing provider (the run preflight normally catches this).
    fn client_for(&self, agent: &AgentModel) -> anyhow::Result<Arc<dyn LlmClient>> {
        self.clients.for_agent(agent).ok_or_else(|| {
            anyhow::anyhow!(
                "no API key configured for {} (model {})",
                agent.provider.label(),
                agent.model
            )
        })
    }

    /// Domain profile (P2): read from the project's PROJECT.md meta
    /// (`domain`, literary for legacy/missing values). Derived
    /// on demand instead of carried on the context so the ~40 test/app
    /// `PipelineCtx` literals stay untouched; PROJECT.md is small and the
    /// callers are per-chapter/per-attempt beside LLM calls. Gates key
    /// on `domain_profile().is_literary()`; prompt/schema sites pass
    /// the enum through.
    pub(crate) fn domain_profile(&self) -> crate::model::DomainProfile {
        crate::workspace::io::scaffold::read_domain_profile(&self.ws.root)
    }

    /// The exact-match translation memory for this project (process-wide
    /// per root, shared across volumes), or `None` when disabled via
    /// `--no-translation-memory` / `SHOYA_NO_TRANSLATION_MEMORY=1`.
    fn translation_memory(
        &self,
    ) -> Option<std::sync::Arc<crate::llm::translation_memory::TranslationMemory>> {
        if crate::llm::translation_memory::enabled() {
            Some(crate::llm::translation_memory::for_project(&self.ws.root))
        } else {
            None
        }
    }

    /// Flush the TM, leave one stats line in the debug log, and append one
    /// structured per-run stats line to `tm-stats.jsonl` at the project root
    /// (U8). The JSONL append is not debug-gated (Q5 measurement must work
    /// with `SHOYA_DEBUG=0`; it carries counts only, no text). Counters are
    /// taken (reset) per line so aggregation over the file sums runs
    /// without double-counting a long-lived process. No-op when no cache
    /// was opened during this run (never creates the TM file).
    fn flush_translation_memory(&self) {
        if let Some(tm) = crate::llm::translation_memory::existing_for_project(&self.ws.root) {
            tm.flush();
            let s = tm.take_run_stats();
            crate::debug::wire::append(&format!(
                "tm stats hits={} misses={} saved_tokens_est={} entries={} fuzzy_queries={} fuzzy_candidates={}",
                s.hits,
                s.misses,
                s.saved_tokens_est,
                s.entries,
                s.fuzzy_queries,
                s.fuzzy_candidates
            ));
            let effective_source = self.source_language.effective();
            let source_code = effective_source
                .known_code()
                .map(|c| c.as_str())
                .unwrap_or("");
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let line = crate::llm::translation_memory::TmRunStats::new(
                &s,
                source_code,
                self.target_language.code().as_str(),
                ts,
            );
            if let Err(e) =
                crate::llm::translation_memory::append_tm_run_stats(&self.ws.root, &line)
            {
                crate::debug::wire::append(&format!("tm stats append failed: {e}"));
            }
        }
    }

    /// Derive the 1-based volume number from the workspace's `Vol_NN` directory
    /// name so the Orchestrator tool executor can rebuild a fresh `Workspace`.
    fn vol_number(&self) -> u32 {
        snapshot::volume_number(&self.ws)
    }

    /// A clone of this context re-pointed at volume `vol` (same project root,
    /// shared client / config / event channel / run control). Used by the auto
    /// project-translate run to step through volumes with one set of controls.
    fn with_volume(&self, vol: u32) -> PipelineCtx {
        PipelineCtx {
            clients: self.clients.clone(),
            ws: Workspace::new(self.ws.root.clone(), vol),
            models: self.models.clone(),
            cfg: self.cfg.clone(),
            target_language: self.target_language,
            source_language: self.source_language,
            tx: self.tx.clone(),
            ctl: self.ctl.clone(),
            queue: self.queue.clone(),
        }
    }
}

/// Current volume bible text for system prompts (`""` when no bible exists
/// yet). Static for the whole volume, so every call in it shares the same
/// KV-cache-stable prefix.
fn bible_for(ctx: &PipelineCtx) -> String {
    volume_bible::volume_bible_text(&ctx.ws, ctx.vol_number())
}

/// Run the pipeline across `chapters` of one volume (in the given order),
/// emitting the full `AppEvent` sequence. A per-chapter failure is reported as
/// `ChapterFailed` but does NOT abort the run; `PipelineFinished` always fires at
/// the end.
pub async fn run_pipeline(ctx: PipelineCtx, chapters: Vec<u32>) -> anyhow::Result<()> {
    ctx.ctl.set_model_call_limit(ctx.cfg.max_model_calls);
    let project = ctx
        .ws
        .root
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "project".to_string());
    crate::debug::bus::global()
        .start_session(&ctx.ws.root, format!("{project} vol {}", ctx.vol_number()));
    let wd = Watchdog::new(&ctx.cfg);
    let mut acc = Acc::default();
    let mut totals = Totals::default();
    let mut lookahead = LookaheadState::new(&ctx.cfg);
    let vol = ctx.vol_number();
    ctx.queue
        .seed(chapters.into_iter().map(|c| (vol, c)).collect());
    ensure_bible_before_volume(&ctx).await;
    maybe_run_prepass(&ctx, &mut acc).await;
    let halt = run_volume_chapters(&ctx, None, &wd, &mut acc, &mut totals, &mut lookahead).await;
    ctx.flush_translation_memory();
    ctx.tx.send(AppEvent::PipelineFinished {
        chapters_done: totals.done,
        chapters_failed: totals.failed,
        chapters_need_review: totals.need_review,
        stopped: matches!(halt, Halt::Stopped),
        run: acc.run,
    });
    crate::debug::bus::global().end_session();
    Ok(())
}

/// Run the auto project-translate: every volume's queued chapters in `plan` order,
/// under one shared run control / watchdog / cost accumulator, emitting a single
/// `PipelineFinished` at the very end. A `VolumeStarted` precedes each volume so
/// the UI re-points its running volume (chapter numbers repeat across volumes).
/// Stop and a loop-abort halt the whole project, not just the current volume.
pub async fn run_project_pipeline(ctx: PipelineCtx, plan: Vec<VolumePlan>) -> anyhow::Result<()> {
    ctx.ctl.set_model_call_limit(ctx.cfg.max_model_calls);
    let project = ctx
        .ws
        .root
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "project".to_string());
    crate::debug::bus::global().start_session(&ctx.ws.root, format!("{project} project run"));
    let wd = Watchdog::new(&ctx.cfg);
    let mut acc = Acc::default();
    let mut totals = Totals::default();
    let mut stopped = false;
    let mut lookahead = LookaheadState::new(&ctx.cfg);

    for vp in &plan {
        if ctx.ctl.is_stopped() {
            stopped = true;
            break;
        }
        let vctx = ctx.with_volume(vp.vol);
        vctx.queue
            .seed(vp.chapters.iter().map(|&c| (vp.vol, c)).collect());
        vctx.tx.send(AppEvent::VolumeStarted {
            vol: vp.vol,
            label: vp.label.clone(),
        });
        vctx.tx.send(AppEvent::Log {
            level: LogLevel::Info,
            msg: format!(
                "translating Vol.{:02} · {} chapter(s)",
                vp.vol,
                vp.chapters.len()
            ),
        });
        ensure_bible_before_volume(&vctx).await;
        maybe_run_prepass(&vctx, &mut acc).await;
        let halt = run_volume_chapters(
            &vctx,
            Some(vp.vol),
            &wd,
            &mut acc,
            &mut totals,
            &mut lookahead,
        )
        .await;
        if matches!(halt, Halt::Stopped) {
            stopped = true;
            break;
        }
    }

    // Catch live-added chapters in volumes the plan already passed or never listed.
    while !stopped && !ctx.ctl.is_stopped() {
        let (_, pending) = ctx.queue.snapshot();
        let Some(&(vol, _)) = pending.first() else {
            break;
        };
        let vctx = ctx.with_volume(vol);
        vctx.tx.send(AppEvent::VolumeStarted { vol, label: None });
        ensure_bible_before_volume(&vctx).await;
        maybe_run_prepass(&vctx, &mut acc).await;
        let halt =
            run_volume_chapters(&vctx, Some(vol), &wd, &mut acc, &mut totals, &mut lookahead).await;
        if matches!(halt, Halt::Stopped) {
            stopped = true;
            break;
        }
    }

    ctx.flush_translation_memory();
    ctx.tx.send(AppEvent::PipelineFinished {
        chapters_done: totals.done,
        chapters_failed: totals.failed,
        chapters_need_review: totals.need_review,
        stopped,
        run: acc.run,
    });
    crate::debug::bus::global().end_session();
    Ok(())
}

/// Build a `UsageStats` from one API call's token + BYOK-aware cost usage.
fn stats_from_usage(u: &Usage) -> UsageStats {
    UsageStats {
        tokens: to_tokens(u),
        cost_usd: u.cost_usd(),
        tool_calls: 0,
    }
}

/// The two running totals one pipeline run maintains in parallel: `run` spans the
/// whole run (drives the run meter), `chapter` resets at each chapter boundary
/// (drives the chapter meter and the persisted per-chapter total).
#[derive(Default)]
struct Acc {
    run: UsageStats,
    chapter: UsageStats,
    /// Models whose served service tier has already been reported this run.
    tier_noted: HashSet<String>,
}

impl Acc {
    /// Fold one API call's token + cost usage into both totals.
    fn fold(&mut self, u: &Usage) {
        let s = stats_from_usage(u);
        self.run.add(&s);
        self.chapter.add(&s);
    }

    /// Fold `n` Orchestrator tool calls into both totals.
    fn add_tool_calls(&mut self, n: u32) {
        self.run.tool_calls = self.run.tool_calls.saturating_add(n);
        self.chapter.tool_calls = self.chapter.tool_calls.saturating_add(n);
    }
}

/// Report, once per model per run, whether the configured `service_tier` was
/// actually honored. OpenRouter bills whichever tier really served the request,
/// and a flex/priority ask silently falls back to the standard tier on models
/// without tier support — without this echo check the user believes the flex
/// discount (or priority speed-up) is in effect when it isn't.
fn note_served_tier(ctx: &PipelineCtx, acc: &mut Acc, agent: &AgentModel, usage: &Usage) {
    let Some(requested) = ctx.cfg.service_tier else {
        return;
    };
    let model = &agent.model;
    if !acc.tier_noted.insert(model.clone()) {
        return;
    }
    let tier = match requested {
        ServiceTier::Flex => "flex",
        ServiceTier::Priority => "priority",
    };
    let (level, msg) = match usage.served_tier {
        Some(served) if served.satisfies(requested) => (
            LogLevel::Info,
            format!("service tier {tier} active on {model}"),
        ),
        _ => (
            LogLevel::Warn,
            format!("service tier {tier} not applied on {model} — billed at the standard rate"),
        ),
    };
    ctx.tx.send(AppEvent::Log { level, msg });
}

/// Re-emit the running usage totals after a fold. Every pipeline stage reports
/// the same two totals, so the run meter and the chapter meter cannot drift.
fn emit_usage(ctx: &PipelineCtx, acc: &Acc) {
    ctx.tx.send(AppEvent::UsageUpdate {
        run: acc.run,
        chapter: acc.chapter,
    });
}

/// Mark one chunk's text as on disk: the committed-bytes event plus the
/// committed state transition always travel together.
fn emit_chunk_committed(ctx: &PipelineCtx, chapter: u32, index: usize, bytes: usize) {
    ctx.tx.send(AppEvent::ChunkCommitted {
        chapter,
        chunk: index,
        bytes_written: bytes,
    });
    ctx.tx.send(AppEvent::ChunkStateChanged {
        chapter,
        chunk: index,
        state: ChunkState::Committed,
    });
}
// ---------------------------------------------------------------------------
// Parallel chapter translation (spec S4): worker pool with ordered commit.
// The legacy serial loop above stays for `ReviewMode::Always` and
// `ReviewMode::Selective` (which risk-gates the reviewer call); the pool below
// serves `GuardFallback` (default).
// PARALLEL-6

mod attempt;
mod commit;
mod curator;
mod flow;
mod lookahead;
mod pool;
mod pool_support;
mod prescreen;
mod presync;
mod presync_structured;
mod repair;
mod review;
mod risk;
pub mod snapshot;
mod style_refine;
mod telemetry;
mod watchdog;
mod worker;
use self::flow::{ensure_bible_before_volume, maybe_run_prepass, run_volume_chapters};
#[cfg(test)]
use self::worker::{process_chunk, process_chunk_with_lookahead};

use self::attempt::to_tokens;
#[cfg(test)]
use self::attempt::{
    LENGTH_RETRY_FEEDBACK, REPETITION_RETRY_FEEDBACK, build_reference_ctx,
    build_reference_ctx_for_language, build_scoped_reference_ctx, contains_thai_script,
    fresh_translator_input, metadata_hold_exhausted, metadata_ping_exhausted,
    reviewer_rejected_without_actionable_feedback, run_translator_attempt, target_characters,
    target_glossary_terms,
};
#[cfg(test)]
use self::commit::{
    approved_predecessor_tail, commit_parallel_chunk, dispatch_bound, dispatcher_stall_tripped,
    dynamic_dispatch_stagger_ms, parse_retry_after_secs, pop_contiguous_ready,
    predecessor_continuity, process_chapter_parallel,
};
#[cfg(test)]
use self::flow::{StallRetryNext, clean_committed_after_pool_abort, stall_retranslate_next};
use self::lookahead::LookaheadState;
#[cfg(test)]
use self::lookahead::{LookaheadOwner, abort_owned_lookahead, discard_prepared_lookahead};
#[cfg(test)]
use self::pool::{
    ParallelChunkResult, ParallelSnapshot, PressureKind, should_skip_orchestrator_turn,
    translate_chunk_parallel_worker,
};
use self::watchdog::{LoopReason, Watchdog};
#[cfg(test)]
use self::watchdog::{looks_like_degenerate_repetition, source_repetition_budget};

#[cfg(test)]
use self::presync::{
    ORCHESTRATOR_MAX_TOOL_ROUNDS, chunk_proper_nouns_covered, fold_presync_outcome,
    metadata_tool_rounds, proper_noun_candidates, run_chapter_presync, spawn_next_chapter_presync,
    term_in_chunk,
};
#[cfg(test)]
use self::repair::{
    dialogue_span_plan, guard_parallel_translation, missing_glossary_stems_for_source,
    paragraph_block_ranges, paragraph_blocks, span_repair_plan, splice_paragraph,
    splice_span_repair,
};
#[cfg(test)]
use self::review::{
    assess_draft, combine_review_feedback, reconcile_coherence_issue,
    retry_feedback_preserving_reviews, strip_translation_markers,
};
#[cfg(test)]
use self::style_refine::target_style_context;

#[cfg(test)]
mod tests;
