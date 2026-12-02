//! Refine keyboard and mouse input (from refine.rs; unchanged).

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::Action;
use crate::app::action_table::{self, Act};
use crate::model::{Project, RefineSubagentStatus};
use crate::ui::input::{self, EditOpts, Edited};
use crate::ui::mouse::{MouseGesture, MouseInput};

use super::Popup;
use super::session_ui::{AskSession, RefinePending, ask_record};

impl super::RefineScreen {
    /// The card answers to the pointer too: an option is a row the list
    /// registered while drawing it, so nothing here recomputes where one went.
    fn handle_pending_mouse(
        &mut self,
        m: MouseInput,
        zone: Option<crate::ui::kit::ZoneId>,
    ) -> Action {
        use crate::ui::kit::ZoneKind;

        if matches!(self.pending.front(), Some(RefinePending::Approval { .. })) {
            return match m.gesture {
                MouseGesture::ScrollUp => self.scroll_approval(-3),
                MouseGesture::ScrollDown => self.scroll_approval(3),
                _ => Action::None,
            };
        }
        let Some(RefinePending::Ask(s)) = self.pending.front_mut() else {
            return Action::None;
        };
        match m.gesture {
            MouseGesture::ScrollUp => s.row = s.row.saturating_sub(1),
            MouseGesture::ScrollDown => s.row = (s.row + 1).min(s.box_row()),
            MouseGesture::RightClick => {}
            MouseGesture::Click { .. } => match zone.map(|z| (z.kind, z.index)) {
                Some((ZoneKind::Row, i)) if (i as usize) < s.box_row() => {
                    s.row = i as usize;
                    s.commit_row();
                }
                Some((ZoneKind::TextSurface, _)) => s.row = s.box_row(),
                _ => {}
            },
        }
        Action::None
    }

    /// Hand the answer back to the agent and take the card down.
    ///
    /// The card is gone once it is answered, so what was asked and what was
    /// decided is left in the transcript — a decision is part of the
    /// conversation, not a dialog that happened to it.
    fn resolve_front(&mut self, id: u64, answer: String) -> Action {
        if let Some(RefinePending::Ask(s)) = self.pending.front() {
            let record = ask_record(s, &answer);
            self.notice(record);
        }
        self.pending.pop_front();
        self.follow = true;
        Action::RefineRespondInteraction { id, answer }
    }

    fn handle_pending_key(&mut self, key: KeyEvent) -> Action {
        let Some(front) = self.pending.front() else {
            return Action::None;
        };
        let id = front.id();
        if matches!(front, RefinePending::Approval { .. }) {
            return match key.code {
                KeyCode::Enter | KeyCode::Char('y') => {
                    self.resolve_front(id, "approve".to_string())
                }
                KeyCode::Esc | KeyCode::Char('r') | KeyCode::Char('n') => {
                    self.resolve_front(id, String::new())
                }
                KeyCode::Up | KeyCode::Char('k') => self.scroll_approval(-1),
                KeyCode::Down | KeyCode::Char('j') => self.scroll_approval(1),
                KeyCode::PageUp => self.scroll_approval(-10),
                KeyCode::PageDown => self.scroll_approval(10),
                _ => Action::None,
            };
        }
        let done = match self.pending.front_mut() {
            Some(RefinePending::Ask(s)) => Self::fold_ask_key(s, key),
            _ => None,
        };
        match done {
            Some(answer) => self.resolve_front(id, answer),
            None => Action::None,
        }
    }

    fn scroll_approval(&mut self, delta: isize) -> Action {
        if let Some(RefinePending::Approval { scroll, .. }) = self.pending.front_mut() {
            *scroll = scroll.saturating_add_signed(delta);
        }
        Action::None
    }

