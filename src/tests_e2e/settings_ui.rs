use super::*;

/// A settings row's index, asked of the registry rather than written down.
/// Hardcoding these is how three of these tests broke the last time a row was
/// inserted.
#[cfg(test)]
fn row(f: crate::app::settings_defs::SField) -> u8 {
    crate::app::settings_defs::index_of(f)
}

#[test]
fn reader_note_overlay_saves_line_annotation() {
    use crate::model::{Chapter, ChapterKind, ChapterStatus, Project, UsageStats, Volume};
    use crate::workspace::Workspace;

    let dir = std::env::temp_dir().join(format!("shoya_reader_note_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ws = Workspace::new(dir.clone(), 1);
    crate::workspace::translation::write_raw(&ws, 1, "# 第一章\n原文一\n原文二").unwrap();
    std::fs::create_dir_all(ws.translated(1).parent().unwrap()).unwrap();
    std::fs::write(ws.translated(1), "แถวหนึ่ง\nแถวสอง\n").unwrap();

    let chapter = Chapter {
        number: 1,
        title: "第一章".to_string(),
        kind: ChapterKind::Prose,
        status: ChapterStatus::Done,
        source_segments: 2,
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
    app.reader.load(
        &ws,
        1,
        crate::model::SourceLanguage::Auto,
        crate::model::TargetLanguage::default(),
    );
    app.screen = Screen::Reader;
    app.on_key(KeyEvent::new(KeyCode::Down, KeyModifiers::empty()));
    app.on_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::empty()));
    match &app.overlay {
        Overlay::ReaderNote(st) => {
            assert_eq!(st.chapter, 1);
            assert_eq!(st.line, 2);
        }
        other => panic!("expected ReaderNote overlay, got {other:?}"),
    }

    for ch in "awkward phrasing".chars() {
        app.on_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::empty()));
    }
    app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::empty()));
    assert!(matches!(app.overlay, Overlay::None));

    let annotations = crate::workspace::volume::reader_annotations(&ws, 1);
    assert_eq!(annotations.len(), 1);
    assert_eq!(annotations[0].line, 2);
    assert_eq!(annotations[0].note, "awkward phrasing");

    let mut term = Terminal::new(TestBackend::new(90, 30)).unwrap();
    term.draw(|f| app.render(f)).unwrap();

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn backspace_dismisses_toast_only_when_not_captured() {
    let mut app = fresh_app();
    app.toast = Some(Toast {
        msg: "saved".to_string(),
        level: LogLevel::Info,
    });
    app.on_key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::empty()));
    assert!(
        app.toast.is_none(),
        "Backspace should dismiss a visible toast when no input owns the key"
    );

    let mut app = fresh_app();
    app.overlay = Overlay::palette();
    app.toast = Some(Toast {
        msg: "still visible".to_string(),
        level: LogLevel::Info,
    });
    app.on_key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::empty()));
    assert!(
        app.toast.is_some(),
        "overlay text fields keep Backspace instead of dismissing the toast"
    );
    assert!(matches!(app.overlay, Overlay::Palette(_)));

    let mut app = fresh_app();
    app.screen = Screen::Lexicon;
    app.on_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::empty()));
    app.toast = Some(Toast {
        msg: "still visible".to_string(),
        level: LogLevel::Info,
    });
    app.on_key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::empty()));
    assert!(
        app.toast.is_some(),
        "captured Lexicon text input keeps Backspace instead of dismissing the toast"
    );
}

#[test]
fn project_l_key_is_not_shadowed_by_activity_log() {
    use crate::model::{
        Chapter, ChapterKind, ChapterStatus, Project, TokenUsage, UsageStats, Volume,
    };
    use crate::workspace::Workspace;

    let dir = std::env::temp_dir().join("shoya_project_l_key");
    let usage = UsageStats {
        tokens: TokenUsage::default(),
        cost_usd: 0.0,
        tool_calls: 0,
    };
    let chapter = Chapter {
        number: 1,
        title: "第一章".to_string(),
        kind: ChapterKind::Prose,
        status: ChapterStatus::Pending,
        source_segments: 1,
        total_chunks: 0,
        committed_chunks: 0,
        skipped_chunks: 0,
        last_run: None,
        usage,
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
            chapters: vec![chapter],
        }],
        models: None,
    };

    let mut app = fresh_app();
    app.screen = Screen::Project;
    app.active = Some(ActiveProject {
        project,
        workspace: Workspace::new(dir, 1),
        clients: Some(crate::llm::ClientSet::single(
            Arc::new(crate::llm::mock::MockClient::default())
                as Arc<dyn crate::llm::client::LlmClient>,
        )),
        models: ModelSet::default(),
        vol: 1,
    });

    app.on_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::empty()));
    assert!(
        matches!(app.overlay, Overlay::None),
        "Project l should reach the Project screen instead of opening the activity log"
    );

    app.on_key(KeyEvent::new(KeyCode::Char('`'), KeyModifiers::empty()));
    assert!(
        matches!(app.overlay, Overlay::Log(_)),
        "Backtick remains the unambiguous activity-log key on Project"
    );
}

