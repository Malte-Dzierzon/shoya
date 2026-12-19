//! M5 selective-review risk score: Guard + heuristic signals decide whether a
//! clean draft still needs the LLM reviewer.
//!
//! Fail-open by construction: any uncertainty (empty input, audit findings,
//! out-of-bounds shape, glossary misses, repetition/stall history, leftover
//! markers) routes to a full review. Only a draft with zero risk factors
//! bypasses the reviewer call, and every bypass is logged with its factors
//! (the [`crate::agents::pipeline`] telemetry span records the score).

use crate::model::{GlossaryTerm, MorphologyKind, TargetLanguage, profile_for};

use super::repair::{german_address_mix, missing_glossary_stems_for_source, paragraph_block_count};
use crate::workspace::translation::contains_review_banner;

/// Length-ratio bounds shared with the parallel guard (`repair.rs`): a chunk
/// with enough source text to judge must land inside this band.
const RISK_MIN_RATIO: f64 = 0.85;
const RISK_MAX_RATIO: f64 = 1.45;
/// One-liners vary too much for a ratio to mean anything (same floor as guard).
const RISK_RATIO_MIN_CHARS: usize = 50;

/// What the heuristic made of one draft. `needs_review == true` means route
/// to the LLM reviewer; `false` means the draft may bypass it.
#[derive(Debug, Clone)]
pub(super) struct RiskDecision {
    pub(super) needs_review: bool,
    /// 0 = clean; higher = riskier. Recorded for M1 calibration.
    pub(super) score: u8,
    /// One short reason per signal that fired; empty exactly when clean.
    /// Logged verbatim on every bypass (empty list) and every route-to-review.
    pub(super) factors: Vec<String>,
}

