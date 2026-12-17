//! File-backed debug outputs: the curated bus behind the second-terminal
//! monitor (`shoya debug`) and the human-readable HTTP wire log.
//!
//! The running app records curated events and every LLM API call here
//! ([`bus`], [`calls`], [`events`], [`writer`], [`session`], [`wire`]); a
//! standalone `shoya debug-monitor` process in another terminal tails the
//! feed plus a periodically rewritten snapshot ([`feed`], [`keys`],
//! [`monitor`]) — no sockets, no shared memory, no changes to the app event
//! channel. This module is the single debug boundary of the crate.

pub mod bus;
pub mod calls;
pub mod events;
pub mod feed;
pub mod keys;
pub mod monitor;
pub mod session;
pub mod wire;
pub mod writer;
