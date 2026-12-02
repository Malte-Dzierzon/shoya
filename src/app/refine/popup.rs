//! Refine mention/slash popup (from refine.rs; unchanged).

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};

use crate::app::Action;
use crate::app::overlay::Overlay;
use crate::model::Project;
use crate::theme::{self, Theme};
use crate::ui::input::{self as text_input};
use crate::ui::text::truncate_cols;

use super::Popup;
use crate::app::refine_blocks::{self as blocks};
use super::scope::{
    FIX_REVIEW_NEEDED_PROMPT, SLASH_COMMANDS, mention_candidates, parse_scope,
};

impl super::RefineScreen {
    /// Point the open popup's selection at `idx`; false when out of range.
    pub(super) fn popup_select(&mut self, idx: usize) -> bool {
        match &mut self.popup {
            Popup::Mention { items, sel } if idx < items.len() => {
                *sel = idx;
                true
            }
            Popup::Slash { items, sel } if idx < items.len() => {
                *sel = idx;
                true
            }
            _ => false,
        }
    }

    pub(super) fn submit(&mut self) -> Action {
        let text = self.input.trim().to_string();
        if text.is_empty() {
            return Action::None;
        }
        self.popup = Popup::None;
        self.input.clear();
        self.cursor = 0;

        if text.starts_with('/') {
            return self.run_slash(&text);
        }

        self.follow = true;
        self.last_scope = parse_scope(&text);
        // Plans persist until the agent updates or clears them.
        let id = self.block_id();
        self.push_block(blocks::Block::user(id, text.clone()));
        Action::RefineSubmit { text }
    }

    pub(super) fn run_slash(&mut self, text: &str) -> Action {
        let cmd = text.split_whitespace().next().unwrap_or("");
        let rest = text.split_once(' ').map(|(_, r)| r).unwrap_or("").trim();
        match cmd {
            "/clear" => Action::RefineClear,
            "/cancel" => Action::RefineCancel,
            "/help" => Action::show_overlay(Overlay::Help(0)),
            "/new" => Action::RefineNewSession,
            "/sessions" => Action::RefineOpenSessions,
            "/model" => Action::RefineSetModel {
                model: rest.to_string(),
            },
            "/undo" => Action::RefineUndo,
            "/diff" => Action::RefineOpenDiff,
            "/compact" => Action::RefineCompact,
            "/export" => Action::RefineExport,
            "/resume" => Action::RefineOpenSessions,
            "/grep" => {
                if rest.is_empty() {
                    self.notice("usage: /grep <text>".to_string());
                    self.follow = true;
                    Action::None
                } else {
                    self.input = format!(
                        "Search the whole project for \"{rest}\" and list every chapter and line where it appears."
                    );
                    self.cursor = self.input.len();
                    self.submit()
                }
            }
            "/fix-review-needed" | "/fix-needed-reviews" => {
                self.input = if rest.is_empty() {
                    FIX_REVIEW_NEEDED_PROMPT.to_string()
                } else {
                    format!("{FIX_REVIEW_NEEDED_PROMPT}\n\nScope hint: {rest}")
                };
                self.cursor = self.input.len();
                self.submit()
            }
            "/context" => {
                let pct = if self.context_max > 0 {
                    (self.last_context as u64 * 100 / self.context_max as u64) as u32
                } else {
                    0
                };
                self.notice(format!(
                    "context {} / {} tokens ({pct}% full) · {} blocks · auto-compacts at 80%",
                    super::fmt_tokens(self.last_context),
                    super::fmt_tokens(self.context_max),
                    self.blocks.len()
                ));
                self.follow = true;
                Action::None
            }
            "/delete" => Action::RefineDeleteSession {
                id: self.active_session.clone(),
            },
            "/rename" => {
                if rest.is_empty() {
                    self.notice("usage: /rename <title>".to_string());
                    self.follow = true;
                    Action::None
                } else {
                    Action::RefineRenameSession {
                        title: rest.to_string(),
                    }
                }
            }
            _ => {
                self.notice(format!("unknown command: {cmd}"));
                self.follow = true;
                Action::None
            }
        }
    }

    /// The byte range `[start, cursor)` of the token the caret currently sits in.
    fn current_token(&self) -> (usize, &str) {
        let c = text_input::clamp_cursor(&self.input, self.cursor);
        let start = self.input[..c]
            .rfind(char::is_whitespace)
            .map(|i| i + 1)
            .unwrap_or(0);
        (start, &self.input[start..c])
    }

