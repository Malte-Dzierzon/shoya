//! The 3-agent translation pipeline (Orchestrator / Translator / Reviewer).
//!
//! `pipeline.rs` owns chunking, dispatch, the Translator↔Reviewer retry loop,
//! and the idempotent append to `translated/`. The Orchestrator LLM runs once
//! per committed chunk as a metadata turn that persists discoveries via tools.

pub mod context;
pub mod guard;
pub mod language;
pub mod lexicon;
pub mod pipeline;
pub mod refine;
pub mod runtime;
#[cfg(test)]
pub mod test_support;

// Compatibility facade: every submodule stays addressable as `crate::agents::<modul>`.
// Some are only reached through `context::`/`guard::`/`lexicon::`/`runtime::`
// (or future callers), hence the allow.
#[allow(unused_imports)]
pub use context::{budget, chunk, coherence, continuity, excerpt, prepass, synopsis, tokenize};
#[allow(unused_imports)]
pub use guard::{audit, audit_judge, review_gate, reviewer};
#[allow(unused_imports)]
pub use lexicon::{entity_align, entity_candidates, prompts, reference_scope, tools};
#[allow(unused_imports)]
pub use runtime::{aimd, subagent, translator};

pub use pipeline::{VolumePlan, run_pipeline, run_project_pipeline};
