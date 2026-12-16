//! 5.3 literary evaluation harness, step 1: OFFLINE calibration only.
//!
//! Correlates the verdicts already persisted per chunk — telemetry
//! (`telemetry.jsonl`: reviewer/gate verdict, outcome, retry causes, M5
//! risk factors) and the review-reason sidecars (`review-reasons-*.json`) —
//! into inter-rater consistency metrics and an error taxonomy, fed into the
//! QA report (`app::flows::qa`). This module is never consulted at runtime:
//! no gate, no retry, no commit decision reads it, and nothing here touches
//! `reviewer.rs` / `review_gate.rs`.
//!
//! Fail-open, mirroring `audit_judge`: a corrupt line, a missing file, an
//! unknown verdict string, or a `bypassed`/`None` verdict excludes that
//! record from the affected denominator instead of inventing a judgement.
//! Summaries are counts only — reason texts and prose never leave the
//! volume dir, and the only emission is one `record_log` line on the debug
//! bus (see [`EvalSummary::record_debug`]); there is no side channel.
//!
//! FOLLOW-UP (5.3 step 2, golden corpus): bind a versioned golden set
//! (chapter/chunk → expected verdict + taxonomy label) and score the
//! raters against it (precision/recall per class). Step 1 deliberately
//! needs no corpus: reviewer-vs-audit-proxy agreement is corpus-free.
//! The persisted telemetry folds gate and LLM-reviewer approval into one
//! `review_verdict` string, so step 1 rates that combined verdict; splitting
//! gate vs. reviewer needs a telemetry schema bump (follow-up, not here).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Marked follow-up marker, surfaced in [`EvalSummary::one_line`] so a
/// calibration consumer can never mistake step-1 agreement for accuracy
/// against ground truth.
pub const GOLDEN_FOLLOW_UP: &str = "golden-corpus binding is 5.3 step 2 (not yet wired)";

/// One persisted telemetry line, leniently projected. Fields that are
/// absent or mistyped in v-lagging lines degrade to "unknown", never to a
/// guessed verdict.
#[derive(Debug, Clone, Default)]
struct ChunkRecord {
    review_verdict: Option<String>,
    outcome: String,
    retry_causes: Vec<String>,
    risk_score: Option<u32>,
    risk_factors: Vec<String>,
}

/// Binary pass/fail of one rater on one chunk. `Unknown` is not a value
/// here: unknown raters simply do not pair (fail-open exclusion).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Pass,
    Fail,
}

/// Offline calibration aggregate for one volume. All counts are over the
/// *final* record per `(chapter, chunk)`; earlier attempts of the same
/// chunk survive only in `attempt_records`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EvalSummary {
    /// Distinct chunks with a usable final telemetry record.
    pub chunks: usize,
    /// Usable telemetry lines before last-per-chunk deduplication.
    pub attempt_records: usize,
    /// Lines skipped as corrupt or lacking integer chapter/chunk ids.
    pub skipped_lines: usize,
    /// `review-reasons-*.json` files that failed to parse.
    pub skipped_files: usize,
    /// Final records with a matching review-reason sidecar entry.
    pub correlated: usize,
    /// Sidecar entries whose chunk has no telemetry record.
    pub orphan_reasons: usize,
    pub reviewer_approved: usize,
    pub reviewer_rejected: usize,
    /// Selective-review bypasses (`review_verdict == "bypassed"`).
    pub reviewer_bypassed: usize,
    /// Bypassed chunks that still landed `needs_review` — the false-bypass
    /// signal a calibration reader wants first.
    pub bypass_needs_review: usize,
    /// Chunks where both raters judged (reviewer verdict + audit proxy).
    pub paired: usize,
    /// Reviewer-vs-audit-proxy agreement over `paired`; `None` if unpaired.
    pub agreement: Option<f64>,
    /// Cohen's kappa over `paired`; `None` when undefined (no pairs, or a
    /// single observed class making chance agreement 1.0).
    pub kappa: Option<f64>,
    /// Error taxonomy over final records (+ orphan reasons), structured
    /// signals only: `reviewer_reject`, `audit_blocking`, `guard_repair`,
    /// `retry:<cause>`, `risk:<factor-class>`, `outcome:<outcome>`, …
    pub taxonomy: BTreeMap<String, usize>,
}

