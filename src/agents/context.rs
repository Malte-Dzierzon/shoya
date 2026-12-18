//! Per-chunk context assembly for the pipeline: chunking and token
//! budgets, plus the continuity, excerpt, synopsis, and prepass inputs
//! that feed each translator/orchestrator prompt.

pub mod budget;
pub mod chunk;
pub mod coherence;
pub mod continuity;
pub mod entity_scan;
pub mod excerpt;
pub mod prepass;
pub mod synopsis;
pub mod tokenize;
