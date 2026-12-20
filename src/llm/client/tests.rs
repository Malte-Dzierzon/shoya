//! LLM client unit tests (moved verbatim from `client.rs`; behavior unchanged).

use std::sync::Arc;

use super::*;
use crate::model::{AgentModel, Provider};

/// Stray loopback connections (this dev box runs chatty localhost services)
/// must not inflate mock connection counts: read the request head and admit
/// only our `POST .../chat/completions`. Anything else — silent connects,
/// foreign bytes — is closed WITHOUT counting so the caller can accept
/// again. `false` means "drop this socket, it was not our client".
async fn admit_chat_post(sock: &mut tokio::net::TcpStream) -> bool {
    use tokio::io::AsyncReadExt as _;
    let mut buf = Vec::new();
    let mut tmp = [0u8; 1024];
    let end = loop {
        let n = match tokio::time::timeout(std::time::Duration::from_secs(5), sock.read(&mut tmp))
            .await
        {
            Ok(Ok(n)) => n,
            // Silent stray (timeout), reset peer, or oversized non-head: not us.
            _ => return false,
        };
        if n == 0 || buf.len() > 16_384 {
            return false;
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break p + 4;
        }
    };
    let head = String::from_utf8_lossy(&buf[..end]);
    let line = head.lines().next().unwrap_or("");
    line.starts_with("POST") && line.contains("/chat/completions")
}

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
        .header(
            OPENCODE_SESSION_HEADER,
            super::opencode_session_id("live-smoke"),
        )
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
        // Single-accept mock with a stray gate: a foreign connection must
        // not steal the one accept our client needs.
        let mut sock = loop {
            let (mut s, _) = listener.accept().await.unwrap();
            if admit_chat_post(&mut s).await {
                break s;
            }
        };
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
    // Bound the mock await: a connect-level fault would arm the bounded
    // infra-hold loop (capped per call by MAX_INFRA_HOLDS in prod), so fail loudly instead of hanging.
    let started = std::time::Instant::now();
    let err = tokio::time::timeout(std::time::Duration::from_secs(120), client.send_once(&req))
        .await
        .unwrap_or_else(|_| {
            panic!(
                "mock send_once hung {:?} — suspect the (bounded) infra-hold loop",
                started.elapsed()
            )
        })
        .expect_err("body is truncated");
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
    for model in [
        "iceman-contributor-free",
        "muse-spark-1.2-contributor",
        "opencode-go/muse-ember-1.1-free",
    ] {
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
    eprintln!(
        "DIAG policy max_attempts={} timeout={:?}",
        cc.retry.max_attempts, cc.timeout
    );
    let client = OpenRouterClient::new(cc).unwrap();
    let para = "Der alte Seebär stand am Bug und blickte über das graue Meer, während die Möwen kreischten und das Tauwerk in der steifen Brise sang. ";
    let big = para.repeat(700);
    eprintln!("DIAG heavy payload bytes={}", big.len());
    let mut req = ChatRequest::new(
        "iceman-contributor-free",
        vec![
            crate::llm::Message::system(
                "Du bist ein Übersetzer. Übersetze den Nutztext ins Englische, absatzweise, ohne Kommentare.",
            ),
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
        let mut served = 0;
        while served < 8 {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            // Strays are closed uncounted and cost no serve slot.
            if !admit_chat_post(&mut sock).await {
                continue;
            }
            served += 1;
            seen.fetch_add(1, Ordering::SeqCst);
            let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n";
            sock.write_all(head.as_bytes()).await.unwrap();
            sock.write_all(b"7\r\ndata: {\"choices\":[}\r\n")
                .await
                .unwrap();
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
    // Bound the mock await: a connect-level fault would arm the bounded
    // infra-hold loop (capped per call by MAX_INFRA_HOLDS in prod), so fail loudly instead of hanging.
    let started = std::time::Instant::now();
    let err = tokio::time::timeout(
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
        let mut served = 0;
        while served < 8 {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            // Strays are closed uncounted and cost no serve slot.
            if !admit_chat_post(&mut sock).await {
                continue;
            }
            served += 1;
            let seen = seen.clone();
            tokio::spawn(async move {
                seen.fetch_add(1, Ordering::SeqCst);
                let head = "HTTP/1.1 200 OK
content-type: text/event-stream
transfer-encoding: chunked

";
                if sock.write_all(head.as_bytes()).await.is_err() {
                    return;
                }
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
    // Bound the mock await: a connect-level fault would arm the bounded
    // infra-hold loop (capped per call by MAX_INFRA_HOLDS in prod), so fail loudly instead of hanging.
    let started = std::time::Instant::now();
    let err = tokio::time::timeout(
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
    .expect_err("idle stream must stall");
    assert!(err.is_retryable(), "stall must stay retryable, got: {err}");
    assert!(
        matches!(err, LlmError::StreamStall { total_bytes: 0, .. }),
        "stall shape, got: {err}"
    );
    assert_eq!(
        connections.load(Ordering::SeqCst),
        3,
        "stall must be replayed, got: {err}"
    );
}

#[tokio::test]
async fn slow_steady_stream_is_not_a_stall() {
    use tokio::io::AsyncWriteExt as _;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        // Single-accept mock with a stray gate: a foreign connection must
        // not steal the one accept our client needs.
        let mut sock = loop {
            let Ok((mut s, _)) = listener.accept().await else {
                return;
            };
            if admit_chat_post(&mut s).await {
                break s;
            }
        };
        sock.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n").await.unwrap();
        for i in 0..4u8 {
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            let payload =
                format!("data: {{\"choices\":[{{\"delta\":{{\"content\":\"x{i}\" }} }}]}}\n\n");
            let chunk = format!("{:x}\r\n{}\r\n", payload.len(), payload);
            if sock.write_all(chunk.as_bytes()).await.is_err() {
                return;
            }
        }
        let _ = sock.write_all(b"0\r\n\r\n").await;
    });
    let cfg = AppConfig::default();
    let mut cc = ClientConfig::for_endpoint(&cfg, format!("http://{addr}"), "k".into());
    cc.stream_idle = std::time::Duration::from_secs(10);
    let client = OpenRouterClient::new(cc).unwrap();
    let req = ChatRequest::new("m", vec![crate::llm::Message::user("hi")]);
    let mut sink = |_d: crate::llm::StreamDelta| {};
    // Bound the mock await: a connect-level fault would arm the bounded
    // infra-hold loop (capped per call by MAX_INFRA_HOLDS in prod), so fail loudly instead of hanging.
    let started = std::time::Instant::now();
    let resp = tokio::time::timeout(
        std::time::Duration::from_secs(120),
        client.chat_stream(&req, &mut sink),
    )
    .await
    .unwrap_or_else(|_| {
        panic!(
            "mock chat_stream hung {:?} — suspect the (bounded) infra-hold loop",
            started.elapsed()
        )
    });
    assert!(
        resp.is_ok(),
        "steady stream must pass, got: {:?}",
        resp.err()
    );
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
    let (Some(id_a), Some(id_b)) = (a.opencode_session.clone(), b.opencode_session.clone()) else {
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
        let built = client
            .request_builder_with(&client.http, &req, false, false)
            .unwrap()
            .build()
            .unwrap();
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
    let built = client
        .request_builder_with(&client.http, &req, false, false)
        .unwrap()
        .build()
        .unwrap();
    assert_eq!(
        built.headers().get(OPENCODE_SESSION_HEADER).unwrap(),
        &session,
        "OpenCodeGo must send {OPENCODE_SESSION_HEADER}"
    );
}

/// Regression (C5): a picker-spelled `opencode-go/<id>` model must reach
/// Zen Go bare — the gateway exact-matches ids and answers the prefixed
/// spelling with 400 "isn't included in OpenCode Go" (also after the
/// minimal-payload retry, which keeps `model`). Other providers keep
/// their prefixed ids byte-identical.
#[test]
fn opencodego_requests_strip_provider_prefix_from_model_id() {
    let cfg = AppConfig::default();
    let cc = ClientConfig::for_endpoint(&cfg, OPENCODEGO_BASE_URL, "k".into());
    let client = OpenRouterClient::new(cc).unwrap();
    for prefixed in [
        "opencode-go/muse-ember-1.1-free",
        "opencode-go/muse-spark-1.2-contributor",
    ] {
        let bare = prefixed.strip_prefix("opencode-go/").unwrap();
        let req = ChatRequest::new(prefixed, vec![]);
        assert_eq!(body_json(&client, &req)["model"], serde_json::json!(bare));
        let built = client
            .request_builder_with(&client.http, &req, true, false)
            .unwrap()
            .build()
            .unwrap();
        let minimal: serde_json::Value =
            serde_json::from_slice(built.body().unwrap().as_bytes().unwrap()).unwrap();
        assert_eq!(minimal["model"], serde_json::json!(bare));
    }
    let req = ChatRequest::new("beam-contributor", vec![]);
    assert_eq!(
        body_json(&client, &req)["model"],
        serde_json::json!("beam-contributor")
    );

    let cc = ClientConfig::for_endpoint(&cfg, OPENROUTER_BASE_URL, "k".into());
    let client = OpenRouterClient::new(cc).unwrap();
    let req = ChatRequest::new("opencode-go/muse-ember-1.1-free", vec![]);
    assert_eq!(
        body_json(&client, &req)["model"],
        serde_json::json!("opencode-go/muse-ember-1.1-free")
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
    assert!(!set.is_empty());
    // for_agent dispatches on the agent's configured provider.
    let agent = AgentModel::new(Provider::Tokenrouter, "m", None);
    assert!(set.for_agent(&agent).is_some());
    assert!(set.for_agent(&AgentModel::openrouter("m")).is_none());
    assert!(ClientSet::default().is_empty());
}

// Shared with `tests_wire` (imported via `super::tests::…`); defined once here.
pub(super) fn client_with_tier(service_tier: Option<ServiceTier>) -> OpenRouterClient {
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

pub(super) fn body_json(client: &OpenRouterClient, req: &ChatRequest) -> serde_json::Value {
    let built = client
        .request_builder_with(&client.http, req, false, false)
        .unwrap()
        .build()
        .unwrap();
    let bytes = built.body().unwrap().as_bytes().unwrap();
    serde_json::from_slice(bytes).unwrap()
}

/// Translator output budget: 5x source tokens clamped to [4096, 16384];
/// an explicit override only wins when it asks for more.
#[test]
fn translator_max_tokens_scales_and_clamps() {
    assert_eq!(translator_max_tokens(100, None), 4096, "floor");
    assert_eq!(translator_max_tokens(2000, None), 10000, "5x scaling");
    assert_eq!(translator_max_tokens(5000, None), 16384, "cap");
    assert_eq!(
        translator_max_tokens(1000, Some(8000)),
        8000,
        "higher explicit override wins"
    );
    assert_eq!(
        translator_max_tokens(1000, Some(1000)),
        5000,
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

/// Recorder wired like the production stack for the deadline tests
/// (DebugClient outside, so finishes land in this feed).
fn deadline_test_recorder(tag: &str) -> crate::debug::bus::Recorder {
    let dir = std::env::temp_dir().join(format!("shoya-deadline-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::create_dir_all(&dir);
    crate::debug::bus::Recorder::with_paths(
        dir.join(crate::debug::bus::FEED_FILE),
        dir.join(crate::debug::bus::SNAPSHOT_FILE),
    )
}

/// The production layering for one provider client: DebugClient over the
/// hard-deadline decorator over the transport (`ClientSet::provider_client`).
fn deadline_wrapped(
    raw: OpenRouterClient,
    timeout: std::time::Duration,
    recorder: crate::debug::bus::Recorder,
) -> Arc<dyn LlmClient> {
    let inner = DeadlineClient::wrap(Arc::new(raw), timeout);
    crate::debug::calls::DebugClient::wrap_with(inner, "opencode-go", recorder)
}

fn assert_deadline_finish(recorder: &crate::debug::bus::Recorder, elapsed: std::time::Duration) {
    let lines = recorder.feed_lines();
    let finish: crate::debug::bus::DebugRecord =
        serde_json::from_str(lines.last().expect("finish line")).unwrap();
    match &finish {
        crate::debug::bus::DebugRecord::LlmFinished {
            ok,
            duration_ms,
            error,
            ..
        } => {
            assert!(!ok, "deadline must finish ok=false: {finish:?}");
            let error = error.as_deref().unwrap_or_default();
            assert!(
                error.contains("deadline") && !error.contains("abandoned"),
                "deadline finish must be a normal error, not a drop: {error}"
            );
            assert!(
                *duration_ms >= 300 && *duration_ms < 3_000,
                "finish at deadline, got {duration_ms}ms after {elapsed:?}"
            );
        }
        other => panic!("expected LlmFinished, got {other:?}"),
    }
    assert!(
        recorder.snapshot().active_calls.is_empty(),
        "finish clears the live row"
    );
}

/// Deadline differentiation: a stream whose chunks keep arriving (every
/// gap below the idle watchdog) must run past the non-streaming total
/// deadline and complete — an actively producing stream is progress, not
/// a stall. The 400ms `DeadlineClient` budget that used to kill it no
/// longer applies to `chat_stream`.
#[tokio::test]
async fn trickle_stream_completes_past_total_deadline() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::AsyncWriteExt as _;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        for _ in 0..8 {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            if !admit_chat_post(&mut sock).await {
                continue;
            }
            tokio::spawn(async move {
                if sock
                    .write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n")
                    .await
                    .is_err()
                {
                    return;
                }
                // 24 chunks x 100ms = 2.4s of steady production, 6x the
                // 400ms deadline budget wrapped around the client below.
                for i in 0..24u8 {
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                    let payload = format!(
                        "data: {{\"choices\":[{{\"delta\":{{\"content\":\"x{i}\"}}}}]}}\n\n"
                    );
                    let chunk = format!("{:x}\r\n{}\r\n", payload.len(), payload);
                    if sock.write_all(chunk.as_bytes()).await.is_err() {
                        return;
                    }
                }
                let _ = sock.write_all(b"0\r\n\r\n").await;
            });
        }
    });
    let cfg = AppConfig::default();
    let mut cc = ClientConfig::for_endpoint(&cfg, format!("http://{addr}"), "k".into());
    cc.timeout = std::time::Duration::from_millis(400);
    cc.stream_idle = std::time::Duration::from_secs(10);
    cc.first_token = std::time::Duration::from_secs(10);
    let recorder = deadline_test_recorder("stream");
    let client = deadline_wrapped(
        OpenRouterClient::new(cc).unwrap(),
        std::time::Duration::from_millis(400),
        recorder.clone(),
    );
    let req = ChatRequest::new("m", vec![crate::llm::Message::user("hi")]);
    let deltas = Arc::new(AtomicUsize::new(0));
    let seen = deltas.clone();
    let mut sink = move |_d: crate::llm::StreamDelta| {
        seen.fetch_add(1, Ordering::SeqCst);
    };
    let started = std::time::Instant::now();
    let resp = tokio::time::timeout(
        std::time::Duration::from_secs(15),
        client.chat_stream(&req, &mut sink),
    )
    .await
    .expect("steady trickle must complete, not hang")
    .expect("steady trickle past the deadline must succeed (no DeadlineExceeded)");
    let elapsed = started.elapsed();
    assert!(
        resp.choices.len() == 1,
        "trickle completes with a response: {resp:?}"
    );
    assert!(
        elapsed >= std::time::Duration::from_millis(2_000),
        "ran past the 400ms deadline budget, got {elapsed:?}"
    );
    assert!(
        deltas.load(Ordering::SeqCst) > 0,
        "chunks reached the caller throughout"
    );
}

/// The other half of the differentiation: a completely silent stream is
/// bounded by the transport idle watchdog (first-token budget), surfacing
/// as `StreamStall` — never as the non-streaming `DeadlineExceeded`, even
/// though the decorator budget (400ms) is shorter than the idle window.
#[tokio::test]
async fn silent_stream_stalls_on_idle_not_total_deadline() {
    use tokio::io::AsyncWriteExt as _;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        for _ in 0..8 {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            if !admit_chat_post(&mut sock).await {
                continue;
            }
            tokio::spawn(async move {
                let _ = sock
                    .write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n")
                    .await;
                tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            });
        }
    });
    let cfg = AppConfig {
        retry_attempts: 1,
        ..AppConfig::default()
    };
    let mut cc = ClientConfig::for_endpoint(&cfg, format!("http://{addr}"), "k".into());
    cc.timeout = std::time::Duration::from_millis(400);
    cc.first_token = std::time::Duration::from_millis(500);
    cc.stream_idle = std::time::Duration::from_secs(2);
    let recorder = deadline_test_recorder("silent");
    let client = deadline_wrapped(
        OpenRouterClient::new(cc).unwrap(),
        std::time::Duration::from_millis(400),
        recorder.clone(),
    );
    let req = ChatRequest::new("m", vec![crate::llm::Message::user("hi")]);
    let mut sink = |_d: crate::llm::StreamDelta| {};
    let started = std::time::Instant::now();
    let err = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        client.chat_stream(&req, &mut sink),
    )
    .await
    .expect("idle watchdog must bound the silent stream, not hang")
    .expect_err("silent stream must stall");
    let elapsed = started.elapsed();
    assert!(
        matches!(err, LlmError::StreamStall { total_bytes: 0, .. }),
        "expected idle StreamStall (not DeadlineExceeded), got: {err}"
    );
    assert!(
        elapsed < std::time::Duration::from_secs(5),
        "bounded by the idle watchdog, got {elapsed:?}"
    );
}

/// Header-phase stall: the endpoint accepts the POST but never sends
/// response headers. The body `IdleGate` cannot exist yet, so the send +
/// classification must trip at `min(first_token, timeout)` as a retryable
/// `StreamStall` (status 0) instead of parking the attempt forever.
#[tokio::test]
async fn silent_stream_headers_trip_header_budget() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        for _ in 0..8 {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            if !admit_chat_post(&mut sock).await {
                continue;
            }
            tokio::spawn(async move {
                // Accept and hold: never write a status line or headers.
                // (`drop(sock)` keeps the socket captured — an unreferenced
                // `async move` capture would close it at spawn time.)
                tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                drop(sock);
            });
        }
    });
    let cfg = AppConfig {
        retry_attempts: 1,
        ..AppConfig::default()
    };
    let mut cc = ClientConfig::for_endpoint(&cfg, format!("http://{addr}"), "k".into());
    cc.timeout = std::time::Duration::from_secs(10);
    cc.first_token = std::time::Duration::from_millis(300);
    cc.stream_idle = std::time::Duration::from_secs(2);
    let client = OpenRouterClient::new(cc).unwrap();
    let req = ChatRequest::new("m", vec![crate::llm::Message::user("hi")]);
    let mut sink = |_d: crate::llm::StreamDelta| {};
    let started = std::time::Instant::now();
    let err = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        client.chat_stream(&req, &mut sink),
    )
    .await
    .expect("header budget must bound a header-silent endpoint, not hang")
    .expect_err("header-silent stream must stall");
    let elapsed = started.elapsed();
    assert!(
        matches!(
            err,
            LlmError::StreamStall {
                status: 0,
                total_bytes: 0,
                ..
            }
        ),
        "expected header-phase StreamStall (status 0), got: {err}"
    );
    assert!(
        elapsed >= std::time::Duration::from_millis(150)
            && elapsed < std::time::Duration::from_secs(5),
        "bounded by the ≈300ms header budget, got {elapsed:?}"
    );
}

/// Keep-alive trickle: a role chunk, then only SSE comments and empty
/// content deltas every 200 ms — every gap far below the idle window,
/// but no content ever arrives. The content-gated idle watchdog must
/// still trip at ≈ the idle threshold (2 s here, first-token and
/// stream-idle set equal) as a retryable `StreamStall`, instead of the
/// keep-alives holding the stream open until the chapter watchdog
/// kills it silently.
#[tokio::test]
async fn keepalive_trickle_trips_idle_watchdog() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::AsyncWriteExt as _;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        for _ in 0..8 {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            if !admit_chat_post(&mut sock).await {
                continue;
            }
            tokio::spawn(async move {
                if sock
                    .write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n")
                    .await
                    .is_err()
                {
                    return;
                }
                // Role announcement first (the one Start signal), then
                // 15 s of content-free trickle the client must not wait out.
                let role = "data: {\"choices\":[{\"delta\":{\"role\":\"assistant\",\"content\":\"\"}}]}\n\n";
                let chunk = format!("{:x}\r\n{}\r\n", role.len(), role);
                if sock.write_all(chunk.as_bytes()).await.is_err() {
                    return;
                }
                for i in 0..75 {
                    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                    let payload = if i % 2 == 0 {
                        ": keep-alive\n\n".to_string()
                    } else {
                        "data: {\"choices\":[{\"delta\":{\"content\":\"\"}}]}\n\n".to_string()
                    };
                    let chunk = format!("{:x}\r\n{}\r\n", payload.len(), payload);
                    if sock.write_all(chunk.as_bytes()).await.is_err() {
                        return;
                    }
                }
                let _ = sock.write_all(b"0\r\n\r\n").await;
            });
        }
    });
    let cfg = AppConfig {
        retry_attempts: 1,
        ..AppConfig::default()
    };
    let mut cc = ClientConfig::for_endpoint(&cfg, format!("http://{addr}"), "k".into());
    cc.first_token = std::time::Duration::from_secs(2);
    cc.stream_idle = std::time::Duration::from_secs(2);
    let client = OpenRouterClient::new(cc).unwrap();
    let req = ChatRequest::new("m", vec![crate::llm::Message::user("hi")]);
    let deltas = AtomicUsize::new(0);
    let mut sink = |_d: crate::llm::StreamDelta<'_>| {
        deltas.fetch_add(1, Ordering::SeqCst);
    };
    let started = std::time::Instant::now();
    let err = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        client.chat_stream(&req, &mut sink),
    )
    .await
    .expect("idle watchdog must trip the keep-alive trickle, not hang")
    .expect_err("keep-alive-only stream must stall on idle");
    let elapsed = started.elapsed();
    assert!(
        matches!(
            err,
            LlmError::StreamStall {
                total_bytes,
                idle_secs: 2,
                ..
            } if total_bytes > 0
        ),
        "expected idle StreamStall after keep-alive bytes, got: {err}"
    );
    assert!(
        err.is_retryable(),
        "idle stall must stay retryable, got: {err}"
    );
    assert!(
        elapsed >= std::time::Duration::from_millis(1_800)
            && elapsed < std::time::Duration::from_secs(6),
        "trip at ≈ the 2s idle threshold, got {elapsed:?}"
    );
    assert_eq!(
        deltas.load(Ordering::SeqCst),
        0,
        "no content delta may escape a keep-alive-only stream"
    );
}

