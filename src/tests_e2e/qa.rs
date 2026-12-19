use super::*;

/// Vol backlog entries surface in the QA inbox as failed chapters with their
/// durable reason, even when the chapter status no longer says Failed.
#[tokio::test]
async fn vol_backlog_surfaces_failed_chapters_with_reason() {
    use crate::app::qa::{self, QaKind};
    use crate::model::{Project, Volume};
    use crate::workspace::Workspace;

    let dir = std::env::temp_dir().join(format!("shoya_backlog_e2e_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ws = Workspace::new(dir.clone(), 1);
    crate::workspace::backlog::append(&ws, 5, "mock blew up").unwrap();

    let project = Project {
        id: "novel".to_string(),
        dir: dir.clone(),
        title: "Novel".to_string(),
        translated_title: String::new(),
        target_language: TargetLanguage::German,
        source_language: crate::model::SourceLanguage::Auto,
        domain: crate::model::DomainProfile::Literary,
        created: None,
        touched: None,
        volumes: vec![Volume {
            number: 1,
            dir: dir.join("Vol_01"),
            label: None,
            chapters: vec![],
        }],
        models: None,
    };
    let active = ActiveProject {
        project,
        workspace: Workspace::new(dir.clone(), 1),
        clients: None,
        models: ModelSet::default(),
        vol: 1,
    };
    let report = qa::collect(&active);
    assert_eq!(report.failed, 1);
    let found = report
        .issues
        .iter()
        .find(|i| matches!(i.kind, QaKind::ChapterFailed) && i.chapter == Some(5))
        .expect("backlog chapter surfaced");
    assert!(
        found.detail.contains("mock blew up"),
        "reason: {:?}",
        found.detail
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The QA inbox gathers the active volume's flagged issues from disk — a
/// review-needed chunk (with the reviewer's reason) and a failed chapter — and
/// Enter on a finding closes the overlay and jumps to that chapter in the Reader.
#[tokio::test]
async fn qa_overlay_gathers_and_navigates() {
    use crate::app::qa::{self, QaKind};
    use crate::model::{Chapter, ChapterKind, ChapterStatus, Project, UsageStats, Volume};
    use crate::workspace::Workspace;

    let dir = std::env::temp_dir().join(format!("shoya_qa_nav_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ws = Workspace::new(dir.clone(), 1);

    // Flag chunk 5 (index 4) of chapter 3 as review-needed on disk, with a reason.
    crate::workspace::translation::append_chunk_needs_review(
        &ws,
        3,
        4,
        "คำแปลที่ยังไม่ผ่านการตรวจ",
        3,
        crate::model::TargetLanguage::Thai,
    )
    .await
    .unwrap();

    let chapter = |n: u32, status: ChapterStatus| Chapter {
        number: n,
        title: format!("第{n}章"),
        kind: ChapterKind::Prose,
        status,
        source_segments: 1,
        total_chunks: 0,
        committed_chunks: 0,
        skipped_chunks: 0,
        last_run: None,
        usage: UsageStats::default(),
        spine_hrefs: Vec::new(),
    };
    let project = Project {
        id: "novel".to_string(),
        dir: dir.clone(),
        title: "Novel".to_string(),
        translated_title: String::new(),
        target_language: TargetLanguage::Thai,
        source_language: crate::model::SourceLanguage::Auto,
        domain: crate::model::DomainProfile::Literary,
        created: None,
        touched: None,
        volumes: vec![Volume {
            number: 1,
            dir: dir.join("Vol_01"),
            label: None,
            chapters: vec![
                chapter(3, ChapterStatus::NeedsReview),
                chapter(7, ChapterStatus::Failed),
            ],
        }],
        models: None,
    };
    let active = ActiveProject {
        project,
        workspace: Workspace::new(dir.clone(), 1),
        clients: Some(crate::llm::ClientSet::single(
            Arc::new(crate::llm::mock::MockClient::default())
                as Arc<dyn crate::llm::client::LlmClient>,
        )),
        models: ModelSet::default(),
        vol: 1,
    };

    // collect() surfaces the review chunk (with reason) and the failed chapter.
    let report = qa::collect(&active);
    assert_eq!(report.review, 1, "one NeedsReview chapter counted");
    assert_eq!(report.failed, 1, "one failed chapter counted");
    let review = report
        .issues
        .iter()
        .find(|i| matches!(i.kind, QaKind::ReviewChunk { chunk: 4 }))
        .expect("review-needed chunk surfaced");
    assert_eq!(review.chapter, Some(3));
    // The reviewer reason travels with the run event, never in the file, so
    // the QA scan must not resurface it here.
    assert!(
        !review.detail.contains("meaning drift"),
        "reviewer reason stays out of the file: {:?}",
        review.detail
    );
    assert!(
        report
            .issues
            .iter()
            .any(|i| matches!(i.kind, QaKind::ChapterFailed) && i.chapter == Some(7)),
        "failed chapter surfaced as a finding"
    );
    // Sorted by chapter → the first finding belongs to chapter 3.
    assert_eq!(report.issues.first().and_then(|i| i.chapter), Some(3));

    // Enter on the first finding closes the overlay and jumps to its chapter.
    let mut app = fresh_app();
    app.active = Some(active);
    app.screen = Screen::Project;
    app.overlay = Overlay::qa("Novel · Vol.01".to_string(), report);
    app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::empty()));
    assert!(
        matches!(app.overlay, Overlay::None),
        "QA overlay closes on Enter"
    );
    assert_eq!(
        app.screen,
        Screen::Reader,
        "Enter on a finding jumps to the Reader"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// `collect()` reads continuity notes from VOLUME.md (skipping info, keeping
/// warning/conflict, case-insensitively), and the overlay handles edge keys:
/// Enter on an unanchored note is a no-op, and j/k clamp at the list ends.
#[test]
fn qa_collect_continuity_and_key_edges() {
    use crate::app::qa::{self, QaKind, Severity};
    use crate::model::{
        Chapter, ChapterKind, ChapterStatus, ContinuityNote, Project, UsageStats, Volume,
    };
    use crate::workspace::Workspace;

    let dir = std::env::temp_dir().join(format!("shoya_qa_cont_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("Vol_01")).unwrap();
    let ws = Workspace::new(dir.clone(), 1);

    let note = |chapter: Option<u32>, severity: &str, text: &str| ContinuityNote {
        chapter,
        severity: severity.to_string(),
        kind: None,
        note: text.to_string(),
    };
    // Warning + conflict are QA issues; info is not; severity match is case-insensitive.
    crate::workspace::volume::add_note(&ws, note(Some(3), "warning", "glossary drift")).unwrap();
    crate::workspace::volume::add_note(&ws, note(Some(3), "conflict", "name romanization"))
        .unwrap();
    crate::workspace::volume::add_note(&ws, note(Some(3), "info", "trivial aside")).unwrap();
    crate::workspace::volume::add_note(&ws, note(None, "Warning", "timeline ambiguity")).unwrap();

    let chapter = Chapter {
        number: 3,
        title: "第三章".to_string(),
        kind: ChapterKind::Prose,
        status: ChapterStatus::Done,
        source_segments: 1,
        total_chunks: 0,
        committed_chunks: 0,
        skipped_chunks: 0,
        last_run: None,
        usage: UsageStats::default(),
        spine_hrefs: Vec::new(),
    };
    let active = ActiveProject {
        project: Project {
            id: "novel".to_string(),
            dir: dir.clone(),
            title: "Novel".to_string(),
            translated_title: String::new(),
            target_language: TargetLanguage::Thai,
            source_language: crate::model::SourceLanguage::Auto,
            domain: crate::model::DomainProfile::Literary,
            created: None,
            touched: None,
            volumes: vec![Volume {
                number: 1,
                dir: dir.join("Vol_01"),
                label: None,
                chapters: vec![chapter],
            }],
            models: None,
        },
        workspace: Workspace::new(dir.clone(), 1),
        clients: Some(crate::llm::ClientSet::single(
            Arc::new(crate::llm::mock::MockClient::default())
                as Arc<dyn crate::llm::client::LlmClient>,
        )),
        models: ModelSet::default(),
        vol: 1,
    };

    let report = qa::collect(&active);
    // Info note dropped; warning + conflict (anchored) + warning (unanchored) kept.
    assert_eq!(
        report.issues.len(),
        3,
        "info note skipped: {:?}",
        report.issues
    );
    assert_eq!(report.done, 1);
    assert_eq!(report.review, 0);
    assert!(
        report.issues.iter().any(|i| i.chapter == Some(3)
            && matches!(
                i.kind,
                QaKind::Continuity {
                    severity: Severity::Conflict
                }
            )),
        "conflict note surfaced"
    );
    // The anchored notes resolve their chapter title; the unanchored note has none.
    assert!(
        report
            .issues
            .iter()
            .any(|i| i.chapter == Some(3) && i.title == "第三章"),
        "anchored note carries the chapter title"
    );
    let unanchored = report
        .issues
        .iter()
        .find(|i| i.chapter.is_none())
        .expect("unanchored warning surfaced (case-insensitive)");
    assert!(matches!(
        unanchored.kind,
        QaKind::Continuity {
            severity: Severity::Warning
        }
    ));
    // Chapter-sorted: the unanchored (None → u32::MAX) note sorts last.
    assert!(report.issues.last().unwrap().chapter.is_none());

    // Drive the overlay through the real router. Selecting the last (unanchored)
    // finding and pressing Enter is a no-op: the overlay stays open, no jump.
    let n = report.issues.len();
    let mut app = fresh_app();
    app.active = Some(active);
    app.screen = Screen::Project;
    app.overlay = Overlay::qa("Novel · Vol.01".to_string(), report);

    let sel = |app: &App| match &app.overlay {
        Overlay::Qa(st) => st.sel,
        _ => usize::MAX,
    };
    // j past the end clamps at n-1.
    for _ in 0..(n + 2) {
        app.on_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::empty()));
    }
    assert_eq!(sel(&app), n - 1, "j clamps at the last finding");

    app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::empty()));
    assert!(
        matches!(app.overlay, Overlay::Qa(_)),
        "Enter on an unanchored note keeps the overlay open"
    );
    assert_eq!(
        app.screen,
        Screen::Project,
        "Enter on an unanchored note does not navigate"
    );

    // k past the top clamps at 0.
    for _ in 0..(n + 2) {
        app.on_key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::empty()));
    }
    assert_eq!(sel(&app), 0, "k clamps at the first finding");

    // An empty report tolerates j/k/Enter without panicking.
    let mut empty = fresh_app();
    empty.overlay = Overlay::qa("Novel · Vol.01".to_string(), qa::QaReport::default());
    for code in [KeyCode::Char('j'), KeyCode::Char('k'), KeyCode::Enter] {
        empty.on_key(KeyEvent::new(code, KeyModifiers::empty()));
    }
    assert!(matches!(empty.overlay, Overlay::Qa(_)));

    let _ = std::fs::remove_dir_all(&dir);
}
