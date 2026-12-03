//! LLM client unit tests (moved verbatim from `client.rs`; behavior unchanged).

use super::*;
use crate::model::{AgentModel, Provider};

#[test]
fn for_endpoint_overrides_base_url_and_keeps_config() {
    let cfg = AppConfig::default();
    let cc = ClientConfig::for_endpoint(&cfg, TOKENROUTER_BASE_URL, "k".into());
    assert_eq!(cc.base_url, TOKENROUTER_BASE_URL);
    assert_eq!(cc.api_key, "k");
    assert_eq!(cc.service_tier, cfg.service_tier);
    assert_eq!(cc.referer, cfg.referer);
}

#[test]
fn opencodego_points_at_the_zen_go_endpoint_with_its_key() {
    let cfg = AppConfig {
        opencode_api_key: Some("zen-key".into()),
        ..AppConfig::default()
    };
    let key = crate::config::resolve_opencode_key(&cfg).expect("saved key");
    let cc = ClientConfig::for_endpoint(&cfg, OPENCODEGO_BASE_URL, key);
    assert_eq!(cc.base_url, "https://opencode.ai/zen/go/v1");
    assert_eq!(cc.api_key, "zen-key");
    let via_serde: Provider = serde_json::from_str(r#""opencode-go""#).unwrap();
    assert_eq!(via_serde, Provider::OpenCodeGo);
}

/// Live smoke test: resolves the real OpenCodeGo key without any
/// environment variable (real `~/.config/honya/config.json`, then the real
/// `~/.config/honya/opencode.key`) and lists models through the Zen Go
/// gateway. Opt-in via `cargo test -- --ignored`. The key is only ever
/// read — never written into a tracked file.
#[tokio::test]
#[ignore = "needs a real OpenCodeGo key in ~/.config/honya/config.json or opencode.key"]
async fn live_opencodego_lists_models_without_env_var() {
    let Some(key) = crate::config::live_opencode_key() else {
        eprintln!("skipping: no OpenCodeGo key in env, config.json or opencode.key");
        return;
    };
    let resp = reqwest::Client::new()
        .get(format!("{OPENCODEGO_BASE_URL}/models"))
        .bearer_auth(key)
        .header(OPENCODE_SESSION_HEADER, super::opencode_session_id("live-smoke"))
        .send()
        .await
        .expect("zen go /models reachable");
    assert!(
        resp.status().is_success(),
        "zen go /models rejected the stored key: {}",
        resp.status()
    );
}

/// Truncated chunked bodies must surface status, headers and the raw
/// bytes received — not a bare "error decoding response body".
#[tokio::test]
async fn truncated_chunked_body_reports_status_headers_and_raw_bytes() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        use tokio::io::AsyncWriteExt as _;
        let head = concat!(
            "HTTP/1.1 200 OK\r\n",
            "content-type: text/event-stream\r\n",
            "x-test-marker: wire-debug\r\n",
            "transfer-encoding: chunked\r\n",
            "\r\n",
            "7\r\n",
            "{\"err\":",
            "\r\n",
        );
        sock.write_all(head.as_bytes()).await.unwrap();
        // Vanish mid-chunk: no terminating chunk, connection just dies.
    });
    let cfg = AppConfig::default();
    let cc = ClientConfig::for_endpoint(&cfg, format!("http://{addr}"), "k".into());
    let client = OpenRouterClient::new(cc).unwrap();
    let req = ChatRequest::new("m", vec![crate::llm::Message::user("hi")]);
    let err = client.send_once(&req).await.expect_err("body is truncated");
    let msg = err.to_string();
    assert!(
        matches!(err, LlmError::BodyDecode { status: 200, .. }),
        "expected BodyDecode, got: {msg}"
    );
    assert!(msg.contains("x-test-marker"), "headers missing: {msg}");
    assert!(msg.contains("{\"err\":"), "raw bytes missing: {msg}");
}

