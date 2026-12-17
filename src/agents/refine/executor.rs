//! Refine tool executor (from refine.rs; unchanged).

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::json;

use crate::agents::subagent::{
    ChildMessage, Collected, Delivery, MAX_LIVE_SUBAGENTS, SubagentRegistry, SubagentRole,
    SubagentSpec,
};
use crate::llm::client::LlmClient;
use crate::llm::tool_loop::ToolExecutor;
use crate::llm::{ChatRequest, Message, ToolCall};
use crate::model::{AppEvent, EventTx, LogLevel, RefineQuestion, ToolResult};

use super::diff::approval_preview;
use super::session::{
    RefineCtx, RefineInteract, UserTurn, decode_answers, parse_ask_user, subagent_event_id,
};
use super::subagent::{
    LaunchSpec, SubagentCheckpointState, SubagentRun, drive_subagent, emit_subagent_activity,
};
use super::tools::{dispatch_refine_tool, dispatch_refine_tool_for_owner};
use super::turns::{subagent_report, truncate_chars};
use super::{ApprovalMode, MAX_SUBAGENT_DEPTH, SUBAGENT_MAX_TOOL_ROUNDS};

/// Parse tool arguments, mapping failure to the tool's `bad {tool} args` error.
/// Same shape as the `parse_args` helper in the lexicon tools; kept local so
/// each module's error prefix stays byte-identical.
fn parse_args<'a, T>(tool: &'static str, arguments_json: &'a str) -> Result<T, ToolResult>
where
    T: serde::Deserialize<'a>,
{
    serde_json::from_str(arguments_json)
        .map_err(|e| ToolResult::err(format!("bad {tool} args: {e}")))
}

pub struct RefineTools {
    root: PathBuf,
    default_vol: u32,
    pub(super) tx: EventTx,
    /// Enables `task`; absent in tests.
    client: Option<std::sync::Arc<dyn LlmClient>>,
    model: crate::model::AgentModel,
    pub(super) can_spawn: bool,
    depth: usize,
    path: String,
    interact: RefineInteract,
    target_language: crate::model::TargetLanguage,
    /// What this executor is allowed to run. The root agent is `General`; a
    /// child carries whatever role spawned it.
    role: SubagentRole,
    /// Every run this session has started. Shared with the agent task, not the
    /// turn, which is what lets a background child outlive its turn.
    pub(super) registry: SubagentRegistry,
    /// The root agent's mid-run steering queue, so a child can report upward.
    steering: Arc<Mutex<VecDeque<UserTurn>>>,
}

impl RefineTools {
    #[cfg(test)]
    pub fn new(root: PathBuf, default_vol: u32, tx: EventTx) -> Self {
        Self {
            root,
            default_vol,
            tx,
            client: None,
            model: crate::model::AgentModel::openrouter(""),
            can_spawn: false,
            depth: 0,
            path: String::new(),
            interact: RefineInteract::default(),
            target_language: crate::model::TargetLanguage::Thai,
            role: SubagentRole::General,
            registry: SubagentRegistry::default(),
            steering: Arc::new(Mutex::new(VecDeque::new())),
        }
    }

    #[cfg(test)]
    pub fn with_agent(
        root: PathBuf,
        default_vol: u32,
        tx: EventTx,
        client: std::sync::Arc<dyn LlmClient>,
        model: crate::model::AgentModel,
        interact: RefineInteract,
    ) -> Self {
        Self {
            root,
            default_vol,
            tx,
            client: Some(client),
            model,
            can_spawn: true,
            depth: 0,
            path: String::new(),
            interact,
            target_language: crate::model::TargetLanguage::Thai,
            role: SubagentRole::General,
            registry: SubagentRegistry::default(),
            steering: Arc::new(Mutex::new(VecDeque::new())),
        }
    }

    #[cfg(test)]
    pub(super) fn sharing(
        mut self,
        registry: SubagentRegistry,
        steering: Arc<Mutex<VecDeque<UserTurn>>>,
    ) -> Self {
        self.registry = registry;
        self.steering = steering;
        self
    }

