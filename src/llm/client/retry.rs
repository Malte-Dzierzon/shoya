//! Retry policy, backoff jitter and `Retry-After` hints (from `client.rs`; unchanged).

use std::time::Duration;

use futures::future::BoxFuture;

use crate::model::{AppConfig, ServiceTier};

use super::{LlmError, Result};

/// How hard to try again after a transient HTTP fault, and how long to wait
/// between tries.
///
/// One policy for every transport — chat, streaming chat, Codex's Responses
/// API and the decisions endpoint — so a run behaves the same whichever agent
/// hit the fault. Both numbers come from [`AppConfig`], so a flaky provider is
/// something the user can dial for rather than a constant per client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryPolicy {
    /// Send attempts per call, initial included. 1 disables retrying.
    pub max_attempts: u32,
    /// The longest any single backoff waits, `Retry-After` included.
    pub cooldown_cap: Duration,
}


/// A rate limit is the one fault where waiting *is* the remedy, so it gets a
/// deeper budget than a general transient fault — unless the user has already
/// asked for more than this.
pub const RATE_LIMIT_MIN_ATTEMPTS: u32 = 10;

/// Network-hold backoff floor: pure infrastructure faults (DNS, timeout,
/// reset/refused, HTTP 408/429/502/503/504/529) wait at least this long before
/// the next probe, so a dead endpoint is not hammered.
pub const NETWORK_HOLD_MIN: Duration = Duration::from_secs(5);

/// Network-hold backoff ceiling: one hold step never waits longer than this
/// (`Retry-After` hints are capped here too).
pub const NETWORK_HOLD_MAX: Duration = Duration::from_secs(60);

/// Wait before the `failures`-th network-hold probe (1-based): exponential
/// from 5s, capped at 60s, plus sub-second jitter. A `Retry-After` hint raises
/// the wait but never past the ceiling, so one hold step stays bounded while
/// the hold itself is unbounded.
pub fn network_hold_backoff(failures: u32, retry_after: Option<u64>) -> Duration {
    let shift = failures.saturating_sub(1).min(4);
    let exp = NETWORK_HOLD_MIN
        .as_secs()
        .saturating_mul(1u64.checked_shl(shift).unwrap_or(16))
        .min(NETWORK_HOLD_MAX.as_secs());
    let secs = match retry_after {
        Some(hint) => exp.max(hint.min(NETWORK_HOLD_MAX.as_secs())),
        None => exp,
    };
    Duration::from_secs(secs) + retry_jitter()
}

/// Flex runs on spare, deprioritised capacity and faults far more often, so it
/// gets a couple of extra tries before a chunk is given up on.
pub const FLEX_EXTRA_ATTEMPTS: u32 = 2;

/// Sub-second jitter for transport backoffs, so parallel workers that hit the
/// same rate limit do not retry in lockstep. No rand crate: wall-clock
/// sub-second nanos are entropy enough for desynchronisation.
pub fn retry_jitter() -> Duration {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    Duration::from_millis(u64::from(nanos % 250))
}

impl RetryPolicy {
    pub fn from_app_config(cfg: &AppConfig) -> Self {
        Self {
            max_attempts: cfg.retry_attempts.max(1),
            cooldown_cap: Duration::from_secs(cfg.retry_cooldown_secs),
        }
    }

    /// The same policy with the extra headroom a deprioritised tier needs.
    pub(super) fn for_tier(mut self, tier: Option<ServiceTier>) -> Self {
        if matches!(tier, Some(ServiceTier::Flex)) {
            self.max_attempts = self.max_attempts.saturating_add(FLEX_EXTRA_ATTEMPTS);
        }
        self
    }

    /// Send-attempt budget for one error.
    pub fn attempts_for(&self, err: &LlmError) -> u32 {
        if err.is_rate_limited() {
            self.max_attempts.max(RATE_LIMIT_MIN_ATTEMPTS)
        } else {
            self.max_attempts
        }
    }

    /// Wait before the `retry`-th retry (1-based): exponential from 1s, capped.
    /// A `Retry-After` hint wins but is capped too, so one call cannot stall a
    /// run for minutes on a single rate-limit reset.
    pub fn backoff(&self, retry: u32, retry_after: Option<u64>) -> Duration {
        let cap = self.cooldown_cap.as_secs().max(1);
        let secs = match retry_after {
            Some(hint) => hint.min(cap),
            // Doubling until the cap binds, rather than stopping at a fixed
            // rung: the cap is configurable, so a ceiling of its own here would
            // silently ignore anything set above it.
            None => 1u64
                .checked_shl(retry.saturating_sub(1))
                .unwrap_or(u64::MAX)
                .min(cap),
        };
        Duration::from_secs(secs)
    }

    /// Whether `err` should be tried again, given how many sends have gone out.
    /// `sent` counts the attempt that just failed.
    pub fn should_retry(&self, err: &LlmError, sent: u32) -> bool {
        err.is_retryable() && sent < self.attempts_for(err)
    }

    /// Send under this policy until it succeeds or the budget runs out.
    ///
    /// The transport supplies only the one-shot send; attempt counting, the
    /// `Retry-After` hint and the backoff stay here. Every transport drove this
    /// loop itself before, and two of the copies had already drifted apart.
    ///
    /// The send is a boxed future rather than an `AsyncFnMut` because these are
    /// called from `#[async_trait]` methods, whose boxed future must be `Send`:
    /// an async closure's future cannot be proven `Send` across the elided
    /// lifetimes there, and `BoxFuture` states it.
    pub async fn drive<'a, T>(
        &self,
        send_once: impl FnMut() -> BoxFuture<'a, Result<T>>,
    ) -> Result<T> {
        self.drive_while(send_once, || true).await
    }

    /// As [`drive`](Self::drive), but stop retrying once `may_replay` says the
    /// call can no longer be replayed.
    ///
    /// A stream that has already handed deltas to its caller is the case: a
    /// replay would double-feed the field-stream parser, so the decision
    /// belongs to the transport rather than to the policy.
    pub async fn drive_while<'a, T>(
        &self,
        mut send_once: impl FnMut() -> BoxFuture<'a, Result<T>>,
        may_replay: impl Fn() -> bool,
    ) -> Result<T> {
        let mut sent = 0u32;
        let mut hold_failures = 0u32;
        loop {
            sent += 1;
            match send_once().await {
                // Infrastructure faults never burn the attempt budget: the
                // endpoint is down, not the request. Hold here — bounded
                // steps, unbounded total — until it answers again, so a
                // chapter can never fail on DNS/timeout/reset or HTTP
                // 408/429/502/503/504/529. Only a stream that already handed
                // deltas out (no longer replayable) still surfaces the error.
                Err(e) if e.is_infra_hold() && may_replay() => {
                    hold_failures += 1;
                    tokio::time::sleep(network_hold_backoff(
                        hold_failures,
                        retry_after_hint(&e),
                    ))
                    .await;
                }
                Err(e) if self.should_retry(&e, sent) && may_replay() => {
                    let base = self.backoff(sent, retry_after_hint(&e));
                    // A zero backoff (tests, `retry_after: 0`) stays instant.
                    let wait = if base.is_zero() {
                        base
                    } else {
                        base + retry_jitter()
                    };
                    tokio::time::sleep(wait).await;
                }
                other => return other,
            }
        }
    }
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 3,
            cooldown_cap: Duration::from_secs(20),
        }
    }
}

pub(super) fn retry_after_hint(err: &LlmError) -> Option<u64> {
    match err {
        LlmError::RateLimited { retry_after, .. } => Some(*retry_after),
        _ => None,
    }
}
