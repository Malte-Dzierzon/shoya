use super::*;

/// A checkpoint left behind by an interrupted run raises the recovery overlay at
/// startup, and `d` discards it (clearing the on-disk file). Drives the real key
/// router so the modal's discard-key wiring is exercised end to end.
#[test]
fn recovery_prompt_appears_and_discards() {
    use crate::workspace::session::{self, SessionCheckpoint};

    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let tmp = std::env::temp_dir().join(format!("shoya_recover_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let sessions_dir = tmp.join("sessions");
    unsafe {
        std::env::set_var("HONYA_SESSION_DIR", &sessions_dir);
        std::env::remove_var("HONYA_SESSION_FILE");
    }
    assert_eq!(
        session::dir(),
        sessions_dir,
        "recovery dir must be redirected into the throwaway dir"
    );

    let project_dir = tmp.join("re-zero");
    crate::workspace::scaffold::create_project(&project_dir, "Re:Zero", &ModelSet::default(), 1)
        .expect("scaffold project");

    let cp = SessionCheckpoint::new(
        project_dir.clone(),
        "re-zero".to_string(),
        "Re:Zero".to_string(),
        1,
        vec![1, 2],
    );
    session::save(&cp).expect("write checkpoint");

    let mut app = fresh_app();
    app.init_recovery_prompt();
    assert!(
        matches!(app.overlay, Overlay::Modal(_)),
        "an interrupted run raises the recovery modal at startup"
    );
    assert!(
        app.pending_recovery.is_some(),
        "the checkpoint is held pending the user's choice"
    );

    app.on_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::empty()));
    assert!(
        matches!(app.overlay, Overlay::None),
        "discard closes the modal"
    );
    assert!(
        app.pending_recovery.is_none(),
        "discard drops the pending checkpoint"
    );
    assert!(
        session::load_all().is_empty(),
        "discard removes the checkpoint file"
    );

    unsafe {
        std::env::remove_var("HONYA_SESSION_DIR");
        std::env::remove_var("HONYA_SESSION_FILE");
    }
    let _ = std::fs::remove_dir_all(&tmp);
}

