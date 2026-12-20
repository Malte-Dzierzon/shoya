//! The Shelf (1 書架): home / project picker; `i` launches the import wizard, `Enter` opens a project.

use std::path::PathBuf;

use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::ListState;

use crate::model::{ChapterKind, ChapterStatus, Project};
use crate::theme::{Theme, status_glyph};
use crate::ui::glyphs::{self, Glyph};
use crate::ui::kit::list::ListState as KitListState;
use crate::ui::mouse::{MouseGesture, MouseInput};
use crate::ui::text::{col_width, pad_to_cols, thai_display_safe, truncate_cols};

use crate::app::Action;
use crate::app::action_table::{self, Act};
use crate::app::overlay::Overlay;

/// Selection covers `projects.len()` project rows plus the trailing import row.
pub struct ShelfScreen {
    list: ListState,
    /// The kit list's scroll offset, kept across frames so the viewport never
    /// snaps back to the top (U12); selection still lives in `list`.
    kit_state: KitListState,
    unimported: Vec<(PathBuf, u64)>,
    /// The list's drawn rectangle, captured each frame for mouse hit-testing.
    list_area: Rect,
}

/// One row of the shelf list. Only projects and the import row are selectable;
/// the rule and the loose files below it are there to be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ShelfRow {
    Project(usize),
    Rule,
    Import,
    File(usize),
}

/// Action ids for this screen's table. Stable within the screen: they are also
/// the zone index every one of its controls registers under.
const S_IMPORT: u16 = 0;
const S_RESCAN: u16 = 1;
const S_OPEN: u16 = 2;
const S_RENAME: u16 = 3;
const S_DELETE: u16 = 4;

impl ShelfScreen {
    pub fn new() -> Self {
        let mut list = ListState::default();
        list.select(Some(0));
        Self {
            list,
            kit_state: KitListState::new(),
            unimported: Vec::new(),
            list_area: Rect::default(),
        }
    }

    /// Re-discover importable source files in the working root.
    pub fn rescan(&mut self, root: &std::path::Path) {
        self.unimported = crate::workspace::scan::find_importable_files(root);
    }

    pub fn select_first(&mut self) {
        self.list.select(Some(0));
    }

    /// Total selectable rows: every project plus the trailing import row.
    fn row_count(&self, projects: &[Project]) -> usize {
        projects.len() + 1
    }

    fn import_row_index(&self, projects: &[Project]) -> usize {
        projects.len()
    }

    fn import_files(&self) -> Vec<(PathBuf, u64)> {
        self.unimported.clone()
    }