/// Wire diagnosis against the user's configured OpenCodeGo models: one
/// plain completion plus one streamed completion, so `~/.config/honya
/// /debug.log` captures the full request/head/body sequence for the
/// failing translator path. Opt-in via `cargo test -- --ignored`.
#[tokio::test]
#[ignore = "hits the live Zen Go gateway with the stored key"]
async fn live_opencodego_wire_diagnosis() {
    let Some(key) = crate::config::live_opencode_key() else {
        eprintln!("skipping: no OpenCodeGo key in env, config.json or opencode.key");
        return;
    };
    let cfg = AppConfig::default();
    let cc = ClientConfig::for_endpoint(&cfg, OPENCODEGO_BASE_URL, key);
    let client = OpenRouterClient::new(cc).unwrap();
    for model in ["iceman-contributor-free", "muse-spark-1.2-contributor"] {
        let req = ChatRequest::new(model, vec![crate::llm::Message::user("Reply with: ok")]);
        match client.chat(&req).await {
            Ok(resp) => eprintln!("DIAG chat {model}: ok, choices={}", resp.choices.len()),
            Err(e) => eprintln!("DIAG chat {model}: ERR {e}"),
        }
        let req = ChatRequest::new(model, vec![crate::llm::Message::user("Reply with: ok")]);
        let mut deltas = 0u32;
        let mut sink = |_d: crate::llm::StreamDelta| {
            deltas += 1;
        };
        match client.chat_stream(&req, &mut sink).await {
            Ok(_) => eprintln!("DIAG stream {model}: ok, deltas={deltas}"),
            Err(e) => eprintln!("DIAG stream {model}: ERR {e}"),
        }
    }
}

/// Heavy wire diagnosis (temporary): translator-shaped load — a ~40 KiB
/// user message with temperature 0.3, streamed — to reproduce the
/// `error decoding response body` seen on real chapters. Opt-in via
/// `cargo test -- --ignored`.
#[tokio::test]
#[ignore = "hits the live Zen Go gateway with a chapter-sized payload"]
async fn live_opencodego_wire_diagnosis_heavy() {
    let Some(key) = crate::config::live_opencode_key() else {
        eprintln!("skipping: no OpenCodeGo key in env, config.json or opencode.key");
        return;
    };
    let cfg = AppConfig::default();
    let cc = ClientConfig::for_endpoint(&cfg, OPENCODEGO_BASE_URL, key);
    eprintln!("DIAG policy max_attempts={} timeout={:?}", cc.retry.max_attempts, cc.timeout);
    let client = OpenRouterClient::new(cc).unwrap();
    let para = "Der alte Seebär stand am Bug und blickte über das graue Meer, während die Möwen kreischten und das Tauwerk in der steifen Brise sang. ";
    let big = para.repeat(700);
    eprintln!("DIAG heavy payload bytes={}", big.len());
    let mut req = ChatRequest::new(
        "iceman-contributor-free",
        vec![
            crate::llm::Message::system("Du bist ein Übersetzer. Übersetze den Nutztext ins Englische, absatzweise, ohne Kommentare."),
            crate::llm::Message::user(big),
        ],
    );
    req.temperature = Some(0.3);
    let mut deltas = 0u32;
    let mut bytes = 0usize;
    let mut sink = |d: crate::llm::StreamDelta| {
        deltas += 1;
        if let crate::llm::StreamDelta::Content(t) = d {
            bytes += t.len();
        }
    };
    match client.chat_stream(&req, &mut sink).await {
        Ok(_) => eprintln!("DIAG heavy stream: ok, deltas={deltas}, text_bytes={bytes}"),
        Err(e) => {
            let pol = client.cfg.send_policy();
            eprintln!(
                "DIAG heavy stream: ERR {e} retryable={} should_retry={} max={} deltas={deltas}",
                e.is_retryable(),
                pol.should_retry(&e, 1),
                pol.max_attempts
            );
        }
    }
}

