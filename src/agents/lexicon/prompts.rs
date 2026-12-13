//! The three agent system prompts plus the runtime user-message builders.
//! (The Translator user message lives in `continuity.rs` — it needs prior translation.)

pub mod align;
pub mod entity;
pub mod language;
pub mod scope;

pub use align::*;
pub use entity::*;
pub use scope::*;
