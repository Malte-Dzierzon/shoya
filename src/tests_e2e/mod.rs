//! Crate-internal runtime tests: UI render smoke tests plus a full backend end-to-end
//! (synthetic EPUB -> cleanse -> mock translation pipeline -> translated file on disk).

mod bindings;
mod corpus;
mod export_epub;
mod live;
mod pipeline;
mod qa;
mod recovery;
mod refine;
mod settings_ui;
mod shelf;

use std::path::PathBuf;
use std::sync::Arc;

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::overlay::Overlay;
use crate::app::{Action, ActiveProject, App, Screen, Toast};
use crate::model::{AppConfig, EventTx, LogLevel, ModelSet, TargetLanguage};

fn fresh_app() -> App {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    App::new(EventTx(tx), AppConfig::default())
}

/// Serializes EVERY test that mutates process environment variables. `set_var` /
/// `remove_var` rewrite the shared C `environ`, so a concurrent set from one test
/// races a read/set from any other test regardless of the variable name (it is
/// `unsafe` for exactly this reason). One global lock — held across each test's
/// whole set/use/remove window — is the only sound guard. Poisoning is tolerated
/// so one failing test doesn't cascade. Acquire this before touching env in tests.
/// Shared with the `live_settings_tests` whose save paths hit the same variable.
pub(crate) static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
