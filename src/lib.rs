//! `shoya` library root: the same module tree the binary runs, exposed so
//! `benches/` and `tests/` integration targets (M9) can exercise the
//! production paths without duplicating code. The binary (`main.rs`) is a
//! thin wrapper over this crate root.

#![recursion_limit = "256"]

pub mod agents;
pub mod app;
pub mod debug_bus;
pub mod debug_calls;
pub mod debug_events;
pub mod debug_feed;
pub mod debug_keys;
pub mod debug_monitor;
pub mod debug_session;
pub mod debug_writer;
pub mod config;
pub mod consistency_scan;
pub mod epub;
pub mod export;
pub mod fs;
pub mod headless;
pub mod ingest;
pub mod llm;
pub mod lockfile;
pub mod model;
pub mod ops;
pub mod remote;
pub mod theme;
pub mod ui;
pub mod workspace;

// Compatibility re-exports: moved root modules stay addressable as
// `shoya::<module>` (mirrors the former binary-crate `crate::<module>` paths).
pub use ingest::{cleanse, document_import};
pub use ops::{doctor, install_launcher, update};

// Binary-only integration suite, compiled into the library test build where
// the `cfg(test)` seams and `pub(crate)` helpers it exercises are visible.
#[cfg(test)]
#[path = "tests_e2e.rs"]
mod tests_e2e;

/// Build the LLM client set from config. Lives here (not in `main.rs`) so
/// every module's existing `crate::build_clients` path keeps resolving now
/// that the tree is shared between the library and the binary.
pub fn build_clients(cfg: &model::AppConfig) -> anyhow::Result<llm::ClientSet> {
    Ok(llm::ClientSet::build(cfg)?)
}
