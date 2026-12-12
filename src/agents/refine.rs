//! Refine chat agent backend: cross-volume tools plus the streaming loop.
//! Chapter-text edits archive the prior version before overwriting.

#[cfg(test)]
use std::path::PathBuf;
#[cfg(test)]
use std::sync::atomic::AtomicBool;
#[cfg(test)]
use std::sync::atomic::Ordering;

#[cfg(test)]
use async_trait::async_trait;

#[cfg(test)]
use crate::agents::subagent::{MAX_LIVE_SUBAGENTS, SubagentRegistry, SubagentRole, SubagentSpec};
use crate::app::refine::{MentionTarget, parse_scope};
#[cfg(test)]
use crate::llm::LlmError;
#[cfg(test)]
use crate::llm::client::LlmClient;
#[cfg(test)]
use crate::llm::tool_loop::ToolExecutor;
#[cfg(test)]
use crate::llm::{ChatRequest, Message, Role};
#[cfg(test)]
use crate::model::RefineSubagentStatus;
#[cfg(test)]
use crate::model::{AppEvent, EventTx, LogLevel, RefineRequest, ToolResult};
#[cfg(test)]
use crate::workspace::{Workspace, characters, glossary, translation, volume};

mod prompts;

pub use self::prompts::model_max_context;
mod diff;
mod executor;
mod schema;
mod session;
mod subagent;
mod tool_args;
mod tools;
mod tools_chapter;
mod turns;

#[cfg(test)]
mod tests;

pub use self::session::{
    ApprovalMode, RefineControl, RefineCtx, RefineInteract, UserTurn, refine_tools_vec,
    run_refine_agent,
};
#[cfg(test)]
pub use self::tools::dispatch_refine_tool;

#[cfg(test)]
use self::session::run_refine_turn;
#[cfg(test)]
use self::subagent::SubagentLoopOptions;
#[cfg(test)]
use self::turns::run_compacting_tool_loop;
#[cfg(test)]
use self::{diff::*, executor::*, prompts::*, schema::*, session::*, subagent::*};

const READ_CAP: usize = 12_000;
const CANCEL_POLL: std::time::Duration = std::time::Duration::from_millis(50);
const SUBAGENT_RATE_LIMIT_MAX_SLEEP_SECS: u64 = 60;
const SUBAGENT_RATE_LIMIT_MAX_RETRIES: u32 = 10;

const MAX_TOOL_ROUNDS: usize = 40;
const SUBAGENT_MAX_TOOL_ROUNDS: usize = 120;
const SUBAGENT_FINALIZE_ROUNDS: usize = 3;
const MAX_SUBAGENT_DEPTH: usize = 3;
