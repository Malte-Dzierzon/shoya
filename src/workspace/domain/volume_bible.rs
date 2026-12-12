//! Two-stage volume prescan (TEIL 1): per-chapter digest map + 40-line volume bible.
//!
//! Map: one fast-orchestrator chat per raw chapter → ultra-compact JSON digest,
//! merged into `Vol_NN/digests.json` (resumable: chapters already present are
//! skipped, file written atomically). Reduce: a single refine-model call over
//! all digests → `Vol_NN/VOLUME_BIBLE.md` (max 40 lines, atomic write).
//!
//! The bible is consumed as a STATIC system-prompt prefix (directly after
//! STYLE.md, see `agents::prompts::with_style_bible_block`) so the KV-cache
//! stays stable for the whole volume.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::task::JoinSet;

use crate::llm::client::LlmClient;
use crate::llm::structured::strip_fences;
use crate::llm::{ChatRequest, Message};
use crate::model::ModelSet;

use crate::workspace::Workspace;
use crate::workspace::data_block;

/// Max lines of the written `VOLUME_BIBLE.md`.
const BIBLE_MAX_LINES: usize = 40;
/// Bounded map fan-out (JoinSet + Semaphore pattern); `ensure_volume_bible`
/// takes no config, so the width is a constant, not `parallel_workers`.
const MAP_WORKERS: usize = 4;
/// Raw chapter chars sent per map call (keeps the fast-model call cheap).
const MAP_CLIP_CHARS: usize = 6000;

/// Ultra-compact per-chapter digest produced by the map pass.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ChapterDigest {
    pub chapter: u32,
    pub summary_3_sentences: String,
    pub entities: Vec<String>,
    pub persona_shifts: Vec<String>,
}

fn vol_dir(ws: &Workspace, vol: u32) -> PathBuf {
    ws.root.join(format!("Vol_{vol:02}"))
}

fn bible_path(ws: &Workspace, vol: u32) -> PathBuf {
    vol_dir(ws, vol).join("VOLUME_BIBLE.md")
}

fn digests_path(ws: &Workspace, vol: u32) -> PathBuf {
    vol_dir(ws, vol).join("digests.json")
}

fn raw_path(ws: &Workspace, vol: u32, chapter: u32) -> PathBuf {
    vol_dir(ws, vol)
        .join("raw")
        .join(format!("ch_{chapter:03}.md"))
}

/// Raw chapter numbers (`raw/ch_NNN.md`), ascending.
fn raw_chapters(ws: &Workspace, vol: u32) -> Vec<u32> {
    let mut numbers = Vec::new();
    let Ok(entries) = std::fs::read_dir(vol_dir(ws, vol).join("raw")) else {
        return numbers;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if let Some(num) = name
            .strip_prefix("ch_")
            .and_then(|s| s.strip_suffix(".md"))
            .and_then(|s| s.parse::<u32>().ok())
        {
            numbers.push(num);
        }
    }
    numbers.sort_unstable();
    numbers.dedup();
    numbers
}

fn load_digests(path: &Path) -> BTreeMap<u32, ChapterDigest> {
    data_block::read_json_or_default(path)
}

/// Contents of `Vol_NN/VOLUME_BIBLE.md`, or `""` when no prescan ran yet.
pub fn volume_bible_text(ws: &Workspace, vol: u32) -> String {
    std::fs::read_to_string(bible_path(ws, vol)).unwrap_or_default()
}

const MAP_SYSTEM: &str = "You are a volume prescan mapper. Reply with ONLY a single ultra-compact JSON object, no fences, no commentary: {\"chapter\":N,\"summary_3_sentences\":string,\"entities\":[names/terms, max 8],\"persona_shifts\":[identity/role changes, max 4]}.";

const REDUCE_SYSTEM: &str = "You condense chapter digests into VOLUME_BIBLE.md: at most 40 lines total. Cover the central arc, factions/paths, key names, and identity shifts. Plain Markdown, short bullets, no preamble. Reply with ONLY the file body.";