    pub(super) fn refresh_popup(&mut self, project: Option<&Project>) {
        let (start, token) = self.current_token();
        if let Some(q) = token.strip_prefix('@') {
            let items = mention_candidates(project, q);
            self.popup = if items.is_empty() {
                Popup::None
            } else {
                Popup::Mention { items, sel: 0 }
            };
        } else if start == 0 && token.starts_with('/') {
            let q = token;
            let items: Vec<usize> = SLASH_COMMANDS
                .iter()
                .enumerate()
                .filter(|(_, (name, _))| name.starts_with(q))
                .map(|(i, _)| i)
                .collect();
            self.popup = if items.is_empty() {
                Popup::None
            } else {
                Popup::Slash { items, sel: 0 }
            };
        } else {
            self.popup = Popup::None;
        }
    }

    pub(super) fn popup_move(&mut self, delta: isize) {
        let (len, sel) = match &mut self.popup {
            Popup::Mention { items, sel } => (items.len(), sel),
            Popup::Slash { items, sel } => (items.len(), sel),
            Popup::None => return,
        };
        if len == 0 {
            return;
        }
        let cur = *sel as isize + delta;
        *sel = cur.clamp(0, len as isize - 1) as usize;
    }

    pub(super) fn accept_popup(&mut self) {
        let insert = match &self.popup {
            Popup::Mention { items, sel } => items.get(*sel).map(|c| c.insert.clone()),
            Popup::Slash { items, sel } => {
                items.get(*sel).map(|i| SLASH_COMMANDS[*i].0.to_string())
            }
            Popup::None => None,
        };
        let Some(insert) = insert else {
            self.popup = Popup::None;
            return;
        };
        let (start, _) = self.current_token();
        let c = text_input::clamp_cursor(&self.input, self.cursor);
        let mut replacement = insert;
        replacement.push(' ');
        self.input.replace_range(start..c, &replacement);
        self.cursor = start + replacement.len();
        self.popup = Popup::None;
    }

    pub(super) fn render_popup(
        &mut self,
        f: &mut Frame,
        zones: &mut crate::ui::kit::Zones,
        body: Rect,
        input_top: u16,
        theme: &Theme,
    ) {
        use crate::ui::kit::{ZoneId, ZoneKind};

        let rows: Vec<(String, bool)> = match &self.popup {
            Popup::None => return,
            Popup::Mention { items, sel } => items
                .iter()
                .enumerate()
                .map(|(i, c)| (c.label.clone(), i == *sel))
                .collect(),
            Popup::Slash { items, sel } => items
                .iter()
                .enumerate()
                .map(|(i, ci)| {
                    let (name, help) = SLASH_COMMANDS[*ci];
                    (format!("{name}  {help}"), i == *sel)
                })
                .collect(),
        };
        if rows.is_empty() {
            return;
        }

        let max_rows = rows.len().min(6);
        let selected = rows.iter().position(|(_, selected)| *selected).unwrap_or(0);
        let offset = popup_window_start(rows.len(), selected, max_rows);
        let height = max_rows as u16 + 2;
        let width = body.width.min(52);
        let x = body.x + 1;
        let y = input_top.saturating_sub(height);
        let area = Rect {
            x,
            y,
            width,
            height,
        };

        let block = Block::default()
            .borders(Borders::ALL)
            .border_set(theme::hairline_set())
            .border_style(Style::default().fg(theme.accent))
            .style(Style::default().bg(theme.bg_inset));
        let inner = block.inner(area);
        f.render_widget(Clear, area);
        f.render_widget(block, area);
        self.popup_area = inner;
        self.popup_offset = offset;

        // Each visible entry registers its own index, so a click resolves from
        // the registry rather than from the popup origin plus the scroll
        // offset — the arithmetic that has to be kept in step by hand.
        let label_w = inner.width as usize;
        for (n, (label, selected)) in rows.iter().skip(offset).take(max_rows).enumerate() {
            let rect = Rect {
                x: inner.x,
                y: inner.y + n as u16,
                width: inner.width,
                height: 1,
            };
            if rect.y >= inner.y + inner.height {
                break;
            }
            zones.push(rect, ZoneId::new(ZoneKind::Row, (offset + n) as u32));
            let style = if *selected {
                Style::default()
                    .fg(theme.accent)
                    .bg(theme.bg_inset)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.ink_soft).bg(theme.bg_inset)
            };
            f.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    truncate_cols(label, label_w),
                    style,
                )))
                .style(Style::default().bg(theme.bg_inset)),
                rect,
            );
        }
    }
}

pub(super) fn popup_window_start(row_count: usize, selected: usize, max_rows: usize) -> usize {
    if row_count <= max_rows || max_rows == 0 {
        return 0;
    }
    let selected = selected.min(row_count - 1);
    selected
        .saturating_add(1)
        .saturating_sub(max_rows)
        .min(row_count - max_rows)
}
