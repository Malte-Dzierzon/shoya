//! M9 integration pin: one test per M1–M8 milestone through the public API.
//!
//! Unit halves live next to the code (notably `pipeline/tests.rs` mock-provider
//! suites and the `aimd`/`markers`/`risk`/`budget`/`rate_limit` module tests).
//! These tests run the same paths from outside the crate: sandbox temp dirs
//! only (the `cfg(test)` config sandbox keeps `~/.config/honya` untouched),
//! temp dirs removed afterwards, no network, no secrets.

use shoya::agents::aimd::AimdLimiter;
use shoya::agents::audit::audit_translation_mechanical;
use shoya::agents::budget::TokenBudgetManager;
use shoya::llm::client::{Lane, LlmClient, scheduler_for};
use shoya::llm::{ChatRequest, ChatResponse};
use shoya::model::{GlossaryTerm, TargetLanguage};
use shoya::workspace::translation::{
    ChunkResumeKey, hash_verified_clean_indices, read_review_reason, source_chunk_hash,
    source_hash_marker, total_chunks_in, write_review_reason,
};
use shoya::workspace::{Workspace, io::data_block, volume_bible};

fn sandbox_ws(tag: &str) -> (Workspace, std::path::PathBuf) {
    let base = std::env::temp_dir().join(format!("shoya_m9_{tag}_{}", std::process::id()));
    let ws = Workspace::new(base.clone(), 1);
    std::fs::create_dir_all(&ws.vol_dir).expect("sandbox vol dir builds");
    (ws, base)
}

/// M1 (telemetry): the review-reason sidecar — the durable JSON half of the
/// per-chunk record — round-trips through versioned JSON with chunk keys.
#[test]
fn m1_review_reason_sidecar_schema_round_trip() {
    let (ws, base) = sandbox_ws("m1");
    assert_eq!(read_review_reason(&ws, 3, 0), "");
    write_review_reason(&ws, 3, 0, "meaning drift on さくら").expect("sidecar writes");
    write_review_reason(&ws, 3, 2, "second flag").expect("sidecar writes");
    assert_eq!(read_review_reason(&ws, 3, 0), "meaning drift on さくら");
    assert_eq!(read_review_reason(&ws, 3, 1), "");
    // On-disk shape stays a plain JSON string map (golden schema).
    let raw =
        std::fs::read_to_string(ws.vol_dir.join("review-reasons-03.json")).expect("sidecar file");
    let map: std::collections::BTreeMap<String, String> =
        serde_json::from_str(&raw).expect("sidecar is JSON");
    assert_eq!(
        map.get("0").map(String::as_str),
        Some("meaning drift on さくら")
    );
    let _ = std::fs::remove_dir_all(&base);
}

/// M2 (scheduler): AIMD stays bounded and contention-serializes through the
/// public API — the property the bounded dispatcher relies on.
#[test]
fn m2_aimd_public_api_never_loses_updates() {
    use std::sync::{Arc, Barrier};
    let limiter = Arc::new(AimdLimiter::new(8));
    let barrier = Arc::new(Barrier::new(8));
    let handles: Vec<_> = (0..8)
        .map(|_| {
            let (limiter, barrier) = (Arc::clone(&limiter), Arc::clone(&barrier));
            std::thread::spawn(move || {
                barrier.wait();
                let _ = limiter.on_pressure();
            })
        })
        .collect();
    for h in handles {
        let _ = h.join();
    }
    while limiter.on_pressure().is_some() {}
    assert_eq!(limiter.slots(), 1);
    for _ in 0..28 {
        let _ = limiter.on_clean_chunk();
    }
    assert_eq!(limiter.slots(), 8, "recovers to max, never above");
}

/// M3 (checkpoint): editing one chunk's source invalidates exactly that chunk.
#[test]
fn m3_source_edit_invalidates_only_that_chunk() {
    let lang = TargetLanguage::German;
    let key = |idx: u32| ChunkResumeKey {
        chunk_index: idx,
        translator_model: "model-a",
        style_fingerprint: "style-a",
        target_language: lang,
        source_code: "ja",
        effort: "",
        prompt_version: "prompt-a",
    };
    let h0 = source_chunk_hash("s0", &key(0));
    let h1 = source_chunk_hash("s1", &key(1));
    let text = format!(
        "<!-- honya:chunks-total 3 -->\n<!-- honya:chunk 0 -->\n{}\nt0\n<!-- honya:chunk 1 -->\n{}\nt1\n<!-- honya:chunk 2 -->\nt2\n",
        source_hash_marker(0, &h0),
        source_hash_marker(1, &h1),
    );
    assert_eq!(total_chunks_in(&text), Some(3));
    let clean = hash_verified_clean_indices(
        &text,
        &[(0, "s0"), (1, "s1 edited"), (2, "s2")],
        "model-a",
        "style-a",
        lang,
        "ja",
        "",
        "prompt-a",
    );
    assert_eq!(clean, std::collections::BTreeSet::from([0]));
}

