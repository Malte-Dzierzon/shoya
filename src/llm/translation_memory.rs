//! Exact-match translation memory (TM): a persisted SHA-256-keyed cache of
//! translator drafts, shared across chapters and runs of one project.
//!
//! A lookup runs before every cacheable translator call; a hit replays the
//! stored `TranslatorOut` JSON and skips the LLM call entirely (tokens and
//! latency saved, counted in [`TmStats`]). A miss calls the model as before
//! and fills the cache afterwards. Only exact matches hit — there is no
//! fuzzy/semantic matching. Feedback-conditioned retries (review/guard
//! repair) never read or write the cache, so review/guard/retry semantics
//! are unchanged: a cached draft still goes through the same audit and
//! review as a fresh one.
//!
//! Key = SHA-256 over length-prefixed fields: normalized source text,
//! source + target language, provider/model id (+ effort), a context
//! version, and a prompt version. The context version hashes the style
//! block, the volume bible, the chunk-filtered reference context (which
//! embeds the glossary terms and characters this chunk uses), the
//! previous-translation continuity, the source window and the POV. The
//! prompt version hashes the core system prompt (language pack) and the
//! output schema, so a prompt-pack edit invalidates every entry rendered
//! under the old prompt. Renaming a glossary term the chunk uses
//! therefore changes the reference context, changes the version, and
//! misses — no stale rendering survives a rename. Terms the chunk does
//! not use cannot affect its rendering, so they correctly do not
//! invalidate.
//!
//! Persistence reuses the project layout and the crash-safe write path:
//! one `translation-memory.json` at the project root (next to
//! `GLOSSARY.md`, shared by every volume), written via
//! `crate::fs::atomic_write` (temp → flush → rename, 0600). Writes are
//! batched (every [`FLUSH_EVERY_NEW`] new entries, plus an explicit flush
//! at the end of a pipeline run); a crash loses at most the unflushed
//! tail, which only costs a re-translation, never correctness.
//!
//! Default: ON — exact hits make resume/retry after a stall or crash
//! nearly free in background runs, and the feedback bypass keeps repairs
//! honest. Disable with `--no-translation-memory` or
//! `SHOYA_NO_TRANSLATION_MEMORY=1`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use sha2::{Digest, Sha256};

use crate::model::{AgentModel, SourceLanguage, TargetLanguage};

/// TM file name at the project root (sibling of `GLOSSARY.md`).
pub const TM_FILE: &str = "translation-memory.json";
/// New entries between background flushes during a run.
const FLUSH_EVERY_NEW: usize = 8;
/// On-disk format version; unknown versions load as an empty cache.
const FILE_VERSION: u32 = 1;

static DISABLED_ENV: LazyLock<bool> = LazyLock::new(|| {
    std::env::var_os("SHOYA_NO_TRANSLATION_MEMORY").is_some_and(|v| !v.is_empty())
        || std::env::var("SHOYA_TRANSLATION_MEMORY").is_ok_and(|v| v == "0")
        || std::env::args().any(|a| a == "--no-translation-memory")
});

fn disabled_env() -> &'static bool {
    &DISABLED_ENV
}

/// True unless the user opted out via `--no-translation-memory` in argv
/// or `SHOYA_NO_TRANSLATION_MEMORY=1` in the environment. Also off
/// under `cfg(test)`: the suite recycles fixed temp project roots
/// across tests, so a process-wide cache would leak entries between
/// them — coverage lives in the direct unit tests instead.
pub fn enabled() -> bool {
    !cfg!(test) && !*disabled_env()
}

/// Project-root TM path for a workspace root.
pub fn tm_path(root: &Path) -> PathBuf {
    root.join(TM_FILE)
}

