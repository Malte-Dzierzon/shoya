//! Refine subagent: delegation, checkpoints and loop guards (from refine.rs; unchanged).

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use serde_json::json;

use futures::{StreamExt, stream};

use crate::agents::subagent::{ChildMessage, SubagentRole, SubagentSpec};
use crate::llm::client::LlmClient;
use crate::llm::tool_loop::ToolExecutor;
use crate::llm::{ChatRequest, ChatResponse, Choice, LlmError, ResponseMessage, ToolCall};
use crate::model::{AppEvent, EventTx, LogLevel, RefineSubagentStatus, ToolResult};

use super::executor::RefineTools;
use super::session::{ParallelToolBatch, ToolExecution, refine_tool_parallelism};
use super::turns::{run_compacting_tool_loop, summarize_args, tool_result_first_line};
use super::{
    SUBAGENT_MAX_TOOL_ROUNDS, SUBAGENT_RATE_LIMIT_MAX_RETRIES, SUBAGENT_RATE_LIMIT_MAX_SLEEP_SECS,
};

/// One delegated child, packed so foreground and background take the same path.
pub(super) struct SubagentRun {
    pub(super) client: std::sync::Arc<dyn LlmClient>,
    /// Already the child's own executor, carrying its role and event path.
    pub(super) executor: RefineTools,
    pub(super) event_id: String,
    pub(super) task_depth: usize,
    pub(super) req: ChatRequest,
    pub(super) initial_tool_call_count: usize,
    pub(super) checkpoint: SubagentCheckpointState,
    pub(super) handle: crate::agents::subagent::RunHandle,
}

/// What a caller has to decide before a child can start.
pub(super) struct LaunchSpec {
    pub(super) event_id: String,
    pub(super) role: SubagentRole,
    pub(super) title: String,
    pub(super) background: bool,
    pub(super) req: ChatRequest,
    pub(super) initial_tool_call_count: usize,
    pub(super) checkpoint: SubagentCheckpointState,
}

/// Run a child to the end and close it out. The registry and the UI learn how
/// it finished from here and nowhere else, so a foreground child and a
/// backgrounded one report identically.
pub(super) async fn drive_subagent(run: SubagentRun) -> ToolResult {
    let SubagentRun {
        client,
        executor,
        event_id,
        task_depth,
        req,
        initial_tool_call_count,
        checkpoint,
        handle,
    } = run;
    let checkpoint_id = checkpoint.id().to_string();
    let tx = executor.tx.clone();
    let registry = executor.registry.clone();

    let outcome = run_compacting_tool_loop(
        client.as_ref(),
        req,
        &executor,
        &tx,
        SubagentLoopOptions::new(SUBAGENT_MAX_TOOL_ROUNDS, task_depth, &event_id)
            .initial_tool_call_count(initial_tool_call_count)
            .checkpoint(checkpoint)
            .controls(handle),
    )
    .await;

    let (status, result) = match outcome {
        Ok(outcome) => {
            let report = outcome
                .response
                .choices
                .first()
                .and_then(|c| c.message.content.clone())
                .unwrap_or_default();
            (
                RefineSubagentStatus::Succeeded,
                ToolResult::ok(format!(
                    "sub-agent finished ({} tool call(s)):\n{report}",
                    outcome.tool_calls
                )),
            )
        }
        Err(LlmError::Canceled) => (
            RefineSubagentStatus::Canceled,
            ToolResult::err(format!(
                "sub-agent cancelled; checkpoint `{checkpoint_id}` kept for resume"
            )),
        ),
        Err(e) => (
            RefineSubagentStatus::Failed,
            ToolResult::err(format!(
                "sub-agent interrupted; checkpoint `{checkpoint_id}` kept for resume: {e}"
            )),
        ),
    };

    let json = serde_json::to_string(&result).unwrap_or_default();
    let summary = tool_result_first_line(&json);
    registry.finish(&event_id, status, json);
    emit_subagent_terminal(&tx, &event_id, status, summary);
    result
}

/// A line of a child's own conversation, so its block can be opened and read.
/// Silent for the root agent, whose transcript is the screen.
pub(super) fn emit_subagent_turn(tx: &EventTx, parent_path: &str, text: String) {
    if parent_path.is_empty() || text.trim().is_empty() {
        return;
    }
    tx.send(AppEvent::RefineSubagentTurn {
        id: parent_path.to_string(),
        text,
    });
}

pub(super) fn emit_subagent_activity(
    tx: &EventTx,
    parent_path: &str,
    _task_depth: usize,
    activity: String,
) {
    if parent_path.is_empty() {
        return;
    }
    tx.send(AppEvent::RefineSubagentActivity {
        id: parent_path.to_string(),
        activity,
    });
}

pub(super) fn emit_subagent_terminal(
    tx: &EventTx,
    event_id: &str,
    status: RefineSubagentStatus,
    summary: String,
) {
    if event_id.is_empty() {
        return;
    }
    tx.send(AppEvent::RefineSubagentFinished {
        id: event_id.to_string(),
        status,
        summary,
    });
}

