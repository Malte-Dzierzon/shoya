use std::collections::BTreeSet;
use std::sync::LazyLock;
use std::sync::atomic::Ordering;

use super::keys::normalize_source;
use super::types::{TmFuzzyBinding, TmSuggestion, TranslationMemory};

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
/// Hard cap on candidates trigram-scored per `suggest()` query. The
/// snapshot selection under the sources lock applies the context,
/// binding and a cheap byte-length band first and clones at most this
/// many sources, so scoring work per query is bounded independent of
/// store size (before this cap, a 20k-entry same-context store cost
/// ~25 s per query in a debug build: every entry was cloned, trigram-
/// scored and edit-scored). Selection follows map order, so at pools
/// larger than the cap the scored set is an arbitrary subset — finer
/// selection needs a length/trigram index (follow-up, only worth it
/// if fuzzy is ever re-enabled by default).
pub const FUZZY_MAX_SCORED: usize = 256;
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

/// Pure opt-in switch parse: `--tm-fuzzy` in argv or `SHOYA_TM_FUZZY=1`.
fn fuzzy_switch_on(env: Option<&str>, argv_flag: bool) -> bool {
    argv_flag || env == Some("1")
}
static FUZZY_ENV: LazyLock<bool> = LazyLock::new(|| {
    fuzzy_switch_on(
        std::env::var("SHOYA_TM_FUZZY").ok().as_deref(),
        std::env::args().any(|a| a == "--tm-fuzzy"),
    )
});
/// Whether fuzzy suggestions are opted in (`SHOYA_TM_FUZZY=1` or
/// `--tm-fuzzy`). Default off: exact-only `get()` behavior, matching
/// the v1 contract — see the module docs for the evidence.
pub fn fuzzy_enabled() -> bool {
    *FUZZY_ENV
}
pub(super) fn env_fuzzy_enabled() -> bool {
    *FUZZY_ENV
}
impl TranslationMemory {
    /// Lexical fuzzy search over stored sources — suggestions only.
    ///
    /// Returns up to [`FUZZY_MAX_CANDIDATES`] entries whose normalized
    /// source clears *both* gates (char-trigram Dice and normalized
    /// Levenshtein similarity, see the `FUZZY_MIN_*` constants), whose
    /// stored context version equals `context_version` **and** whose
    /// stored fuzzy binding equals `binding` (effective source +
    /// target code, prompt version, provider/model/effort — the
    /// exact-key discriminators, U7). Binding-less legacy (v1/v2)
    /// entries never match. A suggestion is reference material for
    /// the caller, never a replay: this method does not touch the
    /// hit/miss counters of [`Self::get`], does not promote anything,
    /// and the same near-duplicate source still misses via `get()`
    /// afterwards. No source or payload text is logged.
    ///
    /// Opt-in only: when fuzzy is disabled (the default), this returns
    /// empty immediately without touching the query counters — the
    /// exact [`Self::get`] path is unaffected either way.
    pub fn suggest(
        &self,
        source: &str,
        context_version: &str,
        binding: &TmFuzzyBinding,
    ) -> Vec<TmSuggestion> {
        if !self.fuzzy_enabled.load(Ordering::Relaxed) {
            return Vec::new();
        }
        self.fuzzy_queries.fetch_add(1, Ordering::Relaxed);
        let normalized = normalize_source(source);
        let query_chars: Vec<char> = normalized.chars().collect();
        let query_bytes = normalized.len();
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
            let mut selected: Vec<(String, String)> = Vec::with_capacity(FUZZY_MAX_SCORED);
            for (key, meta) in sources.iter() {
                if selected.len() >= FUZZY_MAX_SCORED {
                    break;
                }
                if meta.context_version != context_version || !binding.matches(meta) {
                    continue;
                }
                // Cheap byte-length band: ratio within [2/5, 5/2], a
                // superset of the 750-permille char-length gate below
                // for same-script near-duplicates. Rejected entries
                // cost one `String::len` (no clone, no trigram set).
                let cand_bytes = meta.source.len();
                if cand_bytes * 5 < query_bytes * 2 || query_bytes * 5 < cand_bytes * 2 {
                    continue;
                }
                selected.push((key.clone(), meta.source.clone()));
            }
            selected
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
            self.fuzzy_scanned.fetch_add(1, Ordering::Relaxed);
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
                            && meta.context_version == context_version
                            && binding.matches(meta) =>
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
    #[cfg(test)]
    pub(crate) fn set_fuzzy_enabled(&self, on: bool) {
        self.fuzzy_enabled.store(on, Ordering::Relaxed);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::translation_memory::TranslationMemory;
    use crate::llm::translation_memory::persist::{FILE_VERSION, FLUSH_EVERY_NEW, journal_path};
    use crate::llm::translation_memory::test_support::{binding, key_with, temp_tm_path};
    use crate::llm::translation_memory::types::TmFile;

    const FUZZY_BASE: &str =
        "Der alte Mann öffnete langsam die Tür des verlassenen Hauses und trat ein.";
    const FUZZY_TYPO: &str =
        "Der alte Mann öffnete langsam die Tür des verlassenen Hauses und trat ein!";

    #[test]
    fn fuzzy_suggests_typo_but_get_never_replays_it() {
        let (dir, path) = temp_tm_path("fuzzy-typo");
        let tm = TranslationMemory::open(path);
        tm.set_fuzzy_enabled(true);
        let base_key = key_with(FUZZY_BASE, "v1");
        let typo_key = key_with(FUZZY_TYPO, "v1");
        tm.store_with_source(
            base_key,
            "{\"translated_text\":\"alt\"}".into(),
            FUZZY_BASE,
            "v1",
            &binding(),
        );
        // The exact path stays the only replay path: the typo's own key
        // misses even though a near-identical source is stored.
        assert!(
            tm.get(&typo_key, FUZZY_TYPO).is_none(),
            "fuzzy similarity must never turn get() into a replay"
        );
        let suggestions = tm.suggest(FUZZY_TYPO, "v1", &binding());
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
        tm.set_fuzzy_enabled(true);
        tm.store_with_source(
            key_with(FUZZY_BASE, "v1"),
            "payload".into(),
            FUZZY_BASE,
            "v1",
            &binding(),
        );
        tm.store_with_source(
            key_with("Anna geht nach Hause.", "v1"),
            "short".into(),
            "Anna geht nach Hause.",
            "v1",
            &binding(),
        );
        // Same text, different context version: never a candidate —
        // a renamed glossary term invalidates references as well as keys.
        assert!(
            tm.suggest(FUZZY_TYPO, "v2", &binding()).is_empty(),
            "context-version mismatch must exclude candidates"
        );
        // Topically related but lexically distant prose stays below both
        // thresholds (edit similarity well under 900 permille).
        assert!(
            tm.suggest(
                "Die junge Frau schloss eilig das Tor des belebten Hofes und ging fort.",
                "v1",
                &binding()
            )
            .is_empty(),
            "distant text must not be suggested"
        );
        // Short strings are excluded by the minimum-length gate: at this
        // size a single differing word flips meaning while trigram dice
        // still looks high, so no threshold could separate them safely.
        assert!(
            tm.suggest("Anna geht nach Haus.", "v1", &binding())
                .is_empty(),
            "sources under the minimum length must never be suggested"
        );
        // A near-doubling of length fails the length-ratio/edit gates even
        // though every original trigram survives as a subset.
        let doubled = format!("{FUZZY_BASE} Er sah sich um und lächelte bitter.");
        assert!(
            tm.suggest(&doubled, "v1", &binding()).is_empty(),
            "length-mismatched text must not be suggested"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fuzzy_metadata_persists_v3_and_v1_files_still_load_exact_only() {
        let (dir, path) = temp_tm_path("fuzzy-persist");
        std::fs::create_dir_all(&dir).expect("temp dir");
        let v1_key = key_with("legacy source text here", "v1");
        std::fs::write(
            &path,
            format!("{{\"version\":1,\"entries\":{{\"{v1_key}\":\"legacy-payload\"}}}}"),
        )
        .expect("write v1 fixture");
        let tm = TranslationMemory::open(path.clone());
        tm.set_fuzzy_enabled(true);
        assert_eq!(
            tm.get(&v1_key, "legacy source text here").as_deref(),
            Some("legacy-payload"),
            "v1 exact entries must keep hitting after the format bump"
        );
        assert!(
            tm.suggest("legacy source text here!", "v1", &binding())
                .is_empty(),
            "v1 entries carry no source metadata and stay fuzzy-invisible"
        );
        tm.store_with_source(
            key_with(FUZZY_BASE, "v1"),
            "{\"translated_text\":\"neu\"}".into(),
            FUZZY_BASE,
            "v1",
            &binding(),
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
            serde_json::from_str(&std::fs::read_to_string(&path).expect("snapshot")).expect("v3");
        assert_eq!(parsed.version, FILE_VERSION);
        assert!(
            parsed.sources.contains_key(&key_with(FUZZY_BASE, "v1")),
            "v3 snapshot must persist the source metadata"
        );
        drop(tm);
        let reopened = TranslationMemory::open(path);
        reopened.set_fuzzy_enabled(true);
        assert_eq!(reopened.suggest(FUZZY_TYPO, "v1", &binding()).len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fuzzy_metadata_survives_journal_replay() {
        let (dir, path) = temp_tm_path("fuzzy-journal");
        {
            let tm = TranslationMemory::open(path.clone());
            tm.set_fuzzy_enabled(true);
            for i in 0..FLUSH_EVERY_NEW {
                let src = if i == 3 {
                    format!("{FUZZY_BASE} Er nickte kurz und wartete.")
                } else {
                    format!(
                        "Ganz anderer Abschnitt Nummer {i} mit eigenem Inhalt, eigenen Namen und einer eigenen Laenge."
                    )
                };
                tm.store_with_source(format!("filler-{i}"), "x".into(), &src, "v1", &binding());
            }
            assert!(journal_path(&path).exists(), "periodic flush must journal");
        }
        let reopened = TranslationMemory::open(path);
        reopened.set_fuzzy_enabled(true);
        let near = "Der alte Mann öffnete langsam die Tür des verlassenen Hauses und trat ein! Er nickte kurz und wartete.";
        let suggestions = reopened.suggest(near, "v1", &binding());
        assert_eq!(suggestions.len(), 1, "journaled metadata must replay");
        assert!(suggestions[0].source.contains("Er nickte kurz"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fuzzy_rejects_candidates_from_other_binding_dimensions() {
        let (dir, path) = temp_tm_path("fuzzy-binding");
        let tm = TranslationMemory::open(path);
        tm.set_fuzzy_enabled(true);
        tm.store_with_source(
            key_with(FUZZY_BASE, "v1"),
            "payload".into(),
            FUZZY_BASE,
            "v1",
            &binding(),
        );
        assert_eq!(
            tm.suggest(FUZZY_TYPO, "v1", &binding()).len(),
            1,
            "identical binding suggests like before"
        );
        let mismatches: Vec<(&str, TmFuzzyBinding)> = vec![
            (
                "source language",
                TmFuzzyBinding {
                    source_code: "ko".into(),
                    ..binding()
                },
            ),
            (
                "target language",
                TmFuzzyBinding {
                    target_code: "en".into(),
                    ..binding()
                },
            ),
            (
                "prompt version",
                TmFuzzyBinding {
                    prompt_version: "prompt-old".into(),
                    ..binding()
                },
            ),
            (
                "model",
                TmFuzzyBinding {
                    model: "other/model".into(),
                    ..binding()
                },
            ),
            (
                "provider",
                TmFuzzyBinding {
                    provider: "Other".into(),
                    ..binding()
                },
            ),
            (
                "effort",
                TmFuzzyBinding {
                    effort: "high".into(),
                    ..binding()
                },
            ),
        ];
        for (label, wrong) in mismatches {
            assert!(
                tm.suggest(FUZZY_TYPO, "v1", &wrong).is_empty(),
                "{label} mismatch must exclude the candidate"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fuzzy_auto_binding_binds_undetermined_not_japanese() {
        use crate::llm::translation_memory::fuzzy_binding;
        use crate::model::{AgentModel, SourceLanguage, TargetLanguage};
        let prompt = "prompt-a";
        let auto = fuzzy_binding(
            SourceLanguage::Auto,
            TargetLanguage::German,
            &AgentModel::openrouter("test/model"),
            prompt,
        );
        let japanese = fuzzy_binding(
            SourceLanguage::Japanese,
            TargetLanguage::German,
            &AgentModel::openrouter("test/model"),
            prompt,
        );
        assert_ne!(
            auto, japanese,
            "Auto must not bind the effective (Japanese) language (U5)"
        );
        assert_eq!(auto.source_code, "und");
        let (dir, path) = temp_tm_path("fuzzy-auto");
        let tm = TranslationMemory::open(path);
        tm.set_fuzzy_enabled(true);
        tm.store_with_source(
            key_with(FUZZY_BASE, "v1"),
            "payload".into(),
            FUZZY_BASE,
            "v1",
            &auto,
        );
        assert_eq!(
            tm.suggest(FUZZY_TYPO, "v1", &auto).len(),
            1,
            "an Auto-stored entry suggests under the undetermined binding"
        );
        assert!(
            tm.suggest(FUZZY_TYPO, "v1", &japanese).is_empty(),
            "a Japanese query must not receive the Auto/und entry"
        );
        let korean = fuzzy_binding(
            SourceLanguage::Korean,
            TargetLanguage::German,
            &AgentModel::openrouter("test/model"),
            prompt,
        );
        assert!(
            tm.suggest(FUZZY_TYPO, "v1", &korean).is_empty(),
            "a Korean query must not receive the Auto/und entry"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn v2_file_loads_exact_but_never_suggests() {
        let (dir, path) = temp_tm_path("fuzzy-v2");
        std::fs::create_dir_all(&dir).expect("temp dir");
        let key = key_with(FUZZY_BASE, "v1");
        std::fs::write(
            &path,
            format!(
                "{{\"version\":2,\"entries\":{{\"{key}\":\"payload\"}},\"sources\":{{\"{key}\":{{\"s\":\"{FUZZY_BASE}\",\"c\":\"v1\"}}}}}}"
            ),
        )
        .expect("write v2 fixture");
        let tm = TranslationMemory::open(path);
        tm.set_fuzzy_enabled(true);
        assert_eq!(
            tm.get(&key, FUZZY_BASE).as_deref(),
            Some("payload"),
            "v2 exact entries keep hitting after the v3 bump"
        );
        assert!(
            tm.suggest(FUZZY_TYPO, "v1", &binding()).is_empty(),
            "v2 metadata carries no binding and must never suggest"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn fuzzy_budget_caps_scored_candidates_in_a_20k_store() {
        let (dir, path) = temp_tm_path("fuzzy-budget");
        let tm = TranslationMemory::open(path);
        tm.set_fuzzy_enabled(true);
        let base = "The harbour office recorded every departure in a leather ledger before sunrise while the clerk copied the tide table into the margin of the page.";
        {
            let mut sources = tm.sources.lock().unwrap_or_else(|e| e.into_inner());
            let mut entries = tm.entries.lock().unwrap_or_else(|e| e.into_inner());
            for i in 0..20_000u64 {
                let src = base.replacen("ledger", &format!("ledger{i}"), 1);
                let key = format!("probe-{i}");
                let mut meta = crate::llm::translation_memory::types::TmSourceMeta {
                    source: src,
                    context_version: "v1".into(),
                    ..Default::default()
                };
                binding().stamp(&mut meta);
                sources.insert(key.clone(), meta);
                entries.insert(key, "payload".into());
            }
        }
        // One-word variant of every entry: before the budget cap this
        // query cloned, trigram-scored and edit-scored all 20,000
        // entries (~25 s in a debug build); now at most
        // FUZZY_MAX_SCORED candidates are scored.
        let q = base.replace("clerk", "typist");
        let t0 = std::time::Instant::now();
        let suggestions = tm.suggest(&q, "v1", &binding());
        let elapsed = t0.elapsed();
        let scanned = tm.fuzzy_scanned.load(Ordering::Relaxed);
        eprintln!(
            "BUDGET 20k same-ctx query: {elapsed:?} scanned={scanned} suggestions={}",
            suggestions.len()
        );
        assert_eq!(
            scanned, FUZZY_MAX_SCORED as u64,
            "scored candidates per query must be capped independent of store size"
        );
        assert!(
            !suggestions.is_empty(),
            "near-duplicates inside the budget still suggest"
        );
        assert!(
            elapsed < std::time::Duration::from_secs(10),
            "capped query took {elapsed:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fuzzy_one_word_chunk_suggests_but_dissimilar_stays_empty() {
        let (dir, path) = temp_tm_path("fuzzy-oneword");
        let tm = TranslationMemory::open(path);
        tm.set_fuzzy_enabled(true);
        let base = "The captain stood on the bridge and watched the harbour lights fade into the morning mist while the crew prepared the ship for departure.";
        tm.store_with_source(
            key_with(base, "v1"),
            "payload".into(),
            base,
            "v1",
            &binding(),
        );
        // Chunk-scale one-word swap: measured trigram 957 / edit 978
        // permille for this pair — comfortably above both gates.
        let near = base.replace("morning", "evening");
        let suggestions = tm.suggest(&near, "v1", &binding());
        assert_eq!(suggestions.len(), 1, "one-word chunk variant must suggest");
        assert_eq!(suggestions[0].source, base);
        // Unrelated text in the same store: measured trigram/edit far
        // below both gates and the length band lets nothing through.
        let distant = "The committee approved the annual budget after discussing revenue, expenses and staffing plans for the coming fiscal year ahead of the winter recess.";
        assert!(tm.suggest(distant, "v1", &binding()).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fuzzy_switch_defaults_off_and_is_opt_in() {
        assert!(fuzzy_switch_on(Some("1"), false), "env opt-in");
        assert!(!fuzzy_switch_on(Some("0"), false));
        assert!(!fuzzy_switch_on(None, false), "default off");
        assert!(fuzzy_switch_on(None, true), "argv flag opt-in");
        let (dir, path) = temp_tm_path("fuzzy-switch");
        let tm = TranslationMemory::open(path);
        tm.store_with_source(
            key_with(FUZZY_BASE, "v1"),
            "payload".into(),
            FUZZY_BASE,
            "v1",
            &binding(),
        );
        // Disabled (the default at open unless opted in): a perfect
        // near-duplicate yields nothing and is not counted as a query.
        tm.set_fuzzy_enabled(false);
        assert!(tm.suggest(FUZZY_TYPO, "v1", &binding()).is_empty());
        assert_eq!(tm.stats().fuzzy_queries, 0);
        tm.set_fuzzy_enabled(true);
        assert_eq!(tm.suggest(FUZZY_TYPO, "v1", &binding()).len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
