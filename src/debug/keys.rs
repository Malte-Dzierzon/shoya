//! Keyboard control for the debug monitor (`q`/Esc quits, arrows move,
//! `f` toggles follow, Tab switches panes).

use ratatui::crossterm::event::{KeyCode, KeyModifiers};

use crate::debug::monitor::Monitor;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pane {
    Calls,
    Log,
}
/// Handle one keypress. Returns true when the monitor should quit.
pub(crate) fn handle_key(m: &mut Monitor, code: KeyCode, mods: KeyModifiers) -> bool {
    match code {
        KeyCode::Char('q') | KeyCode::Esc => return true,
        KeyCode::Char('c') if mods.contains(KeyModifiers::CONTROL) => return true,
        KeyCode::Tab => {
            m.pane = match m.pane {
                Pane::Log => Pane::Calls,
                Pane::Calls => Pane::Log,
            };
        }
        KeyCode::Char('f') => {
            m.follow = !m.follow;
            if m.follow {
                m.log_sel = m.rows.len().saturating_sub(1);
            }
        }
        KeyCode::Up | KeyCode::Char('k') => move_sel(m, true),
        KeyCode::Down | KeyCode::Char('j') => move_sel(m, false),
        KeyCode::PageUp => {
            for _ in 0..10 {
                move_sel(m, true);
            }
        }
        KeyCode::PageDown => {
            for _ in 0..10 {
                move_sel(m, false);
            }
        }
        KeyCode::Home => {
            set_sel(m, 0);
            m.follow = false;
        }
        KeyCode::End => {
            m.follow = true;
            let (log_last, call_last) = (m.rows.len(), m.table_rows().len());
            m.log_sel = log_last.saturating_sub(1);
            m.call_sel = call_last.saturating_sub(1);
        }
        _ => {}
    }
    false
}

pub(crate) fn move_sel(m: &mut Monitor, up: bool) {
    m.follow = false;
    if m.pane == Pane::Log {
        if up {
            m.log_sel = m.log_sel.saturating_sub(1);
        } else if m.log_sel + 1 < m.rows.len() {
            m.log_sel += 1;
        }
    } else if up {
        m.call_sel = m.call_sel.saturating_sub(1);
    } else if m.call_sel + 1 < m.table_rows().len() {
        m.call_sel += 1;
    }
}

pub(crate) fn set_sel(m: &mut Monitor, idx: usize) {
    if m.pane == Pane::Log {
        m.log_sel = idx.min(m.rows.len().saturating_sub(1));
    } else {
        m.call_sel = idx.min(m.table_rows().len().saturating_sub(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::debug::bus::{FEED_FILE, SNAPSHOT_FILE};
    use crate::debug::feed::{MonitorPaths, MonitorRow, RowKind};
    use crate::debug::monitor::Monitor;
    use ratatui::crossterm::event::{KeyCode, KeyModifiers};

    fn test_paths(tag: &str) -> MonitorPaths {
        let dir = std::env::temp_dir().join(format!("honya-debugmon-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        MonitorPaths {
            feed: dir.join(FEED_FILE),
            snapshot: dir.join(SNAPSHOT_FILE),
        }
    }

    #[test]
    fn selections_clamp_and_follow_rearms_on_end() {
        let paths = test_paths("sel");
        let mut m = Monitor::new(paths);
        m.rows.push_back(MonitorRow {
            ts_ms: 0,
            kind: RowKind::Log,
            level: "info".to_string(),
            text: "a".to_string(),
            call_id: None,
            detail: Vec::new(),
        });
        set_sel(&mut m, 99);
        assert_eq!(m.log_sel, 0, "clamps to the single row");
        move_sel(&mut m, false);
        assert_eq!(m.log_sel, 0, "cannot move past the end");
        handle_key(&mut m, KeyCode::End, KeyModifiers::empty());
        assert!(m.follow);
    }
}
