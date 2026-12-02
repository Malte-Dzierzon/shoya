//! Refine ask-session state and question-card rendering (from refine.rs; unchanged).

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use crate::model::{PlanStep, RefineQuestion, RefineSubagentStatus};
use crate::ui::input;
use crate::ui::text::truncate_cols;

/// One transcript line per question, with what it was answered.
pub(super) fn ask_record(s: &AskSession, answer: &str) -> String {
    if answer.is_empty() {
        return "ask_user — dismissed without answering".to_string();
    }
    let mut out = String::from("ask_user — answered");
    for (item, value) in s.items.iter().zip(s.values()) {
        let value = if value.is_empty() {
            "(skipped)"
        } else {
            &value
        };
        out.push_str(&format!("\n· {} → {}", item.question.trim(), value));
    }
    out
}

/// Read-only view of a blocking refine prompt, for the GUI's prompt card.
#[derive(Debug, Clone)]
pub struct PendingPromptView {
    pub id: u64,
    /// The first question, kept so a caller that only ever showed one still
    /// compiles and still shows something true.
    pub question: String,
    /// Diff text for approval prompts (empty otherwise).
    pub detail: String,
    /// Every question on the card, in order. Empty for an approval.
    pub questions: Vec<RefineQuestion>,
    pub is_approval: bool,
}

/// Blocking prompt awaiting user input.
#[derive(Debug, Clone)]
pub(super) enum RefinePending {
    Approval {
        id: u64,
        summary: String,
        diff: String,
        scroll: usize,
    },
    Ask(AskSession),
}

impl RefinePending {
    pub(super) fn id(&self) -> u64 {
        match self {
            RefinePending::Approval { id, .. } => *id,
            RefinePending::Ask(s) => s.id,
        }
    }
}

/// One `ask_user` card: every question the agent asked in that one call, and
/// what has been answered so far.
#[derive(Debug, Clone)]
pub(super) struct AskSession {
    pub(super) id: u64,
    pub(super) items: Vec<RefineQuestion>,
    pub(super) answers: Vec<Answer>,
    /// Which question the card is showing.
    pub(super) at: usize,
    /// Which rung of the answer list has the keyboard. `options.len()` is the
    /// free-text box, which is always the last rung.
    pub(super) row: usize,
    /// Esc was pressed with something typed; a second Esc discards.
    pub(super) confirm_dismiss: bool,
}

#[derive(Debug, Clone, Default)]
pub(super) struct Answer {
    pub(super) text: String,
    pub(super) cursor: usize,
    /// Chosen options. A `Vec` because multi-select is per question; a single
    /// answer holds at most one.
    pub(super) picked: Vec<usize>,
}

impl AskSession {
    /// The only constructor, so `answers` cannot drift from `items`.
    pub(super) fn new(id: u64, items: Vec<RefineQuestion>) -> Self {
        let answers = vec![Answer::default(); items.len()];
        let mut s = Self {
            id,
            items,
            answers,
            at: 0,
            row: 0,
            confirm_dismiss: false,
        };
        s.row = s.default_row();
        s
    }

    pub(super) fn item(&self) -> &RefineQuestion {
        &self.items[self.at.min(self.items.len() - 1)]
    }

    /// The box's rung: after the options, always reachable.
    pub(super) fn box_row(&self) -> usize {
        self.item().options.len()
    }

    /// Where the keyboard lands on arriving at a question: the first option —
    /// which is the box itself when the question offers none.
    pub(super) fn default_row(&self) -> usize {
        0
    }

    pub(super) fn answer(&self) -> &Answer {
        &self.answers[self.at.min(self.answers.len() - 1)]
    }

    pub(super) fn answer_mut(&mut self) -> &mut Answer {
        let at = self.at.min(self.answers.len() - 1);
        &mut self.answers[at]
    }

    /// One rule for "options and a box, always": what was typed wins, because
    /// typing it is the more specific act.
    pub(super) fn value_of(item: &RefineQuestion, answer: &Answer) -> String {
        if !answer.text.trim().is_empty() {
            return answer.text.trim().to_string();
        }
        answer
            .picked
            .iter()
            .filter_map(|i| item.options.get(*i))
            .cloned()
            .collect::<Vec<_>>()
            .join(", ")
    }

