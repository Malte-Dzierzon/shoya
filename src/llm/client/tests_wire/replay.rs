//! LLM client wire tests: mock-wire transport (mock HTTP server +
//! zero-thinking replay tests; split from `tests_wire`; behavior unchanged).

use std::sync::Arc;

use super::super::*;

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
        buf.windows(4).position(|w| w == b"\r\n\r\n").map(|p| p + 4)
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
        let mut served = 0;
        while served < max_hits {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            let mut buf = Vec::new();
            let mut tmp = [0u8; 4096];
            // Stray gate (same hazard as `tests.rs`): only our POST to
            // /chat/completions costs a serve slot — anything else is
            // closed without recording a body.
            let end = loop {
                let n = match tokio::time::timeout(
                    std::time::Duration::from_secs(5),
                    sock.read(&mut tmp),
                )
                .await
                {
                    // Silent stray (timeout), reset peer, or oversized
                    // non-head: not our client.
                    Ok(Ok(n)) => n,
                    _ => break None,
                };
                if n == 0 || buf.len() > 64 * 1024 {
                    break None;
                }
                buf.extend_from_slice(&tmp[..n]);
                if let Some(end) = head_end(&buf) {
                    break Some(end);
                }
            };
            let Some(end) = end else { continue };
            let head = String::from_utf8_lossy(&buf[..end]).into_owned();
            let line = head.lines().next().unwrap_or("");
            if !(line.starts_with("POST") && line.contains("/chat/completions")) {
                continue;
            }
            let index = served;
            served += 1;
            let body = {
                let want = content_len(&head);
                while buf.len() < end + want {
                    match sock.read(&mut tmp).await {
                        Ok(0) | Err(_) => break,
                        Ok(m) => buf.extend_from_slice(&tmp[..m]),
                    }
                }
                let take = (end + want).min(buf.len());
                String::from_utf8_lossy(&buf[end..take]).into_owned()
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
    let (url, bodies) = mock_wire_server(move |_| (200, "application/json", ok.clone()), 1).await;
    let client = mock_wire_client(url);
    let req = ChatRequest::new("m", vec![crate::llm::Message::user("hi")]);
    // Bound the mock await: a connect-level fault arms the bounded
    // infra-hold loop (capped per call by MAX_INFRA_HOLDS in prod), so fail loudly instead of hanging.
    let started = std::time::Instant::now();
    tokio::time::timeout(std::time::Duration::from_secs(120), client.chat(&req))
        .await
        .unwrap_or_else(|_| {
            panic!(
                "mock chat hung {:?} — suspect the (bounded) infra-hold loop",
                started.elapsed()
            )
        })
        .expect("mock 200");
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
    // Bound the mock await: a connect-level fault arms the bounded
    // infra-hold loop (capped per call by MAX_INFRA_HOLDS in prod), so fail loudly instead of hanging.
    let started = std::time::Instant::now();
    let resp = tokio::time::timeout(std::time::Duration::from_secs(120), client.chat(&req))
        .await
        .unwrap_or_else(|_| {
            panic!(
                "mock chat hung {:?} — suspect the (bounded) infra-hold loop",
                started.elapsed()
            )
        })
        .expect("minimal retry succeeds");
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
    let log = std::fs::read_to_string(crate::debug::wire::log_path()).expect("debug.log");
    assert!(
        log.contains("retrying once with a minimal payload"),
        "fallback must hit the debug log"
    );
}

/// Bounded mock chat with the same anti-hang guard as the inline copies in
/// this file (a connect-level fault must fail loudly, not hang).
async fn mock_chat(client: &OpenRouterClient, req: &ChatRequest) -> Result<ChatResponse> {
    tokio::time::timeout(std::time::Duration::from_secs(120), client.chat(req))
        .await
        .unwrap_or_else(|_| panic!("mock chat hung — suspect the infra-hold loop"))
}

/// The gateway shape behind W22: opencode-go answering `reasoning.effort`
/// with HTTP 400 `unsupported_parameter`.
const REASONING_REJECT_BODY: &str = r#"{"error":{"message":"Unsupported parameter: reasoning.effort","code":"unsupported_parameter","param":"reasoning.effort"}}"#;

/// (a) First call on a route: `reasoning` on the wire draws the 400, the
/// unchanged minimal retry succeeds — and the route is learned.
/// (b) Second call: no 400 roundtrip; `reasoning` is omitted up front while
/// the rest of the full payload (temperature) survives, streamed call alike.
#[tokio::test]
async fn reasoning_rejection_is_learned_per_route() {
    let ok = mock_ok_completion();
    let sse = concat!(
        "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n",
    )
    .to_string();
    let (url, bodies) = mock_wire_server(
        move |i| match i {
            0 => (400, "application/json", REASONING_REJECT_BODY.to_string()),
            3 => (200, "text/event-stream", sse.clone()),
            _ => (200, "application/json", ok.clone()),
        },
        4,
    )
    .await;
    let client = mock_wire_client(url.clone());
    let mut req = ChatRequest::new("m", vec![crate::llm::Message::user("hi")]);
    req.temperature = Some(0.3);
    req.reasoning = Some(serde_json::json!({"effort": "low"}));
    req.max_tokens = Some(4096);
    let resp = mock_chat(&client, &req)
        .await
        .expect("minimal retry succeeds");
    assert_eq!(resp.choices.len(), 1);
    assert!(
        super::super::reasoning_reject::reasoning_rejected(&url, "m"),
        "the 400 must teach the route"
    );
    mock_chat(&client, &req)
        .await
        .expect("second call succeeds without a rejection");
    let mut texts = String::new();
    let mut sink = |d: crate::llm::StreamDelta| {
        if let crate::llm::StreamDelta::Content(t) = d {
            texts.push_str(t);
        }
    };
    tokio::time::timeout(
        std::time::Duration::from_secs(120),
        client.chat_stream(&req, &mut sink),
    )
    .await
    .unwrap_or_else(|_| panic!("mock chat_stream hung"))
    .expect("streamed call succeeds without a rejection");
    assert_eq!(texts, "ok");
    let bodies = bodies.lock().unwrap();
    assert_eq!(
        bodies.len(),
        4,
        "400 + minimal retry + clean call + stream, no second 400"
    );
    assert!(
        bodies[0].contains("\"reasoning\""),
        "first payload carries reasoning: {}",
        bodies[0]
    );
    let retry: serde_json::Value = serde_json::from_str(&bodies[1]).unwrap();
    let retry_obj = retry.as_object().expect("retry payload is an object");
    assert!(
        !retry_obj.contains_key("reasoning"),
        "minimal retry: {retry}"
    );
    assert!(
        !retry_obj.contains_key("temperature"),
        "minimal retry: {retry}"
    );
    for body in [&bodies[2], &bodies[3]] {
        let v: serde_json::Value = serde_json::from_str(body).unwrap();
        let obj = v.as_object().expect("payload is an object");
        assert!(
            !obj.contains_key("reasoning"),
            "learned route omits reasoning up front: {body}"
        );
        assert!(
            obj.contains_key("temperature"),
            "only reasoning is stripped, the full payload survives: {body}"
        );
        let temp = obj["temperature"]
            .as_f64()
            .expect("temperature is a number");
        assert!(
            (temp - 0.3).abs() < 1e-6,
            "temperature value survives: {body}"
        );
    }
}

/// (c) Learning is per route: another model on the same endpoint and the
/// same model on another endpoint still send `reasoning`.
#[tokio::test]
async fn reasoning_rejection_does_not_leak_to_other_routes() {
    let ok = mock_ok_completion();
    let (url1, bodies1) = mock_wire_server(
        move |i| {
            if i == 0 {
                (400, "application/json", REASONING_REJECT_BODY.to_string())
            } else {
                (200, "application/json", ok.clone())
            }
        },
        3,
    )
    .await;
    let client1 = mock_wire_client(url1.clone());
    let mut req = ChatRequest::new("m", vec![crate::llm::Message::user("hi")]);
    req.reasoning = Some(serde_json::json!({"effort": "low"}));
    mock_chat(&client1, &req).await.expect("learn the route");
    let mut other_model = ChatRequest::new("other-model", vec![crate::llm::Message::user("hi")]);
    other_model.reasoning = Some(serde_json::json!({"effort": "low"}));
    mock_chat(&client1, &other_model)
        .await
        .expect("other model unaffected");
    let ok2 = mock_ok_completion();
    let (url2, bodies2) =
        mock_wire_server(move |_| (200, "application/json", ok2.clone()), 1).await;
    let client2 = mock_wire_client(url2);
    mock_chat(&client2, &req)
        .await
        .expect("other endpoint unaffected");
    let bodies1 = bodies1.lock().unwrap();
    assert_eq!(bodies1.len(), 3, "learn (2 hits) + other-model call");
    assert!(
        bodies1[2].contains("\"reasoning\""),
        "other model still sends reasoning: {}",
        bodies1[2]
    );
    let bodies2 = bodies2.lock().unwrap();
    assert!(
        bodies2[0].contains("\"reasoning\""),
        "other endpoint still sends reasoning: {}",
        bodies2[0]
    );
}

/// (d) Effort off (`reasoning: None`): a 400 teaches nothing — no state
/// entry, and a later reasoning request on the same route still sends the
/// field.
#[tokio::test]
async fn reasoning_free_400_teaches_no_route() {
    let ok = mock_ok_completion();
    let (url, bodies) = mock_wire_server(
        move |i| {
            if i == 0 {
                (
                    400,
                    "application/json",
                    r#"{"error":{"message":"temperature unsupported"}}"#.to_string(),
                )
            } else {
                (200, "application/json", ok.clone())
            }
        },
        3,
    )
    .await;
    let client = mock_wire_client(url.clone());
    let mut req = ChatRequest::new("m", vec![crate::llm::Message::user("hi")]);
    req.temperature = Some(0.3);
    mock_chat(&client, &req)
        .await
        .expect("minimal retry succeeds");
    assert!(
        !super::super::reasoning_reject::reasoning_rejected(&url, "m"),
        "a reasoning-free 400 must not teach the route"
    );
    req.reasoning = Some(serde_json::json!({"effort": "low"}));
    mock_chat(&client, &req)
        .await
        .expect("reasoning call succeeds");
    let bodies = bodies.lock().unwrap();
    assert_eq!(bodies.len(), 3, "rejection + retry + reasoning call");
    assert!(
        !bodies[0].contains("\"reasoning\""),
        "effort off sends no reasoning field: {}",
        bodies[0]
    );
    assert!(
        bodies[2].contains("\"reasoning\""),
        "no state entry: reasoning is still sent: {}",
        bodies[2]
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
    // Bound the mock await: a connect-level fault arms the bounded
    // infra-hold loop (capped per call by MAX_INFRA_HOLDS in prod), so fail loudly instead of hanging.
    let started = std::time::Instant::now();
    let err = tokio::time::timeout(std::time::Duration::from_secs(120), client.chat(&req))
        .await
        .unwrap_or_else(|_| {
            panic!(
                "mock chat hung {:?} — suspect the (bounded) infra-hold loop",
                started.elapsed()
            )
        })
        .expect_err("400 must surface");
    match err {
        LlmError::Api { status, message } => {
            assert_eq!(status, 400);
            assert!(message.contains("empty messages"), "{message}");
            assert!(
                !message.contains("{\"error\""),
                "raw envelope must not leak: {message}"
            );
        }
        other => panic!("wrong error shape: {other:?}"),
    }
    assert_eq!(
        bodies.lock().unwrap().len(),
        2,
        "one minimal retry expected"
    );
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
    // Bound the mock await: a connect-level fault arms the bounded
    // infra-hold loop (capped per call by MAX_INFRA_HOLDS in prod), so fail loudly instead of hanging.
    let started = std::time::Instant::now();
    let err = tokio::time::timeout(std::time::Duration::from_secs(120), client.chat(&req))
        .await
        .unwrap_or_else(|_| {
            panic!(
                "mock chat hung {:?} — suspect the (bounded) infra-hold loop",
                started.elapsed()
            )
        })
        .expect_err("400 must surface");
    match err {
        LlmError::Api { status, message } => {
            assert_eq!(status, 400);
            assert!(message.len() >= 240, "message kept whole: {message}");
            assert!(message.contains("explanation explanation"), "{message}");
            assert!(
                !message.contains("{\"error\""),
                "no raw envelope: {message}"
            );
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
    // Bound the mock await: a connect-level fault arms the bounded
    // infra-hold loop (capped per call by MAX_INFRA_HOLDS in prod), so fail loudly instead of hanging.
    let started = std::time::Instant::now();
    let err = tokio::time::timeout(std::time::Duration::from_secs(120), client.chat(&req))
        .await
        .unwrap_or_else(|_| {
            panic!(
                "mock chat hung {:?} — suspect the (bounded) infra-hold loop",
                started.elapsed()
            )
        })
        .expect_err("410 must surface");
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

/// An SSE stream with a thinking delta logs TTFT vs reasoning time.
#[tokio::test]
async fn sse_stream_logs_ttft_and_think() {
    let sse = concat!(
        "data: {\"choices\":[{\"index\":0,\"delta\":{\"reasoning\":\"hmm\"}}]}\n\n",
        "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n",
    )
    .to_string();
    let (url, _) = mock_wire_server(move |_| (200, "text/event-stream", sse.clone()), 1).await;
    let client = mock_wire_client(url);
    let req = ChatRequest::new("m", vec![crate::llm::Message::user("hi")]);
    let mut texts = String::new();
    let mut sink = |d: crate::llm::StreamDelta| {
        if let crate::llm::StreamDelta::Content(t) = d {
            texts.push_str(t);
        }
    };
    // Bound the mock await: a connect-level fault arms the bounded
    // infra-hold loop (capped per call by MAX_INFRA_HOLDS in prod), so fail loudly instead of hanging.
    let started = std::time::Instant::now();
    tokio::time::timeout(
        std::time::Duration::from_secs(120),
        client.chat_stream(&req, &mut sink),
    )
    .await
    .unwrap_or_else(|_| {
        panic!(
            "mock chat_stream hung {:?} — suspect the (bounded) infra-hold loop",
            started.elapsed()
        )
    })
    .expect("mock sse");
    assert_eq!(texts, "ok");
    let log = std::fs::read_to_string(crate::debug::wire::log_path()).expect("debug.log");
    assert!(log.contains("ttft="), "stream timings missing: {log}");
    assert!(log.contains("think="), "think timing missing: {log}");
}