    pub fn handle_key(
        &mut self,
        key: KeyEvent,
        projects: &[Project],
        preferred_language: crate::model::TargetLanguage,
        acts: &[Act],
    ) -> Action {
        // Commands come from the table the App serves, user bindings already
        // folded in; only navigation is left here.
        match action_table::hit(acts, &key) {
            action_table::KeyHit::Run(id) => {
                return self
                    .run(id, projects, preferred_language)
                    .unwrap_or(Action::None);
            }
            action_table::KeyHit::Blocked => return Action::None,
            action_table::KeyHit::Miss => {}
        }

        let rows = self.row_count(projects);
        let sel = self
            .list
            .selected()
            .unwrap_or(0)
            .min(rows.saturating_sub(1));
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                let next = if sel == 0 {
                    rows.saturating_sub(1)
                } else {
                    sel - 1
                };
                self.list.select(Some(next));
                Action::None
            }
            KeyCode::Down | KeyCode::Char('j') => {
                let next = if rows == 0 { 0 } else { (sel + 1) % rows };
                self.list.select(Some(next));
                Action::None
            }
            KeyCode::Home | KeyCode::Char('g') => {
                self.list.select(Some(0));
                Action::None
            }
            KeyCode::End | KeyCode::Char('G') => {
                self.list.select(Some(rows.saturating_sub(1)));
                Action::None
            }
            _ => Action::None,
        }
    }

    /// Mouse: the wheel moves the cursor; a click selects the row under it; a
    /// double-click (or a click on the already-selected row) opens it — opening a
    /// project or, on the import row, the import wizard.
    pub fn handle_mouse(
        &mut self,
        m: MouseInput,
        zone: Option<crate::ui::kit::ZoneId>,
        projects: &[Project],
        preferred_language: crate::model::TargetLanguage,
    ) -> Action {
        match m.gesture {
            MouseGesture::ScrollUp => {
                self.select_delta(projects, -1);
                Action::None
            }
            MouseGesture::ScrollDown => {
                self.select_delta(projects, 1);
                Action::None
            }
            MouseGesture::Click { double } => {
                // The clicked row comes from the registry the list wrote while
                // drawing, so there is no second copy of the row layout here to
                // fall out of step with it.
                let Some(row) = zone.and_then(|z| z.row_index()) else {
                    return Action::None;
                };
                let Some(target) = self.selection_at_row(projects, row) else {
                    return Action::None;
                };
                let import_idx = self.import_row_index(projects);
                let already = self.list.selected() == Some(target);
                self.list.select(Some(target));
                if double || already {
                    if target == import_idx {
                        return Action::show_overlay(Overlay::import(
                            self.import_files(),
                            projects,
                            preferred_language,
                        ));
                    }
                    if let Some(p) = projects.get(target) {
                        return Action::OpenProject(p.id.clone());
                    }
                }
                Action::None
            }
            // The router opens this row's menu straight after, so the
            // selection has to be on the row the menu is about.
            MouseGesture::RightClick => {
                if let Some(target) = zone
                    .and_then(|z| z.row_index())
                    .and_then(|row| self.selection_at_row(projects, row))
                {
                    self.list.select(Some(target));
                }
                Action::None
            }
        }
    }

    /// Move the cursor by `delta`, clamped (no wrap — scroll shouldn't loop).
    fn select_delta(&mut self, projects: &[Project], delta: i32) {
        let rows = self.row_count(projects);
        if rows == 0 {
            return;
        }
        let cur = self.list.selected().unwrap_or(0) as i32;
        let next = (cur + delta).clamp(0, rows as i32 - 1) as usize;
        self.list.select(Some(next));
    }

    /// The rows this shelf shows, in screen order.
    ///
    /// Shared with the click handler: the list interleaves a rule and the
    /// loose source files among the selectable rows, so a clicked row index is
    /// not a selection index, and the mapping is only right while both sides
    /// agree about where the extras went.
    pub(crate) fn rows(&self, projects: &[Project]) -> Vec<ShelfRow> {
        let mut rows: Vec<ShelfRow> = (0..projects.len()).map(ShelfRow::Project).collect();
        rows.push(ShelfRow::Rule);
        rows.push(ShelfRow::Import);
        rows.extend((0..self.unimported.len()).map(ShelfRow::File));
        rows
    }

    /// The selection index a clicked row stands for, if it is selectable.
    pub(crate) fn selection_at_row(&self, projects: &[Project], row: usize) -> Option<usize> {
        match self.rows(projects).get(row)? {
            ShelfRow::Project(i) => Some(*i),
            // A loose file is not its own destination — clicking one is a
            // request to import it, which is the row above.
            ShelfRow::Import | ShelfRow::File(_) => Some(self.import_row_index(projects)),
            ShelfRow::Rule => None,
        }
    }

    pub fn render(
        &mut self,
        ui: &mut crate::ui::kit::Ui,
        area: Rect,
        projects: &[Project],
        foreign_busy: &[std::path::PathBuf],
        acts: &[Act],
    ) {
        use crate::ui::kit::list::{self, Row};
        use crate::ui::kit::toolbar::{RowActions, Toolbar};
        use crate::ui::kit::{ZoneId, ZoneKind, ctx::row_at};

        let count = self.row_count(projects);
        if self.list.selected().is_none_or(|s| s >= count) {
            self.list.select(Some(count.saturating_sub(1)));
        }
        ui.fill(area, Style::default().bg(ui.theme.bg));
        if area.height < 2 {
            return;
        }

        let summary = format!(
            "./  ({} project{} · {} source file{})",
            projects.len(),
            plural(projects.len()),
            self.unimported.len(),
            plural(self.unimported.len()),
        );
        ui.line(
            row_at(area, 0),
            Line::from(vec![
                Span::styled(
                    " Shelf ",
                    Style::default()
                        .fg(ui.theme.ink)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled("- your projects", Style::default().fg(ui.theme.ink_soft)),
            ]),
            Style::default().bg(ui.theme.bg),
        );
        let cw = col_width(&summary) as u16;
        if area.width > cw + 2 {
            ui.text(
                Rect {
                    x: area.x + area.width - cw - 1,
                    y: area.y,
                    width: cw,
                    height: 1,
                },
                summary,
                Style::default().fg(ui.theme.ink_faint).bg(ui.theme.bg),
            );
        }

        // The row between the title and the list was already blank, so the
        // toolbar costs this screen nothing.
        Toolbar::new(acts).render(
            ui,
            Rect {
                x: area.x + 2,
                y: area.y + 1,
                width: area.width.saturating_sub(3),
                height: 1,
            },
        );

        let list_area = Rect {
            x: area.x,
            y: area.y + 2,
            width: area.width,
            height: area.height.saturating_sub(2),
        };
        self.list_area = list_area;

        let rows = self.rows(projects);
        let import_idx = self.import_row_index(projects);
        let selected_row = self.list.selected().and_then(|sel| {
            rows.iter().position(|r| match r {
                ShelfRow::Project(i) => *i == sel,
                ShelfRow::Import => sel == import_idx,
                _ => false,
            })
        });

        // Built before the list borrows `ui`: the row closure only needs
        // strings and colours, not the render context.
        // Scaled reserve: vol + tally + touched (~40 cols) on narrow so
        // 80-col terminals still show names; wider screens keep the old 48.
        let reserve = if list_area.width < 100 { 44 } else { 48 };
        let name_w = list_area.width.saturating_sub(reserve).max(12) as usize;
        let rule_color = ui.theme.rule;
        let accent = ui.theme.accent;
        let dim = Style::default().fg(ui.theme.ink_faint);
        let cells: Vec<ProjectCells> = projects
            .iter()
            .map(|p| {
                let busy = foreign_busy.iter().any(|d| {
                    crate::workspace::session::same_project_dir(d.as_path(), p.dir.as_path())
                });
                project_cells(p, name_w, busy, ui.theme)
            })
            .collect();
        let files: Vec<(String, String)> = self
            .unimported
            .iter()
            .map(|(path, size)| {
                (
                    thai_display_safe(path.file_name().and_then(|s| s.to_str()).unwrap_or("?")),
                    human_size(*size),
                )
            })
            .collect();
        let import_note = format!(
            "{} importable file{} in this folder",
            self.unimported.len(),
            plural(self.unimported.len())
        );
        let list_w = list_area.width;

        // Scroll offset lives in the screen so it survives across frames;
        // selection is re-synced from `self.list` every frame.
        self.kit_state.select(selected_row);
        list::render(
            ui,
            list_area,
            &mut self.kit_state,
            rows.len(),
            list::Opts {
                rail: true,
                scrollbar: true,
                kind: ZoneKind::Row,
                id_base: 0,
            },
            |i| match &rows[i] {
                ShelfRow::Project(n) => Row::new(cells[*n].line()),
                ShelfRow::Rule => Row::header(Line::from(Span::styled(
                    format!("   {}", "┄".repeat(list_w.saturating_sub(5) as usize)),
                    Style::default().fg(rule_color),
                ))),
                ShelfRow::Import => {
                    let label = "＋ Import file …";
                    let used = col_width(label) + 3;
                    let note_w = col_width(&import_note);
                    let mut spans = vec![Span::styled(
                        label.to_string(),
                        Style::default().fg(accent).add_modifier(Modifier::BOLD),
                    )];
                    if (list_w as usize) > used + note_w + 4 {
                        spans.push(Span::raw(" ".repeat(list_w as usize - used - note_w - 2)));
                        spans.push(Span::styled(import_note.clone(), dim));
                    }
                    Row::new(Line::from(spans))
                }
                ShelfRow::File(n) => {
                    let (name, size) = &files[*n];
                    let max_name = (list_w as usize).saturating_sub(10).max(8);
                    Row::header(Line::from(vec![
                        Span::styled(
                            format!("   {}", truncate_cols(&thai_display_safe(name), max_name)),
                            dim,
                        ),
                        Span::styled(format!("   {size}"), dim),
                    ]))
                }
            },
        );

        // The selected row's own verbs, drawn over the right end of the row the
        // list just registered — so the buttons act on the same row the keys
        // do, and their geometry comes from the registry rather than a second
        // copy of the row layout.
        if let Some(i) = selected_row
            && matches!(rows.get(i), Some(ShelfRow::Project(_)))
            && let Some(rect) = ui.zones.rect_of(ZoneId::row(i))
        {
            RowActions::new(acts).render(ui, rect);
        }
    }

    /// This screen's commands, availability resolved for this frame. Drawn as
    /// the toolbar row and the selected row's buttons.
    pub fn actions(&self, projects: &[Project]) -> Vec<Act> {
        use action_table::Accel;

        let sel = self.list.selected().unwrap_or(0);
        let on_project = projects.get(sel).is_some();
        vec![
            Act::toolbar(S_IMPORT, "import", Accel::key('i')),
            Act::toolbar(S_RESCAN, "rescan", Accel::key('r')),
            Act::row(S_OPEN, "open", Accel::code(KeyCode::Enter)),
            Act::row(S_RENAME, "rename", Accel::key('R')).when(on_project),
            Act::row(S_DELETE, "delete", Accel::key('d')).when(on_project),
        ]
    }

    /// Run the action `id` stands for, however it was reached. `None` means
    /// no such action here.
    pub fn run(
        &mut self,
        id: u16,
        projects: &[Project],
        preferred_language: crate::model::TargetLanguage,
    ) -> Option<Action> {
        let sel = self
            .list
            .selected()
            .unwrap_or(0)
            .min(self.row_count(projects).saturating_sub(1));
        let import = |screen: &Self| {
            Action::show_overlay(Overlay::import(
                screen.import_files(),
                projects,
                preferred_language,
            ))
        };
        Some(match id {
            S_IMPORT => import(self),
            S_RESCAN => {
                // Project rescan is the App's job; here we only rescan local
                // source files.
                self.rescan(&working_root());
                Action::None
            }
            S_OPEN => {
                if sel == self.import_row_index(projects) {
                    import(self)
                } else if let Some(p) = projects.get(sel) {
                    Action::OpenProject(p.id.clone())
                } else {
                    Action::None
                }
            }
            S_RENAME => match projects.get(sel) {
                Some(p) => Action::show_overlay(Overlay::project_title_edit(
                    p.id.clone(),
                    p.title.clone(),
                    p.translated_title.clone(),
                    p.target_language,
                    p.source_language,
                )),
                None => Action::None,
            },
            S_DELETE => match projects.get(sel) {
                Some(p) => Action::show_overlay(Overlay::confirm(
                    "Delete project?",
                    format!(
                        "Permanently delete “{}” and ALL its files (raw, translations, glossary, characters)? This cannot be undone.",
                        p.title
                    ),
                    Action::DeleteProject { id: p.id.clone() },
                )),
                None => Action::None,
            },
            _ => return None,
        })
    }

    /// Navigation only. Every command this screen has is a control now — a
    /// toolbar button or a button on the selected row — so the footer no longer
    /// restates them.
    pub fn hints(&self) -> &'static [(&'static str, &'static str)] {
        &[("↑↓", "move"), ("Home/End", "ends")]
    }
}

