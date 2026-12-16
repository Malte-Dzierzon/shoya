//! Provider-specific LLM clients alongside the generic
//! OpenAI-compatible wire client: Google, plus a test-only mock.

pub mod google;
#[cfg(test)]
pub mod mock;