/// Score one draft. Pure function of its inputs — no IO, no models — so the
/// serial worker can ask it without touching the pipeline.
pub(super) fn assess_review_risk(
    target: TargetLanguage,
    source: &str,
    translated: &str,
    terms: &[GlossaryTerm],
    blocking: &[String],
    advisory: &[String],
    had_repetition_or_stall: bool,
) -> RiskDecision {
    let mut factors = Vec::new();
    let mut score: u32 = 0;

    // Uncertain inputs fail open: there is nothing to score, so review.
    if source.trim().is_empty() || translated.trim().is_empty() {
        factors.push("empty source or translation (uncertain)".to_string());
        return RiskDecision {
            needs_review: true,
            score: 100,
            factors,
        };
    }

    if !blocking.is_empty() {
        score += 40;
        factors.push(format!("audit blocking ({} finding(s))", blocking.len()));
    }

    if had_repetition_or_stall {
        score += 30;
        factors.push("repetition or stall flagged on this chunk".to_string());
    }

    // Exact paragraph mapping first: a dropped or merged paragraph is an
    // omission no ratio can excuse (same rule as the parallel guard).
    if paragraph_block_count(source) != paragraph_block_count(translated) {
        score += 25;
        factors.push(format!(
            "paragraph count {} != source {}",
            paragraph_block_count(translated),
            paragraph_block_count(source)
        ));
    }

    // Fuzzy length ratio runs after the exact shape check.
    if source.chars().count() >= RISK_RATIO_MIN_CHARS {
        let ratio = translated.chars().count().max(1) as f64 / source.chars().count().max(1) as f64;
        if !(RISK_MIN_RATIO..=RISK_MAX_RATIO).contains(&ratio) {
            score += 25;
            factors.push(format!(
                "length ratio {ratio:.2} outside {RISK_MIN_RATIO}-{RISK_MAX_RATIO}"
            ));
        }
    }

    // Leftover machine blocks are never clean output.
    for marker in ["<!-- honya:", "REVIEWER_FEEDBACK", "SOURCE_WINDOW"] {
        if translated.contains(marker) {
            score += 25;
            factors.push(format!("leftover block `{marker}` in translation"));
            break;
        }
    }
    if contains_review_banner(translated) {
        score += 25;
        factors.push("leftover review banner in translation".to_string());
    }

    if profile_for(target.code()).morphology == MorphologyKind::German {
        let missing = missing_glossary_stems_for_source(source, translated, terms);
        if !missing.is_empty() {
            score += 20;
            factors.push(format!("missing glossary stem(s): {}", missing.join(", ")));
        }
        if german_address_mix(translated) {
            score += 20;
            factors.push("mixed formal/informal address (Sie vs du)".to_string());
        }
    } else if advisory.iter().chain(blocking.iter()).any(|f| {
        let lower = f.to_lowercase();
        lower.contains("glossary") || lower.contains("term") || lower.contains("stem")
    }) {
        // Exact-morphology profiles derive no German stems; their stem
        // checking lives in the audit strings, and any mention there
        // is uncertain enough to deserve a reviewer.
        score += 20;
        factors.push("glossary/term signal in audit findings".to_string());
    }

    // Advisory findings are non-gating signals for the reviewer to verify —
    // a draft that raised any is by definition not clean enough to bypass it.
    if !advisory.is_empty() {
        score += 10;
        factors.push(format!(
            "advisory signals present ({} finding(s))",
            advisory.len()
        ));
    }

    RiskDecision {
        needs_review: !factors.is_empty(),
        score: score.min(100) as u8,
        factors,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::TargetLanguage;

    fn no_terms() -> Vec<GlossaryTerm> {
        Vec::new()
    }

    #[test]
    fn clean_thai_draft_bypasses() {
        let d = assess_review_risk(
            TargetLanguage::Thai,
            "猫が窓辺で眠っている。今日はとても静かな午後だった。",
            "แมวกำลังนอนอยู่ริมหน้าต่าง วันนี้เป็นบ่ายที่เงียบสงบมาก",
            &no_terms(),
            &[],
            &[],
            false,
        );
        assert!(!d.needs_review, "clean draft must bypass: {:?}", d.factors);
        assert_eq!(d.score, 0);
        assert!(d.factors.is_empty());
    }

    #[test]
    fn uncertain_inputs_always_review() {
        for (src, out) in [("", ""), ("猫", ""), ("", "แมว"), ("   ", "แมว")] {
            let d =
                assess_review_risk(TargetLanguage::Thai, src, out, &no_terms(), &[], &[], false);
            assert!(d.needs_review, "empty input must fail open");
            assert_eq!(d.score, 100);
        }
    }

    #[test]
    fn audit_blocking_forces_review() {
        let d = assess_review_risk(
            TargetLanguage::Thai,
            "猫が窓辺で眠っている。今日はとても静かな午後だった。",
            "แมวกำลังนอนอยู่ริมหน้าต่าง",
            &no_terms(),
            &["remove `&nbsp;` tokens".to_string()],
            &[],
            false,
        );
        assert!(d.needs_review);
        assert!(d.factors.iter().any(|f| f.contains("audit blocking")));
    }

    #[test]
    fn length_ratio_out_of_bounds_forces_review() {
        let source = "猫が窓辺で眠っている。今日はとても静かな午後であり、遠くで鳥の声が聞こえていた。夜になれば星が見えるだろう。";
        let d = assess_review_risk(
            TargetLanguage::Thai,
            source,
            "แมว",
            &no_terms(),
            &[],
            &[],
            false,
        );
        assert!(d.needs_review);
        assert!(d.factors.iter().any(|f| f.contains("length ratio")));
    }

    #[test]
    fn paragraph_mismatch_forces_review() {
        let d = assess_review_risk(
            TargetLanguage::Thai,
            "猫が窓辺で眠っている。今日はとても静かな午後だった。\n\n鳥が鳴いている。明日も晴れるだろうと思う。",
            "แมวกำลังนอนอยู่ริมหน้าต่าง วันนี้เป็นบ่ายที่เงียบสงบมาก",
            &no_terms(),
            &[],
            &[],
            false,
        );
        assert!(d.needs_review);
        assert!(d.factors.iter().any(|f| f.contains("paragraph count")));
    }

    #[test]
    fn repetition_or_stall_forces_review() {
        let d = assess_review_risk(
            TargetLanguage::Thai,
            "猫が窓辺で眠っている。今日はとても静かな午後だった。",
            "แมวกำลังนอนอยู่ริมหน้าต่าง วันนี้เป็นบ่ายที่เงียบสงบมาก",
            &no_terms(),
            &[],
            &[],
            true,
        );
        assert!(d.needs_review);
        assert!(d.factors.iter().any(|f| f.contains("repetition or stall")));
    }

    #[test]
    fn advisory_signals_force_review() {
        let d = assess_review_risk(
            TargetLanguage::Thai,
            "猫が窓辺で眠っている。今日はとても静かな午後だった。",
            "แมวกำลังนอนอยู่ริมหน้าต่าง วันนี้เป็นบ่ายที่เงียบสงบมาก",
            &no_terms(),
            &[],
            &["source number `42` does not appear".to_string()],
            false,
        );
        assert!(d.needs_review);
    }

    #[test]
    fn german_missing_stem_forces_review() {
        let term = GlossaryTerm {
            jp_term: "夜翼".into(),
            translated_term: "Nachtschwinge".into(),
            romaji: None,
            category: None,
            gloss: None,
            policy: None,
            forbidden_translations: Vec::new(),
            context_rule: None,
            protected: None,
            do_not_translate: None,
            first_seen_chapter: None,
            ..Default::default()
        };
        let clean = assess_review_risk(
            TargetLanguage::German,
            "夜翼が窓辺で眠っている。今日はとても静かな午後だった。",
            "Die Nachtschwinge schläft am Fenster. Heute ist ein sehr ruhiger Nachmittag gewesen.",
            std::slice::from_ref(&term),
            &[],
            &[],
            false,
        );
        assert!(
            !clean.needs_review,
            "inflected stem must pass: {:?}",
            clean.factors
        );

        let missing = assess_review_risk(
            TargetLanguage::German,
            "夜翼が窓辺で眠っている。今日はとても静かな午後だった。",
            "Die Katze schläft am Fenster. Heute ist ein sehr ruhiger Nachmittag gewesen.",
            std::slice::from_ref(&term),
            &[],
            &[],
            false,
        );
        assert!(missing.needs_review);
        assert!(missing.factors.iter().any(|f| f.contains("glossary stem")));
    }

    #[test]
    fn non_german_morphology_skips_stem_derivation() {
        // Exact profiles never derive German stems: an absent term adds
        // no risk factor of its own, so a clean draft bypasses; the
        // audit-string scan is the only glossary signal that remains.
        let term = GlossaryTerm {
            jp_term: "夜翼".into(),
            translated_term: "Nightwing".into(),
            romaji: None,
            category: None,
            gloss: None,
            policy: None,
            forbidden_translations: Vec::new(),
            context_rule: None,
            protected: None,
            do_not_translate: None,
            first_seen_chapter: None,
            ..Default::default()
        };
        let source = "夜翼が窓辺で眠っている。今日はとても静かな午後だった。";
        let translated = "The cat sleeps by the window. Today was a very quiet afternoon.";
        let clean = assess_review_risk(
            TargetLanguage::English,
            source,
            translated,
            std::slice::from_ref(&term),
            &[],
            &[],
            false,
        );
        assert!(
            !clean.needs_review,
            "Exact profile must not derive stems: {:?}",
            clean.factors
        );
        let flagged = assess_review_risk(
            TargetLanguage::English,
            source,
            translated,
            std::slice::from_ref(&term),
            &["hard-locked glossary term `夜翼` must use exact rendering `Nightwing`".to_string()],
            &[],
            false,
        );
        assert!(
            flagged
                .factors
                .iter()
                .any(|f| f.contains("glossary/term signal")),
            "audit-string glossary mention must still route to review: {:?}",
            flagged.factors
        );
    }

    #[test]
    fn short_chunks_skip_ratio_but_keep_paragraphs() {
        // 12 source chars: ratio floor exempts it, single block matches.
        let d = assess_review_risk(
            TargetLanguage::Thai,
            "亜玖璃さんは笑った。",
            "คุณอากุริยิ้ม",
            &no_terms(),
            &[],
            &[],
            false,
        );
        assert!(
            !d.needs_review,
            "short clean draft must bypass: {:?}",
            d.factors
        );
    }
}
