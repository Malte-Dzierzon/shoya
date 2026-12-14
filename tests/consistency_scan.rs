//! Integration test on a sample project built on disk: roster/glossary are
//! written through the real store APIs, chapters land in Vol_01 layout, and
//! the scan + bounded retro-fix run against the public library surface.

use std::path::PathBuf;

use shoya::consistency_scan::{apply_repairs, scan_project};
use shoya::model::{Character, GlossaryTerm, TermPolicy};
use shoya::workspace::{Workspace, characters, glossary};

fn temp_project(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("shoya_consistency_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn seed_project(root: &std::path::Path) {
    let ws = Workspace::new(root.to_path_buf(), 1);
    characters::upsert(
        &ws,
        Character {
            id: "akari".to_string(),
            jp_name: "朱夏".to_string(),
            translated_name: "Akari".to_string(),
            first_seen_chapter: Some(1),
            ..Default::default()
        },
    )
    .unwrap();
    glossary::upsert(
        &ws,
        GlossaryTerm {
            jp_term: "夜警".to_string(),
            translated_term: "Nachttier".to_string(),
            policy: Some(TermPolicy::Preferred),
            forbidden_translations: vec!["Nachtwache".to_string()],
            ..Default::default()
        },
    )
    .unwrap();

    std::fs::create_dir_all(ws.vol_dir.join("raw")).unwrap();
    std::fs::create_dir_all(ws.vol_dir.join("translated")).unwrap();
    // Chapter 1: drift (old glossary rendering). Chapter 2: clean.
    std::fs::write(ws.raw(1), "朱夏と夜警が来た。\n").unwrap();
    std::fs::write(
        ws.translated(1),
        "<!-- honya:chunk 0 -->\nAkari sah die Nachtwache.\n",
    )
    .unwrap();
    std::fs::write(ws.raw(2), "朱夏が来た。\n").unwrap();
    std::fs::write(ws.translated(2), "<!-- honya:chunk 0 -->\nAkari kam an.\n").unwrap();
}

#[test]
fn scan_finds_drift_in_sample_project_and_repair_is_bounded() {
    let root = temp_project("sample");
    seed_project(&root);

    let report = scan_project(&root, None);
    assert_eq!(report.chapters_scanned, 2, "report: {report:?}");
    assert_eq!(report.findings.len(), 1, "findings: {:?}", report.findings);
    let f = &report.findings[0];
    assert_eq!(f.chapter, 1);
    assert_eq!(f.chunk, Some(0));
    assert_eq!(f.found, "Nachtwache");
    assert_eq!(f.expected.as_deref(), Some("Nachttier"));

    // JSON report is machine-readable with the finding location.
    let json: serde_json::Value = serde_json::from_str(&report.to_json()).unwrap();
    assert_eq!(json["findings"][0]["chapter"], 1);
    assert!(report.to_markdown().contains("forbidden_rendering"));

    // Dry-run: no file changes, no log.
    let dry = apply_repairs(&root, &report, true).unwrap();
    assert!(dry.dry_run);
    assert_eq!(dry.jobs.len(), 1);
    let ws = Workspace::new(root.clone(), 1);
    let before = std::fs::read_to_string(ws.translated(1)).unwrap();
    assert!(
        before.contains("Nachtwache"),
        "dry-run must not write: {before}"
    );
    assert!(!root.join("consistency-repairs.jsonl").exists());

    // Apply: only chapter 1 changes, atomically, and the batch is logged.
    let applied = apply_repairs(&root, &report, false).unwrap();
    assert_eq!(applied.applied, 1);
    let after = std::fs::read_to_string(ws.translated(1)).unwrap();
    assert!(after.contains("Nachttier"), "after: {after}");
    assert!(!after.contains("Nachtwache"), "after: {after}");
    let clean = std::fs::read_to_string(ws.translated(2)).unwrap();
    assert!(
        clean.contains("Akari kam an."),
        "clean chapter untouched: {clean}"
    );

    let log = std::fs::read_to_string(root.join("consistency-repairs.jsonl")).unwrap();
    let logged: serde_json::Value = serde_json::from_str(log.trim()).unwrap();
    assert_eq!(logged["find"], "Nachtwache");
    assert_eq!(logged["replace"], "Nachttier");
    assert_eq!(logged["chapter"], 1);

    // Re-scan after the retro-fix is clean.
    let rescan = scan_project(&root, None);
    assert!(rescan.findings.is_empty(), "rescan: {:?}", rescan.findings);

    let _ = std::fs::remove_dir_all(&root);
}
