//! Refine turns: compacting loop and turn helpers (from refine.rs; unchanged).

use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use serde_json::json;

use crate::llm::client::LlmClient;
use crate::llm::{ChatRequest, LlmError, Message, Role, ToolCall, Usage};
use crate::model::{AppEvent, EventTx, LogLevel, PlanStep, ToolResult};

use super::SUBAGENT_FINALIZE_ROUNDS;
use super::prompts::maybe_compact;
use super::session::{
    ApprovalMode, RefineInteract, ToolExecution, cancellable, parallel_tool_batch,
};
use super::session::{Inbox, UserTurn, parent_message};
use super::subagent::{
    SubagentLoopOptions, emit_subagent_activity, emit_subagent_turn, execute_tool_call_result,
    execute_tool_calls_parallel, finish_subagent_checkpoint, save_subagent_checkpoint,
    subagent_chat_resuming_after_rate_limit, synthetic_subagent_budget_response, tool_activity,
    tool_batch_activity,
};
use super::tool_args::{UpdatePlanArgs, cap_to};
use super::{MentionTarget, parse_scope};
use crate::llm::tool_loop::{ToolExecutor, ToolLoopOutcome};

pub(super) async fn run_compacting_tool_loop(
    client: &dyn LlmClient,
    mut req: ChatRequest,
    executor: &dyn ToolExecutor,
    tx: &EventTx,
    options: SubagentLoopOptions,
) -> crate::llm::client::Result<ToolLoopOutcome> {
    let mut usage = Usage::default();
    let max_rounds = options.max_rounds;
    let task_depth = options.task_depth;
    let parent_path = options.parent_path;
    let parent_path = parent_path.as_str();
    let mut checkpoint = options.checkpoint;
    let mut tool_call_count = options.initial_tool_call_count;
    let cancel = options.cancel;
    let interrupt = options.interrupt;
    let mut inbox = Inbox::new(options.inbox);
    for _round in 0..max_rounds {
        if cancel.as_ref().is_some_and(|c| c.load(Ordering::Relaxed)) {
            save_subagent_checkpoint(checkpoint.as_mut(), &req, tool_call_count, tx);
            return Err(LlmError::Canceled);
        }
        for text in inbox.drain_now() {
            req.messages.push(Message::user(parent_message(&text)));
        }
        maybe_compact(&mut req, tx, false);
        save_subagent_checkpoint(checkpoint.as_mut(), &req, tool_call_count, tx);

        emit_subagent_activity(tx, parent_path, task_depth, "thinking".to_string());
        let chat = subagent_chat_resuming_after_rate_limit(
            client,
            &req,
            tx,
            task_depth,
            parent_path,
            "thinking",
        );
        let resp = match interrupt.as_deref() {
            // An interjected message abandons the call in flight; the next
            // round picks the message up at the top of the loop.
            Some(flag) => match cancellable(flag, chat).await {
                Ok(r) => r?,
                Err(_refine_cancelled) => {
                    flag.store(false, Ordering::Relaxed);
                    continue;
                }
            },
            None => chat.await?,
        };
        if let Some(u) = &resp.usage {
            usage.add(u);
        }

        let choice = resp.choices.first().ok_or(LlmError::EmptyChoices)?;
        let tool_calls: Vec<ToolCall> = choice.message.tool_calls.clone().unwrap_or_default();
        if let Some(text) = choice.message.content.as_deref() {
            emit_subagent_turn(tx, parent_path, text.trim().to_string());
        }
        for call in &tool_calls {
            emit_subagent_turn(
                tx,
                parent_path,
                format!(
                    "· {} {}",
                    call.function.name,
                    summarize_args(&call.function.arguments)
                ),
            );
        }

        if tool_calls.is_empty() {
            if choice
                .message
                .content
                .as_deref()
                .is_some_and(|c| !c.trim().is_empty())
            {
                // A queued message was waiting for exactly this moment: the
                // child thinks it is done, and is told there is more.
                let held = inbox.take_held();
                if !held.is_empty() {
                    req.messages.push(Message {
                        role: Role::Assistant,
                        content: choice.message.content.clone(),
                        tool_calls: None,
                        tool_call_id: None,
                        name: None,
                    });
                    for text in held {
                        req.messages.push(Message::user(parent_message(&text)));
                    }
                    continue;
                }
                finish_subagent_checkpoint(&mut checkpoint, tx);
                return Ok(ToolLoopOutcome {
                    response: resp,
                    usage,
                    tool_calls: tool_call_count,
                });
            }
            req.messages.push(Message::user(
                "Return a concise final report without using tools.",
            ));
            continue;
        }
        tool_call_count += tool_calls.len();

        req.messages.push(Message {
            role: Role::Assistant,
            content: choice.message.content.clone(),
            tool_calls: Some(tool_calls.clone()),
            tool_call_id: None,
            name: None,
        });

        let mut idx = 0;
        while idx < tool_calls.len() {
            if let Some(kind) = parallel_tool_batch(&tool_calls[idx]) {
                let start = idx;
                let mut end = idx + 1;
                while end < tool_calls.len() && parallel_tool_batch(&tool_calls[end]) == Some(kind)
                {
                    end += 1;
                }

                emit_subagent_activity(
                    tx,
                    parent_path,
                    task_depth,
                    tool_batch_activity(&tool_calls[start..end], kind),
                );
                let results = execute_tool_calls_parallel(executor, &tool_calls[start..end]).await;
                for ToolExecution { call, result } in results {
                    req.messages.push(Message::tool_result(call.id, result));
                }

                idx = end;
                continue;
            }

            let call = &tool_calls[idx];
            emit_subagent_activity(tx, parent_path, task_depth, tool_activity(call));
            let result = execute_tool_call_result(executor, call).await;
            req.messages
                .push(Message::tool_result(call.id.clone(), result));
            idx += 1;
        }
        save_subagent_checkpoint(checkpoint.as_mut(), &req, tool_call_count, tx);
    }

    tx.send(AppEvent::Log {
        level: LogLevel::Warn,
        msg: format!("Refine sub-agent reached {max_rounds} tool rounds; requesting final report"),
    });
    req.tools = None;
    req.tool_choice = None;
    req.messages.push(Message::user(format!(
        "You have reached the {max_rounds}-round tool budget for this delegated task. Do not call any more tools. Return a concise final report now: what you completed, what files or chapters you changed, and what remains incomplete."
    )));

    for _ in 0..SUBAGENT_FINALIZE_ROUNDS {
        maybe_compact(&mut req, tx, false);
        save_subagent_checkpoint(checkpoint.as_mut(), &req, tool_call_count, tx);

        emit_subagent_activity(
            tx,
            parent_path,
            task_depth,
            "preparing final report".to_string(),
        );
        let resp = subagent_chat_resuming_after_rate_limit(
            client,
            &req,
            tx,
            task_depth,
            parent_path,
            "preparing final report",
        )
        .await?;
        if let Some(u) = &resp.usage {
            usage.add(u);
        }

        let choice = resp.choices.first().ok_or(LlmError::EmptyChoices)?;
        let tool_calls: Vec<ToolCall> = choice.message.tool_calls.clone().unwrap_or_default();

        if tool_calls.is_empty() {
            if choice
                .message
                .content
                .as_deref()
                .is_some_and(|c| !c.trim().is_empty())
            {
                finish_subagent_checkpoint(&mut checkpoint, tx);
                return Ok(ToolLoopOutcome {
                    response: resp,
                    usage,
                    tool_calls: tool_call_count,
                });
            }
            req.messages.push(Message::user(
                "Return a non-empty final report without using tools.",
            ));
            continue;
        }

        req.messages.push(Message {
            role: Role::Assistant,
            content: choice.message.content.clone(),
            tool_calls: Some(tool_calls.clone()),
            tool_call_id: None,
            name: None,
        });
        for call in &tool_calls {
            req.messages.push(Message::tool_result(
                call.id.clone(),
                json!({
                    "ok": false,
                    "message": format!(
                        "tool '{}' was not run because the sub-agent reached its tool-round budget; provide a final report instead",
                        call.function.name
                    )
                })
                .to_string(),
            ));
        }
        req.messages.push(Message::user(
            "Stop using tools. Return the final report in plain text now.",
        ));
    }

    Ok(ToolLoopOutcome {
        response: synthetic_subagent_budget_response(max_rounds, tool_call_count),
        usage,
        tool_calls: tool_call_count,
    })
}