pub(super) fn tool_call_failure_payload(call: &ToolCall, e: anyhow::Error) -> String {
    json!({
        "ok": false,
        "message": format!("tool '{}' failed: {e}", call.function.name)
    })
    .to_string()
}

pub(super) async fn execute_tool_call_result(
    executor: &dyn ToolExecutor,
    call: &ToolCall,
) -> String {
    match executor.execute_call(call).await {
        Ok(payload) => payload,
        Err(e) => tool_call_failure_payload(call, e),
    }
}

pub(super) async fn execute_tool_calls_parallel(
    executor: &dyn ToolExecutor,
    calls: &[ToolCall],
) -> Vec<ToolExecution> {
    let limit = refine_tool_parallelism().min(calls.len()).max(1);
    stream::iter(calls.iter().cloned())
        .map(|call| async move {
            let result = execute_tool_call_result(executor, &call).await;
            ToolExecution { call, result }
        })
        .buffered(limit)
        .collect()
        .await
}

pub(super) fn tool_activity(call: &ToolCall) -> String {
    let action = match call.function.name.as_str() {
        "list_volumes" => "listing volumes",
        "list_chapters" => "listing chapters",
        "read_chapter" => "reading chapter",
        "grep_chapter" => "searching chapter",
        "read_meta" => "reading metadata",
        "list_flagged_chunks" => "checking review-needed chunks",
        "update_plan" => "updating plan",
        "read_lexicon" => "reading lexicon",
        "search_project" => "searching project",
        "upsert_character" => "updating character roster",
        "merge_character" => "merging characters",
        "remove_character" => "removing character",
        "upsert_glossary_term" => "updating glossary",
        "remove_glossary_term" => "removing glossary term",
        "set_recap" => "updating recap",
        "set_chapter_summary" => "updating chapter summary",
        "set_synopsis" => "updating synopsis",
        "append_style_note" => "updating style notes",
        "add_style_example" => "adding style example",
        "add_continuity_note" => "adding continuity note",
        "replace_chapter_text" => "rewriting chapter",
        "edit_chapter" => "editing chapter",
        "multi_edit_chapter" => "editing chapter",
        "replace_across_project" => "replacing across project",
        "retranslate_chapter" => "queueing retranslation",
        "refine_chapter_with_feedback" => "queueing focused retranslation",
        "task" => "waiting on nested sub-agent",
        "ask_user" => "waiting for user",
        other => other,
    };
    let detail = summarize_args(&call.function.arguments);
    if detail.is_empty() || detail == "{}" {
        action.to_string()
    } else {
        format!("{action} · {detail}")
    }
}

pub(super) fn tool_batch_activity(calls: &[ToolCall], kind: ParallelToolBatch) -> String {
    if calls.len() == 1 {
        return tool_activity(&calls[0]);
    }
    match kind {
        ParallelToolBatch::ReadOnly => format!("running {} read-only tools", calls.len()),
        ParallelToolBatch::Task => format!("waiting on {} nested sub-agents", calls.len()),
    }
}

pub(super) fn subagent_rate_limit_wait(retry_after: u64) -> u64 {
    retry_after.min(SUBAGENT_RATE_LIMIT_MAX_SLEEP_SECS)
}

pub(super) async fn subagent_chat_resuming_after_rate_limit(
    client: &dyn LlmClient,
    req: &ChatRequest,
    tx: &EventTx,
    task_depth: usize,
    parent_path: &str,
    phase: &str,
) -> crate::llm::client::Result<ChatResponse> {
    let mut retry = 0u32;
    loop {
        match client.chat(req).await {
            Ok(resp) => return Ok(resp),
            Err(LlmError::RateLimited {
                retry_after,
                message,
                ..
            }) => {
                retry += 1;
                if retry > SUBAGENT_RATE_LIMIT_MAX_RETRIES {
                    return Err(LlmError::RateLimited {
                        retry_after,
                        message: format!(
                            "rate limited {SUBAGENT_RATE_LIMIT_MAX_RETRIES} times while {phase}: {message}"
                        ),
                        limit_source: None,
                        reset_after_secs: None,
                    });
                }
                let wait = subagent_rate_limit_wait(retry_after);
                let msg = if message.trim().is_empty() {
                    format!("rate limited while {phase}; retrying in {wait}s")
                } else {
                    format!(
                        "rate limited while {phase}; retrying in {wait}s · {}",
                        summarize_args(&message)
                    )
                };
                emit_subagent_activity(tx, parent_path, task_depth, msg.clone());
                tx.send(AppEvent::Log {
                    level: LogLevel::Warn,
                    msg: format!(
                        "Refine sub-agent {msg} (retry {retry}/{SUBAGENT_RATE_LIMIT_MAX_RETRIES})"
                    ),
                });
                tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
            }
            Err(e) => return Err(e),
        }
    }
}

pub(super) struct SubagentCheckpointState {
    root: PathBuf,
    checkpoint: crate::workspace::refine_session::SubagentCheckpoint,
}