    pub(super) fn values(&self) -> Vec<String> {
        self.items
            .iter()
            .zip(&self.answers)
            .map(|(item, a)| Self::value_of(item, a))
            .collect()
    }

    pub(super) fn is_dirty(&self) -> bool {
        self.answers
            .iter()
            .any(|a| !a.text.trim().is_empty() || !a.picked.is_empty())
    }

    /// Enter on an option is a commitment about that option, so it replaces
    /// what was typed. Moving the selection never does — that would let a
    /// mis-arrow destroy a sentence.
    pub(super) fn commit_row(&mut self) {
        let row = self.row;
        let multiple = self.item().multiple;
        let options = self.item().options.len();
        if row >= options {
            return;
        }
        let a = self.answer_mut();
        if multiple {
            match a.picked.iter().position(|p| *p == row) {
                Some(i) => {
                    a.picked.remove(i);
                }
                None => a.picked.push(row),
            }
            a.picked.sort_unstable();
        } else {
            a.picked = vec![row];
        }
        a.text.clear();
        a.cursor = 0;
    }

    pub(super) fn go_to(&mut self, at: usize) {
        self.at = at.min(self.items.len().saturating_sub(1));
        self.row = self.default_row();
        self.confirm_dismiss = false;
    }

    pub(super) fn is_last(&self) -> bool {
        self.at + 1 >= self.items.len()
    }
}

/// One run, as a caller outside this module sees it.
pub struct SubagentView<'a> {
    pub id: &'a str,
    pub title: &'a str,
    pub role: &'a str,
    pub model: &'a str,
    pub background: bool,
    pub status: RefineSubagentStatus,
    pub activity: &'a str,
    pub summary: &'a str,
    pub elapsed: std::time::Duration,
    pub plan: &'a [PlanStep],
}

#[derive(Debug, Clone)]
pub(super) struct SubagentRun {
    pub(super) id: String,
    pub(super) depth: usize,
    pub(super) title: String,
    pub(super) role: String,
    pub(super) model: String,
    /// Still running after the turn that spawned it ended.
    pub(super) background: bool,
    pub(super) status: RefineSubagentStatus,
    pub(super) activity: String,
    pub(super) summary: String,
    pub(super) plan: Vec<PlanStep>,
    /// Kept here rather than sent on every event, so the elapsed time ticks
    /// between updates instead of freezing at the last one.
    pub(super) started: std::time::Instant,
    pub(super) ran_for: Option<std::time::Duration>,
}

impl SubagentRun {
    /// A run the UI heard about sideways — a plan or an activity line for an
    /// id no `Started` announced. Better a row with gaps than a silent drop.
    pub(super) fn unannounced(id: &str) -> Self {
        Self {
            id: id.to_string(),
            depth: id.matches('/').count(),
            title: "sub-agent".to_string(),
            role: String::new(),
            model: String::new(),
            background: false,
            status: RefineSubagentStatus::Running,
            activity: String::new(),
            summary: String::new(),
            plan: Vec::new(),
            started: std::time::Instant::now(),
            ran_for: None,
        }
    }

    pub(super) fn elapsed(&self) -> std::time::Duration {
        self.ran_for.unwrap_or_else(|| self.started.elapsed())
    }
}

impl super::RefineScreen {
    /// Rows the question card takes out of the chat column.
    ///
    /// It is laid out beside the transcript rather than over it: the card is
    /// where the conversation has got to, so covering the conversation with it
    /// would hide exactly the context the question is about.
    pub(super) fn ask_card_height(&self, area: Rect) -> u16 {
        let Some(RefinePending::Ask(s)) = self.pending.front() else {
            return 0;
        };
        let width = area.width.saturating_sub(8).max(8);
        let prompt = crate::ui::kit::editor::wrap(&s.item().question, width).len() as u16;
        let options = (s.item().options.len() as u16).min(6);
        let want = 1 + prompt.clamp(1, 4) + options + 2;
        want.min(area.height.saturating_sub(8).max(5))
    }

