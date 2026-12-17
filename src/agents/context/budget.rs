//! M8 token-budget manager: measured per-model usage → adaptive sizing.
//!
//! Replaces heuristic-only budgeting with a manager that learns per-model
//! prompt+completion means from M1 [`Usage`] records (live calls plus the
//! volume `telemetry.jsonl`, which carries the model id since schema v3) and
//! proposes chunk sizes within the existing `chunk_target_tokens` /
//! `chunk_hard_cap_tokens` config bounds. Growing toward `hard_cap` is only
//! possible when the caller opts in via `allow_wider` — there is no new config
//! key, so existing configs keep working unchanged.
//!
//! Two hard guarantees, enforced at every exit:
//! * the heuristic [`translator_max_tokens`] stays the fallback ceiling —
//!   adaptive caps only ever tighten it, and with no learned history the
//!   manager returns the heuristic/config values byte-for-byte;
//! * nothing proposed ever exceeds `chunk_hard_cap_tokens` or the per-model
//!   context window ([`model_max_context`]).
//!
//! The output cap measures the real prompt (system + user + retry reminder,
//! which already contains the M4 snapshot overhead — style/bible/reference ctx
//! — plus the `continuity_sentences` tail), so snapshot overhead is accounted
//! instead of guessed.
//!
//! shortcut: cross-chunk in-memory learning *within* one chapter needs a
//! shared handle across parallel workers; until then learning flows through
//! the volume telemetry file. The pipeline hoists one manager per volume
//! and observes it incrementally
//! ([`TokenBudgetManager::observe_volume_history_incremental`]), so lines
//! written mid-run keep feeding later chapters' means without re-reading
//! the whole file per chapter.

use std::collections::HashMap;
use std::path::Path;

use crate::agents::refine::model_max_context;
use crate::llm::Usage;
use crate::llm::client::translator_max_tokens;

/// Fraction of the model context the manager may plan prompt+completion into.
const SAFETY_FRACTION: f64 = 0.85;
/// Learned advice needs at least this many observations per model.
const MIN_SAMPLES: u32 = 3;
/// EMA weight for each new observation.
const EMA_ALPHA: f64 = 0.3;
/// Floor for a shrunk chunk target (tokens). Contexts are ≥128k, so this can
/// never overflow a real window; it only stops degenerate zero-targets.
const MIN_CHUNK_TOKENS: usize = 256;
/// Margin over the learned completion mean before it may tighten the cap.
const COMPLETION_MARGIN: f64 = 1.25;
/// Floor for an output cap so a noisy mean never starves a chunk entirely
/// (truncation then recovers through the length-cutoff retry, which rescales).
const MIN_OUTPUT_TOKENS: u32 = 1024;
/// Reserve kept beyond the measured prompt for JSON framing + thinking spill.
const OUTPUT_RESERVE_TOKENS: u32 = 1024;
/// How many trailing telemetry lines the initial (fresh) replay folds.
const HISTORY_LINE_CAP: usize = 500;

/// Per-model learned means (absolute tokens per chunk observation).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ModelBudget {
    /// Observations folded in so far.
    pub samples: u32,
    /// EMA of `Usage::prompt_tokens`.
    pub prompt_mean: f64,
    /// EMA of `Usage::completion_tokens`.
    pub completion_mean: f64,
}

/// Learns per-model means and advises chunk/output sizes within hard bounds.
#[derive(Debug, Clone, Default)]
pub struct TokenBudgetManager {
    models: HashMap<String, ModelBudget>,
    /// Byte offset into the volume telemetry file already folded by
    /// [`Self::observe_volume_history_incremental`]; 0 = not yet replayed.
    history_offset: u64,
}

impl TokenBudgetManager {
    /// Empty manager: every advice call falls back to heuristic/config values.
    pub fn new() -> Self {
        Self::default()
    }