/// Normalize source text for keying: unify line endings, trim trailing
/// whitespace per line, and trim the whole text. Internal spacing and
/// blank-line structure stay significant — normalization must never merge
/// two texts a translator could render differently.
pub fn normalize_source(source: &str) -> String {
    source
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

fn hash_fields(fields: &[&str]) -> String {
    let mut hasher = Sha256::new();
    for field in fields {
        hasher.update((field.len() as u64).to_le_bytes());
        hasher.update(field.as_bytes());
    }
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Hash of every non-source value that can change a rendering: style,
/// bible, the chunk-filtered reference context (glossary/characters the
/// chunk uses), continuity, source window, and POV. Any glossary or
/// bible change that affects this chunk changes the version.
pub fn context_version(
    style_md: &str,
    bible_md: &str,
    reference_ctx: &str,
    previous_translation: &[String],
    prev_source_tail: &str,
    next_source_head: &str,
    current_pov: Option<&str>,
) -> String {
    let mut fields: Vec<&str> = vec![
        style_md,
        bible_md,
        reference_ctx,
        prev_source_tail,
        next_source_head,
        current_pov.unwrap_or(""),
    ];
    fields.extend(previous_translation.iter().map(String::as_str));
    hash_fields(&fields)
}

/// Hash of the code-owned prompt surface that shapes a rendering but is
/// not input data: the core system prompt (language pack + source note)
/// and the strict output schema. Any prompt-pack edit (e.g. the DE pack)
/// or schema change changes this version and therefore the TM key, so
/// entries rendered under an older prompt never hit. Style and bible are
/// already covered by [`context_version`].
pub fn prompt_version(system_prompt: &str, schema: &str) -> String {
    hash_fields(&["shoya-tm-prompt-v1", system_prompt, schema])
}

fn source_code(source: SourceLanguage) -> &'static str {
    match source.effective() {
        SourceLanguage::English => "en",
        SourceLanguage::German => "de",
        SourceLanguage::Chinese => "zh",
        SourceLanguage::Korean => "ko",
        SourceLanguage::Japanese => "ja",
        SourceLanguage::Auto => "ja",
    }
}

/// Exact-match TM key: SHA-256 hex over normalized source, source and
/// target language, provider + model id (+ effort), the context
/// version ([`context_version`]), and the prompt version
/// ([`prompt_version`]) — a prompt or schema change alone misses.
pub fn tm_key(
    source: &str,
    source_language: SourceLanguage,
    target_language: TargetLanguage,
    model: &AgentModel,
    context_version: &str,
    prompt_version: &str,
) -> String {
    let normalized = normalize_source(source);
    let provider = format!("{:?}", model.provider);
    let effort = model.effort.map(|e| e.as_str()).unwrap_or("");
    hash_fields(&[
        "shoya-tm-v1",
        &normalized,
        source_code(source_language),
        target_language.code(),
        &provider,
        &model.model,
        effort,
        context_version,
        prompt_version,
    ])
}

/// Rough saved-token estimate for a skipped call: source chars / 4. A
/// heuristic for the stats line only — the provider's real usage is what
/// billing sees, and a hit reports zero usage.
fn estimate_tokens(source: &str) -> u64 {
    u64::try_from(source.chars().count().div_ceil(4)).unwrap_or(u64::MAX)
}

/// Hit/miss accounting in the existing debug-counter style: folded into
/// one `debug.log` line per hit and one summary line at run end.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TmStats {
    pub hits: u64,
    pub misses: u64,
    pub saved_tokens_est: u64,
    pub entries: usize,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct TmFile {
    #[serde(default = "default_version")]
    version: u32,
    #[serde(default)]
    entries: BTreeMap<String, String>,
}

fn default_version() -> u32 {
    FILE_VERSION
}

impl Default for TmFile {
    fn default() -> Self {
        Self {
            version: FILE_VERSION,
            entries: BTreeMap::new(),
        }
    }
}

/// Thread-safe exact-match cache backed by one JSON file. Locks are held
/// only for short in-memory edits (plus the synchronous flush write) —
/// never across an `.await`.
pub struct TranslationMemory {
    path: PathBuf,
    entries: Mutex<BTreeMap<String, String>>,
    dirty_new: AtomicUsize,
    hits: AtomicU64,
    misses: AtomicU64,
    saved_tokens_est: AtomicU64,
}

impl TranslationMemory {
    /// Open the cache at `path`, loading existing entries; a missing or
    /// corrupt file starts empty.
    pub fn open(path: PathBuf) -> Self {
        let entries = std::fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<TmFile>(&raw).ok())
            .filter(|f| f.version == FILE_VERSION)
            .map(|f| f.entries)
            .unwrap_or_default();
        Self {
            path,
            entries: Mutex::new(entries),
            dirty_new: AtomicUsize::new(0),
            hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
            saved_tokens_est: AtomicU64::new(0),
        }
    }

    /// Look up `key`. A hit counts and logs one `tm hit` line; a miss
    /// counts silently (the surrounding run-end summary reports it).
    pub fn get(&self, key: &str, source: &str) -> Option<String> {
        let hit = self
            .entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .cloned();
        match hit {
            Some(payload) => {
                let saved = estimate_tokens(source);
                let hits = self.hits.fetch_add(1, Ordering::Relaxed) + 1;
                let misses = self.misses.load(Ordering::Relaxed);
                self.saved_tokens_est.fetch_add(saved, Ordering::Relaxed);
                super::debug_log::append(&format!(
                    "tm hit key={} saved_tokens_est={saved} hits={hits} misses={misses}",
                    &key[..key.len().min(12)]
                ));
                Some(payload)
            }
            None => {
                self.misses.fetch_add(1, Ordering::Relaxed);
                None
            }
        }
    }

    /// Insert or replace one entry; flushes in batches (see module docs).
    pub fn store(&self, key: String, payload: String) {
        if payload.is_empty() {
            return;
        }
        let is_new = {
            let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            guard.insert(key, payload).is_none()
        };
        if is_new && self.dirty_new.fetch_add(1, Ordering::Relaxed) + 1 >= FLUSH_EVERY_NEW {
            self.flush();
        }
    }

    /// Atomically persist every entry (0600). Best-effort: a failed write
    /// leaves the in-memory cache intact and is only logged.
    pub fn flush(&self) {
        let file = TmFile {
            version: FILE_VERSION,
            entries: self
                .entries
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
        };
        let Ok(json) = serde_json::to_string(&file) else {
            return;
        };
        if let Err(e) = crate::fs::atomic_write(&self.path, json.as_bytes(), 0o600) {
            super::debug_log::append(&format!("tm flush failed: {e}"));
            return;
        }
        self.dirty_new.store(0, Ordering::Relaxed);
    }

    pub fn stats(&self) -> TmStats {
        TmStats {
            hits: self.hits.load(Ordering::Relaxed),
            misses: self.misses.load(Ordering::Relaxed),
            saved_tokens_est: self.saved_tokens_est.load(Ordering::Relaxed),
            entries: self.entries.lock().unwrap_or_else(|e| e.into_inner()).len(),
        }
    }
}

