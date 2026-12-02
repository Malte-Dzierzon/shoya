//! Refine screen: transcript, chat input, `@` mentions, and slash commands.
//! The focused input captures globals until `Esc` releases it.

use ratatui::layout::Rect;
use ratatui::text::Line;

use crate::model::{AppEvent, PlanStep, RefineSubagentStatus};
use crate::workspace::refine_session::SessionMeta;

mod scope;
mod session_ui;
mod input;
mod popup;
mod transcript;
mod chrome;
mod panels;
#[cfg(test)]
mod tests;
pub use self::scope::{COMPACT_SUMMARY_PREFIX, Completion, MentionTarget, accept_completion, completions, parse_scope};
pub use self::session_ui::{PendingPromptView, SubagentView};
use self::session_ui::{AskSession, RefinePending, SubagentRun};
use self::scope::{CHILD_TRANSCRIPT_CAP, MentionCandidate};
use self::transcript::compaction_notice;
#[cfg(test)]
use self::scope::parse_mention;
#[cfg(test)]
use self::scope::SLASH_COMMANDS;

// `Block` here is ratatui's panel; the transcript's is `blocks::Block`.
use super::refine_blocks::{self as blocks, ToolStatus};
pub use super::refine_blocks::{
    BlockKind, ToolStatus as BlockToolStatus, TurnRole, display_blocks,
};

enum Popup {
    None,
    Mention {
        items: Vec<MentionCandidate>,
        sel: usize,
    },
    Slash {
        items: Vec<usize>,
        sel: usize,
    },
}

/// One block's rendered lines, and the state they were rendered from.
struct BlockRender {
    key: Option<u64>,
    lines: Vec<Line<'static>>,
    /// Display rows at the cached width, so the row index costs no re-measure.
    rows: u16,
}

pub struct RefineScreen {
    pub blocks: Vec<blocks::Block>,
    /// Parallel to `blocks`; a streamed delta rebuilds one entry, not all.
    renders: Vec<BlockRender>,
    next_block: u32,
    /// Which block the transcript cursor is on. `None` while the input has the
    /// keyboard — in the transcript, the cursor *is* the focus.
    selected: Option<usize>,
    /// Where each block landed in the last frame: `(start row, rows)`. Zones
    /// and scroll-into-view both read this, so what you can click and what was
    /// drawn cannot drift.
    placed: Vec<(u16, u16)>,
    input: String,
    cursor: usize,
    focused: bool,
    popup: Popup,
    streaming: bool,
    scroll: u16,
    follow: bool,
    last_bottom: u16,
    last_scope: Vec<MentionTarget>,
    sessions: Vec<SessionMeta>,
    picker: Option<usize>,
    active_session: String,
    /// A queue, not a slot: two sub-agents can each raise a question, and the
    /// second used to overwrite the first and strand its oneshot for good.
    pending: std::collections::VecDeque<RefinePending>,
    approval_mode: crate::agents::refine::ApprovalMode,
    plan: Vec<PlanStep>,
    subagents: Vec<SubagentRun>,
    in_flight: bool,
    turn_started: Option<std::time::Instant>,
    last_turn_elapsed: Option<std::time::Duration>,
    turn_tokens: (u32, u32),
    session_tokens: (u32, u32),
    last_context: u32,
    context_max: u32,
    transcript_area: Rect,
    input_area: Rect,
    /// Session-picker list geometry (inner rect + window start), refreshed on
    /// render while the picker is open, for click hit-testing.
    picker_area: Rect,
    picker_start: usize,
    /// The tasks pane's selection while it is open. Like the session picker,
    /// it owns the keyboard while it is up, which is what makes bare letters
    /// safe there and nowhere else on this screen.
    tasks: Option<usize>,
    tasks_hide_done: bool,
    tasks_area: Rect,
    tasks_start: usize,
    /// A sub-agent's own transcript, opened full-frame. Read-only: the way to
    /// talk to a child is the agent's `message_subagent`, not this.
    child: Option<String>,
    child_scroll: u16,
    /// Slash/mention popup list geometry, refreshed on render while open.
    popup_area: Rect,
    popup_offset: usize,
}

impl Default for RefineScreen {
    fn default() -> Self {
        Self::new()
    }
}