    /// Fold one live [`Usage`] record for `model` into the running means.
    /// Zero/zero records (failed attempts with no billing) carry no signal.
    pub fn observe(&mut self, model: &str, usage: &Usage) {
        if model.trim().is_empty() || (usage.prompt_tokens == 0 && usage.completion_tokens == 0) {
            return;
        }
        let entry = self.models.entry(model.to_string()).or_default();
        if entry.samples == 0 {
            entry.prompt_mean = usage.prompt_tokens as f64;
            entry.completion_mean = usage.completion_tokens as f64;
        } else {
            entry.prompt_mean += EMA_ALPHA * (usage.prompt_tokens as f64 - entry.prompt_mean);
            entry.completion_mean +=
                EMA_ALPHA * (usage.completion_tokens as f64 - entry.completion_mean);
        }
        entry.samples = entry.samples.saturating_add(1);
    }

    /// Fold raw token counts (e.g. from a telemetry record) for `model`.
    /// Convenience over [`Self::observe`]; zero/zero records carry no signal.
    pub fn observe_counts(&mut self, model: &str, prompt_tokens: u32, completion_tokens: u32) {
        self.observe(
            model,
            &Usage {
                prompt_tokens,
                completion_tokens,
                total_tokens: prompt_tokens.saturating_add(completion_tokens),
                ..Usage::default()
            },
        );
    }

