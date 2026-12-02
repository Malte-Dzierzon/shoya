//! completeness_tests (moved verbatim from `app/mod.rs`; behavior unchanged).

use crate::app::progress::chapter_complete_on_disk;
use crate::model::AppConfig;
use crate::workspace::{Workspace, translation};

fn temp_ws(tag: &str) -> (std::path::PathBuf, Workspace) {
    let base =
        std::env::temp_dir().join(format!("honya_complete_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let ws = Workspace::new(base.clone(), 1);
    (base, ws)
}

/// Partial translated files can scan as `Done`; chunk markers decide completeness.
#[tokio::test]
async fn partial_chapter_is_incomplete_until_every_chunk_is_committed() {
    let (base, ws) = temp_ws("partial");
    let cfg = AppConfig {
        chunk_target_tokens: 4,
        chunk_hard_cap_tokens: 8,
        ..AppConfig::default()
    };
    // Eight distinct ~350-token paragraphs: above the short-chapter
    // rule (≤2200 tokens or ≤6 paragraphs stays whole) so the fixture
    // still spans several chunks at this tiny budget.
    let raw = format!(
        "# 第一章\n\n{}",
        (1..=8)
            .map(|i| format!("第{i}文目。{}", "つづきのぶんしょうです。".repeat(25)))
            .collect::<Vec<_>>()
            .join("\n\n")
    );
    translation::write_raw(&ws, 1, &raw).unwrap();
    let chunks = crate::agents::chunk::chunk_chapter(
        &raw,
        cfg.chunk_target_tokens,
        cfg.chunk_hard_cap_tokens,
    );
    assert!(chunks.len() >= 3, "fixture must produce several chunks");

    assert!(!chapter_complete_on_disk(&ws, 1, &cfg));

    translation::append_chunk(&ws, 1, 0, "ประโยคแรก")
        .await
        .unwrap();
    assert!(
        !chapter_complete_on_disk(&ws, 1, &cfg),
        "a chapter missing chunks must not read as complete"
    );

    for c in &chunks[1..] {
        translation::append_chunk(&ws, 1, c.index as u32, "ประโยค")
            .await
            .unwrap();
    }
    assert!(
        chapter_complete_on_disk(&ws, 1, &cfg),
        "all chunks committed → complete"
    );

    let _ = std::fs::remove_dir_all(&base);
}

/// An empty / no-prose chapter has nothing outstanding (avoids queueing it forever).
#[test]
fn empty_raw_is_trivially_complete() {
    let (base, ws) = temp_ws("empty");
    translation::write_raw(&ws, 1, "   ").unwrap();
    assert!(chapter_complete_on_disk(&ws, 1, &AppConfig::default()));
    let _ = std::fs::remove_dir_all(&base);
}