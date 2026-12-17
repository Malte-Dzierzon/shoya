use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize};

use super::persist::FILE_VERSION;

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
pub(super) struct TmFile {
    #[serde(default = "default_version")]
    pub(super) version: u32,
    #[serde(default)]
    pub(super) entries: BTreeMap<String, String>,
    /// V2 source metadata by TM key. Absent in v1 files; entries
    /// without metadata keep hitting exactly but never suggest.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) sources: BTreeMap<String, TmSourceMeta>,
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
#[derive(serde::Serialize)]
pub(super) struct JournalLineWrite<'a> {
    pub(super) k: &'a str,
    pub(super) v: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) s: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) c: Option<&'a str>,
}
#[derive(serde::Deserialize)]
pub(super) struct JournalLine {
    pub(super) k: String,
    pub(super) v: String,
    #[serde(default)]
    pub(super) s: Option<String>,
    #[serde(default)]
    pub(super) c: Option<String>,
}
/// One pending delta: key, payload, optional source metadata.
pub(super) type PendingEntry = (String, String, Option<TmSourceMeta>);
/// Thread-safe exact-match cache backed by one JSON file. Locks are held
/// only for short in-memory edits (plus the synchronous flush write) —
/// never across an `.await`.
pub struct TranslationMemory {
    pub(super) path: PathBuf,
    pub(super) entries: Mutex<BTreeMap<String, String>>,
    /// V2 source metadata by key (absent for legacy/metadata-less entries).
    pub(super) sources: Mutex<BTreeMap<String, TmSourceMeta>>,
    /// Deltas not yet written to the journal, in store order.
    pub(super) pending: Mutex<Vec<PendingEntry>>,
    /// Serializes journal appends and snapshot compaction so their
    /// on-disk order always matches store order.
    pub(super) flush_lock: Mutex<()>,
    /// True while the journal holds deltas not yet folded into the
    /// snapshot file.
    pub(super) journal_dirty: AtomicBool,
    pub(super) dirty_new: AtomicUsize,
    pub(super) hits: AtomicU64,
    pub(super) misses: AtomicU64,
    pub(super) saved_tokens_est: AtomicU64,
    pub(super) fuzzy_queries: AtomicU64,
    pub(super) fuzzy_candidates: AtomicU64,
}