    pub(super) fn render_ask_card(&self, ui: &mut crate::ui::kit::Ui, area: Rect) {
        use crate::ui::kit::card::Card;
        use crate::ui::kit::list::{self, ListState, Row};
        use crate::ui::kit::{ZoneId, ZoneKind};

        let Some(RefinePending::Ask(s)) = self.pending.front() else {
            return;
        };
        if area.height == 0 {
            return;
        }
        let item = s.item();
        let answer = s.answer();
        let accent = ui.theme.accent;
        let ink = ui.theme.ink;
        let soft = ui.theme.ink_soft;
        let faint = ui.theme.ink_faint;

        let meta = if s.items.len() > 1 {
            format!("{}/{}  ← →", s.at + 1, s.items.len())
        } else {
            String::new()
        };
        let mut card = Card::new("The agent needs a decision").accent(accent);
        if !meta.is_empty() {
            card.meta = Some(meta);
        }
        let body = card.render(ui, area);
        if body.height == 0 {
            return;
        }

        let prompt_lines = crate::ui::kit::editor::wrap(&item.question, body.width);
        let prompt_h = (prompt_lines.len() as u16)
            .min(body.height.saturating_sub(2))
            .max(1);
        for (n, range) in prompt_lines.iter().take(prompt_h as usize).enumerate() {
            ui.text(
                Rect {
                    y: body.y + n as u16,
                    height: 1,
                    ..body
                },
                item.question[range.clone()].to_string(),
                Style::default().fg(ink).add_modifier(Modifier::BOLD),
            );
        }

        let rest = Rect {
            y: body.y + prompt_h,
            height: body.height.saturating_sub(prompt_h),
            ..body
        };
        if rest.height < 2 {
            return;
        }
        // The hint owns the last row, the box the one above it, and whatever is
        // left goes to the options — which window themselves.
        let hint_row = Rect {
            y: rest.y + rest.height - 1,
            height: 1,
            ..rest
        };
        let box_row = Rect {
            y: hint_row.y.saturating_sub(1),
            height: 1,
            ..rest
        };
        let opts_area = Rect {
            height: rest.height.saturating_sub(2),
            ..rest
        };

        if !item.options.is_empty() && opts_area.height > 0 {
            let mut state = ListState::new();
            if s.row < item.options.len() {
                state.select(Some(s.row));
            }
            let picked = answer.picked.clone();
            let options = item.options.clone();
            let multiple = item.multiple;
            list::render(
                ui,
                opts_area,
                &mut state,
                options.len(),
                list::Opts::default(),
                |i| {
                    let mark = if picked.contains(&i) {
                        if multiple { "[x] " } else { "◉ " }
                    } else if multiple {
                        "[ ] "
                    } else {
                        "○ "
                    };
                    Row::new(Line::from(vec![
                        Span::styled(mark.to_string(), Style::default().fg(accent)),
                        Span::styled(options[i].clone(), Style::default().fg(ink)),
                    ]))
                },
            );
        }

        let on_box = s.row >= item.options.len();
        let st = ui.interactive(box_row, ZoneId::new(ZoneKind::TextSurface, 0), on_box);
        let bg = ui.surface_of(st);
        ui.fill(box_row, Style::default().bg(bg));
        let width = box_row.width.saturating_sub(2) as usize;
        let mut spans = vec![Span::styled(
            "› ".to_string(),
            Style::default()
                .fg(if on_box { accent } else { faint })
                .bg(bg),
        )];
        if answer.text.is_empty() && !on_box {
            spans.push(Span::styled(
                truncate_cols("or type your own answer", width),
                Style::default().fg(faint).bg(bg),
            ));
        } else {
            let (before, after) = input::caret_halves(&answer.text, answer.cursor, width);
            spans.push(Span::styled(before, Style::default().fg(ink).bg(bg)));
            if on_box {
                spans.push(Span::styled(
                    "▏".to_string(),
                    Style::default().fg(ui.theme.stream_cursor).bg(bg),
                ));
            }
            spans.push(Span::styled(after, Style::default().fg(ink).bg(bg)));
        }
        ui.line(box_row, Line::from(spans), Style::default().bg(bg));

        let hint = if s.confirm_dismiss {
            "Esc again to dismiss without answering".to_string()
        } else {
            let enter = if item.multiple {
                "↵ toggle"
            } else if s.is_last() {
                "↵ submit"
            } else {
                "↵ next"
            };
            let nav = if s.items.len() > 1 {
                " · ←→ question"
            } else {
                ""
            };
            format!("↑↓ choose · type to answer{nav} · {enter} · ^s send · Esc dismiss")
        };
        ui.text(
            hint_row,
            truncate_cols(&hint, hint_row.width as usize),
            Style::default().fg(soft),
        );
    }
}