static REGISTRY: LazyLock<Mutex<BTreeMap<PathBuf, Arc<TranslationMemory>>>> =
    LazyLock::new(|| Mutex::new(BTreeMap::new()));

fn registry() -> &'static Mutex<BTreeMap<PathBuf, Arc<TranslationMemory>>> {
    &REGISTRY
}

/// Process-wide cache for one project root, shared by every `PipelineCtx`
/// clone and volume of the run (the same root = the same on-disk file).
pub fn for_project(root: &Path) -> Arc<TranslationMemory> {
    let mut guard = registry().lock().unwrap_or_else(|e| e.into_inner());
    guard
        .entry(root.to_path_buf())
        .or_insert_with(|| Arc::new(TranslationMemory::open(tm_path(root))))
        .clone()
}

/// The already-open cache for `root`, without creating one — for the
/// run-end flush/stats line, which must not create a file on a run that
/// never translated.
pub fn existing_for_project(root: &Path) -> Option<Arc<TranslationMemory>> {
    registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(root)
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(id: &str) -> AgentModel {
        AgentModel::openrouter(id)
    }

    fn key_with(source: &str, version: &str) -> String {
        key_with_prompt(source, version, &prompt_version("pack", "schema"))
    }

    fn key_with_prompt(source: &str, version: &str, prompt: &str) -> String {
        tm_key(
            source,
            SourceLanguage::Japanese,
            TargetLanguage::German,
            &model("test/model"),
            version,
            prompt,
        )
    }

    #[test]
    fn normalization_unifies_line_endings_and_trailing_space() {
        assert_eq!(normalize_source("a  \r\nb\t\r\n"), normalize_source("a\nb"));
        assert_eq!(normalize_source("a\nb"), "a\nb");
        assert_ne!(normalize_source("a b"), normalize_source("a  b"));
    }

    #[test]
    fn key_changes_with_glossary_bible_version_model_and_languages() {
        let v1 = context_version("style", "bible v1", "glossary: A", &[], "", "", None);
        let renamed = context_version("style", "bible v1", "glossary: B", &[], "", "", None);
        let new_bible = context_version("style", "bible v2", "glossary: A", &[], "", "", None);
        assert_ne!(v1, renamed, "glossary rename must change the version");
        assert_ne!(v1, new_bible, "bible change must change the version");

        let base = key_with("source", &v1);
        assert_eq!(base, key_with("source\r\n", &v1), "normalized source");
        assert_ne!(base, key_with("source", &renamed));
        assert_ne!(base, key_with("source", &new_bible));
        assert_ne!(base, key_with("other source", &v1));
        assert_ne!(
            base,
            tm_key(
                "source",
                SourceLanguage::Japanese,
                TargetLanguage::German,
                &model("other/model"),
                &v1,
                &prompt_version("pack", "schema")
            )
        );
        assert_ne!(
            base,
            tm_key(
                "source",
                SourceLanguage::English,
                TargetLanguage::German,
                &model("test/model"),
                &v1,
                &prompt_version("pack", "schema")
            )
        );
        assert_ne!(
            base,
            tm_key(
                "source",
                SourceLanguage::Japanese,
                TargetLanguage::Thai,
                &model("test/model"),
                &v1,
                &prompt_version("pack", "schema")
            )
        );
        // Prompt-pack or schema edits must invalidate: same source and
        // context, new prompt version → miss.
        let de_pack_v2 = prompt_version("pack v2 (DE pack edit)", "schema");
        assert_ne!(
            base,
            key_with_prompt("source", &v1, &de_pack_v2),
            "prompt-pack change must change the key"
        );
        let schema_v2 = prompt_version("pack", "schema v2");
        assert_ne!(
            base,
            key_with_prompt("source", &v1, &schema_v2),
            "schema change must change the key"
        );
        assert_eq!(
            base,
            key_with_prompt("source", &v1, &prompt_version("pack", "schema"))
        );
    }

    #[test]
    fn persistence_roundtrip_and_stats() {
        let dir = std::env::temp_dir().join(format!(
            "shoya-tm-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let path = dir.join(TM_FILE);
        let key = key_with("some source text", "v1");
        {
            let tm = TranslationMemory::open(path.clone());
            assert!(
                tm.get(&key, "some source text").is_none(),
                "miss before fill"
            );
            tm.store(key.clone(), "{\"translated_text\":\"x\"}".into());
            tm.flush();
            let s = tm.stats();
            assert_eq!((s.hits, s.misses, s.entries), (0, 1, 1));
        }
        let reopened = TranslationMemory::open(path);
        let payload = reopened
            .get(&key, "some source text")
            .expect("persisted entry must hit after reopen");
        assert_eq!(payload, "{\"translated_text\":\"x\"}");
        let s = reopened.stats();
        assert_eq!(s.hits, 1);
        assert!(s.saved_tokens_est > 0, "hit estimates saved tokens");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn temp_tm_path(label: &str) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "shoya-tm-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        (dir.clone(), dir.join(TM_FILE))
    }

    /// Perf proof (not a correctness gate, hence ignored): a realistic
    /// run over a 500-entry cache stores 500 new entries (periodic
    /// flushes fire throughout) and ends with one explicit flush.
    /// Prints total store+flush wall time for before/after comparison:
    ///   cargo test --locked tm_flush_bench -- --ignored --nocapture
    #[test]
    #[ignore = "timing bench: run explicitly with --ignored --nocapture"]
    fn tm_flush_bench() {
        const SEED: usize = 500;
        const RUN: usize = 500;
        let payload = "x".repeat(800);
        let (dir, path) = temp_tm_path("bench");
        {
            let seeded = TranslationMemory::open(path.clone());
            for i in 0..SEED {
                seeded.store(format!("seed-{i:04}"), payload.clone());
            }
            seeded.flush();
        }
        let tm = TranslationMemory::open(path);
        assert_eq!(tm.stats().entries, SEED);
        let start = std::time::Instant::now();
        for i in 0..RUN {
            tm.store(format!("run-{i:04}"), payload.clone());
        }
        tm.flush();
        let elapsed = start.elapsed();
        assert_eq!(tm.stats().entries, SEED + RUN);
        eprintln!(
            "TM_FLUSH_BENCH seed={SEED} run={RUN} payload_bytes={} total_store_flush={elapsed:?}",
            payload.len()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