    /// The root executor for one Refine session.
    pub fn for_ctx(ctx: &RefineCtx, registry: SubagentRegistry) -> Self {
        Self {
            root: ctx.root.clone(),
            default_vol: ctx.default_vol,
            tx: ctx.tx.clone(),
            client: Some(ctx.client.clone()),
            model: ctx.model.clone(),
            can_spawn: true,
            depth: 0,
            path: String::new(),
            interact: ctx.interact.clone(),
            target_language: ctx.target_language,
            role: SubagentRole::General,
            registry,
            steering: ctx.steering.clone(),
        }
    }

    pub(super) fn child(&self, path: String, role: SubagentRole) -> Self {
        Self {
            root: self.root.clone(),
            default_vol: self.default_vol,
            tx: self.tx.clone(),
            client: self.client.clone(),
            model: self.model.clone(),
            can_spawn: self.can_spawn && self.depth + 1 < MAX_SUBAGENT_DEPTH && role.allows("task"),
            depth: self.depth + 1,
            path,
            interact: self.interact.clone(),
            target_language: self.target_language,
            role,
            registry: self.registry.clone(),
            steering: self.steering.clone(),
        }
    }

    async fn request_approval(&self, summary: String, diff: String) -> bool {
        let (id, rx) = self.interact.open();
        self.tx
            .send(AppEvent::RefineApprovalRequest { id, summary, diff });
        rx.await.unwrap_or_default() == "approve"
    }

    async fn request_decision(&self, questions: Vec<RefineQuestion>) -> String {
        let (id, rx) = self.interact.open();
        self.tx
            .send(AppEvent::RefineDecisionRequest { id, questions });
        rx.await.unwrap_or_default()
    }

    async fn run_ask_user(&self, arguments_json: &str) -> ToolResult {
        let questions = match parse_ask_user(arguments_json) {
            Ok(q) => q,
            Err(e) => return ToolResult::err(e),
        };
        let single = questions.len() == 1;
        let raw = self.request_decision(questions.clone()).await;
        let answers = decode_answers(&raw, questions.len());
        if answers.iter().all(|a| a.trim().is_empty()) {
            return ToolResult::err("the user dismissed the question without answering");
        }
        // A model reads prose, so the array the UI sends back is formatted here
        // rather than handed over raw. One question keeps the old flat line, so
        // nothing that already worked reads differently.
        if single {
            return ToolResult::ok(format!("user answered: {}", answers[0].trim()));
        }
        let mut out = String::from("user answered:");
        for (i, q) in questions.iter().enumerate() {
            let a = answers.get(i).map(|s| s.trim()).unwrap_or("");
            out.push_str(&format!(
                "\n{}. {}\n   → {}",
                i + 1,
                q.question.trim(),
                if a.is_empty() { "(skipped)" } else { a }
            ));
        }
        ToolResult::ok(out)
    }

    /// The run that spawned this one, or `None` when the parent is the root
    /// agent (whose own inbox is the steering queue).
    fn parent_run_id(&self) -> Option<&str> {
        self.path.rsplit_once('/').map(|(head, _)| head)
    }

    async fn collect_subagents(&self, arguments_json: &str) -> ToolResult {
        #[derive(serde::Deserialize)]
        struct Args {
            ids: Vec<String>,
            #[serde(default)]
            timeout_ms: u64,
        }
        let a: Args = match parse_args("subagent_output", arguments_json) {
            Ok(a) => a,
            Err(r) => return r,
        };
        if a.ids.is_empty() {
            return ToolResult::err("subagent_output needs at least one id");
        }
        let ids: Vec<String> = a.ids.into_iter().take(20).collect();
        let budget = std::time::Duration::from_millis(a.timeout_ms.min(3_600_000));
        let deadline = tokio::time::Instant::now() + budget;

        let mut out = serde_json::Map::new();
        let mut pending = Vec::new();
        for id in ids {
            match self.registry.poll(&id) {
                Collected::Done(json) => {
                    out.insert(id, subagent_report(&json));
                }
                Collected::Running => pending.push(id),
                Collected::Unknown => {
                    out.insert(id, json!({ "status": "unknown" }));
                }
            }
        }

        // One shared deadline across the waits, so `timeout_ms` means what it
        // says however many ids were given.
        for id in pending {
            let done = match self.registry.waiter(&id) {
                None => self.registry.poll(&id),
                Some(rx) => {
                    let left = deadline.saturating_duration_since(tokio::time::Instant::now());
                    match tokio::time::timeout(left, rx).await {
                        Ok(Ok(json)) => Collected::Done(json),
                        _ => Collected::Running,
                    }
                }
            };
            match done {
                Collected::Done(json) => {
                    out.insert(id, subagent_report(&json));
                }
                _ => {
                    out.insert(id, json!({ "status": "running" }));
                }
            }
        }

        let still = out
            .values()
            .filter(|v| v.get("status").and_then(|s| s.as_str()) == Some("running"))
            .count();
        let summary = if still == 0 {
            format!("collected {} sub-agent report(s)", out.len())
        } else {
            format!("{} of {} sub-agent(s) still running", still, out.len())
        };
        ToolResult::data(summary, json!({ "subagents": out }))
    }

