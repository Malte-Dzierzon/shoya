//! Exact-match translation memory (TM): a persisted SHA-256-keyed cache of
//! translator drafts, shared across chapters and runs of one project.
//!
//! A lookup runs before every cacheable translator call; a hit replays the
//! stored `TranslatorOut` JSON and skips the LLM call entirely (tokens and
//! latency saved, counted in [`TmStats`]). A miss calls the model as before
//! and fills the cache afterwards. Only exact matches hit — [`TranslationMemory::get`]
//! is the only replay path, ever. On top of that, [`TranslationMemory::suggest`]
//! offers a lexical fuzzy search (char trigrams + edit distance) whose
//! candidates are *suggestions only*: callers may show them to the model as
//! reference material in the translation context, but a suggestion must
//! never skip the LLM call the way an exact hit does.
//! Feedback-conditioned retries (review/guard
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
//! `crate::fs::atomic_write` (temp → flush → rename, 0600). Between
//! full snapshots, periodic flushes append only the new deltas to a
//! sibling `translation-memory.json.journal.jsonl` (one JSON line per
//! entry, later lines win on replay) instead of rewriting the whole
//! map — rewriting everything every `FLUSH_EVERY_NEW` entries made a
//! run's persistence cost O(n²) in cache size. The single full flush
//! (atomic snapshot + journal truncation) happens at the end of a
//! pipeline run; a crash loses at most the unjournaled tail (under
//! `FLUSH_EVERY_NEW` entries), which only costs a re-translation,
//! never correctness. A torn final journal line (crash mid-append)
//! fails to parse and is skipped on replay.
//! Format v2 additionally persists, per entry, the normalized source text
//! and its context version (`sources`) — the hash-keyed store alone keeps
//! no plaintext, so without this metadata no fuzzy search could run after
//! a restart. V1 files (hash-only) still load and hit exactly; their
//! entries simply stay invisible to [`TranslationMemory::suggest`]. The
//! snapshot stays 0600 and atomic; journal lines carry the same metadata
//! (`s`/`c` fields, omitted for metadata-less entries) so periodic
//! flushes replay identically. Source text is never written to any log —
//! telemetry carries counts and scores only.
//!
//! Default: ON — exact hits make resume/retry after a stall or crash
//! nearly free in background runs, and the feedback bypass keeps repairs
//! honest. Disable with `--no-translation-memory` or
//! `SHOYA_NO_TRANSLATION_MEMORY=1`.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use sha2::{Digest, Sha256};

use crate::model::{AgentModel, SourceLanguage, TargetLanguage};

/// TM file name at the project root (sibling of `GLOSSARY.md`).
pub const TM_FILE: &str = "translation-memory.json";
/// New entries between background flushes during a run.
const FLUSH_EVERY_NEW: usize = 8;
/// On-disk format version. V1 files (hash-only, no source metadata) still
/// load and hit exactly; unknown versions load as an empty cache.
const FILE_VERSION: u32 = 2;
/// Minimum normalized source length (chars) for fuzzy suggestions.
/// Below this, one differing word flips meaning while trigram overlap
/// stays high, so no threshold separates true near-duplicates safely.
pub const FUZZY_MIN_SOURCE_CHARS: usize = 24;
/// Minimum char-trigram Dice score (permille). 850 rejects texts that
/// merely share vocabulary; a one-char typo in a sentence scores >950.
pub const FUZZY_MIN_TRIGRAM_PERMILLE: u32 = 850;
/// Minimum normalized Levenshtein similarity (permille): at most ~10% of chars
/// may differ, so extra-sentence insertions fail even when all original
/// trigrams survive as a subset.
pub const FUZZY_MIN_EDIT_PERMILLE: u32 = 900;
/// Minimum length ratio (permille) between query and candidate.
pub const FUZZY_MIN_LENGTH_RATIO_PERMILLE: u32 = 750;
/// Cap on returned suggestions; more would bloat the prompt reference.
pub const FUZZY_MAX_CANDIDATES: usize = 3;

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

