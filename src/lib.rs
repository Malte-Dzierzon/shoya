//! `shoya` — AI-assisted translation of English fiction and web novels
//! into literary German (Thai and English targets also supported).
//!
//! shoya imports a book (EPUB, PDF, Word, HTML, text, …), splits it into
//! chapters and chunks, translates each chunk over an OpenAI-compatible
//! API through a three-agent pipeline (Orchestrator / Translator /
//! Reviewer, see [`agents`]) with deterministic terminology and
//! consistency guards plus a translation-memory cache, and exports the
//! result to Markdown, EPUB3, or DOCX (see [`export`]).
//!
//! The crate is primarily a terminal application: the `shoya` binary
//! (a thin wrapper in `main.rs`) runs the Ratatui TUI in [`app`], a
//! headless shelf queue in [`headless`], or subcommands such as
//! `doctor` and `update` in [`ops`]. This library root exposes the same
//! module tree the binary runs, so benches and integration tests
//! exercise the production paths instead of duplicating them.
//!
//! # Configuration
//!
//! Runtime state lives under `~/.config/honya/` (XDG-aware, see
//! [`config::config_dir`]): `config.json` holds the per-agent
//! provider/model/effort slots, and API keys resolve from the
//! `SHOYA_API_KEY` / `HONYA_OPENCODE_API_KEY` environment variables
//! first, then `config.json`, then the `opencode.key` fallback file
//! next to it (see [`config`]).
//!
//! # Module map
//!
//! - [`agents`] — chunking, dispatch, the Translator↔Reviewer loop,
//!   lexicon/context assembly, guards, and the refine agent.
//! - [`llm`] — OpenAI-compatible clients, streaming/SSE, retry and
//!   egress routing, metering, and the translation memory.
//! - [`model`] — shared domain/config/event types (`AppConfig`, …).
//! - [`workspace`] — project/volume layout on disk (glossary,
//!   characters, style, translated chapters) and its I/O.
//! - [`epub`], [`ingest`], [`export`] — book import, cleansing, and
//!   Markdown/EPUB3/DOCX export.
//! - [`app`], [`ui`], [`theme`] — the TUI: screens, overlays, input,
//!   render primitives, and palettes.
//! - [`remote`], [`headless`], [`ops`], [`lockfile`] — remote control,
//!   offline queue, diagnostics/self-update, per-project run lock.
//! - `debug_*` modules — the file-backed debug bus and the
//!   second-terminal monitor (`shoya debug-monitor`).
//!
//! # Example
//!
//! Resolve the on-disk layout of one volume of a project:
//!
//! ```
//! use shoya::workspace::Workspace;
//! use std::path::PathBuf;
//!
//! let ws = Workspace::new(PathBuf::from("/books/example"), 1);
//! assert!(ws.vol_dir.ends_with("Vol_01"));
//! ```

#![recursion_limit = "256"]

pub mod agents;
pub mod app;
pub mod config;
pub mod debug_bus;
pub mod debug_calls;
pub mod debug_events;
pub mod debug_feed;
pub mod debug_keys;
pub mod debug_monitor;
pub mod debug_session;
pub mod debug_writer;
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