    /// Fold one key into the card. `Some` is the reply to send; an empty reply
    /// is a dismissal, which is what the agent already treats it as.
    ///
    /// Only keys that cannot be typed navigate. That is the whole point of the
    /// card: the box is always live, so a letter is always a letter — there is
    /// no mode to notice being in. The caret keeps Home/End and the word-wise
    /// Ctrl-arrows; bare ←/→ move between questions instead.
    fn fold_ask_key(s: &mut AskSession, key: KeyEvent) -> Option<String> {
        use ratatui::crossterm::event::KeyModifiers;

        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && key.code == KeyCode::Char('s') {
            return Some(serde_json::to_string(&s.values()).unwrap_or_default());
        }
        if key.code != KeyCode::Esc {
            s.confirm_dismiss = false;
        }
        match key.code {
            KeyCode::Esc => {
                // Losing a typed answer to a stray Esc is worse than pressing
                // it twice, and a second Esc is cheaper than a dialog over a
                // card that deliberately is not one.
                if s.is_dirty() && !s.confirm_dismiss {
                    s.confirm_dismiss = true;
                    return None;
                }
                return Some(String::new());
            }
            KeyCode::Up => {
                s.row = s.row.saturating_sub(1);
                return None;
            }
            KeyCode::Down => {
                s.row = (s.row + 1).min(s.box_row());
                return None;
            }
            KeyCode::Left | KeyCode::BackTab if !ctrl => {
                let at = s.at.saturating_sub(1);
                s.go_to(at);
                return None;
            }
            KeyCode::Right | KeyCode::Tab if !ctrl => {
                let at = s.at + 1;
                s.go_to(at);
                return None;
            }
            KeyCode::Enter => {
                let on_option = s.row < s.box_row();
                let multiple = s.item().multiple;
                if on_option {
                    s.commit_row();
                    // Several answers may apply, so Enter accumulates instead
                    // of moving on; the user leaves when they are done.
                    if multiple {
                        return None;
                    }
                }
                if s.is_last() {
                    return Some(serde_json::to_string(&s.values()).unwrap_or_default());
                }
                let at = s.at + 1;
                s.go_to(at);
                return None;
            }
            _ => {}
        }

        let box_row = s.box_row();
        let a = s.answer_mut();
        let mut text = std::mem::take(&mut a.text);
        let mut cursor = a.cursor.min(text.len());
        let edited = input::handle(&mut text, &mut cursor, key, EditOpts::default());
        a.text = text;
        a.cursor = cursor;
        if edited == Edited::Changed {
            a.picked.clear();
            // Typing moves the keyboard onto the box, so what Enter will do is
            // visible before it is pressed — and arrowing back up to an option
            // stays an explicit choice to use that option instead.
            s.row = box_row;
        }
        None
    }

