//! Footer composition: a screen-local binding for a global key (the
//! Lexicon's Tab = section) must not leave the global hint for the same key
//! standing next to it in the same row.

use crate::app::*;

fn app() -> App {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    App::new(EventTx(tx), AppConfig::default())
}

#[test]
fn lexicon_footer_says_tab_once_and_reader_keeps_the_global_one() {
    let mut app = app();

    app.screen = Screen::Lexicon;
    let hints = app.footer_hints();
    assert_eq!(
        hints.iter().filter(|h| h.key == "Tab").count(),
        1,
        "Tab must be advertised once: {hints:?}"
    );
    assert!(
        hints.iter().any(|h| h.key == "Tab" && h.label == "section"),
        "the screen's own Tab meaning wins: {hints:?}"
    );
    // The other globals still show.
    assert!(
        hints.iter().any(|h| h.key == "⌃K"),
        "palette hint stays: {hints:?}"
    );

    app.screen = Screen::Reader;
    let hints = app.footer_hints();
    assert!(
        hints.iter().any(|h| h.key == "Tab" && h.label == "focus"),
        "Reader binds no Tab itself, so the global focus hint stays: {hints:?}"
    );
}
