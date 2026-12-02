//! Refine chrome: toolbar actions, hints, frame layout, approval modal, and
//! status band (from refine.rs; unchanged).

use ratatui::Frame;
use ratatui::crossterm::event::KeyCode;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};

use crate::app::Action;
use crate::app::action_table::Act;
use crate::model::Project;
use crate::theme::{self, Theme};
use crate::ui::input::{self as text_input};

use super::session_ui::RefinePending;
use super::{R_APPROVAL, R_COMPACT, R_COPY, R_EXPORT, R_NEW, R_SESSIONS, R_TASKS, R_UNDO};

impl super::RefineScreen {
    /// This screen's commands, availability resolved for this frame.
    ///
    /// Every accelerator here is a chord: the input field owns the plain keys,
    /// so a single-letter binding would be swallowed the moment the transcript
    /// has focus. See [`crate::app::action_table`].
    pub fn actions(&self, project: Option<&Project>) -> Vec<Act> {
        self.acts(project.is_some())
    }

    /// The table, from the one thing its availability turns on. `render` knows
    /// only whether a project is open, not which one.
    pub(super) fn acts(&self, has_project: bool) -> Vec<Act> {
        use crate::agents::refine::ApprovalMode;
        use crate::app::action_table::Accel;

        // While the session picker or an approval prompt is up, the keyboard
        // belongs to it. The controls grey out rather than vanishing.
        let live = has_project && self.picker.is_none() && self.pending.is_empty();
        let mode = match self.approval_mode {
            ApprovalMode::Auto => "auto",
            ApprovalMode::Ask => "ask",
            ApprovalMode::Always => "always",
        };
        vec![
            Act::toolbar(R_NEW, "new", Accel::ctrl('n')).when(live),
            Act::toolbar(R_SESSIONS, "sessions", Accel::ctrl('o'))
                .count(self.sessions.len() as u32)
                .when(live),
            Act::toolbar(R_APPROVAL, "approve", Accel::ctrl_code(KeyCode::Tab))
                .cycle()
                .value(mode)
                .when(live),
            Act::menu(R_COMPACT, "compact conversation", Accel::ctrl('y')).when(live),
            Act::menu(R_EXPORT, "export to markdown", Accel::ctrl('e')).when(live),
            Act::menu(R_UNDO, "undo last chapter edit", Accel::ctrl('u')).when(live),
            Act::menu(R_COPY, "copy selected block", Accel::ctrl('b'))
                .when(live && self.selected.is_some()),
            Act::menu(R_TASKS, "sub-agent tasks", Accel::ctrl('g'))
                .count(self.running_subagents() as u32)
                .when(has_project),
        ]
    }

    /// Run the action `id` stands for, however it was reached. `None` means
    /// no such action here.
    pub fn run(&mut self, id: u16, project: Option<&Project>) -> Option<Action> {
        let _ = project;
        self.run_action(id)
    }

    pub(super) fn run_action(&mut self, id: u16) -> Option<Action> {
        Some(match id {
            R_NEW => Action::RefineNewSession,
            R_SESSIONS => Action::RefineOpenSessions,
            // Cycles always-approve → ask → auto.
            R_APPROVAL => Action::RefineCycleApprovalMode,
            R_COMPACT => Action::RefineCompact,
            R_EXPORT => Action::RefineExport,
            R_UNDO => Action::RefineUndo,
            R_COPY => Action::RefineCopyBlock {
                text: self.copy_selected()?,
            },
            R_TASKS => {
                self.toggle_tasks();
                return None;
            }
            _ => return None,
        })
    }

