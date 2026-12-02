//! Refine session: context, control channel and inbox (from refine.rs; unchanged).

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::json;
use tokio::sync::{mpsc::UnboundedReceiver, oneshot};

use crate::agents::subagent::{
    ChildMessage, Delivery, SubagentRegistry,
};
use crate::llm::client::LlmClient;
use crate::llm::{ChatRequest, Message, Tool, ToolCall};
use crate::model::{AppEvent, EventTx, RefineQuestion, RefineSubagentStatus, ToolResult};
use super::prompts::{maybe_compact, refine_system_prompt, seed_messages};
use super::{CANCEL_POLL, RefineTools, emit_subagent_terminal, refine_tools_schema, run_refine_turn};
use super::turns::{approval_directive, build_user_message, clear_steering};


pub struct RefineCtx {
    pub client: Arc<dyn LlmClient>,
    pub root: PathBuf,
    pub default_vol: u32,
    pub model: crate::model::AgentModel,
    pub target_language: crate::model::TargetLanguage,
    pub tx: EventTx,
    /// Stops the in-flight turn between rounds.
    pub cancel: Arc<AtomicBool>,
    pub session_id: String,
    pub interact: RefineInteract,
    pub steering: Arc<Mutex<VecDeque<UserTurn>>>,
    /// Shared with `App` so the tasks pane can cancel one child without
    /// waiting for the turn to end — the same shape as `RunControl`.
    pub registry: SubagentRegistry,
}

/// Chapter-edit approval policy cycled by Ctrl+Tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ApprovalMode {
    /// Apply routine fixes directly; ask before risky, bulky, or subjective edits.
    #[default]
    Auto,
    /// Pause every mutating edit for user approval.
    Ask,
    /// Apply edits directly without approval prompts.
    Always,
}

impl ApprovalMode {
    fn from_u8(n: u8) -> Self {
        match n {
            1 => ApprovalMode::Ask,
            2 => ApprovalMode::Always,
            _ => ApprovalMode::Auto,
        }
    }
    fn to_u8(self) -> u8 {
        match self {
            ApprovalMode::Auto => 0,
            ApprovalMode::Ask => 1,
            ApprovalMode::Always => 2,
        }
    }
    /// Ctrl+Tab order.
    pub fn cycled(self) -> Self {
        match self {
            ApprovalMode::Always => ApprovalMode::Ask,
            ApprovalMode::Ask => ApprovalMode::Auto,
            ApprovalMode::Auto => ApprovalMode::Always,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            ApprovalMode::Auto => "auto",
            ApprovalMode::Ask => "ask",
            ApprovalMode::Always => "always-approve",
        }
    }
}

/// Shared interaction channel for edit approval and `ask_user`.
#[derive(Clone, Default)]
pub struct RefineInteract {
    pending: Arc<Mutex<HashMap<u64, oneshot::Sender<String>>>>,
    seq: Arc<AtomicU64>,
    mode: Arc<AtomicU8>,
}

impl RefineInteract {
    pub fn mode(&self) -> ApprovalMode {
        ApprovalMode::from_u8(self.mode.load(Ordering::Relaxed))
    }

    pub fn cycle_mode(&self) -> ApprovalMode {
        let next = self.mode().cycled();
        self.mode.store(next.to_u8(), Ordering::Relaxed);
        next
    }

    /// Register a pending interaction and receiver.
    pub(super) fn open(&self) -> (u64, oneshot::Receiver<String>) {
        let id = self.seq.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        if let Ok(mut map) = self.pending.lock() {
            map.insert(id, tx);
        }
        (id, rx)
    }

    pub fn resolve(&self, id: u64, answer: String) {
        if let Ok(mut map) = self.pending.lock()
            && let Some(tx) = map.remove(&id)
        {
            let _ = tx.send(answer);
        }
    }

    pub fn cancel_all(&self) {
        if let Ok(mut map) = self.pending.lock() {
            for (_, tx) in map.drain() {
                let _ = tx.send(String::new());
            }
        }
    }
}

pub struct UserTurn {
    pub text: String,
    /// The sub-agent that sent this upward, when it was not the user.
    pub from: Option<String>,
}

pub enum RefineControl {
    Submit(UserTurn),
    Clear,
    SetModel(String),
    /// Swap the live thread to another (possibly new/empty) session id.
    SwitchSession(String),
    Compact,
    Shutdown,
}

pub fn refine_tools_vec() -> Vec<Tool> {
    serde_json::from_value(refine_tools_schema()).unwrap_or_default()
}

