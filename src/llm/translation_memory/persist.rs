use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use super::types::{
    JournalLine, JournalLineWrite, PendingEntry, TmFile, TmSourceMeta, TmStats, TranslationMemory,
};

/// TM file name at the project root (sibling of `GLOSSARY.md`).
pub const TM_FILE: &str = "translation-memory.json";
/// New entries between background flushes during a run.
pub(super) const FLUSH_EVERY_NEW: usize = 8;
/// On-disk format version. V1 files (hash-only, no source metadata)
/// and v2 files (source/context metadata without fuzzy binding)
/// still load and hit exactly; their entries simply never suggest
/// (v2 binding fields default empty and match no real binding).
/// Unknown versions load as an empty cache.
pub(super) const FILE_VERSION: u32 = 3;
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
/// Append-only delta journal next to the snapshot file:
/// `translation-memory.json.journal.jsonl`, one JSON line per entry.
pub(super) fn journal_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".journal.jsonl");
    PathBuf::from(name)
}
impl TranslationMemory {
    pub fn open(path: PathBuf) -> Self {
        let loaded = std::fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<TmFile>(&raw).ok())
            .filter(|f| matches!(f.version, 1 | 2 | FILE_VERSION));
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
                                source_code: entry.l.clone().unwrap_or_default(),
                                target_code: entry.t.clone().unwrap_or_default(),
                                prompt_version: entry.pv.clone().unwrap_or_default(),
                                provider: entry.pr.clone().unwrap_or_default(),
                                model: entry.md.clone().unwrap_or_default(),
                                effort: entry.ef.clone().unwrap_or_default(),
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
            fuzzy_enabled: AtomicBool::new(super::fuzzy::env_fuzzy_enabled()),
            fuzzy_scanned: AtomicU64::new(0),
        }
    }
    /// Append the pending deltas to the journal (one JSON line each,
    /// 0600, synced). Best-effort: on failure the deltas stay pending
    /// and the next periodic flush or run-end [`Self::flush`] retries.
    pub(super) fn append_pending(&self) {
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
                l: meta.as_ref().map(|m| m.source_code.as_str()),
                t: meta.as_ref().map(|m| m.target_code.as_str()),
                pv: meta.as_ref().map(|m| m.prompt_version.as_str()),
                pr: meta.as_ref().map(|m| m.provider.as_str()),
                md: meta.as_ref().map(|m| m.model.as_str()),
                ef: meta.as_ref().map(|m| m.effort.as_str()),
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
    use crate::llm::translation_memory::test_support::{key_with, temp_tm_path};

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
