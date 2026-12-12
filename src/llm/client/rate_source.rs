//! HTTP 429 `limit_source` classification and failover-vs-backoff routing.
//!
//! OpenRouter 429 bodies carry `error.metadata.limit_source`, one of:
//! - `openrouter_free_tier_per_minute` — our own free-tier per-minute quota.
//!   Waiting is the remedy: the FreeTier branch feeds the existing
//!   [`ProviderScheduler`](super::rate_limit::ProviderScheduler)/AIMD path
//!   (`note_rate_limited` + `wait_retry_gate`).
//! - `upstream_provider_shared_pool` — the upstream provider's shared pool is
//!   dry, usually with no reset hint at all. Waiting on our side changes
//!   nothing, so this branch must **never block**: the error surfaces at
//!   once so the caller fails over (`try_next_lane` / fallback model).
//!
//! [`parse_limit_source`] reads that marker, [`parse_reset`] recovers the
//! reset hint (delay-seconds, unix epoch, or HTTP-date), and [`route_for`]
//! turns the pair into a [`RateRoute`]. All parsing is total and allocation-
//! light; unknown shapes classify as [`LimitSource::Unknown`].

use std::time::{SystemTime, UNIX_EPOCH};

/// Where an HTTP 429 came from, per OpenRouter's `error.metadata.limit_source`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LimitSource {
    /// `openrouter_free_tier_per_minute`: our own quota — back off on the
    /// existing scheduler/AIMD path.
    FreeTierPerMinute,
    /// `upstream_provider_shared_pool`: the upstream pool is dry — fail over,
    /// never wait.
    UpstreamSharedPool,
    /// Anything else, or no marker at all.
    #[default]
    Unknown,
}

impl LimitSource {
    /// Canonical marker as it appears in the 429 body.
    pub fn as_str(self) -> &'static str {
        match self {
            LimitSource::FreeTierPerMinute => "openrouter_free_tier_per_minute",
            LimitSource::UpstreamSharedPool => "upstream_provider_shared_pool",
            LimitSource::Unknown => "unknown",
        }
    }

    /// True when a 429 with this source must fail over instead of waiting.
    /// Only the upstream shared pool qualifies: every other source honors
    /// its reset hint on the backoff path.
    pub fn wants_failover(self) -> bool {
        matches!(self, LimitSource::UpstreamSharedPool)
    }
}

/// What to do with a classified 429.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RateRoute {
    /// Wait `wait_secs` on the existing scheduler/AIMD path (capped — see
    /// [`capped_wait`]).
    Hold { wait_secs: u64 },
    /// Do not block: surface at once so the caller tries the next lane or
    /// fallback model.
    Failover,
}

/// Classify the `limit_source` marker in a 429 body.
///
/// Reads `error.metadata.limit_source` (plus the shallower
/// `error.limit_source` / `metadata.limit_source` shapes), matching
/// case-insensitively; falls back to a substring scan of the raw text so a
/// non-JSON or re-wrapped body still classifies. Anything unrecognized is
/// [`LimitSource::Unknown`] — never an error, so callers stay total.
pub fn parse_limit_source(body: &str) -> LimitSource {
    let parsed = serde_json::from_str::<serde_json::Value>(body).ok();
    limit_source_in(parsed.as_ref(), body)
}

/// Parse a 429 body once, returning both the classified source and the reset
/// hint. Prefer this over calling [`parse_limit_source`] + [`parse_reset`]
/// back to back, which parsed the same body twice.
pub fn parse_429(headers: &reqwest::header::HeaderMap, body: &str) -> (LimitSource, Option<u64>) {
    let parsed = serde_json::from_str::<serde_json::Value>(body).ok();
    let source = limit_source_in(parsed.as_ref(), body);
    let reset = header_reset_secs(headers).or_else(|| parsed.as_ref().and_then(body_reset_in));
    (source, reset)
}

fn limit_source_in(value: Option<&serde_json::Value>, body: &str) -> LimitSource {
    if let Some(value) = value {
        for pointer in [
            "/error/metadata/limit_source",
            "/error/limit_source",
            "/metadata/limit_source",
        ] {
            if let Some(marker) = value.pointer(pointer).and_then(|v| v.as_str()) {
                let classified = classify_marker(marker);
                if !matches!(classified, LimitSource::Unknown) {
                    return classified;
                }
            }
        }
    }
    classify_marker(body)
}

/// Map one marker (or a whole body, via substring) to its source.
fn classify_marker(haystack: &str) -> LimitSource {
    if contains_ci(haystack, "upstream_provider_shared_pool") {
        LimitSource::UpstreamSharedPool
    } else if contains_ci(haystack, "openrouter_free_tier_per_minute") {
        LimitSource::FreeTierPerMinute
    } else {
        LimitSource::Unknown
    }
}