/// Action ids for this screen's table. Stable within the screen: they are also
/// the zone index every one of its controls registers under.
const R_NEW: u16 = 0;
const R_SESSIONS: u16 = 1;
const R_APPROVAL: u16 = 2;
const R_COMPACT: u16 = 3;
const R_EXPORT: u16 = 4;
const R_UNDO: u16 = 5;
const R_COPY: u16 = 6;
const R_TASKS: u16 = 7;

impl RefineScreen {
    pub fn new() -> Self {
        Self {
            blocks: Vec::new(),
            renders: Vec::new(),
            next_block: 0,
            selected: None,
            placed: Vec::new(),
            input: String::new(),
            cursor: 0,
            focused: true,
            popup: Popup::None,
            streaming: false,
            scroll: 0,
            follow: true,
            last_bottom: 0,
            last_scope: Vec::new(),
            sessions: Vec::new(),
            picker: None,
            active_session: String::new(),
            pending: std::collections::VecDeque::new(),
            approval_mode: crate::agents::refine::ApprovalMode::default(),
            plan: Vec::new(),
            subagents: Vec::new(),
            in_flight: false,
            turn_started: None,
            last_turn_elapsed: None,
            turn_tokens: (0, 0),
            session_tokens: (0, 0),
            last_context: 0,
            context_max: 128_000,
            transcript_area: Rect::default(),
            input_area: Rect::default(),
            picker_area: Rect::default(),
            picker_start: 0,
            tasks: None,
            tasks_hide_done: false,
            tasks_area: Rect::default(),
            tasks_start: 0,
            child: None,
            child_scroll: 0,
            popup_area: Rect::default(),
            popup_offset: 0,
        }
    }

    /// Consulted by `App::screen_is_capturing()` to suppress single-letter globals.
    /// True when a pane that owns the whole keyboard is up.
    pub fn owns_keyboard(&self) -> bool {
        self.child.is_some() || self.tasks.is_some()
    }

    pub fn is_capturing(&self) -> bool {
        self.focused || self.picker.is_some() || !self.pending.is_empty() || self.owns_keyboard()
    }

    pub fn approval_mode(&self) -> crate::agents::refine::ApprovalMode {
        self.approval_mode
    }

    pub fn active_session_id(&self) -> &str {
        &self.active_session
    }

    /// (used, max) context tokens after the last turn (GUI meter).
    pub fn context_meter(&self) -> (u32, u32) {
        (self.last_context, self.context_max)
    }

    /// Read-only projection of the blocking prompt awaiting the user, if any.
    /// Empty `options` means a free-text answer; `is_approval` prompts carry a
    /// diff and answer with `"approve"` / `""` (reject).
    pub fn pending_prompt(&self) -> Option<PendingPromptView> {
        self.pending.front().map(|p| match p {
            RefinePending::Approval {
                id, summary, diff, ..
            } => PendingPromptView {
                id: *id,
                question: summary.clone(),
                detail: diff.clone(),
                questions: Vec::new(),
                is_approval: true,
            },
            RefinePending::Ask(s) => PendingPromptView {
                id: s.id,
                question: s
                    .items
                    .first()
                    .map(|q| q.question.clone())
                    .unwrap_or_default(),
                detail: String::new(),
                questions: s.items.clone(),
                is_approval: false,
            },
        })
    }

    pub fn load_blocks(&mut self, blocks: Vec<blocks::Block>, active_session: String) {
        self.next_block = blocks.iter().map(|b| b.id).max().unwrap_or(0);
        self.blocks = blocks;
        self.renders.clear();
        self.selected = None;
        self.placed.clear();
        self.active_session = active_session;
        self.input.clear();
        self.cursor = 0;
        self.popup = Popup::None;
        self.picker = None;
        self.streaming = false;
        self.scroll = 0;
        self.follow = true;
        self.plan.clear();
        self.subagents.clear();
        self.reset_meters();
    }

    pub fn begin_turn(&mut self) {
        self.in_flight = true;
        self.turn_started = Some(std::time::Instant::now());
        self.turn_tokens = (0, 0);
    }

    fn reset_meters(&mut self) {
        self.in_flight = false;
        self.turn_started = None;
        self.last_turn_elapsed = None;
        self.turn_tokens = (0, 0);
        self.session_tokens = (0, 0);
    }

    pub fn set_context_max(&mut self, max: u32) {
        self.context_max = max.max(1);
    }

    pub fn set_approval_mode(&mut self, mode: crate::agents::refine::ApprovalMode) {
        self.approval_mode = mode;
    }

    pub fn plan(&self) -> &[PlanStep] {
        &self.plan
    }

