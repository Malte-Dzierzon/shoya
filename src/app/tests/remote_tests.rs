//! remote_tests (moved verbatim from `app/mod.rs`; behavior unchanged).

use crate::agents::pipeline::RunControl;
use crate::app::*;
use crate::model::Volume;
use crate::remote::protocol::{RemoteCommand, RemoteDelta, RemoteOutbound};

fn app() -> App {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    App::new(EventTx(tx), AppConfig::default())
}

fn linked_account() -> crate::model::RemoteAccount {
    crate::model::RemoteAccount {
        github_login: "altq".into(),
        device_id: "device".into(),
        device_token: "token".into(),
    }
}

fn ctrl_r() -> KeyEvent {
    KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL)
}

#[test]
fn ctrl_r_global_enables_remote_when_account_linked() {
    let mut app = app();
    app.cfg.account = Some(linked_account());
    app.overlay = Overlay::Help(0);

    assert!(matches!(app.route_key(ctrl_r()), Action::EnableRemote));
}

#[test]
fn ctrl_r_global_disables_remote_when_already_connected() {
    let mut app = app();
    app.cfg.account = Some(linked_account());
    let (out_tx, _out_rx) = tokio::sync::mpsc::unbounded_channel();
    app.remote_out = Some(out_tx);
    app.overlay = Overlay::Log(0);

    assert!(matches!(app.route_key(ctrl_r()), Action::DisableRemote));
}

#[test]
fn ctrl_r_without_account_keeps_settings_sign_in_shortcut() {
    let mut app = app();
    app.overlay = Overlay::settings_with_field(&app.cfg, 0);

    assert!(matches!(app.route_key(ctrl_r()), Action::StartRemoteLogin));
}

#[test]
fn ctrl_r_folds_refine_instead_of_toggling_remote() {
    let base =
        std::env::temp_dir().join(format!("honya_refine_ctrl_r_route_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("Vol_01")).unwrap();
    let mut app = app();
    app.cfg.account = Some(linked_account());
    app.screen = Screen::Refine;
    app.active = Some(ActiveProject {
        project: Project {
            id: "novel".to_string(),
            dir: base.clone(),
            title: "Novel".to_string(),
            translated_title: String::new(),
            target_language: crate::model::TargetLanguage::Thai,
            source_language: crate::model::SourceLanguage::Auto,
            created: None,
            touched: None,
            volumes: vec![Volume {
                number: 1,
                dir: base.join("Vol_01"),
                label: None,
                chapters: Vec::new(),
            }],
            models: None,
        },
        workspace: Workspace::new(base.clone(), 1),
        clients: None,
        models: ModelSet::default(),
        vol: 1,
    });

    app.refine
        .on_app_event(&crate::model::AppEvent::RefineToolInvoked {
            id: "c1".to_string(),
            tool: "read_chapter".to_string(),
            summary: "v1/c1".to_string(),
            args: r#"{"ch":1}"#.to_string(),
        });
    assert!(!app.refine.blocks[0].open, "a tool call starts folded");

    assert!(matches!(app.route_key(ctrl_r()), Action::None));
    assert!(app.refine.blocks[0].open, "⌃R unfolds the transcript");

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn remote_commands_map_to_existing_actions() {
    use RemoteCommand as C;
    assert!(matches!(
        App::map_remote_command(C::Pause),
        Action::PauseRun
    ));
    assert!(matches!(App::map_remote_command(C::Stop), Action::StopRun));
    assert!(matches!(
        App::map_remote_command(C::StartProject),
        Action::BeginProjectTranslation
    ));
    assert!(matches!(
        App::map_remote_command(C::Enqueue {
            vol: 2,
            chapters: vec![3]
        }),
        Action::EnqueueChapters { chapters, .. } if chapters == vec![(2, 3)]
    ));
    assert!(matches!(
        App::map_remote_command(C::Dequeue { vol: 1, ch: 4 }),
        Action::DequeueChapter { vol: 1, ch: 4 }
    ));
    assert!(matches!(
        App::map_remote_command(C::SetVolume { vol: 3 }),
        Action::SetActiveVolume { vol: 3 }
    ));
    assert!(matches!(
        App::map_remote_command(C::OpenProject { id: "re-zero".into() }),
        Action::OpenProject(id) if id == "re-zero"
    ));
}

#[test]
fn remote_pause_toggles_run_control_like_a_keystroke() {
    let mut app = app();
    let ctl = RunControl::new();
    app.run_ctl = Some(ctl.clone());
    app.run_active = true;
    assert!(!ctl.is_paused());
    app.on_app_event(AppEvent::RemoteCommand(RemoteCommand::Pause));
    assert!(ctl.is_paused(), "remote pause must toggle RunControl");
}

#[test]
fn events_project_to_relay_deltas_when_connected() {
    let mut app = app();
    let (out_tx, mut out_rx) = tokio::sync::mpsc::unbounded_channel::<RemoteOutbound>();
    app.remote_out = Some(out_tx);

    app.on_app_event(AppEvent::Log {
        level: LogLevel::Info,
        msg: "hello".into(),
    });

    let mut saw_log = false;
    while let Ok(msg) = out_rx.try_recv() {
        if let RemoteOutbound::Delta(RemoteDelta::Log(line)) = msg
            && line.msg == "hello"
            && line.level == "info"
        {
            saw_log = true;
        }
    }
    assert!(saw_log, "a Log event should project a Log delta");
}

/// Routing the rescan through `apply` was only half of it: the projection
/// is driven by folded events, and this action folds none, so a watching
/// dashboard stayed on the old shelf until something unrelated moved it.
#[test]
fn rescanning_the_shelf_publishes_it_to_a_watching_dashboard() {
    let mut app = app();
    let (out_tx, mut out_rx) = tokio::sync::mpsc::unbounded_channel::<RemoteOutbound>();
    app.remote_out = Some(out_tx);

    app.apply(Action::RescanShelf);

    let mut saw_snapshot = false;
    while let Ok(msg) = out_rx.try_recv() {
        if matches!(msg, RemoteOutbound::Snapshot(_)) {
            saw_snapshot = true;
        }
    }
    assert!(saw_snapshot, "the shelf changed and nobody was told");
}

#[test]
fn no_projection_when_disconnected() {
    let mut app = app();
    assert!(app.remote_out.is_none());
    app.on_app_event(AppEvent::Log {
        level: LogLevel::Warn,
        msg: "x".into(),
    });
    assert!(app.log.iter().any(|(_, m)| m == "x"));
}
