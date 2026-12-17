//! Unit + integration tests for the consistency scan / retro-fix.

use super::project::{apply_repairs, scan_project};
use super::scan::{FindingKind, Repair, ScanChapter, scan_chapters};
use crate::model::{AltName, Character, GlossaryTerm, TermPolicy};
use crate::workspace::{Workspace, characters, glossary, io::data_block, translation};
use std::collections::BTreeMap;
use std::path::PathBuf;

fn ch(id: &str, jp: &str, translated: &str, romaji: &str) -> Character {
    Character {
        id: id.into(),
        jp_name: jp.into(),
        translated_name: translated.into(),
        romaji: Some(romaji.into()),
        gender: None,
        honorific: None,
        speech_style: None,
        relationships: Vec::new(),
        aliases: Vec::new(),
        also_called: Vec::new(),
        notes: None,
        first_seen_chapter: Some(1),
        ..Default::default()
    }
}

fn term(jp: &str, translated: &str, policy: TermPolicy, forbidden: &[&str]) -> GlossaryTerm {
    GlossaryTerm {
        jp_term: jp.into(),
        translated_term: translated.into(),
        romaji: None,
        category: None,
        gloss: None,
        policy: Some(policy),
        forbidden_translations: forbidden.iter().map(|s| s.to_string()).collect(),
        context_rule: None,
        protected: None,
        do_not_translate: None,
        first_seen_chapter: Some(1),
        ..Default::default()
    }
}

fn chapter(source: &str, translated: &str) -> ScanChapter {
    ScanChapter {
        vol: 1,
        chapter: 3,
        source: source.into(),
        translated: translated.into(),
    }
}

fn run(chars: &[Character], terms: &[GlossaryTerm], ch: &ScanChapter) -> super::scan::Report {
    scan_chapters(
        "proj",
        chars,
        terms,
        &[],
        &BTreeMap::new(),
        std::slice::from_ref(ch),
    )
}

#[test]
fn rename_leaves_stale_rendering_with_repair_and_span() {
    // Same reading, two roster targets (the rename kept both forms in the
    // stored roster): the chapter source carries only the new surface, the
    // translation still uses the old target form.
    let new = ch("sena", "セナ", "เซนะใหม่", "Sena");
    let old = ch("sena_old", "セナエル", "เซนะเก่า", "Sena");
    let src = "セナは微笑んだ。";
    let tr = "<!-- honya:chunk 0 -->\nเซนะเก่าพูดว่า\n";
    let report = run(&[new, old], &[], &chapter(src, tr));
    assert_eq!(report.findings.len(), 1, "{report:?}");
    let f = &report.findings[0];
    assert_eq!(f.kind, FindingKind::StaleRendering);
    assert_eq!(f.found, "เซนะเก่า");
    assert_eq!(f.expected, "เซนะใหม่");
    assert_eq!(f.chunk, Some(0));
    assert_eq!(f.line, 2);
    assert_eq!(
        f.repair,
        Some(Repair {
            find: "เซนะเก่า".into(),
            replace: "เซนะใหม่".into(),
        })
    );
    assert_eq!(&tr[f.byte_start..f.byte_end], "เซนะเก่า");
}

#[test]
fn preferred_term_forbidden_form_is_found_and_repairable() {
    // The in-pipeline review does not enforce Preferred deviations; the
    // post-hoc scan flags the explicitly forbidden form with a repair.
    let t = term(
        "魔導書",
        "ตำราเวทมนตร์",
        TermPolicy::Preferred,
        &["หนังสือต้องห้าม"],
    );
    let report = run(&[], &[t], &chapter("魔導書を開いた。", "เขาเปิดหนังสือต้องห้าม"));
    assert_eq!(report.findings.len(), 1, "{report:?}");
    let f = &report.findings[0];
    assert_eq!(f.kind, FindingKind::ForbiddenRendering);
    assert_eq!(f.expected, "ตำราเวทมนตร์");
    assert!(f.repair.is_some());
}

#[test]
fn alias_form_rendered_with_canonical_name_is_flagged() {
    let mut c = ch("rin", "鈴", "ริน", "Rin");
    c.also_called = vec![AltName {
        jp: "鈴ちゃん".into(),
        translated_name: "รินจัง".into(),
        by: None,
    }];
    // Only the address form occurs in the source (鈴 only inside 鈴ちゃん),
    // but the translation uses the canonical name.
    let report = run(&[c], &[], &chapter("鈴ちゃんは来た。", "รินมาถึงแล้ว"));
    assert_eq!(report.findings.len(), 1, "{report:?}");
    let f = &report.findings[0];
    assert_eq!(f.kind, FindingKind::AliasInconsistent);
    assert_eq!(f.expected, "รินจัง");
    assert_eq!(
        f.repair,
        Some(Repair {
            find: "ริน".into(),
            replace: "รินจัง".into(),
        })
    );
}

#[test]
fn alias_form_correctly_rendered_is_clean() {
    let mut c = ch("rin", "鈴", "ริน", "Rin");
    c.also_called = vec![AltName {
        jp: "鈴ちゃん".into(),
        translated_name: "รินจัง".into(),
        by: None,
    }];
    let report = run(&[c], &[], &chapter("鈴ちゃんは来た。", "รินจังมาถึงแล้ว"));
    assert!(report.findings.is_empty(), "{report:?}");
}

