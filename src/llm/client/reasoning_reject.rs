//! Process-wide memory of routes that rejected the `reasoning` param with
//! HTTP 400 (e.g. opencode-go answering `unsupported_parameter` for
//! `reasoning.effort`). Without it, every call made with `models.*.effort`
//! set pays one discarded 400 → minimal-retry roundtrip on that route;
//! with it only the first call does, and later payloads omit `reasoning`
//! up front. The set is keyed by endpoint + wire model id, so a rejection
//! on one model never suppresses `reasoning` for another model served by
//! the same gateway that accepts it.

use std::collections::HashSet;
use std::sync::{Mutex, MutexGuard};

/// Route identity: endpoint plus the model id as it reaches the wire
/// (Zen Go `opencode-go/` picker prefix already stripped), so the two
/// spellings of one model share a verdict.
type RouteKey = (String, String);

fn route_key(base_url: &str, model: &str) -> RouteKey {
    (
        base_url.to_string(),
        super::normalize_opencode_go_model(base_url, model).to_string(),
    )
}

fn registry() -> &'static Mutex<HashSet<RouteKey>> {
    static REJECTED: std::sync::LazyLock<Mutex<HashSet<RouteKey>>> =
        std::sync::LazyLock::new(|| Mutex::new(HashSet::new()));
    &REJECTED
}

/// Poison-tolerant guard, same recovery as the scheduler registry: a
/// panicked holder must never take later sends down with it. The lock is
/// held only for the set lookup/insert itself — no I/O, no `.await`.
fn lock() -> MutexGuard<'static, HashSet<RouteKey>> {
    registry().lock().unwrap_or_else(|e| e.into_inner())
}

/// Remember that `base_url` rejected `reasoning` for `model` (learned at
/// the HTTP 400 in `send_preflight`, the same moment that already triggers
/// the minimal-payload retry).
pub(super) fn note_reasoning_rejected(base_url: &str, model: &str) {
    lock().insert(route_key(base_url, model));
}

/// Whether `base_url` is already known to reject `reasoning` for `model`.
pub(super) fn reasoning_rejected(base_url: &str, model: &str) -> bool {
    lock().contains(&route_key(base_url, model))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejection_is_scoped_to_endpoint_and_model() {
        // Sentinel route no other test uses (the set is process-wide).
        let base = "http://reasoning-reject-unit.invalid";
        let other_base = "http://reasoning-reject-unit-other.invalid";
        assert!(!reasoning_rejected(base, "rr-unit-model"));
        note_reasoning_rejected(base, "rr-unit-model");
        assert!(reasoning_rejected(base, "rr-unit-model"));
        // Same gateway, different model: untouched.
        assert!(!reasoning_rejected(base, "rr-unit-other-model"));
        // Same model, different gateway: untouched.
        assert!(!reasoning_rejected(other_base, "rr-unit-model"));
    }

    #[test]
    fn zen_go_prefix_spellings_share_one_route() {
        let zen = "https://opencode.ai/zen/go/v1";
        assert!(!reasoning_rejected(zen, "rr-unit-zen-model"));
        note_reasoning_rejected(zen, "opencode-go/rr-unit-zen-model");
        assert!(reasoning_rejected(zen, "rr-unit-zen-model"));
    }
}
