//! LLM client wire tests: SSE parsing, tier stamping, error envelopes, and
//! retry policy (split from `tests`; behavior unchanged).

use std::sync::atomic::Ordering;

use super::super::tests::{body_json, client_with_tier};
use super::super::*;

#[test]
fn sse_line_appends_content_and_final_usage() {
    let mut seen = String::new();
    let mut reasoning = String::new();
    let mut on_delta = |delta: StreamDelta| match delta {
        StreamDelta::Content(s) => seen.push_str(s),
        StreamDelta::Reasoning(s) => reasoning.push_str(s),
    };
    let mut stream_resp = StreamResponse::default();

    handle_sse_line(
        br#"data: {"choices":[{"index":0,"delta":{"role":"assistant","reasoning":"hmm "}}]}"#,
        &mut on_delta,
        &mut stream_resp,
    )
    .unwrap();
    handle_sse_line(
        br#"data: {"id":"cmpl_1","model":"test/model","choices":[{"index":0,"delta":{"role":"assistant","content":"abc"},"finish_reason":null}],"usage":null}"#,
        &mut on_delta,
        &mut stream_resp,
    )
    .unwrap();
    handle_sse_line(
        br#"data: {"choices":[],"service_tier":"flex","usage":{"prompt_tokens":1,"completion_tokens":2,"total_tokens":3,"cost":0.004}}"#,
        &mut on_delta,
        &mut stream_resp,
    )
    .unwrap();

    assert_eq!(seen, "abc");
    assert_eq!(reasoning, "hmm ", "reasoning deltas surface separately");
    assert_eq!(
        stream_resp.content, "abc",
        "reasoning is not mixed into content"
    );
    assert_eq!(stream_resp.content, "abc");
    assert_eq!(stream_resp.id.as_deref(), Some("cmpl_1"));
    assert_eq!(stream_resp.model.as_deref(), Some("test/model"));
    assert_eq!(stream_resp.role.as_deref(), Some("assistant"));
    assert_eq!(stream_resp.usage.expect("final usage").total_tokens, 3);

    let resp = stream_resp.into_response();
    assert_eq!(resp.service_tier, Some(crate::llm::ServedTier::Flex));
    assert_eq!(
        resp.usage.expect("usage").served_tier,
        Some(crate::llm::ServedTier::Flex)
    );
}

#[test]
fn sse_stream_accumulates_tool_calls() {
    let mut sink = |_: StreamDelta| {};
    let mut sr = StreamResponse::default();
    let lines: [&[u8]; 4] = [
        br#"data: {"choices":[{"index":0,"delta":{"role":"assistant","tool_calls":[{"index":0,"id":"call_1","function":{"name":"upsert_character","arguments":"{\"jp_"}}]}}]}"#,
        br#"data: {"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"function":{"arguments":"name\":\"yuu\"}"}}]}}]}"#,
        br#"data: {"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]}"#,
        b"data: [DONE]",
    ];
    for l in lines {
        handle_sse_line(l, &mut sink, &mut sr).unwrap();
    }
    let resp = sr.into_response();
    let msg = &resp.choices[0].message;
    let calls = msg.tool_calls.as_ref().expect("tool calls preserved");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].id, "call_1");
    assert_eq!(calls[0].function.name, "upsert_character");
    assert_eq!(calls[0].function.arguments, r#"{"jp_name":"yuu"}"#);
    // A tool-call turn carries no visible text → content is null.
    assert!(msg.content.is_none());
}

#[test]
fn configured_service_tier_is_stamped_onto_requests() {
    let client = client_with_tier(Some(ServiceTier::Flex));
    let json = body_json(&client, &ChatRequest::new("m", vec![]));
    assert_eq!(json["service_tier"], "flex");
}

#[test]
fn caller_service_tier_overrides_config() {
    let client = client_with_tier(Some(ServiceTier::Flex));
    let req = ChatRequest {
        service_tier: Some(ServiceTier::Priority),
        ..ChatRequest::new("m", vec![])
    };
    assert_eq!(body_json(&client, &req)["service_tier"], "priority");
}

#[test]
fn content_policy_block_detected_across_provider_phrasings() {
    for msg in [
        "PROHIBITED_CONTENT",
        "blocked: SAFETY",
        "finish_reason=recitation",
        "request violates our content policy",
        "content_filter triggered",
    ] {
        let err = LlmError::Api {
            status: 0,
            message: msg.to_string(),
        };
        assert!(err.is_content_policy_block(), "should flag: {msg}");
    }
}