/// Owns the live chat thread so multi-turn history persists.
pub async fn run_refine_agent(ctx: RefineCtx, mut rx: UnboundedReceiver<RefineControl>) {
    let registry = ctx.registry.clone();
    let tools = RefineTools::for_ctx(&ctx, registry.clone());
    let mut req = ChatRequest::new(
        ctx.model.model.clone(),
        vec![Message::system(refine_system_prompt(ctx.target_language))],
    );
    req.tools = Some(refine_tools_vec());
    // Keep configured effort; otherwise ask reasoning models to stream thinking.
    req.reasoning = ctx
        .model
        .reasoning_param()
        .or_else(|| Some(json!({"enabled": true})));
    let mut current_id = ctx.session_id.clone();
    req.messages.extend(seed_messages(&ctx.root, &current_id));

    while let Some(ctrl) = rx.recv().await {
        match ctrl {
            RefineControl::Submit(turn) => {
                ctx.cancel.store(false, Ordering::Relaxed);
                let mut msg = build_user_message(ctx.default_vol, &turn);
                msg.push_str(approval_directive(ctx.interact.mode()));
                req.messages.push(Message::user(msg));
                let runtime = RefineTurnRuntime {
                    tx: &ctx.tx,
                    registry: &registry,
                    cancel: &ctx.cancel,
                    default_vol: ctx.default_vol,
                    interact: &ctx.interact,
                    steering: &ctx.steering,
                };
                run_refine_turn(ctx.client.as_ref(), &mut req, &tools, &runtime).await;
                // Persist through App, tagged so stale session updates are dropped.
                ctx.tx.send(AppEvent::RefineThreadUpdated {
                    session: current_id.clone(),
                    messages: req.messages[1..].to_vec(),
                });
            }
            RefineControl::Clear => {
                req.messages.truncate(1); // keep the system turn
                ctx.cancel.store(true, Ordering::Relaxed);
                registry.cancel_all();
                clear_steering(&ctx.steering);
                ctx.tx.send(AppEvent::RefineThreadUpdated {
                    session: current_id.clone(),
                    messages: vec![],
                });
            }
            RefineControl::SetModel(m) => req.model = m,
            RefineControl::SwitchSession(id) => {
                ctx.cancel.store(true, Ordering::Relaxed);
                registry.cancel_all();
                clear_steering(&ctx.steering);
                current_id = id.clone();
                req.messages.truncate(1);
                req.messages.extend(seed_messages(&ctx.root, &id));
            }
            RefineControl::Compact => {
                maybe_compact(&mut req, &ctx.tx, true);
                ctx.tx.send(AppEvent::RefineThreadUpdated {
                    session: current_id.clone(),
                    messages: req.messages[1..].to_vec(),
                });
            }
            RefineControl::Shutdown => {
                registry.cancel_all();
                break;
            }
        }
    }
}

pub(super) struct RefineTurnRuntime<'a> {
    pub(super) tx: &'a EventTx,
    pub(super) registry: &'a SubagentRegistry,
    pub(super) cancel: &'a AtomicBool,
    pub(super) default_vol: u32,
    pub(super) interact: &'a RefineInteract,
    pub(super) steering: &'a Arc<Mutex<VecDeque<UserTurn>>>,
}

pub(super) struct RefineCancelled;

async fn wait_cancelled(cancel: &AtomicBool) {
    while !cancel.load(Ordering::Relaxed) {
        tokio::time::sleep(CANCEL_POLL).await;
    }
}

pub(super) async fn cancellable<T>(
    cancel: &AtomicBool,
    fut: impl Future<Output = T>,
) -> Result<T, RefineCancelled> {
    tokio::select! {
        out = fut => Ok(out),
        _ = wait_cancelled(cancel) => Err(RefineCancelled),
    }
}

pub(super) fn cancelled_tool_result(name: &str) -> String {
    json!({
        "ok": false,
        "message": format!("tool '{name}' was cancelled by the user")
    })
    .to_string()
}

pub(super) fn push_cancelled_tool_results(
    req: &mut ChatRequest,
    calls: &[crate::llm::ToolCall],
    tx: &EventTx,
    registry: &SubagentRegistry,
    parent_path: &str,
) {
    for call in calls {
        // A foreground child dies with the future tree it is inside, so nothing
        // it owns will report its end — the parent has to close it out here. A
        // background child is not in that tree and is deliberately left alone.
        if call.function.name == "task" {
            let id = subagent_event_id(parent_path, &call.id);
            registry.finish(
                &id,
                RefineSubagentStatus::Canceled,
                serde_json::to_string(&ToolResult::err("cancelled by the user"))
                    .unwrap_or_default(),
            );
            emit_subagent_terminal(
                tx,
                &id,
                RefineSubagentStatus::Canceled,
                "cancelled by the user".to_string(),
            );
        }
        req.messages.push(Message::tool_result(
            call.id.clone(),
            cancelled_tool_result(&call.function.name),
        ));
    }
}

