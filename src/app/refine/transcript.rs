//! Refine transcript: block cursor, folding, scrolling, and transcript
//! rendering (from refine.rs; unchanged).

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};

use crate::app::refine_blocks::{self as blocks};
use crate::theme::{self, Theme};

use super::BlockRender;
use super::TurnRole;
use super::fmt_tokens;

impl super::RefineScreen {
    /// The next block id. Ids are never reused within a session, so a cached
    /// render can never be handed to a different block.
    pub(super) fn block_id(&mut self) -> u32 {
        self.next_block += 1;
        self.next_block
    }

    pub(super) fn push_block(&mut self, block: blocks::Block) {
        self.blocks.push(block);
    }

    /// Append a one-line notice — something that happened to the conversation
    /// rather than in it.
    pub(super) fn notice(&mut self, text: String) {
        let id = self.block_id();
        self.push_block(blocks::Block::notice(id, text));
    }

    /// Move the block cursor. The first press lands on the last block rather
    /// than stepping off it — arriving somewhere is the point.
    pub(super) fn move_cursor(&mut self, delta: isize) {
        if self.blocks.is_empty() {
            return;
        }
        let last = self.blocks.len() - 1;
        let next = match self.selected {
            None => last,
            Some(cur) => (cur as isize + delta).clamp(0, last as isize) as usize,
        };
        self.selected = Some(next);
        self.follow = false;
        self.scroll_to_selected();
    }

    /// To the previous or next thing *you* said — the landmarks in a
    /// conversation are your own turns, not the agent's.
    pub(super) fn jump_turn(&mut self, dir: isize) {
        let mine: Vec<usize> = self
            .blocks
            .iter()
            .enumerate()
            .filter(|(_, b)| b.role() == TurnRole::User)
            .map(|(i, _)| i)
            .collect();
        if mine.is_empty() {
            return;
        }
        let cur = self.selected.unwrap_or(self.blocks.len().saturating_sub(1));
        let next = if dir < 0 {
            mine.iter().rev().find(|i| **i < cur).copied()
        } else {
            mine.iter().find(|i| **i > cur).copied()
        };
        if let Some(next) = next {
            self.selected = Some(next);
            self.follow = false;
            self.scroll_to_selected();
        }
    }

    pub(super) fn fold_selected(&mut self, open: bool) {
        if self.selected.is_none() {
            self.move_cursor(0);
        }
        if let Some(i) = self.selected
            && let Some(b) = self.blocks.get_mut(i)
        {
            b.set_open(open);
        }
        self.scroll_to_selected();
    }

    /// Open everything, or — when everything already is — close it.
    pub(super) fn fold_all(&mut self) {
        let any_closed = self.blocks.iter().any(|b| b.collapsible() && !b.open);
        for b in &mut self.blocks {
            b.set_open(any_closed);
        }
    }

    /// Which block the cursor is on. `⌃B` copies it, and a front end that
    /// draws its own transcript has to be able to say where a click landed.
    pub fn selected_block(&self) -> Option<usize> {
        self.selected
    }

    pub fn select_block(&mut self, index: Option<usize>) {
        self.selected = index.filter(|i| *i < self.blocks.len());
    }

    pub(super) fn copy_selected(&self) -> Option<String> {
        let i = self.selected?;
        Some(self.blocks.get(i)?.to_markdown())
    }

    /// Bring the cursor's block into view, using the placement the last frame
    /// actually drew rather than a second guess at it.
    fn scroll_to_selected(&mut self) {
        let Some(i) = self.selected else { return };
        let Some(&(start, rows)) = self.placed.get(i) else {
            return;
        };
        let h = self.transcript_area.height.max(1);
        if start < self.scroll {
            self.scroll = start;
        } else if start.saturating_add(rows) > self.scroll.saturating_add(h) {
            self.scroll = start.saturating_add(rows).saturating_sub(h);
        }
        self.scroll = self.scroll.min(self.last_bottom);
        self.follow = self.scroll >= self.last_bottom;
    }

    pub(super) fn at_bottom(&self) -> bool {
        self.follow || self.scroll >= self.last_bottom
    }

    pub(super) fn jump_bottom(&mut self) {
        self.follow = true;
        self.scroll = self.last_bottom;
    }

    /// Reasoning folds itself away once the answer it was working towards
    /// starts arriving: watching it is useful live, and noise afterwards.
    pub(super) fn settle_reasoning(&mut self) {
        if let Some(last) = self.blocks.last_mut()
            && last.role() == TurnRole::Reasoning
            && last.streaming
        {
            last.settle();
            last.set_open(false);
        }
    }

    pub(super) fn scroll_up(&mut self, n: u16) {
        if self.follow {
            self.scroll = self.last_bottom;
            self.follow = false;
        }
        self.scroll = self.scroll.saturating_sub(n);
    }

    pub(super) fn scroll_down(&mut self, n: u16) {
        let next = self.scroll.saturating_add(n);
        if next >= self.last_bottom {
            self.follow = true;
            self.scroll = self.last_bottom;
        } else {
            self.scroll = next;
            self.follow = false;
        }
    }

    /// Re-render only the blocks whose state actually changed.
    ///
    /// The transcript used to be hashed and rendered whole, so every streamed
    /// delta re-rendered every message that had ever been said. Per block, a
    /// delta rebuilds the tail and nothing else.
    pub(super) fn rebuild_renders(&mut self, width: u16, theme: &Theme) {
        if self.renders.len() != self.blocks.len() {
            self.renders.resize_with(self.blocks.len(), || BlockRender {
                key: None,
                lines: Vec::new(),
                rows: 0,
            });
        }
        for (i, b) in self.blocks.iter().enumerate() {
            let key = blocks::cache_key(b, width, theme);
            if self.renders[i].key == Some(key) {
                continue;
            }
            let lines = blocks::render(b, width, theme);
            let rows = wrapped_line_count(&lines, width as usize);
            self.renders[i] = BlockRender {
                key: Some(key),
                lines,
                rows,
            };
        }
    }

