//! live_settings_tests (moved verbatim from `app/mod.rs`; behavior unchanged).

//! A settings change has to reach the agent that is already running, not just
//! the config on disk.

use crate::app::*;
use crate::app::overlay::SettingsState;

fn app() -> App {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    App::new(EventTx(tx), AppConfig::default())
}

/// The settings form as the app builds it, so an untouched one really is
/// unchanged rather than a default that happens to differ.
fn form(app: &App) -> Box<SettingsState> {
    match Overlay::settings_with_field(&app.cfg, 0) {
        Overlay::Settings(st) => st,
        _ => unreachable!("settings_with_field returns a settings overlay"),
    }
}

/// Pins global-config writes into a throwaway dir for the whole test.
/// `save_action`/`CodexSignedIn` persist via `config::save`, which resolves
/// the real user config unless `XDG_CONFIG_HOME` is redirected — without
/// this pin a green suite nukes `~/.config/honya/config.json`.
/// Shares the e2e env lock: env vars are process-global, so concurrent
/// redirections must not interleave. Restores the previous value on drop.
struct PinnedHome {
    _lock: std::sync::MutexGuard<'static, ()>,
    prev: Option<std::ffi::OsString>,
}

impl PinnedHome {
    fn pin() -> Self {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let lock = crate::tests_e2e::ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let prev = std::env::var_os("XDG_CONFIG_HOME");
        let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp = std::env::temp_dir().join(format!("honya-live-settings-{}-{n}", std::process::id()));
        unsafe {
            std::env::set_var("XDG_CONFIG_HOME", &tmp);
        }
        assert!(
            crate::config::config_dir().starts_with(&tmp),
            "config writes must be redirected into the throwaway dir"
        );
        Self { _lock: lock, prev }
    }
}

impl Drop for PinnedHome {
    fn drop(&mut self) {
        match self.prev.take() {
            Some(v) => unsafe { std::env::set_var("XDG_CONFIG_HOME", v) },
            None => unsafe { std::env::remove_var("XDG_CONFIG_HOME") },
        }
    }
}

/// The refine agent captures its model and client when it starts, so
/// changing either in Settings has to mark it for a respawn. Without this
/// the change only landed when the project was reopened.
#[test]
fn changing_a_model_outdates_the_running_refine_agent() {
    let _home = PinnedHome::pin();
    let mut app = app();
    assert!(!app.refine_stale);

    let mut st = form(&app);
    st.models.refine.set_model("a-different-model".to_string());
    app.apply(st.save_action());

    assert!(
        app.refine_stale,
        "a changed refine model must reach the agent already running"
    );
    assert_eq!(app.cfg.models.refine.model, "a-different-model");
}

/// Saving an unchanged form must not tear the agent down underneath a
/// conversation that is going fine.
#[test]
fn saving_an_unchanged_form_leaves_the_agent_alone() {
    let _home = PinnedHome::pin();
    let mut app = app();
    let st = form(&app);
    app.apply(st.save_action());
    assert!(!app.refine_stale);
}

/// The Account rows are a snapshot taken when the form opened, so a sign-in
/// that lands afterwards — Codex's is a browser round-trip — has to be
/// pushed into it, or the row still reads "not signed in".
// The handler spawns a background model fetch, so this needs a runtime.
#[tokio::test]
async fn signing_in_to_codex_updates_an_open_settings_form() {
    let _home = PinnedHome::pin();
    let mut app = app();
    app.apply(Action::show_overlay(Overlay::settings_with_field(
        &app.cfg, 0,
    )));

    app.on_app_event(AppEvent::CodexSignedIn {
        auth: Box::new(crate::codex::CodexAuth {
            access_token: "a".into(),
            refresh_token: "r".into(),
            account_id: "acct-1234".into(),
            expires_at: 0,
        }),
    });

    match &app.overlay {
        Overlay::Settings(st) => assert_eq!(
            st.codex_account.as_deref(),
            Some("acct-1234"),
            "the open form must show the sign-in that just landed"
        ),
        _ => panic!("settings overlay"),
    }
    assert!(app.refine_stale, "new credentials outdate a running agent");
}

/// A new key changes which client the agent should be holding, even though
/// the model is untouched.
#[test]
fn a_new_key_outdates_it_too() {
    let _home = PinnedHome::pin();
    let mut app = app();
    let mut st = form(&app);
    st.api_key_env = false;
    st.openrouter_key = "sk-something-new".into();
    app.apply(st.save_action());
    assert!(
        app.refine_stale,
        "the agent holds a client built from the key"
    );
}