/// A truncated SSE stream must be replayed while no delta escaped: the
/// mock drops every connection mid-chunk, so the attempt count equals
/// the number of TCP connections the server sees.
#[tokio::test]
async fn truncated_stream_is_replayed_up_to_the_attempt_budget() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::AsyncWriteExt as _;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let connections = Arc::new(AtomicUsize::new(0));
    let seen = connections.clone();
    tokio::spawn(async move {
        for _ in 0..8 {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            seen.fetch_add(1, Ordering::SeqCst);
            let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n";
            sock.write_all(head.as_bytes()).await.unwrap();
            sock.write_all(b"7\r\ndata: {\"choices\":[}\r\n").await.unwrap();
            // Vanish mid-chunk: no terminating chunk, connection just dies.
        }
    });
    let cfg = AppConfig {
        retry_attempts: 3,
        ..AppConfig::default()
    };
    let cc = ClientConfig::for_endpoint(&cfg, format!("http://{addr}"), "k".into());
    let client = OpenRouterClient::new(cc).unwrap();
    let req = ChatRequest::new("m", vec![crate::llm::Message::user("hi")]);
    let mut sink = |_d: crate::llm::StreamDelta| {};
    let err = client
        .chat_stream(&req, &mut sink)
        .await
        .expect_err("every attempt is truncated");
    assert!(
        matches!(err, LlmError::BodyDecode { .. }),
        "expected BodyDecode, got: {err}"
    );
    assert_eq!(
        connections.load(Ordering::SeqCst),
        3,
        "truncated streams must be replayed up to the attempt budget"
    );
}

/// A client-side timeout firing mid-body must be replayed like any other truncated stream.
#[tokio::test]
async fn stream_idle_stall_is_replayed() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::AsyncWriteExt as _;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let connections = Arc::new(AtomicUsize::new(0));
    let seen = connections.clone();
    tokio::spawn(async move {
        for _ in 0..8 {
            let Ok((sock, _)) = listener.accept().await else { break; };
            let seen = seen.clone();
            tokio::spawn(async move {
                let mut sock = sock;
            seen.fetch_add(1, Ordering::SeqCst);
            let head = "HTTP/1.1 200 OK
content-type: text/event-stream
transfer-encoding: chunked

";
            if sock.write_all(head.as_bytes()).await.is_err() { return; }
                tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            });
        }
    });
    let cfg = AppConfig {
        retry_attempts: 3,
        ..AppConfig::default()
    };
    let mut cc = ClientConfig::for_endpoint(&cfg, format!("http://{addr}"), "k".into());
    cc.stream_idle = std::time::Duration::from_secs(2);
    let client = OpenRouterClient::new(cc).unwrap();
    let req = ChatRequest::new("m", vec![crate::llm::Message::user("hi")]);
    let mut sink = |_d: crate::llm::StreamDelta| {};
    let err = client.chat_stream(&req, &mut sink).await.expect_err("idle stream must stall");
    assert!(err.is_retryable(), "stall must stay retryable, got: {err}");
    assert!(matches!(err, LlmError::StreamStall { total_bytes: 0, .. }), "stall shape, got: {err}");
    assert_eq!(connections.load(Ordering::SeqCst), 3, "stall must be replayed, got: {err}");
}

#[tokio::test]
async fn slow_steady_stream_is_not_a_stall() {
    use tokio::io::AsyncWriteExt as _;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let Ok((mut sock, _)) = listener.accept().await else { return; };
        sock.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n").await.unwrap();
        for i in 0..4u8 {
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            let payload = format!("data: {{\"c\":{i}}}\n\n");
            let chunk = format!("{:x}\r\n{}\r\n", payload.len(), payload);
            if sock.write_all(chunk.as_bytes()).await.is_err() { return; }
        }
        let _ = sock.write_all(b"0\r\n\r\n").await;
    });
    let cfg = AppConfig::default();
    let mut cc = ClientConfig::for_endpoint(&cfg, format!("http://{addr}"), "k".into());
    cc.stream_idle = std::time::Duration::from_secs(10);
    let client = OpenRouterClient::new(cc).unwrap();
    let req = ChatRequest::new("m", vec![crate::llm::Message::user("hi")]);
    let mut sink = |_d: crate::llm::StreamDelta| {};
    let resp = client.chat_stream(&req, &mut sink).await;
    assert!(resp.is_ok(), "steady stream must pass, got: {:?}", resp.err());
}

