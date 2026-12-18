//! clipboard_tests (moved verbatim from `app/mod.rs`; behavior unchanged).

use crate::app::*;

fn app() -> App {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    App::new(EventTx(tx), AppConfig::default())
}

/// `apply` used to write OSC-52 to stdout itself, which only a terminal
/// reads — so the window's `y` and `⌃B` toasted "copied" and copied
/// nothing. It records the request; the front end owns the sink.
#[test]
fn a_copy_command_records_a_request_rather_than_writing_to_stdout() {
    for (action, want) in [
        (
            Action::ReaderCopy {
                text: "แถวหนึ่ง".to_string(),
                lines: 1,
            },
            "แถวหนึ่ง",
        ),
        (
            Action::ReaderCopy {
                text: "a block".to_string(),
                lines: 1,
            },
            "a block",
        ),
    ] {
        let mut app = app();
        app.apply(action);
        assert_eq!(app.clipboard_request.as_deref(), Some(want));
        assert!(app.toast.is_some(), "the copy is reported");
    }
}

#[test]
fn the_front_ends_sink_is_handed_the_text_once() {
    let mut app = app();
    app.apply(Action::ReaderCopy {
        text: "once".to_string(),
        lines: 1,
    });

    let mut seen = Vec::new();
    app.drain_clipboard(|t| {
        seen.push(t.to_string());
        Ok(())
    });
    app.drain_clipboard(|t| {
        seen.push(t.to_string());
        Ok(())
    });

    assert_eq!(seen, vec!["once".to_string()]);
}

#[test]
fn a_sink_that_fails_says_so_instead_of_claiming_the_copy() {
    let mut app = app();
    app.apply(Action::ReaderCopy {
        text: "blocked".to_string(),
        lines: 1,
    });
    app.drain_clipboard(|_| Err(std::io::Error::other("no clipboard")));
    let msg = app.toast.as_ref().expect("a toast").msg.clone();
    assert!(msg.contains("couldn't copy"), "got {msg:?}");
}