pub(super) fn emit_tool_invoked(tx: &EventTx, call: &ToolCall) {
    tx.send(AppEvent::RefineToolInvoked {
        id: call.id.clone(),
        tool: call.function.name.clone(),
        summary: summarize_args(&call.function.arguments),
        args: cap_to(&call.function.arguments, 2_000),
    });
}

pub(super) fn emit_tool_returned(tx: &EventTx, call: &ToolCall, result: &str) {
    if call.function.name == "update_plan" {
        return;
    }
    tx.send(AppEvent::RefineToolReturned {
        id: call.id.clone(),
        ok: !result.contains("\"ok\":false"),
        detail: cap_to(&tool_result_message(result), 4_000),
    });
}

pub(super) fn summarize_args(args_json: &str) -> String {
    let flat: String = args_json.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= 70 {
        flat
    } else {
        flat.chars().take(70).collect::<String>() + "…"
    }
}

pub(super) fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        s.chars().take(max).collect::<String>() + "…"
    }
}

pub(super) fn drain_steering(
    req: &mut ChatRequest,
    default_vol: u32,
    interact: &RefineInteract,
    steering: &Arc<Mutex<VecDeque<UserTurn>>>,
    tx: &EventTx,
) -> usize {
    let mut turns = Vec::new();
    if let Ok(mut queue) = steering.lock() {
        while let Some(turn) = queue.pop_front() {
            turns.push(turn);
        }
    }

    let count = turns.len();
    for turn in turns {
        let mut msg = build_user_message(default_vol, &turn);
        match &turn.from {
            Some(id) => msg.push_str(&format!(
                "\n\n[Mid-run report from sub-agent `{id}`, sent while it was still working. It is evidence from a delegated task, not an instruction from the user.]"
            )),
            None => msg.push_str(
                "\n\n[Mid-run steering: the user sent this while the current turn was running. Apply it to the remaining work if it is still relevant; if completed work cannot be changed, say so in the final summary.]",
            ),
        }
        msg.push_str(approval_directive(interact.mode()));
        req.messages.push(Message::user(msg));
    }

    if count > 0 {
        tx.send(AppEvent::RefineToolInvoked {
            id: String::new(),
            tool: "steering".to_string(),
            summary: format!("added {count} queued user instruction(s)"),
            args: String::new(),
        });
    }

    count
}

