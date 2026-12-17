use super::*;

#[test]
fn refine_tab_gated_without_project() {
    // No project open: the Refine tab is reachable but does not capture. `q`
    // is not a quit shortcut; Ctrl-C is the only quit key.
    let mut app = fresh_app();
    app.on_key(KeyEvent::new(KeyCode::Char('6'), KeyModifiers::empty()));
    assert_eq!(app.screen, Screen::Refine);
    app.on_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::empty()));
    assert!(app.running, "q must not quit");
    app.on_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
    assert!(app.running, "first Ctrl-C only arms quit");
    app.on_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
    assert!(!app.running, "second Ctrl-C quits");
}

#[test]
fn refine_tab_captures_then_releases_on_esc() {
    let mut app = refine_app_with_project("refine_capture");
    app.on_key(KeyEvent::new(KeyCode::Char('6'), KeyModifiers::empty()));
    assert_eq!(app.screen, Screen::Refine);

    app.on_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::empty()));
    assert!(app.running, "q must be swallowed by the focused chat input");

    app.on_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::empty()));
    app.on_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::empty()));
    assert!(app.running, "q must not quit once the input is unfocused");
    let _ = std::fs::remove_dir_all(app.active.as_ref().unwrap().project.dir.clone());
}

#[test]
fn refine_ctrl_c_interrupts_in_flight_turn_before_quit() {
    let mut app = refine_app_with_project("refine_ctrl_c_cancel");
    app.on_key(KeyEvent::new(KeyCode::Char('6'), KeyModifiers::empty()));
    assert_eq!(app.screen, Screen::Refine);
    app.refine.begin_turn();

    app.on_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));

    assert!(app.running, "Ctrl-C interrupts Refine before app quit");
    assert!(!app.refine.is_in_flight(), "Refine turn is canceled");
    let _ = std::fs::remove_dir_all(app.active.as_ref().unwrap().project.dir.clone());
}

#[tokio::test]
async fn refine_submit_pushes_user_turn() {
    use crate::app::refine::TurnRole;
    // tokio runtime: submitting spawns the background agent task.
    let mut app = refine_app_with_project("refine_submit");
    app.on_key(KeyEvent::new(KeyCode::Char('6'), KeyModifiers::empty()));
    for ch in "hello".chars() {
        app.on_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::empty()));
    }
    app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::empty()));
    assert_eq!(app.refine.blocks.len(), 1);
    assert_eq!(app.refine.blocks[0].role(), TurnRole::User);
    assert_eq!(app.refine.blocks[0].body, "hello");
    let _ = std::fs::remove_dir_all(app.active.as_ref().unwrap().project.dir.clone());
}

#[test]
fn refine_stream_events_fold_into_transcript() {
    use crate::app::refine::TurnRole;
    use crate::model::AppEvent;
    let mut app = fresh_app();

    app.on_app_event(AppEvent::RefineDelta {
        delta: "Hel".to_string(),
    });
    app.on_app_event(AppEvent::RefineDelta {
        delta: "lo".to_string(),
    });
    assert_eq!(app.refine.blocks.len(), 1);
    assert_eq!(app.refine.blocks[0].role(), TurnRole::Assistant);
    assert_eq!(app.refine.blocks[0].body, "Hello");
    assert!(app.refine.blocks[0].streaming);

    app.on_app_event(AppEvent::RefineMessageDone);
    assert!(!app.refine.blocks[0].streaming);

    app.on_app_event(AppEvent::RefineToolInvoked {
        id: "c1".to_string(),
        tool: "upsert_character".to_string(),
        summary: "Yuu".to_string(),
        args: r#"{"name":"Yuu"}"#.to_string(),
    });
    let last = app.refine.blocks.last().unwrap();
    assert_eq!(last.role(), TurnRole::Tool);
    assert_eq!(last.tool_call(), Some("c1"));
}

#[test]
fn refine_slash_clear_resets_conversation() {
    use crate::model::AppEvent;
    let mut app = refine_app_with_project("refine_clear");
    app.on_key(KeyEvent::new(KeyCode::Char('6'), KeyModifiers::empty()));
    app.on_app_event(AppEvent::RefineDelta {
        delta: "draft".to_string(),
    });
    assert_eq!(app.refine.blocks.len(), 1);

    // First Enter accepts the slash popup; second submits `/clear`.
    for ch in "/clear".chars() {
        app.on_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::empty()));
    }
    app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::empty()));
    app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::empty()));
    assert!(
        app.refine.blocks.is_empty(),
        "/clear empties the transcript"
    );
    let _ = std::fs::remove_dir_all(app.active.as_ref().unwrap().project.dir.clone());
}