/// Content trickle: small real content deltas every 200 ms against an
/// 800 ms idle window, total run 2.8 s — well past the threshold, yet
/// every gap is below it, so the watchdog must never trip: content
/// resets the idle clock.
#[tokio::test]
async fn content_trickle_resets_idle_past_threshold() {
    use std::sync::{Arc, Mutex};
    use tokio::io::AsyncWriteExt as _;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        for _ in 0..8 {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            if !admit_chat_post(&mut sock).await {
                continue;
            }
            tokio::spawn(async move {
                if sock
                    .write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n")
                    .await
                    .is_err()
                {
                    return;
                }
                for i in 0..14u8 {
                    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                    let payload = format!(
                        "data: {{\"choices\":[{{\"delta\":{{\"content\":\"x{i};\"}}}}]}}\n\n"
                    );
                    let chunk = format!("{:x}\r\n{}\r\n", payload.len(), payload);
                    if sock.write_all(chunk.as_bytes()).await.is_err() {
                        return;
                    }
                }
                let _ = sock.write_all(b"0\r\n\r\n").await;
            });
        }
    });
    let cfg = AppConfig {
        retry_attempts: 1,
        ..AppConfig::default()
    };
    let mut cc = ClientConfig::for_endpoint(&cfg, format!("http://{addr}"), "k".into());
    cc.first_token = std::time::Duration::from_millis(800);
    cc.stream_idle = std::time::Duration::from_millis(800);
    let client = OpenRouterClient::new(cc).unwrap();
    let req = ChatRequest::new("m", vec![crate::llm::Message::user("hi")]);
    let collected: Arc<Mutex<String>> = Arc::new(Mutex::new(String::new()));
    let seen = collected.clone();
    let mut sink = move |d: crate::llm::StreamDelta<'_>| {
        if let crate::llm::StreamDelta::Content(text) = d {
            seen.lock().unwrap().push_str(text);
        }
    };
    let started = std::time::Instant::now();
    let resp = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        client.chat_stream(&req, &mut sink),
    )
    .await
    .expect("content trickle must complete, not hang")
    .expect("content trickle past the idle threshold must not trip");
    let expected: String = (0..14u8).map(|i| format!("x{i};")).collect();
    assert!(
        started.elapsed() >= std::time::Duration::from_secs(2),
        "ran past the 800ms idle threshold on steady content, got {:?}",
        started.elapsed()
    );
    assert_eq!(
        resp.choices[0].message.content.as_deref(),
        Some(expected.as_str())
    );
    assert_eq!(collected.lock().unwrap().as_str(), expected.as_str());
}