    fn cancel_subagent(&self, arguments_json: &str) -> ToolResult {
        #[derive(serde::Deserialize)]
        struct Args {
            id: String,
        }
        let a: Args = match parse_args("cancel_subagent", arguments_json) {
            Ok(a) => a,
            Err(r) => return r,
        };
        if self.registry.cancel(&a.id) {
            ToolResult::ok(format!(
                "sub-agent `{}` will stop at its next round boundary; its checkpoint is kept, so resume_subagent can pick the work up",
                a.id
            ))
        } else {
            ToolResult::err(format!("no running sub-agent `{}`", a.id))
        }
    }

    fn message_subagent(&self, arguments_json: &str) -> ToolResult {
        #[derive(serde::Deserialize)]
        struct Args {
            id: String,
            message: String,
            #[serde(default)]
            delivery: Option<String>,
        }
        let a: Args = match parse_args("message_subagent", arguments_json) {
            Ok(a) => a,
            Err(r) => return r,
        };
        if a.message.trim().is_empty() {
            return ToolResult::err("message_subagent needs a message");
        }
        let delivery = a
            .delivery
            .as_deref()
            .map(Delivery::parse)
            .unwrap_or_default();
        let msg = ChildMessage {
            text: a.message,
            delivery,
        };

        if a.id.trim() == "parent" {
            let Some(from) = (!self.path.is_empty()).then(|| self.path.clone()) else {
                return ToolResult::err(
                    "you are the top-level agent; say this in your reply to the user instead",
                );
            };
            return match self.parent_run_id() {
                Some(parent) => {
                    if self.registry.send(parent, msg) {
                        ToolResult::ok(format!("message delivered to parent sub-agent `{parent}`"))
                    } else {
                        ToolResult::err("the parent sub-agent is no longer running")
                    }
                }
                // The top-level agent's inbox is the steering queue.
                None => {
                    if let Ok(mut queue) = self.steering.lock() {
                        queue.push_back(UserTurn {
                            text: msg.text,
                            from: Some(from),
                        });
                        ToolResult::ok("message queued for the top-level agent")
                    } else {
                        ToolResult::err("could not reach the top-level agent")
                    }
                }
            };
        }

        let label = delivery.label();
        if self.registry.send(&a.id, msg) {
            ToolResult::ok(format!("message {label}ed to sub-agent `{}`", a.id))
        } else {
            ToolResult::err(format!("no running sub-agent `{}`", a.id))
        }
    }

    fn list_interrupted_subagents(&self) -> ToolResult {
        let checkpoints = crate::workspace::refine_session::list_subagents(&self.root);
        let items: Vec<_> = checkpoints
            .iter()
            .map(|cp| {
                json!({
                    "id": cp.id,
                    "task": cp.task,
                    "scope": cp.scope,
                    "role": cp.role,
                    "model": cp.model,
                    "updated": cp.updated.to_rfc3339(),
                    "tool_calls": cp.tool_call_count,
                    "messages": cp.message_count,
                    "depth": cp.depth,
                })
            })
            .collect();
        ToolResult::data(
            format!("{} interrupted sub-agent checkpoint(s)", items.len()),
            json!({ "checkpoints": items }),
        )
    }

    async fn run_saved_subagent(&self, call_id: &str, arguments_json: &str) -> ToolResult {
        if !self.can_spawn {
            return ToolResult::err("sub-agent nesting limit reached");
        }
        let Some(client) = self.client.clone() else {
            return ToolResult::err("sub-agents are unavailable (no client wired)");
        };
        #[derive(serde::Deserialize)]
        struct Args {
            id: String,
        }
        let a: Args = match parse_args("resume_subagent", arguments_json) {
            Ok(a) => a,
            Err(r) => return r,
        };
        let Some(checkpoint) = crate::workspace::refine_session::load_subagent(&self.root, &a.id)
        else {
            return ToolResult::err(format!("no interrupted sub-agent checkpoint `{}`", a.id));
        };
        let event_id = subagent_event_id(&self.path, call_id);
        self.continue_subagent_checkpoint(client, event_id, checkpoint, true)
            .await
    }