/// `PipelineFinished` retires the recovery checkpoint — the invariant that the
/// file exists only while a run is genuinely in flight.
#[test]
fn pipeline_finished_clears_checkpoint() {
    use crate::model::AppEvent;
    use crate::workspace::session::{self, SessionCheckpoint};

    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let tmp = std::env::temp_dir().join(format!("shoya_recover_fin_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let sessions_dir = tmp.join("sessions");
    unsafe {
        std::env::set_var("HONYA_SESSION_DIR", &sessions_dir);
        std::env::remove_var("HONYA_SESSION_FILE");
    }
    assert_eq!(session::dir(), sessions_dir, "recovery dir redirected");

    let project_dir = tmp.join("proj");
    let cp = SessionCheckpoint::new(
        project_dir.clone(),
        "proj".to_string(),
        "Proj".to_string(),
        1,
        vec![1],
    );
    session::save(&cp).expect("write checkpoint");
    assert!(
        session::load_for(&project_dir).is_some(),
        "checkpoint present before finish"
    );

    let mut app = fresh_app();
    app.active_run = Some(cp.clone());
    app.pending_recovery = Some(cp);
    app.on_app_event(AppEvent::PipelineFinished {
        chapters_done: 1,
        chapters_failed: 0,
        chapters_need_review: 0,
        stopped: false,
        run: Default::default(),
    });

    assert!(
        session::load_for(&project_dir).is_none(),
        "a finished run clears the checkpoint file"
    );
    assert!(
        app.pending_recovery.is_none(),
        "a finished run drops the in-memory pending checkpoint"
    );

    unsafe {
        std::env::remove_var("HONYA_SESSION_DIR");
        std::env::remove_var("HONYA_SESSION_FILE");
    }
    let _ = std::fs::remove_dir_all(&tmp);
}

/// A checkpoint pointing at a project that no longer exists (no PROJECT.md) is
/// stale: `init_recovery_prompt` clears it quietly instead of prompting.
#[test]
fn stale_checkpoint_is_cleared_without_prompting() {
    use crate::workspace::session::{self, SessionCheckpoint};

    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let tmp = std::env::temp_dir().join(format!("shoya_recover_stale_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    unsafe {
        std::env::set_var("HONYA_SESSION_DIR", tmp.join("sessions"));
        std::env::remove_var("HONYA_SESSION_FILE");
    }

    // Points at a directory with no PROJECT.md → not resumable.
    let cp = SessionCheckpoint::new(
        tmp.join("ghost"),
        "ghost".to_string(),
        "Ghost".to_string(),
        1,
        vec![1],
    );
    session::save(&cp).unwrap();

    let mut app = fresh_app();
    app.init_recovery_prompt();
    assert!(
        matches!(app.overlay, Overlay::None),
        "a stale checkpoint must not raise the recovery prompt"
    );
    assert!(app.pending_recovery.is_none());
    assert!(
        session::load_all().is_empty(),
        "a stale checkpoint is cleared from disk"
    );

    unsafe {
        std::env::remove_var("HONYA_SESSION_DIR");
        std::env::remove_var("HONYA_SESSION_FILE");
    }
    let _ = std::fs::remove_dir_all(&tmp);
}

/// When every queued chapter is already finished on disk (the crash landed right
/// after the last commit), `init_recovery_prompt` clears the checkpoint instead of
/// nagging — there is nothing left to resume.
#[test]
fn all_done_checkpoint_is_cleared_without_prompting() {
    use crate::model::{
        Chapter, ChapterKind, ChapterStatus, Project, RunHistoryEntry, RunHistoryStatus, Volume,
    };
    use crate::workspace::Workspace;
    use crate::workspace::session::{self, SessionCheckpoint};

    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let tmp = std::env::temp_dir().join(format!("shoya_recover_done_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    unsafe {
        std::env::set_var("HONYA_SESSION_DIR", tmp.join("sessions"));
        std::env::remove_var("HONYA_SESSION_FILE");
    }

    // A real project on disk so the checkpoint is "resumable" (PROJECT.md exists).
    let project_dir = tmp.join("novel");
    crate::workspace::scaffold::create_project(&project_dir, "Novel", &ModelSet::default(), 1)
        .expect("scaffold project");

    let cp = SessionCheckpoint::new(
        project_dir.clone(),
        "novel".to_string(),
        "Novel".to_string(),
        1,
        vec![1, 2],
    );
    session::save(&cp).unwrap();
    let ws = Workspace::new(project_dir.clone(), 1);
    crate::workspace::volume::record_run_started(
        &ws,
        RunHistoryEntry::started(
            cp.run_id.clone(),
            cp.started_at,
            cp.chapters.clone(),
            cp.honya_version.clone(),
        ),
    )
    .unwrap();

    let mut app = fresh_app();
    // Inject the project with both queued chapters already Done so recovery_progress
    // computes done == total (fresh_app's CWD scan won't contain this temp project).
    let done_chapter = |n: u32| Chapter {
        number: n,
        title: format!("Chapter {n}"),
        kind: ChapterKind::Prose,
        status: ChapterStatus::Done,
        source_segments: 1,
        total_chunks: 1,
        committed_chunks: 1,
        skipped_chunks: 0,
        last_run: None,
        usage: Default::default(),
        spine_hrefs: Vec::new(),
    };
    app.projects.push(Project {
        id: "novel".to_string(),
        dir: project_dir.clone(),
        title: "Novel".to_string(),
        translated_title: String::new(),
        target_language: TargetLanguage::Thai,
        source_language: crate::model::SourceLanguage::Auto,
        domain: crate::model::DomainProfile::Literary,
        created: None,
        touched: None,
        volumes: vec![Volume {
            number: 1,
            dir: project_dir.join("Vol_01"),
            label: None,
            chapters: vec![done_chapter(1), done_chapter(2)],
        }],
        models: None,
    });

    app.init_recovery_prompt();
    assert!(
        matches!(app.overlay, Overlay::None),
        "an already-finished run must not raise the recovery prompt"
    );
    assert!(app.pending_recovery.is_none());
    assert!(
        session::load_all().is_empty(),
        "an already-finished run's checkpoint is cleared"
    );
    let history = crate::workspace::volume::load(&ws).run_history;
    assert_eq!(
        history[0].status,
        RunHistoryStatus::Completed,
        "an already-finished recovery closes the run-history row"
    );

    unsafe {
        std::env::remove_var("HONYA_SESSION_DIR");
        std::env::remove_var("HONYA_SESSION_FILE");
    }
    let _ = std::fs::remove_dir_all(&tmp);
}

/// Recovery re-scans PROJECT.md instead of borrowing the current preference:
/// stored project languages survive upgrades, while projects from the Thai-only
/// format (no language field) continue as Thai.
#[test]
fn resume_uses_the_projects_language_not_the_current_preference() {
    use crate::workspace::session::{self, SessionCheckpoint};

    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // The recovery Enter key kicks off a translation run via tokio::spawn;
    // production always runs inside the TUI runtime, so enter one here.
    let _rt = tokio::runtime::Runtime::new().unwrap();
    let _rt_guard = _rt.enter();
    let tmp = std::env::temp_dir().join(format!("shoya_recover_language_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    unsafe {
        std::env::set_var("HONYA_SESSION_DIR", tmp.join("sessions"));
        std::env::remove_var("HONYA_SESSION_FILE");
    }

    let english_dir = tmp.join("english-project");
    crate::workspace::scaffold::create_project_for_language(
        &english_dir,
        "English Project",
        &ModelSet::default(),
        1,
        TargetLanguage::English,
    )
    .unwrap();
    session::save(&SessionCheckpoint::new(
        english_dir,
        "english-project".to_string(),
        "English Project".to_string(),
        1,
        vec![1],
    ))
    .unwrap();

    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = App::new(
        EventTx(tx),
        AppConfig {
            preferred_language: TargetLanguage::Thai,
            ..AppConfig::default()
        },
    );
    app.init_recovery_prompt();
    app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::empty()));
    assert_eq!(
        app.active.as_ref().unwrap().project.target_language,
        TargetLanguage::English
    );

    let legacy_dir = tmp.join("legacy-project");
    crate::workspace::scaffold::create_project(
        &legacy_dir,
        "Legacy Project",
        &ModelSet::default(),
        1,
    )
    .unwrap();
    let project_md = legacy_dir.join("PROJECT.md");
    let body = crate::workspace::io::data_block::read_body(&project_md);
    let mut data: serde_json::Value =
        crate::workspace::io::data_block::read_data_block(&project_md);
    data.as_object_mut().unwrap().remove("target_language");
    crate::workspace::io::data_block::write_with_data(&project_md, &body, &data).unwrap();
    session::save(&SessionCheckpoint::new(
        legacy_dir,
        "legacy-project".to_string(),
        "Legacy Project".to_string(),
        1,
        vec![1],
    ))
    .unwrap();

    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = App::new(
        EventTx(tx),
        AppConfig {
            preferred_language: TargetLanguage::English,
            ..AppConfig::default()
        },
    );
    app.init_recovery_prompt();
    app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::empty()));
    assert_eq!(
        app.active.as_ref().unwrap().project.target_language,
        TargetLanguage::Thai
    );

    unsafe {
        std::env::remove_var("HONYA_SESSION_DIR");
        std::env::remove_var("HONYA_SESSION_FILE");
    }
    let _ = std::fs::remove_dir_all(&tmp);
}

/// A checkpoint whose owner PID is still alive (another shoya window) must not
/// raise the resume modal — it is recorded in `foreign_runs` and opening that
/// project is refused.
#[test]
fn live_foreign_run_suppresses_resume_and_blocks_open() {
    use crate::workspace::session::{self, SessionCheckpoint, with_live_elsewhere_override};

    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let tmp = std::env::temp_dir().join(format!("shoya_recover_live_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    unsafe {
        std::env::set_var("HONYA_SESSION_DIR", tmp.join("sessions"));
        std::env::remove_var("HONYA_SESSION_FILE");
    }

    let project_dir = tmp.join("re-zero");
    crate::workspace::scaffold::create_project(&project_dir, "Re:Zero", &ModelSet::default(), 1)
        .expect("scaffold project");

    // Checkpoint path may differ from the shelf scan path by a symlink alias
    // (macOS `/var` → `/private/var`). Force that mismatch on Unix so the
    // open-guard cannot rely on string equality alone.
    #[cfg(unix)]
    let checkpoint_project_dir = {
        let alias_root = tmp.join("shelf_alias");
        std::os::unix::fs::symlink(&tmp, &alias_root).expect("symlink shelf alias");
        alias_root.join("re-zero")
    };
    #[cfg(not(unix))]
    let checkpoint_project_dir = project_dir.clone();

    let mut cp = SessionCheckpoint::new(
        checkpoint_project_dir,
        "re-zero".to_string(),
        "Re:Zero".to_string(),
        1,
        vec![1, 2],
    );
    // Pretend another process owns the run.
    cp.pid = std::process::id().wrapping_add(424_242).max(1);
    session::save(&cp).expect("write checkpoint");

    let prev_cwd = std::env::current_dir().ok();
    std::env::set_current_dir(&tmp).expect("chdir into shelf root");

    with_live_elsewhere_override(Some(true), || {
        let mut app = fresh_app();
        app.init_recovery_prompt();
        assert!(
            matches!(app.overlay, Overlay::None),
            "a live foreign run must not raise the resume modal"
        );
        assert!(
            app.pending_recovery.is_none(),
            "pending_recovery stays empty for a live foreign run"
        );
        assert!(
            !app.foreign_runs.is_empty(),
            "foreign_runs holds the live checkpoint"
        );
        assert!(
            !session::load_all().is_empty(),
            "live foreign checkpoint file is left intact"
        );

        // Shelf Enter → OpenProject for the busy project.
        app.screen = Screen::Shelf;
        app.shelf.select_first();
        app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::empty()));
        assert!(
            app.active.is_none(),
            "cannot open a project owned by another live shoya"
        );
        assert!(
            app.toast
                .as_ref()
                .is_some_and(|t| t.msg.contains("another shoya")),
            "opening is refused with a clear toast"
        );
    });

    if let Some(cwd) = prev_cwd {
        let _ = std::env::set_current_dir(cwd);
    }
    unsafe {
        std::env::remove_var("HONYA_SESSION_DIR");
        std::env::remove_var("HONYA_SESSION_FILE");
    }
    let _ = std::fs::remove_dir_all(&tmp);
}