    /// Replay one decoded telemetry line (`model`/`prompt_tokens`/
    /// `completion_tokens`). Lines without a model (pre-v3 schema) are skipped.
    fn observe_value(&mut self, v: &serde_json::Value) -> bool {
        let model = v.get("model").and_then(|m| m.as_str()).unwrap_or("");
        let prompt = v.get("prompt_tokens").and_then(|n| n.as_u64()).unwrap_or(0) as u32;
        let completion = v
            .get("completion_tokens")
            .and_then(|n| n.as_u64())
            .unwrap_or(0) as u32;
        if model.trim().is_empty() || (prompt == 0 && completion == 0) {
            return false;
        }
        self.observe_counts(model, prompt, completion);
        true
    }
    /// Fold the trailing `max_lines` lines of `text` (oldest first) into
    /// the means. Corrupt lines are skipped. Returns lines learned from.
    fn fold_trailing(&mut self, text: &str, max_lines: usize) -> usize {
        let lines: Vec<&str> = text.lines().collect();
        let start = lines
            .len()
            .saturating_sub(max_lines.clamp(1, HISTORY_LINE_CAP));
        let mut learned = 0usize;
        for line in &lines[start..] {
            let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
                continue;
            };
            if self.observe_value(&v) {
                learned += 1;
            }
        }
        learned
    }

    /// Best-effort replay of a volume `telemetry.jsonl` (up to `max_lines`
    /// trailing lines, oldest first). Missing/unreadable files and corrupt
    /// lines are skipped — telemetry must never fail a chapter. Returns the
    /// number of lines actually learned from.
    pub async fn observe_volume_history(
        &mut self,
        telemetry_path: &Path,
        max_lines: usize,
    ) -> usize {
        let Ok(text) = tokio::fs::read_to_string(telemetry_path).await else {
            return 0;
        };
        self.fold_trailing(&text, max_lines)
    }

    /// Incremental replay for the volume-hoisted manager: the first call
    /// folds the trailing `max_lines` like [`Self::observe_volume_history`]
    /// and records the byte offset; later calls fold only complete lines
    /// appended since (mid-run lines keep feeding later chapters' means),
    /// advancing the offset only past newline-terminated bytes so a torn
    /// trailing line is retried on the next call. A file that shrank below
    /// the offset (replaced outside the append-only writer) is re-folded
    /// from the trailing window. Missing files learn 0, never error.
    pub async fn observe_volume_history_incremental(
        &mut self,
        telemetry_path: &Path,
        max_lines: usize,
    ) -> usize {
        use tokio::io::{AsyncReadExt, AsyncSeekExt};
        let Ok(mut file) = tokio::fs::File::open(telemetry_path).await else {
            return 0;
        };
        let len = file.metadata().await.map(|m| m.len()).unwrap_or(0);
        if self.history_offset == 0 || len < self.history_offset {
            self.history_offset = 0;
            let mut text = String::new();
            if file.read_to_string(&mut text).await.is_err() {
                return 0;
            }
            let learned = self.fold_trailing(&text, max_lines);
            self.history_offset = match text.rfind('\n') {
                Some(idx) if idx + 1 < text.len() => (idx + 1) as u64,
                _ => text.len() as u64,
            };
            return learned;
        }
        if file
            .seek(std::io::SeekFrom::Start(self.history_offset))
            .await
            .is_err()
        {
            return 0;
        }
        let mut text = String::new();
        if file.read_to_string(&mut text).await.is_err() {
            return 0;
        }
        let complete = match text.rfind('\n') {
            Some(idx) => idx + 1,
            None => return 0,
        };
        let mut learned = 0usize;
        for line in text[..complete].lines() {
            let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
                continue;
            };
            if self.observe_value(&v) {
                learned += 1;
            }
        }
        self.history_offset += complete as u64;
        learned
    }

    /// Learned stats for `model`, if any.
    pub fn stats(&self, model: &str) -> Option<ModelBudget> {
        self.models.get(model).copied()
    }

    /// Predicted prompt tokens for `model` (learned mean), if advised.
    pub fn predicted_prompt(&self, model: &str) -> Option<u32> {
        self.advised(model).map(|s| s.prompt_mean.ceil() as u32)
    }

    /// Predicted completion tokens for `model` (learned mean), if advised.
    pub fn predicted_completion(&self, model: &str) -> Option<u32> {
        self.advised(model).map(|s| s.completion_mean.ceil() as u32)
    }

    /// Stats worth advising on: present and past the sample floor.
    fn advised(&self, model: &str) -> Option<ModelBudget> {
        self.stats(model).filter(|s| s.samples >= MIN_SAMPLES)
    }

    /// Propose a chunk target for `model`. With no learned history this is the
    /// configured `base_target` (clamped to `hard_cap`) — default behavior is
    /// unchanged. With history it shrinks toward the context budget when the
    /// learned means predict overflow, and only grows toward `hard_cap` when
    /// `allow_wider` opts in. Never exceeds `hard_cap` or model context.
    pub fn propose_chunk_target(
        &self,
        model: &str,
        base_target: usize,
        hard_cap: usize,
        overhead_tokens: usize,
        allow_wider: bool,
    ) -> usize {
        let hard_cap = hard_cap.max(1);
        let base = base_target.clamp(1, hard_cap);
        let Some(s) = self.advised(model) else {
            return base;
        };
        let expected = s.prompt_mean + s.completion_mean + overhead_tokens as f64;
        if expected <= 0.0 {
            return base;
        }
        let context_max = model_max_context(model) as f64;
        let budget = context_max * SAFETY_FRACTION;
        if expected <= budget {
            if !allow_wider {
                return base;
            }
            let grown = (base as f64 * budget / expected).floor() as usize;
            return grown.clamp(base, hard_cap);
        }
        let shrunk = (base as f64 * budget / expected).floor() as usize;
        shrunk.clamp(MIN_CHUNK_TOKENS.min(base), base)
    }
}

/// Adaptive output cap for `model`: the heuristic stays the ceiling, the
/// learned completion mean (+ margin) may tighten it, and the context
/// headroom after the measured prompt always wins. `learned` carries the
/// manager's advised stats (`None` on the stateless hot path). Never exceeds
/// the heuristic fallback or model context.
pub fn adaptive_max_tokens(
    model: &str,
    source_tokens: usize,
    explicit: Option<u32>,
    prompt_estimate_tokens: usize,
    learned: Option<ModelBudget>,
) -> u32 {
    let mut cap = translator_max_tokens(source_tokens, explicit);
    if let Some(s) = learned.filter(|s| s.samples >= MIN_SAMPLES) {
        let predicted = (s.completion_mean * COMPLETION_MARGIN).ceil().max(1.0) as u32;
        cap = cap.min(predicted.max(MIN_OUTPUT_TOKENS));
    }
    cap_for_context(model, cap, prompt_estimate_tokens)
}

