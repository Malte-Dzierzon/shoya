//! palette_context_tests (moved verbatim from `app/mod.rs`; behavior unchanged).

use crate::app::*;

fn app() -> App {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    App::new(EventTx(tx), AppConfig::default())
}

#[test]
fn the_palette_offers_what_the_screen_can_actually_do() {
    let mut app = app();
    app.screen = Screen::Shelf;
    let Overlay::Palette(st) = app.build_palette_overlay() else {
        panic!("a palette");
    };
    // The fixed navigation entries are still there...
    assert!(st.items.iter().any(|i| i.label.starts_with("Go: ")));
    // ...and so is every command the screen declares right now.
    for act in app.screen_actions().into_iter().filter(|a| a.enabled) {
        assert!(
            st.items.iter().any(|i| i.label.ends_with(act.label)
                && matches!(i.action, Action::RunScreenCommand { id } if id == act.id)),
            "{} is declared but the palette cannot reach it",
            act.label
        );
    }
}

#[test]
fn a_palette_entry_for_a_command_runs_that_command() {
    let mut app = app();
    app.screen = Screen::Shelf;
    let want = app
        .screen_actions()
        .into_iter()
        .find(|a| a.enabled)
        .expect("the shelf declares something");
    // Routing through `apply` is the point: a screen command cannot be
    // precomputed into an `Action`, it has to be resolved when it runs.
    app.apply(Action::RunScreenCommand { id: want.id });
    // It resolved to *something*; a missing arm logs rather than silently
    // doing nothing, so an empty log is the assertion.
    assert!(
        !app.log.iter().any(|(_, m)| m.contains("no run arm")),
        "the id resolved to a real command"
    );
}

#[test]
fn the_palette_can_reach_a_conversation_by_name() {
    use crate::workspace::refine_session::SessionMeta;
    let mut app = app();
    app.refine_sessions = vec![SessionMeta {
        id: "sess-1".into(),
        title: "ch12 honorifics".into(),
        updated: chrono::Utc::now(),
        message_count: 4,
    }];
    let Overlay::Palette(st) = app.build_palette_overlay() else {
        panic!("a palette");
    };
    assert!(
        st.items.iter().any(|i| i.label.contains("ch12 honorifics")
            && matches!(&i.action, Action::RefineSwitchSession { id } if id == "sess-1")),
        "a conversation is one of the things you open a palette to find"
    );
}

/// The bug both pickers had: the highlight moved with the mouse while
/// Enter always took `matches.first()`, so clicking a row and pressing
/// Enter ran a *different* command. The invariant is that the row Enter
/// runs is the row that is highlighted.
#[test]
fn enter_runs_the_highlighted_palette_row() {
    let app = app();
    let Overlay::Palette(mut st) = app.build_palette_overlay() else {
        panic!("a palette");
    };
    st.picker.query = "go".to_string();
    st.picker.on_query_changed();
    let matches = st.matches();
    assert!(
        matches.len() > 1,
        "need more than one row to tell them apart"
    );

    for row in 0..matches.len().min(4) {
        st.select(row);
        let highlighted = &st.items[matches[st.sel()]];
        let would_run = &st.items[matches[row]];
        assert_eq!(
            highlighted.label, would_run.label,
            "row {row} highlights one command and would run another"
        );
    }

    // ...and the top row is only right when it is the one selected.
    st.select(matches.len() - 1);
    assert_ne!(
        st.items[matches[st.sel()]].label,
        st.items[matches[0]].label,
        "the last row must not resolve to the first"
    );
}

#[test]
fn the_palette_offers_the_glyph_repertoire_cycle() {
    let app = app();
    let Overlay::Palette(st) = app.build_palette_overlay() else {
        panic!("a palette");
    };
    assert!(
        st.items
            .iter()
            .any(|i| matches!(i.action, Action::CycleGlyphs) && i.label.contains("glyphs")),
        "the repertoire cycle must be one Ctrl-K away"
    );
}