/// The prepass shape: a non-stream structured call whose body trickles.
/// Per-attempt reqwest timeouts must not multiply through the infra-hold
/// loop into a half-hour logical call — the total deadline caps it.
#[tokio::test]
async fn slow_trickle_body_breaks_at_total_deadline() {
    use tokio::io::AsyncWriteExt as _;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        for _ in 0..8 {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            if !admit_chat_post(&mut sock).await {
                continue;
            }
            tokio::spawn(async move {
                if sock
                    .write_all(b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ntransfer-encoding: chunked\r\n\r\n")
                    .await
                    .is_err()
                {
                    return;
                }
                for _ in 0..60 {
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                    if sock.write_all(b"8\r\n{\"choice\r\n").await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    let cfg = AppConfig::default();
    let mut cc = ClientConfig::for_endpoint(&cfg, format!("http://{addr}"), "k".into());
    cc.timeout = std::time::Duration::from_millis(400);
    let recorder = deadline_test_recorder("body");
    let client = deadline_wrapped(
        OpenRouterClient::new(cc).unwrap(),
        std::time::Duration::from_millis(400),
        recorder.clone(),
    );
    let req = ChatRequest::new("m", vec![crate::llm::Message::user("hi")]);
    let started = std::time::Instant::now();
    let err = tokio::time::timeout(std::time::Duration::from_secs(10), client.chat(&req))
        .await
        .expect("deadline must break the trickle body, not hang")
        .expect_err("trickle body past the deadline must fail");
    let elapsed = started.elapsed();
    assert!(
        matches!(err, LlmError::DeadlineExceeded { .. }),
        "expected DeadlineExceeded, got: {err}"
    );
    assert!(
        elapsed >= std::time::Duration::from_millis(350)
            && elapsed < std::time::Duration::from_secs(3),
        "abort at ≈deadline, got {elapsed:?}"
    );
    assert_deadline_finish(&recorder, elapsed);
}
