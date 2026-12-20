//! W4/P1-7 restart cache for union classification verdicts.
//!
//! Scope (deliberately narrow): only the neutral classification stage's
//! per-candidate verdict (`entity` + `span`) is cached. The stage's
//! prompt is a pure function of (candidate surface, its sentence
//! excerpt, its evidence, the chapter text the span is validated
//! against, model/route, system prompt, schema) — none of which
//! depends on the live roster, commit state, bible, or style text
//! *as prompt input*. Enrichment is never cached: its apply outcome
//! depends on the live roster (protected/established guards,
//! first-seen stamping) and on the style+bible system, so accepted
//! candidates always re-run enrichment fresh against current state.
//! Window extraction keeps its own VOLUME.md done-cache (S3);
//! translation outputs stay with the translation memory.
//!
//! Batching note: verdicts are cached per candidate, and a later
//! run's batch composition can differ (roster churn moves candidates
//! between deduped/confirmed/unconfirmed, cache hits leave the LLM
//! batches). The classification prompt is candidate-separable (one
//! line per candidate, answers matched by candidate string) and the
//! acceptance check (entity + non-empty span passing the NFC-verbatim
//! test against the current chapter text) is re-run deterministically
//! on every hit, so a replayed verdict yields exactly the accepted/
//! dropped partition its key was computed for.
//!
//! The key additionally folds in the enrichment system text as a
//! conservative context salt: that string embeds STYLE.md + volume
//! bible + orchestrator system (both union call sites build it via
//! `with_style_bible_block`), so any bible/style/orchestrator-prompt
//! change is a miss even though the classification prompt itself is
//! bible-free. A directory of excess misses only costs calls, never
//! correctness — the reverse (a stale hit) must never happen.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::llm::translation_memory::hash_fields;
use crate::model::AgentModel;
use crate::workspace::Workspace;

/// Cache-file and key version. Bump when the classification prompt,
/// schema, context extraction, temperature, or key fields change:
/// verdicts stored under an older prompt shape must never hit.
pub(super) const CLASS_CACHE_VERSION: u32 = 1;
/// Entry cap mirroring the window done-cache (8192): past the cap the
/// oldest verdicts (front of insertion order) drop first. Dropping a
/// verdict only costs a re-classification later; correctness is
/// key-gated either way.
const CLASS_CACHE_MAX_ENTRIES: usize = 8192;

/// One candidate's classification answer, replayed verbatim on a hit.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct CachedVerdict {
    pub entity: bool,
    pub span: String,
}

#[derive(Serialize, Deserialize)]
struct CacheFile {
    version: u32,
    entries: Vec<CacheEntry>,
}

#[derive(Serialize, Deserialize)]
struct CacheEntry {
    key: String,
    entity: bool,
    span: String,
}

/// In-memory verdict store over the volume's `class-cache.json`.
#[derive(Debug, Default)]
pub(super) struct ClassCache {
    entries: HashMap<String, CachedVerdict>,
    /// Insertion order (oldest first) for the cap trim + stable file.
    order: Vec<String>,
    dirty: bool,
}

impl ClassCache {
    /// Empty cache with no backing file (unit tests, direct core calls).
    #[allow(dead_code)]
    pub(super) fn new_empty() -> Self {
        Self::default()
    }

    /// Load the volume's cache file. A missing, unreadable, corrupt,
    /// or foreign-version file is a transparent miss (empty cache) —
    /// never an error, never a panic.
    pub(super) fn load(ws: &Workspace) -> Self {
        let mut cache = Self::default();
        let Ok(text) = std::fs::read_to_string(ws.class_cache()) else {
            return cache;
        };
        let Ok(file) = serde_json::from_str::<CacheFile>(&text) else {
            return cache;
        };
        if file.version != CLASS_CACHE_VERSION {
            return cache;
        }
        for entry in file.entries {
            cache.insert(
                entry.key,
                CachedVerdict {
                    entity: entry.entity,
                    span: entry.span,
                },
            );
        }
        cache.dirty = false;
        cache
    }

    pub(super) fn get(&self, key: &str) -> Option<&CachedVerdict> {
        self.entries.get(key)
    }

    /// Record a fresh verdict and mark the cache for persisting.
    pub(super) fn put(&mut self, key: String, verdict: CachedVerdict) {
        self.insert(key, verdict);
        self.dirty = true;
    }

    fn insert(&mut self, key: String, verdict: CachedVerdict) {
        if !self.entries.contains_key(&key) {
            self.order.push(key.clone());
        }
        self.entries.insert(key, verdict);
    }

    /// Persist when verdicts were added since load (atomic 0600
    /// write into the volume dir; best-effort — a failed write only
    /// loses the cache, never the run, mirroring `persist_window_done`).
    pub(super) fn store(&mut self, ws: &Workspace) {
        if !self.dirty {
            return;
        }
        self.trim();
        let file = CacheFile {
            version: CLASS_CACHE_VERSION,
            entries: self
                .order
                .iter()
                .filter_map(|key| {
                    self.entries.get(key).map(|v| CacheEntry {
                        key: key.clone(),
                        entity: v.entity,
                        span: v.span.clone(),
                    })
                })
                .collect(),
        };
        if let Ok(json) = serde_json::to_string_pretty(&file) {
            let _ = crate::fs::atomic_write(&ws.class_cache(), json.as_bytes(), 0o600);
        }
        self.dirty = false;
    }

