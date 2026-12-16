//! File-backed debug bus and second-terminal monitor (`shoya debug`).
//!
//! The running app records curated events and every LLM API call here
//! ([`bus`], [`calls`], [`events`], [`writer`], [`session`]); a standalone
//! `shoya debug-monitor` process in another terminal tails the feed plus a
//! periodically rewritten snapshot ([`feed`], [`keys`], [`monitor`]) — no
//! sockets, no shared memory, no changes to the app event channel.

pub mod bus;
pub mod calls;
pub mod events;
pub mod feed;
pub mod keys;
pub mod monitor;
pub mod session;
pub mod writer;
