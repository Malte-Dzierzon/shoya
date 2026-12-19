//! Two-stage volume prescan (TEIL 1): per-chapter digest map + 40-line volume bible.
//!
//! Map: one fast-orchestrator chat per raw chapter → ultra-compact JSON digest,
//! merged into `Vol_NN/digests.json` (resumable: chapters whose stored
//! `source_hash` still matches the raw text are skipped, file written
//! atomically). The envelope also stores a fingerprint over all chapter
//! source hashes + the digest version, so a changed/added/removed chapter
//! (or a legacy file without fingerprint) re-runs the reduce instead of
//! accepting a stale bible. Digests are persisted incrementally during
//! the map pass under the OLD fingerprint (a failed reduce re-reduces
//! but never re-maps finished chapters); only the new fingerprint is
//! persisted after the bible write succeeded, so a failed reduce cannot
//! mark a stale bible fresh. Reduce: a single refine-model call over
//! all digests →
//! `Vol_NN/VOLUME_BIBLE.md` (max 40 lines, atomic write).
//!
//! The bible is consumed as a STATIC system-prompt prefix (directly after
//! STYLE.md, see `agents::prompts::with_style_bible_block`) so the KV-cache
//! stays stable for the whole volume.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tokio::task::JoinSet;

use crate::llm::client::LlmClient;
use crate::llm::structured::strip_fences;
use crate::llm::translation_memory::hash_fields;
use crate::llm::{ChatRequest, Message};
use crate::model::{CanonTier, MemoryMeta, ModelSet, Provenance, TargetLanguage, profile_for};

use crate::workspace::Workspace;
use crate::workspace::io::data_block;

/// Max lines of the written `VOLUME_BIBLE.md`.
const BIBLE_MAX_LINES: usize = 40;
/// Bounded map fan-out (JoinSet + Semaphore pattern); `ensure_volume_bible`
/// takes no config, so the width is a constant, not `parallel_workers`.
/// 8 since the P1 presync-economy slice (bus: 274 map calls / 690s wall
/// at width 4); the background lane still throttles against translation.
const MAP_WORKERS: usize = 8;
/// Raw chapter chars sent per map call (keeps the fast-model call cheap).
const MAP_CLIP_CHARS: usize = 6000;
/// On-disk digest format version, stored in `digests.json` and bound into
/// the fingerprint (same pattern as the TM `prompt_version` salt): bumping
/// it invalidates every stored digest and bible exactly once.
const DIGEST_VERSION: u32 = 1;

/// Ultra-compact per-chapter digest produced by the map pass.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ChapterDigest {
    pub chapter: u32,
    pub summary_3_sentences: String,
    pub entities: Vec<String>,
    pub persona_shifts: Vec<String>,
    #[serde(default)]
    pub source_hash: String,
    /// Hierarchical memory mark (Roadmap 5.1): a digest is chapter-tier,
    /// model-derived working knowledge.
    #[serde(default, skip_serializing_if = "MemoryMeta::is_unset")]
    pub memory: MemoryMeta,
}

/// `digests.json` envelope: format version + fingerprint over every chapter
/// source hash. Legacy flat maps (`{"1": {...}}`) deserialize to the default
/// (version 0, no fingerprint, no chapters) and are therefore rebuilt once.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
struct DigestsFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    fingerprint: String,
    #[serde(default)]
    chapters: BTreeMap<u32, ChapterDigest>,
}

/// SHA-256 (via the TM `hash_fields` discipline) of one raw chapter's full
/// text: any source edit, not only edits inside the clipped map excerpt,
/// invalidates that chapter's digest.
fn chapter_source_hash(text: &str) -> String {
    hash_fields(&["shoya-bible-chapter-v1", text])
}

