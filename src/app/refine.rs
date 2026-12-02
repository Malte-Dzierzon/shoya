//! Refine screen: transcript, chat input, `@` mentions, and slash commands.
//! The focused input captures globals until `Esc` releases it.
//!
//! Thin facade: the state lives in [`screen`]; scope, prompts, input, popups,
//! transcript, chrome, panels and the picker live in the sibling modules.

mod scope;
mod screen;
mod session_ui;
mod input;
mod popup;
mod transcript;
mod chrome;
mod panels;
mod picker;
#[cfg(test)]
mod tests;
pub use self::scope::{COMPACT_SUMMARY_PREFIX, Completion, MentionTarget, accept_completion, completions, parse_scope};
pub use self::screen::RefineScreen;
pub use self::session_ui::{PendingPromptView, SubagentView};
#[cfg(test)]
use self::scope::parse_mention;
#[cfg(test)]
use self::scope::SLASH_COMMANDS;

// `Block` here is ratatui's panel; the transcript's is `blocks::Block`.
pub use super::refine_blocks::{
    BlockKind, ToolStatus as BlockToolStatus, TurnRole, display_blocks,
};

// Sibling modules (and `tests`) address the state as `super::Popup`,
// `super::fmt_tokens`, … — re-exported here so those paths keep resolving.
pub(crate) use self::screen::{
    BlockRender, Popup, R_APPROVAL, R_COMPACT, R_COPY, R_EXPORT, R_NEW, R_SESSIONS, R_TASKS, R_UNDO,
    fmt_elapsed, fmt_tokens, short_model,
};