impl EvalSummary {
    pub fn is_empty(&self) -> bool {
        self.chunks == 0 && self.orphan_reasons == 0
    }

    /// One-line, counts-only rendering for the debug bus / QA surfaces.
    /// Never contains reason text or any translated/source prose.
    pub fn one_line(&self) -> String {
        let agreement = self.agreement;
        let kappa = self.kappa;
        format!(
            "chunks={} attempts={} skipped_lines={} skipped_files={} correlated={} \
             orphans={} approve={} reject={} bypassed={} bypass_needs_review={} \
             paired={} agreement={:?} kappa={:?} taxonomy={:?} ({})",
            self.chunks,
            self.attempt_records,
            self.skipped_lines,
            self.skipped_files,
            self.correlated,
            self.orphan_reasons,
            self.reviewer_approved,
            self.reviewer_rejected,
            self.reviewer_bypassed,
            self.bypass_needs_review,
            self.paired,
            agreement,
            kappa,
            self.taxonomy,
            GOLDEN_FOLLOW_UP,
        )
    }

    /// Sole observability path: one log line on the debug bus. No file,
    /// socket, or channel of its own is created.
    pub fn record_debug(&self) {
        crate::debug::bus::global().record_log("info", &format!("eval 5.3: {}", self.one_line()));
    }
}

/// Collect the offline summary for a volume dir. Infallible by contract:
/// a missing/unreadable dir or file yields an empty summary (mirrors the
/// telemetry replay in `context::budget`), never an error a caller must
/// handle and never a fabricated zero-agreement.
pub fn collect(vol_dir: &Path) -> EvalSummary {
    let (final_records, attempt_records, skipped_lines) = parse_telemetry(vol_dir);
    let (reasons, skipped_files) = parse_reasons(vol_dir);
    summarize(
        &final_records,
        &reasons,
        attempt_records,
        skipped_lines,
        skipped_files,
    )
}

fn parse_telemetry(vol_dir: &Path) -> (BTreeMap<(u32, u32), ChunkRecord>, usize, usize) {
    let mut final_records = BTreeMap::new();
    let (mut attempts, mut skipped) = (0usize, 0usize);
    let Ok(text) = std::fs::read_to_string(vol_dir.join("telemetry.jsonl")) else {
        return (final_records, attempts, skipped);
    };
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            skipped += 1;
            continue;
        };
        let (Some(chapter), Some(chunk)) = (uint(&v, "chapter"), uint(&v, "chunk")) else {
            skipped += 1;
            continue;
        };
        attempts += 1;
        // Append-only file: the last line for a chunk is its final attempt.
        final_records.insert((chapter, chunk), record_from(&v));
    }
    (final_records, attempts, skipped)
}

fn parse_reasons(vol_dir: &Path) -> (BTreeMap<(u32, u32), String>, usize) {
    let mut reasons = BTreeMap::new();
    let mut skipped_files = 0usize;
    let Ok(entries) = std::fs::read_dir(vol_dir) else {
        return (reasons, skipped_files);
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(chapter) = name
            .strip_prefix("review-reasons-")
            .and_then(|rest| rest.strip_suffix(".json"))
            .and_then(|digits| digits.parse::<u32>().ok())
        else {
            continue;
        };
        let parsed = std::fs::read_to_string(entry.path())
            .ok()
            .and_then(|text| serde_json::from_str::<BTreeMap<String, String>>(&text).ok());
        let Some(map) = parsed else {
            skipped_files += 1;
            continue;
        };
        for (chunk, reason) in map {
            if let Ok(chunk) = chunk.parse::<u32>() {
                reasons.insert((chapter, chunk), reason);
            }
        }
    }
    (reasons, skipped_files)
}

