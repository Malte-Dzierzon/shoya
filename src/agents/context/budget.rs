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
//! instead of guessed. Roadmap 5.1 adds [`HierarchyBudget`]: per-level
//! (Project/Volume/Chapter/Scene/Chunk) token caps derived from the same model
//! window and learned output mean, plus char-safe clipping helpers used by the
//! snapshot and synopsis context renderers.
//!
//! shortcut: cross-chunk in-memory learning *within* one chapter needs a
//! shared handle across parallel workers; until then learning flows through
//! the volume telemetry file, which the next chapter replays via
//! [`TokenBudgetManager::observe_volume_history`]. Upgrade when per-chapter
//! adaptation proves too slow.
//!
//! A1-6.4 calibration: telemetry lines that carry the source estimate and
//! script-class counts (schema v4 `source_est_tokens`/`source_class_chars`,
//! with `prompt_kind`; plain v3 lines lack them and only feed the means)
//! are fit per (model, prompt kind, dominant script class) with a single
//! multiplicative factor `actual / estimate`. Even-indexed samples train,
//! odd-indexed are the holdout: a factor is adopted only when its holdout
//! MAPE beats the uncalibrated estimate, and only adopted factors feed
//! `predicted_prompt_for`/`predicted_completion_for`. Without calibration
//! those fall back to the legacy means (`predicted_*`) byte-for-byte.

use std::collections::HashMap;
use std::path::Path;

use crate::agents::pipeline::snapshot::HierarchyLevel;
use crate::agents::refine::model_max_context;
use crate::agents::tokenize::{
    ScriptClass, dominant_class, dominant_class_from_counts, estimate_tokens,
};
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
/// How many trailing telemetry lines a chapter replays (newest run first).
const HISTORY_LINE_CAP: usize = 500;
/// Prompt kind assumed for telemetry lines without `prompt_kind` (v3).
const DEFAULT_PROMPT_KIND: &str = "translate_chunk";
/// Calibration needs at least this many samples per group (train + holdout).
const MIN_CALIBRATION_SAMPLES: usize = 4;
/// Adopted factors outside this band are treated as pathological fits.
const MIN_FACTOR: f64 = 0.05;
const MAX_FACTOR: f64 = 20.0;
/// Share of the available context tokens granted to each hierarchy level
/// (Project, Volume, Chapter, Scene, Chunk; sums to 1.0). Roadmap 5.1: coarse
/// project/volume material gets the bulk, while chunk-local terminology keeps
/// a quarter of the block for the chunk under translation.
const HIERARCHY_LEVEL_SHARES: [f64; 5] = [0.20, 0.30, 0.15, 0.10, 0.25];

/// Per-level token caps for the roadmap 5.1 context hierarchy. The caps are
/// advisory prompt-assembly bounds: they never add a store or an LLM call and
/// always stay within the model's context window (85 % safety fraction minus
/// reserved prompt/output tokens).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HierarchyBudget {
    caps: [usize; 5],
}

impl HierarchyBudget {
    /// Split `available_tokens` across Project/Volume/Chapter/Scene/Chunk.
    /// Flooring each share keeps the sum at or below `available_tokens`.
    pub fn for_available(available_tokens: usize) -> Self {
        let caps =
            HIERARCHY_LEVEL_SHARES.map(|share| (available_tokens as f64 * share).floor() as usize);
        Self { caps }
    }

    /// Derive the hierarchy budget from `model`'s context window, reserving
    /// `reserved_tokens` for the source chunk and the fixed output reserve.
    pub fn for_model(model: &str, reserved_tokens: usize) -> Self {
        let usable = (model_max_context(model) as f64 * SAFETY_FRACTION).floor() as usize;
        let available =
            usable.saturating_sub(reserved_tokens.saturating_add(OUTPUT_RESERVE_TOKENS as usize));
        Self::for_available(available)
    }

    /// Token cap for one hierarchy level.
    pub fn cap(&self, level: HierarchyLevel) -> usize {
        self.caps[level.index()]
    }

    /// Total tokens the hierarchy may spend across all five levels.
    pub fn total(&self) -> usize {
        self.caps.iter().sum()
    }