fn valid_session_id(id: &str) -> bool {
    id.len() == 36
        && id.starts_with("ses_")
        && id[4..]
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

#[test]
fn opencodego_config_carries_a_stable_wellformed_session_id() {
    let cfg = AppConfig::default();
    let a = ClientConfig::for_endpoint(&cfg, OPENCODEGO_BASE_URL, "k".into());
    let b = ClientConfig::for_endpoint(&cfg, OPENCODEGO_BASE_URL, "k".into());
    let (Some(id_a), Some(id_b)) = (a.opencode_session.clone(), b.opencode_session.clone())
    else {
        panic!("opencode.ai endpoint must carry a session id");
    };
    assert!(valid_session_id(&id_a), "malformed session id: {id_a}");
    assert_eq!(id_a, id_b, "session id must be stable across requests");
}

#[test]
fn opencodego_requests_send_the_session_header_others_do_not() {
    let cfg = AppConfig::default();
    let req = ChatRequest::new("m", vec![]);
    for url in [OPENROUTER_BASE_URL, TOKENROUTER_BASE_URL] {
        let cc = ClientConfig::for_endpoint(&cfg, url, "k".into());
        assert!(
            cc.opencode_session.is_none(),
            "{url} must not get a session"
        );
        let client = OpenRouterClient::new(cc).unwrap();
        let built = client.request_builder(&client.http, &req).build().unwrap();
        assert!(
            built.headers().get(OPENCODE_SESSION_HEADER).is_none(),
            "{url} must not send {OPENCODE_SESSION_HEADER}"
        );
    }
    let cloudflare = ClientConfig::for_cloudflare_workers_ai(&cfg, "acct", "tok".into());
    assert!(cloudflare.opencode_session.is_none());

    let cc = ClientConfig::for_endpoint(&cfg, OPENCODEGO_BASE_URL, "k".into());
    let session = cc.opencode_session.clone().expect("session id");
    let client = OpenRouterClient::new(cc).unwrap();
    let built = client.request_builder(&client.http, &req).build().unwrap();
    assert_eq!(
        built.headers().get(OPENCODE_SESSION_HEADER).unwrap(),
        &session,
        "OpenCodeGo must send {OPENCODE_SESSION_HEADER}"
    );
}

#[test]
fn client_set_routes_opencodego_like_other_chat_providers() {
    let mock: Arc<dyn LlmClient> = Arc::new(crate::llm::mock::MockClient::default());
    let set = ClientSet::default().with_provider(Provider::OpenCodeGo, mock);
    assert!(set.for_provider(Provider::OpenCodeGo).is_some());
    assert!(set.for_provider(Provider::OpenRouter).is_none());
    let agent = AgentModel::new(Provider::OpenCodeGo, "m", None);
    assert!(set.for_agent(&agent).is_some());
}

#[test]
fn cloudflare_config_uses_account_scoped_endpoint_without_service_tier() {
    let cfg = AppConfig {
        service_tier: Some(ServiceTier::Flex),
        ..AppConfig::default()
    };
    let cc = ClientConfig::for_cloudflare_workers_ai(&cfg, " acct ", "tok".into());
    assert_eq!(
        cc.base_url,
        "https://api.cloudflare.com/client/v4/accounts/acct/ai/v1"
    );
    assert_eq!(cc.api_key, "tok");
    assert_eq!(cc.service_tier, None);
}

#[test]
fn client_set_routes_by_provider() {
    let mock: Arc<dyn LlmClient> = Arc::new(crate::llm::mock::MockClient::default());
    let set = ClientSet::default().with_provider(Provider::Tokenrouter, mock);
    assert!(set.for_provider(Provider::Tokenrouter).is_some());
    assert!(set.for_provider(Provider::OpenRouter).is_none());
    assert!(
        set.for_provider(Provider::Codex).is_none(),
        "Codex unwired in phase 1"
    );
    assert!(!set.is_empty());
    // for_agent dispatches on the agent's configured provider.
    let agent = AgentModel::new(Provider::Tokenrouter, "m", None);
    assert!(set.for_agent(&agent).is_some());
    assert!(set.for_agent(&AgentModel::openrouter("m")).is_none());
    assert!(ClientSet::default().is_empty());
}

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

fn client_with_tier(service_tier: Option<ServiceTier>) -> OpenRouterClient {
    OpenRouterClient::new(ClientConfig {
        base_url: "https://example.test/api/v1".into(),
        api_key: "k".into(),
        referer: None,
        title: None,
        opencode_session: None,
        service_tier,
        timeout: Duration::from_secs(1),
        stream_idle: Duration::from_secs(60),
        first_token: Duration::from_secs(35),
        retry: RetryPolicy::default(),
    })
    .unwrap()
}

fn body_json(client: &OpenRouterClient, req: &ChatRequest) -> serde_json::Value {
    let built = client.request_builder(&client.http, req).build().unwrap();
    let bytes = built.body().unwrap().as_bytes().unwrap();
    serde_json::from_slice(bytes).unwrap()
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
    let err =
        parse_error_envelope(r#"{"error":{"message":"Provider returned error","code":502}}"#)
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
/// hold indefinitely instead, so they cannot be asserted with an
/// always-failing send — see the hold-backoff test below.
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

/// Pure infrastructure faults hold instead of failing: DNS, timeouts,
/// refused/reset connections and the HTTP statuses that mean "try again
/// later" (408/429/502/503/504/529). Everything else keeps its budget.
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
            wait >= Duration::from_secs(secs) && wait < Duration::from_secs(secs) + retry_jitter() + Duration::from_millis(250),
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

/// Local HTTP mock for the zero-thinking wire tests: records each request
/// body and answers the i-th request with `respond(i)`. `Connection: close`
/// keeps framing to one request per connection; replies are immediate, so
/// no test waits on a sleep.
async fn mock_wire_server(
    respond: impl Fn(usize) -> (u16, &'static str, String) + Send + Sync + 'static,
    max_hits: usize,
) -> (String, Arc<std::sync::Mutex<Vec<String>>>) {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    fn head_end(buf: &[u8]) -> Option<usize> {
        buf.windows(4)
            .position(|w| w == b"\r\n\r\n")
            .map(|p| p + 4)
    }
    fn content_len(head: &str) -> usize {
        head.lines()
            .find_map(|l| {
                let (k, v) = l.split_once(':')?;
                k.trim()
                    .eq_ignore_ascii_case("content-length")
                    .then(|| v.trim().parse().unwrap_or(0))
            })
            .unwrap_or(0)
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let bodies = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let seen = bodies.clone();
    tokio::spawn(async move {
        for index in 0..max_hits {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            let mut buf = Vec::new();
            let mut tmp = [0u8; 4096];
            let body = loop {
                match sock.read(&mut tmp).await {
                    Ok(0) => break String::new(),
                    Ok(n) => {
                        buf.extend_from_slice(&tmp[..n]);
                        if let Some(end) = head_end(&buf) {
                            let head = String::from_utf8_lossy(&buf[..end]).into_owned();
                            let want = content_len(&head);
                            while buf.len() < end + want {
                                match sock.read(&mut tmp).await {
                                    Ok(0) | Err(_) => break,
                                    Ok(m) => buf.extend_from_slice(&tmp[..m]),
                                }
                            }
                            let take = (end + want).min(buf.len());
                            break String::from_utf8_lossy(&buf[end..take]).into_owned();
                        }
                    }
                    Err(_) => break String::new(),
                }
            };
            seen.lock().unwrap().push(body);
            let (status, ctype, payload) = respond(index);
            let reason = if status == 200 { "OK" } else { "Bad Request" };
            let head = format!(
                "HTTP/1.1 {status} {reason}\r\ncontent-type: {ctype}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                payload.len()
            );
            let _ = sock.write_all(head.as_bytes()).await;
            let _ = sock.write_all(payload.as_bytes()).await;
        }
    });
    (url, bodies)
}

/// Client pointed at the mock with a single attempt (the 400 fallback is
/// inside `send_once`, not the outer policy) and short timeouts.
fn mock_wire_client(base_url: String) -> OpenRouterClient {
    let cfg = AppConfig::default();
    let mut cc = ClientConfig::for_endpoint(&cfg, base_url, "k".into());
    cc.timeout = Duration::from_secs(5);
    cc.stream_idle = Duration::from_secs(5);
    cc.retry = RetryPolicy {
        max_attempts: 1,
        ..RetryPolicy::default()
    };
    OpenRouterClient::new(cc).unwrap()
}

fn mock_ok_completion() -> String {
    r#"{"id":"t","choices":[{"index":0,"message":{"role":"assistant","content":"ok"},"finish_reason":"stop"}]}"#
        .to_string()
}

/// Effort `None` sends no reasoning fields at all: gateways that only
/// accept `"low"|"medium"|"high"` (or nothing) reject explicit `"none"`.
#[tokio::test]
async fn off_effort_omits_reasoning_fields() {
    let ok = mock_ok_completion();
    let (url, bodies) =
        mock_wire_server(move |_| (200, "application/json", ok.clone()), 1).await;
    let client = mock_wire_client(url);
    let req = ChatRequest::new("m", vec![crate::llm::Message::user("hi")]);
    client.chat(&req).await.expect("mock 200");
    let bodies = bodies.lock().unwrap();
    assert_eq!(bodies.len(), 1, "one request expected");
    let v: serde_json::Value = serde_json::from_str(&bodies[0]).unwrap();
    let obj = v.as_object().expect("payload is an object");
    for key in ["reasoning_effort", "reasoning", "enable_thinking"] {
        assert!(!obj.contains_key(key), "payload must omit {key}: {v}");
    }
}

/// Any HTTP 400 retries exactly once with the strict minimal payload:
/// only `model`/`messages`/`stream`/`max_tokens` may appear, so whatever
/// field the endpoint rejected is gone for sure.
#[tokio::test]
async fn any_400_retries_once_with_minimal_payload() {
    let ok = mock_ok_completion();
    let (url, bodies) = mock_wire_server(
        move |i| {
            if i == 0 {
                (
                    400,
                    "application/json",
                    r#"{"error":{"message":"reasoning_effort unsupported"}}"#.to_string(),
                )
            } else {
                (200, "application/json", ok.clone())
            }
        },
        2,
    )
    .await;
    let client = mock_wire_client(url);
    let mut req = ChatRequest::new("m", vec![crate::llm::Message::user("hi")]);
    req.temperature = Some(0.3);
    req.reasoning = Some(serde_json::json!({"effort": "low"}));
    req.max_tokens = Some(4096);
    let resp = client.chat(&req).await.expect("minimal retry succeeds");
    assert_eq!(resp.choices.len(), 1);
    let bodies = bodies.lock().unwrap();
    assert_eq!(bodies.len(), 2, "one rejection plus one minimal retry");
    assert!(
        bodies[0].contains("temperature"),
        "first payload is the full request: {}",
        bodies[0]
    );
    let retry: serde_json::Value = serde_json::from_str(&bodies[1]).unwrap();
    let obj = retry.as_object().expect("retry payload is an object");
    for (key, _) in obj.iter() {
        assert!(
            ["model", "messages", "stream", "max_tokens"].contains(&key.as_str()),
            "minimal retry carries only the four allowed keys, found {key}: {retry}"
        );
    }
    assert_eq!(obj["model"], serde_json::json!("m"));
    assert_eq!(obj["max_tokens"], serde_json::json!(4096));
    let log =
        std::fs::read_to_string(super::super::debug_log::log_path()).expect("debug.log");
    assert!(
        log.contains("retrying once with a minimal payload"),
        "fallback must hit the debug log"
    );
}

/// A 400 that persists on the minimal retry surfaces with the endpoint's
/// extracted message (not raw truncated JSON) after exactly two calls.
#[tokio::test]
async fn persistent_400_surfaces_extracted_message() {
    let (url, bodies) = mock_wire_server(
        move |_| {
            (
                400,
                "application/json",
                r#"{"error":{"message":"invalid prompt: empty messages"}}"#.to_string(),
            )
        },
        2,
    )
    .await;
    let client = mock_wire_client(url);
    let req = ChatRequest::new("m", vec![crate::llm::Message::user("hi")]);
    let err = client.chat(&req).await.expect_err("400 must surface");
    match err {
        LlmError::Api { status, message } => {
            assert_eq!(status, 400);
            assert!(message.contains("empty messages"), "{message}");
            assert!(!message.contains("{\"error\""), "raw envelope must not leak: {message}");
        }
        other => panic!("wrong error shape: {other:?}"),
    }
    assert_eq!(bodies.lock().unwrap().len(), 2, "one minimal retry expected");
}

/// A long endpoint message survives whole (well past 240 chars) instead
/// of leaking a truncated raw-JSON fragment.
#[tokio::test]
async fn long_400_message_survives_whole() {
    let detail = "explanation ".repeat(30); // ~360 chars
    let body = serde_json::json!({"error": {"message": detail}}).to_string();
    let (url, _) = mock_wire_server(move |_| (400, "application/json", body.clone()), 2).await;
    let client = mock_wire_client(url);
    let req = ChatRequest::new("m", vec![crate::llm::Message::user("hi")]);
    let err = client.chat(&req).await.expect_err("400 must surface");
    match err {
        LlmError::Api { status, message } => {
            assert_eq!(status, 400);
            assert!(message.len() >= 240, "message kept whole: {message}");
            assert!(message.contains("explanation explanation"), "{message}");
            assert!(!message.contains("{\"error\""), "no raw envelope: {message}");
        }
        other => panic!("wrong error shape: {other:?}"),
    }
}

/// HTTP 410 names the retired model and points at Settings → Agents.
#[tokio::test]
async fn gone_410_points_at_settings() {
    let (url, _) = mock_wire_server(
        move |_| {
            (
                410,
                "application/json",
                r#"{"type":"error","message":"muse-spark-1.2 is retired"}"#.to_string(),
            )
        },
        1,
    )
    .await;
    let client = mock_wire_client(url);
    let req = ChatRequest::new("m", vec![crate::llm::Message::user("hi")]);
    let err = client.chat(&req).await.expect_err("410 must surface");
    match err {
        LlmError::Api { status, message } => {
            assert_eq!(status, 410);
            assert!(message.contains("410"), "{message}");
            assert!(message.contains("Settings -> Agents wechseln"), "{message}");
            assert!(message.contains("retired"), "{message}");
        }
        other => panic!("wrong error shape: {other:?}"),
    }
}

/// Translator output budget: 4x source tokens clamped to [4096, 16384];
/// an explicit override only wins when it asks for more.
#[test]
fn translator_max_tokens_scales_and_clamps() {
    assert_eq!(translator_max_tokens(100, None), 4096, "floor");
    assert_eq!(translator_max_tokens(2000, None), 8000, "4x scaling");
    assert_eq!(translator_max_tokens(5000, None), 16384, "cap");
    assert_eq!(
        translator_max_tokens(1000, Some(8000)),
        8000,
        "higher explicit override wins"
    );
    assert_eq!(
        translator_max_tokens(1000, Some(1000)),
        4096,
        "lower explicit cap must not starve the chunk"
    );
}

/// Endpoint wiring: 35 s first-token watchdog, 90 s stream-idle budget.
#[test]
fn endpoint_config_carries_first_token_and_idle_budgets() {
    let cc = ClientConfig::for_endpoint(&AppConfig::default(), "https://x.test", "k".into());
    assert_eq!(cc.first_token, Duration::from_secs(35));
    assert_eq!(cc.stream_idle, Duration::from_secs(90));
}

/// An SSE stream with a thinking delta logs TTFT vs reasoning time.
#[tokio::test]
async fn sse_stream_logs_ttft_and_think() {
    let sse = concat!(
        "data: {\"choices\":[{\"index\":0,\"delta\":{\"reasoning\":\"hmm\"}}]}\n\n",
        "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n",
    )
    .to_string();
    let (url, _) =
        mock_wire_server(move |_| (200, "text/event-stream", sse.clone()), 1).await;
    let client = mock_wire_client(url);
    let req = ChatRequest::new("m", vec![crate::llm::Message::user("hi")]);
    let mut texts = String::new();
    let mut sink = |d: crate::llm::StreamDelta| {
        if let crate::llm::StreamDelta::Content(t) = d {
            texts.push_str(t);
        }
    };
    client
        .chat_stream(&req, &mut sink)
        .await
        .expect("mock sse");
    assert_eq!(texts, "ok");
    let log =
        std::fs::read_to_string(super::super::debug_log::log_path()).expect("debug.log");
    assert!(log.contains("ttft="), "stream timings missing: {log}");
    assert!(log.contains("think="), "think timing missing: {log}");
}
