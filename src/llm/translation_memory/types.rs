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
/// Since format v3 the entry also carries its fuzzy binding (source/
/// target code, prompt version, provider/model/effort — the same
/// discriminator fields the exact key hashes). Fuzzy candidates are
/// only ever drawn from entries whose context version *and* binding
/// equal the query's; v2 entries deserialize with empty binding
/// fields and therefore never match a real binding (they keep hitting
/// exactly via `get()`, but stay suggestion-invisible — cold, never
/// silently trusted). Kept in the same 0600 snapshot/journal as the
/// payloads; never logged.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct TmSourceMeta {
    #[serde(rename = "s")]
    pub source: String,
    #[serde(rename = "c")]
    pub context_version: String,
    #[serde(rename = "l", default)]
    pub source_code: String,
    #[serde(rename = "t", default)]
    pub target_code: String,
    #[serde(rename = "pv", default)]
    pub prompt_version: String,
    #[serde(rename = "pr", default)]
    pub provider: String,
    #[serde(rename = "md", default)]
    pub model: String,
    #[serde(rename = "ef", default)]
    pub effort: String,
}

/// Binding a fuzzy query/store pair must agree on before a stored
/// entry may be suggested: effective source code, target code,
/// prompt version and provider/model/effort — the exact-key
/// discriminators minus the source text itself (which fuzzy matching
/// compares lexically) and the context version (passed separately).
/// Built by [`super::keys::fuzzy_binding`]; never construct empty
/// fields for a real query (an all-empty binding only matches
/// binding-less legacy entries, which `matches` still rejects).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TmFuzzyBinding {
    pub source_code: String,
    pub target_code: String,
    pub prompt_version: String,
    pub provider: String,
    pub model: String,
    pub effort: String,
}

impl TmFuzzyBinding {
    /// Stamp this binding onto stored metadata (v3 write path).
    pub fn stamp(&self, meta: &mut TmSourceMeta) {
        meta.source_code.clone_from(&self.source_code);
        meta.target_code.clone_from(&self.target_code);
        meta.prompt_version.clone_from(&self.prompt_version);
        meta.provider.clone_from(&self.provider);
        meta.model.clone_from(&self.model);
        meta.effort.clone_from(&self.effort);
    }
    /// True when `meta` was stored under exactly this binding. The
    /// always-non-empty discriminators (source/target/prompt) must
    /// be present on the entry, so binding-less v2 metadata can
    /// never match — not even an accidental empty query binding.
    pub fn matches(&self, meta: &TmSourceMeta) -> bool {
        !meta.source_code.is_empty()
            && !meta.target_code.is_empty()
            && !meta.prompt_version.is_empty()
            && meta.source_code == self.source_code
            && meta.target_code == self.target_code
            && meta.prompt_version == self.prompt_version
            && meta.provider == self.provider
            && meta.model == self.model
            && meta.effort == self.effort
    }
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) l: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) t: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) pv: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) pr: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) md: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) ef: Option<&'a str>,
}
#[derive(serde::Deserialize)]
pub(super) struct JournalLine {
    pub(super) k: String,
    pub(super) v: String,
    #[serde(default)]
    pub(super) s: Option<String>,
    #[serde(default)]
    pub(super) c: Option<String>,
    #[serde(default)]
    pub(super) l: Option<String>,
    #[serde(default)]
    pub(super) t: Option<String>,
    #[serde(default)]
    pub(super) pv: Option<String>,
    #[serde(default)]
    pub(super) pr: Option<String>,
    #[serde(default)]
    pub(super) md: Option<String>,
    #[serde(default)]
    pub(super) ef: Option<String>,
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
    /// Fuzzy suggestions opt-in switch, read from the environment at
    /// `open` (default off — see `fuzzy::env_fuzzy_enabled`).
    pub(super) fuzzy_enabled: AtomicBool,
    /// Candidates actually trigram-scored by `suggest()` (budget proof).
    pub(super) fuzzy_scanned: AtomicU64,
}