/// Pure aggregation over already-parsed inputs (unit-testable, no IO).
fn summarize(
    final_records: &BTreeMap<(u32, u32), ChunkRecord>,
    reasons: &BTreeMap<(u32, u32), String>,
    attempt_records: usize,
    skipped_lines: usize,
    skipped_files: usize,
) -> EvalSummary {
    let mut s = EvalSummary {
        attempt_records,
        skipped_lines,
        skipped_files,
        chunks: final_records.len(),
        ..EvalSummary::default()
    };
    let (mut pp, mut pf, mut fp, mut ff) = (0usize, 0usize, 0usize, 0usize);
    for (key, rec) in final_records {
        let reviewer = reviewer_verdict(rec);
        let audit = audit_proxy(rec);
        match reviewer {
            Some(Verdict::Pass) if rec.review_verdict.as_deref() == Some("approve") => {
                s.reviewer_approved += 1;
            }
            Some(Verdict::Fail) => s.reviewer_rejected += 1,
            _ => {}
        }
        if rec.review_verdict.as_deref() == Some("bypassed") {
            s.reviewer_bypassed += 1;
            if rec.outcome == "needs_review" {
                s.bypass_needs_review += 1;
            }
        }
        if reasons.contains_key(key) {
            s.correlated += 1;
        }
        if let (Some(r), Some(a)) = (reviewer, audit) {
            s.paired += 1;
            match (r, a) {
                (Verdict::Pass, Verdict::Pass) => pp += 1,
                (Verdict::Pass, Verdict::Fail) => pf += 1,
                (Verdict::Fail, Verdict::Pass) => fp += 1,
                (Verdict::Fail, Verdict::Fail) => ff += 1,
            }
        }
        classify(rec, reasons.contains_key(key), &mut s.taxonomy);
    }
    s.orphan_reasons = reasons
        .keys()
        .filter(|k| !final_records.contains_key(*k))
        .count();
    for _ in 0..s.orphan_reasons {
        *s.taxonomy
            .entry("reason_without_telemetry".to_string())
            .or_default() += 1;
    }
    (s.agreement, s.kappa) = agreement_kappa(pp, pf, fp, ff);
    s
}

/// Agreement + Cohen's kappa from the 2x2 table; `None` fields when the
/// denominator or the kappa chance term is degenerate (fail-open: "not
/// enough paired data" must never render as 0% agreement).
fn agreement_kappa(pp: usize, pf: usize, fp: usize, ff: usize) -> (Option<f64>, Option<f64>) {
    let n = (pp + pf + fp + ff) as f64;
    if n == 0.0 {
        return (None, None);
    }
    let po = (pp + ff) as f64 / n;
    let rater_r_pass = (pp + pf) as f64 / n;
    let rater_a_pass = (pp + fp) as f64 / n;
    let pe = rater_r_pass * rater_a_pass + (1.0 - rater_r_pass) * (1.0 - rater_a_pass);
    let kappa = if pe >= 1.0 {
        None
    } else {
        Some((po - pe) / (1.0 - pe))
    };
    (Some(po), kappa)
}

/// Combined reviewer/gate verdict as persisted. `bypassed` and unknown
/// strings stay unknown — a bypass is a deferral, not a pass.
fn reviewer_verdict(rec: &ChunkRecord) -> Option<Verdict> {
    match rec.review_verdict.as_deref() {
        Some("approve") => Some(Verdict::Pass),
        Some("reject") => Some(Verdict::Fail),
        _ => None,
    }
}

