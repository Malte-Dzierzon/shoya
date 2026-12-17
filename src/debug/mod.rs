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
pub(crate) mod sink;
pub mod wire;
pub mod writer;

/// False only when `SHOYA_DEBUG=0` (or the deprecated `HONYA_DEBUG=0`) is
/// set. The single gate for both debug systems; cached after the first read
/// because the switch is a process-launch decision.
pub fn enabled() -> bool {
    static ON: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        resolve_switch(
            std::env::var("SHOYA_DEBUG").ok().as_deref(),
            std::env::var("HONYA_DEBUG").ok().as_deref(),
        )
    });
    *ON
}

/// `SHOYA_DEBUG` wins over the deprecated `HONYA_DEBUG`; `0` disables,
/// anything else (or unset) enables. Mirrors `config::env_raw`'s precedence.
fn resolve_switch(shoya: Option<&str>, honya: Option<&str>) -> bool {
    shoya.or(honya).map(|v| v != "0").unwrap_or(true)
}

#[cfg(test)]
mod tests {
    use super::resolve_switch;

    #[test]
    fn shoya_debug_wins_over_deprecated_honya_debug() {
        assert!(
            !resolve_switch(Some("0"), Some("1")),
            "SHOYA_DEBUG=0 disables even when HONYA_DEBUG=1"
        );
        assert!(
            resolve_switch(Some("1"), Some("0")),
            "SHOYA_DEBUG=1 enables even when HONYA_DEBUG=0"
        );
        assert!(
            !resolve_switch(None, Some("0")),
            "legacy fallback still gates"
        );
        assert!(resolve_switch(None, Some("1")));
        assert!(resolve_switch(None, None), "unset means enabled");
    }
}
