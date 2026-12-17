use std::sync::atomic::Ordering;

use super::keys::normalize_source;
use super::persist::FLUSH_EVERY_NEW;
use super::types::{PendingEntry, TmFuzzyBinding, TmSourceMeta, TranslationMemory};

/// Rough saved-token estimate for a skipped call: source chars / 4. A
/// heuristic for the stats line only — the provider's real usage is what
/// billing sees, and a hit reports zero usage.
fn estimate_tokens(source: &str) -> u64 {
    u64::try_from(source.chars().count().div_ceil(4)).unwrap_or(u64::MAX)
}
impl TranslationMemory {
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
    /// Insert or replace one entry without source metadata; periodic
    /// flushes journal only the pending deltas (see module docs). Any
    /// metadata previously stored for `key` is dropped with the old
    /// payload — a metadata-less payload must never inherit a stale
    /// source/context pairing.
    pub fn store(&self, key: String, payload: String) {
        self.store_inner(key, payload, None);
    }
    /// Insert or replace one entry together with its normalized source,
    /// context version and fuzzy binding, making it eligible for
    /// [`Self::suggest`] under exactly that binding (still exact-only
    /// via [`Self::get`]). This is the v3 write path the translator
    /// uses; [`Self::store`] remains for plain payloads.
    pub fn store_with_source(
        &self,
        key: String,
        payload: String,
        source: &str,
        context_version: &str,
        binding: &TmFuzzyBinding,
    ) {
        let mut meta = TmSourceMeta {
            source: normalize_source(source),
            context_version: context_version.to_string(),
            ..TmSourceMeta::default()
        };
        binding.stamp(&mut meta);
        self.store_inner(key, payload, Some(meta));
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
}