/// Deterministic-audit proxy from persisted signals only: a Fail needs an
/// explicit blocking/guard signal, a Pass needs the recorded clean risk
/// score (0 ⇒ no factors — see `pipeline::risk`). Everything else is
/// unknown rather than inferred.
fn audit_proxy(rec: &ChunkRecord) -> Option<Verdict> {
    let blocked = rec
        .risk_factors
        .iter()
        .any(|f| f.starts_with("audit blocking"))
        || rec.retry_causes.iter().any(|c| c == "guard_repair");
    if blocked {
        return Some(Verdict::Fail);
    }
    if rec.risk_score == Some(0) {
        return Some(Verdict::Pass);
    }
    None
}

/// Structured-signal taxonomy for one final record. Reason *text* is
/// never inspected beyond presence, so no prose shapes the classes.
fn classify(rec: &ChunkRecord, has_reason: bool, taxonomy: &mut BTreeMap<String, usize>) {
    let mut bump = |key: &str| *taxonomy.entry(key.to_string()).or_default() += 1;
    match rec.review_verdict.as_deref() {
        Some("reject") => bump("reviewer_reject"),
        Some("bypassed") => {
            bump("reviewer_bypassed");
            if rec.outcome == "needs_review" {
                bump("bypass_then_needs_review");
            }
        }
        Some("approve") if rec.outcome == "needs_review" => bump("approve_but_needs_review"),
        _ => {}
    }
    if has_reason {
        bump("review_reason");
    }
    for cause in rec.retry_causes.iter().collect::<BTreeSet<_>>() {
        bump(&format!("retry:{cause}"));
    }
    for factor in &rec.risk_factors {
        bump(factor_class(factor));
    }
    if !rec.outcome.is_empty() && rec.outcome != "committed" {
        bump(&format!("outcome:{}", rec.outcome));
    }
}

fn factor_class(factor: &str) -> &'static str {
    if factor.starts_with("audit blocking") {
        "risk:audit_blocking"
    } else if factor.starts_with("paragraph count") {
        "risk:paragraph_mismatch"
    } else if factor.starts_with("length ratio") {
        "risk:length_ratio"
    } else if factor.starts_with("empty source") {
        "risk:empty_input"
    } else if factor.starts_with("advisory") {
        "risk:advisory"
    } else if factor.contains("glossary") {
        "risk:glossary"
    } else if factor.contains("address") {
        "risk:address_mix"
    } else if factor.contains("repetition or stall") {
        "risk:repetition_stall"
    } else if factor.contains("leftover") {
        "risk:leftover_marker"
    } else {
        "risk:other"
    }
}

fn record_from(v: &serde_json::Value) -> ChunkRecord {
    ChunkRecord {
        review_verdict: v
            .get("review_verdict")
            .and_then(|x| x.as_str())
            .map(str::to_string),
        outcome: v
            .get("outcome")
            .and_then(|x| x.as_str())
            .unwrap_or_default()
            .to_string(),
        retry_causes: string_list(v, "retry_causes"),
        risk_score: uint(v, "risk_score"),
        risk_factors: string_list(v, "risk_factors"),
    }
}