pub(crate) fn hash_fields(fields: &[&str]) -> String {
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

/// Char-trigram set over `chars` (empty when fewer than 3 chars).
fn char_trigrams(chars: &[char]) -> BTreeSet<[char; 3]> {
    chars.windows(3).map(|w| [w[0], w[1], w[2]]).collect()
}

/// Dice coefficient over two trigram sets, permille (0–1000).
fn trigram_dice_permille(a: &BTreeSet<[char; 3]>, b: &BTreeSet<[char; 3]>) -> u32 {
    let total = a.len() + b.len();
    if total == 0 {
        return 1000;
    }
    let shared = a.intersection(b).count();
    ((2 * shared * 1000) / total) as u32
}

/// Normalized Levenshtein similarity permille: `1 - dist/max_len`.
/// Two-row DP over chars; callers gate on trigram Dice first, so this
/// O(n·m) pass only runs for plausible candidates.
fn edit_similarity_permille(a: &[char], b: &[char]) -> u32 {
    let max_len = a.len().max(b.len());
    if max_len == 0 {
        return 1000;
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur: Vec<usize> = vec![0; b.len() + 1];
    for i in 1..=a.len() {
        cur[0] = i;
        for j in 1..=b.len() {
            let cost = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    let dist = prev[b.len()];
    ((max_len - dist) * 1000 / max_len) as u32
}

/// Hit/miss accounting in the existing debug-counter style: folded into
/// one `debug.log` line per hit and one summary line at run end.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TmStats {
    pub hits: u64,
    pub misses: u64,
    pub saved_tokens_est: u64,
    pub entries: usize,
    /// Fuzzy suggestion queries served by `suggest()`.
    pub fuzzy_queries: u64,
    /// Total candidates returned across those queries.
    pub fuzzy_candidates: u64,
}

/// Per-entry source metadata persisted since format v2: the normalized
/// source plaintext plus the context version it was rendered under.
/// Fuzzy candidates are only ever drawn from entries whose context
/// version equals the query's. Kept in the same 0600 snapshot/journal
/// as the payloads; never logged.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TmSourceMeta {
    #[serde(rename = "s")]
    pub source: String,
    #[serde(rename = "c")]
    pub context_version: String,
}

/// One suggestion-only fuzzy candidate. Carrying the payload here is
/// not a license to replay it: callers inject it as reference material
/// and still run the model. Scores are permille (0–1000);
/// `score_permille` is the min of the two gate scores.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TmSuggestion {
    pub score_permille: u32,
    pub trigram_permille: u32,
    pub edit_permille: u32,
    pub source: String,
    pub payload: String,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct TmFile {
    #[serde(default = "default_version")]
    version: u32,
    #[serde(default)]
    entries: BTreeMap<String, String>,
    /// V2 source metadata by TM key. Absent in v1 files; entries
    /// without metadata keep hitting exactly but never suggest.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    sources: BTreeMap<String, TmSourceMeta>,
}

fn default_version() -> u32 {
    FILE_VERSION
}

impl Default for TmFile {
    fn default() -> Self {
        Self {
            version: FILE_VERSION,
            entries: BTreeMap::new(),
            sources: BTreeMap::new(),
        }
    }
}

/// Append-only delta journal next to the snapshot file:
/// `translation-memory.json.journal.jsonl`, one JSON line per entry.
fn journal_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".journal.jsonl");
    PathBuf::from(name)
}

#[derive(serde::Serialize)]
struct JournalLineWrite<'a> {
    k: &'a str,
    v: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    s: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    c: Option<&'a str>,
}

#[derive(serde::Deserialize)]
struct JournalLine {
    k: String,
    v: String,
    #[serde(default)]
    s: Option<String>,
    #[serde(default)]
    c: Option<String>,
}

/// One pending delta: key, payload, optional source metadata.
type PendingEntry = (String, String, Option<TmSourceMeta>);

