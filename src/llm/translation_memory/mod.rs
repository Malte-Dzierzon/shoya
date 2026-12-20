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
//! Format v3 additionally persists, per entry, the normalized source text,
//! its context version and its fuzzy binding (`sources`) — the hash-keyed
//! store alone keeps no plaintext, so without this metadata no fuzzy
//! search could run after a restart, and without the binding a fuzzy
//! candidate could come from a different language direction, model or
//! prompt stand than the query. V1 files (hash-only) and v2 files
//! (metadata without binding) still load and hit exactly; their entries
//! simply stay invisible to [`TranslationMemory::suggest`]. The snapshot
//! stays 0600 and atomic; journal lines carry the same metadata
//! (`s`/`c` plus the v3 binding fields, omitted for metadata-less
//! entries) so periodic flushes replay identically. Source text is
//! never written to any log — telemetry carries counts and scores only.
//! At run end the pipeline appends one structured [`TmRunStats`] line to
//! `tm-stats.jsonl` at the project root (0600, counts only, not
//! debug-gated) so fuzzy yield can be aggregated over runs with
//! [`aggregate_tm_stats`] (U8/Q5 measurement).
//!
//! Default: exact TM ON — hits make resume/retry after a stall or crash
//! nearly free in background runs, and the feedback bypass keeps repairs
//! honest. Disable with `--no-translation-memory` or
//! `SHOYA_NO_TRANSLATION_MEMORY=1`.
//!
//! Fuzzy suggestions are default **off** (exact-only, the v1 behavior):
//! production queries showed no useful candidates (the same-context
//! gate means two different chunks essentially never share a pool — the
//! context version hashes each chunk's own window/continuity), and the
//! uncapped scan scaled with store size. [`TranslationMemory::suggest`]
//! stays implemented and capped ([`FUZZY_MAX_SCORED`]) for reactivation
//! via opt-in `SHOYA_TM_FUZZY=1` or `--tm-fuzzy`.

mod fuzzy;
mod keys;
mod persist;
mod stats;
mod store;
mod types;

pub use fuzzy::{
    FUZZY_MAX_CANDIDATES, FUZZY_MAX_SCORED, FUZZY_MIN_EDIT_PERMILLE,
    FUZZY_MIN_LENGTH_RATIO_PERMILLE, FUZZY_MIN_SOURCE_CHARS, FUZZY_MIN_TRIGRAM_PERMILLE,
    fuzzy_enabled,
};
pub(crate) use keys::hash_fields;
pub use keys::{
    context_version, fuzzy_binding, fuzzy_binding_for_code, normalize_source, prompt_version,
    tm_key,
};
pub use persist::{TM_FILE, enabled, existing_for_project, for_project, tm_path};
pub use stats::{
    TM_STATS_FILE, TmRunStats, TmStatsAggregate, TmStatsAggregation, aggregate_tm_stats,
    append_tm_run_stats, tm_stats_path,
};
pub use types::{TmFuzzyBinding, TmSourceMeta, TmStats, TmSuggestion, TranslationMemory};

#[cfg(test)]
pub(super) mod test_support {
    use std::path::PathBuf;

    use crate::model::{AgentModel, SourceLanguage, TargetLanguage};

    use super::{TM_FILE, TmFuzzyBinding, fuzzy_binding, prompt_version, tm_key};

    pub(super) fn model(id: &str) -> AgentModel {
        AgentModel::openrouter(id)
    }

    pub(super) fn key_with(source: &str, version: &str) -> String {
        key_with_prompt(source, version, &prompt_version("pack", "schema"))
    }

    pub(super) fn key_with_prompt(source: &str, version: &str, prompt: &str) -> String {
        tm_key(
            source,
            SourceLanguage::Japanese,
            TargetLanguage::German,
            &model("test/model"),
            version,
            prompt,
        )
    }

    /// The binding `key_with` renders under (Japanese→German,
    /// `test/model`, pack/schema prompt) — store and query must use
    /// this exact value for a suggestion to fire.
    pub(super) fn binding() -> TmFuzzyBinding {
        fuzzy_binding(
            SourceLanguage::Japanese,
            TargetLanguage::German,
            &model("test/model"),
            &prompt_version("pack", "schema"),
        )
    }

    pub(super) fn temp_tm_path(label: &str) -> (PathBuf, PathBuf) {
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
}