#[test]
fn injected_sse_error_is_transient_but_not_a_policy_block() {
    let err = LlmError::Api {
        status: 0,
        message: "JSON error injected into SSE stream".to_string(),
    };
    assert!(err.is_transient_stream_error());
    assert!(!err.is_content_policy_block());
}

/// A truncated SSE line (mid-stream JSON cut by a flaky upstream) must
/// retry like any other stream fault — not die as a deterministic parse
/// error — and must emit nothing the pipeline could double-feed.
#[test]
fn truncated_sse_line_is_a_retryable_stream_error() {
    let mut resp = StreamResponse::default();
    let mut on_delta = |_: StreamDelta<'_>| {};
    let err = handle_sse_line(
        b"data: {\"choices\":[{\"delta\":{\"content\":\"half",
        &mut on_delta,
        &mut resp,
    )
    .expect_err("truncated JSON must fail");
    match &err {
        LlmError::Api { status, .. } => assert_eq!(*status, 0),
        other => panic!("expected Api, got {other:?}"),
    }
    assert!(err.is_transient_stream_error());
    assert!(err.is_retryable());
    assert!(!err.is_content_policy_block());
    assert!(resp.content.is_empty(), "no delta was emitted");
}

/// Transport faults (connection, TLS, body decode, timeout) all share one
/// retryable class: a verbatim replay may clear them.
#[tokio::test]
async fn transport_faults_are_retryable() {
    let io_err = reqwest::Client::new()
        .get("http://127.0.0.1:1/")
        .send()
        .await
        .expect_err("nothing listens on port 1");
    let err = LlmError::Transport(io_err);
    assert!(err.is_retryable());
    assert_eq!(
        RetryPolicy::default().attempts_for(&err),
        RetryPolicy::default().max_attempts
    );
}

/// Jitter desynchronises parallel workers without ever stalling a run.
#[test]
fn retry_jitter_stays_sub_second() {
    for _ in 0..16 {
        assert!(retry_jitter() < Duration::from_millis(250));
    }
}

#[test]
fn policy_block_and_real_http_errors_are_not_transient() {
    // A content-policy block carries status 0 too, but must NOT be replayed
    // verbatim — it routes to the pipeline's de-escalation retry instead.
    assert!(
        !LlmError::Api {
            status: 0,
            message: "PROHIBITED_CONTENT".into(),
        }
        .is_transient_stream_error()
    );
    // A real HTTP fault has a non-zero status.
    assert!(
        !LlmError::Api {
            status: 503,
            message: "service unavailable".into(),
        }
        .is_transient_stream_error()
    );
}