#[test]
fn same_source_terms_with_divergent_targets_are_report_only() {
    let mut a = term("聖剣", "ดาบเทพ", TermPolicy::HardLocked, &[]);
    a.first_seen_chapter = Some(1);
    let mut b = term("聖剣", "ดาบแท้", TermPolicy::HardLocked, &[]);
    b.first_seen_chapter = Some(5);
    b.category = Some("other persona".into());
    let report = run(&[], &[a, b], &chapter("聖剣を抜いた。", "เขาชักดาบแท้ออกมา"));
    assert_eq!(report.findings.len(), 1, "{report:?}");
    let f = &report.findings[0];
    assert_eq!(f.kind, FindingKind::AmbiguousRendering);
    assert_eq!(f.expected, "ดาบเทพ"); // Erstbeleg (earliest first_seen) wins
    assert!(f.repair.is_none()); // persona split decides; no blind replace
}

#[test]
fn clean_chapter_has_no_findings() {
    let c = ch("sena", "セナ", "เซนะ", "Sena");
    let t = term(
        "魔導書",
        "ตำราเวทมนตร์",
        TermPolicy::HardLocked,
        &["หนังสือเก่า"],
    );
    let report = run(
        &[c],
        &[t],
        &chapter("セナは魔導書を開いた。", "เซนะเปิดตำราเวทมนตร์"),
    );
    assert!(report.findings.is_empty(), "{report:?}");
    assert!(report.render_markdown().contains("No drift found"));
}

#[test]
fn forbidden_form_without_source_term_is_not_flagged() {
    // The forbidden target string also legitimately renders other sources;
    // without the source term in this chapter there is no drift.
    let t = term(
        "魔導書",
        "ตำราเวทมนตร์",
        TermPolicy::HardLocked,
        &["หนังสือเก่า"],
    );
    let report = run(&[], &[t], &chapter("別の本を開いた。", "เปิดหนังสือเก่าเล่มอื่น"));
    assert!(report.findings.is_empty(), "{report:?}");
}

#[test]
fn ascii_needle_respects_word_boundary() {
    // `Ann` must not match inside `Anna`, but a standalone `Ann` is drift.
    let inside = run(
        &[],
        &[term("魔導書", "Book", TermPolicy::Preferred, &["Ann"])],
        &chapter("魔導書を開いた。", "Anna opened it"),
    );
    assert!(inside.findings.is_empty(), "{inside:?}");
    let standalone = run(
        &[],
        &[term("魔導書", "Book", TermPolicy::Preferred, &["Ann"])],
        &chapter("魔導書を開いた。", "Ann opened it"),
    );
    assert_eq!(standalone.findings.len(), 1, "{standalone:?}");
}

fn temp_project(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let root =
        std::env::temp_dir().join(format!("shoya-scan-{tag}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(root.join("Vol_01/raw")).unwrap();
    std::fs::create_dir_all(root.join("Vol_01/translated")).unwrap();
    std::fs::write(root.join("PROJECT.md"), "# Fixture\n").unwrap();
    root
}

#[test]
fn integration_scan_dry_run_then_apply() {
    let root = temp_project("apply");
    let ws = Workspace::new(root.clone(), 1);

    let mut c = ch("rin", "鈴", "ริน", "Rin");
    c.also_called = vec![AltName {
        jp: "鈴ちゃん".into(),
        translated_name: "รินจัง".into(),
        by: None,
    }];
    characters::upsert(&ws, c).unwrap();
    glossary::upsert(
        &ws,
        term(
            "魔導書",
            "ตำราเวทมนตร์",
            TermPolicy::HardLocked,
            &["หนังสือเก่า"],
        ),
    )
    .unwrap();

    translation::write_raw(&ws, 1, "鈴ちゃんは魔導書を開いた。\n").unwrap();
    data_block::atomic_write(&ws.translated(1), "<!-- honya:chunk 0 -->\nรินเปิดหนังสือเก่า\n").unwrap();

    let report = scan_project(&root, None).unwrap();
    assert_eq!(report.chapters_scanned, 1);
    assert_eq!(report.findings.len(), 2, "{report:?}");
    assert!(report.findings.iter().all(|f| f.repair.is_some()));

    // Dry-run: plans both groups, touches nothing.
    let before = std::fs::read_to_string(ws.translated(1)).unwrap();
    let plan = apply_repairs(&root, &report, true).unwrap();
    assert_eq!(plan.would_change(), 2, "{plan:?}");
    assert_eq!(std::fs::read_to_string(ws.translated(1)).unwrap(), before);
    assert!(!root.join("consistency-fixes.jsonl").exists());

    // Apply: both groups written, archived, and logged.
    let applied = apply_repairs(&root, &report, false).unwrap();
    assert_eq!(applied.changed(), 2, "{applied:?}");
    let after = std::fs::read_to_string(ws.translated(1)).unwrap();
    assert!(after.contains("รินจังเปิดตำราเวทมนตร์"), "{after}");
    let log = std::fs::read_to_string(root.join("consistency-fixes.jsonl")).unwrap();
    assert_eq!(log.lines().count(), 2, "{log}");
    let rerun_dir = ws.reruns_dir(1);
    assert_eq!(
        std::fs::read_dir(&rerun_dir).unwrap().count(),
        1,
        "chapter archived exactly once before apply"
    );

    // Rescan is clean.
    let rescan = scan_project(&root, None).unwrap();
    assert!(rescan.findings.is_empty(), "{rescan:?}");

    // Report files round-trip as JSON + Markdown.
    let json_path = root.join("r.json");
    let md_path = root.join("r.md");
    super::project::write_report(&root, &report, &json_path, &md_path).unwrap();
    let parsed: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(json_path).unwrap()).unwrap();
    assert_eq!(parsed["findings"].as_array().unwrap().len(), 2);
    assert!(
        std::fs::read_to_string(md_path)
            .unwrap()
            .contains("forbidden_rendering")
    );

    std::fs::remove_dir_all(&root).ok();
}