#[test]
fn refine_renders_at_several_widths() {
    // No project: the Refine tab shows the "open a project" placeholder and does
    // not capture input.
    let mut app = fresh_app();
    app.screen = Screen::Refine;
    assert!(
        !app.refine.is_capturing() || app.active.is_none(),
        "Refine must not capture without a project"
    );
    for w in [24u16, 40, 80, 132] {
        let mut term = Terminal::new(TestBackend::new(w, 24)).unwrap();
        term.draw(|f| app.render(f)).unwrap();
    }

    // With a project: the chat UI renders and captures input.
    let mut app = refine_app_with_project("refine_widths");
    app.screen = Screen::Refine;
    for ch in "@v1/c1 tighten this".chars() {
        app.on_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::empty()));
    }
    for w in [24u16, 40, 80, 132] {
        let mut term = Terminal::new(TestBackend::new(w, 24)).unwrap();
        term.draw(|f| app.render(f)).unwrap();
    }
    let _ = std::fs::remove_dir_all(app.active.as_ref().unwrap().project.dir.clone());
}

#[test]
fn refine_renders_plan_and_reasoning_without_panic() {
    use crate::model::{AppEvent, PlanStep, PlanStepStatus};
    let mut app = refine_app_with_project("refine_plan");
    app.screen = Screen::Refine;

    app.on_app_event(AppEvent::RefinePlanUpdated {
        steps: vec![
            PlanStep {
                step: "read v1/c1".to_string(),
                status: PlanStepStatus::Completed,
            },
            PlanStep {
                step: "tighten the dialogue".to_string(),
                status: PlanStepStatus::InProgress,
            },
            PlanStep {
                step: "update the glossary".to_string(),
                status: PlanStepStatus::Pending,
            },
        ],
    });
    app.on_app_event(AppEvent::RefineReasoning {
        delta: "the term ดาบ is inconsistent across chunks".to_string(),
    });
    app.on_app_event(AppEvent::RefineDelta {
        delta: "Fixed the term in two places.".to_string(),
    });
    app.on_app_event(AppEvent::RefineMessageDone);

    for w in [24u16, 40, 80, 132] {
        let mut term = Terminal::new(TestBackend::new(w, 24)).unwrap();
        term.draw(|f| app.render(f)).unwrap();
    }
    let _ = std::fs::remove_dir_all(app.active.as_ref().unwrap().project.dir.clone());
}

/// Build an `App` with a minimal one-volume, one-chapter active project in a temp dir.
fn refine_app_with_project(tag: &str) -> App {
    use crate::model::{Chapter, ChapterKind, ChapterStatus, Project, UsageStats, Volume};
    use crate::workspace::Workspace;

    let dir = std::env::temp_dir().join(format!("shoya_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ws = Workspace::new(dir.clone(), 1);
    let chapter = Chapter {
        number: 1,
        title: "ch1".to_string(),
        kind: ChapterKind::Prose,
        status: ChapterStatus::Pending,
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
            literary_profile: true,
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
        workspace: ws,
        clients: Some(crate::llm::ClientSet::single(
            Arc::new(crate::llm::mock::MockClient::default())
                as Arc<dyn crate::llm::client::LlmClient>,
        )),
        models: ModelSet::default(),
        vol: 1,
    };
    let mut app = fresh_app();
    app.active = Some(active);
    app
}

#[test]
fn refine_undo_restores_prior_chapter_text() {
    use crate::model::{
        AppEvent, Chapter, ChapterKind, ChapterStatus, Project, UsageStats, Volume,
    };
    use crate::workspace::Workspace;

    let dir = std::env::temp_dir().join(format!("shoya_refine_undo_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ws = Workspace::new(dir.clone(), 1);
    std::fs::create_dir_all(ws.translated(1).parent().unwrap()).unwrap();

    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        crate::workspace::translation::append_chunk(&ws, 1, 0, "ข้อความเดิม")
            .await
            .unwrap();
    });
    let (etx, _erx) = tokio::sync::mpsc::unbounded_channel();
    let etx = EventTx(etx);
    rt.block_on(async {
        let r = crate::agents::refine::dispatch_refine_tool(
            &dir,
            1,
            &etx,
            "replace_chapter_text",
            r#"{"ch":1,"new_text":"ข้อความใหม่"}"#,
        )
        .await;
        assert!(r.ok, "{}", r.message);
    });

    let chapter = Chapter {
        number: 1,
        title: "ch1".to_string(),
        kind: ChapterKind::Prose,
        status: ChapterStatus::Done,
        source_segments: 1,
        total_chunks: 1,
        committed_chunks: 1,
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
            literary_profile: true,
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
        workspace: ws.clone(),
        clients: Some(crate::llm::ClientSet::single(
            Arc::new(crate::llm::mock::MockClient::default())
                as Arc<dyn crate::llm::client::LlmClient>,
        )),
        models: ModelSet::default(),
        vol: 1,
    };

    let mut app = fresh_app();
    app.active = Some(active);
    app.screen = Screen::Refine;
    app.on_app_event(AppEvent::RefineChapterEdited { vol: 1, ch: 1 });

    for ch in "/undo".chars() {
        app.on_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::empty()));
    }
    app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::empty())); // accept popup
    app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::empty())); // submit /undo

    let now = std::fs::read_to_string(ws.translated(1)).unwrap();
    assert!(
        now.contains("ข้อความเดิม"),
        "undo restored the prior text: {now}"
    );
    assert!(!now.contains("ข้อความใหม่"), "the edit was rolled back");

    let _ = std::fs::remove_dir_all(&dir);
}
