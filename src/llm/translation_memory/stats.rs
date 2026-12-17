//! Structured per-run TM stats (U8, Q5 measurement): one JSON line per
//! pipeline run appended to `tm-stats.jsonl` at the project root (next to
//! `translation-memory.json`, shared by every volume of the project).
//!
//! The line carries counts only — never source text or payloads. Appending
//! is deliberately not gated on `debug::enabled()`: the Q5 decision (keep
//! vs. drop fuzzy suggestions) needs measurements from normal runs,
//! including `SHOYA_DEBUG=0` ones. The file is created 0600 like the TM
//! snapshot/journal. Aggregation ([`aggregate_tm_stats`]) is a pure
//! function over lines so it stays testable without a filesystem and can
//! be replayed over the whole history later.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use serde::{Deserialize, Serialize};

use super::types::{TmStats, TranslationMemory};

/// File name at the project root (sibling of `translation-memory.json`).
pub const TM_STATS_FILE: &str = "tm-stats.jsonl";
/// On-disk line version. Additive fields only; breaking changes bump this
/// and [`aggregate_tm_stats`] tolerates older lines via serde defaults.
pub const TM_STATS_VERSION: u32 = 1;

/// Project-root path of the per-run stats file.
pub fn tm_stats_path(root: &Path) -> PathBuf {
    root.join(TM_STATS_FILE)
}

/// One pipeline run's TM counters (deltas since the previous line — see
/// [`TranslationMemory::take_run_stats`]), plus the run's language pair
/// when the caller knows it (empty = unattributed, lands in the global
/// aggregate only).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TmRunStats {
    #[serde(default)]
    pub v: u32,
    /// Unix seconds at run end.
    pub ts: u64,
    /// Runs this line accounts for (always 1 today; kept explicit so a
    /// batched writer could fold several runs into one line).
    pub runs: u64,
    pub fuzzy_queries: u64,
    pub fuzzy_candidates: u64,
    pub hits: u64,
    pub misses: u64,
    pub saved_tokens_est: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source_code: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub target_code: String,
}

impl TmRunStats {
    pub fn new(stats: &TmStats, source_code: &str, target_code: &str, ts_unix_secs: u64) -> Self {
        Self {
            v: TM_STATS_VERSION,
            ts: ts_unix_secs,
            runs: 1,
            fuzzy_queries: stats.fuzzy_queries,
            fuzzy_candidates: stats.fuzzy_candidates,
            hits: stats.hits,
            misses: stats.misses,
            saved_tokens_est: stats.saved_tokens_est,
            source_code: source_code.to_string(),
            target_code: target_code.to_string(),
        }
    }
}

/// Append one run line to `tm-stats.jsonl` under `root` (0600 on create,
/// synced — one small append per run, durability over throughput).
pub fn append_tm_run_stats(root: &Path, line: &TmRunStats) -> std::io::Result<()> {
    let path = tm_stats_path(root);
    crate::fs::ensure_parent_dir(&path)?;
    let json = serde_json::to_string(line)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let mut opts = std::fs::OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(&path)?;
    file.write_all(json.as_bytes())?;
    file.write_all(b"\n")?;
    file.sync_all()
}

/// Summed counters over a set of run lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TmStatsAggregate {
    pub runs: u64,
    pub fuzzy_queries: u64,
    pub fuzzy_candidates: u64,
    pub hits: u64,
    pub misses: u64,
    pub saved_tokens_est: u64,
}

impl TmStatsAggregate {
    fn add_run(&mut self, line: &TmRunStats) {
        self.runs = self.runs.saturating_add(line.runs);
        self.fuzzy_queries = self.fuzzy_queries.saturating_add(line.fuzzy_queries);
        self.fuzzy_candidates = self.fuzzy_candidates.saturating_add(line.fuzzy_candidates);
        self.hits = self.hits.saturating_add(line.hits);
        self.misses = self.misses.saturating_add(line.misses);
        self.saved_tokens_est = self.saved_tokens_est.saturating_add(line.saved_tokens_est);
    }

    /// Fuzzy candidates per fuzzy query — the Q5 hit quote available from
    /// run totals (0.0 when no query ran). Can exceed 1.0 when queries
    /// return several candidates; it is a yield rate, not a probability.
    pub fn hit_quote(&self) -> f64 {
        if self.fuzzy_queries == 0 {
            0.0
        } else {
            self.fuzzy_candidates as f64 / self.fuzzy_queries as f64
        }
    }

    /// Exact-cache hit rate (`hits / (hits + misses)`, 0.0 when neither ran).
    pub fn exact_hit_quote(&self) -> f64 {
        let total = self.hits + self.misses;
        if total == 0 {
            0.0
        } else {
            self.hits as f64 / total as f64
        }
    }
}

/// Aggregation result: one global total plus per-language-pair subtotals
/// for the lines that carried a pair (`"ja->de"` keys).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TmStatsAggregation {
    pub global: TmStatsAggregate,
    pub by_language: BTreeMap<String, TmStatsAggregate>,
}

/// Sum `tm-stats.jsonl` contents. Blank and unparseable lines are skipped
/// (a crash-torn final line must never lose the whole history). Pure: no
/// filesystem access.
pub fn aggregate_tm_stats(lines: &str) -> TmStatsAggregation {
    let mut out = TmStatsAggregation::default();
    for line in lines.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(rec) = serde_json::from_str::<TmRunStats>(line) else {
            continue;
        };
        out.global.add_run(&rec);
        if !rec.source_code.is_empty() && !rec.target_code.is_empty() {
            out.by_language
                .entry(format!("{}->{}", rec.source_code, rec.target_code))
                .or_default()
                .add_run(&rec);
        }
    }
    out
}