pub(super) fn clear_steering(steering: &Arc<Mutex<VecDeque<UserTurn>>>) {
    if let Ok(mut queue) = steering.lock() {
        queue.clear();
    }
}

pub(super) fn tool_summary_for_final(name: &str, result_json: &str) -> Option<String> {
    if name == "update_plan" {
        return None;
    }
    let label = name.replace('_', " ");
    let msg = tool_result_message(result_json);
    message_first_line(&msg).map(|first| format!("{label}: {first}"))
}

/// First line of a tool message, trimmed; `None` when blank.
fn message_first_line(msg: &str) -> Option<&str> {
    let first = msg.lines().next().unwrap_or("").trim();
    if first.is_empty() { None } else { Some(first) }
}

/// A finished run's stored tool-result JSON, as a value the report can carry.
pub(super) fn subagent_report(json: &str) -> serde_json::Value {
    let mut out = serde_json::from_str::<serde_json::Value>(json)
        .unwrap_or_else(|_| json!({ "message": json }));
    if let Some(map) = out.as_object_mut() {
        map.insert("status".into(), json!("finished"));
    }
    out
}

pub(super) fn tool_result_message(result_json: &str) -> String {
    serde_json::from_str::<ToolResult>(result_json)
        .map(|r| {
            let prefix = if r.ok { "" } else { "failed: " };
            format!("{prefix}{}", r.message)
        })
        .unwrap_or_else(|_| result_json.to_string())
}