/// A confirm modal must dismiss itself when the user presses `y`/Enter, even when
/// the wrapped action (e.g. a placeholder `Action::None`) doesn't reset the overlay.
#[test]
fn confirm_modal_closes_on_yes() {
    use crate::app::Action;
    use crate::app::overlay::Overlay;
    let mut app = fresh_app();
    app.overlay = Overlay::confirm("Confirm?", "body".to_string(), Action::None);
    app.on_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::empty()));
    assert!(
        matches!(app.overlay, Overlay::None),
        "confirm modal should close on y"
    );
}

/// The theme picker live-previews on navigation, commits on Enter, and reverts
/// on Esc — all driven through the real key router.
#[test]
fn theme_picker_preview_commit_and_revert() {
    use crate::app::overlay::Overlay;
    use crate::model::ThemeId;

    let _env = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    // `App::new` builds its theme at the terminal's detected depth, and at Mono
    // — an unset `TERM`, or `NO_COLOR` — every palette collapses to
    // `Color::Reset`, so the colour assertions below would compare Reset to
    // Reset. The quantizer has its own tests; this one is about the picker.
    crate::theme::pin_terminal_depth(crate::theme::quantize::ColorDepth::TrueColor);

    // Redirect config writes away from the real user config.
    let tmp = std::env::temp_dir().join(format!("shoya-test-cfg-{}", std::process::id()));
    unsafe {
        std::env::set_var("XDG_CONFIG_HOME", &tmp);
    }
    // Fail loud if the redirect didn't take, rather than clobber the real config.
    assert!(
        crate::config::config_dir().starts_with(&tmp),
        "config writes must be redirected into the throwaway dir"
    );

    let mut app = fresh_app();
    assert_eq!(
        app.cfg.theme,
        ThemeId::Washi,
        "fresh config defaults to Washi"
    );

    app.on_key(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL));
    assert!(
        matches!(app.overlay, Overlay::Theme(_)),
        "Ctrl-T opens picker"
    );

    let baseline_bg = app.theme.bg;
    app.on_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::empty()));
    assert_ne!(app.theme.bg, baseline_bg, "preview recolors the live theme");
    assert_eq!(app.cfg.theme, ThemeId::Washi, "preview does not persist");

    app.on_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::empty()));
    assert!(
        matches!(app.overlay, Overlay::None),
        "Esc closes the picker"
    );
    assert_eq!(app.theme.bg, baseline_bg, "Esc reverts the preview");

    app.on_key(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL));
    app.on_key(KeyEvent::new(KeyCode::Down, KeyModifiers::empty()));
    app.on_key(KeyEvent::new(KeyCode::Down, KeyModifiers::empty()));
    let committed = crate::theme::ALL_THEMES[2];
    app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::empty()));
    assert!(
        matches!(app.overlay, Overlay::None),
        "Enter closes the picker"
    );
    assert_eq!(
        app.cfg.theme, committed,
        "Enter persists the selected theme"
    );
    assert_eq!(
        app.theme.bg,
        committed.build().bg,
        "live theme matches commit"
    );

    unsafe {
        std::env::remove_var("XDG_CONFIG_HOME");
    }
}