    pub fn is_in_flight(&self) -> bool {
        self.in_flight
    }

    pub fn set_plan(&mut self, plan: Vec<PlanStep>) {
        self.plan = plan;
    }

    fn finish_turn(&mut self) {
        if let Some(start) = self.turn_started.take() {
            self.last_turn_elapsed = Some(start.elapsed());
        }
        self.in_flight = false;
    }

    pub fn open_picker(&mut self, sessions: Vec<SessionMeta>, active_session: String) {
        self.active_session = active_session;
        let sel = sessions
            .iter()
            .position(|s| s.id == self.active_session)
            .unwrap_or(0);
        self.sessions = sessions;
        self.picker = Some(sel);
    }

    pub fn picker_open(&self) -> bool {
        self.picker.is_some()
    }

    /// Which row the picker is on, for a front end that draws its own list.
    pub fn picker_selection(&self) -> Option<usize> {
        self.picker
    }

    pub fn set_picker_selection(&mut self, sel: usize) {
        if self.picker.is_some() {
            self.picker = Some(sel);
        }
    }

    pub fn close_picker(&mut self) {
        self.picker = None;
    }

    pub fn clear(&mut self) {
        self.blocks.clear();
        self.renders.clear();
        self.selected = None;
        self.placed.clear();
        self.input.clear();
        self.cursor = 0;
        self.popup = Popup::None;
        self.streaming = false;
        self.scroll = 0;
        self.follow = true;
        self.plan.clear();
        self.subagents.clear();
        self.reset_meters();
    }

    pub fn cancel(&mut self) {
        self.pending.clear();
        for run in &mut self.subagents {
            if run.status == RefineSubagentStatus::Running {
                run.status = RefineSubagentStatus::Canceled;
                run.summary = "cancelled by the user".to_string();
            }
        }
        self.streaming = false;
        self.finish_turn();
    }