/// ASCII case-insensitive substring test on bytes — no lowercase copy of the
/// whole haystack (the needles are ASCII constants).
fn contains_ci(haystack: &str, needle: &str) -> bool {
    let needle = needle.as_bytes();
    !needle.is_empty()
        && haystack
            .as_bytes()
            .windows(needle.len())
            .any(|w| w.eq_ignore_ascii_case(needle))
}

/// Recover the reset hint for a 429: `Retry-After` seconds first, then the
/// `X-RateLimit-Reset` family (`x-ratelimit-reset`, `x-rate-limit-reset`,
/// `ratelimit-reset`), then numeric `reset`/`retry_after` fields in a JSON
/// body. Each value may be delay-seconds, a unix epoch (any value past
/// 1e9), or an HTTP-date — the "HTTP-date tolerant" half: a `Retry-After:
/// <date>` or date-valued reset header yields the delta to that instant
/// instead of failing to parse. Past instants yield `Some(0)`, not `None`.
/// Returns `None` only when no hint exists anywhere (typical for the
/// upstream shared pool, which is exactly the fail-over case).
pub fn parse_reset(headers: &reqwest::header::HeaderMap, body: &str) -> Option<u64> {
    parse_429(headers, body).1
}

/// First reset hint found in headers, in priority order.
fn header_reset_secs(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    if let Some(raw) = headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        && let Some(secs) = delay_secs(raw)
    {
        return Some(secs);
    }
    for name in ["x-ratelimit-reset", "x-rate-limit-reset", "ratelimit-reset"] {
        if let Some(raw) = headers.get(name).and_then(|v| v.to_str().ok())
            && let Some(secs) = delay_secs(raw)
        {
            return Some(secs);
        }
    }
    None
}

/// Numeric `reset`/`retry_after` fields in an already-parsed JSON body.
fn body_reset_in(value: &serde_json::Value) -> Option<u64> {
    for pointer in [
        "/error/metadata/reset",
        "/error/metadata/reset_after",
        "/error/retry_after",
        "/error/reset",
        "/retry_after",
        "/reset",
    ] {
        let secs = value
            .pointer(pointer)
            .and_then(|v| v.as_u64().or_else(|| v.as_f64().and_then(finite_as_u64)));
        if let Some(secs) = secs {
            return Some(from_epoch_or_delay(secs));
        }
    }
    None
}

fn finite_as_u64(f: f64) -> Option<u64> {
    if f.is_finite() && f >= 0.0 {
        Some(f as u64)
    } else {
        None
    }
}

/// One reset value in any of the three accepted shapes.
fn delay_secs(raw: &str) -> Option<u64> {
    let s = raw.trim();
    if let Ok(secs) = s.parse::<u64>() {
        return Some(from_epoch_or_delay(secs));
    }
    if let Ok(f) = s.parse::<f64>()
        && let Some(secs) = finite_as_u64(f)
    {
        return Some(from_epoch_or_delay(secs));
    }
    http_date_delta_secs(s)
}

/// Split the two numeric dialects: `X-RateLimit-Reset`-style headers speak
/// unix time while `Retry-After` speaks delay-seconds, and values past 1e9
/// can only be an epoch. Epochs become the delta to now (saturating).
fn from_epoch_or_delay(value: u64) -> u64 {
    if value >= 1_000_000_000 {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        value.saturating_sub(now)
    } else {
        value
    }
}

/// Delta in seconds to an IMF-fixdate instant (`Sun, 06 Nov 1994 08:49:37
/// GMT` — the shape gateways actually send). Past instants yield `Some(0)`.
fn http_date_delta_secs(raw: &str) -> Option<u64> {
    let epoch = imf_fixdate_epoch(raw)?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    Some(epoch.saturating_sub(now))
}

/// Unix seconds for an IMF-fixdate, or `None` for anything else.
fn imf_fixdate_epoch(raw: &str) -> Option<u64> {
    let rest = raw.strip_suffix("GMT")?.trim_end();
    let (_, rest) = rest.split_once(',')?;
    let mut parts = rest.split_whitespace();
    let day: i64 = parts.next()?.parse().ok()?;
    let month: i64 = match parts.next()? {
        "Jan" => 1,
        "Feb" => 2,
        "Mar" => 3,
        "Apr" => 4,
        "May" => 5,
        "Jun" => 6,
        "Jul" => 7,
        "Aug" => 8,
        "Sep" => 9,
        "Oct" => 10,
        "Nov" => 11,
        "Dec" => 12,
        _ => return None,
    };
    let year: i64 = parts.next()?.parse().ok()?;
    let mut clock = parts.next()?.split(':');
    let (hh, mm, ss) = (
        clock.next()?.parse::<i64>().ok()?,
        clock.next()?.parse::<i64>().ok()?,
        clock.next()?.parse::<i64>().ok()?,
    );
    if clock.next().is_some() || parts.next().is_some() {
        return None;
    }
    if !(1..=31).contains(&day)
        || year < 1970
        || !(0..24).contains(&hh)
        || !(0..60).contains(&mm)
        || !(0..61).contains(&ss)
    {
        return None;
    }
    // days_from_civil (Hinnant): days since 1970-01-01 for a civil date.
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    let days = u64::try_from(days).ok()?;
    days.checked_mul(86_400)?
        .checked_add((hh * 3600 + mm * 60 + ss) as u64)
}