/// A checkpoint with a dead/foreign-stale owner still raises the normal resume prompt.
#[test]
fn dead_foreign_pid_still_prompts_resume() {
    use crate::workspace::session::{self, SessionCheckpoint, with_live_elsewhere_override};

    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let tmp = std::env::temp_dir().join(format!("shoya_recover_dead_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    unsafe {
        std::env::set_var("HONYA_SESSION_DIR", tmp.join("sessions"));
        std::env::remove_var("HONYA_SESSION_FILE");
    }

    let project_dir = tmp.join("re-zero");
    crate::workspace::scaffold::create_project(&project_dir, "Re:Zero", &ModelSet::default(), 1)
        .expect("scaffold project");

    let mut cp = SessionCheckpoint::new(
        project_dir,
        "re-zero".to_string(),
        "Re:Zero".to_string(),
        1,
        vec![1, 2],
    );
    cp.pid = std::process::id().wrapping_add(777_777).max(1);
    session::save(&cp).expect("write checkpoint");

    with_live_elsewhere_override(Some(false), || {
        let mut app = fresh_app();
        app.init_recovery_prompt();
        assert!(
            matches!(app.overlay, Overlay::Modal(_)),
            "dead/stale foreign owner still raises resume"
        );
        assert!(app.pending_recovery.is_some());
        assert!(app.foreign_runs.is_empty());
    });

    unsafe {
        std::env::remove_var("HONYA_SESSION_DIR");
        std::env::remove_var("HONYA_SESSION_FILE");
    }
    let _ = std::fs::remove_dir_all(&tmp);
}

/// A live foreign run on project A must not block opening or starting work on
/// project B — parallel PIDs on different projects are allowed.
#[test]
fn live_foreign_run_allows_other_projects() {
    use crate::workspace::session::{self, SessionCheckpoint, with_live_elsewhere_override};

    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let tmp = std::env::temp_dir().join(format!("shoya_recover_parallel_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    unsafe {
        std::env::set_var("HONYA_SESSION_DIR", tmp.join("sessions"));
        std::env::remove_var("HONYA_SESSION_FILE");
    }

    let busy_dir = tmp.join("busy-novel");
    let free_dir = tmp.join("free-novel");
    crate::workspace::scaffold::create_project(&busy_dir, "Busy", &ModelSet::default(), 1)
        .expect("scaffold busy");
    crate::workspace::scaffold::create_project(&free_dir, "Free", &ModelSet::default(), 1)
        .expect("scaffold free");

    let mut cp = SessionCheckpoint::new(
        busy_dir.clone(),
        "busy-novel".to_string(),
        "Busy".to_string(),
        1,
        vec![1],
    );
    cp.pid = std::process::id().wrapping_add(111_111).max(1);
    session::save(&cp).expect("write busy checkpoint");

    let prev_cwd = std::env::current_dir().ok();
    std::env::set_current_dir(&tmp).expect("chdir into shelf root");

    with_live_elsewhere_override(Some(true), || {
        let mut app = fresh_app();
        app.init_recovery_prompt();
        assert_eq!(app.foreign_runs.len(), 1);
        assert!(
            app.foreign_runs
                .iter()
                .any(|c| session::same_project_dir(&c.project_dir, &busy_dir)),
            "busy project is tracked as foreign"
        );

        app.apply(Action::OpenProject("free-novel".into()));
        assert!(
            app.active
                .as_ref()
                .is_some_and(|a| session::same_project_dir(&a.project.dir, &free_dir)),
            "other project opens while a foreign run is live elsewhere"
        );

        // Starting a translation on the free project must not be blocked by A's run.
        assert!(
            !app.foreign_run_blocks_start_for_test(&free_dir),
            "start on a different project must be allowed"
        );
        assert!(
            app.foreign_run_blocks_start_for_test(&busy_dir),
            "start on the busy project must still be refused"
        );

        app.apply(Action::OpenProject("busy-novel".into()));
        assert!(
            app.active
                .as_ref()
                .is_some_and(|a| session::same_project_dir(&a.project.dir, &free_dir)),
            "busy project stays closed; previously opened free project remains active"
        );
    });

    if let Some(cwd) = prev_cwd {
        let _ = std::env::set_current_dir(cwd);
    }
    unsafe {
        std::env::remove_var("HONYA_SESSION_DIR");
        std::env::remove_var("HONYA_SESSION_FILE");
    }
    let _ = std::fs::remove_dir_all(&tmp);
}

/// Resuming a run whose project has vanished since the checkpoint was written
/// fails gracefully: the checkpoint is cleared and the user gets an error toast,
/// rather than the app silently doing nothing or panicking.
#[test]
fn resume_with_missing_project_clears_and_reports() {
    use crate::workspace::session::{self, SessionCheckpoint};

    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let tmp = std::env::temp_dir().join(format!("shoya_recover_gone_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    unsafe {
        std::env::set_var("HONYA_SESSION_DIR", tmp.join("sessions"));
        std::env::remove_var("HONYA_SESSION_FILE");
    }

    // Scaffold a real project so the prompt appears, then delete it to simulate the
    // project being removed between the crash and the resume attempt.
    let project_dir = tmp.join("novel");
    crate::workspace::scaffold::create_project(&project_dir, "Novel", &ModelSet::default(), 1)
        .expect("scaffold project");
    let cp = SessionCheckpoint::new(
        project_dir.clone(),
        "novel".to_string(),
        "Novel".to_string(),
        1,
        vec![1],
    );
    session::save(&cp).unwrap();

    let mut app = fresh_app();
    app.init_recovery_prompt();
    assert!(matches!(app.overlay, Overlay::Modal(_)), "prompt appears");

    // Project disappears before the user picks "resume".
    std::fs::remove_dir_all(&project_dir).unwrap();

    app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::empty()));
    assert!(
        matches!(app.overlay, Overlay::None),
        "the modal closes even when resume can't find the project"
    );
    assert!(
        app.pending_recovery.is_none(),
        "a failed resume drops the pending checkpoint"
    );
    assert!(
        session::load_all().is_empty(),
        "a failed resume clears the unusable checkpoint"
    );
    let toast = app.toast.as_ref().expect("an error toast is shown");
    assert!(
        matches!(toast.level, LogLevel::Error),
        "the failure is surfaced as an error toast"
    );

    unsafe {
        std::env::remove_var("HONYA_SESSION_DIR");
        std::env::remove_var("HONYA_SESSION_FILE");
    }
    let _ = std::fs::remove_dir_all(&tmp);
}