impl Default for ShelfScreen {
    fn default() -> Self {
        Self::new()
    }
}

/// A project row's pieces. Selection styling is the list's job now, so nothing
/// here knows whether the row is selected — which is what lets the cells be
/// built outside the render closure, where borrowing the palette would clash
/// with the list's own borrow.
pub(crate) struct ProjectCells {
    glyph: String,
    glyph_color: ratatui::style::Color,
    name: String,
    vol: String,
    tally: String,
    touched: String,
    soft: ratatui::style::Color,
    faint: ratatui::style::Color,
}

impl ProjectCells {
    fn line(&self) -> Line<'static> {
        Line::from(vec![
            Span::styled(self.glyph.clone(), Style::default().fg(self.glyph_color)),
            Span::raw("  "),
            Span::raw(self.name.clone()),
            Span::styled(self.vol.clone(), Style::default().fg(self.soft)),
            Span::styled(self.tally.clone(), Style::default().fg(self.soft)),
            Span::styled(self.touched.clone(), Style::default().fg(self.faint)),
        ])
    }
}

fn project_cells(p: &Project, name_w: usize, foreign_busy: bool, theme: &Theme) -> ProjectCells {
    let (glyph, glyph_color) = if foreign_busy {
        (glyphs::BUSY_OTHER, theme.status_working)
    } else {
        overall_glyph(p, theme)
    };
    let tally = tally_of(p);
    let name_src = if p.translated_title.trim().is_empty() {
        p.title.clone()
    } else {
        format!("{} · {}", p.title, p.translated_title)
    };
    ProjectCells {
        glyph: glyph.to_string(),
        glyph_color,
        name: pad_to_cols(
            &truncate_cols(&thai_display_safe(&name_src), name_w),
            name_w,
        ),
        vol: format!("Vol.{}  ", p.volumes.first().map(|v| v.number).unwrap_or(1)),
        tally: format!(
            "{}{}{} {}{}{} {}{}{} {}{}{}  ",
            glyphs::MOON_FULL,
            glyphs::ICON_GAP,
            tally.0,
            glyphs::MOON_FIRST_QUARTER,
            glyphs::ICON_GAP,
            tally.1,
            glyphs::MOON_NEW,
            glyphs::ICON_GAP,
            tally.2,
            glyphs::CROSS,
            glyphs::ICON_GAP,
            tally.3
        ),
        touched: if foreign_busy {
            "running elsewhere".to_string()
        } else {
            touched_label(p)
        },
        soft: theme.ink_soft,
        faint: theme.ink_faint,
    }
}