impl SubagentCheckpointState {
    pub(super) fn for_request(
        root: PathBuf,
        id: String,
        spec: SubagentSpec,
        req: &ChatRequest,
        max_rounds: usize,
    ) -> Self {
        let now = chrono::Utc::now();
        Self {
            root,
            checkpoint: crate::workspace::refine_session::SubagentCheckpoint {
                id,
                task: spec.task,
                scope: spec.scope,
                role: spec.role.label().to_string(),
                model: req.model.clone(),
                reasoning: req.reasoning.clone(),
                messages: req.messages.clone(),
                tool_call_count: 0,
                max_rounds,
                depth: spec.depth,
                created: now,
                updated: now,
            },
        }
    }

    pub(super) fn from_existing(
        root: PathBuf,
        checkpoint: crate::workspace::refine_session::SubagentCheckpoint,
    ) -> Self {
        Self { root, checkpoint }
    }

    pub(super) fn id(&self) -> &str {
        &self.checkpoint.id
    }

    pub(super) fn save(&mut self, req: &ChatRequest, tool_call_count: usize, tx: &EventTx) {
        self.checkpoint.model = req.model.clone();
        self.checkpoint.reasoning = req.reasoning.clone();
        self.checkpoint.messages = req.messages.clone();
        self.checkpoint.tool_call_count = tool_call_count;
        self.checkpoint.updated = chrono::Utc::now();
        if let Err(e) =
            crate::workspace::refine_session::save_subagent(&self.root, &self.checkpoint)
        {
            tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!("could not save Refine sub-agent checkpoint: {e}"),
            });
        }
    }

    pub(super) fn delete(self, tx: &EventTx) {
        if let Err(e) =
            crate::workspace::refine_session::delete_subagent(&self.root, &self.checkpoint.id)
        {
            tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!("could not remove completed Refine sub-agent checkpoint: {e}"),
            });
        }
    }
}

pub(super) fn save_subagent_checkpoint(
    checkpoint: Option<&mut SubagentCheckpointState>,
    req: &ChatRequest,
    tool_call_count: usize,
    tx: &EventTx,
) {
    if let Some(checkpoint) = checkpoint {
        checkpoint.save(req, tool_call_count, tx);
    }
}

pub(super) fn finish_subagent_checkpoint(
    checkpoint: &mut Option<SubagentCheckpointState>,
    tx: &EventTx,
) {
    if let Some(checkpoint) = checkpoint.take() {
        checkpoint.delete(tx);
    }
}

pub(super) struct SubagentLoopOptions {
    pub(super) max_rounds: usize,
    pub(super) task_depth: usize,
    pub(super) parent_path: String,
    pub(super) initial_tool_call_count: usize,
    pub(super) checkpoint: Option<SubagentCheckpointState>,
    /// Stops this child between rounds. A background child is not inside the
    /// parent turn's future tree, so dropping that tree cannot reach it.
    pub(super) cancel: Option<Arc<AtomicBool>>,
    /// Abandons the model call already in flight, for an interjected message.
    pub(super) interrupt: Option<Arc<AtomicBool>>,
    pub(super) inbox: Option<tokio::sync::mpsc::UnboundedReceiver<ChildMessage>>,
}

impl SubagentLoopOptions {
    pub(super) fn new(
        max_rounds: usize,
        task_depth: usize,
        parent_path: impl Into<String>,
    ) -> Self {
        Self {
            max_rounds,
            task_depth,
            parent_path: parent_path.into(),
            initial_tool_call_count: 0,
            checkpoint: None,
            cancel: None,
            interrupt: None,
            inbox: None,
        }
    }

    pub(super) fn controls(mut self, handle: crate::agents::subagent::RunHandle) -> Self {
        self.cancel = Some(handle.cancel);
        self.interrupt = Some(handle.interrupt);
        self.inbox = Some(handle.inbox);
        self
    }

    pub(super) fn initial_tool_call_count(mut self, count: usize) -> Self {
        self.initial_tool_call_count = count;
        self
    }

    pub(super) fn checkpoint(mut self, checkpoint: SubagentCheckpointState) -> Self {
        self.checkpoint = Some(checkpoint);
        self
    }
}

pub(super) fn subagent_budget_summary(max_rounds: usize, tool_call_count: usize) -> String {
    format!(
        "Sub-agent reached the {max_rounds}-round tool budget after {tool_call_count} tool call(s). It stopped to avoid an infinite loop. Treat any edits already written to disk as applied, then continue with a smaller follow-up task if more work remains."
    )
}

pub(super) fn synthetic_subagent_budget_response(
    max_rounds: usize,
    tool_call_count: usize,
) -> ChatResponse {
    ChatResponse {
        id: None,
        model: None,
        service_tier: None,
        usage: None,
        choices: vec![Choice {
            index: 0,
            finish_reason: Some("tool_budget".to_string()),
            message: ResponseMessage {
                role: Some("assistant".to_string()),
                content: Some(subagent_budget_summary(max_rounds, tool_call_count)),
                tool_calls: None,
            },
        }],
    }
}