    fn trim(&mut self) {
        if self.order.len() <= CLASS_CACHE_MAX_ENTRIES {
            return;
        }
        let excess = self.order.len() - CLASS_CACHE_MAX_ENTRIES;
        let dropped: Vec<String> = self.order.drain(..excess).collect();
        for key in dropped {
            self.entries.remove(&key);
        }
    }
}

/// Cache key of one classification candidate: every input the
/// classification call is a function of, plus the conservative
/// context salt (see module docs). `chapter_hash` is a hash of the
/// resolved chapter text (whole-text, the `window_hash` precedent),
/// so any source change misses. `schema_hash` is a hash of the
/// strict schema serialization.
#[allow(clippy::too_many_arguments)]
pub(super) fn verdict_key(
    model: &AgentModel,
    system_prompt: &str,
    schema_hash: &str,
    context_salt: &str,
    chapter_hash: &str,
    surface: &str,
    context: &str,
    evidence: &[String],
) -> String {
    let reasoning = model
        .reasoning_param()
        .map(|v| v.to_string())
        .unwrap_or_default();
    let provider = format!("{:?}", model.provider);
    hash_fields(&[
        "shoya-union-classify-v1",
        &CLASS_CACHE_VERSION.to_string(),
        system_prompt,
        schema_hash,
        context_salt,
        &provider,
        &model.model,
        &reasoning,
        // classify_batch hardcodes temperature 0.2 (union_scan.rs);
        // changing it there requires a CLASS_CACHE_VERSION bump.
        "0.2",
        chapter_hash,
        surface,
        context,
        &evidence.join("\u{1f}"),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_ws(name: &str) -> (std::path::PathBuf, Workspace) {
        let dir =
            std::env::temp_dir().join(format!("shoya_classcache_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        (dir.clone(), Workspace::new(dir, 1))
    }

    fn key() -> String {
        verdict_key(
            &AgentModel::openrouter("mock"),
            "system",
            "schema-hash",
            "salt-v1",
            "chapter-hash",
            "Hoffmann",
            "Hoffmann sagte laut hallo.",
            &["Hoffmann sagte laut hallo.".to_string()],
        )
    }

    #[test]
    fn verdicts_roundtrip_through_store_and_load() {
        let (dir, ws) = temp_ws("roundtrip");
        let accepted = CachedVerdict {
            entity: true,
            span: "Hoffmann".to_string(),
        };
        let dropped = CachedVerdict::default();
        let mut cache = ClassCache::load(&ws);
        assert_eq!(cache.get(&key()), None, "missing file is a miss");
        cache.put(key(), accepted.clone());
        cache.put("other-key".to_string(), dropped.clone());
        cache.store(&ws);
        let reloaded = ClassCache::load(&ws);
        assert_eq!(reloaded.get(&key()), Some(&accepted));
        assert_eq!(reloaded.get("other-key"), Some(&dropped));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_or_foreign_cache_file_is_a_transparent_miss() {
        let (dir, ws) = temp_ws("corrupt");
        std::fs::create_dir_all(&ws.vol_dir).unwrap();
        std::fs::write(ws.class_cache(), "not json {{{").unwrap();
        assert_eq!(
            ClassCache::load(&ws).get(&key()),
            None,
            "corrupt file loads empty, no panic"
        );
        std::fs::write(
            ws.class_cache(),
            r#"{"version":999,"entries":[{"key":"k","entity":true,"span":"s"}]}"#,
        )
        .unwrap();
        assert_eq!(
            ClassCache::load(&ws).get("k"),
            None,
            "foreign version loads empty"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn key_changes_with_every_functional_input() {
        let base = key();
        let model = AgentModel::openrouter("mock");
        let variant = |model: &AgentModel, salt: &str, chapter: &str, surface: &str, ctx: &str| {
            verdict_key(
                model,
                "system",
                "schema-hash",
                salt,
                chapter,
                surface,
                ctx,
                &["Hoffmann sagte laut hallo.".to_string()],
            )
        };
        assert_ne!(
            variant(
                &AgentModel::openrouter("other"),
                "salt-v1",
                "chapter-hash",
                "Hoffmann",
                "Hoffmann sagte laut hallo."
            ),
            base,
            "model change misses"
        );
        assert_ne!(
            variant(
                &model,
                "salt-v2",
                "chapter-hash",
                "Hoffmann",
                "Hoffmann sagte laut hallo."
            ),
            base,
            "context-salt (bible/style) change misses"
        );
        assert_ne!(
            variant(
                &model,
                "salt-v1",
                "chapter-hash-2",
                "Hoffmann",
                "Hoffmann sagte laut hallo."
            ),
            base,
            "source change misses"
        );
        assert_ne!(
            variant(
                &model,
                "salt-v1",
                "chapter-hash",
                "Hoffmann",
                "Hoffmann rief laut."
            ),
            base,
            "context-sentence change misses"
        );
    }
}