fn string_list(v: &serde_json::Value, key: &str) -> Vec<String> {
    v.get(key)
        .and_then(|x| x.as_array())
        .map(|xs| {
            xs.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn uint(v: &serde_json::Value, key: &str) -> Option<u32> {
    v.get(key)
        .and_then(|x| x.as_u64())
        .and_then(|n| u32::try_from(n).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(
        verdict: Option<&str>,
        outcome: &str,
        score: Option<u32>,
        factors: &[&str],
    ) -> ChunkRecord {
        ChunkRecord {
            review_verdict: verdict.map(str::to_string),
            outcome: outcome.to_string(),
            retry_causes: Vec::new(),
            risk_score: score,
            risk_factors: factors.iter().map(|f| f.to_string()).collect(),
        }
    }

    fn map_of(rows: &[((u32, u32), ChunkRecord)]) -> BTreeMap<(u32, u32), ChunkRecord> {
        rows.iter().map(|(k, v)| (*k, v.clone())).collect()
    }

    #[test]
    fn discordant_raters_lower_agreement_and_kappa() {
        let records = map_of(&[
            ((1, 0), rec(Some("approve"), "committed", Some(0), &[])),
            (
                (1, 1),
                rec(
                    Some("approve"),
                    "needs_review",
                    Some(40),
                    &["audit blocking (1 finding(s))"],
                ),
            ),
            ((1, 2), rec(Some("reject"), "needs_review", Some(0), &[])),
            (
                (1, 3),
                rec(
                    Some("reject"),
                    "needs_review",
                    Some(40),
                    &["audit blocking (2 finding(s))"],
                ),
            ),
        ]);
        let s = summarize(&records, &BTreeMap::new(), 4, 0, 0);
        assert_eq!(s.paired, 4);
        assert_eq!(s.agreement, Some(0.5));
        assert_eq!(s.kappa, Some(0.0));
        assert_eq!(s.taxonomy.get("risk:audit_blocking"), Some(&2));
        assert_eq!(s.taxonomy.get("approve_but_needs_review"), Some(&1));
    }

    #[test]
    fn bypassed_and_unknown_verdicts_never_pair_or_fabricate() {
        let records = map_of(&[
            ((1, 0), rec(Some("bypassed"), "needs_review", Some(0), &[])),
            ((1, 1), rec(None, "committed", Some(0), &[])),
            ((1, 2), rec(Some("weird"), "committed", Some(0), &[])),
        ]);
        let s = summarize(&records, &BTreeMap::new(), 3, 0, 0);
        assert_eq!(s.paired, 0);
        assert_eq!(s.agreement, None);
        assert_eq!(s.kappa, None);
        assert_eq!(s.reviewer_bypassed, 1);
        assert_eq!(s.bypass_needs_review, 1);
        assert_eq!(s.reviewer_approved, 0);
    }

    #[test]
    fn single_class_pairing_is_undefined_kappa_not_a_lie() {
        let records = map_of(&[((1, 0), rec(Some("approve"), "committed", Some(0), &[]))]);
        let s = summarize(&records, &BTreeMap::new(), 1, 0, 0);
        assert_eq!(s.agreement, Some(1.0));
        assert_eq!(s.kappa, None);
    }

    #[test]
    fn guard_repair_counts_as_audit_fail_and_orphan_reasons_are_counted() {
        let mut r = rec(Some("approve"), "needs_review", None, &[]);
        r.retry_causes = vec!["guard_repair".to_string()];
        let records = map_of(&[((1, 0), r)]);
        let reasons = BTreeMap::from([((9, 9), "orphan".to_string())]);
        let s = summarize(&records, &reasons, 1, 0, 0);
        assert_eq!(s.agreement, Some(0.0));
        assert_eq!(s.orphan_reasons, 1);
        assert_eq!(s.taxonomy.get("retry:guard_repair"), Some(&1));
        assert_eq!(s.taxonomy.get("reason_without_telemetry"), Some(&1));
    }

    #[test]
    fn missing_volume_is_an_empty_summary_not_an_error() {
        let s = collect(Path::new("/nonexistent/shoya-eval-missing-volume"));
        assert!(s.is_empty());
        assert_eq!(s.agreement, None);
        assert!(s.one_line().contains(GOLDEN_FOLLOW_UP));
    }

    #[test]
    fn corrupt_reason_file_is_skipped_not_fatal() {
        let dir = std::env::temp_dir().join(format!("shoya-eval-corrupt-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("review-reasons-03.json"), "{oops").unwrap();
        std::fs::write(
            dir.join("telemetry.jsonl"),
            "{\"chapter\":3,\"chunk\":0,\"review_verdict\":\"approve\",\"outcome\":\"committed\",\"risk_score\":0}\n",
        )
        .unwrap();
        let s = collect(&dir);
        assert_eq!(s.skipped_files, 1);
        assert_eq!(s.chunks, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