fn parse_digest(chapter: u32, raw: &str, content: &str) -> ChapterDigest {
    let cleaned = strip_fences(content.trim()).trim();
    // Tolerate leading/trailing prose around the JSON object.
    let sliced = match (cleaned.find('{'), cleaned.rfind('}')) {
        (Some(a), Some(b)) if b >= a => &cleaned[a..=b],
        _ => cleaned,
    };
    if let Ok(mut d) = serde_json::from_str::<ChapterDigest>(sliced) {
        d.chapter = chapter;
        return d;
    }
    // Degraded path: never fail the prescan on one unparsable chapter.
    ChapterDigest {
        chapter,
        summary_3_sentences: raw.chars().take(500).collect::<String>().trim().to_string(),
        entities: Vec::new(),
        persona_shifts: Vec::new(),
    }
}

fn fallback_bible(vol: u32, digests: &BTreeMap<u32, ChapterDigest>) -> String {
    let mut lines = vec![format!("# Volume {vol} Bible")];
    for d in digests.values() {
        lines.push(format!("- Ch {}: {}", d.chapter, d.summary_3_sentences));
        if !d.entities.is_empty() {
            lines.push(format!("  Names: {}", d.entities.join(", ")));
        }
        if !d.persona_shifts.is_empty() {
            lines.push(format!("  Shifts: {}", d.persona_shifts.join("; ")));
        }
    }
    lines.truncate(BIBLE_MAX_LINES);
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

/// Build the bible for `vol` when missing. Returns `true` when the bible file
/// was created by this call, `false` when it already existed (no model calls)
/// or there is nothing to scan (< 2 raw chapters).
pub async fn ensure_volume_bible(
    ws: &Workspace,
    vol: u32,
    models: &ModelSet,
    client: Arc<dyn LlmClient>,
) -> anyhow::Result<bool> {
    let bible = bible_path(ws, vol);
    if bible.is_file() {
        return Ok(false);
    }
    let chapters = raw_chapters(ws, vol);
    if chapters.len() < 2 {
        return Ok(false);
    }
    let digests_file = digests_path(ws, vol);
    let mut digests = load_digests(&digests_file);

    // Map pass: one fast-orchestrator call per missing chapter, JoinSet +
    // Semaphore bounded fan-out. Each task holds an `Arc` clone, which is
    // `'static` without any lifetime extension.
    // M6: bible prescan is background — map tasks yield to chunk translation.
    let sched_key = client.scheduler_key();
    let sem = Arc::new(tokio::sync::Semaphore::new(MAP_WORKERS));
    let fast_model = models.orchestrator.model.clone();
    let fast_reasoning = models.orchestrator.reasoning_param();
    let mut set: JoinSet<(u32, ChapterDigest)> = JoinSet::new();
    for ch in chapters
        .iter()
        .copied()
        .filter(|ch| !digests.contains_key(ch))
    {
        let Ok(text) = std::fs::read_to_string(raw_path(ws, vol, ch)) else {
            continue;
        };
        let clipped =
            crate::agents::context::excerpt::stratified_excerpt(&text, MAP_CLIP_CHARS).text;
        let model = fast_model.clone();
        let reasoning = fast_reasoning.clone();
        let sem = Arc::clone(&sem);
        let clipped_fallback = clipped.clone();
        let sched_key_task = sched_key.clone();
        let task_client = Arc::clone(&client);
        set.spawn(async move {
            // Any failure (permit/chat) degrades to the raw-excerpt fallback —
            // the prescan never fails on a single chapter.
            let digest: Option<ChapterDigest> = async move {
                let _permit = sem.acquire_owned().await.ok()?;
                // M6 background lane: wait while chunk translation runs.
                let _bg = crate::llm::client::scheduler_for(&sched_key_task)
                    .acquire(crate::llm::client::Lane::Background)
                    .await;
                let req = ChatRequest {
                    model,
                    messages: vec![
                        Message::system(MAP_SYSTEM),
                        Message::user(format!(
                            "MAP_DIGEST\nChapter {ch} of volume {vol} (reply with ONLY the JSON object):\n{clipped}"
                        )),
                    ],
                    temperature: Some(0.2),
                    max_tokens: Some(400),
                    reasoning,
                    debug_scope: Some(crate::debug_bus::DebugScope::new("volume-bible")),
                    ..ChatRequest::default()
                };
                // `task_client` is an owned `Arc` clone: `'static` by value.
                let resp = task_client.chat(&req).await.ok()?;
                let content = resp
                    .choices
                    .first()
                    .and_then(|c| c.message.content.clone())
                    .unwrap_or_default();
                Some(parse_digest(ch, &clipped, &content))
            }
            .await;
            (ch, digest.unwrap_or_else(|| parse_digest(ch, &clipped_fallback, "")))
        });
    }
    while let Some(joined) = set.join_next().await {
        // `Err` (task panic/cancel) drops that chapter; the rest still merge.
        if let Ok((ch, digest)) = joined
            && ch != 0
        {
            digests.insert(ch, digest);
        }
    }
    if digests.is_empty() {
        return Ok(false);
    }
    data_block::atomic_write_json(&digests_file, &digests)?;

    // Reduce pass: single call through the refine model (falls back to the
    // orchestrator model when the refine slot is empty) over all digests.
    let reduce_model = if models.refine.model.trim().is_empty() {
        &models.orchestrator
    } else {
        &models.refine
    };
    let digest_json = serde_json::to_string_pretty(&digests).unwrap_or_default();
    let req = ChatRequest {
        model: reduce_model.model.clone(),
        messages: vec![
            Message::system(REDUCE_SYSTEM),
            Message::user(format!(
                "REDUCE_BIBLE\nVolume {vol} chapter digests (JSON):\n{digest_json}"
            )),
        ],
        temperature: Some(0.3),
        max_tokens: Some(1200),
        reasoning: reduce_model.reasoning_param(),
        debug_scope: Some(crate::debug_bus::DebugScope::new("volume-bible")),
        ..ChatRequest::default()
    };
    // M6: reduce is background too.
    let _bg = crate::llm::client::background_guard(client.as_ref()).await;
    let resp = client.chat(&req).await?;
    let body = resp
        .choices
        .first()
        .and_then(|c| c.message.content.clone())
        .unwrap_or_default();
    let body = body.trim();
    let body = if body.is_empty() {
        fallback_bible(vol, &digests)
    } else {
        let mut out: String = body
            .lines()
            .take(BIBLE_MAX_LINES)
            .collect::<Vec<_>>()
            .join("\n");
        out.push('\n');
        out
    };
    data_block::atomic_write(&bible, &body)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use async_trait::async_trait;

    use crate::llm::client::{LlmClient, Result as LlmResult};
    use crate::llm::{ChatResponse, Choice, ResponseMessage};

    static TAG_COUNTER: AtomicU64 = AtomicU64::new(0);

    /// Counting mock: map calls (tagged `MAP_DIGEST`) return per-chapter JSON,
    /// reduce calls (tagged `REDUCE_BIBLE`) return `reduce_lines` lines.
    struct CountingClient {
        map_calls: AtomicUsize,
        reduce_calls: AtomicUsize,
        reduce_lines: usize,
    }

    impl CountingClient {
        fn stop_with(content: String) -> ChatResponse {
            ChatResponse {
                id: Some("mock".to_string()),
                model: Some("honya/mock".to_string()),
                choices: vec![Choice {
                    index: 0,
                    message: ResponseMessage {
                        role: Some("assistant".to_string()),
                        content: Some(content),
                        tool_calls: None,
                    },
                    finish_reason: Some("stop".to_string()),
                }],
                usage: None,
                service_tier: None,
            }
        }
    }

    #[async_trait]
    impl LlmClient for CountingClient {
        async fn chat(&self, req: &ChatRequest) -> LlmResult<ChatResponse> {
            let body = req
                .messages
                .iter()
                .filter_map(|m| m.content.clone())
                .collect::<Vec<_>>()
                .join("\n");
            if body.contains("MAP_DIGEST") {
                self.map_calls.fetch_add(1, Ordering::SeqCst);
                let ch: u32 = body
                    .split("Chapter ")
                    .nth(1)
                    .and_then(|s| s.split_whitespace().next())
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0);
                let payload = serde_json::json!({
                    "chapter": ch,
                    "summary_3_sentences": format!("Chapter {ch} begins. Trouble follows. It ends on a hook."),
                    "entities": ["Alice", "North Gate"],
                    "persona_shifts": ["Bob drops his cover"]
                });
                Ok(Self::stop_with(payload.to_string()))
            } else {
                self.reduce_calls.fetch_add(1, Ordering::SeqCst);
                let lines: Vec<String> = (1..=self.reduce_lines)
                    .map(|i| format!("- bible line {i}"))
                    .collect();
                Ok(Self::stop_with(lines.join("\n")))
            }
        }
    }

    fn test_workspace(raws: &[(u32, &str)]) -> (Workspace, PathBuf) {
        let tag = TAG_COUNTER.fetch_add(1, Ordering::SeqCst);
        let root =
            std::env::temp_dir().join(format!("honya-bible-test-{}-{}", std::process::id(), tag));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Vol_01").join("raw")).unwrap();
        for (ch, text) in raws {
            std::fs::write(
                root.join("Vol_01")
                    .join("raw")
                    .join(format!("ch_{ch:03}.md")),
                text,
            )
            .unwrap();
        }
        (Workspace::new(root.clone(), 1), root)
    }

    #[tokio::test]
    async fn map_writes_digests_and_skips_present_chapters_on_resume() {
        let (ws, root) = test_workspace(&[(1, "raw one"), (2, "raw two")]);
        // Chapter 1 already digested: resume must not call the model for it.
        std::fs::write(
            root.join("Vol_01").join("digests.json"),
            serde_json::to_string(&serde_json::json!({
                "1": {"chapter": 1, "summary_3_sentences": "Old summary.",
                      "entities": ["Old"], "persona_shifts": []}
            }))
            .unwrap(),
        )
        .unwrap();
        let client = Arc::new(CountingClient {
            map_calls: AtomicUsize::new(0),
            reduce_calls: AtomicUsize::new(0),
            reduce_lines: 5,
        });
        let created = ensure_volume_bible(&ws, 1, &ModelSet::default(), client.clone())
            .await
            .unwrap();
        assert!(created);
        assert_eq!(
            client.map_calls.load(Ordering::SeqCst),
            1,
            "only ch 2 mapped"
        );
        assert_eq!(client.reduce_calls.load(Ordering::SeqCst), 1);
        let digests: BTreeMap<u32, ChapterDigest> = serde_json::from_str(
            &std::fs::read_to_string(root.join("Vol_01").join("digests.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            digests[&1].summary_3_sentences, "Old summary.",
            "resume keeps ch 1"
        );
        assert!(digests[&2].summary_3_sentences.contains("Chapter 2"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn reduce_truncates_bible_to_40_lines() {
        let (ws, root) = test_workspace(&[(1, "raw one"), (2, "raw two")]);
        let client = Arc::new(CountingClient {
            map_calls: AtomicUsize::new(0),
            reduce_calls: AtomicUsize::new(0),
            reduce_lines: 100,
        });
        assert!(
            ensure_volume_bible(&ws, 1, &ModelSet::default(), client.clone())
                .await
                .unwrap()
        );
        let bible = std::fs::read_to_string(root.join("Vol_01").join("VOLUME_BIBLE.md")).unwrap();
        assert!(
            bible.lines().count() <= 40,
            "got {} lines",
            bible.lines().count()
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn existing_bible_returns_false_without_model_calls() {
        let (ws, root) = test_workspace(&[(1, "raw one"), (2, "raw two")]);
        std::fs::write(root.join("Vol_01").join("VOLUME_BIBLE.md"), "# done\n").unwrap();
        let client = Arc::new(CountingClient {
            map_calls: AtomicUsize::new(0),
            reduce_calls: AtomicUsize::new(0),
            reduce_lines: 5,
        });
        assert!(
            !ensure_volume_bible(&ws, 1, &ModelSet::default(), client.clone())
                .await
                .unwrap()
        );
        assert_eq!(client.map_calls.load(Ordering::SeqCst), 0);
        assert_eq!(client.reduce_calls.load(Ordering::SeqCst), 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn fewer_than_two_chapters_returns_false() {
        let (ws, root) = test_workspace(&[(1, "only one")]);
        let client = Arc::new(CountingClient {
            map_calls: AtomicUsize::new(0),
            reduce_calls: AtomicUsize::new(0),
            reduce_lines: 5,
        });
        assert!(
            !ensure_volume_bible(&ws, 1, &ModelSet::default(), client.clone())
                .await
                .unwrap()
        );
        assert_eq!(client.map_calls.load(Ordering::SeqCst), 0);
        let _ = std::fs::remove_dir_all(&root);
    }
}
