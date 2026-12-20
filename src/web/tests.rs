//! Handler tests against temp shelf/config/static fixtures via
//! `tower::ServiceExt::oneshot`; the SSE test additionally reads the first
//! event over a loopback socket (an infinite stream cannot be collected).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use serde_json::Value;
use tower::ServiceExt;

use super::{WebState, router};
use crate::debug::bus::{ActiveCallView, CacheStatsView, DebugSnapshot};

static TEMP_COUNTER: AtomicU32 = AtomicU32::new(0);

/// Unique temp dir removed on drop.
struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("shoya-web-test-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn write(path: &Path, contents: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create fixture parent");
    }
    std::fs::write(path, contents).expect("write fixture file");
}

const PROSE: &str = "# Chapter heading\n\nDies ist ein deutlich längerer Quelltext mit \
    mehreren Sätzen, damit der Kapiteltyp sicher als Prosa gilt und nicht als Bildseite.";

/// Shelf with one real project (`demo-book`: ch1 done, ch2 pending, ch3
/// partial) plus one non-project dir that the scan must skip.
fn fixture_shelf() -> TempDir {
    let shelf = TempDir::new("shelf");
    let proj = shelf.path().join("demo-book");
    write(
        &proj.join("PROJECT.md"),
        "# Demo Book\n\nA fixture project.\n",
    );
    let vol = proj.join("Vol_01");
    write(&vol.join("raw").join("ch_001.md"), PROSE);
    write(
        &vol.join("translated").join("ch_001.md"),
        "Übersetzter Text.\n",
    );
    write(&vol.join("raw").join("ch_002.md"), PROSE);
    write(&vol.join("raw").join("ch_003.md"), PROSE);
    write(
        &vol.join("translated").join("ch_003.md"),
        "<!-- honya:chunks-total 2 -->\n<!-- honya:chunk 0 -->\nTeilübersetzung.\n",
    );
    let not_a_project = shelf.path().join("not-a-project");
    write(&not_a_project.join("README.md"), "no PROJECT.md here\n");
    shelf
}

fn state_for(shelf: &TempDir, config_dir: &TempDir, static_dir: Option<PathBuf>) -> WebState {
    WebState::new(
        shelf.path().to_path_buf(),
        config_dir.path().to_path_buf(),
        static_dir,
    )
}

async fn get_json(path: &str, state: WebState) -> (StatusCode, Value) {
    let response = router(state)
        .oneshot(
            Request::builder()
                .uri(path)
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("oneshot response");
    let status = response.status();
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body bytes");
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, value)
}

#[tokio::test]
async fn list_projects_returns_only_real_projects() {
    let shelf = fixture_shelf();
    let config = TempDir::new("config");
    let (status, body) = get_json("/api/projects", state_for(&shelf, &config, None)).await;
    assert_eq!(status, StatusCode::OK);
    let projects = body["projects"].as_array().expect("projects array");
    assert_eq!(projects.len(), 1, "non-project dir must be skipped: {body}");
    let project = &projects[0];
    assert_eq!(project["id"], "demo-book");
    assert_eq!(project["title"], "Demo Book");
    assert_eq!(project["volume_count"], 1);
    assert_eq!(project["progress"]["done"], 1);
    assert_eq!(project["progress"]["total"], 3);
    assert_eq!(project["progress"]["status"], "in_progress");
    assert_eq!(project["counts"]["total"], 3);
    assert_eq!(project["counts"]["done"], 1);
    assert_eq!(project["counts"]["pending"], 1);
    assert_eq!(project["counts"]["partial"], 1);
}