/// Each Welcome menu row maps to its expected Action, and the menu wraps + Esc
/// dismisses (which the App turns into persisting onboarding completion).
#[test]
fn welcome_menu_returns_expected_actions() {
    use crate::app::Action;

    let down = KeyEvent::new(KeyCode::Down, KeyModifiers::empty());
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::empty());
    let mk = || Overlay::welcome(false, false);

    assert!(matches!(mk().handle_key(enter), Action::CreateSample));

    let mut ov = mk();
    ov.handle_key(down);
    assert!(matches!(ov.handle_key(enter), Action::OpenImport));

    let mut ov = mk();
    ov.handle_key(down);
    ov.handle_key(down);
    assert!(
        matches!(ov.handle_key(enter), Action::ShowOverlay(b) if matches!(*b, Overlay::Settings(_)))
    );

    let mut ov = mk();
    for _ in 0..3 {
        ov.handle_key(down);
    }
    assert!(matches!(ov.handle_key(enter), Action::DismissWelcome));

    let mut ov = mk();
    ov.handle_key(KeyEvent::new(KeyCode::Up, KeyModifiers::empty()));
    assert!(matches!(ov.handle_key(enter), Action::DismissWelcome));

    assert!(matches!(
        mk().handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::empty())),
        Action::DismissWelcome
    ));
}

/// The API-key field in Settings is editable and surfaces the typed key on save;
/// under an env override it is read-only and save leaves the config key untouched.
#[test]
fn settings_api_key_field_edits_and_respects_env_override() {
    use crate::app::Action;
    use crate::app::overlay::SettingsState;

    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::empty());

    // Editable case: type into the OpenRouter key field, Enter → SaveSettings{openrouter_key}.
    let mut ov = Overlay::Settings(Box::new(SettingsState::for_test(row(
        crate::app::settings_defs::SField::OpenRouterKey,
    ))));
    for c in "sk-or-1".chars() {
        ov.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::empty()));
    }
    match ov.handle_key(enter) {
        Action::SaveSettings { openrouter_key, .. } => {
            assert_eq!(openrouter_key.as_deref(), Some("sk-or-1"))
        }
        other => panic!("expected SaveSettings, got {other:?}"),
    }

    // Env-override case: typing is ignored and save passes openrouter_key: None.
    let mut ov = Overlay::Settings(Box::new(SettingsState {
        api_key_env: true,
        openrouter_key: "saved".into(),
        ..SettingsState::for_test(row(crate::app::settings_defs::SField::OpenRouterKey))
    }));
    ov.handle_key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::empty()));
    ov.handle_key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::empty()));
    match &ov {
        Overlay::Settings(st) => {
            assert_eq!(st.openrouter_key, "saved", "env key field is read-only")
        }
        _ => panic!("settings overlay"),
    }
    match ov.handle_key(enter) {
        Action::SaveSettings { openrouter_key, .. } => {
            assert!(
                openrouter_key.is_none(),
                "env override → config key left untouched"
            )
        }
        other => panic!("expected SaveSettings, got {other:?}"),
    }
}

/// Ctrl-U in Settings toggles the startup update mode in place, and Enter saves the
/// toggled value through `SaveSettings` (it is not a focusable text field).
#[test]
fn settings_ctrl_u_toggles_update_mode_and_saves_it() {
    use crate::app::Action;
    use crate::app::overlay::SettingsState;
    use crate::model::UpdateMode;

    // Focus the OpenRouter key field (a text field) to prove Ctrl-U is a toggle,
    // not a keystroke into the field.
    let mut ov = Overlay::Settings(Box::new(SettingsState::for_test(row(
        crate::app::settings_defs::SField::OpenRouterKey,
    ))));

    // Ctrl-U flips Auto → Notify without typing into the focused field.
    ov.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    match &ov {
        Overlay::Settings(st) => {
            assert_eq!(st.update_mode, UpdateMode::Notify);
            assert_eq!(st.openrouter_key, "", "Ctrl-U must not type into the field");
        }
        _ => panic!("settings overlay"),
    }

    match ov.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::empty())) {
        Action::SaveSettings { update_mode, .. } => assert_eq!(update_mode, UpdateMode::Notify),
        other => panic!("expected SaveSettings, got {other:?}"),
    }
}

