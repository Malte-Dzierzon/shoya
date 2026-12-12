//! mouse_tests (moved verbatim from `app/mod.rs`; behavior unchanged).

use crate::app::*;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{MouseButton, MouseEvent, MouseEventKind};

use crate::app::overlay::Overlay;

fn app() -> App {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    App::new(EventTx(tx), AppConfig::default())
}

fn render(app: &mut App, w: u16, h: u16) {
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    term.draw(|f| app.render(f)).unwrap();
}

/// `route_key` decides what a key means; `apply` is what changes anything.
///
/// Toast dismissal used to clear the field inside the router and return
/// `Action::None`, so the one state change a keystroke made was the one the
/// funnel never saw — and the same three lines were repeated in the GUI.
#[test]
fn dismissing_a_toast_is_decided_by_the_router_and_done_by_apply() {
    for key in [KeyCode::Esc, KeyCode::Backspace] {
        let mut app = app();
        app.toast = Some(Toast::info("something happened"));

        let action = app.route_key(KeyEvent::new(key, KeyModifiers::empty()));
        assert!(
            matches!(action, Action::DismissToast),
            "{key:?} should resolve to an action"
        );
        assert!(
            app.toast.is_some(),
            "routing must not have cleared it on its own"
        );

        app.apply(action);
        assert!(app.toast.is_none(), "apply is what clears it");
    }
}

fn ev(kind: MouseEventKind, col: u16, row: u16) -> MouseEvent {
    MouseEvent {
        kind,
        column: col,
        row,
        modifiers: KeyModifiers::empty(),
    }
}

fn click(app: &mut App, col: u16, row: u16) {
    app.on_mouse(ev(MouseEventKind::Down(MouseButton::Left), col, row));
}

fn motion(app: &mut App, col: u16, row: u16) -> bool {
    app.on_mouse(ev(MouseEventKind::Moved, col, row))
}

/// Hover resolves against the zone registry, and only a real change asks
/// for a repaint — the event loop skips the frame otherwise, so this is
/// what keeps pointer motion from repainting continuously.
#[test]
fn hover_tracks_zones_and_reports_only_real_changes() {
    let mut app = app();
    render(&mut app, 120, 40);

    let shelf_rect = app
        .zones
        .rect_of(crate::ui::kit::ZoneId::tab(Screen::Shelf))
        .expect("shelf tab zone");
    let lex_rect = app
        .zones
        .rect_of(crate::ui::kit::ZoneId::tab(Screen::Lexicon))
        .expect("lexicon tab zone");

    assert!(
        motion(&mut app, shelf_rect.x + 1, shelf_rect.y),
        "entering a zone is a change"
    );
    assert_eq!(
        app.hover.get(),
        Some(crate::ui::kit::ZoneId::tab(Screen::Shelf))
    );

    assert!(
        !motion(&mut app, shelf_rect.x + 2, shelf_rect.y),
        "moving within the same zone must not ask for a repaint"
    );

    assert!(
        motion(&mut app, lex_rect.x + 1, lex_rect.y),
        "crossing into another zone is a change"
    );
    assert_eq!(
        app.hover.get(),
        Some(crate::ui::kit::ZoneId::tab(Screen::Lexicon))
    );
}

/// The invariant the whole kit exists to guarantee: every rectangle the UI
/// registered is one it actually drew inside the frame, and a click at the
/// middle of any of them lands on a zone rather than falling through. This
/// is the shape of test that would have caught the Settings modal drawing
/// at 76x24 while its click handler hit-tested 72x26.
#[test]
fn every_registered_zone_is_inside_the_frame_and_hittable() {
    for (w, h) in [(60u16, 20u16), (80, 24), (120, 40)] {
        for screen in [
            Screen::Shelf,
            Screen::Project,
            Screen::Translate,
            Screen::Reader,
            Screen::Lexicon,
            Screen::Refine,
        ] {
            let mut app = app();
            app.screen = screen;
            render(&mut app, w, h);

            let frame = Rect {
                x: 0,
                y: 0,
                width: w,
                height: h,
            };
            for (rect, id) in app.zones.all().collect::<Vec<_>>() {
                assert!(
                    rect.x >= frame.x
                        && rect.y >= frame.y
                        && rect.x + rect.width <= frame.x + frame.width
                        && rect.y + rect.height <= frame.y + frame.height,
                    "{screen:?} at {w}x{h}: {id:?} at {rect:?} escapes the frame"
                );
                let (cx, cy) = (rect.x + rect.width / 2, rect.y + rect.height / 2);
                assert!(
                    app.zones.at(cx, cy).is_some(),
                    "{screen:?} at {w}x{h}: nothing hit-tests at the middle of {id:?}"
                );
            }
        }
    }
}