/// Decide what a classified 429 does.
///
/// - [`LimitSource::UpstreamSharedPool`] → [`RateRoute::Failover`], always:
///   a dry upstream pool is not our lane's congestion, and these bodies
///   usually carry no reset hint anyway, so waiting would stall a run for
///   nothing. The caller tries the next lane / fallback model instead and
///   must **not** feed this into the scheduler gate (that would block the
///   very failover it is about to attempt on the same endpoint).
/// - Anything else → [`RateRoute::Hold`] for `min(reset, cap)`: the FreeTier
///   branch rides the existing scheduler/AIMD path (`note_rate_limited` +
///   `wait_retry_gate`).
///
/// `retry_after` is the header default (1 s when the header is absent) and
/// applies when `reset_after_secs` is `None`.
pub fn route_for(
    source: LimitSource,
    reset_after_secs: Option<u64>,
    retry_after: u64,
) -> RateRoute {
    if source.wants_failover() {
        return RateRoute::Failover;
    }
    RateRoute::Hold {
        wait_secs: capped_wait(reset_after_secs.unwrap_or(retry_after)),
    }
}

/// One hold step never waits past the scheduler ceiling: `min(reset, cap)`.
///
/// A provider reset beyond 60 s is honored only up to the ceiling — a min,
/// not a hard cut: the remaining tail is absorbed by the retry budget and
/// the AIMD/dispatch stagger, so a single 429 can neither stall a run for
/// minutes nor spin hot against a quota that has not reset yet.
pub fn capped_wait(reset_secs: u64) -> u64 {
    reset_secs.min(super::rate_limit::SCHEDULER_HOLD_MAX_SECS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::header::{HeaderMap, HeaderValue, RETRY_AFTER};

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (k, v) in pairs {
            map.insert(
                k.parse::<reqwest::header::HeaderName>()
                    .expect("valid header name"),
                HeaderValue::from_str(v).expect("valid header value"),
            );
        }
        map
    }

    const FREE_TIER_BODY: &str = r#"{"error":{"message":"Rate limit exceeded","metadata":{"limit_source":"openrouter_free_tier_per_minute"}}}"#;
    const UPSTREAM_BODY: &str = r#"{"error":{"message":"Upstream error","metadata":{"limit_source":"upstream_provider_shared_pool"}}}"#;

    #[test]
    fn limit_source_parses_openrouter_free_tier_marker() {
        assert_eq!(
            parse_limit_source(FREE_TIER_BODY),
            LimitSource::FreeTierPerMinute
        );
        // Case-insensitive, and visible through the raw-text fallback too.
        assert_eq!(
            parse_limit_source("OPENROUTER_FREE_TIER_PER_MINUTE quota hit"),
            LimitSource::FreeTierPerMinute
        );
        assert_eq!(
            LimitSource::FreeTierPerMinute.as_str(),
            "openrouter_free_tier_per_minute"
        );
        assert!(!LimitSource::FreeTierPerMinute.wants_failover());
    }

    #[test]
    fn limit_source_parses_upstream_shared_pool_marker() {
        assert_eq!(
            parse_limit_source(UPSTREAM_BODY),
            LimitSource::UpstreamSharedPool
        );
        assert_eq!(
            parse_limit_source(UPSTREAM_BODY.to_ascii_uppercase().as_str()),
            LimitSource::UpstreamSharedPool
        );
        assert_eq!(
            LimitSource::UpstreamSharedPool.as_str(),
            "upstream_provider_shared_pool"
        );
        assert!(LimitSource::UpstreamSharedPool.wants_failover());
    }

    #[test]
    fn limit_source_unknown_for_plain_bodies() {
        for body in [
            "",
            "slow down",
            r#"{"error":{"message":"slow down"}}"#,
            r#"{"error":{"metadata":{"limit_source":"something_new"}}}"#,
        ] {
            assert_eq!(parse_limit_source(body), LimitSource::Unknown, "{body:?}");
        }
        assert_eq!(LimitSource::Unknown.as_str(), "unknown");
        assert!(!LimitSource::Unknown.wants_failover());
    }

    #[test]
    fn parse_429_returns_source_and_reset_from_one_parse() {
        let body =
            r#"{"error":{"metadata":{"limit_source":"upstream_provider_shared_pool","reset":42}}}"#;
        assert_eq!(
            parse_429(&HeaderMap::new(), body),
            (LimitSource::UpstreamSharedPool, Some(42))
        );
        // Header hint still wins over the body, source still from the body.
        let map = headers(&[("retry-after", "5")]);
        assert_eq!(
            parse_429(&map, FREE_TIER_BODY),
            (LimitSource::FreeTierPerMinute, Some(5))
        );
        // Non-JSON body: substring classification, no reset.
        assert_eq!(
            parse_429(&HeaderMap::new(), "UPSTREAM_PROVIDER_SHARED_POOL dry"),
            (LimitSource::UpstreamSharedPool, None)
        );
    }

    #[test]
    fn rate_source_reset_reads_retry_after_secs() {
        let mut map = HeaderMap::new();
        map.insert(RETRY_AFTER, HeaderValue::from_static("7"));
        assert_eq!(parse_reset(&map, "{}"), Some(7));
        // Whitespace-tolerant, float-tolerant.
        let map = headers(&[("retry-after", "  3.9 ")]);
        assert_eq!(parse_reset(&map, "{}"), Some(3));
        // No hint anywhere: the upstream failover case.
        assert_eq!(parse_reset(&HeaderMap::new(), UPSTREAM_BODY), None);
    }

    #[test]
    fn rate_source_reset_reads_ratelimit_reset_epoch_and_dates() {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock works")
            .as_secs();
        // Unix epoch ~2 min out: delta, not the raw epoch.
        let map = headers(&[("x-ratelimit-reset", &(now + 120).to_string())]);
        let delta = parse_reset(&map, "{}").expect("epoch parses");
        assert!((115..=120).contains(&delta), "delta was {delta}");
        // Small value: delay-seconds, passed through.
        let map = headers(&[("x-rate-limit-reset", "9")]);
        assert_eq!(parse_reset(&map, "{}"), Some(9));
        // Far-future HTTP-date: a large but finite delta.
        let map = headers(&[("retry-after", "Fri, 01 Jan 2038 00:00:00 GMT")]);
        let delta = parse_reset(&map, "{}").expect("http-date parses");
        assert!(delta > 1_000_000, "delta was {delta}");
        // Long-past HTTP-date: zero, not None.
        let map = headers(&[("retry-after", "Sun, 06 Nov 1994 08:49:37 GMT")]);
        assert_eq!(parse_reset(&map, "{}"), Some(0));
        // Garbage is not a hint.
        let map = headers(&[("retry-after", "soon")]);
        assert_eq!(parse_reset(&map, "{}"), None);
        // Body fallback when headers are silent.
        assert_eq!(
            parse_reset(&HeaderMap::new(), r#"{"error":{"retry_after":4}}"#),
            Some(4)
        );
    }

    #[test]
    fn rate_source_routes_free_tier_to_capped_backoff() {
        // Reset beyond the ceiling: min, not a hard cut — one step waits 60 s
        // and the retry budget absorbs the tail.
        assert_eq!(
            route_for(LimitSource::FreeTierPerMinute, Some(3600), 1),
            RateRoute::Hold { wait_secs: 60 }
        );
        assert_eq!(
            route_for(LimitSource::FreeTierPerMinute, Some(12), 1),
            RateRoute::Hold { wait_secs: 12 }
        );
        // No reset: the header default still backs off.
        assert_eq!(
            route_for(LimitSource::FreeTierPerMinute, None, 1),
            RateRoute::Hold { wait_secs: 1 }
        );
        assert_eq!(
            route_for(LimitSource::Unknown, Some(5), 1),
            RateRoute::Hold { wait_secs: 5 }
        );
        assert_eq!(capped_wait(3600), 60);
        assert_eq!(capped_wait(12), 12);
    }

    #[test]
    fn fallback_route_for_upstream_never_blocks() {
        // Even with a reset hint present, the upstream pool fails over: the
        // wait would stall the run without moving the upstream quota.
        for reset in [None, Some(0), Some(30), Some(3600)] {
            assert_eq!(
                route_for(LimitSource::UpstreamSharedPool, reset, 1),
                RateRoute::Failover,
                "reset={reset:?}"
            );
        }
    }

    #[test]
    fn unknown_without_source_holds_with_retry_after() {
        // No marker and no reset: preserve the legacy hold so an
        // unclassified 429 still backs off instead of spinning.
        assert_eq!(
            route_for(LimitSource::Unknown, None, 2),
            RateRoute::Hold { wait_secs: 2 }
        );
    }
}