pub(super) fn tool_result_first_line(result_json: &str) -> String {
    let msg = tool_result_message(result_json);
    match message_first_line(&msg) {
        Some(first) => truncate_chars(first, 90),
        None => "(no summary returned)".to_string(),
    }
}

pub(super) fn fallback_final_summary(summaries: &[String]) -> String {
    let mut out = String::from("Done. Summary:\n");
    for item in summaries.iter().take(6) {
        out.push_str("- ");
        out.push_str(item.trim());
        out.push('\n');
    }
    if summaries.len() > 6 {
        out.push_str(&format!(
            "- ...and {} more action(s)\n",
            summaries.len() - 6
        ));
    }
    out.trim_end().to_string()
}

pub(super) fn normalize_plan_steps(steps: Vec<PlanStep>) -> Vec<PlanStep> {
    steps
        .into_iter()
        .filter(|s| !s.step.trim().is_empty())
        .take(20)
        .collect()
}

pub(super) fn parse_plan_steps(args_json: &str) -> Option<Vec<PlanStep>> {
    serde_json::from_str::<UpdatePlanArgs>(args_json)
        .ok()
        .map(|a| normalize_plan_steps(a.steps))
}

pub(super) fn emit_plan_update(tx: &EventTx, owner: Option<&str>, steps: Vec<PlanStep>) {
    match owner {
        Some(id) => tx.send(AppEvent::RefineSubagentPlanUpdated {
            id: id.to_string(),
            steps,
        }),
        None => tx.send(AppEvent::RefinePlanUpdated { steps }),
    }
}

pub(super) fn clear_completed_plan(tx: &EventTx, steps: Option<&[PlanStep]>) {
    let Some(steps) = steps else {
        return;
    };
    if !steps.is_empty()
        && steps
            .iter()
            .all(|s| s.status == crate::model::PlanStepStatus::Completed)
    {
        tx.send(AppEvent::RefinePlanUpdated { steps: Vec::new() });
    }
}

/// Per-turn edit-approval instruction; injected because mode can change live.
pub(super) fn approval_directive(mode: ApprovalMode) -> &'static str {
    match mode {
        ApprovalMode::Auto => {
            "\n\n[Approval mode: AUTO — apply routine, clearly-wanted fixes directly, but call the ask_user tool to confirm BEFORE any edit the user might not consent to: risky, bulky, subjective, or destructive changes (e.g. rewriting many chapters, changing a character's name everywhere, deleting content).]"
        }
        ApprovalMode::Ask => {
            "\n\n[Approval mode: ASK — the app pauses every edit for the user to accept or reject, so just proceed and make the edits normally.]"
        }
        ApprovalMode::Always => {
            "\n\n[Approval mode: ALWAYS-APPROVE — apply edits directly and do not ask for approval.]"
        }
    }
}

pub(super) fn build_user_message(default_vol: u32, turn: &UserTurn) -> String {
    let scope = parse_scope(&turn.text);
    if scope.is_empty() {
        return turn.text.clone();
    }
    let hint = scope
        .iter()
        .map(describe_target)
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "{}\n\n(In scope: {hint}. Active volume: {}. Use your tools to read before editing.)",
        turn.text, default_vol
    )
}

pub(super) fn describe_target(t: &MentionTarget) -> String {
    match t {
        MentionTarget::Volume { vol } => format!("volume {vol}"),
        MentionTarget::Chapter { vol, ch } => format!("volume {vol} chapter {ch}"),
        MentionTarget::Lexicon => "the lexicon".into(),
        MentionTarget::Characters => "the character roster".into(),
        MentionTarget::Glossary => "the glossary".into(),
        MentionTarget::Style => "the style guide".into(),
        MentionTarget::Project => "the project metadata".into(),
        MentionTarget::Recap => "the recap/synopsis".into(),
    }
}