fn press(app: &mut App, code: KeyCode) {
    app.on_key(KeyEvent::new(code, KeyModifiers::empty()));
}

/// Tab moves between controls now, not between screens.
#[test]
fn tab_moves_focus_and_brackets_move_screens() {
    let mut app = app();
    render(&mut app, 120, 40);
    let before = app.screen;

    press(&mut app, KeyCode::Tab);
    assert_eq!(app.screen, before, "Tab must no longer change screen");
    assert!(app.focus.get().is_some(), "Tab should enter the focus ring");

    // Screens moved to the bracket keys.
    press(&mut app, KeyCode::Char(']'));
    assert_ne!(app.screen, before);
    press(&mut app, KeyCode::Char('['));
    assert_eq!(app.screen, before, "and back again");
}

/// Shift-Tab walks the ring the other way.
#[test]
fn shift_tab_walks_the_ring_backwards() {
    let mut app = app();
    render(&mut app, 120, 40);
    press(&mut app, KeyCode::Tab);
    let first = app.focus.get().expect("focused");
    press(&mut app, KeyCode::Tab);
    assert_ne!(app.focus.get(), Some(first));
    press(&mut app, KeyCode::BackTab);
    assert_eq!(app.focus.get(), Some(first), "Shift-Tab returns");
}

/// Space acts on the focused control, and reaches the same place a click
/// on it would.
#[test]
fn space_activates_the_focused_control() {
    let mut app = app();
    render(&mut app, 120, 40);
    // Walk to a specific tab so the expected outcome is known.
    let target = Screen::Lexicon;
    for _ in 0..24 {
        press(&mut app, KeyCode::Tab);
        if app.focus.get() == Some(crate::ui::kit::ZoneId::tab(target)) {
            break;
        }
    }
    assert_eq!(app.focus.get(), Some(crate::ui::kit::ZoneId::tab(target)));
    press(&mut app, KeyCode::Char(' '));
    assert_eq!(app.screen, target, "Space should do what clicking would");
}

/// With nothing focused, Space still belongs to the screen — which is what
/// keeps Project's mark-a-chapter binding working.
#[test]
fn space_falls_through_to_the_screen_when_nothing_is_focused() {
    let mut app = app();
    app.screen = Screen::Project;
    render(&mut app, 120, 40);
    assert!(app.focus.get().is_none());
    // No panic and no navigation: the screen decides.
    press(&mut app, KeyCode::Char(' '));
    assert_eq!(app.screen, Screen::Project);
}

/// Esc steps back one rung: off the control before anything else.
#[test]
fn esc_leaves_the_control_before_it_closes_anything() {
    let mut app = app();
    app.overlay = Overlay::Help(0);
    render(&mut app, 120, 40);
    press(&mut app, KeyCode::Tab);
    let focused = app.focus.get();
    assert!(focused.is_some(), "the modal should be reachable by Tab");

    press(&mut app, KeyCode::Esc);
    assert!(
        !matches!(app.overlay, Overlay::None),
        "the first Esc leaves the control, it does not close the modal"
    );
    assert!(app.focus.get().is_none());

    press(&mut app, KeyCode::Esc);
    assert!(matches!(app.overlay, Overlay::None), "the second closes it");
}