#[tokio::test]
async fn overview_counts_and_chapter_statuses() {
    let shelf = fixture_shelf();
    let config = TempDir::new("config");
    let (status, body) = get_json(
        "/api/projects/demo-book/overview",
        state_for(&shelf, &config, None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["id"], "demo-book");
    let volumes = body["volumes"].as_array().expect("volumes array");
    assert_eq!(volumes.len(), 1);
    assert_eq!(volumes[0]["number"], 1);
    assert_eq!(volumes[0]["counts"]["total"], 3);
    let chapters = volumes[0]["chapters"].as_array().expect("chapters array");
    assert_eq!(chapters.len(), 3);
    assert_eq!(chapters[0]["number"], 1);
    assert_eq!(chapters[0]["kind"], "prose");
    assert_eq!(chapters[0]["status"], "done");
    assert_eq!(chapters[1]["status"], "pending");
    assert_eq!(chapters[2]["status"], "partial");
    assert_eq!(chapters[2]["total_chunks"], 2);
    assert_eq!(chapters[2]["committed_chunks"], 1);
}

#[tokio::test]
async fn overview_unknown_project_is_404_json() {
    let shelf = fixture_shelf();
    let config = TempDir::new("config");
    let (status, body) = get_json(
        "/api/projects/nope/overview",
        state_for(&shelf, &config, None),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"], "project not found: nope");
}

#[tokio::test]
async fn unknown_api_route_is_404_json() {
    let shelf = fixture_shelf();
    let config = TempDir::new("config");
    let (status, body) = get_json("/api/nope", state_for(&shelf, &config, None)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"], "not found: /api/nope");
}

fn fixture_static() -> TempDir {
    let dist = TempDir::new("dist");
    write(
        &dist.path().join("index.html"),
        "<!doctype html><title>shoya-fixture</title><div id=\"root\"></div>\n",
    );
    write(
        &dist.path().join("assets").join("app.js"),
        "console.log('fixture');\n",
    );
    write(&dist.path().join("secret.html"), "TOP-SECRET-MARKER\n");
    dist
}

async fn get_text(path: &str, state: WebState) -> (StatusCode, String, String) {
    let response = router(state)
        .oneshot(
            Request::builder()
                .uri(path)
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("oneshot response");
    let status = response.status();
    let content_type = response
        .headers()
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body bytes");
    (
        status,
        content_type,
        String::from_utf8_lossy(&bytes).into_owned(),
    )
}

#[tokio::test]
async fn static_index_asset_and_spa_fallback() {
    let shelf = fixture_shelf();
    let config = TempDir::new("config");
    let dist = fixture_static();
    let state = || state_for(&shelf, &config, Some(dist.path().to_path_buf()));

    let (status, content_type, body) = get_text("/", state()).await;
    assert_eq!(status, StatusCode::OK);
    assert!(content_type.starts_with("text/html"), "{content_type}");
    assert!(body.contains("shoya-fixture"), "{body}");

    let (status, content_type, body) = get_text("/assets/app.js", state()).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        content_type.starts_with("text/javascript"),
        "{content_type}"
    );
    assert!(body.contains("fixture"), "{body}");

    // Extensionless SPA route falls back to the shell.
    let (status, _, body) = get_text("/overview", state()).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("shoya-fixture"), "{body}");

    // Asset-looking miss is a hard 404, not the shell.
    let (status, _, _) = get_text("/assets/missing.js", state()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn static_traversal_never_escapes_root() {
    let shelf = fixture_shelf();
    let config = TempDir::new("config");
    let dist = fixture_static();
    let state = state_for(&shelf, &config, Some(dist.path().to_path_buf()));
    let (status, _, body) = get_text("/%2e%2e/secret.html", state).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(!body.contains("TOP-SECRET-MARKER"), "{body}");
}

#[tokio::test]
async fn static_missing_dist_answers_build_hint_but_api_works() {
    let shelf = fixture_shelf();
    let config = TempDir::new("config");
    let state = state_for(&shelf, &config, None).without_embedded();
    let (status, _, body) = get_text("/", state).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(body.contains("frontend not built"), "{body}");
}

fn fixture_snapshot() -> DebugSnapshot {
    DebugSnapshot {
        version: 1,
        pid: 4242,
        generated_ms: 1_700_000_000_000,
        run_active: true,
        active_calls: vec![ActiveCallView {
            id: "call-1".to_string(),
            provider: "opencode-go".to_string(),
            model: "fixture-model".to_string(),
            agent: "translator".to_string(),
            vol: Some(1),
            chapter: Some(1),
            chunk: Some(0),
            attempt: Some(1),
            stream: true,
            elapsed_ms: 1200,
            ttft_ms: Some(300),
            stream_chars: 400,
            reasoning_chars: 0,
            est_tokens_per_sec: 12.5,
        }],
        dropped_lines: 0,
        cache: Some(CacheStatsView {
            prompt_tokens: 1000,
            cached_tokens: 250,
            cache_hit_rate: 0.25,
            prefixes: Vec::new(),
        }),
        call_stats: Vec::new(),
        active_tools: Vec::new(),
        presync_active: true,
        stages: Vec::new(),
        recent_finished: Vec::new(),
        recent_logs: Vec::new(),
    }
}

#[tokio::test]
async fn load_snapshot_fallback_is_empty_and_stable() {
    let config = TempDir::new("config");
    let snapshot = super::monitor::load_snapshot(config.path()).await;
    assert_eq!(snapshot.generated_ms, 0);
    assert_eq!(snapshot.pid, 0);
    assert!(!snapshot.run_active);
    assert!(snapshot.active_calls.is_empty());
    assert!(snapshot.cache.is_none());
}

#[tokio::test]
async fn monitor_sse_first_event_carries_snapshot() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let shelf = fixture_shelf();
    let config = TempDir::new("config");
    let snapshot = fixture_snapshot();
    write(
        &config.path().join(crate::debug::bus::SNAPSHOT_FILE),
        &serde_json::to_string(&snapshot).expect("snapshot json"),
    );
    let state = state_for(&shelf, &config, None);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router(state)).await;
    });

    let mut stream = tokio::net::TcpStream::connect(addr)
        .await
        .expect("connect to test server");
    stream
        .write_all(
            b"GET /api/monitor HTTP/1.1\r\nHost: localhost\r\nAccept: text/event-stream\r\n\r\n",
        )
        .await
        .expect("write request");
    let mut reader = BufReader::new(stream);
    let mut received = String::new();
    let read_result = tokio::time::timeout(Duration::from_secs(3), async {
        let mut line = String::new();
        while !received.contains("fixture-model") {
            line.clear();
            let n = reader.read_line(&mut line).await.expect("read sse line");
            if n == 0 {
                break;
            }
            received.push_str(&line);
        }
    })
    .await;
    drop(reader);
    server.abort();
    assert!(read_result.is_ok(), "timed out waiting for first event");
    assert!(received.contains("200"), "status line: {received}");
    assert!(
        received.contains("text/event-stream"),
        "content type: {received}"
    );
    assert!(received.contains("event: snapshot"), "got: {received}");
    assert!(received.contains("fixture-model"), "got: {received}");
    assert!(received.contains("\"run_active\":true"), "got: {received}");
}
async fn send_json(method: &str, path: &str, state: WebState, body: &Value) -> (StatusCode, Value) {
    let response = router(state)
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("content-type", "application/json")
                .body(Body::from(serde_json::to_string(body).expect("body json")))
                .expect("request"),
        )
        .await
        .expect("oneshot response");
    let status = response.status();
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body bytes");
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, value)
}

