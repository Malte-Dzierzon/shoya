//! Unit tests over the pure scan core (in-memory roster/terms/texts).

use super::scan::{CanonModel, scan_chapter_texts};
use super::{FindingKind, ScanReport};
use crate::model::{AltName, Character, GlossaryTerm, TermPolicy};

fn character(id: &str, jp: &str, translated: &str, first_seen: u32) -> Character {
    Character {
        id: id.to_string(),
        jp_name: jp.to_string(),
        translated_name: translated.to_string(),
        first_seen_chapter: Some(first_seen),
        ..Default::default()
    }
}

/// Rename drift: a duplicate roster entry (same JP form) keeps the old
/// rendering; the earliest first-seen entry is canonical, so chapters still
/// carrying the old rendering must be reported stale.
#[test]
fn rename_old_rendering_is_found_as_stale() {
    let winner = character("shuka", "朱夏", "ShukaNeu", 1);
    let loser = character("shuka-alt", "朱夏", "ShukaAlt", 5);
    let model = CanonModel::build(&[winner, loser], &[], "");
    let translated = "<!-- honya:chunk 0 -->\nShukaAlt kam an.\n";
    let findings = scan_chapter_texts(&model, 1, 1, Some("朱夏が来た。"), translated);
    assert_eq!(findings.len(), 1, "findings: {findings:?}");
    let f = &findings[0];
    assert_eq!(f.kind, FindingKind::StaleRendering);
    assert_eq!(f.found, "ShukaAlt");
    assert_eq!(f.expected.as_deref(), Some("ShukaNeu"));
    assert_eq!(f.chunk, Some(0));
    assert!(f.fixable);
    assert_eq!(&translated[f.byte_start..f.byte_end], "ShukaAlt");
}

/// Glossary rename: the old rendering now sits in `forbidden_translations`;
/// a chapter still using it is a forbidden-rendering finding.
#[test]
fn renamed_glossary_term_old_rendering_is_forbidden() {
    let term = GlossaryTerm {
        jp_term: "夜警".to_string(),
        translated_term: "Nachttier".to_string(),
        policy: Some(TermPolicy::Preferred),
        forbidden_translations: vec!["Nachtwache".to_string()],
        ..Default::default()
    };
    let model = CanonModel::build(&[], &[term], "");
    let translated = "Die Nachtwache stand Wache.\n";
    let findings = scan_chapter_texts(&model, 1, 2, Some("夜警が立っていた。"), translated);
    assert_eq!(findings.len(), 1, "findings: {findings:?}");
    assert_eq!(findings[0].kind, FindingKind::ForbiddenRendering);
    assert_eq!(findings[0].expected.as_deref(), Some("Nachttier"));
    assert!(findings[0].fixable);
}

/// Context-dependent terms: forbidden renderings are reported but never
/// auto-fixable (the right rendering depends on context).
#[test]
fn context_dependent_forbidden_is_report_only() {
    let term = GlossaryTerm {
        jp_term: "先輩".to_string(),
        translated_term: "Senpai".to_string(),
        policy: Some(TermPolicy::ContextDependent),
        context_rule: Some("By relationship".to_string()),
        forbidden_translations: vec!["Vorgesetzter".to_string()],
        ..Default::default()
    };
    let model = CanonModel::build(&[], &[term], "");
    let findings = scan_chapter_texts(
        &model,
        1,
        1,
        Some("先輩が言った。"),
        "Ein Vorgesetzter sprach.\n",
    );
    assert_eq!(findings.len(), 1, "findings: {findings:?}");
    assert!(!findings[0].fixable);
    assert_eq!(findings[0].expected, None);
}

/// Alias inconsistency: the source uses only the canonical JP form, but the
/// translation uses the alternate address form's rendering.
#[test]
fn alias_rendering_used_for_canonical_form_is_found() {
    let mut c = character("akari", "朱夏", "Akari", 1);
    c.also_called = vec![AltName {
        jp: "陽菜".to_string(),
        translated_name: "Haruna".to_string(),
        by: None,
    }];
    let model = CanonModel::build(&[c], &[], "");
    let translated = "<!-- honya:chunk 0 -->\nHaruna kam an.\n";
    let findings = scan_chapter_texts(&model, 1, 1, Some("朱夏が来た。"), translated);
    assert_eq!(findings.len(), 1, "findings: {findings:?}");
    assert_eq!(findings[0].kind, FindingKind::AliasInconsistency);
    assert_eq!(findings[0].found, "Haruna");
    assert_eq!(findings[0].expected.as_deref(), Some("Akari"));
}

/// Clean chapter: canonical renderings only, no findings.
#[test]
fn clean_chapter_has_no_findings() {
    let mut c = character("akari", "朱夏", "Akari", 1);
    c.also_called = vec![AltName {
        jp: "陽菜".to_string(),
        translated_name: "Haruna".to_string(),
        by: None,
    }];
    let term = GlossaryTerm {
        jp_term: "夜警".to_string(),
        translated_term: "Nachttier".to_string(),
        policy: Some(TermPolicy::HardLocked),
        forbidden_translations: vec!["Nachtwache".to_string()],
        ..Default::default()
    };
    let model = CanonModel::build(&[c], &[term], "");
    let translated = "<!-- honya:chunk 0 -->\nAkari und das Nachttier kamen.\n";
    let findings = scan_chapter_texts(&model, 1, 1, Some("朱夏と夜警が来た。"), translated);
    assert!(findings.is_empty(), "findings: {findings:?}");
}

/// ASCII boundary guard: `Ann` must not match inside `Anna`.
#[test]
fn ascii_needle_respects_word_boundary() {
    let c = character("ann", "アン", "Ann", 1);
    let loser = character("ann-x", "アン", "AnnaAlt", 9);
    let model = CanonModel::build(&[c, loser], &[], "");
    let findings = scan_chapter_texts(&model, 1, 1, Some("アン"), "AnnaAlt kam.\n");
    // The stale form is AnnaAlt (whole word) — exactly one finding, and it
    // is the stale entry, not a boundary-hit of the winner's `Ann`.
    assert_eq!(findings.len(), 1, "findings: {findings:?}");
    assert_eq!(findings[0].found, "AnnaAlt");
}

#[test]
fn report_markdown_and_json_carry_locations() {
    let term = GlossaryTerm {
        jp_term: "夜警".to_string(),
        translated_term: "Nachttier".to_string(),
        policy: Some(TermPolicy::Preferred),
        forbidden_translations: vec!["Nachtwache".to_string()],
        ..Default::default()
    };
    let model = CanonModel::build(&[], &[term], "");
    let findings = scan_chapter_texts(
        &model,
        2,
        7,
        Some("夜警"),
        "<!-- honya:chunk 0 -->\nDie Nachtwache.\n",
    );
    let report = ScanReport {
        project: "demo".to_string(),
        volumes_scanned: vec![2],
        chapters_scanned: 1,
        findings,
    };
    let md = report.to_markdown();
    assert!(md.contains("2/7"), "md: {md}");
    let json = report.to_json();
    assert!(json.contains("\"forbidden_rendering\""), "json: {json}");
    assert!(json.contains("\"chunk\": 0"), "json: {json}");
}
