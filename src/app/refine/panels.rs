//! Refine sub-agent panels and inputs (from refine.rs; unchanged).

use ratatui::Frame;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};

use crate::app::refine_blocks::{self as blocks};
use crate::model::{PlanStep, PlanStepStatus, RefineSubagentStatus};
use crate::theme::{self, Theme};
use crate::ui::input::{self as text_input};
use crate::ui::text::truncate_cols;

use super::popup::popup_window_start;
use super::session_ui::SubagentRun;
use super::transcript::wrapped_line_count;
use super::{SubagentView, TurnRole, fmt_elapsed, fmt_tokens, short_model};

impl super::RefineScreen {
    pub(super) fn subagent_mut(&mut self, id: &str) -> &mut SubagentRun {
        if let Some(i) = self.subagents.iter().position(|run| run.id == id) {
            return &mut self.subagents[i];
        }
        self.subagents.push(SubagentRun::unannounced(id));
        self.subagents.last_mut().expect("just pushed")
    }

    pub(super) fn update_subagent_plan(&mut self, id: &str, steps: &[PlanStep]) {
        let run = self.subagent_mut(id);
        run.plan = steps.to_vec();
    }

    pub(super) fn push_delta(&mut self, delta: &str) {
        let keep_following = self.at_bottom();
        self.settle_reasoning();
        let open = matches!(
            self.blocks.last(),
            Some(b) if b.role() == TurnRole::Assistant && b.streaming
        );
        if !open {
            let id = self.block_id();
            self.push_block(blocks::Block::assistant(id, String::new()).streaming());
        }
        if let Some(last) = self.blocks.last_mut() {
            last.push_body(delta);
        }
        self.streaming = true;
        if keep_following {
            self.jump_bottom();
        }
    }

    pub(super) fn push_reasoning(&mut self, delta: &str) {
        let keep_following = self.at_bottom();
        let open = matches!(
            self.blocks.last(),
            Some(b) if b.role() == TurnRole::Reasoning && b.streaming
        );
        if !open {
            let id = self.block_id();
            self.push_block(blocks::Block::reasoning(id, String::new()).streaming());
        }
        if let Some(last) = self.blocks.last_mut() {
            last.push_body(delta);
        }
        self.streaming = true;
        if keep_following {
            self.jump_bottom();
        }
    }


    pub(super) fn render_plan(&self, f: &mut Frame, area: Rect, theme: &Theme) {
        let done = self
            .plan
            .iter()
            .filter(|s| s.status == PlanStepStatus::Completed)
            .count();
        let title = format!(" ✓ plan · {done}/{} ", self.plan.len());
        let block = Block::default()
            .borders(Borders::ALL)
            .border_set(theme::hairline_set())
            .border_style(Style::default().fg(theme.rule))
            .title(Span::styled(title, Style::default().fg(theme.ink_soft)))
            .style(Style::default().bg(theme.bg_panel));
        let inner = block.inner(area);
        f.render_widget(block, area);
        if inner.width == 0 || inner.height == 0 {
            return;
        }
        let w = inner.width as usize;
        let lines: Vec<Line> = self
            .plan
            .iter()
            .take(inner.height as usize)
            .map(|s| {
                let (mark, style) = match s.status {
                    PlanStepStatus::Completed => (
                        "✓ ",
                        Style::default()
                            .fg(theme.ink_faint)
                            .add_modifier(Modifier::CROSSED_OUT),
                    ),
                    PlanStepStatus::InProgress => (
                        "▸ ",
                        Style::default()
                            .fg(theme.accent)
                            .add_modifier(Modifier::BOLD),
                    ),
                    PlanStepStatus::Pending => ("◻ ", Style::default().fg(theme.ink_soft)),
                };
                Line::from(Span::styled(
                    truncate_cols(&format!("{mark}{}", s.step.trim()), w),
                    style,
                ))
            })
            .collect();
        f.render_widget(
            Paragraph::new(lines).style(Style::default().bg(theme.bg_panel)),
            inner,
        );
    }