    pub(super) fn render_transcript(
        &mut self,
        f: &mut Frame,
        zones: &mut crate::ui::kit::Zones,
        area: Rect,
        frame: u64,
        theme: &Theme,
    ) {
        let panel = Block::default()
            .borders(Borders::ALL)
            .border_set(theme::hairline_set())
            .border_style(Style::default().fg(theme.rule))
            .title(Span::styled(
                " Refine — chat ",
                Style::default().fg(theme.ink_soft),
            ))
            .style(Style::default().bg(theme.bg_panel));
        let inner = panel.inner(area);
        f.render_widget(panel, area);
        self.transcript_area = inner;
        if inner.width == 0 || inner.height == 0 {
            return;
        }

        if self.blocks.is_empty() {
            self.placed.clear();
            self.last_bottom = 0;
            f.render_widget(
                Paragraph::new(vec![
                    Line::from(Span::styled(
                        "Ask the refine agent to fix or improve anything in this project.",
                        Style::default().fg(theme.ink_faint),
                    )),
                    Line::raw(""),
                    Line::from(Span::styled(
                        "  @v1/c3 tighten the prose · @glossary rename a term · /help",
                        Style::default().fg(theme.ink_faint),
                    )),
                ])
                .style(Style::default().bg(theme.bg_panel)),
                inner,
            );
            return;
        }

        // A two-column gutter carries the selection rail. It is painted per
        // frame rather than rendered into a block, so moving the cursor costs
        // no re-render.
        let rail = inner.width.min(2);
        let body = Rect {
            x: inner.x + rail,
            width: inner.width - rail,
            ..inner
        };
        self.rebuild_renders(body.width, theme);

        let mut lines: Vec<Line<'static>> = Vec::new();
        self.placed.clear();
        let mut row = 0u16;
        for r in &self.renders {
            self.placed.push((row, r.rows));
            lines.extend(r.lines.iter().cloned());
            row = row.saturating_add(r.rows);
        }
        let total = row;

        if self.streaming {
            let caret = Span::styled(
                theme::spinner_frame(frame),
                Style::default().fg(theme.stream_cursor),
            );
            match lines.last_mut() {
                Some(last) => last.push_span(caret),
                None => lines.push(Line::from(caret)),
            }
        }

        let was_at_bottom = self.at_bottom();
        self.last_bottom = total.saturating_sub(body.height);
        let scroll = if self.follow || was_at_bottom {
            self.jump_bottom();
            self.last_bottom
        } else {
            self.scroll = self.scroll.min(self.last_bottom);
            self.scroll
        };

        f.render_widget(
            Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .scroll((scroll, 0))
                .style(Style::default().bg(theme.bg_panel)),
            body,
        );
        crate::ui::widgets::render_panel_scrollbar(f, area, total as usize, scroll as usize, theme);

        // One pass registers what can be clicked and paints what is selected,
        // from the same placement the draw above used.
        for (i, &(start, rows)) in self.placed.iter().enumerate() {
            let Some(vis) = visible_rows(start, rows, scroll, body.height) else {
                continue;
            };
            let hit = Rect {
                x: inner.x,
                y: inner.y + vis.0,
                width: inner.width,
                height: vis.1,
            };
            zones.push(
                hit,
                crate::ui::kit::ZoneId::new(crate::ui::kit::ZoneKind::Row, i as u32),
            );
            if self.selected == Some(i) {
                let bar = Rect { width: rail, ..hit };
                f.render_widget(
                    Paragraph::new(vec![
                        Line::from(Span::styled(
                            "\u{258c}",
                            Style::default().fg(theme.accent),
                        ));
                        vis.1 as usize
                    ]),
                    bar,
                );
            }
        }
    }

    /// What the transcript is showing right now, flattened. Reading the drawn
    /// lines rather than a parallel string is the point: a test that passes
    /// against a second renderer proves nothing about the first.
    #[cfg(test)]
    pub(super) fn visible_text(&mut self, width: u16) -> String {
        let theme = crate::model::ThemeId::default().build();
        self.rebuild_renders(width, &theme);
        self.renders
            .iter()
            .flat_map(|r| &r.lines)
            .map(|l| {
                l.spans
                    .iter()
                    .map(|sp| sp.content.as_ref())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Where a block that starts at `start` and is `rows` tall lands inside a
/// viewport scrolled to `scroll`: `(top row, height)`, or `None` when none of
/// it is on screen.
fn visible_rows(start: u16, rows: u16, scroll: u16, height: u16) -> Option<(u16, u16)> {
    if rows == 0 || height == 0 {
        return None;
    }
    let end = start.saturating_add(rows);
    if end <= scroll || start >= scroll.saturating_add(height) {
        return None;
    }
    let top = start.max(scroll) - scroll;
    let bottom = end.min(scroll.saturating_add(height)) - scroll;
    Some((top, bottom - top))
}

pub(super) fn wrapped_line_count(lines: &[Line<'_>], width: usize) -> u16 {
    crate::ui::markdown::wrapped_rows(lines, width).min(u16::MAX as usize) as u16
}

/// Transcript notice for context compaction.
pub(super) fn compaction_notice(dropped: usize, token_estimate: u32, context_max: u32) -> String {
    format!(
        "context summarized - {dropped} old message(s), before ~{} / {} tokens",
        fmt_tokens(token_estimate),
        fmt_tokens(context_max)
    )
}
