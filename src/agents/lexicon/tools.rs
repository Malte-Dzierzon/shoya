//! The Orchestrator's backend tools.
//!
//! The Orchestrator emits OpenAI-style tool calls; `dispatch_tool` parses the
//! JSON arguments, mutates the on-disk workspace metadata (CHARACTERS.md /
//! GLOSSARY.md / VOLUME.md / translated/), and emits the matching `AppEvent`.
//! `WorkspaceTools` adapts this to the generic `ToolExecutor`.

pub mod ctx;
pub mod lookup;
pub mod schema;

pub use ctx::{ToolCtx, dispatch_tool};
pub use lookup::WorkspaceTools;
pub use schema::orchestrator_tools;