    pub fn handle_key(&mut self, key: KeyEvent, project: Option<&Project>, acts: &[Act]) -> Action {
        if self.in_flight
            && key.modifiers.contains(KeyModifiers::CONTROL)
            && key.code == KeyCode::Char('c')
        {
            return Action::RefineCancel;
        }

        // Each of these owns the keyboard while it is up, which is what makes
        // bare letters safe inside them and nowhere else on this screen.
        if self.child.is_some() {
            return self.handle_child_key(key);
        }
        if let Some(sel) = self.tasks {
            return self.handle_tasks_key(key, sel);
        }
        if let Some(sel) = self.picker {
            return self.handle_picker_key(key, sel);
        }
        // Unconditional: a free-text answer used to fall through to the chat
        // input and the action table, so a typed answer landed in the wrong
        // buffer and a `/` opened the command popup over a blocking question.
        if !self.pending.is_empty() {
            return self.handle_pending_key(key);
        }
        // Commands come from the table, ahead of the input, so a chord the
        // screen declares is never eaten by the field being typed into.
        match action_table::hit(acts, &key) {
            action_table::KeyHit::Run(id) => return self.run_action(id).unwrap_or(Action::None),
            action_table::KeyHit::Blocked => return Action::None,
            action_table::KeyHit::Miss => {}
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('r') {
            self.fold_all();
            return Action::None;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::End {
            self.jump_bottom();
            return Action::None;
        }
        // With the input unfocused the transcript has the keyboard, and what
        // focus *is* there is a block cursor. Typing still starts a message,
        // so nothing single-letter can be bound here.
        if !self.focused {
            let shift = key.modifiers.contains(KeyModifiers::SHIFT);
            match key.code {
                KeyCode::Enter
                    if self
                        .selected
                        .and_then(|i| self.blocks.get(i))
                        .and_then(|b| b.subagent_id())
                        .is_some() =>
                {
                    self.child = self
                        .selected
                        .and_then(|i| self.blocks.get(i))
                        .and_then(|b| b.subagent_id())
                        .map(str::to_string);
                    self.child_scroll = 0;
                    return Action::None;
                }
                KeyCode::Char(_) | KeyCode::Enter => self.focused = true,
                KeyCode::Up if shift => {
                    self.jump_turn(-1);
                    return Action::None;
                }
                KeyCode::Down if shift => {
                    self.jump_turn(1);
                    return Action::None;
                }
                KeyCode::Up => {
                    self.move_cursor(-1);
                    return Action::None;
                }
                KeyCode::Down => {
                    self.move_cursor(1);
                    return Action::None;
                }
                KeyCode::Left => {
                    self.fold_selected(false);
                    return Action::None;
                }
                KeyCode::Right => {
                    self.fold_selected(true);
                    return Action::None;
                }
                KeyCode::PageUp => {
                    self.selected = None;
                    self.scroll_up(5);
                    return Action::None;
                }
                KeyCode::PageDown => {
                    self.selected = None;
                    self.scroll_down(5);
                    return Action::None;
                }
                _ => return Action::None,
            }
        }

        if !matches!(self.popup, Popup::None) {
            match key.code {
                KeyCode::Up => {
                    self.popup_move(-1);
                    return Action::None;
                }
                KeyCode::Down => {
                    self.popup_move(1);
                    return Action::None;
                }
                KeyCode::Tab | KeyCode::Enter => {
                    self.accept_popup();
                    return Action::None;
                }
                KeyCode::Esc => {
                    self.popup = Popup::None;
                    return Action::None;
                }
                _ => {}
            }
        }

        // Text editing swallows recognized keys, then refreshes popups.
        if input::handle(&mut self.input, &mut self.cursor, key, EditOpts::default())
            != Edited::Ignored
        {
            self.refresh_popup(project);
            return Action::None;
        }

        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        match key.code {
            KeyCode::Enter => self.submit(),
            KeyCode::Esc => {
                self.focused = false;
                Action::None
            }
            // Nothing is typed, so an arrow has nothing to do in the field —
            // it may as well be the block cursor, and then the cursor needs no
            // separate step to reach.
            KeyCode::Up if self.input.is_empty() => {
                if shift {
                    self.jump_turn(-1);
                } else {
                    self.move_cursor(-1);
                }
                Action::None
            }
            KeyCode::Down if self.input.is_empty() => {
                if shift {
                    self.jump_turn(1);
                } else {
                    self.move_cursor(1);
                }
                Action::None
            }
            KeyCode::Left if self.input.is_empty() && self.selected.is_some() => {
                self.fold_selected(false);
                Action::None
            }
            KeyCode::Right if self.input.is_empty() && self.selected.is_some() => {
                self.fold_selected(true);
                Action::None
            }
            KeyCode::PageUp => {
                self.selected = None;
                self.scroll_up(5);
                Action::None
            }
            KeyCode::PageDown => {
                self.selected = None;
                self.scroll_down(5);
                Action::None
            }
            _ => Action::None,
        }
    }

    fn handle_picker_key(&mut self, key: KeyEvent, sel: usize) -> Action {
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.picker = Some(sel.saturating_sub(1));
                Action::None
            }
            KeyCode::Down | KeyCode::Char('j') => {
                let max = self.sessions.len().saturating_sub(1);
                self.picker = Some((sel + 1).min(max));
                Action::None
            }
            KeyCode::Enter => {
                let action = self
                    .sessions
                    .get(sel)
                    .map(|s| Action::RefineSwitchSession { id: s.id.clone() })
                    .unwrap_or(Action::None);
                self.picker = None;
                action
            }
            KeyCode::Char('n') => {
                self.picker = None;
                Action::RefineNewSession
            }
            KeyCode::Char('d') | KeyCode::Char('x') => self
                .sessions
                .get(sel)
                .map(|s| Action::RefineDeleteSession { id: s.id.clone() })
                .unwrap_or(Action::None),
            KeyCode::Esc => {
                self.picker = None;
                Action::None
            }
            _ => Action::None,
        }
    }

    /// Mouse: while the session picker is open it owns every gesture (wheel walks
    /// the list, click selects / opens, right-click closes); while a slash/mention
    /// popup is open the wheel moves its selection and a click on a row accepts
    /// it. Otherwise the wheel scrolls the transcript and a click focuses input.
    pub fn handle_mouse(&mut self, m: MouseInput, zone: Option<crate::ui::kit::ZoneId>) -> Action {
        if self.child.is_some() {
            match m.gesture {
                MouseGesture::ScrollUp => self.child_scroll = self.child_scroll.saturating_sub(3),
                MouseGesture::ScrollDown => self.child_scroll = self.child_scroll.saturating_add(3),
                MouseGesture::RightClick => self.child = None,
                _ => {}
            }
            return Action::None;
        }
        if let Some(sel) = self.tasks {
            let rows = self.task_rows();
            match m.gesture {
                MouseGesture::ScrollUp => self.tasks = Some(sel.saturating_sub(1)),
                MouseGesture::ScrollDown => {
                    self.tasks = Some((sel + 1).min(rows.len().saturating_sub(1)))
                }
                MouseGesture::RightClick => self.tasks = None,
                MouseGesture::Click { .. } if m.in_rect(self.tasks_area) => {
                    if let Some(i) = zone.and_then(|z| z.row_index())
                        && i < rows.len()
                    {
                        self.tasks = Some(i);
                    }
                }
                MouseGesture::Click { .. } => self.tasks = None,
            }
            return Action::None;
        }
        if let Some(sel) = self.picker {
            return self.handle_picker_mouse(m, sel);
        }
        if !self.pending.is_empty() {
            return self.handle_pending_mouse(m, zone);
        }
        if !matches!(self.popup, Popup::None) {
            match m.gesture {
                MouseGesture::ScrollUp => {
                    self.popup_move(-1);
                    return Action::None;
                }
                MouseGesture::ScrollDown => {
                    self.popup_move(1);
                    return Action::None;
                }
                MouseGesture::Click { .. } if m.in_rect(self.popup_area) => {
                    // The entry's index comes from the registry rather than
                    // from the popup origin plus the scroll offset.
                    if let Some(idx) = zone.and_then(|z| z.row_index())
                        && self.popup_select(idx)
                    {
                        self.accept_popup();
                    }
                    return Action::None;
                }
                MouseGesture::RightClick => {
                    self.popup = Popup::None;
                    return Action::None;
                }
                _ => {}
            }
        }
        if m.is_scroll() {
            self.selected = None;
            match m.gesture {
                MouseGesture::ScrollUp => self.scroll_up(3),
                _ => self.scroll_down(3),
            }
            return Action::None;
        }
        // A click in the transcript selects the block it landed on, and folds
        // it if there is anything behind the fold. The rect comes from the
        // registry, so it is the one that was drawn.
        if m.is_click() && m.in_rect(self.transcript_area) {
            if let Some(i) = zone.and_then(|z| z.row_index())
                && i < self.blocks.len()
            {
                self.selected = Some(i);
                self.follow = false;
                self.blocks[i].toggle();
                return Action::None;
            }
            return Action::None;
        }
        if m.is_click() {
            self.focused = true;
            self.selected = None;
        }
        Action::None
    }