/// Tighten `heuristic_cap` so prompt + cap + reserve fits the model context.
/// Never raises the cap; floors at `MIN_OUTPUT_TOKENS` so output is never
/// starved entirely (a too-small cap surfaces as a length-cutoff retry, which
/// rescales the budget).
pub fn cap_for_context(model: &str, heuristic_cap: u32, prompt_estimate_tokens: usize) -> u32 {
    let context_max = model_max_context(model);
    let headroom = context_max
        .saturating_sub(prompt_estimate_tokens as u32)
        .saturating_sub(OUTPUT_RESERVE_TOKENS);
    heuristic_cap.min(headroom.max(MIN_OUTPUT_TOKENS))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage(prompt: u32, completion: u32) -> Usage {
        Usage {
            prompt_tokens: prompt,
            completion_tokens: completion,
            total_tokens: prompt.saturating_add(completion),
            ..Usage::default()
        }
    }

    fn observe_many(
        mgr: &mut TokenBudgetManager,
        model: &str,
        prompt: u32,
        completion: u32,
        n: u32,
    ) {
        for _ in 0..n {
            mgr.observe(model, &usage(prompt, completion));
        }
    }

    #[test]
    fn empty_manager_falls_back_to_heuristic_and_base_target() {
        let mgr = TokenBudgetManager::new();
        for source in [10usize, 500, 2000, 9000] {
            assert_eq!(
                adaptive_max_tokens("some/model", source, None, 3000, mgr.stats("some/model")),
                translator_max_tokens(source, None),
                "no history → heuristic ceiling"
            );
        }
        assert_eq!(
            mgr.propose_chunk_target("some/model", 2500, 3400, 0, false),
            2500
        );
        assert_eq!(
            mgr.propose_chunk_target("some/model", 2500, 3400, 0, true),
            2500
        );
        assert_eq!(mgr.predicted_prompt("some/model"), None);
    }

    #[test]
    fn per_model_fixture_matrix_predicts_within_tolerance() {
        // Fixture matrix: (model, prompt, completion) steady-state observations.
        let fixtures = [
            ("google/gemini-3-flash", 4200u32, 2600u32),
            ("openai/gpt-5.5", 5100u32, 3100u32),
            ("anthropic/claude-sonnet-4-6", 4800u32, 2900u32),
        ];
        let mut mgr = TokenBudgetManager::new();
        for (model, prompt, completion) in fixtures {
            observe_many(&mut mgr, model, prompt, completion, 6);
        }
        for (model, prompt, completion) in fixtures {
            let pred_p = mgr.predicted_prompt(model).expect("advised") as f64;
            let pred_c = mgr.predicted_completion(model).expect("advised") as f64;
            let tol = 0.20;
            assert!(
                (pred_p - prompt as f64).abs() / prompt as f64 <= tol,
                "{model}: prompt {pred_p} vs actual {prompt}"
            );
            assert!(
                (pred_c - completion as f64).abs() / completion as f64 <= tol,
                "{model}: completion {pred_c} vs actual {completion}"
            );
        }
        // Models stay isolated: an unobserved model has no predictions.
        assert_eq!(mgr.predicted_completion("unknown/model"), None);
    }

    #[test]
    fn advice_needs_minimum_samples() {
        let mut mgr = TokenBudgetManager::new();
        observe_many(&mut mgr, "m/a", 4000, 2500, MIN_SAMPLES - 1);
        assert_eq!(mgr.predicted_completion("m/a"), None);
        assert_eq!(mgr.propose_chunk_target("m/a", 2500, 3400, 0, false), 2500);
        mgr.observe("m/a", &usage(4000, 2500));
        assert!(mgr.predicted_completion("m/a").is_some());
    }

    #[test]
    fn zero_usage_observations_carry_no_signal() {
        let mut mgr = TokenBudgetManager::new();
        mgr.observe("m/a", &Usage::default());
        assert_eq!(mgr.stats("m/a"), None);
        assert_eq!(mgr.propose_chunk_target("m/a", 2500, 3400, 0, false), 2500);
    }

    #[test]
    fn adaptive_sizing_never_exceeds_hard_cap_or_context() {
        let mut mgr = TokenBudgetManager::new();
        // Heavy model: ~90k prompt + ~60k completion per chunk at target size —
        // far past the 0.85 * 128k context budget, so the target must shrink.
        observe_many(&mut mgr, "heavy/model", 90_000, 60_000, 6);
        for allow_wider in [false, true] {
            let target = mgr.propose_chunk_target("heavy/model", 2500, 3400, 1500, allow_wider);
            assert!(target <= 3400, "never exceed hard_cap (got {target})");
            assert!(
                target < 2500,
                "heavy means shrink the target (got {target})"
            );
        }
        // Lean model with tiny means: fits easily; only opt-in may grow, and
        // even then never past hard_cap.
        observe_many(&mut mgr, "lean/model", 1500, 800, 6);
        assert_eq!(
            mgr.propose_chunk_target("lean/model", 2500, 3400, 0, false),
            2500
        );
        let grown = mgr.propose_chunk_target("lean/model", 2500, 3400, 0, true);
        assert!(
            (2500..=3400).contains(&grown),
            "opt-in grows within bounds (got {grown})"
        );

        // Output cap: adaptive never exceeds the heuristic fallback ceiling.
        for source in [100usize, 1500, 4000, 20000] {
            let heuristic = translator_max_tokens(source, None);
            let learned = mgr.stats("heavy/model");
            let adaptive = adaptive_max_tokens("heavy/model", source, None, 4000, learned);
            assert!(adaptive <= heuristic, "heuristic is the ceiling");
            assert!(adaptive >= MIN_OUTPUT_TOKENS, "never starve output");
            // …and never exceeds model-context headroom either.
            let ctx = model_max_context("heavy/model");
            assert!(
                4000u32
                    .saturating_add(adaptive)
                    .saturating_add(OUTPUT_RESERVE_TOKENS)
                    <= ctx
            );
        }
        // Learned tightening: a lean model needs far less than the 4x
        // heuristic, so the cap follows the observed mean (+margin) instead.
        let lean = adaptive_max_tokens("lean/model", 2000, None, 3000, mgr.stats("lean/model"));
        assert!(
            lean < translator_max_tokens(2000, None),
            "learned mean tightens the cap"
        );
        assert!(lean >= MIN_OUTPUT_TOKENS, "…but never starves output");
    }

    #[test]
    fn explicit_override_keeps_raise_only_semantics() {
        assert_eq!(
            adaptive_max_tokens("m/a", 1000, Some(8000), 2000, None),
            translator_max_tokens(1000, Some(8000))
        );
        assert_eq!(
            adaptive_max_tokens("m/a", 1000, Some(100), 2000, None),
            translator_max_tokens(1000, Some(100)),
            "a lower explicit cap must not starve the chunk"
        );
    }

    #[tokio::test]
    async fn history_loader_learns_from_telemetry_jsonl() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("budget-test-history-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("telemetry.jsonl");
        let lines = [
            serde_json::json!({"schema_version": 3, "model": "m/hist", "prompt_tokens": 4000, "completion_tokens": 2500}),
            serde_json::json!({"schema_version": 3, "model": "m/hist", "prompt_tokens": 4100, "completion_tokens": 2600}),
            serde_json::json!({"schema_version": 3, "model": "m/hist", "prompt_tokens": 3900, "completion_tokens": 2400}),
            // Pre-v3 line without a model: skipped, must not poison learning.
            serde_json::json!({"schema_version": 2, "prompt_tokens": 99999, "completion_tokens": 99999}),
            // Corrupt line: skipped.
            serde_json::json!({"schema_version": 3, "model": "m/hist"}),
        ];
        let text = lines
            .iter()
            .map(|v| v.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        std::fs::write(&path, text).expect("fixture written");
        let mut mgr = TokenBudgetManager::new();
        let learned = mgr.observe_volume_history(&path, 500).await;
        assert_eq!(learned, 3);
        let pred = mgr.predicted_completion("m/hist").expect("learned") as f64;
        assert!(
            (pred - 2500.0).abs() / 2500.0 <= 0.20,
            "mean near fixtures ({pred})"
        );
        // Missing file is a zero-learn, never an error.
        assert_eq!(
            mgr.observe_volume_history(&dir.join("absent.jsonl"), 500)
                .await,
            0
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn incremental_history_folds_only_appended_complete_lines() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("budget-test-incr-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("telemetry.jsonl");
        let line = |prompt: u32, completion: u32| {
            serde_json::json!({"schema_version": 3, "model": "m/inc", "prompt_tokens": prompt, "completion_tokens": completion})
                .to_string()
        };
        std::fs::write(
            &path,
            format!(
                "{}\n{}\n{}\n",
                line(4000, 2500),
                line(4100, 2600),
                line(3900, 2400)
            ),
        )
        .expect("fixture written");
        let mut mgr = TokenBudgetManager::new();
        assert_eq!(mgr.observe_volume_history_incremental(&path, 500).await, 3);
        // No appends since: nothing new folds (no double-counting).
        assert_eq!(mgr.observe_volume_history_incremental(&path, 500).await, 0);
        // Mid-run appends feed later observations.
        let mut appended = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .expect("append open");
        use std::io::Write as _;
        writeln!(appended, "{}", line(4200, 2700)).expect("append");
        assert_eq!(mgr.observe_volume_history_incremental(&path, 500).await, 1);
        // A torn trailing line (no newline yet) is not consumed…
        write!(appended, "{}", line(4300, 2800)).expect("append torn");
        assert_eq!(mgr.observe_volume_history_incremental(&path, 500).await, 0);
        // …and folds once the writer terminates it.
        writeln!(appended).expect("terminate");
        drop(appended);
        assert_eq!(mgr.observe_volume_history_incremental(&path, 500).await, 1);
        assert_eq!(mgr.stats("m/inc").expect("learned").samples, 5);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// S5 pin: the volume-hoisted incremental fold (first trailing replay
    /// plus appends only) must land on exactly the fresh full replay of
    /// the finished file — same learned means, same observable chunk
    /// targets — so hoisting to 1x/volume cannot move `propose_chunk_target`.
    #[tokio::test]
    async fn incremental_history_matches_fresh_replay_on_chunk_targets() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("budget-test-equiv-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("telemetry.jsonl");
        let line = |prompt: u32, completion: u32| {
            serde_json::json!({"schema_version": 3, "model": "m/equiv", "prompt_tokens": prompt, "completion_tokens": completion})
                .to_string()
        };
        std::fs::write(
            &path,
            format!(
                "{}\n{}\n{}\n",
                line(90_000, 58_000),
                line(92_000, 61_000),
                line(88_000, 59_000)
            ),
        )
        .expect("fixture written");
        let mut incr = TokenBudgetManager::new();
        assert_eq!(incr.observe_volume_history_incremental(&path, 500).await, 3);
        // Mid-run appends: three more valid lines around one corrupt line.
        let mut appended = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .expect("append open");
        use std::io::Write as _;
        writeln!(appended, "{}", line(91_000, 60_000)).expect("append");
        writeln!(appended, "not json").expect("append corrupt");
        writeln!(appended, "{}", line(89_500, 59_500)).expect("append");
        writeln!(appended, "{}", line(90_500, 60_500)).expect("append");
        drop(appended);
        assert_eq!(incr.observe_volume_history_incremental(&path, 500).await, 3);
        assert_eq!(incr.observe_volume_history_incremental(&path, 500).await, 0);

        let mut fresh = TokenBudgetManager::new();
        assert_eq!(fresh.observe_volume_history(&path, 500).await, 6);
        assert_eq!(incr.stats("m/equiv"), fresh.stats("m/equiv"));
        for (base, hard, overhead, wider) in [
            (2500usize, 3400usize, 0usize, false),
            (2500, 3400, 1500, true),
        ] {
            assert_eq!(
                incr.propose_chunk_target("m/equiv", base, hard, overhead, wider),
                fresh.propose_chunk_target("m/equiv", base, hard, overhead, wider),
                "incremental and fresh replay propose the same chunk target"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