    pub fn hints(&self) -> &'static [(&'static str, &'static str)] {
        if self.child.is_some() {
            &[("↑↓", "scroll"), ("⌃C", "stop it"), ("q", "close")]
        } else if self.tasks.is_some() {
            &[
                ("↑↓", "select"),
                ("↵", "open"),
                ("x", "stop"),
                ("h", "hide done"),
                ("esc", "close"),
            ]
        } else if self.picker.is_some() {
            &[
                ("↑↓", "select"),
                ("↵", "open"),
                ("n", "new"),
                ("d", "delete"),
                ("esc", "close"),
            ]
        } else if self.in_flight {
            &[("⌃C", "interrupt"), ("⌃End", "bottom"), ("↑↓", "scroll")]
        } else if self.focused {
            &[
                ("↵", "send"),
                ("@", "mention"),
                ("/", "cmd"),
                ("↑↓", "blocks"),
            ]
        } else {
            &[
                ("↑↓", "block"),
                ("←→", "fold"),
                ("⇧↑↓", "your turns"),
                ("⌃R", "fold all"),
                ("type", "write"),
            ]
        }
    }

    pub fn render(
        &mut self,
        ui: &mut crate::ui::kit::Ui,
        area: Rect,
        has_project: bool,
        acts: &[Act],
    ) {
        let theme: &Theme = ui.theme;
        let frame = ui.frame_count;
        if !has_project {
            let f: &mut Frame = ui.frame;
            self.render_no_project(f, area, theme);
            return;
        }
        let input_h = 3;
        let status = self.status_line(frame, theme);

        let card_h = self.ask_card_height(area);
        let mut constraints = vec![Constraint::Min(3)];
        if card_h > 0 {
            constraints.push(Constraint::Length(card_h));
        }
        if !self.plan.is_empty() {
            let plan_h = (self.plan.len() as u16 + 2).clamp(4, 10);
            constraints.push(Constraint::Length(plan_h));
        }
        if !self.subagents.is_empty() {
            let subagent_h = (self.subagents.len() as u16 + 2).clamp(3, 7);
            constraints.push(Constraint::Length(subagent_h));
        }
        // The status band is always there now: it is where this screen's
        // controls live, and a row that comes and go with the status line
        // would take them with it.
        constraints.push(Constraint::Length(1));
        constraints.push(Constraint::Length(input_h));

        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints(constraints)
            .split(area);
        let band = rows[rows.len() - 2];

        let toolbar = crate::ui::kit::toolbar::Toolbar::new(acts)
            .has_menu(true)
            .render(
                ui,
                Rect {
                    x: band.x + 1,
                    width: band.width.saturating_sub(2),
                    height: 1,
                    ..band
                },
            );

        let mut next = 1;
        if card_h > 0 {
            self.render_ask_card(ui, rows[next]);
            next += 1;
        }

        // Disjoint field borrows: the frame to draw into, the registry to
        // record interactive rects in.
        let zones: &mut crate::ui::kit::Zones = ui.zones;
        let f: &mut Frame = ui.frame;

        self.render_transcript(f, zones, rows[0], frame, theme);
        let input_row = rows[rows.len() - 1];
        if !self.plan.is_empty() {
            self.render_plan(f, rows[next], theme);
            next += 1;
        }
        if !self.subagents.is_empty() {
            self.render_subagents(f, rows[next], frame, theme);
        }
        if let Some(status) = status {
            // Whatever the toolbar left of the band, right of it.
            let x = band.x + 1 + toolbar.cols.saturating_add(2);
            self.render_status(
                f,
                Rect {
                    x,
                    width: (band.x + band.width).saturating_sub(x),
                    ..band
                },
                status,
                theme,
            );
        }
        self.render_input(f, input_row, theme);
        if let Some(id) = self.child.clone() {
            self.render_child(f, area, &id, theme);
        } else if self.tasks.is_some() {
            self.render_tasks(f, zones, area, frame, theme);
        } else if self.picker.is_some() {
            self.render_session_picker(f, area, theme);
        } else if matches!(self.pending.front(), Some(RefinePending::Approval { .. })) {
            self.render_approval(f, area, theme);
        } else if self.pending.is_empty() {
            self.render_popup(f, zones, area, input_row.y, theme);
        }
    }

    /// The approval gate stays a modal: it is a yes/no over an edit that is
    /// already written, and a hard edge is the point. The question card is not,
    /// because the conversation is what the question is about.
    fn render_approval(&self, f: &mut Frame, area: Rect, theme: &Theme) {
        let Some(RefinePending::Approval {
            summary,
            diff,
            scroll,
            ..
        }) = self.pending.front()
        else {
            return;
        };
        let mut lines: Vec<Line> = vec![
            Line::from(Span::styled(
                summary.clone(),
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::raw(""),
        ];
        for l in diff.lines() {
            let color = if l.starts_with('+') {
                theme.status_done
            } else if l.starts_with('-') {
                theme.status_failed
            } else {
                theme.ink_soft
            };
            lines.push(Line::from(Span::styled(
                l.to_string(),
                Style::default().fg(color),
            )));
        }

        let w = area.width.min(72);
        let h = (lines.len() as u16 + 4)
            .min(area.height.saturating_sub(2))
            .max(7);
        let modal = Rect {
            x: area.x + (area.width.saturating_sub(w)) / 2,
            y: area.y + (area.height.saturating_sub(h)) / 2,
            width: w,
            height: h,
        };
        f.render_widget(Clear, modal);
        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(theme.accent))
            .title(" Approve edit? ")
            .style(Style::default().bg(theme.bg_panel));
        let inner = block.inner(modal);
        f.render_widget(block, modal);

        let hint_row = Rect {
            y: inner.y + inner.height.saturating_sub(1),
            height: 1,
            ..inner
        };
        let body = Rect {
            height: inner.height.saturating_sub(1),
            ..inner
        };
        // The diff scrolls now rather than stopping at twenty lines, so what is
        // being approved can actually be read before approving it.
        let max = (lines.len() as u16).saturating_sub(body.height);
        f.render_widget(
            Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .scroll(((*scroll as u16).min(max), 0)),
            body,
        );
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "↵ accept   ·   r / Esc reject   ·   ↑↓ scroll",
                Style::default().fg(theme.ink_faint),
            ))),
            hint_row,
        );
    }

    fn render_status(&self, f: &mut Frame, area: Rect, line: Line<'static>, theme: &Theme) {
        if area.height == 0 || area.width <= 2 {
            return;
        }
        let inset = Rect {
            x: area.x + 1,
            width: area.width - 2,
            ..area
        };
        f.render_widget(
            Paragraph::new(line).style(Style::default().bg(theme.bg_panel)),
            inset,
        );
    }
    pub(super) fn render_input(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let border = if self.focused {
            theme.accent
        } else {
            theme.rule
        };
        let title = if self.last_scope.is_empty() {
            " message ".to_string()
        } else {
            let scope = self
                .last_scope
                .iter()
                .map(|t| t.token())
                .collect::<Vec<_>>()
                .join(" ");
            format!(" scope: {scope} ")
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .border_set(theme::hairline_set())
            .border_style(Style::default().fg(border))
            .title(Span::styled(title, Style::default().fg(theme.ink_faint)))
            .style(Style::default().bg(theme.bg_panel));
        let inner = block.inner(area);
        f.render_widget(block, area);
        self.input_area = inner;
        if inner.width == 0 || inner.height == 0 {
            return;
        }

        let prompt = "› ";
        let field_w = (inner.width as usize).saturating_sub(prompt.len());
        if self.input.is_empty() && !self.focused {
            let para = Paragraph::new(Line::from(vec![
                Span::styled(prompt, Style::default().fg(theme.ink_faint)),
                Span::styled(
                    "type to chat — Esc releases the keyboard",
                    Style::default().fg(theme.ink_faint),
                ),
            ]))
            .style(Style::default().bg(theme.bg_panel));
            f.render_widget(para, inner);
            return;
        }

        let (before, after) = text_input::caret_halves(&self.input, self.cursor, field_w);
        let mut spans = vec![
            Span::styled(prompt, Style::default().fg(theme.accent)),
            Span::styled(before, Style::default().fg(theme.ink)),
        ];
        if self.focused {
            spans.push(Span::styled(
                "▏",
                Style::default()
                    .fg(theme.stream_cursor)
                    .add_modifier(Modifier::BOLD),
            ));
        }
        spans.push(Span::styled(after, Style::default().fg(theme.ink)));
        f.render_widget(
            Paragraph::new(Line::from(spans)).style(Style::default().bg(theme.bg_panel)),
            inner,
        );
    }
}