#[test]
fn error_envelope_on_http_200_becomes_api_error() {
    // OpenRouter answers 200 with an error envelope on an upstream failure;
    // the numeric `code` carries through as the Api status.
    let err = parse_error_envelope(r#"{"error":{"message":"Provider returned error","code":502}}"#)
        .expect("envelope should be detected");
    match err {
        LlmError::Api { status, message } => {
            assert_eq!(status, 502);
            assert_eq!(message, "Provider returned error");
        }
        other => panic!("expected Api, got {other:?}"),
    }
}

#[test]
fn error_envelope_carries_content_policy_classification() {
    let err = parse_error_envelope(r#"{"error":{"message":"PROHIBITED_CONTENT"}}"#)
        .expect("envelope should be detected");
    assert!(err.is_content_policy_block());
}

#[test]
fn error_envelope_without_usable_code_is_transient_status_zero() {
    let err = parse_error_envelope(r#"{"error":{"message":"upstream hiccup","code":"foo"}}"#)
        .expect("envelope should be detected");
    assert!(err.is_transient_stream_error());
}

#[test]
fn normal_completion_is_not_an_error_envelope() {
    assert!(
        parse_error_envelope(
            r#"{"choices":[{"index":0,"message":{"role":"assistant","content":"ok"},"finish_reason":"stop"}]}"#,
        )
        .is_none()
    );
    // A literal `error: null` is not an envelope either.
    assert!(parse_error_envelope(r#"{"error":null,"choices":[]}"#).is_none());
}

#[test]
fn transport_and_plain_api_errors_are_not_policy_blocks() {
    assert!(
        !LlmError::Api {
            status: 500,
            message: "internal server error".into(),
        }
        .is_content_policy_block()
    );
    assert!(
        !LlmError::EmptyChoices.is_content_policy_block(),
        "non-Api errors are never policy blocks"
    );
}

#[test]
fn no_service_tier_field_when_unconfigured() {
    let client = client_with_tier(None);
    let json = body_json(&client, &ChatRequest::new("m", vec![]));
    assert!(json.get("service_tier").is_none());
}

#[test]
fn transient_faults_are_retryable() {
    for status in [408, 425, 429, 500, 502, 503, 504, 520, 524, 529] {
        assert!(
            LlmError::Api {
                status,
                message: "x".into(),
            }
            .is_retryable(),
            "status {status} should be retryable"
        );
    }
    assert!(
        LlmError::RateLimited {
            retry_after: 99,
            message: "x".into(),
            limit_source: None,
            reset_after_secs: None,
        }
        .is_retryable()
    );
    assert!(
        LlmError::Api {
            status: 0,
            message: "JSON error injected into SSE stream".into(),
        }
        .is_retryable()
    );
}

#[test]
fn deterministic_faults_are_not_retryable() {
    // 4xx client errors, content-policy blocks, and empty/parse failures
    // will never clear on a verbatim replay.
    for status in [400, 401, 403, 404, 422] {
        assert!(
            !LlmError::Api {
                status,
                message: "x".into(),
            }
            .is_retryable(),
            "status {status} should not be retryable"
        );
    }
    assert!(
        !LlmError::Api {
            status: 0,
            message: "PROHIBITED_CONTENT".into(),
        }
        .is_retryable(),
        "content-policy block must route to the pipeline, not a verbatim replay"
    );
    assert!(!LlmError::EmptyChoices.is_retryable());
    assert!(
        !LlmError::EmptyContent {
            target: "translator",
            finish_reason: "length".into(),
        }
        .is_retryable()
    );
}

/// The two settings have to reach the transport, or dialling them does
/// nothing. Every client is built from an `AppConfig`, so this is the join.
#[test]
fn the_configured_budget_reaches_the_transport() {
    let cfg = AppConfig {
        retry_attempts: 7,
        retry_cooldown_secs: 45,
        ..AppConfig::default()
    };

    let policy = ClientConfig::from_app_config(&cfg, "k".into()).send_policy();
    assert_eq!(policy.max_attempts, 7);
    assert_eq!(policy.backoff(9, None), Duration::from_secs(45));
    assert_eq!(policy.backoff(1, Some(600)), Duration::from_secs(45));
}

/// Cloudflare clears the tier after construction, so the bump has to be read
/// at use time rather than baked into the field.
#[test]
fn clearing_the_tier_drops_the_tier_bump() {
    let cfg = AppConfig {
        service_tier: Some(ServiceTier::Flex),
        ..AppConfig::default()
    };
    assert_eq!(
        ClientConfig::from_app_config(&cfg, "k".into())
            .send_policy()
            .max_attempts,
        // Tracks the sweet-spot default (2) plus the Flex headroom, not a fixed 5.
        cfg.retry_attempts + FLEX_EXTRA_ATTEMPTS
    );
    assert_eq!(
        ClientConfig::for_cloudflare_workers_ai(&cfg, "acct", "t".into())
            .send_policy()
            .max_attempts,
        // Tier cleared at use time: plain retry default, no Flex headroom.
        cfg.retry_attempts
    );
}

/// The retry loop used to be pasted into every transport, so it could only
/// be exercised by standing one up. Driving it directly is the point of
/// moving it onto the policy.
///
/// A bounded retryable fault (HTTP 500 is retried, not held) exhausts the
/// budget through the driver. Pure infrastructure faults (429 and friends)
/// hold per call up to [`MAX_INFRA_HOLDS`] instead, so they cannot be asserted
/// with an always-failing send — see the hold-backoff test below.
#[tokio::test]
async fn the_policy_drives_the_send_and_declines_to_replay_when_told() {
    use std::sync::atomic::AtomicU32;

    let policy = RetryPolicy {
        max_attempts: 3,
        cooldown_cap: Duration::from_secs(20),
    };
    let fault = || LlmError::Api {
        status: 500,
        message: "upstream hiccup".into(),
    };

    let sent = AtomicU32::new(0);
    let out: Result<()> = policy
        .drive(|| {
            Box::pin(async {
                sent.fetch_add(1, Ordering::Relaxed);
                Err(fault())
            })
        })
        .await;
    assert!(out.is_err());
    assert_eq!(
        sent.load(Ordering::Relaxed),
        3,
        "a bounded fault exhausts its budget through the driver"
    );

    // A stream that already handed deltas to its caller cannot be replayed,
    // and the policy asks rather than assuming. Infrastructure holds respect
    // the answer too, so even a hold-classified fault returns at once here.
    let throttled = || LlmError::RateLimited {
        retry_after: 0,
        message: "slow down".into(),
        limit_source: None,
        reset_after_secs: None,
    };
    let sent = AtomicU32::new(0);
    let out: Result<()> = policy
        .drive_while(
            || {
                Box::pin(async {
                    sent.fetch_add(1, Ordering::Relaxed);
                    Err(throttled())
                })
            },
            || false,
        )
        .await;
    assert!(out.is_err());
    assert_eq!(
        sent.load(Ordering::Relaxed),
        1,
        "no replay once output escaped"
    );
}

/// An upstream-shared-pool 429 never holds or burns retry budget at
/// transport level: the lane is dry, so the driver surfaces it after one
/// send and the caller fails over (next lane plus the fallback models).
/// A free-tier 429 keeps the backoff path.
#[tokio::test]
async fn upstream_429_uses_fallback_path_without_holding() {
    use std::sync::atomic::AtomicU32;

    let policy = RetryPolicy {
        max_attempts: 10,
        ..RetryPolicy::default()
    };
    let fault = || {
        LlmError::rate_limited_with_source(60, "pool dry", LimitSource::UpstreamSharedPool, None)
    };
    assert!(fault().is_failover_route());
    assert!(!LlmError::rate_limited(1, "x").is_failover_route());

    let sent = AtomicU32::new(0);
    let out: Result<()> = policy
        .drive_while(
            || {
                Box::pin(async {
                    sent.fetch_add(1, Ordering::Relaxed);
                    Err(fault())
                })
            },
            || true,
        )
        .await;
    assert!(out.is_err());
    assert_eq!(
        sent.load(Ordering::Relaxed),
        1,
        "a failover 429 surfaces after one send: no hold, no retry"
    );
}

#[test]
fn flex_tier_gets_a_deeper_retry_budget() {
    let attempts = |tier| client_with_tier(tier).cfg.send_policy().max_attempts;
    assert_eq!(attempts(Some(ServiceTier::Flex)), 5);
    assert_eq!(attempts(Some(ServiceTier::Priority)), 3);
    assert_eq!(attempts(None), 3);
}

#[test]
fn rate_limits_get_a_deeper_send_budget_than_other_faults() {
    let rate_limited = LlmError::RateLimited {
        retry_after: 1,
        message: "slow down".into(),
        limit_source: None,
        reset_after_secs: None,
    };
    let transport = LlmError::Api {
        status: 503,
        message: "unavailable".into(),
    };
    let at = |n| RetryPolicy {
        max_attempts: n,
        ..RetryPolicy::default()
    };
    assert_eq!(at(3).attempts_for(&rate_limited), 10);
    assert_eq!(at(3).attempts_for(&transport), 3);
    assert_eq!(at(5).attempts_for(&transport), 5);
    // A configured budget deeper than the rate-limit floor is respected.
    assert_eq!(at(15).attempts_for(&rate_limited), 15);
    assert!(rate_limited.is_rate_limited());
    assert!(!transport.is_rate_limited());
}

/// Pure infrastructure faults hold (bounded per call) instead of failing: DNS,
/// timeouts, refused/reset connections and the HTTP statuses that mean "try
/// again later" (408/429/502/503/504/529). Everything else keeps its budget.
/// The hold loop itself is capped by [`MAX_INFRA_HOLDS`] so a 429/503 storm
/// surfaces instead of hanging forever — asserted in
/// `infra_hold_budget_is_bounded_not_infinite` below.
#[test]
fn infrastructure_faults_hold_while_other_faults_keep_a_budget() {
    let api = |status| LlmError::Api {
        status,
        message: "x".into(),
    };
    for status in [408u16, 429, 502, 503, 504, 529] {
        assert!(api(status).is_infra_hold(), "HTTP {status} holds");
    }
    for status in [400u16, 401, 404, 425, 500, 520, 524] {
        assert!(
            !api(status).is_infra_hold(),
            "HTTP {status} keeps its budget"
        );
    }
    assert!(
        LlmError::RateLimited {
            retry_after: 2,
            message: "slow".into(),
            limit_source: None,
            reset_after_secs: None,
        }
        .is_infra_hold()
    );
    assert!(!LlmError::EmptyChoices.is_infra_hold());
    assert!(!LlmError::Canceled.is_infra_hold());
}

/// The network hold waits 5s, doubling to a 60s ceiling, plus sub-second
/// jitter — and a Retry-After hint raises the floor without breaking the
/// ceiling. Pure function, no sleeping, so this asserts the whole curve.
#[test]
fn network_hold_backoff_ramps_five_to_sixty_with_jitter() {
    let within = |failures: u32, hint: Option<u64>, secs: u64| {
        let wait = network_hold_backoff(failures, hint);
        assert!(
            wait >= Duration::from_secs(secs)
                && wait < Duration::from_secs(secs) + retry_jitter() + Duration::from_millis(250),
            "hold {failures} (hint {hint:?}) waits ~{secs}s, got {wait:?}"
        );
    };
    within(1, None, 5);
    within(2, None, 10);
    within(3, None, 20);
    within(4, None, 40);
    within(5, None, 60);
    within(9, None, 60);
    within(1, Some(30), 30);
    within(2, Some(600), 60);
}

#[test]
fn backoff_is_exponential_capped_and_honors_retry_after() {
    let p = RetryPolicy::default();
    // Exponential from 1s, doubling, capped at the configured cooldown.
    assert_eq!(p.backoff(1, None), Duration::from_secs(1));
    assert_eq!(p.backoff(2, None), Duration::from_secs(2));
    assert_eq!(p.backoff(3, None), Duration::from_secs(4));
    assert_eq!(p.backoff(4, None), Duration::from_secs(8));
    assert_eq!(p.backoff(9, None), Duration::from_secs(20));
    // A server hint takes precedence but is still capped.
    assert_eq!(p.backoff(1, Some(3)), Duration::from_secs(3));
    assert_eq!(p.backoff(1, Some(600)), Duration::from_secs(20));
}

/// The cooldown is a setting, so a shorter one has to actually bind — on
/// the exponential ramp and on the provider's own hint alike.
#[test]
fn a_configured_cooldown_caps_both_the_ramp_and_the_hint() {
    let p = RetryPolicy {
        max_attempts: 3,
        cooldown_cap: Duration::from_secs(5),
    };
    assert_eq!(p.backoff(9, None), Duration::from_secs(5));
    assert_eq!(p.backoff(1, Some(600)), Duration::from_secs(5));
    assert_eq!(p.backoff(1, Some(2)), Duration::from_secs(2));
}

/// One attempt means "do not retry", and the loops must honour it.
#[test]
fn a_single_attempt_disables_retrying() {
    let p = RetryPolicy {
        max_attempts: 1,
        ..RetryPolicy::default()
    };
    let transport = LlmError::Api {
        status: 503,
        message: "unavailable".into(),
    };
    assert!(!p.should_retry(&transport, 1));
}

/// A deterministic failure is never worth replaying, however deep the budget.
#[test]
fn a_deterministic_failure_is_not_retried() {
    let p = RetryPolicy {
        max_attempts: 9,
        ..RetryPolicy::default()
    };
    let bad_request = LlmError::Api {
        status: 400,
        message: "malformed".into(),
    };
    assert!(!p.should_retry(&bad_request, 1));
    assert!(!p.should_retry(&LlmError::EmptyChoices, 1));
}

/// M10: the infrastructure-hold loop is bounded, not infinite. A 429/503 storm
/// that outlasts [`MAX_INFRA_HOLDS`] consecutive holds surfaces the error so
/// the pipeline degrades the chunk to `NeedsReview`. The bound decision is a
/// pure function (asserted here); the loop in `drive_while` applies it before
/// every hold sleep.
#[test]
fn infra_hold_budget_is_bounded_not_infinite() {
    use super::super::retry::{MAX_INFRA_HOLDS, keep_holding};
    // Read through a local so the range check is a runtime assertion: a zero
    // budget would fail fast, and anything past ~24 holds stops being a
    // "storm" and starts being an outage (fail the chunk instead).
    let budget = MAX_INFRA_HOLDS;
    assert!(budget > 0, "a zero budget would fail fast");
    assert!(budget <= 24, "budget {budget} holds is generous enough");
    assert!(keep_holding(1), "first hold waits");
    assert!(keep_holding(MAX_INFRA_HOLDS), "budget edge still holds");
    assert!(
        !keep_holding(MAX_INFRA_HOLDS + 1),
        "one past the budget surfaces the fault"
    );
    assert!(!keep_holding(u32::MAX), "saturating input still bounded");
}

/// W11: the long/short quota split derives from the shared hold ceiling —
/// a hint the capped hold loop cannot honour (> `HOLD_MAX_SECS`) is a quota
/// window, anything at or under the ceiling keeps today's hold loop. The
/// parsed reset wins over the header value (same precedence as
/// `route_for`); an upstream-shared-pool 429 never becomes a quota wait
/// (failover instead), and non-429 faults carry no window at all.
#[test]
fn quota_wait_secs_splits_at_the_hold_ceiling() {
    let plain = |retry_after: u64| LlmError::rate_limited(retry_after, "quota");
    assert_eq!(
        plain(HOLD_MAX_SECS).quota_wait_secs(),
        None,
        "ceiling still holds"
    );
    assert_eq!(
        plain(HOLD_MAX_SECS + 1).quota_wait_secs(),
        Some(HOLD_MAX_SECS + 1),
        "one second past the ceiling is a quota window"
    );
    // W1 evidence shape: retry-after ≈ 3.7 h.
    assert_eq!(plain(13_378).quota_wait_secs(), Some(13_378));
    assert_eq!(
        LlmError::rate_limited_with_source(1, "quota", LimitSource::FreeTierPerMinute, Some(7_200))
            .quota_wait_secs(),
        Some(7_200),
        "parsed reset wins over the header default"
    );
    assert_eq!(
        LlmError::rate_limited_with_source(7_200, "quota", LimitSource::Unknown, Some(30))
            .quota_wait_secs(),
        None,
        "a short parsed reset keeps the hold loop even with a long header"
    );
    assert_eq!(
        LlmError::rate_limited_with_source(
            13_378,
            "pool dry",
            LimitSource::UpstreamSharedPool,
            Some(13_378),
        )
        .quota_wait_secs(),
        None,
        "upstream pool fails over, never parks"
    );
    assert_eq!(
        LlmError::Api {
            status: 503,
            message: "down".into()
        }
        .quota_wait_secs(),
        None
    );
}

/// W11: a long quota 429 surfaces after exactly one send — no capped-hold
/// polling inside the caller's permit. The pool worker parks permit-free
/// for the stated window instead (see `quota_park_plan`).
#[tokio::test]
async fn long_quota_429_surfaces_without_polling_inside_the_permit() {
    use std::sync::atomic::AtomicU32;

    let policy = RetryPolicy::default();
    let fault = || {
        LlmError::rate_limited_with_source(
            13_378,
            "plan quota exhausted",
            LimitSource::FreeTierPerMinute,
            Some(13_378),
        )
    };
    assert_eq!(fault().quota_wait_secs(), Some(13_378));

    let sent = AtomicU32::new(0);
    let started = std::time::Instant::now();
    let out: Result<()> = policy
        .drive(|| {
            Box::pin(async {
                sent.fetch_add(1, Ordering::Relaxed);
                Err(fault())
            })
        })
        .await;
    let err = out.expect_err("long quota surfaces to the parking caller");
    assert!(err.is_rate_limited());
    assert_eq!(
        sent.load(Ordering::Relaxed),
        1,
        "exactly one send: no 60s poll loop inside the permit"
    );
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "surfacing is immediate, not a hold step: {:?}",
        started.elapsed()
    );
}

/// W11 converse: a short 429 keeps today's behaviour — the bounded infra
/// hold waits, then the replay goes out and can succeed. (One real 5 s
/// hold-floor sleep is the price of driving the loop for real.)
#[tokio::test]
async fn short_429_still_holds_then_replays() {
    use std::sync::atomic::AtomicU32;

    let policy = RetryPolicy::default();
    let sent = AtomicU32::new(0);
    let out = policy
        .drive(|| {
            let n = sent.fetch_add(1, Ordering::Relaxed);
            Box::pin(async move {
                if n == 0 {
                    Err(LlmError::rate_limited(1, "slow down"))
                } else {
                    Ok("done")
                }
            })
        })
        .await;
    assert_eq!(out.expect("short 429 holds then replays"), "done");
    assert_eq!(
        sent.load(Ordering::Relaxed),
        2,
        "hold replayed exactly once"
    );
}

/// W11: the park budget is bounded like the hold budget — one full
/// provider window per chunk, then the existing abort path takes over.
#[test]
fn quota_park_budget_is_bounded() {
    use super::super::retry::MAX_QUOTA_PARKS;
    assert_eq!(MAX_QUOTA_PARKS, 1, "one stated window per chunk");
    assert_eq!(MAX_QUOTA_PARKS, crate::llm::client::MAX_QUOTA_PARKS);
}