/// Clicking a tab in the bar switches to that screen; the zones the bar
/// reports really land on their labels.
#[test]
fn clicking_tabs_switches_screens() {
    let mut app = app();
    for target in [
        Screen::Lexicon,
        Screen::Project,
        Screen::Reader,
        Screen::Shelf,
    ] {
        render(&mut app, 120, 40);
        let rect = app
            .zones
            .rect_of(crate::ui::kit::ZoneId::tab(target))
            .unwrap_or_else(|| panic!("no zone for {target:?}"));
        click(&mut app, rect.x + rect.width / 2, rect.y);
        assert_eq!(app.screen, target);
    }
}

/// The wheel over the tab bar cycles screens (down = next, up = previous).
#[test]
fn wheel_over_tab_bar_cycles_screens() {
    let mut app = app();
    render(&mut app, 120, 40);
    let tabs = app.last_skeleton.unwrap().tabs;
    app.on_mouse(ev(MouseEventKind::ScrollDown, tabs.x + 2, tabs.y));
    assert_eq!(app.screen, Screen::Project);
    render(&mut app, 120, 40);
    app.on_mouse(ev(MouseEventKind::ScrollUp, tabs.x + 2, tabs.y));
    assert_eq!(app.screen, Screen::Shelf);
}

/// Clicking the breadcrumb / header goes home to the Shelf.
#[test]
fn header_click_goes_home() {
    let mut app = app();
    app.screen = Screen::Reader;
    render(&mut app, 80, 24);
    click(&mut app, 2, 0); // header is row 0
    assert_eq!(app.screen, Screen::Shelf);
}

/// A click off an open overlay dismisses it (the overlay's Esc).
#[test]
fn click_outside_overlay_dismisses() {
    let mut app = app();
    app.overlay = Overlay::Help(0);
    render(&mut app, 120, 40);
    click(&mut app, 0, 0); // top-left corner is outside the centered modal
    assert!(matches!(app.overlay, Overlay::None));
}

/// Clicking a confirm dialog's confirm button runs its wrapped action.
///
/// The button's position is read from the registry rather than recomputed
/// here. A test that re-derives the geometry can only ever check that two
/// copies of the arithmetic agree, which is the thing that went wrong.
#[test]
fn clicking_confirm_button_runs_action() {
    let mut app = app();
    app.overlay = Overlay::confirm("Title", "Body", Action::Goto(Screen::Lexicon));
    render(&mut app, 80, 24);
    let rect = app
        .zones
        .rect_of(crate::ui::kit::ZoneId::button(
            crate::app::overlay::DIALOG_CONFIRM,
        ))
        .expect("the confirm button should be registered");
    click(&mut app, rect.x + rect.width / 2, rect.y);
    assert!(matches!(app.overlay, Overlay::None));
    assert_eq!(app.screen, Screen::Lexicon);
}

/// And its cancel button closes without running anything.
#[test]
fn clicking_cancel_closes_without_acting() {
    let mut app = app();
    let before = app.screen;
    app.overlay = Overlay::confirm("Title", "Body", Action::Goto(Screen::Lexicon));
    render(&mut app, 80, 24);
    let rect = app
        .zones
        .rect_of(crate::ui::kit::ZoneId::button(
            crate::app::overlay::DIALOG_CANCEL,
        ))
        .expect("the cancel button should be registered");
    click(&mut app, rect.x + rect.width / 2, rect.y);
    assert!(matches!(app.overlay, Overlay::None));
    assert_eq!(app.screen, before, "cancel must not run the action");
}

/// A click inside a modal but on none of its controls does nothing — it is
/// inert, not a dismiss.
#[test]
fn clicking_dead_space_inside_a_modal_is_inert() {
    let mut app = app();
    app.overlay = Overlay::confirm("Title", "Body", Action::Goto(Screen::Lexicon));
    render(&mut app, 80, 24);
    let frame = app
        .zones
        .rect_of(crate::ui::kit::ZoneId::bare(
            crate::ui::kit::ZoneKind::ModalFrame,
        ))
        .expect("the modal frame should be registered");
    // The middle of the frame, well away from the title and button rows.
    click(
        &mut app,
        frame.x + frame.width / 2,
        frame.y + frame.height / 2,
    );
    assert!(
        !matches!(app.overlay, Overlay::None),
        "dead space inside a modal must not close it"
    );
}
