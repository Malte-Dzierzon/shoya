//! Refine screen: transcript, chat input, `@` mentions, and slash commands.
//! The focused input captures globals until `Esc` releases it.
//!
//! Thin facade: the state lives in `screen`; scope, prompts, input, popups,
//! transcript, chrome, panels and the picker live in the sibling modules.

mod chrome;
mod input;
mod panels;
mod picker;
mod popup;
mod scope;
mod screen;
mod session_ui;
#[cfg(test)]
mod tests;
mod transcript;
#[cfg(test)]
use self::scope::SLASH_COMMANDS;
#[cfg(test)]
use self::scope::parse_mention;
pub use self::scope::{COMPACT_SUMMARY_PREFIX, MentionTarget, parse_scope};
#[cfg(test)]
pub use self::scope::{accept_completion, completions};
pub use self::screen::RefineScreen;

// `Block` here is ratatui's panel; the transcript's is `blocks::Block`.
pub use super::refine_blocks::{TurnRole, display_blocks};

// Sibling modules (and `tests`) address the state as `super::Popup`,
// `super::fmt_tokens`, … — re-exported here so those paths keep resolving.
pub(crate) use self::screen::{
    BlockRender, Popup, R_APPROVAL, R_COMPACT, R_COPY, R_EXPORT, R_NEW, R_SESSIONS, R_TASKS,
    R_UNDO, fmt_elapsed, fmt_tokens,
};
pub(crate) use crate::ui::text::short_model;