/// Project glyph: the most urgent state wins.
fn overall_glyph(p: &Project, theme: &Theme) -> (Glyph, ratatui::style::Color) {
    let mut any_working = false;
    let mut any_failed = false;
    let mut any_needs_review = false;
    let mut any_pending = false;
    let mut all_done = true;
    let mut any = false;
    for vol in &p.volumes {
        for ch in &vol.chapters {
            any = true;
            match ch.status {
                ChapterStatus::Failed => any_failed = true,
                ChapterStatus::NeedsReview => any_needs_review = true,
                s if s.is_active() || s == ChapterStatus::Paused => any_working = true,
                ChapterStatus::Done | ChapterStatus::Appended => {}
                _ => any_pending = true,
            }
            // NeedsReview is written content, so it doesn't keep a project looking
            // perpetually incomplete — it surfaces via the warn glyph below.
            if !super::project::counts_as_done(ch.status) {
                all_done = false;
            }
        }
    }
    let status = if !any {
        ChapterStatus::Pending
    } else if any_failed {
        ChapterStatus::Failed
    } else if any_working {
        ChapterStatus::Translating
    } else if any_needs_review {
        ChapterStatus::NeedsReview
    } else if all_done {
        ChapterStatus::Done
    } else if any_pending {
        ChapterStatus::Pending
    } else {
        ChapterStatus::Done
    };
    status_glyph(ChapterKind::Prose, status, theme)
}