    fn handle_picker_mouse(&mut self, m: MouseInput, sel: usize) -> Action {
        match m.gesture {
            MouseGesture::ScrollUp => {
                self.picker = Some(sel.saturating_sub(1));
                Action::None
            }
            MouseGesture::ScrollDown => {
                let max = self.sessions.len().saturating_sub(1);
                self.picker = Some((sel + 1).min(max));
                Action::None
            }
            MouseGesture::Click { double } => {
                if !m.in_rect(self.picker_area) {
                    self.picker = None;
                    return Action::None;
                }
                let idx = self.picker_start + (m.row - self.picker_area.y) as usize;
                if idx >= self.sessions.len() {
                    return Action::None;
                }
                let already = sel == idx;
                self.picker = Some(idx);
                if double || already {
                    let action = self
                        .sessions
                        .get(idx)
                        .map(|s| Action::RefineSwitchSession { id: s.id.clone() })
                        .unwrap_or(Action::None);
                    self.picker = None;
                    return action;
                }
                Action::None
            }
            MouseGesture::RightClick => {
                self.picker = None;
                Action::None
            }
        }
    }

    fn handle_tasks_key(&mut self, key: KeyEvent, sel: usize) -> Action {
        let rows = self.task_rows();
        let last = rows.len().saturating_sub(1);
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.tasks = Some(sel.saturating_sub(1));
                Action::None
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.tasks = Some((sel + 1).min(last));
                Action::None
            }
            KeyCode::Char('h') => {
                self.tasks_hide_done = !self.tasks_hide_done;
                self.tasks = Some(0);
                Action::None
            }
            KeyCode::Enter => {
                if let Some(run) = rows.get(sel).and_then(|i| self.subagents.get(*i)) {
                    self.child = Some(run.id.clone());
                    self.child_scroll = 0;
                    self.tasks = None;
                }
                Action::None
            }
            KeyCode::Char('x') | KeyCode::Delete => rows
                .get(sel)
                .and_then(|i| self.subagents.get(*i))
                .filter(|r| r.status == RefineSubagentStatus::Running)
                .map(|r| Action::RefineCancelSubagent { id: r.id.clone() })
                .unwrap_or(Action::None),
            KeyCode::Esc | KeyCode::Char('q') => {
                self.tasks = None;
                Action::None
            }
            _ => Action::None,
        }
    }

    fn handle_child_key(&mut self, key: KeyEvent) -> Action {
        let id = self.child.clone().unwrap_or_default();
        match key.code {
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                Action::RefineCancelSubagent { id }
            }
            KeyCode::Esc | KeyCode::Char('q') => {
                self.child = None;
                Action::None
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.child_scroll = self.child_scroll.saturating_sub(1);
                Action::None
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.child_scroll = self.child_scroll.saturating_add(1);
                Action::None
            }
            KeyCode::PageUp => {
                self.child_scroll = self.child_scroll.saturating_sub(10);
                Action::None
            }
            KeyCode::PageDown => {
                self.child_scroll = self.child_scroll.saturating_add(10);
                Action::None
            }
            _ => Action::None,
        }
    }
}
