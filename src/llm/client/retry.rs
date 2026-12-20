//! Retry policy, backoff jitter and `Retry-After` hints (from `client.rs`; unchanged).

use std::time::Duration;

use futures::future::BoxFuture;

use crate::model::{AppConfig, ServiceTier};

use super::{LlmError, Result};

/// How hard to try again after a transient HTTP fault, and how long to wait
/// between tries.
///
/// One policy for every transport — chat, streaming chat, and the decisions
/// endpoint — so a run behaves the same whichever agent hit the fault. Both numbers come from [`AppConfig`], so a flaky provider is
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

/// The one hold ceiling, in seconds: every hold gate (scheduler,
/// transport cooldowns) caps a single hold step here, so the gates cannot
/// drift apart.
pub const HOLD_MAX_SECS: u64 = 60;

/// [`HOLD_MAX_SECS`] as a duration.
pub const NETWORK_HOLD_MAX: Duration = Duration::from_secs(HOLD_MAX_SECS);

/// Upper bound on consecutive infrastructure holds inside one transport call
/// (`drive`/`drive_while`). Pure network faults still wait out short outages,
/// but a 429/503 storm that outlasts this many 5s→60s steps surfaces the error
/// so the pipeline degrades the chunk to `NeedsReview` instead of hanging the
/// run forever. 12 holds ≈ up to ~8 min worst-case wait per call.
pub const MAX_INFRA_HOLDS: u32 = 12;

/// Bounded quota parks per pool chunk: when a 429 states a reset past the
/// hold ceiling ([`LlmError::quota_wait_secs`]), the transport surfaces it
/// at once and the pool worker releases its admission/lane permits, waits
/// out the provider-stated window permit-free, then re-acquires and retries
/// the same attempt. One park per chunk: a second full window issued
/// immediately after the first was waited out means the provider did not
/// honour its stated reset, so the fault surfaces through the existing
/// abort path instead of chaining unbounded multi-hour parks (the same
/// hang-forever bound as [`MAX_INFRA_HOLDS`], at window scale). A stop
/// request always interrupts a park promptly.
pub const MAX_QUOTA_PARKS: u32 = 1;

/// Whether another infrastructure hold is still within budget (`true`) or the
/// fault must surface to the caller (`false`). Split out so the M10 bound is
/// unit-testable without sleeping through real backoffs.
pub(super) fn keep_holding(hold_failures: u32) -> bool {
    hold_failures <= MAX_INFRA_HOLDS
}

/// Wait before the `failures`-th network-hold probe (1-based): exponential
/// from 5s, capped at 60s, plus sub-second jitter. A `Retry-After` hint raises
/// the wait but never past the ceiling, so one hold step stays bounded; the
/// number of consecutive holds per call is bounded by `MAX_INFRA_HOLDS`.
pub fn network_hold_backoff(failures: u32, retry_after: Option<u64>) -> Duration {
    // Proof: `failures - 1` saturates at 4, so the shift never overflows and
    // `checked_shl` cannot fail; `unwrap_or(16)` is unreachable fallback.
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
/// sub-second nanos are entropy enough for desynchronisation. Falls back to 0
/// when the clock is unavailable (proof: only the jitter collapses — the
/// backoff base still applies, so retries stay spaced by the base delay).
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
        send_once: impl FnMut() -> BoxFuture<'a, Result<T>>,
        may_replay: impl Fn() -> bool,
    ) -> Result<T> {
        self.drive_inner(send_once, may_replay, None).await
    }

    /// As [`drive`](Self::drive), but every send — infrastructure holds
    /// included — counts against one hard total budget of `max_sends` sends.
    /// For routes that must defer fast (the decisions endpoint: two sends,
    /// then surface) rather than hold for minutes. The configured attempt
    /// budget still applies when it is shallower than `max_sends`.
    pub async fn drive_bounded<'a, T>(
        &self,
        send_once: impl FnMut() -> BoxFuture<'a, Result<T>>,
        max_sends: u32,
    ) -> Result<T> {
        self.drive_inner(send_once, || true, Some(max_sends.max(1)))
            .await
    }

    async fn drive_inner<'a, T>(
        &self,
        mut send_once: impl FnMut() -> BoxFuture<'a, Result<T>>,
        may_replay: impl Fn() -> bool,
        total_budget: Option<u32>,
    ) -> Result<T> {
        let mut sent = 0u32;
        let mut hold_failures = 0u32;
        loop {
            sent += 1;
            match send_once().await {
                // Infrastructure faults hold first instead of burning the attempt
                // budget: the endpoint is down, not the request. Holds are
                // bounded per call ([`MAX_INFRA_HOLDS`]): a 429/503 storm that
                // outlasts the budget surfaces the error so the pipeline can
                // degrade the chunk to `NeedsReview` instead of hanging
                // forever. Only a stream that already handed deltas out (no
                // longer replayable) still surfaces the error immediately.
                // Upstream-shared-pool 429s never hold or burn retry budget at
                // transport level: the lane is dry, so surface at once and let
                // the caller fail over to the next lane / fallback model. Waiting
                // here would stall the run without moving the upstream quota.
                Err(e) if e.is_failover_route() => return Err(e),
                // Long quota window (reset past the hold ceiling): surface
                // at once instead of polling every capped hold step inside
                // the caller's permit for the whole window. Waiting is
                // still the remedy — but permit-free, at the caller, which
                // parks and replays after the stated reset. Short hints
                // keep the bounded hold loop below unchanged.
                Err(e) if e.quota_wait_secs().is_some() => {
                    note_quota_surface(sent, &e);
                    return Err(e);
                }
                Err(e) if e.is_infra_hold() && may_replay() => {
                    // A bounded drive counts holds against the total budget:
                    // once the last send is spent the fault surfaces instead
                    // of sleeping for a probe that will never happen.
                    if total_budget.is_some_and(|budget| sent >= budget) {
                        return Err(e);
                    }
                    hold_failures += 1;
                    if !keep_holding(hold_failures) {
                        return Err(e);
                    }
                    note_transport_retry(sent, hold_failures, &e);
                    tokio::time::sleep(network_hold_backoff(hold_failures, retry_after_hint(&e)))
                        .await;
                }
                Err(e)
                    if self.should_retry(&e, sent)
                        && may_replay()
                        && total_budget.is_none_or(|budget| sent < budget) =>
                {
                    let base = self.backoff(sent, retry_after_hint(&e));
                    // A zero backoff (tests, `retry_after: 0`) stays instant.
                    let wait = if base.is_zero() {
                        base
                    } else {
                        base + retry_jitter()
                    };
                    note_transport_retry(sent, hold_failures, &e);
                    tokio::time::sleep(wait).await;
                }
                other => return other,
            }
        }
    }
}