/// M4 (snapshot): one load serves chunk-filtered views from memory — files
/// deleted afterwards must not change the answers.
#[test]
fn m4_snapshot_serves_views_after_files_vanish() {
    use shoya::agents::pipeline::snapshot::ChapterContextSnapshot;
    let (ws, base) = sandbox_ws("m4");
    let glossary = serde_json::json!({"terms": [
        {"jp_term": "聖剣", "translated_term": "Holy Sword"},
        {"jp_term": "王都", "translated_term": "Royal Capital"},
    ]});
    data_block::write_with_data(&ws.glossary_md(), "# G", &glossary).expect("glossary writes");
    let snap = ChapterContextSnapshot::load(&ws, TargetLanguage::German, 1);
    let hits = snap.glossary_terms_for_chunk("スバルは聖剣を抜いた。", 80);
    assert!(hits.iter().any(|t| t.jp_term == "聖剣"));
    assert!(!hits.iter().any(|t| t.jp_term == "王都"));
    std::fs::remove_file(ws.glossary_md()).expect("fixture removed");
    let again = snap.glossary_terms_for_chunk("王都は遠い。", 80);
    assert!(
        again.iter().any(|t| t.jp_term == "王都"),
        "served from memory"
    );
    let _ = std::fs::remove_dir_all(&base);
}

/// M5 (selective review): the mechanical guard — the fail-open signal source
/// the risk gate reads — flags empty output and clears clean drafts.
#[test]
fn m5_guard_flags_empty_and_clears_clean() {
    let term = GlossaryTerm {
        jp_term: "約束".to_string(),
        translated_term: "Versprechen".to_string(),
        romaji: None,
        category: None,
        gloss: None,
        policy: None,
        forbidden_translations: Vec::new(),
        context_rule: None,
        protected: None,
        do_not_translate: None,
        first_seen_chapter: None,
        ..Default::default()
    };
    let terms = [term];
    let empty = audit_translation_mechanical(TargetLanguage::German, "約束を守る。", "", &terms);
    assert!(!empty.is_empty(), "blank output must route to review");
    let clean = audit_translation_mechanical(
        TargetLanguage::German,
        "今日は良い天気だ。",
        "Heute ist schönes Wetter.",
        &terms,
    );
    assert!(
        clean.is_empty(),
        "clean draft carries no findings: {clean:?}"
    );
}

/// M6 (provider scheduler): pressure records per-provider backoff and both
/// lanes still admit — translation first, background without deadlock.
/// Separate registry keys keep the admission half free of the recorded gate
/// so the test never sleeps on a `Retry-After`.
#[tokio::test]
async fn m6_pressure_backs_off_but_lanes_still_admit() {
    let pressured = scheduler_for("m9-integration-pressured");
    let wait = pressured.note_rate_limited(30);
    assert!(wait > 0, "Retry-After feeds back a wait");
    assert!(pressured.retry_after_secs() > 0);
    // Admission never deadlocks (ordering, not starvation): a fresh key has
    // no gate, so both lanes admit immediately.
    let sched = scheduler_for("m9-integration-admit");
    drop(sched.acquire(Lane::Translation).await);
    drop(sched.acquire(Lane::Background).await);
}

/// M7 (no `unsafe` client): the bible path shares the client over `Arc` —
/// concurrent reads and a no-op ensure (existing bible, <2 chapters) agree.
/// A local stub stands in for the `cfg(test)`-only mock: the point is the
/// `Arc<dyn LlmClient>` boundary, never called on this path.
struct NeverCalledClient;

#[async_trait::async_trait]
impl LlmClient for NeverCalledClient {
    async fn chat(&self, _req: &ChatRequest) -> shoya::llm::client::Result<ChatResponse> {
        Err(shoya::llm::client::LlmError::Canceled)
    }
}

/// M7 (no `unsafe` client): the bible path shares the client over `Arc` —
/// concurrent reads and a no-op ensure (existing bible, <2 chapters) agree.
#[tokio::test]
async fn m7_bible_path_is_arc_shared_and_concurrent() {
    use shoya::model::ModelSet;
    let (ws, base) = sandbox_ws("m7");
    std::fs::write(ws.vol_dir.join("VOLUME_BIBLE.md"), "# Bible\n- arc\n").expect("bible writes");
    assert_eq!(volume_bible::volume_bible_text(&ws, 1), "# Bible\n- arc\n");
    let client: std::sync::Arc<dyn LlmClient> = std::sync::Arc::new(NeverCalledClient);
    let created = volume_bible::ensure_volume_bible(
        &ws,
        1,
        &ModelSet::default(),
        client,
        std::time::Duration::from_secs(120),
    )
    .await
    .expect("ensure never fails on existing bible");
    assert!(!created, "existing bible means no model calls");
    let handles: Vec<_> = (0..8)
        .map(|_| {
            let root = base.clone();
            std::thread::spawn(move || {
                let ws = Workspace::new(root, 1);
                volume_bible::volume_bible_text(&ws, 1)
            })
        })
        .collect();
    for h in handles {
        assert_eq!(h.join().expect("thread joins"), "# Bible\n- arc\n");
    }
    let _ = std::fs::remove_dir_all(&base);
}

/// M8 (token budget): measured usage advises a chunk target that never
/// exceeds the hard cap — the adaptive-sizing contract.
#[test]
fn m8_measured_usage_advises_within_hard_cap() {
    let mut mgr = TokenBudgetManager::new();
    assert_eq!(mgr.propose_chunk_target("m", 1000, 1200, 200, false), 1000);
    for _ in 0..10 {
        mgr.observe_counts("m", 1500, 900);
    }
    let advised = mgr.propose_chunk_target("m", 1000, 1200, 200, false);
    assert!(advised <= 1200, "never exceeds hard cap: {advised}");
    assert!(mgr.predicted_prompt("m").is_some());
    assert!(mgr.predicted_completion("m").is_some());
}