    /// True when `tokens` fits the cap of `level`.
    pub fn fits(&self, level: HierarchyLevel, tokens: usize) -> bool {
        tokens <= self.cap(level)
    }
}

/// Longest char-boundary prefix of `text` whose estimated token cost fits
/// `max_tokens`. Uses the shared script-class estimator so budgeting never
/// disagrees with [`estimate_tokens`] / telemetry estimates.
pub fn truncate_to_token_budget(text: &str, max_tokens: usize) -> &str {
    if max_tokens == 0 || text.is_empty() {
        return "";
    }
    if estimate_tokens(text) <= max_tokens {
        return text;
    }
    let mut lo = 0usize;
    let mut hi = text.len();
    while lo < hi {
        let mut mid = lo + (hi - lo).div_ceil(2);
        while mid > lo && !text.is_char_boundary(mid) {
            mid -= 1;
        }
        if mid == lo {
            // The candidate midpoint fell inside the char starting at `lo`.
            let next = text[lo..]
                .chars()
                .next()
                .map(|ch| lo + ch.len_utf8())
                .unwrap_or(text.len());
            if next > hi || estimate_tokens(&text[..next]) > max_tokens {
                break;
            }
            lo = next;
            continue;
        }
        if estimate_tokens(&text[..mid]) <= max_tokens {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    &text[..lo]
}

/// Render hierarchy-tagged text blocks in iteration order within `budget`'s
/// per-level caps. Text is clipped at char boundaries; separators count
/// against the owning level's cap, so the estimated output never exceeds
/// `budget.total()`.
pub fn render_budgeted<'a>(
    blocks: impl IntoIterator<Item = (HierarchyLevel, &'a str)>,
    budget: &HierarchyBudget,
) -> String {
    let mut out = String::new();
    let mut used = [0usize; 5];
    for (level, raw) in blocks {
        let mut remaining = budget.cap(level).saturating_sub(used[level.index()]);
        if remaining == 0 {
            continue;
        }
        let gap = if out.is_empty() { "" } else { "\n\n" };
        let gap_tokens = estimate_tokens(gap);
        if gap_tokens >= remaining {
            continue;
        }
        remaining -= gap_tokens;
        let text = truncate_to_token_budget(raw.trim(), remaining);
        if text.is_empty() {
            continue;
        }
        out.push_str(gap);
        out.push_str(text);
        used[level.index()] =
            used[level.index()].saturating_add(gap_tokens + estimate_tokens(text));
    }
    out
}

/// One calibration observation: real usage against the source estimate.
#[derive(Debug, Clone, Copy)]
struct CalibSample {
    est: f64,
    prompt: f64,
    completion: f64,
}

/// Calibration outcome for one (model, prompt kind, dominant script class).
/// `*_factor` is `Some` only when adopted (holdout MAPE beat the raw
/// estimate); MAPEs are fractions (`0.10` = 10%), `None` when unfittable.
#[derive(Debug, Clone, PartialEq)]
pub struct CalibrationGroup {
    pub model: String,
    pub prompt_kind: String,
    pub script_class: ScriptClass,
    pub samples: u32,
    pub train_samples: u32,
    pub holdout_samples: u32,
    pub prompt_factor: Option<f64>,
    pub completion_factor: Option<f64>,
    pub prompt_mape_baseline: Option<f64>,
    pub prompt_mape_calibrated: Option<f64>,
    pub completion_mape_baseline: Option<f64>,
    pub completion_mape_calibrated: Option<f64>,
}

/// Offline calibration report over all replayed telemetry (A1-6.4).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CalibrationReport {
    pub groups: Vec<CalibrationGroup>,
    /// Learned lines carrying no `source_est_tokens` (plain v3): counted,
    /// they feed the means but cannot fit a factor.
    pub skipped_no_estimate: u32,
    /// Lines without a model id (pre-v3): skipped entirely.
    pub skipped_no_model: u32,
}

fn mape(pairs: &[(f64, f64)]) -> Option<f64> {
    if pairs.is_empty() {
        return None;
    }
    let sum: f64 = pairs
        .iter()
        .map(|(pred, act)| (pred - act).abs() / act)
        .sum();
    Some(sum / pairs.len() as f64)
}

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
    calib_samples: HashMap<(String, String, ScriptClass), Vec<CalibSample>>,
    calibration: Vec<CalibrationGroup>,
    skipped_no_estimate: u32,
    skipped_no_model: u32,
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
    /// `completion_tokens`, plus schema-v4 calibration fields when present).
    /// Lines without a model (pre-v3 schema) are skipped and counted.
    fn observe_value(&mut self, v: &serde_json::Value) -> bool {
        let model = v.get("model").and_then(|m| m.as_str()).unwrap_or("");
        let prompt = v.get("prompt_tokens").and_then(|n| n.as_u64()).unwrap_or(0) as u32;
        let completion = v
            .get("completion_tokens")
            .and_then(|n| n.as_u64())
            .unwrap_or(0) as u32;
        if model.trim().is_empty() {
            self.skipped_no_model = self.skipped_no_model.saturating_add(1);
            return false;
        }
        if prompt == 0 && completion == 0 {
            return false;
        }
        self.observe_counts(model, prompt, completion);
        self.observe_calibration(v, model, prompt, completion);
        true
    }

    /// Fold the v4 source-estimate fields (when present) into a calibration
    /// sample. Plain v3 lines are counted as `skipped_no_estimate`.
    fn observe_calibration(
        &mut self,
        v: &serde_json::Value,
        model: &str,
        prompt: u32,
        completion: u32,
    ) {
        let est = v
            .get("source_est_tokens")
            .and_then(|n| n.as_u64())
            .unwrap_or(0);
        if est == 0 {
            self.skipped_no_estimate = self.skipped_no_estimate.saturating_add(1);
            return;
        }
        let counts = v
            .get("source_class_chars")
            .and_then(|c| c.as_array())
            .map(|a| {
                [
                    a.first().and_then(|n| n.as_u64()).unwrap_or(0) as u32,
                    a.get(1).and_then(|n| n.as_u64()).unwrap_or(0) as u32,
                    a.get(2).and_then(|n| n.as_u64()).unwrap_or(0) as u32,
                ]
            })
            .unwrap_or_default();
        let kind = v
            .get("prompt_kind")
            .and_then(|k| k.as_str())
            .filter(|k| !k.trim().is_empty())
            .unwrap_or(DEFAULT_PROMPT_KIND)
            .to_string();
        let key = (model.to_string(), kind, dominant_class_from_counts(counts));
        self.calib_samples
            .entry(key)
            .or_default()
            .push(CalibSample {
                est: est as f64,
                prompt: prompt as f64,
                completion: completion as f64,
            });
    }

    /// Refit all calibration groups from the accumulated samples: even
    /// indices train, odd indices are the holdout; a factor is adopted only
    /// when its holdout MAPE beats the raw estimate (and stays in band).
    fn refresh_calibration(&mut self) {
        let mut groups: Vec<CalibrationGroup> = Vec::new();
        for ((model, kind, class), samples) in &self.calib_samples {
            let train: Vec<&CalibSample> = samples
                .iter()
                .enumerate()
                .filter(|(i, _)| i % 2 == 0)
                .map(|(_, s)| s)
                .collect();
            let holdout: Vec<&CalibSample> = samples
                .iter()
                .enumerate()
                .filter(|(i, _)| i % 2 == 1)
                .map(|(_, s)| s)
                .collect();
            let mut g = CalibrationGroup {
                model: model.clone(),
                prompt_kind: kind.clone(),
                script_class: *class,
                samples: samples.len() as u32,
                train_samples: train.len() as u32,
                holdout_samples: holdout.len() as u32,
                prompt_factor: None,
                completion_factor: None,
                prompt_mape_baseline: None,
                prompt_mape_calibrated: None,
                completion_mape_baseline: None,
                completion_mape_calibrated: None,
            };
            if samples.len() >= MIN_CALIBRATION_SAMPLES && !train.is_empty() && !holdout.is_empty()
            {
                let fit = |idx: fn(&CalibSample) -> f64| -> Option<f64> {
                    let est_sum: f64 = train.iter().map(|s| s.est).sum();
                    if est_sum <= 0.0 {
                        return None;
                    }
                    let act_sum: f64 = train.iter().map(|s| idx(s)).sum();
                    Some(act_sum / est_sum)
                };
                let adopt = |factor: Option<f64>,
                             idx: fn(&CalibSample) -> f64,
                             baseline: &mut Option<f64>,
                             calibrated: &mut Option<f64>|
                 -> Option<f64> {
                    let base_pairs: Vec<(f64, f64)> = holdout
                        .iter()
                        .filter(|s| idx(s) > 0.0)
                        .map(|s| (s.est, idx(s)))
                        .collect();
                    *baseline = mape(&base_pairs);
                    let f = factor?;
                    let cal_pairs: Vec<(f64, f64)> = holdout
                        .iter()
                        .filter(|s| idx(s) > 0.0)
                        .map(|s| (f * s.est, idx(s)))
                        .collect();
                    *calibrated = mape(&cal_pairs);
                    match (*baseline, *calibrated) {
                        (Some(b), Some(c)) if c < b && (MIN_FACTOR..=MAX_FACTOR).contains(&f) => {
                            Some(f)
                        }
                        _ => None,
                    }
                };
                g.prompt_factor = adopt(
                    fit(|s| s.prompt),
                    |s| s.prompt,
                    &mut g.prompt_mape_baseline,
                    &mut g.prompt_mape_calibrated,
                );
                g.completion_factor = adopt(
                    fit(|s| s.completion),
                    |s| s.completion,
                    &mut g.completion_mape_baseline,
                    &mut g.completion_mape_calibrated,
                );
            }
            groups.push(g);
        }
        groups.sort_by(|a, b| {
            (&a.model, &a.prompt_kind, a.script_class).cmp(&(
                &b.model,
                &b.prompt_kind,
                b.script_class,
            ))
        });
        self.calibration = groups;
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
        self.refresh_calibration();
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

    fn adopted_factor(
        &self,
        model: &str,
        kind: &str,
        class: ScriptClass,
        prompt: bool,
    ) -> Option<f64> {
        let g = self
            .calibration
            .iter()
            .find(|g| g.model == model && g.prompt_kind == kind && g.script_class == class)?;
        if prompt {
            g.prompt_factor
        } else {
            g.completion_factor
        }
    }

    /// Size-aware prompt prediction: adopted calibration factor × the
    /// caller's source estimate, else the legacy mean ([`Self::predicted_prompt`])
    /// byte-for-byte. Empty `kind` means `translate_chunk`.
    pub fn predicted_prompt_for(
        &self,
        model: &str,
        kind: &str,
        class: ScriptClass,
        source_est_tokens: usize,
    ) -> Option<u32> {
        let kind = if kind.trim().is_empty() {
            DEFAULT_PROMPT_KIND
        } else {
            kind
        };
        match self.adopted_factor(model, kind, class, true) {
            Some(f) => Some((source_est_tokens as f64 * f).ceil() as u32),
            None => self.predicted_prompt(model),
        }
    }

    /// Size-aware completion prediction; see [`Self::predicted_prompt_for`].
    pub fn predicted_completion_for(
        &self,
        model: &str,
        kind: &str,
        class: ScriptClass,
        source_est_tokens: usize,
    ) -> Option<u32> {
        let kind = if kind.trim().is_empty() {
            DEFAULT_PROMPT_KIND
        } else {
            kind
        };
        match self.adopted_factor(model, kind, class, false) {
            Some(f) => Some((source_est_tokens as f64 * f).ceil() as u32),
            None => self.predicted_completion(model),
        }
    }

    /// Size-aware prompt prediction from raw source text (estimate +
    /// dominant script class derived via `tokenize`).
    pub fn predicted_prompt_for_text(&self, model: &str, kind: &str, text: &str) -> Option<u32> {
        self.predicted_prompt_for(
            model,
            kind,
            dominant_class(text),
            crate::agents::tokenize::estimate_tokens(text),
        )
    }

    /// Size-aware completion prediction from raw source text.
    pub fn predicted_completion_for_text(
        &self,
        model: &str,
        kind: &str,
        text: &str,
    ) -> Option<u32> {
        self.predicted_completion_for(
            model,
            kind,
            dominant_class(text),
            crate::agents::tokenize::estimate_tokens(text),
        )
    }

    /// Offline calibration report over replayed telemetry (A1-6.4):
    /// per (model, prompt kind, dominant script class) adopted factors and
    /// holdout MAPEs vs. the raw-estimate baseline, plus skip counters.
    pub fn calibration_report(&self) -> CalibrationReport {
        CalibrationReport {
            groups: self.calibration.clone(),
            skipped_no_estimate: self.skipped_no_estimate,
            skipped_no_model: self.skipped_no_model,
        }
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

    /// Per-level hierarchy token caps for `model`, reserving
    /// `reserved_prompt_tokens` for the source chunk and any fixed prompt
    /// blocks not managed by the hierarchy. Uses the learned completion mean
    /// (+ margin) once enough observations exist, otherwise the fixed output
    /// reserve; the learned value only ever tightens the caps.
    pub fn propose_hierarchy_budget(
        &self,
        model: &str,
        reserved_prompt_tokens: usize,
    ) -> HierarchyBudget {
        let usable = (model_max_context(model) as f64 * SAFETY_FRACTION).floor() as usize;
        let output_reserve = self
            .advised(model)
            .map(|s| (s.completion_mean * COMPLETION_MARGIN).ceil() as usize)
            .unwrap_or(OUTPUT_RESERVE_TOKENS as usize)
            .max(MIN_OUTPUT_TOKENS as usize);
        let available =
            usable.saturating_sub(reserved_prompt_tokens.saturating_add(output_reserve));
        HierarchyBudget::for_available(available)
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

    /// Repro (A1-6.4): on telemetry whose prompt size scales with the source
    /// estimate, the legacy size-blind mean prediction is badly miscalibrated
    /// (MAPE > 40% on the holdout half). The calibration tests below must
    /// beat this baseline; before the fix there is no size-aware prediction.
    #[tokio::test]
    async fn repro_legacy_prediction_is_size_blind_and_miscalibrated() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("budget-test-repro-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("telemetry.jsonl");
        // est = 500,1000,...,5000 (even index = train, odd = holdout);
        // prompt = 3.8*est, completion = 2.2*est (source + system overhead).
        let mut lines = Vec::new();
        for i in 0..10u32 {
            let est = 500 * (i + 1);
            lines.push(serde_json::json!({
                "schema_version": 3, "model": "m/thai",
                "prompt_tokens": (est as f64 * 3.8) as u32,
                "completion_tokens": (est as f64 * 2.2) as u32,
                "prompt_kind": "translate_chunk",
                "source_est_tokens": est,
                "source_class_chars": [0, est * 10 / 3, 0],
            }));
        }
        let text = lines
            .iter()
            .map(|v| v.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        std::fs::write(&path, text).expect("fixture written");
        let mut mgr = TokenBudgetManager::new();
        assert_eq!(mgr.observe_volume_history(&path, 500).await, 10);
        let pred = mgr.predicted_prompt("m/thai").expect("advised mean") as f64;
        let mut mape = 0.0;
        let mut n = 0u32;
        for i in (1..10u32).step_by(2) {
            let actual = (500 * (i + 1)) as f64 * 3.8;
            mape += (pred - actual).abs() / actual;
            n += 1;
        }
        mape /= n as f64;
        assert!(
            mape > 0.40,
            "repro: size-blind mean MAPE {mape:.2} must expose the miscalibration"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn write_fixture(
        tag: &str,
        lines: &[serde_json::Value],
    ) -> (std::path::PathBuf, std::path::PathBuf) {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("budget-test-{tag}-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("telemetry.jsonl");
        let text = lines
            .iter()
            .map(|v| v.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        std::fs::write(&path, text).expect("fixture written");
        (dir, path)
    }

    fn scaled_lines(schema: u32, pf: f64, cf: f64) -> Vec<serde_json::Value> {
        (0..10u32)
            .map(|i| {
                let est = 500 * (i + 1);
                serde_json::json!({
                    "schema_version": schema, "model": "m/thai",
                    "prompt_tokens": (est as f64 * pf) as u32,
                    "completion_tokens": (est as f64 * cf) as u32,
                    "prompt_kind": "translate_chunk",
                    "source_est_tokens": est,
                    "source_class_chars": [0, est * 10 / 3, 0],
                })
            })
            .collect()
    }

    #[tokio::test]
    async fn calibration_improves_holdout_mape_and_feeds_predicted_for() {
        let (dir, path) = write_fixture("calib", &scaled_lines(4, 3.8, 2.2));
        let mut mgr = TokenBudgetManager::new();
        assert_eq!(mgr.observe_volume_history(&path, 500).await, 10);
        let report = mgr.calibration_report();
        assert_eq!(report.skipped_no_estimate, 0);
        assert_eq!(report.groups.len(), 1);
        let g = &report.groups[0];
        assert_eq!(g.script_class, ScriptClass::Thai);
        assert_eq!((g.samples, g.train_samples, g.holdout_samples), (10, 5, 5));
        let pf = g.prompt_factor.expect("prompt factor adopted");
        let cf = g.completion_factor.expect("completion factor adopted");
        assert!((pf - 3.8).abs() < 0.05, "prompt factor {pf}");
        assert!((cf - 2.2).abs() < 0.05, "completion factor {cf}");
        let base = g.prompt_mape_baseline.expect("baseline mape");
        let cal = g.prompt_mape_calibrated.expect("calibrated mape");
        assert!(base > 0.70, "raw estimate MAPE {base}");
        assert!(
            cal < 0.02 && cal < base / 10.0,
            "holdout MAPE {cal} vs {base}"
        );
        // Factored predictions scale with the estimate (legacy mean does not).
        let pred_p = mgr
            .predicted_prompt_for("m/thai", "translate_chunk", ScriptClass::Thai, 4000)
            .expect("calibrated");
        assert!((pred_p as i64 - 15200).abs() <= 2, "prompt pred {pred_p}");
        let pred_c = mgr
            .predicted_completion_for("m/thai", "", ScriptClass::Thai, 4000)
            .expect("calibrated");
        assert!(
            (pred_c as i64 - 8800).abs() <= 2,
            "completion pred {pred_c}"
        );
        // Text path: 3000 Thai chars -> est 900 -> 3420 prompt tokens.
        let text = "\u{0e01}".repeat(3000);
        assert_eq!(
            mgr.predicted_prompt_for_text("m/thai", "translate_chunk", &text),
            Some(3420)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn calibration_fallback_is_byte_identical_without_estimate_history() {
        let empty = TokenBudgetManager::new();
        assert_eq!(empty.predicted_prompt("m/x"), None);
        assert_eq!(
            empty.predicted_prompt_for("m/x", "translate_chunk", ScriptClass::Thai, 4000),
            empty.predicted_prompt("m/x")
        );
        // Plain v3 lines (no estimate fields): means learn, calibration skips.
        let lines = vec![
            serde_json::json!({"schema_version": 3, "model": "m/v3", "prompt_tokens": 4000, "completion_tokens": 2500}),
            serde_json::json!({"schema_version": 3, "model": "m/v3", "prompt_tokens": 4100, "completion_tokens": 2600}),
            serde_json::json!({"schema_version": 3, "model": "m/v3", "prompt_tokens": 3900, "completion_tokens": 2400}),
            serde_json::json!({"schema_version": 2, "prompt_tokens": 9999, "completion_tokens": 9999}),
        ];
        let (dir, path) = write_fixture("fallback", &lines);
        let mut mgr = TokenBudgetManager::new();
        assert_eq!(mgr.observe_volume_history(&path, 500).await, 3);
        assert_eq!(
            mgr.predicted_prompt_for("m/v3", "translate_chunk", ScriptClass::Thai, 4000),
            mgr.predicted_prompt("m/v3"),
            "no adopted factor -> legacy mean, byte-identical"
        );
        let report = mgr.calibration_report();
        assert!(report.groups.is_empty());
        assert_eq!(report.skipped_no_estimate, 3);
        assert_eq!(report.skipped_no_model, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn calibration_not_adopted_when_holdout_does_not_improve() {
        // Train (even) factor 1.0, holdout (odd) factor 10.0: fitted factor
        // cannot beat the raw estimate on holdout, so nothing is adopted.
        let lines: Vec<serde_json::Value> = (0..8u32)
            .map(|i| {
                let est = 500 * (i + 1);
                let f = if i % 2 == 0 { 1.0 } else { 10.0 };
                serde_json::json!({
                    "schema_version": 4, "model": "m/flip",
                    "prompt_tokens": (est as f64 * f) as u32,
                    "completion_tokens": (est as f64 * f) as u32,
                    "prompt_kind": "translate_chunk",
                    "source_est_tokens": est,
                    "source_class_chars": [est * 10 / 3, 0, 0],
                })
            })
            .collect();
        let (dir, path) = write_fixture("noadopt", &lines);
        let mut mgr = TokenBudgetManager::new();
        assert_eq!(mgr.observe_volume_history(&path, 500).await, 8);
        let report = mgr.calibration_report();
        assert_eq!(report.groups.len(), 1);
        let g = &report.groups[0];
        assert_eq!(g.script_class, ScriptClass::Cjk);
        assert_eq!(g.prompt_factor, None);
        assert_eq!(g.completion_factor, None);
        let base = g.prompt_mape_baseline.expect("baseline mape");
        let cal = g.prompt_mape_calibrated.expect("calibrated mape");
        assert!(
            (base - cal).abs() < 1e-9,
            "factor 1.0 == baseline ({base} vs {cal})"
        );
        assert_eq!(
            mgr.predicted_prompt_for("m/flip", "translate_chunk", ScriptClass::Cjk, 1000),
            mgr.predicted_prompt("m/flip")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hierarchy_budget_splits_available_tokens_and_respects_model_window() {
        let budget = HierarchyBudget::for_available(1000);
        assert_eq!(budget.cap(HierarchyLevel::Project), 200);
        assert_eq!(budget.cap(HierarchyLevel::Volume), 300);
        assert_eq!(budget.cap(HierarchyLevel::Chapter), 150);
        assert_eq!(budget.cap(HierarchyLevel::Scene), 100);
        assert_eq!(budget.cap(HierarchyLevel::Chunk), 250);
        assert!(budget.total() <= 1000);
        assert!(budget.fits(HierarchyLevel::Project, 200));
        assert!(!budget.fits(HierarchyLevel::Project, 201));

        for available in [0usize, 1, 7, 333] {
            let small = HierarchyBudget::for_available(available);
            assert!(
                small.total() <= available,
                "available {available}: {}",
                small.total()
            );
        }

        let model_budget = HierarchyBudget::for_model("some/unknown-model", 1000);
        let usable = (128_000f64 * SAFETY_FRACTION).floor() as usize;
        assert!(
            model_budget.total() <= usable.saturating_sub(1000 + OUTPUT_RESERVE_TOKENS as usize)
        );
    }

    #[test]
    fn propose_hierarchy_budget_tightens_with_learned_completion_mean() {
        let mut mgr = TokenBudgetManager::new();
        let empty = mgr.propose_hierarchy_budget("m/heavy", 2000);
        observe_many(&mut mgr, "m/heavy", 9000, 60_000, 6);
        let learned = mgr.propose_hierarchy_budget("m/heavy", 2000);
        assert!(
            learned.total() < empty.total(),
            "learned completion mean tightens hierarchy caps ({} vs {})",
            learned.total(),
            empty.total()
        );
    }

    #[test]
    fn truncate_to_token_budget_stays_on_char_boundaries_and_within_estimate() {
        let text = "世界のルール".repeat(20);
        for max in [0usize, 1, 2, 3, 10, 50, 10_000] {
            let cut = truncate_to_token_budget(&text, max);
            assert!(text.starts_with(cut));
            assert!(
                estimate_tokens(cut) <= max,
                "max {max}: {} tokens",
                estimate_tokens(cut)
            );
            if cut.len() < text.len() {
                let next_char = text[cut.len()..].chars().next().expect("next char");
                let next_end = cut.len() + next_char.len_utf8();
                assert!(
                    estimate_tokens(&text[..next_end]) > max,
                    "max {max} must be the longest fitting prefix"
                );
            }
        }
        let short = "hello world";
        assert_eq!(truncate_to_token_budget(short, 100), short);
        assert_eq!(truncate_to_token_budget(short, 0), "");
    }
}