#[test]
fn settings_preferred_language_defaults_to_german_and_cycles() {
    use crate::app::Action;
    use crate::app::overlay::SettingsState;
    use crate::model::TargetLanguage;

    let mut ov = Overlay::Settings(Box::new(SettingsState::for_test(row(
        crate::app::settings_defs::SField::PreferredLanguageField,
    ))));
    match &ov {
        Overlay::Settings(st) => assert_eq!(st.preferred_language, TargetLanguage::German),
        _ => panic!("settings overlay"),
    }

    let right = KeyEvent::new(KeyCode::Right, KeyModifiers::empty());
    ov.handle_key(right);
    match &ov {
        Overlay::Settings(st) => assert_eq!(st.preferred_language, TargetLanguage::English),
        _ => panic!("settings overlay"),
    }
    // Second Right continues the registry cycle to French (the old
    // DE/EN-only cycle wrapped back to German); Left walks it backward,
    // so two Lefts return to the German default that is then saved.
    ov.handle_key(right);
    match &ov {
        Overlay::Settings(st) => assert_eq!(st.preferred_language, TargetLanguage::French),
        _ => panic!("settings overlay"),
    }
    ov.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::empty()));
    ov.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::empty()));
    match &ov {
        Overlay::Settings(st) => assert_eq!(st.preferred_language, TargetLanguage::German),
        _ => panic!("settings overlay"),
    }
    match ov.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::empty())) {
        Action::SaveSettings {
            preferred_language, ..
        } => assert_eq!(preferred_language, TargetLanguage::German),
        other => panic!("expected SaveSettings, got {other:?}"),
    }
}

#[test]
fn settings_parallel_lookahead_defaults_on_and_saves_disabled() {
    use crate::app::Action;
    use crate::app::overlay::SettingsState;

    let mut ov = Overlay::Settings(Box::new(SettingsState::for_test(row(
        crate::app::settings_defs::SField::ParallelLookahead,
    ))));
    match &ov {
        Overlay::Settings(st) => assert!(st.parallel_lookahead),
        _ => panic!("settings overlay"),
    }

    ov.handle_key(KeyEvent::new(KeyCode::Right, KeyModifiers::empty()));
    match ov.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::empty())) {
        Action::SaveSettings {
            parallel_lookahead, ..
        } => assert!(!parallel_lookahead),
        other => panic!("expected SaveSettings, got {other:?}"),
    }
}

/// The retries field accepts digits only, and Enter carries the parsed (clamped)
/// attempt count out through `SaveSettings`.
#[test]
fn settings_retries_field_is_digit_only_and_clamped() {
    use crate::app::Action;
    use crate::app::overlay::SettingsState;

    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::empty());

    let mk = || {
        // Focus the "Retry attempts" numeric field with an empty buffer.
        Overlay::Settings(Box::new(SettingsState {
            max_attempts: String::new(),
            ..SettingsState::for_test(row(crate::app::settings_defs::SField::MaxAttempts))
        }))
    };

    // Non-digits are dropped; digits accumulate.
    let mut ov = mk();
    for c in "a1b2".chars() {
        ov.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::empty()));
    }
    match &ov {
        Overlay::Settings(st) => assert_eq!(st.max_attempts, "12", "letters ignored, digits kept"),
        _ => panic!("settings overlay"),
    }
    match ov.handle_key(enter) {
        Action::SaveSettings { max_attempts, .. } => assert_eq!(max_attempts, 12),
        other => panic!("expected SaveSettings, got {other:?}"),
    }

    // Empty falls back to the AppConfig default (2); an explicit 0 would
    // clamp up to 1; oversized clamps down to 20.
    let mut empty = mk();
    match empty.handle_key(enter) {
        Action::SaveSettings { max_attempts, .. } => {
            assert_eq!(max_attempts, 2, "empty → AppConfig default")
        }
        other => panic!("expected SaveSettings, got {other:?}"),
    }

    let mut big = mk();
    for c in "999".chars() {
        big.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::empty()));
    }
    match big.handle_key(enter) {
        Action::SaveSettings { max_attempts, .. } => assert_eq!(max_attempts, 20, "capped at 20"),
        other => panic!("expected SaveSettings, got {other:?}"),
    }
}