pub(super) fn subagent_event_id(parent_path: &str, call_id: &str) -> String {
    if parent_path.is_empty() {
        call_id.to_string()
    } else {
        format!("{parent_path}/{call_id}")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ParallelToolBatch {
    ReadOnly,
    Task,
}

pub(super) struct ToolExecution {
    pub(super) call: ToolCall,
    pub(super) result: String,
}

pub(super) fn refine_tool_parallelism() -> usize {
    std::env::var("HONYA_REFINE_PARALLELISM")
        .ok()
        .and_then(|s| s.parse::<usize>().ok())
        .filter(|n| *n > 0)
        .unwrap_or_else(|| {
            std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4)
        })
}

pub(super) fn parallel_tool_batch(call: &ToolCall) -> Option<ParallelToolBatch> {
    match call.function.name.as_str() {
        "list_volumes"
        | "list_chapters"
        | "read_chapter"
        | "grep_chapter"
        | "read_meta"
        | "list_flagged_chunks"
        | "read_lexicon"
        | "search_project" => Some(ParallelToolBatch::ReadOnly),
        "replace_across_project" if replace_across_project_is_dry_run(&call.function.arguments) => {
            Some(ParallelToolBatch::ReadOnly)
        }
        "task" => Some(ParallelToolBatch::Task),
        _ => None,
    }
}

pub(super) fn replace_across_project_is_dry_run(args: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(args)
        .ok()
        .and_then(|v| v.get("dry_run").and_then(|x| x.as_bool()))
        .unwrap_or(false)
}


/// A child's message queue, split by when each message is allowed to land.
pub(super) struct Inbox {
    rx: Option<tokio::sync::mpsc::UnboundedReceiver<ChildMessage>>,
    /// `Delivery::Queue` messages, held until the child would otherwise stop.
    held: Vec<String>,
}

impl Inbox {
    pub(super) fn new(rx: Option<tokio::sync::mpsc::UnboundedReceiver<ChildMessage>>) -> Self {
        Self {
            rx,
            held: Vec::new(),
        }
    }

    /// Messages to inject at this round boundary.
    pub(super) fn drain_now(&mut self) -> Vec<String> {
        let Some(rx) = self.rx.as_mut() else {
            return Vec::new();
        };
        let mut now = Vec::new();
        while let Ok(m) = rx.try_recv() {
            match m.delivery {
                Delivery::Queue => self.held.push(m.text),
                Delivery::Steer | Delivery::Interject => now.push(m.text),
            }
        }
        now
    }

    /// Messages that were waiting for the child to think it was finished.
    pub(super) fn take_held(&mut self) -> Vec<String> {
        std::mem::take(&mut self.held)
    }
}

pub(super) fn parent_message(text: &str) -> String {
    format!("[Message from the parent agent: {text}]")
}

/// `questions` when the model sent it, else the one-question shorthand.
///
/// The schema carries no top-level `required`, so both shapes validate on the
/// wire and the choice is made here — which is what keeps a model that still
/// sends the old shape working.
pub(super) fn parse_ask_user(arguments_json: &str) -> std::result::Result<Vec<RefineQuestion>, String> {
    #[derive(serde::Deserialize)]
    struct Args {
        #[serde(default)]
        questions: Vec<RefineQuestion>,
        #[serde(default)]
        question: String,
        #[serde(default)]
        options: Vec<String>,
    }
    let a: Args =
        serde_json::from_str(arguments_json).map_err(|e| format!("bad ask_user args: {e}"))?;
    let mut questions = a.questions;
    questions.retain(|q| !q.question.trim().is_empty());
    if questions.is_empty() && !a.question.trim().is_empty() {
        questions.push(RefineQuestion {
            question: a.question,
            options: a.options,
            multiple: false,
        });
    }
    if questions.is_empty() {
        return Err("ask_user needs at least one question".to_string());
    }
    Ok(questions)
}

/// The card answers with a JSON array, one entry per question in order.
///
/// Anything that is not that array is taken as one free-text answer, which is
/// what a dismissal (the empty string) and any older reply both are.
pub(super) fn decode_answers(raw: &str, n: usize) -> Vec<String> {
    let mut out =
        serde_json::from_str::<Vec<String>>(raw).unwrap_or_else(|_| vec![raw.to_string()]);
    out.resize(n, String::new());
    out
}