/// Make one transport retry/hold bus-visible. The retry driver sits below
/// the debug client, so without this line a logical LLM call that held or
/// retried internally still showed exactly one started/finished pair (its
/// duration silently including every hold). Counts/scope only — the error
/// preview is capped and carries no request/response bodies.
fn note_transport_retry(sent: u32, hold_failures: u32, err: &LlmError) {
    let agent = crate::debug::calls::CallMeta::current().scope.agent;
    let agent = if agent.is_empty() {
        "unknown".to_string()
    } else {
        agent
    };
    let preview: String = err.to_string().chars().take(160).collect();
    crate::debug::bus::global().record_log(
        "warn",
        &format!("transport retry · {agent} send#{sent} hold#{hold_failures}: {preview}"),
    );
}

/// Bus-visible counterpart of [`note_transport_retry`] for a long quota
/// window: the transport did not retry — it surfaced the 429 so the caller
/// can park permit-free. Same counts/scope-only discipline.
fn note_quota_surface(sent: u32, err: &LlmError) {
    let agent = crate::debug::calls::CallMeta::current().scope.agent;
    let agent = if agent.is_empty() {
        "unknown".to_string()
    } else {
        agent
    };
    let preview: String = err.to_string().chars().take(160).collect();
    crate::debug::bus::global().record_log(
        "warn",
        &format!(
            "transport quota-wait · {agent} send#{sent}: {preview} — window past the {HOLD_MAX_SECS}s hold ceiling, surfaced without polling"
        ),
    );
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn instant_policy() -> RetryPolicy {
        RetryPolicy {
            max_attempts: 9,
            cooldown_cap: Duration::ZERO,
        }
    }

    #[tokio::test]
    async fn drive_bounded_caps_total_sends_including_retries() {
        let sends = Arc::new(AtomicU32::new(0));
        let counter = Arc::clone(&sends);
        let err = instant_policy()
            .drive_bounded(
                || {
                    counter.fetch_add(1, Ordering::SeqCst);
                    Box::pin(async {
                        Err::<(), _>(LlmError::Api {
                            status: 500,
                            message: "boom".to_string(),
                        })
                    })
                },
                2,
            )
            .await
            .expect_err("persistent 500 surfaces after the cap");
        assert_eq!(err.api_status(), Some(500));
        assert_eq!(sends.load(Ordering::SeqCst), 2, "exactly max_sends sends");
    }

    #[tokio::test]
    async fn drive_bounded_counts_infra_holds_against_the_budget() {
        let sends = Arc::new(AtomicU32::new(0));
        let counter = Arc::clone(&sends);
        let err = instant_policy()
            .drive_bounded(
                || {
                    counter.fetch_add(1, Ordering::SeqCst);
                    Box::pin(async { Err::<(), _>(LlmError::rate_limited(0, "slow down")) })
                },
                2,
            )
            .await
            .expect_err("429 surfaces after the bounded budget");
        assert!(err.is_rate_limited());
        assert_eq!(sends.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn drive_bounded_succeeds_within_budget() {
        let sends = Arc::new(AtomicU32::new(0));
        let counter = Arc::clone(&sends);
        let out = instant_policy()
            .drive_bounded(
                || {
                    let n = counter.fetch_add(1, Ordering::SeqCst);
                    Box::pin(async move {
                        if n == 0 {
                            Err(LlmError::Api {
                                status: 500,
                                message: "booting".to_string(),
                            })
                        } else {
                            Ok("done")
                        }
                    })
                },
                2,
            )
            .await
            .expect("second send succeeds");
        assert_eq!(out, "done");
    }
}
