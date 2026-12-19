//! Chunk lookahead: speculation, owner tracking and discard accounting (from `pipeline.rs`; unchanged).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::agents::chunk::Chunk;
use crate::agents::translator::{TranslatorInput, TranslatorStreamError};
use crate::llm::Usage;
use crate::model::{
    AgentModel, AgentRole, AppConfig, AppEvent, EventTx, LogLevel, ThoughtProcessField,
    TranslatorOut,
};

use super::attempt::{
    ping_tick_budget, ping_tick_budget_exhausted, replay_buffered_translator_events,
    run_translator_attempt,
};
use super::watchdog::{LoopReason, Watchdog};
use super::{Acc, PipelineCtx, emit_usage, note_served_tier};

pub(super) enum TranslatorAttemptRun {
    Finished(Box<Result<(TranslatorOut, Usage, bool), TranslatorStreamError>>),
    Repeated(Option<Box<(TranslatorOut, Usage, bool)>>),
    Stalled(LoopReason),
}

pub(super) enum BufferedTranslatorEvent {
    Stream(String),
    Thought {
        field: ThoughtProcessField,
        delta: String,
    },
}

#[derive(Clone)]
pub(super) enum TranslatorEventSink {
    Live {
        tx: EventTx,
        chapter: u32,
        chunk: usize,
        attempt: u32,
    },
    Buffered(Arc<Mutex<Vec<BufferedTranslatorEvent>>>),
}

impl TranslatorEventSink {
    pub(super) fn stream(&self, delta: &str) {
        match self {
            Self::Live {
                tx, chapter, chunk, ..
            } => tx.send(AppEvent::StreamDelta {
                chapter: *chapter,
                chunk: *chunk,
                role: AgentRole::Translator,
                delta: delta.to_string(),
            }),
            Self::Buffered(events) => events
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(BufferedTranslatorEvent::Stream(delta.to_string())),
        }
    }

    pub(super) fn thought(&self, field: ThoughtProcessField, delta: &str) {
        match self {
            Self::Live {
                tx,
                chapter,
                chunk,
                attempt,
            } => tx.send(AppEvent::ThoughtProcessDelta {
                chapter: *chapter,
                chunk: *chunk,
                attempt: *attempt,
                field,
                delta: delta.to_string(),
            }),
            Self::Buffered(events) => events.lock().unwrap_or_else(|e| e.into_inner()).push(
                BufferedTranslatorEvent::Thought {
                    field,
                    delta: delta.to_string(),
                },
            ),
        }
    }
}

pub(super) struct LookaheadCompletion {
    run: TranslatorAttemptRun,
    events: Vec<BufferedTranslatorEvent>,
}

pub(super) struct PreparedLookahead {
    input: TranslatorInput,
    chapter: u32,
    chunk: usize,
    owner: LookaheadOwner,
}

impl Drop for PreparedLookahead {
    fn drop(&mut self) {
        self.owner.abort();
    }
}

pub(super) struct OwnedLookaheadTask {
    handle: tokio::task::JoinHandle<LookaheadCompletion>,
    model: AgentModel,
    chapter: u32,
    chunk: usize,
}

/// Who owns the one speculative translator task for the next chunk.
/// M10 lock discipline (proof): the inner `std::sync::Mutex` is only locked
/// for short synchronous takes/replaces — including inside `poll_fn`, which
/// never suspends while the guard is held — and poisoning recovers via
/// `into_inner` (the slot is plain `Option` task state, re-readable).
#[derive(Clone, Default)]
pub(super) struct LookaheadOwner(Arc<Mutex<Option<OwnedLookaheadTask>>>);

impl LookaheadOwner {
    fn install(&self, task: OwnedLookaheadTask) {
        let replaced = self
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .replace(task);
        debug_assert!(replaced.is_none(), "only one lookahead task may be owned");
        if let Some(previous) = replaced {
            previous.handle.abort();
        }
    }

    pub(super) fn take(&self) -> Option<OwnedLookaheadTask> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    fn abort(&self) {
        if let Some(task) = self.0.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            task.handle.abort();
        }
    }
}

pub(super) async fn await_owned_lookahead(
    owner: &LookaheadOwner,
) -> Option<Result<LookaheadCompletion, tokio::task::JoinError>> {
    std::future::poll_fn(|cx| {
        let mut slot = owner.0.lock().unwrap_or_else(|e| e.into_inner());
        let Some(task) = slot.as_mut() else {
            return std::task::Poll::Ready(None);
        };
        match std::future::Future::poll(std::pin::Pin::new(&mut task.handle), cx) {
            std::task::Poll::Ready(result) => std::task::Poll::Ready(Some(result)),
            std::task::Poll::Pending => std::task::Poll::Pending,
        }
    })
    .await
}

const LOOKAHEAD_PRESSURE_FAILURE_LIMIT: u8 = 2;