    async fn run_subagent(&self, call_id: &str, arguments_json: &str) -> ToolResult {
        if !self.can_spawn {
            return ToolResult::err("sub-agent nesting limit reached");
        }
        let Some(client) = self.client.clone() else {
            return ToolResult::err("sub-agents are unavailable (no client wired)");
        };
        #[derive(serde::Deserialize)]
        struct Args {
            description: String,
            #[serde(default)]
            scope: Option<String>,
            #[serde(default)]
            role: Option<String>,
            #[serde(default)]
            background: bool,
        }
        let a: Args = match parse_args("task", arguments_json) {
            Ok(a) => a,
            Err(r) => return r,
        };
        let role = a
            .role
            .as_deref()
            .map(SubagentRole::parse)
            .unwrap_or_default();
        let event_id = subagent_event_id(&self.path, call_id);
        let preview: String = a.description.chars().take(80).collect();
        self.tx.send(AppEvent::Log {
            level: LogLevel::Info,
            msg: format!("Refine sub-agent started: {preview}"),
        });

        if let Some(checkpoint) =
            crate::workspace::refine_session::load_subagent(&self.root, &event_id).or_else(|| {
                crate::workspace::refine_session::find_subagent(
                    &self.root,
                    &a.description,
                    a.scope.as_deref(),
                    &self.model.model,
                )
            })
        {
            emit_subagent_activity(
                &self.tx,
                &event_id,
                self.depth + 1,
                format!("resuming saved context · {}", checkpoint.id),
            );
            return self
                .continue_subagent_checkpoint(client, event_id, checkpoint, true)
                .await;
        }

        let user = match &a.scope {
            Some(s) if !s.trim().is_empty() => format!("Scope: {s}\n\nTask: {}", a.description),
            _ => a.description.clone(),
        };
        let mut req = ChatRequest::new(
            self.model.model.clone(),
            vec![
                Message::system(role.system_prompt(self.target_language)),
                Message::user(user),
            ],
        );
        req.tools = Some(role.tools());
        req.reasoning = self.model.reasoning_param();
        let checkpoint = SubagentCheckpointState::for_request(
            self.root.clone(),
            event_id.clone(),
            SubagentSpec {
                task: a.description.clone(),
                scope: a.scope,
                role,
                depth: self.depth + 1,
            },
            &req,
            SUBAGENT_MAX_TOOL_ROUNDS,
        );

        self.launch(
            client,
            LaunchSpec {
                event_id,
                role,
                title: a.description,
                background: a.background,
                req,
                initial_tool_call_count: 0,
                checkpoint,
            },
        )
        .await
    }

    async fn continue_subagent_checkpoint(
        &self,
        client: std::sync::Arc<dyn LlmClient>,
        event_id: String,
        checkpoint: crate::workspace::refine_session::SubagentCheckpoint,
        resumed: bool,
    ) -> ToolResult {
        let role = SubagentRole::parse(&checkpoint.role);
        let mut req = ChatRequest::new(checkpoint.model.clone(), checkpoint.messages.clone());
        req.tools = Some(role.tools());
        req.reasoning = checkpoint
            .reasoning
            .clone()
            .or_else(|| self.model.reasoning_param());
        let initial_tool_call_count = checkpoint.tool_call_count;
        let checkpoint_id = checkpoint.id.clone();
        let title = checkpoint.task.clone();
        let state = SubagentCheckpointState::from_existing(self.root.clone(), checkpoint);
        if resumed {
            emit_subagent_activity(
                &self.tx,
                &event_id,
                self.depth + 1,
                format!("resuming checkpoint · {checkpoint_id}"),
            );
        }
        self.launch(
            client,
            LaunchSpec {
                event_id,
                role,
                title: title.clone(),
                background: false,
                req,
                initial_tool_call_count,
                checkpoint: state,
            },
        )
        .await
    }

