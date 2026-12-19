use super::*;

/// First-run onboarding: the Welcome overlay opens once on an empty, never-onboarded
/// shelf and is suppressed for already-onboarded users, users with projects, and
/// whenever another overlay (e.g. crash recovery) already has priority.
#[test]
fn onboarding_shows_welcome_on_first_run_only() {
    // Redirect config writes (mark_onboarded persists) and serialize env access.
    let _env = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = std::env::temp_dir().join(format!("shoya-onboard-cfg-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    unsafe {
        std::env::set_var("XDG_CONFIG_HOME", &tmp);
    }
    assert!(crate::config::config_dir().starts_with(&tmp));

    let dummy_project = || crate::model::Project {
        id: "x".into(),
        dir: PathBuf::from("/tmp/shoya-x"),
        title: "X".into(),
        translated_title: String::new(),
        target_language: TargetLanguage::Thai,
        source_language: crate::model::SourceLanguage::Auto,
        domain: crate::model::DomainProfile::Literary,
        created: None,
        touched: None,
        volumes: vec![],
        models: None,
    };

    let mut app = fresh_app();
    app.projects.clear();
    app.cfg.onboarded = false;
    app.overlay = Overlay::None;
    app.init_onboarding();
    assert!(
        matches!(app.overlay, Overlay::Welcome(_)),
        "first run shows Welcome"
    );
    assert!(app.cfg.onboarded, "shown once → marked onboarded");

    let mut app = fresh_app();
    app.projects.clear();
    app.cfg.onboarded = true;
    app.overlay = Overlay::None;
    app.init_onboarding();
    assert!(
        matches!(app.overlay, Overlay::None),
        "onboarded → no Welcome"
    );

    let mut app = fresh_app();
    app.cfg.onboarded = false;
    app.overlay = Overlay::None;
    app.projects = vec![dummy_project()];
    app.init_onboarding();
    assert!(
        matches!(app.overlay, Overlay::None),
        "existing projects suppress Welcome"
    );
    assert!(app.cfg.onboarded, "returning user marked onboarded");

    let mut app = fresh_app();
    app.projects.clear();
    app.cfg.onboarded = false;
    app.overlay = Overlay::Help(0);
    app.init_onboarding();
    assert!(
        matches!(app.overlay, Overlay::Help(_)),
        "a pending overlay wins over Welcome"
    );

    unsafe {
        std::env::remove_var("XDG_CONFIG_HOME");
    }
    let _ = std::fs::remove_dir_all(&tmp);
}

/// remove_project_dir deletes a real project directory but refuses anything that is
/// not a shoya project (no PROJECT.md), guarding the recursive delete.
#[test]
fn remove_project_dir_guards_non_projects() {
    let base = std::env::temp_dir().join(format!("shoya-rmguard-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);

    let bystander = base.join("not-a-project");
    std::fs::create_dir_all(&bystander).unwrap();
    assert!(crate::app::remove_project_dir(&bystander).is_err());
    assert!(bystander.exists(), "non-project directory is not deleted");

    let proj = base.join("re-zero");
    std::fs::create_dir_all(proj.join("Vol_01/translated")).unwrap();
    std::fs::write(proj.join("PROJECT.md"), "# Re:Zero\n").unwrap();
    assert!(crate::app::remove_project_dir(&proj).is_ok());
    assert!(!proj.exists(), "project directory is deleted");

    let _ = std::fs::remove_dir_all(&base);
}

/// Pressing `d` on the shelf then confirming actually deletes the project directory
/// from disk and closes the overlay (the action used to be a no-op stub).
#[test]
fn shelf_delete_confirm_removes_project() {
    let base = std::env::temp_dir().join(format!("shoya-delflow-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let dir = base.join("re-zero");
    std::fs::create_dir_all(dir.join("Vol_01/translated")).unwrap();
    std::fs::write(dir.join("PROJECT.md"), "# Re:Zero\n").unwrap();

    let mut app = fresh_app();
    app.screen = Screen::Shelf;
    app.projects = vec![crate::model::Project {
        id: "re-zero".into(),
        dir: dir.clone(),
        title: "Re:Zero".into(),
        translated_title: String::new(),
        target_language: TargetLanguage::Thai,
        source_language: crate::model::SourceLanguage::Auto,
        domain: crate::model::DomainProfile::Literary,
        created: None,
        touched: None,
        volumes: vec![],
        models: None,
    }];
    app.shelf.select_first();

    app.on_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::empty()));
    assert!(
        matches!(app.overlay, Overlay::Modal(_)),
        "delete asks for confirmation first"
    );
    app.on_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::empty()));
    assert!(
        !dir.exists(),
        "confirming delete removes the project directory"
    );
    assert!(
        matches!(app.overlay, Overlay::None),
        "overlay closes after delete"
    );

    let _ = std::fs::remove_dir_all(&base);
}