pub(super) struct LookaheadState {
    pub(super) enabled: bool,
    pub(super) pressure_failures: u8,
}

impl LookaheadState {
    pub(super) fn new(cfg: &AppConfig) -> Self {
        Self {
            enabled: cfg.parallel_lookahead,
            pressure_failures: 0,
        }
    }

    fn note_provider_pressure(&mut self, tx: &EventTx) {
        self.pressure_failures = self.pressure_failures.saturating_add(1);
        if self.pressure_failures >= LOOKAHEAD_PRESSURE_FAILURE_LIMIT && self.enabled {
            self.enabled = false;
            tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: "parallel lookahead disabled for this run after repeated provider pressure"
                    .to_string(),
            });
        }
    }
}

pub(super) fn completed_lookahead_usage(run: &TranslatorAttemptRun) -> Option<Usage> {
    match run {
        TranslatorAttemptRun::Finished(result) => result.as_ref().as_ref().ok().map(|r| r.1),
        TranslatorAttemptRun::Repeated(Some(completed)) => Some(completed.1),
        TranslatorAttemptRun::Repeated(None) | TranslatorAttemptRun::Stalled(_) => None,
    }
}

pub(super) fn lookahead_hit_provider_pressure(run: &TranslatorAttemptRun) -> bool {
    matches!(
        run,
        TranslatorAttemptRun::Finished(result)
            if result.as_ref().as_ref().is_err_and(TranslatorStreamError::is_provider_pressure)
    )
}

pub(super) fn account_discarded_lookahead(
    ctx: &PipelineCtx,
    acc: &mut Acc,
    state: &mut LookaheadState,
    model: &AgentModel,
    completion: &LookaheadCompletion,
) {
    if let Some(usage) = completed_lookahead_usage(&completion.run) {
        acc.fold(&usage);
        note_served_tier(ctx, acc, model, &usage);
        emit_usage(ctx, acc);
    }
    if lookahead_hit_provider_pressure(&completion.run) {
        state.note_provider_pressure(&ctx.tx);
    }
}

pub(super) fn spawn_lookahead(
    ctx: &PipelineCtx,
    chapter: u32,
    chunk: &Chunk,
    input: TranslatorInput,
    owner: &LookaheadOwner,
) -> anyhow::Result<PreparedLookahead> {
    let client = ctx.client_for(&input.model)?;
    let task_input = input.clone();
    let cfg = ctx.cfg.clone();
    let ctl = ctx.ctl.clone();
    let tm = ctx.translation_memory();
    let events = Arc::new(Mutex::new(Vec::new()));
    let task_events = Arc::clone(&events);
    let chunk_index = chunk.index;
    let handle = tokio::spawn(async move {
        // One chunk ahead at most, and only after a short head start for the
        // owning chunk — a stale lookahead is discarded work billed to the key.
        // Skipped under `cfg(test)` so the mock-clock suite stays deterministic.
        if !cfg!(test) {
            tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
        }
        let wd = Watchdog::new(&cfg);
        let run = run_translator_attempt(
            client.as_ref(),
            &task_input,
            tm.as_deref(),
            &wd,
            &ctl,
            TranslatorEventSink::Buffered(Arc::clone(&task_events)),
            Some(
                crate::debug::bus::DebugScope::new("translator")
                    .with_chapter(chapter)
                    .with_chunk(chunk_index, task_input.attempt),
            ),
        )
        .await;
        let events = std::mem::take(&mut *task_events.lock().unwrap_or_else(|e| e.into_inner()));
        LookaheadCompletion { run, events }
    });

    ctx.tx.send(AppEvent::Log {
        level: LogLevel::Info,
        msg: format!(
            "lookahead started · chapter {chapter} chunk {}",
            chunk.index + 1
        ),
    });
    owner.install(OwnedLookaheadTask {
        handle,
        model: input.model.clone(),
        chapter,
        chunk: chunk.index,
    });
    Ok(PreparedLookahead {
        input,
        chapter,
        chunk: chunk.index,
        owner: owner.clone(),
    })
}

pub(super) async fn discard_prepared_lookahead(
    ctx: &PipelineCtx,
    draft: PreparedLookahead,
    acc: &mut Acc,
    state: &mut LookaheadState,
    reason: &str,
) {
    draft.owner.abort();
    let Some(joined) = await_owned_lookahead(&draft.owner).await else {
        return;
    };
    let _ = draft.owner.take();
    match joined {
        Ok(completion) => {
            account_discarded_lookahead(ctx, acc, state, &draft.input.model, &completion);
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Info,
                msg: format!(
                    "lookahead discarded · chapter {} chunk {} · {reason}",
                    draft.chapter,
                    draft.chunk + 1
                ),
            });
        }
        Err(error) if error.is_cancelled() => ctx.tx.send(AppEvent::Log {
            level: LogLevel::Info,
            msg: format!(
                "lookahead cancelled · chapter {} chunk {} · {reason}",
                draft.chapter,
                draft.chunk + 1
            ),
        }),
        Err(error) => ctx.tx.send(AppEvent::Log {
            level: LogLevel::Warn,
            msg: format!(
                "lookahead discarded · chapter {} chunk {} · task failed: {error}",
                draft.chapter,
                draft.chunk + 1
            ),
        }),
    }
}

