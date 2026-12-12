//! LLM client wire tests: SSE parsing, tier stamping, error envelopes, retry
//! policy, and the mock-wire transport (split from `tests`; behavior unchanged).
//!
//! Facade: `policy` holds the pure unit tests, `replay` the mock-wire
//! transport tests. Both are test-only (`#[cfg(test)]` via `client.rs`).

mod policy;
mod replay;