    pub fn on_app_event(&mut self, ev: &AppEvent) {
        match ev {
            AppEvent::RefineReasoning { delta } => self.push_reasoning(delta),
            AppEvent::RefineUsage {
                prompt_tokens,
                completion_tokens,
            } => {
                self.turn_tokens.0 = self.turn_tokens.0.saturating_add(*prompt_tokens);
                self.turn_tokens.1 = self.turn_tokens.1.saturating_add(*completion_tokens);
                self.session_tokens.0 = self.session_tokens.0.saturating_add(*prompt_tokens);
                self.session_tokens.1 = self.session_tokens.1.saturating_add(*completion_tokens);
                self.last_context = *prompt_tokens;
            }
            AppEvent::RefineContextCompacted {
                dropped_messages,
                token_estimate,
                context_max,
            } => {
                self.settle_reasoning();
                self.notice(compaction_notice(
                    *dropped_messages,
                    *token_estimate,
                    *context_max,
                ));
                self.follow = true;
            }
            AppEvent::RefineDelta { delta } => self.push_delta(delta),
            AppEvent::RefinePlanUpdated { steps } => {
                self.plan = steps.clone();
                self.follow = true;
            }
            AppEvent::RefineSubagentPlanUpdated { id, steps } => {
                self.update_subagent_plan(id, steps);
                self.follow = true;
            }
            AppEvent::RefineApprovalRequest { id, summary, diff } => {
                self.pending.push_back(RefinePending::Approval {
                    id: *id,
                    summary: summary.clone(),
                    diff: diff.clone(),
                    scroll: 0,
                });
                self.follow = true;
            }
            AppEvent::RefineDecisionRequest { id, questions } => {
                self.pending
                    .push_back(RefinePending::Ask(AskSession::new(*id, questions.clone())));
                self.follow = true;
            }
            AppEvent::RefineToolInvoked {
                id,
                tool,
                summary,
                args,
            } => {
                self.settle_reasoning();
                let block_id = self.block_id();
                let mut block =
                    blocks::Block::tool(block_id, tool.clone(), id.clone(), summary.clone());
                block.set_detail(blocks::tool_detail(args, None));
                self.push_block(block);
                self.follow = true;
            }
            AppEvent::RefineToolReturned { id, ok, detail } => {
                if let Some(b) = self
                    .blocks
                    .iter_mut()
                    .rev()
                    .find(|b| b.tool_call() == Some(id.as_str()))
                {
                    b.set_tool_status(if *ok {
                        ToolStatus::Ok
                    } else {
                        ToolStatus::Failed
                    });
                    let args = b.detail.clone();
                    let args = args.split_once("\n→ ").map_or(args.as_str(), |(a, _)| a);
                    b.set_detail(blocks::tool_detail(args, Some(detail)));
                }
            }
            AppEvent::RefineSubagentStarted {
                id,
                depth,
                title,
                role,
                model,
                background,
            } => {
                let run = self.subagent_mut(id);
                run.depth = *depth;
                run.title = title.clone();
                run.role = role.clone();
                run.model = model.clone();
                run.background = *background;
                run.status = RefineSubagentStatus::Running;
                run.activity = "starting".to_string();
                run.summary.clear();
                run.started = std::time::Instant::now();
                run.ran_for = None;
                // ...and a row in the conversation, because a delegated run is
                // something that happened in it, not beside it.
                if !self
                    .blocks
                    .iter()
                    .any(|b| b.subagent_id() == Some(id.as_str()))
                {
                    let block_id = self.block_id();
                    let head = format!("{title} · {role}");
                    self.push_block(blocks::Block::subagent(block_id, id.clone(), head));
                }
                self.follow = true;
            }
            AppEvent::RefineSubagentActivity { id, activity } => {
                // Only for a run we were told about: a stray activity line is
                // not enough to invent a row from.
                if let Some(run) = self.subagents.iter_mut().find(|r| r.id == *id)
                    && run.status == RefineSubagentStatus::Running
                {
                    run.activity = activity.clone();
                }
            }
            AppEvent::RefineSubagentTurn { id, text } => {
                if let Some(b) = self
                    .blocks
                    .iter_mut()
                    .find(|b| b.subagent_id() == Some(id.as_str()))
                {
                    let mut detail = b.detail.clone();
                    if !detail.is_empty() {
                        detail.push('\n');
                    }
                    detail.push_str(text.trim());
                    b.set_detail(blocks::cap_tail(&detail, CHILD_TRANSCRIPT_CAP));
                }
            }
            AppEvent::RefineSubagentFinished {
                id,
                status,
                summary,
            } => {
                if let Some(run) = self.subagents.iter_mut().find(|r| r.id == *id) {
                    run.status = *status;
                    run.summary = summary.clone();
                    run.activity.clear();
                    run.ran_for = Some(run.started.elapsed());
                }
                if let Some(b) = self
                    .blocks
                    .iter_mut()
                    .find(|b| b.subagent_id() == Some(id.as_str()))
                {
                    let mut detail = b.detail.clone();
                    if !detail.is_empty() {
                        detail.push('\n');
                    }
                    detail.push_str(summary.trim());
                    b.set_detail(blocks::cap_tail(&detail, CHILD_TRANSCRIPT_CAP));
                }
                self.follow = true;
            }
            AppEvent::RefineEditApplied { kind, summary } => {
                self.settle_reasoning();
                self.notice(format!("{kind}: {summary}"));
                self.follow = true;
            }
            AppEvent::RefineMessageDone => {
                if let Some(last) = self.blocks.last_mut() {
                    last.settle();
                }
                self.streaming = false;
                self.finish_turn();
            }
            AppEvent::RefineError { msg } => {
                self.settle_reasoning();
                self.notice(format!("error: {msg}"));
                self.streaming = false;
                self.follow = true;
                self.finish_turn();
            }
            _ => {}
        }
    }

}

/// Compact token count: `950`, `1.5k`, `12k`, `120k`.
fn fmt_tokens(n: u32) -> String {
    if n < 1000 {
        n.to_string()
    } else if n < 10_000 {
        format!("{:.1}k", n as f64 / 1000.0)
    } else if n < 1_000_000 {
        format!("{}k", n / 1000)
    } else {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    }
}

/// Human elapsed time: `45s`, `1m 10s`, `1h 2m`.
/// `anthropic/claude-sonnet-5` reads as `claude-sonnet-5` on a crowded row;
/// the vendor prefix is the part nobody is choosing between.
fn short_model(model: &str) -> String {
    model.rsplit('/').next().unwrap_or(model).to_string()
}

fn fmt_elapsed(d: std::time::Duration) -> String {
    let s = d.as_secs();
    if s < 60 {
        format!("{s}s")
    } else if s < 3600 {
        format!("{}m {}s", s / 60, s % 60)
    } else {
        format!("{}h {}m", s / 3600, (s % 3600) / 60)
    }
}