pub(super) async fn abort_owned_lookahead(
    ctx: &PipelineCtx,
    owner: &LookaheadOwner,
    acc: &mut Acc,
    state: &mut LookaheadState,
    reason: &str,
) {
    let Some(task) = owner.take() else {
        return;
    };
    task.handle.abort();
    match task.handle.await {
        Ok(completion) => {
            account_discarded_lookahead(ctx, acc, state, &task.model, &completion);
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Info,
                msg: format!(
                    "lookahead discarded · chapter {} chunk {} · {reason}",
                    task.chapter,
                    task.chunk + 1
                ),
            });
        }
        Err(error) if error.is_cancelled() => ctx.tx.send(AppEvent::Log {
            level: LogLevel::Info,
            msg: format!(
                "lookahead cancelled · chapter {} chunk {} · {reason}",
                task.chapter,
                task.chunk + 1
            ),
        }),
        Err(error) => ctx.tx.send(AppEvent::Log {
            level: LogLevel::Warn,
            msg: format!(
                "lookahead discarded · chapter {} chunk {} · task failed: {error}",
                task.chapter,
                task.chunk + 1
            ),
        }),
    }
}

pub(super) async fn resolve_prepared_lookahead(
    ctx: &PipelineCtx,
    draft: PreparedLookahead,
    canonical: &TranslatorInput,
    acc: &mut Acc,
    wd: &Watchdog,
    state: &mut LookaheadState,
) -> Option<TranslatorAttemptRun> {
    if !state.enabled {
        discard_prepared_lookahead(
            ctx,
            draft,
            acc,
            state,
            "lookahead was disabled for this run",
        )
        .await;
        return None;
    }
    if draft.input != *canonical {
        discard_prepared_lookahead(ctx, draft, acc, state, "canonical Translator input changed")
            .await;
        return None;
    }

    // Ping budget (`cfg.timeout()` at 120 ms ticks): without a cap this
    // resolve loop pings the watchdog forever behind a wedged lookahead
    // task. Exhaustion discards the speculation through the existing
    // discard path (abort + accounting + `None` result).
    let max_ticks = ping_tick_budget(ctx.cfg.timeout(), Duration::from_millis(120));
    let mut ticks = 0u32;
    let joined = loop {
        tokio::select! {
            result = await_owned_lookahead(&draft.owner) => break result?,
            _ = tokio::time::sleep(Duration::from_millis(120)) => {
                ticks += 1;
                if ping_tick_budget_exhausted(ticks, max_ticks) {
                    let reason = format!(
                        "lookahead exceeded its resolve ping budget ({max_ticks} ticks)"
                    );
                    discard_prepared_lookahead(ctx, draft, acc, state, &reason).await;
                    return None;
                }
                wd.ping();
                if ctx.ctl.is_paused() || ctx.ctl.is_stopped() {
                    draft.owner.abort();
                    break await_owned_lookahead(&draft.owner).await?;
                }
            }
        }
    };
    let _ = draft.owner.take();

    let completion = match joined {
        Ok(completion) => completion,
        Err(error) if error.is_cancelled() => {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Info,
                msg: format!(
                    "lookahead cancelled · chapter {} chunk {} · run paused or stopped",
                    draft.chapter,
                    draft.chunk + 1
                ),
            });
            return None;
        }
        Err(error) => {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!(
                    "lookahead discarded · chapter {} chunk {} · task failed: {error}",
                    draft.chapter,
                    draft.chunk + 1
                ),
            });
            return None;
        }
    };

    if !matches!(completion.run, TranslatorAttemptRun::Finished(ref result) if result.is_ok()) {
        account_discarded_lookahead(ctx, acc, state, &draft.input.model, &completion);
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Warn,
            msg: format!(
                "lookahead discarded · chapter {} chunk {} · speculative Translator failed",
                draft.chapter,
                draft.chunk + 1
            ),
        });
        return None;
    }

    replay_buffered_translator_events(
        ctx,
        draft.chapter,
        draft.chunk,
        canonical.attempt,
        completion.events,
    );
    ctx.tx.send(AppEvent::Log {
        level: LogLevel::Info,
        msg: format!(
            "lookahead reused · chapter {} chunk {} · canonical input matched",
            draft.chapter,
            draft.chunk + 1
        ),
    });
    Some(completion.run)
}