#[test]
fn settings_continuity_sentences_is_digit_only_and_clamped() {
    use crate::app::Action;
    use crate::app::overlay::SettingsState;

    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::empty());
    let seeded =
        SettingsState::for_test(row(crate::app::settings_defs::SField::ContinuitySentences));
    assert_eq!(seeded.continuity_sentences, "3");

    let mk = || {
        Overlay::Settings(Box::new(SettingsState {
            continuity_sentences: String::new(),
            ..SettingsState::for_test(row(crate::app::settings_defs::SField::ContinuitySentences))
        }))
    };

    let mut ov = mk();
    for c in "a2b5".chars() {
        ov.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::empty()));
    }
    match &ov {
        Overlay::Settings(st) => assert_eq!(st.continuity_sentences, "25"),
        _ => panic!("settings overlay"),
    }
    match ov.handle_key(enter) {
        Action::SaveSettings {
            continuity_sentences,
            ..
        } => assert_eq!(continuity_sentences, 25),
        other => panic!("expected SaveSettings, got {other:?}"),
    }

    let mut empty = mk();
    match empty.handle_key(enter) {
        Action::SaveSettings {
            continuity_sentences,
            ..
        } => assert_eq!(continuity_sentences, 3, "empty → default"),
        other => panic!("expected SaveSettings, got {other:?}"),
    }

    let mut disabled = mk();
    disabled.handle_key(KeyEvent::new(KeyCode::Char('0'), KeyModifiers::empty()));
    match disabled.handle_key(enter) {
        Action::SaveSettings {
            continuity_sentences,
            ..
        } => assert_eq!(continuity_sentences, 0, "0 disables continuity"),
        other => panic!("expected SaveSettings, got {other:?}"),
    }

    let mut big = mk();
    for c in "999".chars() {
        big.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::empty()));
    }
    match big.handle_key(enter) {
        Action::SaveSettings {
            continuity_sentences,
            ..
        } => assert_eq!(continuity_sentences, 100, "capped at 100"),
        other => panic!("expected SaveSettings, got {other:?}"),
    }
}

/// Arrow keys move the caret inside a text box so edits land mid-string, not just
/// at the end — exercised through the real overlay key router (ReaderSearch).
#[test]
fn text_box_cursor_moves_and_edits_mid_string() {
    let key = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::empty());
    let code = |c| KeyEvent::new(c, KeyModifiers::empty());

    let mut ov = Overlay::reader_search();
    for c in "abd".chars() {
        ov.handle_key(key(c));
    }
    // Move the caret left of 'd' and insert 'c' → "abcd".
    ov.handle_key(code(KeyCode::Left));
    ov.handle_key(key('c'));
    match &ov {
        Overlay::ReaderSearch(st) => assert_eq!(st.query, "abcd"),
        _ => panic!("reader search overlay"),
    }

    // Home, then forward-Delete removes the leading 'a'.
    ov.handle_key(code(KeyCode::Home));
    ov.handle_key(code(KeyCode::Delete));
    match &ov {
        Overlay::ReaderSearch(st) => assert_eq!(st.query, "bcd"),
        _ => panic!("reader search overlay"),
    }

    // End, then Backspace removes the trailing 'd'.
    ov.handle_key(code(KeyCode::End));
    ov.handle_key(code(KeyCode::Backspace));
    match &ov {
        Overlay::ReaderSearch(st) => assert_eq!(st.query, "bc"),
        _ => panic!("reader search overlay"),
    }
}

/// Settings text fields are cursor-aware too: arrow-left then typing inserts inside
/// the focused field rather than appending.
#[test]
fn settings_field_caret_inserts_mid_value() {
    use crate::app::overlay::SettingsState;

    // Focus the Orchestrator model field (a text field) holding "htp".
    let mut ov = Overlay::Settings(Box::new(SettingsState {
        models: crate::model::ModelSet {
            orchestrator: crate::model::AgentModel::openrouter("htp"),
            ..crate::model::ModelSet::default()
        },
        cursor: 3, // end of "htp"
        ..SettingsState::for_test(row(crate::app::settings_defs::SField::OrchModel))
    }));
    // Caret after 't', insert the missing 't' → "http".
    ov.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::empty()));
    ov.handle_key(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::empty()));
    match &ov {
        Overlay::Settings(st) => assert_eq!(st.models.orchestrator.model, "http"),
        _ => panic!("settings overlay"),
    }
}

/// Ctrl-T must open the theme picker even while the Settings overlay is focused
/// (the panel advertises it, and an open overlay otherwise swallows the global).
#[test]
fn ctrl_t_opens_theme_picker_from_settings() {
    use crate::app::overlay::Overlay;

    let mut app = fresh_app();
    app.overlay = Overlay::settings_with_field(&app.cfg.clone(), 0);
    assert!(matches!(app.overlay, Overlay::Settings(_)));
    app.on_key(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL));
    assert!(
        matches!(app.overlay, Overlay::Theme(_)),
        "Ctrl-T inside Settings opens the theme picker"
    );
}