/// Envelope fingerprint over the digest version and every chapter's
/// (number, source hash) pair, in ascending chapter order.
fn digests_fingerprint(hashes: &BTreeMap<u32, String>) -> String {
    let mut owned: Vec<String> = vec![
        "shoya-bible-digests-v1".to_string(),
        DIGEST_VERSION.to_string(),
    ];
    for (ch, hash) in hashes {
        owned.push(ch.to_string());
        owned.push(hash.clone());
    }
    let fields: Vec<&str> = owned.iter().map(String::as_str).collect();
    hash_fields(&fields)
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

fn load_digests_file(path: &Path) -> DigestsFile {
    let mut file: DigestsFile = data_block::read_json_or_default(path);
    for digest in file.chapters.values_mut() {
        digest.memory.canon_tier = CanonTier::Chapter;
    }
    file
}

/// Contents of `Vol_NN/VOLUME_BIBLE.md`, or `""` when no prescan ran yet.
pub fn volume_bible_text(ws: &Workspace, vol: u32) -> String {
    std::fs::read_to_string(bible_path(ws, vol)).unwrap_or_default()
}

/// Fingerprint of the current hierarchical memory evidence for `vol`: the
/// stored digest content plus the volume bible text. Any digest or bible
/// rewrite changes this version, so speculative `Character`/`GlossaryTerm`
/// entries stamped with an older version can be invalidated without extra
/// model calls. Repeated reads of unchanged files are stable.
pub fn memory_version(ws: &Workspace, vol: u32) -> String {
    let digests = std::fs::read_to_string(digests_path(ws, vol)).unwrap_or_default();
    let bible = std::fs::read_to_string(bible_path(ws, vol)).unwrap_or_default();
    memory_version_from(&digests, &bible)
}

/// [`memory_version`] for the workspace's active volume.
pub fn current_memory_version(ws: &Workspace) -> String {
    let bible = std::fs::read_to_string(bible_path(ws, ws.volume_number())).unwrap_or_default();
    memory_version_with_bible(ws, &bible)
}

/// [`current_memory_version`] with the bible text already loaded: callers
/// that need the text itself (the chapter snapshot) read `VOLUME_BIBLE.md`
/// once per load instead of once for the version and once for the field.
/// The version hashes the same digests bytes plus the supplied bible bytes.
pub fn memory_version_with_bible(ws: &Workspace, bible: &str) -> String {
    let digests = std::fs::read_to_string(digests_path(ws, ws.volume_number())).unwrap_or_default();
    memory_version_from(&digests, bible)
}

fn memory_version_from(digests_json: &str, bible: &str) -> String {
    hash_fields(&["shoya-memory-version-v1", digests_json, bible])
}

const MAP_SYSTEM: &str = "You are a volume prescan mapper. Reply with ONLY a single ultra-compact JSON object, no fences, no commentary: {\"chapter\":N,\"summary_3_sentences\":string,\"entities\":[names/terms, max 8],\"persona_shifts\":[identity/role changes, max 4]}.";

const REDUCE_SYSTEM: &str = "You condense chapter digests into VOLUME_BIBLE.md: at most 40 lines total. Cover the central arc, factions/paths, key names, and identity shifts. Plain Markdown, short bullets, no preamble. Reply with ONLY the file body.";

/// Reduce system prompt (W3): the reply becomes VOLUME_BIBLE.md verbatim
/// (a project artifact), so it must be written in the target language;
/// the system instruction itself stays English-internal. The map pass
/// above stays English — digests.json is an internal cache, not prose.
fn reduce_system_for(target_language: TargetLanguage) -> String {
    let profile = profile_for(target_language.code());
    format!(
        "{REDUCE_SYSTEM} Write the bible body in {} ({}), the project's target language.",
        profile.label_en, profile.label_native
    )
}

fn parse_digest(chapter: u32, raw: &str, content: &str) -> ChapterDigest {
    let cleaned = strip_fences(content.trim()).trim();
    // Tolerate leading/trailing prose around the JSON object.
    let sliced = match (cleaned.find('{'), cleaned.rfind('}')) {
        (Some(a), Some(b)) if b >= a => &cleaned[a..=b],
        _ => cleaned,
    };
    let chapter_memory = MemoryMeta {
        provenance: Provenance::Vermutung,
        canon_tier: CanonTier::Chapter,
        ..MemoryMeta::default()
    };
    if let Ok(mut d) = serde_json::from_str::<ChapterDigest>(sliced) {
        d.chapter = chapter;
        if d.memory.is_unset() {
            d.memory = chapter_memory.clone();
        } else {
            d.memory.canon_tier = CanonTier::Chapter;
        }
        return d;
    }
    // Degraded path: never fail the prescan on one unparsable chapter.
    ChapterDigest {
        chapter,
        summary_3_sentences: raw.chars().take(500).collect::<String>().trim().to_string(),
        entities: Vec::new(),
        persona_shifts: Vec::new(),
        source_hash: String::new(),
        memory: chapter_memory,
    }
}

fn fallback_bible(
    vol: u32,
    digests: &BTreeMap<u32, ChapterDigest>,
    target_language: TargetLanguage,
) -> String {
    let labels = crate::model::artifact_labels_for(target_language.code());
    let mut lines = vec![format!("# {} {vol}", labels.volume_title)];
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

/// Build the bible for `vol` when missing or stale. Returns `true` when the
/// bible file was (re)created by this call, `false` when the fingerprint in
/// `digests.json` still matches every raw chapter (no model calls) or there
/// is nothing to scan (< 2 raw chapters). A bible without a matching
/// fingerprint — including legacy flat `digests.json` files — is stale and
/// rebuilt once; that one-time rebuild is the accepted KV-cache cost.
pub async fn ensure_volume_bible(
    ws: &Workspace,
    vol: u32,
    models: &ModelSet,
    client: Arc<dyn LlmClient>,
    background_timeout: Duration,
) -> anyhow::Result<bool> {
    let chapters = raw_chapters(ws, vol);
    if chapters.len() < 2 {
        return Ok(false);
    }
    // Carry the hash-pass texts into the map pass below (R9.3) instead of
    // re-reading (and re-hashing) every missing chapter. The texts live
    // only for this call, bounded by the volume's raw size.
    let mut texts: BTreeMap<u32, String> = BTreeMap::new();
    let mut hashes: BTreeMap<u32, String> = BTreeMap::new();
    for ch in &chapters {
        if let Ok(text) = std::fs::read_to_string(raw_path(ws, vol, *ch)) {
            hashes.insert(*ch, chapter_source_hash(&text));
            texts.insert(*ch, text);
        }
    }
    let current_fingerprint = digests_fingerprint(&hashes);
    let digests_file = digests_path(ws, vol);
    let stored = load_digests_file(&digests_file);
    let fingerprint_fresh = stored.version == DIGEST_VERSION
        && !stored.fingerprint.is_empty()
        && stored.fingerprint == current_fingerprint;
    // Captured before the partial move below: incremental map-pass writes
    // (S1) must carry this OLD fingerprint so `fingerprint_fresh` stays
    // false until a successful reduce stores the new one.
    let stored_fingerprint = stored.fingerprint.clone();
    // Only digests whose source hash still matches survive; everything else
    // (changed, legacy/unhashed, removed chapters) is remapped below.
    let mut digests: BTreeMap<u32, ChapterDigest> = stored
        .chapters
        .into_iter()
        .filter(|(ch, d)| hashes.get(ch) == Some(&d.source_hash) && !d.source_hash.is_empty())
        .collect();
    let bible = bible_path(ws, vol);
    if bible.is_file() && fingerprint_fresh && digests.len() == hashes.len() {
        return Ok(false);
    }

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
        // R9.3: reuse the hash-pass text (and its hash) — no second read.
        let Some(text) = texts.get(&ch) else {
            continue;
        };
        let source_hash = hashes
            .get(&ch)
            .cloned()
            .unwrap_or_else(|| chapter_source_hash(text));
        let clipped =
            crate::agents::context::excerpt::stratified_excerpt(text, MAP_CLIP_CHARS).text;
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
                // M6 background lane: wait while chunk translation runs,
                // bounded by `background_timeout` (`?` degrades to the
                // raw-excerpt fallback below like any other failure).
                let _bg = crate::llm::client::scheduler_for(&sched_key_task)
                    .acquire_timeout(crate::llm::client::Lane::Background, background_timeout)
                    .await?;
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
                    ..ChatRequest::default()
                };
                // `task_client` is an owned `Arc` clone: `'static` by value.
                let resp = crate::debug::calls::with_scope(
                    Some(crate::debug::bus::DebugScope::new("volume-bible")),
                    task_client.chat(&req),
                )
                .await
                .ok()?;
                let content = resp
                    .choices
                    .first()
                    .and_then(|c| c.message.content.clone())
                    .unwrap_or_default();
                Some(parse_digest(ch, &clipped, &content))
            }
            .await;
            let mut digest =
                digest.unwrap_or_else(|| parse_digest(ch, &clipped_fallback, ""));
            digest.source_hash = source_hash;
            (ch, digest)
        });
    }
    while let Some(joined) = set.join_next().await {
        // `Err` (task panic/cancel) drops that chapter; the rest still merge.
        if let Ok((ch, digest)) = joined
            && ch != 0
        {
            digests.insert(ch, digest);
            // S1: persist each finished digest immediately (best-effort)
            // under the OLD fingerprint — a crash or failed reduce loses
            // no completed map work, while the bible can never read fresh
            // (the per-chapter `source_hash` filter reuses the digests).
            let _ = data_block::atomic_write_json(
                &digests_file,
                &DigestsFile {
                    version: DIGEST_VERSION,
                    fingerprint: stored_fingerprint.clone(),
                    chapters: digests.clone(),
                },
            );
        }
    }
    if digests.is_empty() {
        return Ok(false);
    }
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
            Message::system(reduce_system_for(ws.target_language())),
            Message::user(format!(
                "REDUCE_BIBLE\nVolume {vol} chapter digests (JSON):\n{digest_json}"
            )),
        ],
        temperature: Some(0.3),
        max_tokens: Some(1200),
        reasoning: reduce_model.reasoning_param(),
        ..ChatRequest::default()
    };
    // M6: reduce is background too, bounded like the map pass; a lane
    // held past the budget fails the build into the caller's existing
    // best-effort "continuing without" path (fingerprint not persisted).
    let Some(_bg) =
        crate::llm::client::background_guard_timeout(client.as_ref(), background_timeout).await
    else {
        anyhow::bail!(
            "volume bible reduce skipped after {}s (background lane busy)",
            background_timeout.as_secs()
        )
    };
    let resp = crate::debug::calls::with_scope(
        Some(crate::debug::bus::DebugScope::new("volume-bible")),
        client.chat(&req),
    )
    .await?;
    let body = resp
        .choices
        .first()
        .and_then(|c| c.message.content.clone())
        .unwrap_or_default();
    let body = body.trim();
    let body = if body.is_empty() {
        fallback_bible(vol, &digests, ws.target_language())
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
    // Persist the envelope (new fingerprint) only after the bible write
    // succeeded: a failed reduce or a crash before this point leaves the
    // old fingerprint in place, so the stale bible is never mistaken for a
    // fresh one and the next run reduces again.
    let stored_hashes: BTreeMap<u32, String> = digests
        .iter()
        .map(|(ch, d)| (*ch, d.source_hash.clone()))
        .collect();
    data_block::atomic_write_json(
        &digests_file,
        &DigestsFile {
            version: DIGEST_VERSION,
            fingerprint: digests_fingerprint(&stored_hashes),
            chapters: digests.clone(),
        },
    )?;

    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::sync::atomic::AtomicU64;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use async_trait::async_trait;

    use crate::llm::client::{LlmClient, Result as LlmResult};
    use crate::llm::{ChatResponse, Choice, ResponseMessage};

    static TAG_COUNTER: AtomicU64 = AtomicU64::new(0);

    /// W3: the reduce prompt instructs the bible body in the target
    /// language (the reply is persisted verbatim as VOLUME_BIBLE.md).
    #[test]
    fn reduce_system_names_the_target_language() {
        let fr = reduce_system_for(TargetLanguage::French);
        assert!(
            fr.contains("Write the bible body in French (Français)"),
            "{fr}"
        );
        let th = reduce_system_for(TargetLanguage::Thai);
        assert!(th.contains("Write the bible body in Thai (ไทย)"), "{th}");
    }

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
                model: Some("shoya/mock".to_string()),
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
            std::env::temp_dir().join(format!("shoya-bible-test-{}-{}", std::process::id(), tag));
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

    /// S5 pin: threading the already-loaded bible text must hash to the
    /// same memory version as re-reading the file — and still move when
    /// the bible bytes move, so stale-speculation filtering is unchanged.
    #[test]
    fn memory_version_with_bible_matches_current_memory_version() {
        let (ws, root) = test_workspace(&[(1, "raw one"), (2, "raw two")]);
        std::fs::write(root.join("Vol_01").join("digests.json"), "{}").unwrap();
        std::fs::write(
            root.join("Vol_01").join("VOLUME_BIBLE.md"),
            "# Bible\none\n",
        )
        .unwrap();
        let bible = volume_bible_text(&ws, 1);
        assert_eq!(
            memory_version_with_bible(&ws, &bible),
            current_memory_version(&ws)
        );
        assert_eq!(
            memory_version_with_bible(&ws, &bible),
            memory_version(&ws, 1)
        );
        assert_ne!(
            memory_version_with_bible(&ws, "# Bible\ntwo\n"),
            current_memory_version(&ws)
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn map_writes_digests_and_skips_present_chapters_on_resume() {
        let (ws, root) = test_workspace(&[(1, "raw one"), (2, "raw two")]);
        // Chapter 1 already digested with the hash of its current text:
        // resume must not call the model for it.
        let hash1 = chapter_source_hash("raw one");
        let mut hashes1 = BTreeMap::new();
        hashes1.insert(1, hash1.clone());
        let mut chapters1 = BTreeMap::new();
        chapters1.insert(
            1,
            ChapterDigest {
                chapter: 1,
                summary_3_sentences: "Old summary.".to_string(),
                entities: vec!["Old".to_string()],
                persona_shifts: Vec::new(),
                source_hash: hash1,
                memory: Default::default(),
            },
        );
        let stored = DigestsFile {
            version: DIGEST_VERSION,
            fingerprint: digests_fingerprint(&hashes1),
            chapters: chapters1,
        };
        std::fs::write(
            root.join("Vol_01").join("digests.json"),
            serde_json::to_string(&stored).unwrap(),
        )
        .unwrap();
        let client = Arc::new(CountingClient {
            map_calls: AtomicUsize::new(0),
            reduce_calls: AtomicUsize::new(0),
            reduce_lines: 5,
        });
        let created = ensure_volume_bible(
            &ws,
            1,
            &ModelSet::default(),
            client.clone(),
            Duration::from_secs(120),
        )
        .await
        .unwrap();
        assert!(created);
        assert_eq!(
            client.map_calls.load(Ordering::SeqCst),
            1,
            "only ch 2 mapped"
        );
        assert_eq!(client.reduce_calls.load(Ordering::SeqCst), 1);
        let file: DigestsFile = serde_json::from_str(
            &std::fs::read_to_string(root.join("Vol_01").join("digests.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(file.version, DIGEST_VERSION);
        let mut both_hashes = BTreeMap::new();
        both_hashes.insert(1, chapter_source_hash("raw one"));
        both_hashes.insert(2, chapter_source_hash("raw two"));
        assert_eq!(file.fingerprint, digests_fingerprint(&both_hashes));
        assert_eq!(file.chapters.len(), 2);
        assert_eq!(
            file.chapters[&1].summary_3_sentences, "Old summary.",
            "resume keeps ch 1"
        );
        assert_eq!(
            file.chapters[&1].source_hash,
            chapter_source_hash("raw one")
        );
        assert!(file.chapters[&2].summary_3_sentences.contains("Chapter 2"));
        assert_eq!(
            file.chapters[&2].source_hash,
            chapter_source_hash("raw two")
        );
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
            ensure_volume_bible(
                &ws,
                1,
                &ModelSet::default(),
                client.clone(),
                Duration::from_secs(120)
            )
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
        let client = counting_client();
        // First run builds bible + fingerprint; the fresh bible is then a no-op.
        assert!(
            ensure_volume_bible(
                &ws,
                1,
                &ModelSet::default(),
                client.clone(),
                Duration::from_secs(120)
            )
            .await
            .unwrap()
        );
        assert!(
            !ensure_volume_bible(
                &ws,
                1,
                &ModelSet::default(),
                client.clone(),
                Duration::from_secs(120)
            )
            .await
            .unwrap()
        );
        assert_eq!(client.map_calls.load(Ordering::SeqCst), 2);
        assert_eq!(client.reduce_calls.load(Ordering::SeqCst), 1);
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
            !ensure_volume_bible(
                &ws,
                1,
                &ModelSet::default(),
                client.clone(),
                Duration::from_secs(120)
            )
            .await
            .unwrap()
        );
        assert_eq!(client.map_calls.load(Ordering::SeqCst), 0);
        let _ = std::fs::remove_dir_all(&root);
    }
    fn counting_client() -> Arc<CountingClient> {
        Arc::new(CountingClient {
            map_calls: AtomicUsize::new(0),
            reduce_calls: AtomicUsize::new(0),
            reduce_lines: 5,
        })
    }

    #[tokio::test]
    async fn stale_source_rebuilds_only_changed_chapter_and_bible() {
        let (ws, root) = test_workspace(&[(1, "raw one"), (2, "raw two")]);
        let client = counting_client();
        assert!(
            ensure_volume_bible(
                &ws,
                1,
                &ModelSet::default(),
                client.clone(),
                Duration::from_secs(120)
            )
            .await
            .unwrap()
        );
        assert_eq!(client.map_calls.load(Ordering::SeqCst), 2);
        assert_eq!(client.reduce_calls.load(Ordering::SeqCst), 1);
        // Unchanged sources: fingerprint fresh, no model calls.
        assert!(
            !ensure_volume_bible(
                &ws,
                1,
                &ModelSet::default(),
                client.clone(),
                Duration::from_secs(120)
            )
            .await
            .unwrap()
        );
        assert_eq!(client.map_calls.load(Ordering::SeqCst), 2);
        assert_eq!(client.reduce_calls.load(Ordering::SeqCst), 1);
        // Changed chapter 1: only its digest is remapped, bible is reduced again.
        std::fs::write(
            root.join("Vol_01").join("raw").join("ch_001.md"),
            "raw one EDITED",
        )
        .unwrap();
        assert!(
            ensure_volume_bible(
                &ws,
                1,
                &ModelSet::default(),
                client.clone(),
                Duration::from_secs(120)
            )
            .await
            .unwrap()
        );
        assert_eq!(
            client.map_calls.load(Ordering::SeqCst),
            3,
            "only ch 1 remapped"
        );
        assert_eq!(
            client.reduce_calls.load(Ordering::SeqCst),
            2,
            "bible re-reduced"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn legacy_flat_digests_and_bible_are_rebuilt_once() {
        let (ws, root) = test_workspace(&[(1, "raw one"), (2, "raw two")]);
        std::fs::write(root.join("Vol_01").join("VOLUME_BIBLE.md"), "# done\n").unwrap();
        std::fs::write(
            root.join("Vol_01").join("digests.json"),
            serde_json::json!({
                "1": {"chapter": 1, "summary_3_sentences": "Old summary.", "entities": ["Old"], "persona_shifts": []},
                "2": {"chapter": 2, "summary_3_sentences": "Old two.", "entities": [], "persona_shifts": []}
            })
            .to_string(),
        )
        .unwrap();
        let client = counting_client();
        assert!(
            ensure_volume_bible(
                &ws,
                1,
                &ModelSet::default(),
                client.clone(),
                Duration::from_secs(120)
            )
            .await
            .unwrap(),
            "unfingerprinted bible is stale"
        );
        assert_eq!(client.map_calls.load(Ordering::SeqCst), 2);
        assert_eq!(client.reduce_calls.load(Ordering::SeqCst), 1);
        // Rebuilt once: the new fingerprint makes the next run a no-op.
        assert!(
            !ensure_volume_bible(
                &ws,
                1,
                &ModelSet::default(),
                client.clone(),
                Duration::from_secs(120)
            )
            .await
            .unwrap()
        );
        assert_eq!(client.map_calls.load(Ordering::SeqCst), 2);
        assert_eq!(client.reduce_calls.load(Ordering::SeqCst), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn removed_chapter_reruns_reduce_without_map_calls() {
        let (ws, root) = test_workspace(&[(1, "raw one"), (2, "raw two"), (3, "raw three")]);
        let client = counting_client();
        assert!(
            ensure_volume_bible(
                &ws,
                1,
                &ModelSet::default(),
                client.clone(),
                Duration::from_secs(120)
            )
            .await
            .unwrap()
        );
        assert_eq!(client.map_calls.load(Ordering::SeqCst), 3);
        std::fs::remove_file(root.join("Vol_01").join("raw").join("ch_003.md")).unwrap();
        assert!(
            ensure_volume_bible(
                &ws,
                1,
                &ModelSet::default(),
                client.clone(),
                Duration::from_secs(120)
            )
            .await
            .unwrap(),
            "fingerprint changed"
        );
        assert_eq!(
            client.map_calls.load(Ordering::SeqCst),
            3,
            "no chapter changed"
        );
        assert_eq!(client.reduce_calls.load(Ordering::SeqCst), 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Fails the first `REDUCE_BIBLE` call with a client error, delegates
    /// everything else (including later reduces) to the counting mock.
    struct FailOnceReduceClient {
        inner: Arc<CountingClient>,
        armed: AtomicBool,
    }

    #[async_trait]
    impl LlmClient for FailOnceReduceClient {
        async fn chat(&self, req: &ChatRequest) -> LlmResult<ChatResponse> {
            let body = req
                .messages
                .iter()
                .filter_map(|m| m.content.clone())
                .collect::<Vec<_>>()
                .join("\n");
            if body.contains("REDUCE_BIBLE") && self.armed.swap(false, Ordering::SeqCst) {
                return Err(crate::llm::client::LlmError::Canceled);
            }
            self.inner.chat(req).await
        }
    }

    #[tokio::test]
    async fn failed_reduce_keeps_bible_stale_and_rereduces_next_run() {
        let (ws, root) = test_workspace(&[(1, "raw one"), (2, "raw two")]);
        let client = counting_client();
        assert!(
            ensure_volume_bible(
                &ws,
                1,
                &ModelSet::default(),
                client.clone(),
                Duration::from_secs(120)
            )
            .await
            .unwrap()
        );
        let bible_before =
            std::fs::read_to_string(root.join("Vol_01").join("VOLUME_BIBLE.md")).unwrap();
        // Source edit makes the bible stale; the re-reduce then fails once.
        std::fs::write(
            root.join("Vol_01").join("raw").join("ch_001.md"),
            "raw one EDITED",
        )
        .unwrap();
        let flaky: Arc<dyn LlmClient> = Arc::new(FailOnceReduceClient {
            inner: Arc::clone(&client),
            armed: AtomicBool::new(true),
        });
        assert!(
            ensure_volume_bible(
                &ws,
                1,
                &ModelSet::default(),
                flaky.clone(),
                Duration::from_secs(120)
            )
            .await
            .is_err()
        );
        assert_eq!(
            std::fs::read_to_string(root.join("Vol_01").join("VOLUME_BIBLE.md")).unwrap(),
            bible_before,
            "failed reduce leaves the stale bible untouched"
        );
        // Next run must NOT treat the stale bible as fresh: it re-reduces.
        assert!(
            ensure_volume_bible(
                &ws,
                1,
                &ModelSet::default(),
                flaky.clone(),
                Duration::from_secs(120)
            )
            .await
            .unwrap(),
            "stale bible is re-reduced after a failed reduce"
        );
        assert_eq!(client.reduce_calls.load(Ordering::SeqCst), 2);
        // Only now is the bible fresh again.
        assert!(
            !ensure_volume_bible(
                &ws,
                1,
                &ModelSet::default(),
                flaky,
                Duration::from_secs(120)
            )
            .await
            .unwrap()
        );
        assert_eq!(client.reduce_calls.load(Ordering::SeqCst), 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// S1: a failed first reduce must not lose the completed map pass —
    /// digests were persisted incrementally (under the old, empty
    /// fingerprint), so the retry re-reduces with 0 map calls and the
    /// bible only then becomes fresh.
    #[tokio::test]
    async fn failed_first_reduce_reuses_incrementally_persisted_digests() {
        let (ws, root) = test_workspace(&[(1, "raw one"), (2, "raw two")]);
        let client = counting_client();
        let flaky: Arc<dyn LlmClient> = Arc::new(FailOnceReduceClient {
            inner: Arc::clone(&client),
            armed: AtomicBool::new(true),
        });
        assert!(
            ensure_volume_bible(
                &ws,
                1,
                &ModelSet::default(),
                flaky.clone(),
                Duration::from_secs(120)
            )
            .await
            .is_err(),
            "first reduce fails"
        );
        assert_eq!(client.map_calls.load(Ordering::SeqCst), 2, "map pass ran");
        assert_eq!(
            client.reduce_calls.load(Ordering::SeqCst),
            0,
            "failed reduce never reached the inner mock"
        );
        let file: DigestsFile = serde_json::from_str(
            &std::fs::read_to_string(root.join("Vol_01").join("digests.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            file.chapters.len(),
            2,
            "both digests persisted incrementally"
        );
        assert!(
            file.fingerprint.is_empty(),
            "old fingerprint carried: bible must not read fresh"
        );
        assert!(
            !root.join("Vol_01").join("VOLUME_BIBLE.md").exists(),
            "no bible written before a successful reduce"
        );
        // Retry: digests reused (0 map calls), exactly one reduce.
        assert!(
            ensure_volume_bible(
                &ws,
                1,
                &ModelSet::default(),
                flaky.clone(),
                Duration::from_secs(120)
            )
            .await
            .unwrap()
        );
        assert_eq!(
            client.map_calls.load(Ordering::SeqCst),
            2,
            "retry maps nothing: incremental digests reused"
        );
        assert_eq!(client.reduce_calls.load(Ordering::SeqCst), 1);
        // Fresh now: a third run is a no-op.
        assert!(
            !ensure_volume_bible(
                &ws,
                1,
                &ModelSet::default(),
                flaky,
                Duration::from_secs(120)
            )
            .await
            .unwrap()
        );
        assert_eq!(client.map_calls.load(Ordering::SeqCst), 2);
        assert_eq!(client.reduce_calls.load(Ordering::SeqCst), 1);
        let _ = std::fs::remove_dir_all(&root);
    }
}