impl TranslationMemory {
    /// Snapshot the counters and reset them to zero, so each run-end stats
    /// line accounts for exactly that run (summing lines never double-
    /// counts a long-lived process). `entries` is a gauge (current cache
    /// size), reported but never summed by the aggregation.
    pub fn take_run_stats(&self) -> TmStats {
        TmStats {
            hits: self.hits.swap(0, Ordering::Relaxed),
            misses: self.misses.swap(0, Ordering::Relaxed),
            saved_tokens_est: self.saved_tokens_est.swap(0, Ordering::Relaxed),
            entries: self.entries.lock().unwrap_or_else(|e| e.into_inner()).len(),
            fuzzy_queries: self.fuzzy_queries.swap(0, Ordering::Relaxed),
            fuzzy_candidates: self.fuzzy_candidates.swap(0, Ordering::Relaxed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::translation_memory::test_support::temp_tm_path;

    #[test]
    fn aggregate_sums_fixture_and_skips_broken_lines() {
        let lines = "\
{\"v\":1,\"ts\":1,\"runs\":1,\"fuzzy_queries\":10,\"fuzzy_candidates\":4,\"hits\":30,\"misses\":10,\"saved_tokens_est\":100,\"source_code\":\"ja\",\"target_code\":\"de\"}\n\
{\"v\":1,\"ts\":2,\"runs\":1,\"fuzzy_queries\":30,\"fuzzy_candidates\":6,\"hits\":10,\"misses\":30,\"saved_tokens_est\":50,\"source_code\":\"ja\",\"target_code\":\"de\"}\n\
{\"v\":1,\"ts\":3,\"runs\":1,\"fuzzy_queries\":5,\"fuzzy_candidates\":0,\"hits\":0,\"misses\":5,\"saved_tokens_est\":0}\n\
not json at all\n\
{\"v\":1,\"ts\":4,\"runs\":1,\"fuzzy_queries\":\n\
\n";
        let agg = aggregate_tm_stats(lines);
        assert_eq!(agg.global.runs, 3);
        assert_eq!(agg.global.fuzzy_queries, 45);
        assert_eq!(agg.global.fuzzy_candidates, 10);
        assert_eq!(agg.global.hits, 40);
        assert_eq!(agg.global.misses, 45);
        assert_eq!(agg.global.saved_tokens_est, 150);
        assert!((agg.global.hit_quote() - 10.0 / 45.0).abs() < f64::EPSILON);
        assert!((agg.global.exact_hit_quote() - 40.0 / 85.0).abs() < f64::EPSILON);

        assert_eq!(agg.by_language.len(), 1, "only attributed lines split out");
        let ja_de = agg.by_language["ja->de"];
        assert_eq!(ja_de.runs, 2);
        assert_eq!(ja_de.fuzzy_queries, 40);
        assert_eq!(ja_de.fuzzy_candidates, 10);
        assert_eq!(ja_de.hit_quote(), 0.25);
        assert_eq!(ja_de.exact_hit_quote(), 0.5);

        let empty = aggregate_tm_stats("");
        assert_eq!(empty.global, TmStatsAggregate::default());
        assert_eq!(empty.global.hit_quote(), 0.0);
        assert!(empty.by_language.is_empty());
    }

    #[test]
    fn append_round_trips_and_creates_0600_file() {
        let (dir, _tm_path) = temp_tm_path("stats_append");
        let stats = TmStats {
            hits: 7,
            misses: 3,
            saved_tokens_est: 42,
            entries: 9,
            fuzzy_queries: 11,
            fuzzy_candidates: 5,
        };
        let first = TmRunStats::new(&stats, "ja", "de", 100);
        let second = TmRunStats::new(&stats, "ja", "de", 200);
        append_tm_run_stats(&dir, &first).unwrap();
        append_tm_run_stats(&dir, &second).unwrap();

        let text = std::fs::read_to_string(tm_stats_path(&dir)).unwrap();
        assert_eq!(text.lines().count(), 2);
        let agg = aggregate_tm_stats(&text);
        assert_eq!(agg.global.runs, 2);
        assert_eq!(agg.global.fuzzy_queries, 22);
        assert_eq!(agg.by_language["ja->de"].fuzzy_candidates, 10);

        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let mode = std::fs::metadata(tm_stats_path(&dir)).unwrap().mode() & 0o777;
            assert_eq!(mode, 0o600, "stats file must be owner-only");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn take_run_stats_resets_counters() {
        let (dir, path) = temp_tm_path("stats_take");
        let tm = TranslationMemory::open(path);
        assert!(tm.get("k1", "source text").is_none(), "miss counts");
        tm.store("k1".to_string(), "payload".to_string());
        assert!(tm.get("k1", "source text").is_some(), "hit counts");

        let taken = tm.take_run_stats();
        assert_eq!((taken.hits, taken.misses, taken.entries), (1, 1, 1));
        let again = tm.take_run_stats();
        assert_eq!(
            (again.hits, again.misses),
            (0, 0),
            "counters reset per line"
        );
        assert_eq!(again.entries, 1, "entries is a gauge, not reset");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