/// Thread-safe exact-match cache backed by one JSON file. Locks are held
/// only for short in-memory edits (plus the synchronous flush write) —
/// never across an `.await`.
pub struct TranslationMemory {
    path: PathBuf,
    entries: Mutex<BTreeMap<String, String>>,
    /// V2 source metadata by key (absent for legacy/metadata-less entries).
    sources: Mutex<BTreeMap<String, TmSourceMeta>>,
    /// Deltas not yet written to the journal, in store order.
    pending: Mutex<Vec<PendingEntry>>,
    /// Serializes journal appends and snapshot compaction so their
    /// on-disk order always matches store order.
    flush_lock: Mutex<()>,
    /// True while the journal holds deltas not yet folded into the
    /// snapshot file.
    journal_dirty: AtomicBool,
    dirty_new: AtomicUsize,
    hits: AtomicU64,
    misses: AtomicU64,
    saved_tokens_est: AtomicU64,
    fuzzy_queries: AtomicU64,
    fuzzy_candidates: AtomicU64,
}

impl TranslationMemory {
    /// Open the cache at `path`, loading the snapshot and replaying the
    /// journal (later lines win); a missing or corrupt snapshot starts
    /// empty. V1 snapshots load exact-only (no source metadata).
    pub fn open(path: PathBuf) -> Self {
        let loaded = std::fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<TmFile>(&raw).ok())
            .filter(|f| f.version == 1 || f.version == FILE_VERSION);
        let mut entries = loaded
            .as_ref()
            .map(|f| f.entries.clone())
            .unwrap_or_default();
        let mut sources = loaded.map(|f| f.sources).unwrap_or_default();
        let journal = journal_path(&path);
        let mut journal_dirty = false;
        if let Ok(raw) = std::fs::read_to_string(&journal) {
            // A malformed line is a torn tail from a crash mid-append:
            // skip it and keep replaying — `open` terminates it with a
            // newline below so later appends stay line-aligned.
            for line in raw.lines() {
                if let Ok(entry) = serde_json::from_str::<JournalLine>(line) {
                    if let (Some(source), Some(ctx)) = (entry.s.clone(), entry.c.clone()) {
                        sources.insert(
                            entry.k.clone(),
                            TmSourceMeta {
                                source,
                                context_version: ctx,
                            },
                        );
                    } else {
                        sources.remove(&entry.k);
                    }
                    entries.insert(entry.k, entry.v);
                    journal_dirty = true;
                }
            }
            if !raw.is_empty() && !raw.ends_with('\n') {
                let _ = std::fs::OpenOptions::new()
                    .append(true)
                    .open(&journal)
                    .and_then(|mut f| f.write_all(b"\n"));
            }
        }
        Self {
            path,
            entries: Mutex::new(entries),
            sources: Mutex::new(sources),
            pending: Mutex::new(Vec::new()),
            flush_lock: Mutex::new(()),
            journal_dirty: AtomicBool::new(journal_dirty),
            dirty_new: AtomicUsize::new(0),
            hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
            saved_tokens_est: AtomicU64::new(0),
            fuzzy_queries: AtomicU64::new(0),
            fuzzy_candidates: AtomicU64::new(0),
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
                crate::debug::wire::append(&format!(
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

    /// Lexical fuzzy search over stored sources — suggestions only.
    ///
    /// Returns up to [`FUZZY_MAX_CANDIDATES`] entries whose normalized
    /// source clears *both* gates (char-trigram Dice and normalized
    /// Levenshtein similarity, see the `FUZZY_MIN_*` constants) **and**
    /// whose stored context version equals `context_version`. A
    /// suggestion is reference material for the caller, never a replay:
    /// this method does not touch the hit/miss counters of [`Self::get`],
    /// does not promote anything, and the same near-duplicate source
    /// still misses via `get()` afterwards. Legacy (v1/metadata-less)
    /// entries are invisible here. No source or payload text is logged.
    pub fn suggest(&self, source: &str, context_version: &str) -> Vec<TmSuggestion> {
        self.fuzzy_queries.fetch_add(1, Ordering::Relaxed);
        let query_chars: Vec<char> = normalize_source(source).chars().collect();
        if query_chars.len() < FUZZY_MIN_SOURCE_CHARS {
            return Vec::new();
        }
        let query_trigrams = char_trigrams(&query_chars);
        // Snapshot only (key, source) pairs for the matching context
        // under the sources lock — no payloads are cloned here. Scoring
        // runs lock-free over the snapshot, and payloads are fetched
        // afterwards for the surviving winners only (≤
        // [`FUZZY_MAX_CANDIDATES`] clones instead of one per entry).
        // This keeps the async translator path from cloning the whole
        // same-context corpus and scoring under any lock.
        let candidates: Vec<(String, String)> = {
            let sources = self.sources.lock().unwrap_or_else(|e| e.into_inner());
            sources
                .iter()
                .filter(|(_, meta)| meta.context_version == context_version)
                .map(|(key, meta)| (key.clone(), meta.source.clone()))
                .collect()
        };
        // (score, key, trigram, edit, source) — payload deliberately absent.
        let mut scored: Vec<(u32, String, u32, u32, String)> = Vec::new();
        for (key, cand_source) in candidates {
            let cand_chars: Vec<char> = cand_source.chars().collect();
            if cand_chars.len() < FUZZY_MIN_SOURCE_CHARS {
                continue;
            }
            let (min_len, max_len) = (
                query_chars.len().min(cand_chars.len()),
                query_chars.len().max(cand_chars.len()),
            );
            if ((min_len * 1000 / max_len.max(1)) as u32) < FUZZY_MIN_LENGTH_RATIO_PERMILLE {
                continue;
            }
            let trigram = trigram_dice_permille(&query_trigrams, &char_trigrams(&cand_chars));
            if trigram < FUZZY_MIN_TRIGRAM_PERMILLE {
                continue;
            }
            let edit = edit_similarity_permille(&query_chars, &cand_chars);
            if edit < FUZZY_MIN_EDIT_PERMILLE {
                continue;
            }
            scored.push((trigram.min(edit), key, trigram, edit, cand_source));
        }
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let mut winners: Vec<(u32, u32, u32, String, String)> = Vec::new();
        let mut seen_sources: BTreeSet<String> = BTreeSet::new();
        for (score, key, trigram, edit, cand_source) in scored {
            if !seen_sources.insert(cand_source.clone()) {
                continue;
            }
            // Winner's payload, fetched last: re-validate that the
            // snapshot's source/context pairing is still the stored
            // one, so a concurrent replace can never pair a stale
            // source score with a newer payload (or vice versa).
            let payload = {
                let sources = self.sources.lock().unwrap_or_else(|e| e.into_inner());
                match sources.get(&key) {
                    Some(meta)
                        if meta.source == cand_source
                            && meta.context_version == context_version =>
                    {
                        let entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
                        entries.get(&key).cloned()
                    }
                    _ => None,
                }
            };
            if let Some(payload) = payload {
                winners.push((score, trigram, edit, cand_source, payload));
            }
            if winners.len() >= FUZZY_MAX_CANDIDATES {
                break;
            }
        }
        let suggestions: Vec<TmSuggestion> = winners
            .into_iter()
            .map(|(score, trigram, edit, source, payload)| TmSuggestion {
                score_permille: score,
                trigram_permille: trigram,
                edit_permille: edit,
                source,
                payload,
            })
            .collect();
        if !suggestions.is_empty() {
            self.fuzzy_candidates
                .fetch_add(suggestions.len() as u64, Ordering::Relaxed);
            let best = suggestions.first().map_or(0, |s| s.score_permille);
            crate::debug::wire::append(&format!(
                "tm fuzzy-suggest candidates={} best_permille={best}",
                suggestions.len()
            ));
        }
        suggestions
    }

    /// Insert or replace one entry without source metadata; periodic
    /// flushes journal only the pending deltas (see module docs). Any
    /// metadata previously stored for `key` is dropped with the old
    /// payload — a metadata-less payload must never inherit a stale
    /// source/context pairing.
    pub fn store(&self, key: String, payload: String) {
        self.store_inner(key, payload, None);
    }

    /// Insert or replace one entry together with its normalized source
    /// and context version, making it eligible for [`Self::suggest`]
    /// (still exact-only via [`Self::get`]). This is the v2 write path
    /// the translator uses; [`Self::store`] remains for plain payloads.
    pub fn store_with_source(
        &self,
        key: String,
        payload: String,
        source: &str,
        context_version: &str,
    ) {
        self.store_inner(
            key,
            payload,
            Some(TmSourceMeta {
                source: normalize_source(source),
                context_version: context_version.to_string(),
            }),
        );
    }

    fn store_inner(&self, key: String, payload: String, meta: Option<TmSourceMeta>) {
        if payload.is_empty() {
            return;
        }
        let entry: PendingEntry = (key.clone(), payload.clone(), meta.clone());
        let is_new = {
            let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            guard.insert(key.clone(), payload).is_none()
        };
        {
            let mut sources = self.sources.lock().unwrap_or_else(|e| e.into_inner());
            match &meta {
                Some(meta) => {
                    sources.insert(key, meta.clone());
                }
                None => {
                    sources.remove(&key);
                }
            }
        }
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(entry);
        if is_new && self.dirty_new.fetch_add(1, Ordering::Relaxed) + 1 >= FLUSH_EVERY_NEW {
            self.append_pending();
        }
    }

    /// Append the pending deltas to the journal (one JSON line each,
    /// 0600, synced). Best-effort: on failure the deltas stay pending
    /// and the next periodic flush or run-end [`Self::flush`] retries.
    fn append_pending(&self) {
        let _guard = self.flush_lock.lock().unwrap_or_else(|e| e.into_inner());
        let batch = std::mem::take(&mut *self.pending.lock().unwrap_or_else(|e| e.into_inner()));
        if batch.is_empty() {
            return;
        }
        if let Err(e) = self.append_journal(&batch) {
            crate::debug::wire::append(&format!("tm journal append failed: {e}"));
            let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            pending.splice(0..0, batch);
            return;
        }
        self.journal_dirty.store(true, Ordering::Relaxed);
        self.dirty_new.store(0, Ordering::Relaxed);
    }

    fn append_journal(&self, batch: &[PendingEntry]) -> std::io::Result<()> {
        let journal = journal_path(&self.path);
        crate::fs::ensure_parent_dir(&journal)?;
        let mut buf = String::new();
        for (k, v, meta) in batch {
            buf.push_str(&serde_json::to_string(&JournalLineWrite {
                k,
                v,
                s: meta.as_ref().map(|m| m.source.as_str()),
                c: meta.as_ref().map(|m| m.context_version.as_str()),
            })?);
            buf.push('\n');
        }
        let mut opts = std::fs::OpenOptions::new();
        opts.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(&journal)?;
        file.write_all(buf.as_bytes())?;
        file.sync_all()
    }

    /// The one full flush: atomically snapshot every entry (0600) and
    /// truncate the journal. A crash between the snapshot rename and
    /// the journal removal is harmless — replaying entries the
    /// snapshot already holds is idempotent. No-op when nothing is
    /// pending and the journal is already folded in. Best-effort: a
    /// failed snapshot falls back to journaling the pending deltas so
    /// durability is never worse than the periodic path.
    pub fn flush(&self) {
        let _guard = self.flush_lock.lock().unwrap_or_else(|e| e.into_inner());
        let batch = std::mem::take(&mut *self.pending.lock().unwrap_or_else(|e| e.into_inner()));
        if batch.is_empty() && !self.journal_dirty.load(Ordering::Relaxed) {
            self.dirty_new.store(0, Ordering::Relaxed);
            return;
        }
        let file = TmFile {
            version: FILE_VERSION,
            entries: self
                .entries
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
            sources: self
                .sources
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
        };
        let snapshot = serde_json::to_string(&file)
            .ok()
            .and_then(|json| crate::fs::atomic_write(&self.path, json.as_bytes(), 0o600).ok());
        match snapshot {
            Some(()) => {
                let _ = std::fs::remove_file(journal_path(&self.path));
                self.journal_dirty.store(false, Ordering::Relaxed);
                self.dirty_new.store(0, Ordering::Relaxed);
            }
            None => {
                crate::debug::wire::append("tm flush failed: snapshot write failed");
                if batch.is_empty() {
                    return;
                }
                match self.append_journal(&batch) {
                    Ok(()) => {
                        self.journal_dirty.store(true, Ordering::Relaxed);
                        self.dirty_new.store(0, Ordering::Relaxed);
                    }
                    Err(e) => {
                        crate::debug::wire::append(&format!("tm journal append failed: {e}"));
                        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
                        pending.splice(0..0, batch);
                    }
                }
            }
        }
    }

    pub fn stats(&self) -> TmStats {
        TmStats {
            hits: self.hits.load(Ordering::Relaxed),
            misses: self.misses.load(Ordering::Relaxed),
            saved_tokens_est: self.saved_tokens_est.load(Ordering::Relaxed),
            entries: self.entries.lock().unwrap_or_else(|e| e.into_inner()).len(),
            fuzzy_queries: self.fuzzy_queries.load(Ordering::Relaxed),
            fuzzy_candidates: self.fuzzy_candidates.load(Ordering::Relaxed),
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

    #[test]
    fn journal_replay_hits_after_restart_without_run_end_flush() {
        let (dir, path) = temp_tm_path("journal-replay");
        let keys: Vec<String> = (0..FLUSH_EVERY_NEW + 2)
            .map(|i| key_with(&format!("source {i}"), "v1"))
            .collect();
        {
            let tm = TranslationMemory::open(path.clone());
            for (i, key) in keys.iter().enumerate() {
                tm.store(key.clone(), format!("{{\"translated_text\":\"v{i}\"}}"));
            }
            // No flush(): a crash here must still replay every entry the
            // periodic journal append already wrote (the first
            // FLUSH_EVERY_NEW stores); the unjournaled tail may be lost,
            // exactly as with the old batched full flushes.
            assert!(journal_path(&path).exists(), "periodic flush must journal");
        }
        let reopened = TranslationMemory::open(path);
        for (i, key) in keys[..FLUSH_EVERY_NEW].iter().enumerate() {
            assert_eq!(
                reopened
                    .get(key, &format!("source {i}"))
                    .unwrap_or_default(),
                format!("{{\"translated_text\":\"v{i}\"}}"),
                "journaled entry {i} must hit after restart"
            );
        }
        assert_eq!(reopened.stats().entries, FLUSH_EVERY_NEW);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn journal_replay_applies_replacements_and_skips_torn_tail() {
        let (dir, path) = temp_tm_path("journal-torn");
        let key = key_with("replace me", "v1");
        {
            let tm = TranslationMemory::open(path.clone());
            tm.store(key.clone(), "v1-payload".into());
            for i in 0..FLUSH_EVERY_NEW - 1 {
                tm.store(format!("filler-{i}"), "x".into());
            }
            // Replacement + enough new entries to journal it too.
            tm.store(key.clone(), "v2-payload".into());
            for i in 0..FLUSH_EVERY_NEW {
                tm.store(format!("more-{i}"), "y".into());
            }
        }
        // Simulate a crash mid-append: torn final line, no newline.
        {
            use std::io::Write as _;
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open(journal_path(&path))
                .expect("journal exists");
            f.write_all(b"{\"k\":\"torn\",\"v\":\"unterminated")
                .expect("append torn tail");
        }
        let reopened = TranslationMemory::open(path.clone());
        assert_eq!(
            reopened.get(&key, "replace me").as_deref(),
            Some("v2-payload"),
            "later journal line must win over the snapshot-era value"
        );
        assert_eq!(
            reopened.stats().entries,
            1 + (FLUSH_EVERY_NEW - 1) + FLUSH_EVERY_NEW
        );
        // Appends after the terminated torn line must stay replayable.
        for i in 0..FLUSH_EVERY_NEW {
            reopened.store(format!("after-{i}"), "z".into());
        }
        drop(reopened);
        let again = TranslationMemory::open(path);
        assert_eq!(again.get(&key, "replace me").as_deref(), Some("v2-payload"));
        assert_eq!(
            again.get("after-0", "after-0").as_deref(),
            Some("z"),
            "entries journaled after a torn tail must not be swallowed by it"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn flush_compacts_journal_into_snapshot_and_is_noop_when_clean() {
        let (dir, path) = temp_tm_path("journal-compact");
        let tm = TranslationMemory::open(path.clone());
        for i in 0..FLUSH_EVERY_NEW + 3 {
            tm.store(format!("key-{i}"), format!("value-{i}"));
        }
        assert!(journal_path(&path).exists());
        tm.flush();
        assert!(
            !journal_path(&path).exists(),
            "run-end flush must fold the journal into the snapshot"
        );
        let snapshot = std::fs::read_to_string(&path).expect("snapshot written");
        let parsed: TmFile = serde_json::from_str(&snapshot).expect("snapshot parses");
        assert_eq!(parsed.version, FILE_VERSION);
        assert_eq!(parsed.entries.len(), FLUSH_EVERY_NEW + 3, "no entry lost");
        tm.flush();
        assert_eq!(
            std::fs::read_to_string(&path).expect("snapshot still there"),
            snapshot,
            "clean flush must not rewrite the snapshot"
        );
        drop(tm);
        let reopened = TranslationMemory::open(path);
        assert_eq!(reopened.stats().entries, FLUSH_EVERY_NEW + 3);
        assert_eq!(reopened.get("key-0", "key-0").as_deref(), Some("value-0"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    const FUZZY_BASE: &str =
        "Der alte Mann öffnete langsam die Tür des verlassenen Hauses und trat ein.";
    const FUZZY_TYPO: &str =
        "Der alte Mann öffnete langsam die Tür des verlassenen Hauses und trat ein!";

    #[test]
    fn fuzzy_suggests_typo_but_get_never_replays_it() {
        let (dir, path) = temp_tm_path("fuzzy-typo");
        let tm = TranslationMemory::open(path);
        let base_key = key_with(FUZZY_BASE, "v1");
        let typo_key = key_with(FUZZY_TYPO, "v1");
        tm.store_with_source(
            base_key,
            "{\"translated_text\":\"alt\"}".into(),
            FUZZY_BASE,
            "v1",
        );
        // The exact path stays the only replay path: the typo's own key
        // misses even though a near-identical source is stored.
        assert!(
            tm.get(&typo_key, FUZZY_TYPO).is_none(),
            "fuzzy similarity must never turn get() into a replay"
        );
        let suggestions = tm.suggest(FUZZY_TYPO, "v1");
        assert_eq!(suggestions.len(), 1, "one-char typo must be suggested");
        let s = &suggestions[0];
        assert_eq!(s.source, FUZZY_BASE);
        assert!(s.payload.contains("alt"));
        assert!(
            s.trigram_permille >= FUZZY_MIN_TRIGRAM_PERMILLE,
            "trigram dice {} below threshold",
            s.trigram_permille
        );
        assert!(
            s.edit_permille >= FUZZY_MIN_EDIT_PERMILLE,
            "edit similarity {} below threshold",
            s.edit_permille
        );
        assert_eq!(s.score_permille, s.trigram_permille.min(s.edit_permille));
        // Suggesting must not promote the entry: get() still misses.
        assert!(tm.get(&typo_key, FUZZY_TYPO).is_none());
        let stats = tm.stats();
        assert_eq!(stats.hits, 0);
        assert_eq!(stats.fuzzy_queries, 1);
        assert_eq!(stats.fuzzy_candidates, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fuzzy_rejects_other_context_distant_short_and_length_mismatch() {
        let (dir, path) = temp_tm_path("fuzzy-reject");
        let tm = TranslationMemory::open(path);
        tm.store_with_source(
            key_with(FUZZY_BASE, "v1"),
            "payload".into(),
            FUZZY_BASE,
            "v1",
        );
        tm.store_with_source(
            key_with("Anna geht nach Hause.", "v1"),
            "short".into(),
            "Anna geht nach Hause.",
            "v1",
        );
        // Same text, different context version: never a candidate —
        // a renamed glossary term invalidates references as well as keys.
        assert!(
            tm.suggest(FUZZY_TYPO, "v2").is_empty(),
            "context-version mismatch must exclude candidates"
        );
        // Topically related but lexically distant prose stays below both
        // thresholds (edit similarity well under 900 permille).
        assert!(
            tm.suggest(
                "Die junge Frau schloss eilig das Tor des belebten Hofes und ging fort.",
                "v1"
            )
            .is_empty(),
            "distant text must not be suggested"
        );
        // Short strings are excluded by the minimum-length gate: at this
        // size a single differing word flips meaning while trigram dice
        // still looks high, so no threshold could separate them safely.
        assert!(
            tm.suggest("Anna geht nach Haus.", "v1").is_empty(),
            "sources under the minimum length must never be suggested"
        );
        // A near-doubling of length fails the length-ratio/edit gates even
        // though every original trigram survives as a subset.
        let doubled = format!("{FUZZY_BASE} Er sah sich um und lächelte bitter.");
        assert!(
            tm.suggest(&doubled, "v1").is_empty(),
            "length-mismatched text must not be suggested"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fuzzy_metadata_persists_v2_and_v1_files_still_load_exact_only() {
        let (dir, path) = temp_tm_path("fuzzy-persist");
        std::fs::create_dir_all(&dir).expect("temp dir");
        let v1_key = key_with("legacy source text here", "v1");
        std::fs::write(
            &path,
            format!("{{\"version\":1,\"entries\":{{\"{v1_key}\":\"legacy-payload\"}}}}"),
        )
        .expect("write v1 fixture");
        let tm = TranslationMemory::open(path.clone());
        assert_eq!(
            tm.get(&v1_key, "legacy source text here").as_deref(),
            Some("legacy-payload"),
            "v1 exact entries must keep hitting after the format bump"
        );
        assert!(
            tm.suggest("legacy source text here!", "v1").is_empty(),
            "v1 entries carry no source metadata and stay fuzzy-invisible"
        );
        tm.store_with_source(
            key_with(FUZZY_BASE, "v1"),
            "{\"translated_text\":\"neu\"}".into(),
            FUZZY_BASE,
            "v1",
        );
        tm.flush();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path)
                .expect("snapshot metadata")
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600, "TM snapshot must stay 0600");
        }
        let parsed: TmFile =
            serde_json::from_str(&std::fs::read_to_string(&path).expect("snapshot")).expect("v2");
        assert_eq!(parsed.version, FILE_VERSION);
        assert!(
            parsed.sources.contains_key(&key_with(FUZZY_BASE, "v1")),
            "v2 snapshot must persist the source metadata"
        );
        drop(tm);
        let reopened = TranslationMemory::open(path);
        assert_eq!(reopened.suggest(FUZZY_TYPO, "v1").len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fuzzy_metadata_survives_journal_replay() {
        let (dir, path) = temp_tm_path("fuzzy-journal");
        {
            let tm = TranslationMemory::open(path.clone());
            for i in 0..FLUSH_EVERY_NEW {
                let src = if i == 3 {
                    format!("{FUZZY_BASE} Er nickte kurz und wartete.")
                } else {
                    format!(
                        "Ganz anderer Abschnitt Nummer {i} mit eigenem Inhalt, eigenen Namen und einer eigenen Laenge."
                    )
                };
                tm.store_with_source(format!("filler-{i}"), "x".into(), &src, "v1");
            }
            assert!(journal_path(&path).exists(), "periodic flush must journal");
        }
        let reopened = TranslationMemory::open(path);
        let near = "Der alte Mann öffnete langsam die Tür des verlassenen Hauses und trat ein! Er nickte kurz und wartete.";
        let suggestions = reopened.suggest(near, "v1");
        assert_eq!(suggestions.len(), 1, "journaled metadata must replay");
        assert!(suggestions[0].source.contains("Er nickte kurz"));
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