/// An untouched provider key must survive a Settings save (in memory and
/// in `config.json`); only explicitly emptying the provider field clears
/// it. A `None` payload from any other save path leaves the stored key
/// alone.
#[test]
fn untouched_opencodego_key_survives_a_settings_save() {
    let _home = PinnedHome::pin();
    let mut app = app();
    app.cfg.opencode_api_key = Some("sk-opencode-seeded".into());

    // Untouched form round-trips the seeded key into config.json.
    let st = form(&app);
    assert_eq!(st.opencodego_key, "sk-opencode-seeded");
    app.apply(st.save_action());
    assert_eq!(
        app.cfg.opencode_api_key.as_deref(),
        Some("sk-opencode-seeded")
    );
    assert_eq!(
        crate::config::load().opencode_api_key.as_deref(),
        Some("sk-opencode-seeded"),
        "the saved key must reach config.json"
    );

    // A save that carries no key payload (any non-provider path) keeps it.
    app.save_settings(
        app.cfg.models.clone(),
        None,
        None,
        None,
        None,
        None,
        None,
        app.cfg.theme,
        app.cfg.update_mode,
        app.cfg.release_channel,
        app.cfg.service_tier,
        app.cfg.preferred_language,
        app.cfg.max_attempts,
        app.cfg.retry_attempts,
        app.cfg.retry_cooldown_secs,
        app.cfg.continuity_sentences,
        app.cfg.loop_stall_secs,
        app.cfg.max_chapter_retranslates,
        app.cfg.parallel_lookahead,
        app.cfg.parallel_workers,
        app.cfg.worker_stagger_ms,
        app.cfg.review_mode,
        app.cfg.orchestrator_mode,
        app.cfg.chunk_target_tokens,
        app.cfg.chunk_hard_cap_tokens,
        app.cfg.prepass_extract,
        app.cfg.coherence_check,
        app.cfg.bilingual_epub,
        app.cfg.system_one.clone(),
        None,
    );
    assert_eq!(
        app.cfg.opencode_api_key.as_deref(),
        Some("sk-opencode-seeded")
    );

    // Explicitly emptying the provider field is the only save that clears.
    let mut st = form(&app);
    st.opencodego_key.clear();
    app.apply(st.save_action());
    assert!(app.cfg.opencode_api_key.is_none());
    assert!(crate::config::load().opencode_api_key.is_none());
}

#[test]
fn repair_model_round_trips_edits_and_clears_to_none_in_config_json() {
    let _home = PinnedHome::pin();
    let mut app = app();

    // 1. Default unset repair fields save as `None` (no `repair` key in config.json).
    let st = form(&app);
    app.apply(st.save_action());
    let loaded = crate::config::load();
    assert!(loaded.models.repair.is_none());
    let raw_json = std::fs::read_to_string(crate::config::config_path()).unwrap();
    assert!(
        !raw_json.contains("\"repair\""),
        "unset repair should omit repair key: {raw_json}"
    );

    // 2. Edit RepairProvider + RepairModel + RepairEffort and save to config.json.
    let mut st = form(&app);
    st.cycle_field(crate::app::settings_defs::SField::RepairProvider, true); // Auto -> OpenRouter
    st.cycle_field(crate::app::settings_defs::SField::RepairProvider, true); // OpenRouter -> Tokenrouter
    st.cycle_field(crate::app::settings_defs::SField::RepairProvider, true); // Tokenrouter -> Google
    *st.text_field_mut_of(crate::app::settings_defs::SField::RepairModel)
        .unwrap() = "gemini-2.5-flash".to_string();
    st.cycle_field(crate::app::settings_defs::SField::RepairEffort, true); // Off -> minimal
    app.apply(st.save_action());

    let loaded = crate::config::load();
    let repair = loaded.models.repair.as_ref().expect("persisted repair");
    assert_eq!(repair.provider, crate::model::Provider::Google);
    assert_eq!(repair.model, "gemini-2.5-flash");
    assert_eq!(repair.effort, Some(crate::model::Effort::Minimal));
    assert_eq!(loaded.models.repair_model().model, "gemini-2.5-flash");

    // 3. Re-load into SettingsState, clear RepairModel to empty, save, and verify `None`.
    let mut reloaded_app = App::new(app.tx.clone(), loaded);
    let mut st = form(&reloaded_app);
    assert_eq!(
        st.settings_select_label(crate::app::settings_defs::SField::RepairProvider),
        "Google"
    );
    assert_eq!(
        st.settings_text(crate::app::settings_defs::SField::RepairModel),
        "gemini-2.5-flash"
    );
    st.text_field_mut_of(crate::app::settings_defs::SField::RepairModel)
        .unwrap()
        .clear();
    reloaded_app.apply(st.save_action());

    let cleared = crate::config::load();
    assert!(cleared.models.repair.is_none());
    assert_eq!(
        cleared.models.repair_model().model,
        cleared.models.reviewer.model
    );
    let cleared_json = std::fs::read_to_string(crate::config::config_path()).unwrap();
    assert!(
        !cleared_json.contains("\"repair\""),
        "cleared repair should omit repair key: {cleared_json}"
    );
}