/// (done, working, pending, failed) tally across all volumes.
fn tally_of(p: &Project) -> (u32, u32, u32, u32) {
    let (mut done, mut working, mut pending, mut failed) = (0, 0, 0, 0);
    for vol in &p.volumes {
        let (d, w, pe, f) = super::project::tally_chapters(&vol.chapters);
        done += d;
        working += w;
        pending += pe;
        failed += f;
    }
    (done, working, pending, failed)
}

fn touched_label(p: &Project) -> String {
    match p.touched {
        Some(t) => {
            let now = chrono::Utc::now();
            let delta = now.signed_duration_since(t);
            let secs = delta.num_seconds().max(0);
            let human = if secs < 60 {
                "just now".to_string()
            } else if secs < 3600 {
                format!("{}m ago", secs / 60)
            } else if secs < 86_400 {
                format!("{}h ago", secs / 3600)
            } else if secs < 172_800 {
                "yesterday".to_string()
            } else {
                format!("{}d ago", secs / 86_400)
            };
            format!("touched {human}")
        }
        None => String::new(),
    }
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

pub(crate) fn human_size(bytes: u64) -> String {
    let mb = bytes as f64 / 1_048_576.0;
    if mb >= 1.0 {
        format!("{mb:.1} MB")
    } else {
        let kb = bytes as f64 / 1024.0;
        format!("{kb:.0} KB")
    }
}

fn working_root() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::mouse::{MouseGesture, MouseInput};

    fn proj(id: &str) -> Project {
        Project {
            id: id.to_string(),
            dir: std::env::temp_dir().join(id),
            title: id.to_string(),
            translated_title: String::new(),
            target_language: crate::model::TargetLanguage::Thai,
            source_language: crate::model::SourceLanguage::Auto,
            domain: crate::model::DomainProfile::Literary,
            created: None,
            touched: None,
            volumes: Vec::new(),
            models: None,
        }
    }

    fn click(double: bool, col: u16, row: u16) -> MouseInput {
        MouseInput {
            gesture: MouseGesture::Click { double },
            col,
            row,
        }
    }

    fn key(c: char) -> KeyEvent {
        KeyEvent::new(
            KeyCode::Char(c),
            ratatui::crossterm::event::KeyModifiers::NONE,
        )
    }

    /// Every id the table declares has a `run` arm. Without this a screen can
    /// advertise a key that falls through to nothing, which is exactly how
    /// Project ended up printing `Q QA` for an action that did not exist.
    #[test]
    fn every_declared_action_has_a_handler() {
        let projects = vec![proj("alpha")];
        let mut screen = ShelfScreen::new();
        for act in screen.actions(&projects) {
            assert!(
                screen
                    .run(act.id, &projects, crate::model::TargetLanguage::Thai)
                    .is_some(),
                "{} ({}) is advertised with no handler",
                act.label,
                act.accel.shown()
            );
        }
    }

    /// Pressing an action's accelerator and running it by id are the same
    /// thing, because the key router looks the key up in this very table.
    #[test]
    fn a_key_and_its_control_reach_the_same_action() {
        let projects = vec![proj("alpha")];
        let lang = crate::model::TargetLanguage::Thai;
        let mut a = ShelfScreen::new();
        a.list.select(Some(0));
        let mut b = ShelfScreen::new();
        b.list.select(Some(0));

        let acts = a.actions(&projects);
        let by_key = a.handle_key(key('d'), &projects, lang, &acts);
        let by_id = b.run(S_DELETE, &projects, lang).unwrap();
        assert_eq!(
            format!("{by_key:?}"),
            format!("{by_id:?}"),
            "the key and the control must produce the same action"
        );
    }

    /// Everything the screen declares is reachable without the keyboard: drawn
    /// as a control, or listed in the row's context menu.
    #[test]
    fn nothing_is_keyboard_only() {
        let projects = vec![proj("alpha")];
        let mut screen = ShelfScreen::new();
        screen.list.select(Some(0));
        let acts = screen.actions(&projects);
        let (_, zones) = crate::ui::kit::ctx::draw_test(100, 24, |ui, area| {
            screen.render(ui, area, &projects, &[], &acts);
        });
        for act in &acts {
            assert!(
                act.placement != action_table::Placement::Menu,
                "{} would be reachable only from the menu",
                act.label
            );
            assert!(
                zones.contains(act.zone()),
                "{} is declared but nothing drew a control for it",
                act.label
            );
        }
    }

    /// A single click selects the row under the pointer; clicking the (now)
    /// selected row again opens the project.
    #[test]
    fn click_selects_then_opens() {
        let projects = vec![proj("alpha"), proj("beta")];
        let mut s = ShelfScreen::new();
        let acts = s.actions(&projects);
        let (_, zones) = crate::ui::kit::ctx::draw_test(90, 20, |ui, area| {
            s.render(ui, area, &projects, &[], &acts)
        });
        // Ask the registry where the second project row landed rather than
        // working it out from the list area a second time.
        let rect = zones
            .rect_of(crate::ui::kit::ZoneId::row(1))
            .expect("second project row");
        let at = (rect.x + 4, rect.y);
        let zone = zones.at(at.0, at.1);

        // Row 0 starts selected; clicking another row selects it, no open.
        let a = s.handle_mouse(
            click(false, at.0, at.1),
            zone,
            &projects,
            crate::model::TargetLanguage::Thai,
        );
        assert!(matches!(a, Action::None));
        assert_eq!(s.list.selected(), Some(1));

        // Clicking the already-selected project opens it.
        match s.handle_mouse(
            click(false, at.0, at.1),
            zone,
            &projects,
            crate::model::TargetLanguage::Thai,
        ) {
            Action::OpenProject(id) => assert_eq!(id, "beta"),
            other => panic!("expected OpenProject, got {other:?}"),
        }
    }

    /// The wheel walks the selection (clamped, no wrap past the import row).
    #[test]
    fn wheel_moves_selection_clamped() {
        let projects = vec![proj("alpha"), proj("beta")];
        let mut s = ShelfScreen::new(); // rows = 2 projects + import = 3
        s.handle_mouse(
            MouseInput {
                gesture: MouseGesture::ScrollUp,
                col: 0,
                row: 0,
            },
            None,
            &projects,
            crate::model::TargetLanguage::Thai,
        );
        assert_eq!(s.list.selected(), Some(0), "scroll up at the top stays put");
        for _ in 0..5 {
            s.handle_mouse(
                MouseInput {
                    gesture: MouseGesture::ScrollDown,
                    col: 0,
                    row: 0,
                },
                None,
                &projects,
                crate::model::TargetLanguage::Thai,
            );
        }
        assert_eq!(s.list.selected(), Some(2), "clamps at the import row");
    }

    /// U12: on a cramped 80x24 viewport with a large shelf, the scroll offset
    /// lives in the screen — selecting the end keeps it visible across
    /// re-renders instead of snapping back to the top.
    #[test]
    fn scroll_offset_survives_rerender_on_80x24() {
        let projects: Vec<Project> = (0..40).map(|i| proj(&format!("proj-{i:02}"))).collect();
        let mut s = ShelfScreen::new();
        s.list.select(Some(39));
        let acts = s.actions(&projects);
        for _ in 0..2 {
            let _ = crate::ui::kit::ctx::draw_test(80, 24, |ui, area| {
                s.render(ui, area, &projects, &[], &acts)
            });
        }
        assert!(
            s.kit_state.offset() > 0,
            "offset must follow the end selection, got {}",
            s.kit_state.offset()
        );
        assert_eq!(
            s.list.selected(),
            Some(39),
            "re-render must not move selection"
        );
        let (_, zones) = crate::ui::kit::ctx::draw_test(80, 24, |ui, area| {
            s.render(ui, area, &projects, &[], &acts)
        });
        assert!(
            zones.contains(crate::ui::kit::ZoneId::row(39)),
            "end row must stay registered (visible) on 80x24"
        );
    }

    /// C1: the toolbar is a single row at every width. It collapses to icons
    /// on cramped terminals (never wrapping or overflowing its row), and the
    /// footer stays navigation-only — every action already has a control.
    #[test]
    fn toolbar_is_a_single_row_that_never_wraps() {
        use crate::ui::kit::ZoneId;
        for w in [40u16, 80, 100, 160] {
            let projects = vec![proj("alpha"), proj("beta")];
            let mut s = ShelfScreen::new();
            s.list.select(Some(0));
            let acts = s.actions(&projects);
            let (lines, zones) = crate::ui::kit::ctx::draw_test(w, 24, |ui, area| {
                s.render(ui, area, &projects, &[], &acts);
            });
            // Both toolbar controls share the toolbar row (area.y + 1).
            for id in [S_IMPORT, S_RESCAN] {
                let rect = zones
                    .rect_of(ZoneId::action(id))
                    .unwrap_or_else(|| panic!("toolbar control {id} missing at {w} cols"));
                assert_eq!(rect.y, 1, "toolbar control {id} left its row at {w} cols");
                assert_eq!(rect.height, 1, "toolbar control {id} wrapped at {w} cols");
            }
            // Nothing registered runs off the frame.
            for (rect, zid) in zones.all() {
                assert!(
                    rect.x + rect.width <= w && rect.y + rect.height <= 24,
                    "{zid:?} at {rect:?} overflows a {w}x24 frame"
                );
            }
            // No replacement-character smears on the toolbar row.
            assert!(
                !lines[1].contains('�'),
                "stray chars on the toolbar row at {w} cols: {:?}",
                lines[1]
            );
            // Wide shows full labels; either way it stays one row.
            if w >= 100 {
                assert!(
                    lines[1].contains("import") && lines[1].contains("rescan"),
                    "full labels missing at {w} cols: {:?}",
                    lines[1]
                );
            }
        }
    }

    /// C1: the footer stays a single row of navigation hints at normal widths.
    /// Open/rename/delete/import are toolbar and row buttons, so footer text
    /// never restates them (see `the_footer_advertises_only_what_has_no_control`).
    #[test]
    fn footer_hints_stay_a_single_row() {
        use crate::ui::kit::shortcuts::hints_from;
        let mut hints = hints_from(ShelfScreen::new().hints());
        hints.extend_from_slice(crate::ui::chrome::global_hints());
        for w in [80u16, 100, 160] {
            assert_eq!(
                crate::ui::chrome::build_bar(&hints, None, None).height(w),
                1,
                "footer wraps at {w} cols"
            );
        }
    }
}