/// Simulated live run: `.honya.lock` held by this (alive) test process.
fn write_live_lock(proj_dir: &Path) {
    write(
        &proj_dir.join(".honya.lock"),
        &serde_json::json!({
            "pid": std::process::id(),
            "mode": "headless",
            "started_at": "2026-01-01T00:00:00Z",
        })
        .to_string(),
    );
}

#[tokio::test]
async fn put_bio_preserves_data_block_and_409s_while_running() {
    let shelf = fixture_shelf();
    let config = TempDir::new("config");
    let proj = shelf.path().join("demo-book");
    let data_block = "<!-- honya:data\n{\"target_language\":\"de\"}\nhonya:data -->";
    write(
        &proj.join("PROJECT.md"),
        &format!("# Demo Book\n\nOld synopsis.\n\n{data_block}\n"),
    );
    let state = || state_for(&shelf, &config, None);
    let (status, body) = send_json(
        "PUT",
        "/api/projects/demo-book/bio",
        state(),
        &serde_json::json!({"body": "# Demo Book\n\nNew synopsis.\n"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    let saved = std::fs::read_to_string(proj.join("PROJECT.md")).expect("project md");
    assert!(saved.contains("New synopsis."), "{saved}");
    assert!(saved.contains(data_block), "data block preserved: {saved}");
    write_live_lock(&proj);
    let (status, body) = send_json(
        "PUT",
        "/api/projects/demo-book/bio",
        state(),
        &serde_json::json!({"body": "# Demo Book\n\nMust not land.\n"}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "body: {body}");
    assert!(
        body["error"]
            .as_str()
            .unwrap_or_default()
            .contains("run in progress")
    );
    let after = std::fs::read_to_string(proj.join("PROJECT.md")).expect("project md");
    assert!(after.contains("New synopsis."), "{after}");
    assert!(!after.contains("Must not land"), "{after}");
}

#[tokio::test]
async fn put_shelf_moves_shelf_projects_follow_and_post_alias_stays() {
    let shelf_a = fixture_shelf();
    let shelf_b = TempDir::new("shelf-b");
    let proj_b = shelf_b.path().join("other-book");
    write(
        &proj_b.join("PROJECT.md"),
        "# Other Book\n\nSecond fixture shelf.\n",
    );
    write(&proj_b.join("Vol_01").join("raw").join("ch_001.md"), PROSE);
    let config = TempDir::new("config");
    let state = state_for(&shelf_a, &config, None);
    let shelf_a_str = shelf_a.path().display().to_string();
    let shelf_b_str = shelf_b.path().display().to_string();

    // Empty PUT is rejected and leaves the shelf untouched. (The frontend
    // sends PUT via `jsonInit`; a 405 here broke Apply & Reload.)
    let (status, body) = send_json(
        "PUT",
        "/api/shelf",
        state.clone(),
        &serde_json::json!({"shelf": "  "}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
    let (status, body) = get_json("/api/shelf", state.clone()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["shelf"], shelf_a_str);

    let (status, body) = send_json(
        "PUT",
        "/api/shelf",
        state.clone(),
        &serde_json::json!({"shelf": shelf_b_str}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["shelf"], shelf_b_str);
    assert_eq!(body["live_running"], 0);

    let (status, body) = get_json("/api/projects", state.clone()).await;
    assert_eq!(status, StatusCode::OK);
    let projects = body["projects"].as_array().expect("projects array");
    assert_eq!(projects.len(), 1, "{body}");
    assert_eq!(projects[0]["id"], "other-book");
    assert_eq!(projects[0]["title"], "Other Book");

    // POST remains a compatible alias for the same handler.
    let (status, body) = send_json(
        "POST",
        "/api/shelf",
        state.clone(),
        &serde_json::json!({"shelf": shelf_a_str}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["shelf"], shelf_a_str);
    let (status, body) = get_json("/api/projects", state).await;
    assert_eq!(status, StatusCode::OK);
    let projects = body["projects"].as_array().expect("projects array");
    assert_eq!(projects.len(), 1, "{body}");
    assert_eq!(projects[0]["id"], "demo-book");
}

#[tokio::test]
async fn settings_key_never_leaks_and_clear_needs_confirm() {
    let shelf = fixture_shelf();
    let config = TempDir::new("config");
    let state = || state_for(&shelf, &config, None);
    let (status, body) = send_json(
        "PUT",
        "/api/settings/key",
        state(),
        &serde_json::json!({"field": "api_key", "value": "sekret-123"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["unchanged"], false);
    let (status, settings) = get_json("/api/settings", state()).await;
    assert_eq!(status, StatusCode::OK);
    let serialized = settings.to_string();
    assert!(
        !serialized.contains("sekret-123"),
        "secret leaked: {serialized}"
    );
    let api_key = settings["keys"]
        .as_array()
        .expect("keys")
        .iter()
        .find(|k| k["field"] == "api_key")
        .expect("api_key key view");
    assert_eq!(api_key["stored"], true);
    let (status, redacted) = get_json("/api/settings/redacted", state()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(redacted["api_key"], "••• hidden");
    assert!(!redacted.to_string().contains("sekret-123"));
    let (status, body) = send_json(
        "PUT",
        "/api/settings/key",
        state(),
        &serde_json::json!({"field": "api_key", "value": ""}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["unchanged"], true);
    let (status, _) = send_json(
        "POST",
        "/api/settings/key/clear",
        state(),
        &serde_json::json!({"field": "api_key"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, body) = send_json(
        "POST",
        "/api/settings/key/clear",
        state(),
        &serde_json::json!({"field": "api_key", "confirm": true}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    let (_, settings) = get_json("/api/settings", state()).await;
    let api_key = settings["keys"]
        .as_array()
        .expect("keys")
        .iter()
        .find(|k| k["field"] == "api_key")
        .expect("api_key key view");
    assert_eq!(api_key["stored"], false);
}

fn fixture_lexicon_shelf() -> TempDir {
    let shelf = TempDir::new("lex-shelf");
    let proj = shelf.path().join("demo-book");
    write(
        &proj.join("PROJECT.md"),
        "# Demo Book\n\nFixture.\n\n<!-- honya:data\n{\"target_language\":\"de\"}\nhonya:data -->\n",
    );
    let terms = serde_json::json!({
        "terms": [
            {"jp_term": "Alpha", "translated_term": "Alpha-DE", "category": "character", "id": "term-alpha"},
            {"jp_term": "Beta", "translated_term": "Beta-DE", "category": "concept", "id": "term-beta"},
        ]
    });
    write(
        &proj.join("GLOSSARY.md"),
        &format!(
            "# Glossar\n\n| 日本語 | Ziel | Romaji | Kategorie | Richtlinie | Nicht übersetzen | Verboten | Erstes Kapitel | Kontext/Hinweise |\n|--------|-----|--------|------|--------|---------|---------|-------|----------------|\n| Alpha | Alpha-DE | — | character | preferred | — | — | — | — |\n\n<!-- honya:data\n{}\nhonya:data -->\n",
            serde_json::to_string_pretty(&terms).expect("terms json")
        ),
    );
    let vol = proj.join("Vol_01");
    write(&vol.join("raw").join("ch_001.md"), PROSE);
    write(
        &vol.join("translated").join("ch_001.md"),
        "<!-- honya:chunks-total 1 -->\n<!-- honya:chunk 0 -->\n<!-- honya:review-needed -->\n> ⚠️ **[REVIEW NEEDED]** chunk 1\n>\n> เหตุผลจากผู้ตรวจ: drift\n\nProsa.\n",
    );
    write(
        &vol.join("review-reasons-01.json"),
        "{\"0\": \"drift reason\"}\n",
    );
    shelf
}

#[tokio::test]
async fn lexicon_glossary_root_save_merges_edits_deletes_and_inserts() {
    let shelf = fixture_lexicon_shelf();
    let config = TempDir::new("config");
    let state = || state_for(&shelf, &config, None);
    let (status, view) = get_json("/api/projects/demo-book/lexicon", state()).await;
    assert_eq!(status, StatusCode::OK, "body: {view}");
    let rows = view["glossary"].as_array().expect("glossary rows").clone();
    assert_eq!(rows.len(), 2, "rows: {rows:?}");
    let mut edited = rows.clone();
    edited[0]["target"] = serde_json::json!("Alpha-Edited");
    let beta_key = rows[1]["key"].as_str().expect("beta key").to_string();
    edited.retain(|r| r["key"] != beta_key);
    edited.push(serde_json::json!({
        "key": "new-1", "source": "Gamma", "target": "Gamma-DE", "category": "item",
        "policy": "preferred", "protected": false, "do_not_translate": false,
        "forbidden": "", "first_ch": "", "notes": "", "term_policy": "preferred",
        "context_rule": "",
    }));
    let (status, body) = send_json(
        "PUT",
        "/api/projects/demo-book/lexicon",
        state(),
        &serde_json::json!({"glossary": edited, "deleted_keys": [beta_key]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    let (status, view) = get_json("/api/projects/demo-book/lexicon", state()).await;
    assert_eq!(status, StatusCode::OK, "body: {view}");
    let rows = view["glossary"].as_array().expect("glossary rows");
    let sources: Vec<&str> = rows.iter().filter_map(|r| r["source"].as_str()).collect();
    assert!(sources.contains(&"Alpha"), "rows: {rows:?}");
    assert!(sources.contains(&"Gamma"), "rows: {rows:?}");
    assert!(!sources.contains(&"Beta"), "beta must be deleted: {rows:?}");
    let alpha = rows
        .iter()
        .find(|r| r["source"] == "Alpha")
        .expect("alpha row");
    assert_eq!(alpha["target"], "Alpha-Edited");
}

#[tokio::test]
async fn qa_approve_clears_flags_backs_up_sidecar_and_409s_while_running() {
    let shelf = fixture_lexicon_shelf();
    let config = TempDir::new("config");
    let state = || state_for(&shelf, &config, None);
    let proj = shelf.path().join("demo-book");
    let tra_path = proj.join("Vol_01").join("translated").join("ch_001.md");
    let reasons_path = proj.join("Vol_01").join("review-reasons-01.json");
    let (status, case) = get_json("/api/projects/demo-book/chapters/1/1/case", state()).await;
    assert_eq!(status, StatusCode::OK, "body: {case}");
    assert_eq!(case["has_flags"], true);
    write_live_lock(&proj);
    let (status, _) = send_json(
        "POST",
        "/api/projects/demo-book/chapters/1/1/approve",
        state(),
        &Value::Object(Default::default()),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    std::fs::remove_file(proj.join(".honya.lock")).expect("remove lock");
    let (status, body) = send_json(
        "POST",
        "/api/projects/demo-book/chapters/1/1/approve",
        state(),
        &Value::Object(Default::default()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    let translated = std::fs::read_to_string(&tra_path).expect("translated");
    assert!(!translated.contains("review-needed"), "{translated}");
    assert!(!translated.contains("REVIEW NEEDED"), "{translated}");
    assert!(translated.contains("Prosa."), "{translated}");
    assert!(!reasons_path.exists());
    assert!(
        proj.join("Vol_01")
            .join("review-reasons-01.json.cleared.bak")
            .is_file()
    );
}

#[cfg(unix)]
#[tokio::test]
async fn post_run_refuses_while_running_and_reports_fast_exit() {
    let shelf = fixture_shelf();
    let config = TempDir::new("config");
    let state = || state_for(&shelf, &config, None);
    let proj = shelf.path().join("demo-book");
    write_live_lock(&proj);
    let (status, body) = send_json(
        "POST",
        "/api/projects/demo-book/run",
        state(),
        &serde_json::json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "body: {body}");
    std::fs::remove_file(proj.join(".honya.lock")).expect("remove lock");
    let fast = state_for(&shelf, &config, None).with_cli_bin(PathBuf::from("/bin/true"));
    let (status, body) = send_json(
        "POST",
        "/api/projects/demo-book/run",
        fast,
        &serde_json::json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "body: {body}");
    assert!(
        body["error"]
            .as_str()
            .unwrap_or_default()
            .contains("exited at once"),
        "body: {body}"
    );
}