    pub(super) fn render_subagents(&self, f: &mut Frame, area: Rect, frame: u64, theme: &Theme) {
        let running = self
            .subagents
            .iter()
            .filter(|run| run.status == RefineSubagentStatus::Running)
            .count();
        let title = if running == 0 {
            format!(" ◇ sub-agents · {} ", self.subagents.len())
        } else {
            format!(" ◇ sub-agents · {running} running ")
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .border_set(theme::hairline_set())
            .border_style(Style::default().fg(theme.rule))
            .title(Span::styled(title, Style::default().fg(theme.ink_soft)))
            .style(Style::default().bg(theme.bg_panel));
        let inner = block.inner(area);
        f.render_widget(block, area);
        if inner.width == 0 || inner.height == 0 {
            return;
        }

        let w = inner.width as usize;
        let lines: Vec<Line> = self
            .subagents
            .iter()
            .rev()
            .take(inner.height as usize)
            .map(|run| {
                let (mark, status, style) = match run.status {
                    RefineSubagentStatus::Running => (
                        theme::refine_spinner_frame(frame),
                        "running",
                        Style::default()
                            .fg(theme.accent)
                            .add_modifier(Modifier::BOLD),
                    ),
                    RefineSubagentStatus::Succeeded => {
                        ("✓", "done", Style::default().fg(theme.status_done))
                    }
                    RefineSubagentStatus::Failed => {
                        ("!", "failed", Style::default().fg(theme.status_failed))
                    }
                    RefineSubagentStatus::Canceled => {
                        ("×", "canceled", Style::default().fg(theme.ink_faint))
                    }
                };
                let detail = if run.status == RefineSubagentStatus::Running {
                    let activity = run.activity.trim();
                    let mut parts = vec![status.to_string()];
                    if run.background {
                        parts.push("bg".to_string());
                    }
                    if !activity.is_empty() {
                        parts.push(activity.to_string());
                    }
                    if !run.plan.is_empty() {
                        let done = run
                            .plan
                            .iter()
                            .filter(|step| step.status == PlanStepStatus::Completed)
                            .count();
                        let current = run
                            .plan
                            .iter()
                            .find(|step| step.status == PlanStepStatus::InProgress)
                            .or_else(|| {
                                run.plan
                                    .iter()
                                    .find(|step| step.status == PlanStepStatus::Pending)
                            })
                            .map(|step| step.step.trim())
                            .filter(|step| !step.is_empty());
                        let progress = match current {
                            Some(step) => format!("plan {done}/{} · {step}", run.plan.len()),
                            None => format!("plan {done}/{}", run.plan.len()),
                        };
                        parts.push(progress);
                    }
                    parts.join(" · ")
                } else if run.summary.trim().is_empty() {
                    status.to_string()
                } else {
                    format!("{status} · {}", run.summary.trim())
                };
                let indent = "  ".repeat(run.depth.min(4));
                // Role and model belong on the row: a reader deciding whether
                // to cancel a run wants to know what it is allowed to do and
                // what it is costing.
                let mut tags = Vec::new();
                if !run.role.is_empty() {
                    tags.push(run.role.clone());
                }
                if !run.model.is_empty() {
                    tags.push(short_model(&run.model));
                }
                tags.push(fmt_elapsed(run.elapsed()));
                Line::from(Span::styled(
                    truncate_cols(
                        &format!(
                            "{indent}{mark} {} [{}] — {detail}",
                            run.title.trim(),
                            tags.join(" · ")
                        ),
                        w,
                    ),
                    style,
                ))
            })
            .collect();
        f.render_widget(
            Paragraph::new(lines).style(Style::default().bg(theme.bg_panel)),
            inner,
        );
    }

    /// Every run this session started, with what it is allowed to do, what it
    /// costs and what it is doing — the things you need before deciding to
    /// stop one.
    pub(super) fn render_tasks(
        &mut self,
        f: &mut Frame,
        zones: &mut crate::ui::kit::Zones,
        area: Rect,
        frame: u64,
        theme: &Theme,
    ) {
        let Some(sel) = self.tasks else { return };
        let rows = self.task_rows();
        let running = self.running_subagents();
        let title = if self.tasks_hide_done {
            format!(" ◇ tasks · {running} running · hiding done ")
        } else {
            format!(" ◇ tasks · {running} running ")
        };
        let panel = Block::default()
            .borders(Borders::ALL)
            .border_set(theme::hairline_set())
            .border_style(Style::default().fg(theme.accent))
            .title(Span::styled(title, Style::default().fg(theme.ink_soft)))
            .style(Style::default().bg(theme.bg_inset));
        let w = area.width.min(78);
        let h = area
            .height
            .min((rows.len() as u16).saturating_add(4).max(6));
        let modal = Rect {
            x: area.x + (area.width.saturating_sub(w)) / 2,
            y: area.y + (area.height.saturating_sub(h)) / 2,
            width: w,
            height: h,
        };
        let inner = panel.inner(modal);
        f.render_widget(Clear, modal);
        f.render_widget(panel, modal);
        self.tasks_area = inner;
        if inner.width == 0 || inner.height < 2 {
            return;
        }

        let list_h = inner.height - 1;
        self.tasks_start = popup_window_start(rows.len(), sel, list_h as usize);
        let cols = inner.width as usize;
        for (n, idx) in rows
            .iter()
            .skip(self.tasks_start)
            .take(list_h as usize)
            .enumerate()
        {
            let run = &self.subagents[*idx];
            let (mark, style) = match run.status {
                RefineSubagentStatus::Running => (
                    theme::refine_spinner_frame(frame),
                    Style::default().fg(theme.accent),
                ),
                RefineSubagentStatus::Succeeded => ("✓", Style::default().fg(theme.status_done)),
                RefineSubagentStatus::Failed => ("!", Style::default().fg(theme.status_failed)),
                RefineSubagentStatus::Canceled => ("×", Style::default().fg(theme.ink_faint)),
            };
            let chosen = self.tasks_start + n == sel;
            let style = if chosen {
                style.add_modifier(Modifier::BOLD).bg(theme.bg_panel)
            } else {
                style
            };
            let detail = if run.activity.trim().is_empty() {
                run.summary.trim()
            } else {
                run.activity.trim()
            };
            let line = format!(
                "{} {mark} {} · {} · {} · {}  {}",
                if chosen { "▌" } else { " " },
                truncate_cols(run.title.trim(), 26),
                if run.role.is_empty() {
                    "—"
                } else {
                    &run.role
                },
                short_model(&run.model),
                fmt_elapsed(run.elapsed()),
                truncate_cols(detail, 24),
            );
            let rect = Rect {
                y: inner.y + n as u16,
                height: 1,
                ..inner
            };
            zones.push(
                rect,
                crate::ui::kit::ZoneId::new(
                    crate::ui::kit::ZoneKind::Row,
                    (self.tasks_start + n) as u32,
                ),
            );
            f.render_widget(
                Paragraph::new(Line::from(Span::styled(truncate_cols(&line, cols), style))),
                rect,
            );
        }

        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                truncate_cols(
                    "↑↓ select · ↵ open · x stop · h hide done · esc close",
                    cols,
                ),
                Style::default().fg(theme.ink_faint),
            ))),
            Rect {
                y: inner.y + inner.height - 1,
                height: 1,
                ..inner
            },
        );
    }

    /// One sub-agent's own conversation, full frame and read-only. The way to
    /// talk to a child is the agent's `message_subagent`; a panel that looked
    /// like a chat but could not send would be a worse lie than no panel.
    pub(super) fn render_child(&mut self, f: &mut Frame, area: Rect, id: &str, theme: &Theme) {
        let run = self.subagents.iter().find(|r| r.id == id);
        let (title, status, elapsed) = match run {
            Some(r) => (
                r.title.clone(),
                match r.status {
                    RefineSubagentStatus::Running => "running",
                    RefineSubagentStatus::Succeeded => "done",
                    RefineSubagentStatus::Failed => "failed",
                    RefineSubagentStatus::Canceled => "cancelled",
                },
                fmt_elapsed(r.elapsed()),
            ),
            None => (id.to_string(), "gone", String::new()),
        };
        let tags = run
            .map(|r| format!("{} · {}", r.role, short_model(&r.model)))
            .unwrap_or_default();
        let panel = Block::default()
            .borders(Borders::ALL)
            .border_set(theme::hairline_set())
            .border_style(Style::default().fg(theme.accent))
            .title(Span::styled(
                format!(
                    " ⟩ {} · {tags} · {status} {elapsed} ",
                    truncate_cols(&title, 40)
                ),
                Style::default().fg(theme.ink_soft),
            ))
            .style(Style::default().bg(theme.bg_panel));
        let inner = panel.inner(area);
        f.render_widget(Clear, area);
        f.render_widget(panel, area);
        if inner.width == 0 || inner.height < 2 {
            return;
        }

        let body = Rect {
            height: inner.height - 1,
            ..inner
        };
        let text = self.child_transcript(id);
        let lines: Vec<Line> = if text.trim().is_empty() {
            vec![Line::from(Span::styled(
                "nothing reported yet",
                Style::default().fg(theme.ink_faint),
            ))]
        } else {
            text.lines()
                .map(|l| {
                    Line::from(Span::styled(
                        l.to_string(),
                        Style::default().fg(theme.translated_text),
                    ))
                })
                .collect()
        };
        let total = wrapped_line_count(&lines, body.width as usize);
        let max = total.saturating_sub(body.height);
        self.child_scroll = self.child_scroll.min(max);
        f.render_widget(
            Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .scroll((self.child_scroll, 0))
                .style(Style::default().bg(theme.bg_panel)),
            body,
        );
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "↑↓ scroll · ⌃C stop this sub-agent · q close",
                Style::default().fg(theme.ink_faint),
            ))),
            Rect {
                y: inner.y + inner.height - 1,
                height: 1,
                ..inner
            },
        );
    }

    pub(super) fn render_no_project(&self, f: &mut Frame, area: Rect, theme: &Theme) {
        let block = Block::default()
            .borders(Borders::ALL)
            .border_set(theme::hairline_set())
            .border_style(Style::default().fg(theme.rule))
            .title(Span::styled(
                " Refine ",
                Style::default().fg(theme.ink_soft),
            ))
            .style(Style::default().bg(theme.bg_panel));
        let inner = block.inner(area);
        f.render_widget(block, area);
        let lines = vec![
            Line::raw(""),
            Line::from(Span::styled(
                "Open a project to use Refine.",
                Style::default().fg(theme.ink_soft),
            )),
            Line::raw(""),
            Line::from(Span::styled(
                "Refine is per-project — pick a book on Shelf (1), then come back.",
                Style::default().fg(theme.ink_faint),
            )),
        ];
        f.render_widget(
            Paragraph::new(lines)
                .alignment(Alignment::Center)
                .style(Style::default().bg(theme.bg_panel)),
            inner,
        );
    }

    pub(super) fn render_session_picker(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let Some(sel) = self.picker else {
            return;
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .border_set(theme::hairline_set())
            .border_style(Style::default().fg(theme.accent))
            .title(Span::styled(
                " conversations ",
                Style::default().fg(theme.ink_soft),
            ))
            .style(Style::default().bg(theme.bg_inset));
        let w = area.width.min(64);
        let h = area
            .height
            .min((self.sessions.len() as u16).saturating_add(4).max(6));
        let modal = Rect {
            x: area.x + (area.width.saturating_sub(w)) / 2,
            y: area.y + (area.height.saturating_sub(h)) / 2,
            width: w,
            height: h,
        };
        let inner = block.inner(modal);
        f.render_widget(Clear, modal);
        f.render_widget(block, modal);
        self.picker_area = inner;

        if self.sessions.is_empty() {
            self.picker_start = 0;
            f.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    "no saved conversations yet — press n for a new one",
                    Style::default().fg(theme.ink_faint),
                )))
                .style(Style::default().bg(theme.bg_inset)),
                inner,
            );
            return;
        }

        let label_w = inner.width as usize;
        // Window the list so the selected row stays visible past the modal height.
        let visible = (inner.height as usize).max(1);
        let start = if sel >= visible { sel + 1 - visible } else { 0 };
        self.picker_start = start;
        let lines: Vec<Line> = self
            .sessions
            .iter()
            .enumerate()
            .skip(start)
            .take(visible)
            .map(|(i, s)| {
                let marker = if s.id == self.active_session {
                    "● "
                } else {
                    "  "
                };
                let title = if s.title.is_empty() {
                    "(untitled)".to_string()
                } else {
                    s.title.clone()
                };
                let label = format!(
                    "{marker}{}  · {} msg · {}",
                    title,
                    s.message_count,
                    s.updated.format("%Y-%m-%d %H:%M")
                );
                let style = if i == sel {
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.ink_soft)
                };
                Line::from(Span::styled(truncate_cols(&label, label_w), style))
            })
            .collect();
        f.render_widget(
            Paragraph::new(lines).style(Style::default().bg(theme.bg_inset)),
            inner,
        );
    }

    pub(super) fn toggle_tasks(&mut self) {
        self.tasks = match self.tasks {
            Some(_) => None,
            None => Some(0),
        };
        self.tasks_start = 0;
    }

    /// The rows the pane is showing, newest first, as indices into
    /// `subagents` — so a selection survives the hide-completed toggle
    /// meaning something different.
    pub(super) fn task_rows(&self) -> Vec<usize> {
        self.subagents
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, r)| !self.tasks_hide_done || r.status == RefineSubagentStatus::Running)
            .map(|(i, _)| i)
            .collect()
    }

    /// The child's own conversation, as it has reached us so far.
    pub(super) fn child_transcript(&self, id: &str) -> String {
        self.blocks
            .iter()
            .find(|b| b.subagent_id() == Some(id))
            .map(|b| b.detail.clone())
            .unwrap_or_default()
    }

    /// A read-only view of every run this session started, newest first with
    /// the running ones ahead of the rest — the order the tasks pane wants and
    /// the same one the TUI's own pane uses.
    pub fn subagent_views(&self) -> Vec<SubagentView<'_>> {
        let mut out: Vec<_> = self.subagents.iter().enumerate().collect();
        out.sort_by_key(|(i, r)| {
            (
                r.status != RefineSubagentStatus::Running,
                std::cmp::Reverse(*i),
            )
        });
        out.into_iter()
            .map(|(_, r)| SubagentView {
                id: &r.id,
                title: &r.title,
                role: &r.role,
                model: &r.model,
                background: r.background,
                status: r.status,
                activity: &r.activity,
                summary: &r.summary,
                elapsed: r.elapsed(),
                plan: &r.plan,
            })
            .collect()
    }

    /// Whether anything is still moving on this screen — a spinner to animate.
    pub fn has_running_subagents(&self) -> bool {
        self.running_subagents() > 0
    }

    pub fn running_subagent_count(&self) -> usize {
        self.running_subagents()
    }

    pub(super) fn running_subagents(&self) -> usize {
        self.subagents
            .iter()
            .filter(|r| r.status == RefineSubagentStatus::Running)
            .count()
    }

    /// Working line while a turn runs; idle usage summary otherwise.
    pub(super) fn status_line(&self, frame: u64, theme: &Theme) -> Option<Line<'static>> {
        let faint = Style::default().fg(theme.ink_faint);
        let soft = Style::default().fg(theme.ink_soft);
        // A background sub-agent outlives the turn that spawned it, so between
        // turns this band is the only thing that says work is still happening.
        let running = self.running_subagents();
        let still = |spans: &mut Vec<Span<'static>>| {
            if running > 0 {
                spans.push(Span::styled(
                    format!(
                        " · ◎ {running} sub-agent{} running",
                        if running == 1 { "" } else { "s" }
                    ),
                    Style::default().fg(theme.accent),
                ));
            }
        };
        if self.in_flight {
            let elapsed = self.turn_started.map(|s| s.elapsed()).unwrap_or_default();
            let (inp, out) = self.turn_tokens;
            let mut spans = vec![
                Span::styled(
                    format!("{} ", theme::refine_spinner_frame(frame)),
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    "Working ",
                    Style::default().fg(theme.ink).add_modifier(Modifier::BOLD),
                ),
                Span::styled("(", faint),
                Span::styled(fmt_elapsed(elapsed), soft),
            ];
            if inp > 0 || out > 0 {
                spans.push(Span::styled(format!(" · ↑ {}", fmt_tokens(inp)), soft));
                spans.push(Span::styled(format!(" ↓ {}", fmt_tokens(out)), soft));
                spans.push(Span::styled(" tokens", faint));
            }
            spans.push(Span::styled(" · Ctrl-C to interrupt)", faint));
            still(&mut spans);
            return Some(Line::from(spans));
        }

        let (inp, out) = self.session_tokens;
        let mut text = format!("mode: {} ⌃⇥", self.approval_mode.label());
        if inp != 0 || out != 0 {
            text.push_str(&format!(
                " · ↑ {} ↓ {} · {} tokens",
                fmt_tokens(inp),
                fmt_tokens(out),
                fmt_tokens(inp.saturating_add(out))
            ));
            if self.last_context > 0 {
                text.push_str(&format!(
                    " · ctx {}/{}",
                    fmt_tokens(self.last_context),
                    fmt_tokens(self.context_max)
                ));
            }
            if let Some(d) = self.last_turn_elapsed {
                text.push_str(&format!(" · last {}", fmt_elapsed(d)));
            }
        }
        let mut spans = vec![Span::styled(text, faint)];
        still(&mut spans);
        Some(Line::from(spans))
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