    /// Register a child, then either await it or hand it to the runtime.
    async fn launch(&self, client: std::sync::Arc<dyn LlmClient>, spec: LaunchSpec) -> ToolResult {
        let task_depth = self.depth + 1;
        if spec.background && self.registry.live() >= MAX_LIVE_SUBAGENTS {
            return ToolResult::err(format!(
                "{MAX_LIVE_SUBAGENTS} sub-agents are already running; collect one with subagent_output before starting another"
            ));
        }
        let handle = self.registry.register(&spec.event_id);
        self.tx.send(AppEvent::RefineSubagentStarted {
            id: spec.event_id.clone(),
            depth: task_depth.saturating_sub(1),
            title: truncate_chars(&spec.title, 80),
            role: spec.role.label().to_string(),
            model: self.model.model.clone(),
            background: spec.background,
        });

        let run = SubagentRun {
            client,
            executor: self.child(spec.event_id.clone(), spec.role),
            event_id: spec.event_id.clone(),
            task_depth,
            req: spec.req,
            initial_tool_call_count: spec.initial_tool_call_count,
            checkpoint: spec.checkpoint,
            handle,
        };

        if spec.background {
            let id = spec.event_id;
            tokio::spawn(crate::debug::calls::with_scope(
                Some(crate::debug::bus::DebugScope::new("refine-subagent")),
                drive_subagent(run),
            ));
            return ToolResult::data(
                format!("sub-agent `{id}` started in the background"),
                json!({ "id": id, "status": "running", "background": true }),
            );
        }
        crate::debug::calls::with_scope(
            Some(crate::debug::bus::DebugScope::new("refine-subagent")),
            drive_subagent(run),
        )
        .await
    }
}

#[async_trait]
impl ToolExecutor for RefineTools {
    async fn execute(&self, name: &str, arguments_json: &str) -> anyhow::Result<String> {
        // Checked again here, not only when the tool list was built: a model
        // that names a tool it was never offered gets a refusal, not an edit.
        if !self.role.allows(name) {
            return Ok(serde_json::to_string(&ToolResult::err(
                self.role.refusal(name),
            ))?);
        }
        if name == "task" {
            return Ok(serde_json::to_string(
                &self.run_subagent("direct", arguments_json).await,
            )?);
        }
        if name == "list_interrupted_subagents" {
            return Ok(serde_json::to_string(&self.list_interrupted_subagents())?);
        }
        if name == "subagent_output" {
            return Ok(serde_json::to_string(
                &self.collect_subagents(arguments_json).await,
            )?);
        }
        if name == "cancel_subagent" {
            return Ok(serde_json::to_string(
                &self.cancel_subagent(arguments_json),
            )?);
        }
        if name == "message_subagent" {
            return Ok(serde_json::to_string(
                &self.message_subagent(arguments_json),
            )?);
        }
        if name == "resume_subagent" {
            return Ok(serde_json::to_string(
                &self.run_saved_subagent("direct", arguments_json).await,
            )?);
        }
        if name == "ask_user" {
            return Ok(serde_json::to_string(
                &self.run_ask_user(arguments_json).await,
            )?);
        }
        // Ask mode gates only mutating tools.
        if self.interact.mode() == ApprovalMode::Ask
            && let Some((summary, diff)) = approval_preview(name, arguments_json)
            && !self.request_approval(summary, diff).await
        {
            return Ok(serde_json::to_string(&ToolResult::err(
                "edit rejected by the user",
            ))?);
        }
        let result = match (!self.path.is_empty()).then_some(self.path.as_str()) {
            Some(owner) => {
                dispatch_refine_tool_for_owner(
                    &self.root,
                    self.default_vol,
                    &self.tx,
                    Some(owner),
                    name,
                    arguments_json,
                )
                .await
            }
            None => {
                dispatch_refine_tool(&self.root, self.default_vol, &self.tx, name, arguments_json)
                    .await
            }
        };
        Ok(serde_json::to_string(&result)?)
    }

    async fn execute_call(&self, call: &ToolCall) -> anyhow::Result<String> {
        if call.function.name == "task" {
            return Ok(serde_json::to_string(
                &self.run_subagent(&call.id, &call.function.arguments).await,
            )?);
        }
        if call.function.name == "resume_subagent" {
            return Ok(serde_json::to_string(
                &self
                    .run_saved_subagent(&call.id, &call.function.arguments)
                    .await,
            )?);
        }
        self.execute(&call.function.name, &call.function.arguments)
            .await
    }
}
