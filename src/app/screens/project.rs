//! The Project Dashboard (2 棚): chapter tree + context files + detail card; launches runs (`t`/`T`).

use std::collections::HashSet;

use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, ListState, Paragraph};

use crate::model::{Chapter, ChapterKind, ChapterStatus, Project, UsageStats, Volume};
use crate::theme::{self, Theme, status_glyph};
use crate::ui::glyphs;
use crate::ui::mouse::{MouseGesture, MouseInput};
use crate::ui::text::{
    CompactNumStyle, col_width, compact_num, pad_to_cols, thai_display_safe, truncate_cols,
    truncate_tail_cols,
};
use crate::ui::widgets::{render_line_gauge, status_cell};

use crate::app::action_table::{self, Act};
use crate::app::overlay::Overlay;
use crate::app::{Action, ActiveProject};

/// A flattened tree row: either a volume header or a chapter.
enum Row<'a> {
    Volume(&'a Volume),
    Chapter { vol: u32, ch: &'a Chapter },
}

/// The owned identity of a clicked tree row, copied out so the borrow of the
/// (immutable) row list ends before `handle_mouse` mutates screen state.
enum TreeHit {
    Volume(u32),
    Chapter { vol: u32, ch: u32 },
}

pub struct ProjectScreen {
    tree: ListState,
    collapsed: HashSet<u32>,
    /// 0 = tree, 1 = context/detail panel (h/l moves focus between them).
    focus_panel: u8,
    /// Multi-select set of `(volume, chapter)` ids (Space toggles). Keyed by
    /// volume too so same-numbered chapters in other volumes don't ghost-mark.
    selected: HashSet<(u32, u32)>,
    /// Mouse hit-test rects, refreshed every frame: the chapter tree's inner area
    /// and the right-hand context/detail column.
    pub(crate) tree_area: Rect,
    pub(crate) side_area: Rect,
}

/// Action ids for this screen's table. Stable within the screen: they are also
/// the zone index every one of its controls registers under.
const P_TRANSLATE_VOL: u16 = 0;
const P_EXPORT: u16 = 1;
const P_ADD_VOLUME: u16 = 2;
const P_READ: u16 = 3;
const P_QUEUE: u16 = 4;
const P_MARK: u16 = 5;
const P_DELETE: u16 = 6;
const P_TRANSLATE_ALL: u16 = 7;
const P_ADD_CHAPTERS: u16 = 8;
const P_IMAGES: u16 = 9;
const P_TITLE: u16 = 10;
const P_SYNOPSIS: u16 = 11;
const P_QA: u16 = 12;

impl ProjectScreen {
    pub fn new() -> Self {
        let mut tree = ListState::default();
        tree.select(Some(0));
        Self {
            tree,
            collapsed: HashSet::new(),
            focus_panel: 0,
            selected: HashSet::new(),
            tree_area: Rect::default(),
            side_area: Rect::default(),
        }
    }

    /// Build the visible (non-collapsed) row list for the active project.
    fn rows<'a>(&self, active: &'a ActiveProject) -> Vec<Row<'a>> {
        let mut rows = Vec::new();
        for vol in &active.project.volumes {
            rows.push(Row::Volume(vol));
            if !self.collapsed.contains(&vol.number) {
                for ch in &vol.chapters {
                    rows.push(Row::Chapter {
                        vol: vol.number,
                        ch,
                    });
                }
            }
        }
        rows
    }

    /// The chapter number under the cursor, if the selected row is a chapter.
    fn selected_chapter(&self, active: &ActiveProject) -> Option<u32> {
        let rows = self.rows(active);
        let idx = self.tree.selected()?;
        match rows.get(idx)? {
            Row::Chapter { ch, .. } => Some(ch.number),
            Row::Volume(_) => None,
        }
    }

    /// The `(volume, chapter)` id under the cursor, if the row is a chapter.
    fn selected_chapter_id(&self, active: &ActiveProject) -> Option<(u32, u32)> {
        let rows = self.rows(active);
        let idx = self.tree.selected()?;
        match rows.get(idx)? {
            Row::Chapter { vol, ch } => Some((*vol, ch.number)),
            Row::Volume(_) => None,
        }
    }

    fn selected_volume(&self, active: &ActiveProject) -> Option<u32> {
        let rows = self.rows(active);
        let idx = self.tree.selected()?;
        match rows.get(idx)? {
            Row::Chapter { vol, .. } => Some(*vol),
            Row::Volume(v) => Some(v.number),
        }
    }

    /// Whether this chapter is in the marked set — what `P_QUEUE` and
    /// `P_DELETE` act on when it is not empty.
    ///
    /// Test-only: no live caller remains since the native GUI went away.
    #[cfg(test)]
    pub fn is_marked(&self, vol: u32, ch: u32) -> bool {
        self.selected.contains(&(vol, ch))
    }

    /// Test-only: no live caller remains since the native GUI went away.
    #[cfg(test)]
    pub fn marked_count(&self) -> usize {
        self.selected.len()
    }

    /// Mark or unmark one chapter. The pointer's equivalent of `Space`.
    ///
    /// Test-only: no live caller remains since the native GUI went away.
    #[cfg(test)]
    pub fn toggle_mark(&mut self, vol: u32, ch: u32) {
        let id = (vol, ch);
        if !self.selected.insert(id) {
            self.selected.remove(&id);
        }
    }

    /// Test-only: no live caller remains since the native GUI went away.
    #[cfg(test)]
    pub fn clear_marks(&mut self) {
        self.selected.clear();
    }

    fn marked_ids(&self, active: &ActiveProject) -> Vec<(u32, u32)> {
        let known: HashSet<(u32, u32)> = active
            .project
            .volumes
            .iter()
            .flat_map(|v| v.chapters.iter().map(|ch| (v.number, ch.number)))
            .collect();
        let mut ids: Vec<(u32, u32)> = self
            .selected
            .iter()
            .copied()
            .filter(|id| known.contains(id))
            .collect();
        ids.sort_unstable();
        ids
    }

    fn marked_chapters_in_vol(&self, vol: u32) -> Vec<u32> {
        let mut chapters: Vec<u32> = self
            .selected
            .iter()
            .filter(|(v, _)| *v == vol)
            .map(|(_, ch)| *ch)
            .collect();
        chapters.sort_unstable();
        chapters
    }

    fn volume_header_index(&self, active: &ActiveProject, vol: u32) -> Option<usize> {
        self.rows(active)
            .iter()
            .position(|r| matches!(r, Row::Volume(v) if v.number == vol))
    }

    fn collapse_all_volumes(&mut self, active: &ActiveProject) {
        let follow = self.selected_volume(active);
        for vol in &active.project.volumes {
            self.collapsed.insert(vol.number);
        }
        if let Some(vol) = follow
            && let Some(idx) = self.volume_header_index(active, vol)
        {
            self.tree.select(Some(idx));
        }
    }

    fn expand_all_volumes(&mut self) {
        self.collapsed.clear();
    }

    pub fn handle_key(
        &mut self,
        key: KeyEvent,
        active: Option<&ActiveProject>,
        acts: &[Act],
    ) -> Action {
        let Some(active) = active else {
            return Action::None;
        };

        let rows = self.rows(active);
        let n = rows.len();
        let sel = self.tree.selected().unwrap_or(0).min(n.saturating_sub(1));
        drop(rows);

        // Commands come from the table; what is left here is navigation —
        // moving the cursor, stepping between the panels, folding volumes.
        let action = match action_table::hit(acts, &key) {
            action_table::KeyHit::Run(id) => self.run(id, Some(active)).unwrap_or(Action::None),
            action_table::KeyHit::Blocked => Action::None,
            action_table::KeyHit::Miss => match key.code {
                KeyCode::Up | KeyCode::Char('k') => {
                    let next = if sel == 0 {
                        n.saturating_sub(1)
                    } else {
                        sel - 1
                    };
                    self.tree.select(Some(next));
                    Action::None
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    let next = if n == 0 { 0 } else { (sel + 1) % n };
                    self.tree.select(Some(next));
                    Action::None
                }
                KeyCode::Char('h') | KeyCode::Left => {
                    if self.focus_panel == 1 {
                        self.focus_panel = 0;
                    } else if let Some(vol) = self.selected_volume(active) {
                        self.collapsed.insert(vol);
                    }
                    Action::None
                }
                KeyCode::Char('l') | KeyCode::Right => {
                    if let Some(vol) = self.selected_volume_row(active) {
                        self.collapsed.remove(&vol);
                    } else {
                        self.focus_panel = 1;
                    }
                    Action::None
                }
                KeyCode::Char('z') => {
                    self.collapse_all_volumes(active);
                    Action::None
                }
                KeyCode::Char('Z') => {
                    self.expand_all_volumes();
                    Action::None
                }
                _ => Action::None,
            },
        };

        // Auto-follow volume changes when navigation lands without another action.
        if matches!(action, Action::None)
            && let Some(v) = self.selected_volume(active)
            && v != active.vol
        {
            return Action::SetActiveVolume { vol: v };
        }
        action
    }

    /// The volume number when the cursor is on a volume *header* row, as
    /// opposed to on a chapter inside one.
    fn selected_volume_row(&self, active: &ActiveProject) -> Option<u32> {
        let rows = self.rows(active);
        let sel = self.tree.selected().unwrap_or(0);
        match rows.get(sel) {
            Some(Row::Volume(v)) => Some(v.number),
            _ => None,
        }
    }

    /// This screen's commands, availability resolved for this frame. Drawn as
    /// the band under the dashboard and the selected tree row's verbs.
    pub fn actions(&self, active: Option<&ActiveProject>) -> Vec<Act> {
        use action_table::Accel;

        // With no project open nothing is available, but the table is still
        // the table: help and the command bar read the screen's commands from
        // here, and a list that disappeared with the project would document
        // nothing.
        let live = active.is_some();
        let on_volume_row = active.is_some_and(|a| self.selected_volume_row(a).is_some());
        let on_chapter = active.is_some_and(|a| self.selected_chapter_id(a).is_some());
        let marked = active.map_or(0, |a| self.marked_ids(a).len());
        let deletable = on_chapter
            || active.is_some_and(|a| {
                let vol = self.selected_volume(a).unwrap_or(a.vol);
                !self.marked_chapters_in_vol(vol).is_empty()
            });

        vec![
            Act::toolbar(P_TRANSLATE_VOL, "translate vol", Accel::key('T')).when(live),
            Act::toolbar(P_EXPORT, "export", Accel::key('x')).when(live),
            Act::toolbar(P_ADD_VOLUME, "add volume", Accel::key('V')).when(live),
            Act::row(P_READ, "read", Accel::code(KeyCode::Enter)).when(on_chapter || on_volume_row),
            Act::row(P_QUEUE, "queue", Accel::key('t').or(KeyCode::Char('a')))
                .when(on_chapter || marked > 0),
            Act::row(P_MARK, "mark", Accel::key(' ')).when(on_chapter),
            Act::row(P_DELETE, "delete", Accel::key('d')).when(deletable),
            Act::menu(P_TRANSLATE_ALL, "translate whole project", Accel::key('A')).when(live),
            Act::menu(P_ADD_CHAPTERS, "add chapters", Accel::key('i')).when(live),
            Act::menu(P_IMAGES, "refresh images", Accel::key('M')).when(live),
            Act::menu(P_TITLE, "edit title", Accel::key('e')).when(live),
            Act::menu(P_SYNOPSIS, "edit synopsis", Accel::key('y')).when(live),
            Act::menu(P_QA, "QA report", Accel::key('Q')).when(live),
        ]
    }

    /// Run the action `id` stands for, however it was reached. `None` means
    /// no such action here.
    pub fn run(&mut self, id: u16, active: Option<&ActiveProject>) -> Option<Action> {
        // Every id below is one this screen has; `None` is reserved for an id
        // that is not, so an unhandled action stays distinguishable from one
        // that simply has nothing to act on yet.
        let Some(active) = active else {
            return self.knows(id).then_some(Action::None);
        };
        let vol = self.selected_volume(active).unwrap_or(active.vol);
        Some(match id {
            // Chapter selection (incl. the disk-completeness check that catches
            // partial files scanning as Done) happens in apply, which has cfg.
            P_TRANSLATE_VOL => match self.selected_volume(active) {
                Some(vol) => Action::StartVolumeTranslation { vol },
                None => Action::None,
            },
            P_EXPORT => Action::show_overlay(Overlay::export(vol)),
            P_ADD_VOLUME => Action::AddVolume,
            P_READ => {
                if let Some(ch) = self.selected_chapter(active) {
                    Action::OpenChapter { chapter: ch }
                } else if let Some(v) = self.selected_volume_row(active) {
                    if self.collapsed.contains(&v) {
                        self.collapsed.remove(&v);
                    } else {
                        self.collapsed.insert(v);
                    }
                    Action::None
                } else {
                    Action::None
                }
            }
            P_QUEUE => {
                let marked = self.marked_ids(active);
                if !marked.is_empty() {
                    self.selected.clear();
                    Action::EnqueueChapters { chapters: marked }
                } else if let Some(id) = self.selected_chapter_id(active) {
                    Action::EnqueueChapters { chapters: vec![id] }
                } else {
                    Action::None
                }
            }
            P_MARK => {
                if let Some(id) = self.selected_chapter_id(active)
                    && !self.selected.insert(id)
                {
                    self.selected.remove(&id);
                }
                Action::None
            }
            P_DELETE => {
                let marked = self.marked_chapters_in_vol(vol);
                let chapters = if !marked.is_empty() {
                    marked
                } else if let Some(ch) = self.selected_chapter(active) {
                    vec![ch]
                } else {
                    Vec::new()
                };
                if chapters.is_empty() {
                    Action::None
                } else {
                    let body = if chapters.len() == 1 {
                        format!("Delete chapter {:03} from Vol.{vol:02}?", chapters[0])
                    } else {
                        format!("Delete {} chapters from Vol.{vol:02}?", chapters.len())
                    };
                    for ch in &chapters {
                        self.selected.remove(&(vol, *ch));
                    }
                    Action::show_overlay(Overlay::confirm(
                        "Delete chapters",
                        body,
                        Action::DeleteChapters { vol, chapters },
                    ))
                }
            }
            P_TRANSLATE_ALL => Action::StartProjectTranslation,
            P_ADD_CHAPTERS => Action::AddChapters { vol },
            P_IMAGES => Action::show_overlay(Overlay::confirm(
                "Update volume images",
                format!(
                    "Re-import the source EPUB for Vol.{vol:02}, copy images as vol{vol}_*, and rewrite image links in raw/ and translated/ Markdown. Translation prose stays unchanged."
                ),
                Action::RefreshVolumeImages { vol },
            )),
            P_TITLE => Action::show_overlay(Overlay::project_title_edit(
                active.project.id.clone(),
                active.project.title.clone(),
                active.project.translated_title.clone(),
                active.project.target_language,
                active.project.source_language,
            )),
            P_SYNOPSIS => {
                let data = crate::workspace::volume::load(&active.workspace);
                Action::show_overlay(Overlay::synopsis_edit(
                    data.synopsis_raw,
                    data.translated_synopsis,
                    active.vol,
                    active.project.title.clone(),
                    active.project.target_language,
                    active.project.source_language,
                ))
            }
            // The App rebuilds the report from the live project on show.
            P_QA => Action::show_overlay(Overlay::qa_placeholder()),
            _ => return None,
        })
    }

    /// Whether `id` is one of this screen's actions at all.
    fn knows(&self, id: u16) -> bool {
        self.actions(None).iter().any(|a| a.id == id)
    }

    /// Mouse: the wheel walks the tree (auto-following the volume under the
    /// cursor, like the keyboard does); a click selects a row; a double-click (or a
    /// click on the selected row) opens a chapter or toggles a volume's collapse.
    /// Clicking the right column focuses it (so `h` steps back to the tree).
    pub fn handle_mouse(
        &mut self,
        m: MouseInput,
        zone: Option<crate::ui::kit::ZoneId>,
        active: Option<&ActiveProject>,
    ) -> Action {
        let Some(active) = active else {
            return Action::None;
        };
        match m.gesture {
            MouseGesture::ScrollUp => {
                self.move_tree(active, -1);
                self.follow_volume(active)
            }
            MouseGesture::ScrollDown => {
                self.move_tree(active, 1);
                self.follow_volume(active)
            }
            MouseGesture::Click { double } => {
                if !m.in_rect(self.tree_area) {
                    if m.in_rect(self.side_area) {
                        self.focus_panel = 1;
                    }
                    return Action::None;
                }
                self.focus_panel = 0;
                let rows = self.rows(active);
                // The clicked row comes from the registry the tree wrote while
                // drawing, rather than being worked back out of the pointer's
                // row and the scroll offset.
                let Some(idx) = zone.and_then(|z| z.row_index()).filter(|i| *i < rows.len()) else {
                    return Action::None;
                };
                let activate = double || self.tree.selected() == Some(idx);
                self.tree.select(Some(idx));
                // Copy the row's identity out so the `rows` borrow ends before we
                // mutate `self.collapsed` / `self.selected`.
                let hit = match &rows[idx] {
                    Row::Chapter { vol, ch } => TreeHit::Chapter {
                        vol: *vol,
                        ch: ch.number,
                    },
                    Row::Volume(v) => TreeHit::Volume(v.number),
                };
                drop(rows);
                match hit {
                    TreeHit::Chapter { vol, ch } => {
                        // Opening resolves against the active volume, so a cross-
                        // volume click first switches volumes (a second click opens).
                        if vol != active.vol {
                            return Action::SetActiveVolume { vol };
                        }
                        if activate {
                            return Action::OpenChapter { chapter: ch };
                        }
                        Action::None
                    }
                    TreeHit::Volume(vnum) => {
                        if activate {
                            if self.collapsed.contains(&vnum) {
                                self.collapsed.remove(&vnum);
                            } else {
                                self.collapsed.insert(vnum);
                            }
                        }
                        if vnum != active.vol {
                            return Action::SetActiveVolume { vol: vnum };
                        }
                        Action::None
                    }
                }
            }
            // The router opens this row's menu straight after, so the
            // selection has to be on the row the menu is about.
            MouseGesture::RightClick => {
                if let Some(idx) = zone
                    .and_then(|z| z.row_index())
                    .filter(|i| *i < self.rows(active).len())
                {
                    self.focus_panel = 0;
                    self.tree.select(Some(idx));
                }
                Action::None
            }
        }
    }

    /// Move the tree cursor by `delta`, clamped (no wrap, so scrolling can't loop).
    fn move_tree(&mut self, active: &ActiveProject, delta: i32) {
        let n = self.rows(active).len();
        if n == 0 {
            return;
        }
        let cur = self.tree.selected().unwrap_or(0) as i32;
        let next = (cur + delta).clamp(0, n as i32 - 1) as usize;
        self.tree.select(Some(next));
    }

    /// Auto-follow the cursor's volume (mirrors `handle_key`'s tail).
    fn follow_volume(&mut self, active: &ActiveProject) -> Action {
        if let Some(v) = self.selected_volume(active)
            && v != active.vol
        {
            return Action::SetActiveVolume { vol: v };
        }
        Action::None
    }

    /// Move the tree cursor onto a volume's header (expanding it), so the App can
    /// land the user on a freshly-added volume after import.
    pub fn focus_volume(&mut self, active: &ActiveProject, vol: u32) {
        self.collapsed.remove(&vol);
        if let Some(idx) = self
            .rows(active)
            .iter()
            .position(|r| matches!(r, Row::Volume(v) if v.number == vol))
        {
            self.tree.select(Some(idx));
        }
    }

    pub fn render(
        &mut self,
        ui: &mut crate::ui::kit::Ui,
        area: Rect,
        active: Option<&ActiveProject>,
        acts: &[Act],
    ) {
        let Some(active) = active else {
            let theme: &Theme = ui.theme;
            empty_state(ui.frame, area, theme);
            return;
        };

        // Project dashboard band on top (title · active volume · overall
        // progress), then the toolbar, then the chapter tree + context/detail
        // panels. This is the one screen whose toolbar genuinely costs a row.
        let panes = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(2),
                Constraint::Length(1),
                Constraint::Min(0),
            ])
            .split(area);
        let narrow = ui.metrics.is_narrow();
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(70), Constraint::Percentage(30)])
            .split(panes[2]);
        // Below 80 cols (`Breakpoint::Narrow`) the side panel collapses and
        // the tree takes the full width; content stays reachable via the
        // tree. Resizing back restores the exact 70/30 split (no toggle —
        // return by resize only), and a panel focus cannot outlive its pane.
        if narrow {
            self.focus_panel = 0;
        }
        let tree_cols = if narrow { panes[2] } else { cols[0] };
        self.side_area = if narrow { Rect::default() } else { cols[1] };

        crate::ui::kit::toolbar::Toolbar::new(acts)
            .has_menu(true)
            .render(
                ui,
                Rect {
                    x: panes[1].x + 1,
                    width: panes[1].width.saturating_sub(2),
                    height: 1,
                    ..panes[1]
                },
            );

        // The tree draws through the kit; the dashboard and side panel are
        // still on the old path and take the frame back out afterwards. The
        // three regions do not overlap, so the order is free.
        self.render_tree(ui, tree_cols, active);

        // The selected row's own verbs, over the right end of the row the tree
        // registered while drawing it.
        if let Some(sel) = self.tree.selected()
            && let Some(rect) = ui.zones.rect_of(crate::ui::kit::ZoneId::row(sel))
        {
            crate::ui::kit::toolbar::RowActions::new(acts).render(ui, rect);
        }

        let theme: &Theme = ui.theme;
        let f: &mut Frame = ui.frame;
        self.render_dashboard(f, panes[0], active, theme);
        if !narrow {
            self.render_side(f, cols[1], active, theme);
        }
    }

    /// The dashboard band: `棚 title` with the active volume + volume count on the
    /// right, and a project-wide chapter-completion gauge below.
    fn render_dashboard(&self, f: &mut Frame, area: Rect, active: &ActiveProject, theme: &Theme) {
        if area.height < 2 {
            return;
        }
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(1), Constraint::Length(1)])
            .split(area);

        // Title line: project title (left), active volume + count (right).
        let prefix = " Project  ";
        let title_src = if active.project.translated_title.trim().is_empty() {
            active.project.title.clone()
        } else {
            format!(
                "{} · {}",
                active.project.title, active.project.translated_title
            )
        };
        let title = truncate_tail_cols(
            &thai_display_safe(&title_src),
            (area.width as usize).saturating_sub(34).max(10),
        );
        let nvols = active.project.volumes.len();
        let vol_label = active
            .project
            .volumes
            .iter()
            .find(|v| v.number == active.vol)
            .and_then(|v| v.label.as_deref());
        let right = match vol_label {
            Some(l) => format!(
                "Vol.{:02} {} · {} vol{}",
                active.vol,
                thai_display_safe(l),
                nvols,
                if nvols == 1 { "" } else { "s" }
            ),
            None => format!(
                "Vol.{:02} · {} vol{}",
                active.vol,
                nvols,
                if nvols == 1 { "" } else { "s" }
            ),
        };
        let mut spans = vec![
            Span::styled(prefix, Style::default().fg(theme.accent)),
            Span::styled(
                title.clone(),
                Style::default().fg(theme.ink).add_modifier(Modifier::BOLD),
            ),
        ];
        let used = col_width(prefix) + col_width(&title);
        let rw = col_width(&right);
        if (area.width as usize) > used + rw + 2 {
            let gap = area.width as usize - used - rw - 1;
            spans.push(Span::raw(" ".repeat(gap)));
            spans.push(Span::styled(right, Style::default().fg(theme.accent_soft)));
        }
        f.render_widget(
            Paragraph::new(Line::from(spans)).style(Style::default().bg(theme.bg)),
            rows[0],
        );

        // Progress line: overall chapter completion across every volume.
        let (done, total) = project_progress(&active.project);
        let pct = if total == 0 {
            0
        } else {
            ((done as f64 / total as f64) * 100.0).round() as u16
        };
        let ratio = if total == 0 {
            0.0
        } else {
            done as f64 / total as f64
        };
        let label = format!(" {done}/{total} chapters · {pct}%");
        render_line_gauge(f, rows[1], ratio, &label, theme);
    }

    fn render_tree(&mut self, ui: &mut crate::ui::kit::Ui, area: Rect, active: &ActiveProject) {
        use crate::ui::kit::ZoneKind;
        use crate::ui::kit::card::Card;
        use crate::ui::kit::list::{self, ListState, Row as KitRow};

        let focused = self.focus_panel == 0;
        let inner = Card::new(" Chapters ")
            .accent(if focused {
                ui.theme.border_focus
            } else {
                ui.theme.rule
            })
            .render(ui, area);
        self.tree_area = inner;

        let rows = self.rows(active);
        let n = rows.len();
        if self.tree.selected().is_none_or(|s| s >= n) {
            self.tree.select(Some(n.saturating_sub(1)));
        }

        // Built before the list borrows `ui`.
        // Scaled reserve: chapter number + status + segs + timestamp gap
        // (~38 cols) on narrow so 80-col terminals still show title tails.
        let reserve = if inner.width < 100 { 38 } else { 46 };
        let name_w = inner.width.saturating_sub(reserve).max(12) as usize;
        let lines: Vec<Line<'static>> = rows
            .iter()
            .map(|row| match row {
                Row::Volume(v) => {
                    volume_row(v, self.collapsed.contains(&v.number), inner.width, ui.theme)
                }
                Row::Chapter { vol, ch } => chapter_row(
                    ch,
                    self.selected.contains(&(*vol, ch.number)),
                    name_w,
                    ui.theme,
                ),
            })
            .collect();

        let mut state = ListState::new();
        state.select(self.tree.selected());
        list::render(
            ui,
            inner,
            &mut state,
            n,
            list::Opts {
                rail: true,
                scrollbar: true,
                kind: ZoneKind::Row,
                id_base: 0,
            },
            |i| KitRow::new(lines[i].clone()),
        );
        // Keep the screen's own offset in step with what was drawn, since the
        // keyboard paging still reads it.
        self.tree.select(state.selected());
        *self.tree.offset_mut() = state.offset();
    }

    /// Context + detail card heights: content-sized with a comfortable floor so the
    /// cards don't feel cramped, but without stretching the detail border to the
    /// bottom of the column.
    fn side_layout_heights(&self, active: &ActiveProject, area_h: u16) -> (u16, u16) {
        const CONTEXT_H: u16 = 7; // 5 rows + border
        let has_chapter = self
            .selected_chapter(active)
            .and_then(|n| find_chapter(active, n))
            .is_some();
        let detail_body = if has_chapter {
            let mut n = 3u16; // status · chunks · source
            if !self.selected.is_empty() {
                n += 1; // marked
            }
            n + 8 // blank · 3 usage · blank separator · t queue · M images
        } else {
            6 // usage · chapters · volumes · blank · prompt · M
        };
        let content_h = detail_body + 2;
        let detail_floor = if has_chapter { 22 } else { 14 };
        let remainder = area_h.saturating_sub(CONTEXT_H);
        let detail_target = (remainder * 2 / 5).max(content_h).max(detail_floor);
        let detail_cap = ((area_h * 55) / 100).max(content_h).min(remainder);
        let detail_h = detail_target.min(detail_cap);
        if CONTEXT_H + detail_h >= area_h {
            (
                CONTEXT_H.min(area_h),
                area_h.saturating_sub(CONTEXT_H).max(4),
            )
        } else {
            (CONTEXT_H, detail_h)
        }
    }

    fn render_side(&self, f: &mut Frame, area: Rect, active: &ActiveProject, theme: &Theme) {
        let (context_h, detail_h) = self.side_layout_heights(active, area.height);
        let gap = area.height.saturating_sub(context_h + detail_h);
        let constraints = if gap > 0 {
            vec![
                Constraint::Length(context_h),
                Constraint::Length(detail_h),
                Constraint::Length(gap),
            ]
        } else {
            vec![Constraint::Length(context_h), Constraint::Length(detail_h)]
        };
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints(constraints)
            .split(area);

        self.render_context(f, rows[0], active, theme);
        self.render_detail(f, rows[1], active, theme);
        if gap > 0 {
            f.render_widget(
                Paragraph::new("").style(Style::default().bg(theme.bg)),
                rows[2],
            );
        }
    }

    fn render_context(&self, f: &mut Frame, area: Rect, active: &ActiveProject, theme: &Theme) {
        let block = Block::default()
            .borders(Borders::ALL)
            .border_set(theme::hairline_set())
            .border_style(Style::default().fg(theme.rule))
            .title(Span::styled(
                " Context ",
                Style::default().fg(theme.ink_soft),
            ))
            .style(Style::default().bg(theme.bg_panel));
        let inner = block.inner(area);
        f.render_widget(block, area);
        let inner_w = inner.width as usize;

        let chars = crate::workspace::characters::load(&active.workspace).len();
        let terms = crate::workspace::glossary::load(&active.workspace).len();

        // STYLE.md's own line count, like every other context row (PROJECT.md
        // shows volume scope, CHARACTERS.md entry counts, GLOSSARY.md term
        // counts) — never chapter progress, which already has the dashboard
        // gauge directly above the tree.
        let (style_glyph, style_color, style_note) =
            match std::fs::read_to_string(active.workspace.style_md()) {
                Ok(text) => (
                    glyphs::MOON_FULL.as_str(),
                    theme.status_done,
                    format!("{} lines", text.lines().count()),
                ),
                Err(_) => (
                    glyphs::MOON_NEW.as_str(),
                    theme.ink_faint,
                    "missing".to_string(),
                ),
            };

        // PROJECT.md is project-level, so its note mirrors the project's scope (volume
        // count) rather than a static "synopsis" word — the editable synopsis is
        // per-volume (VOLUME.md), not a PROJECT.md field.
        let vols = active.project.volumes.len();
        let vol_note = format!("{vols} vol{}", if vols == 1 { "" } else { "s" });

        let files: [(&str, &str, String, ratatui::style::Color); 4] = [
            (
                glyphs::MOON_FULL.as_str(),
                "PROJECT.md",
                vol_note,
                theme.status_done,
            ),
            (
                glyphs::MOON_FULL.as_str(),
                "CHARACTERS.md",
                format!("{chars} entries"),
                theme.status_done,
            ),
            (
                glyphs::MOON_FULL.as_str(),
                "GLOSSARY.md",
                format!("{terms} terms"),
                theme.status_done,
            ),
            (style_glyph, "STYLE.md", style_note, style_color),
        ];
        let mut lines = Vec::new();
        for (glyph, name, note, color) in files {
            lines.push(context_file_line(inner_w, glyph, name, &note, color, theme));
        }
        // Always-visible project usage roll-up (sum of every volume's chapters).
        let pu = active.project.usage_total();
        lines.push(context_file_line(
            inner_w,
            "Σ",
            "project",
            &format!(
                "${:.4} · {} tok",
                pu.cost_usd,
                compact_num(pu.tokens.total, CompactNumStyle::Decimal)
            ),
            theme.accent,
            theme,
        ));
        f.render_widget(
            Paragraph::new(lines).style(Style::default().bg(theme.bg_panel)),
            inner,
        );
    }

    fn render_detail(&self, f: &mut Frame, area: Rect, active: &ActiveProject, theme: &Theme) {
        let ch_no = self.selected_chapter(active);
        let chapter = ch_no.and_then(|n| find_chapter(active, n));
        let inner_w = block_inner_width(area);

        let title = match &chapter {
            Some(c) if !c.title.is_empty() => {
                let body = truncate_tail_cols(
                    &thai_display_safe(&c.title),
                    area.width.saturating_sub(14) as usize,
                );
                format!(" Selected — {body} ")
            }
            _ => " Selected ".to_string(),
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .border_set(theme::hairline_set())
            .border_style(Style::default().fg(theme.rule))
            .title(Span::styled(
                truncate_cols(&title, area.width.saturating_sub(2) as usize),
                Style::default().fg(theme.ink_soft),
            ))
            .style(Style::default().bg(theme.bg_panel));
        let inner = block.inner(area);
        f.render_widget(block, area);

        let faint = Style::default().fg(theme.ink_faint);
        let soft = Style::default().fg(theme.ink_soft);
        let accent = Style::default().fg(theme.accent);
        let inner_h = inner.height as usize;
        // The volume-images hint is this panel's footer: identical in both
        // branches and pinned to the last inner row, whatever the content
        // above needs.
        const M_HINT: &str = "M update volume images";
        let mut lines = Vec::new();
        if let Some(c) = chapter {
            let (glyph, color) = status_glyph(c.kind, c.status, theme);
            let mut status = format!("{glyph} {}", status_word(c.status));
            if c.is_partial_review() {
                status.push_str(" · partial");
            }
            lines.push(side_field_line(
                "status",
                &status,
                inner_w,
                faint,
                Style::default().fg(color),
            ));
            let chunk_progress = if c.total_chunks == 0 {
                format!("{} done", c.committed_chunks)
            } else if c.skipped_chunks > 0 {
                format!(
                    "{} / {} translated · {} skipped",
                    c.translated_chunks().min(c.total_chunks),
                    c.total_chunks,
                    c.skipped_chunks
                )
            } else {
                format!(
                    "{} / {} done",
                    c.committed_chunks.min(c.total_chunks),
                    c.total_chunks
                )
            };
            lines.push(side_field_line(
                "chunks",
                &chunk_progress,
                inner_w,
                faint,
                soft,
            ));
            lines.push(side_field_line(
                "source",
                &format!("{} segs", c.source_segments),
                inner_w,
                faint,
                soft,
            ));
            // Lifetime usage at all three levels (chapter → volume → project).
            lines.push(Line::raw(""));
            lines.push(usage_line("chapter", &c.usage, inner_w, theme));
            if let Some(vol) = find_volume(active, c.number) {
                lines.push(usage_line("volume", &vol.usage_total(), inner_w, theme));
            }
            lines.push(usage_line(
                "project",
                &active.project.usage_total(),
                inner_w,
                theme,
            ));
            if !self.selected.is_empty() {
                let nvols = self
                    .selected
                    .iter()
                    .map(|(v, _)| *v)
                    .collect::<HashSet<_>>()
                    .len();
                let label = if nvols > 1 {
                    format!("{} chapter(s) · {} vols", self.selected.len(), nvols)
                } else {
                    format!("{} chapter(s)", self.selected.len())
                };
                lines.push(side_field_line(
                    "marked",
                    &label,
                    inner_w,
                    faint,
                    Style::default().fg(theme.accent),
                ));
            }
            // Blank separator plus filler pins `t` / `M` to the bottom two
            // inner rows instead of floating them mid-panel when the card is
            // taller than its body.
            lines.push(Line::raw(""));
            for _ in 0..inner_h.saturating_sub(lines.len() + 2) {
                lines.push(Line::raw(""));
            }
            lines.push(side_indented_line("t queue", inner_w, accent));
            lines.push(side_indented_line(M_HINT, inner_w, accent));
        } else {
            lines.push(usage_line(
                "project",
                &active.project.usage_total(),
                inner_w,
                theme,
            ));
            // Nothing highlighted: project-wide stats so the card still says
            // something useful instead of one usage line and a prompt.
            let (done, total) = project_progress(&active.project);
            let chapters_note = if total == 0 {
                "empty project".to_string()
            } else {
                format!("{done}/{total} done")
            };
            lines.push(side_field_line(
                "chapters",
                &chapters_note,
                inner_w,
                faint,
                soft,
            ));
            let nvols = active.project.volumes.len();
            lines.push(side_field_line(
                "volumes",
                &format!("{nvols} vol{}", if nvols == 1 { "" } else { "s" }),
                inner_w,
                faint,
                soft,
            ));
            lines.push(Line::raw(""));
            lines.push(side_indented_line(
                "Select a chapter to see its detail.",
                inner_w,
                faint,
            ));
            // Filler pins `M` to the last inner row, as in the chapter branch.
            for _ in 0..inner_h.saturating_sub(lines.len() + 1) {
                lines.push(Line::raw(""));
            }
            lines.push(side_indented_line(M_HINT, inner_w, accent));
        }
        f.render_widget(
            Paragraph::new(lines).style(Style::default().bg(theme.bg_panel)),
            inner,
        );
    }

    /// Navigation only. Every command this screen has is a control now — the
    /// toolbar, the selected row's buttons, or the menu behind `⋯` — so the
    /// footer no longer restates fifteen keys.
    pub fn hints(&self) -> &'static [(&'static str, &'static str)] {
        &[("↑↓", "move"), ("h/l", "panel"), ("z/Z", "fold")]
    }
}

impl Default for ProjectScreen {
    fn default() -> Self {
        Self::new()
    }
}

/// A volume row. Selection styling belongs to the list now, so this draws only
/// what the row says, not what state it is in.
fn volume_row(v: &Volume, collapsed: bool, width: u16, theme: &Theme) -> Line<'static> {
    let caret = if collapsed { "▸" } else { "▾" };
    let tally = vol_tally(v);
    let label = match &v.label {
        Some(l) => format!("Vol.{:02} {}", v.number, thai_display_safe(l)),
        None => format!("Vol.{:02}", v.number),
    };
    let tally_str = format!(
        "{}{}{} {}{}{} {}{}{} {}{}{}",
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
    );
    let used = col_width(&format!("{caret} {label}  ")) + col_width(&tally_str);
    let fill = (width as usize).saturating_sub(used + 3);
    let dots = "┄".repeat(fill.min(width as usize));

    Line::from(vec![
        Span::styled(
            format!("{caret} {label} "),
            Style::default().fg(theme.ink).add_modifier(Modifier::BOLD),
        ),
        Span::styled(dots, Style::default().fg(theme.rule)),
        Span::styled(
            format!("  {tally_str}"),
            Style::default().fg(theme.ink_soft),
        ),
    ])
}

/// A chapter row. The mark is the multi-select state, which is the row's own
/// data; selection and focus styling belong to the list.
///
/// The status field is fixed-width (12 = "needs review", the longest label)
/// with a two-column gap before the timestamp, so a truncated label can never
/// touch the time (`needs rev…18:53`). Both halves go through
/// `truncate_cols` + `pad_to_cols`, never a raw format string.
fn chapter_row(ch: &Chapter, marked: bool, name_w: usize, theme: &Theme) -> Line<'static> {
    const STATUS_W: usize = 12;
    const TIME_GAP: &str = "  ";
    let cell = status_cell(ch.kind, ch.status, theme);
    let mark = if marked {
        crate::ui::glyphs::CHECKBOX_ON
    } else {
        crate::ui::glyphs::CHECKBOX_OFF
    };
    let name = pad_to_cols(
        &truncate_cols(&thai_display_safe(&ch.title), name_w),
        name_w,
    );
    let status = if ch.is_partial_review() {
        "partial"
    } else {
        status_word(ch.status)
    };
    let time = ch
        .last_run
        .map(|t| t.format("%H:%M").to_string())
        .unwrap_or_default();

    Line::from(vec![
        Span::styled(
            mark.as_str().to_string(),
            Style::default().fg(if marked {
                theme.accent
            } else {
                theme.ink_faint
            }),
        ),
        Span::raw(" "),
        cell,
        Span::styled(
            format!(" {:03}  ", ch.number),
            Style::default().fg(theme.ink_faint),
        ),
        Span::styled(name, Style::default().fg(theme.ink)),
        Span::styled(
            format!("{:>5} segs ", ch.source_segments),
            Style::default().fg(theme.ink_faint),
        ),
        Span::styled(
            pad_to_cols(&truncate_cols(status, STATUS_W), STATUS_W),
            Style::default().fg(theme.ink_soft),
        ),
        Span::raw(TIME_GAP),
        Span::styled(time, Style::default().fg(theme.ink_faint)),
    ])
}

fn empty_state(f: &mut Frame, area: Rect, theme: &Theme) {
    let lines = vec![
        Line::raw(""),
        Line::raw(""),
        Line::from(Span::styled(
            "  No project open.",
            Style::default().fg(theme.ink_soft),
        )),
        Line::raw(""),
        Line::from(Span::styled(
            "  Press 1 to return to the Shelf and open one with ↵.",
            Style::default().fg(theme.ink_faint),
        )),
    ];
    f.render_widget(
        Paragraph::new(lines).style(Style::default().bg(theme.bg)),
        area,
    );
}

fn find_chapter(active: &ActiveProject, number: u32) -> Option<&Chapter> {
    for vol in &active.project.volumes {
        for ch in &vol.chapters {
            if ch.number == number {
                return Some(ch);
            }
        }
    }
    None
}

/// The volume that owns `chapter`, for per-volume usage roll-ups.
fn find_volume(active: &ActiveProject, chapter: u32) -> Option<&Volume> {
    active
        .project
        .volumes
        .iter()
        .find(|v| v.chapters.iter().any(|c| c.number == chapter))
}

/// Inner width of a bordered side-panel block (left + right border).
fn block_inner_width(area: Rect) -> usize {
    area.width.saturating_sub(2) as usize
}

fn context_name_cols(inner_w: usize) -> usize {
    let lead_w = col_width(&format!(" {} ", glyphs::MOON_FULL));
    let avail = inner_w.saturating_sub(lead_w);
    if avail <= 20 {
        avail.saturating_sub(6).clamp(8, 12)
    } else {
        15.min(avail.saturating_sub(10))
    }
}

fn context_file_line(
    inner_w: usize,
    glyph: &str,
    name: &str,
    note: &str,
    color: ratatui::style::Color,
    theme: &Theme,
) -> Line<'static> {
    let lead = format!(" {glyph} ");
    let lead_w = col_width(&lead);
    let name_w = context_name_cols(inner_w);
    let note_w = inner_w.saturating_sub(lead_w + name_w + 1);
    Line::from(vec![
        Span::styled(lead, Style::default().fg(color)),
        Span::styled(pad_to_cols(name, name_w), Style::default().fg(theme.ink)),
        Span::raw(" "),
        Span::styled(
            truncate_cols(note, note_w),
            Style::default().fg(theme.ink_faint),
        ),
    ])
}

fn side_label_part(label: &str) -> String {
    format!(" {:<7}", label)
}

fn side_labeled_line(
    label: &str,
    value: &str,
    width: usize,
    label_style: Style,
    value_style: Style,
) -> Line<'static> {
    let label_part = side_label_part(label);
    let budget = width.saturating_sub(col_width(&label_part) + 1);
    Line::from(vec![
        Span::styled(label_part, label_style),
        Span::raw(" "),
        Span::styled(truncate_cols(value, budget), value_style),
    ])
}

fn side_indented_line(value: &str, width: usize, style: Style) -> Line<'static> {
    let indent = side_label_part("");
    let budget = width.saturating_sub(col_width(&indent) + 1);
    Line::from(vec![
        Span::raw(indent),
        Span::raw(" "),
        Span::styled(truncate_cols(value, budget), style),
    ])
}

fn side_field_line(
    label: &str,
    value: &str,
    width: usize,
    label_style: Style,
    value_style: Style,
) -> Line<'static> {
    side_labeled_line(label, value, width, label_style, value_style)
}

/// One labelled usage line for the detail card: `label  N tok · M tools · $C`.
fn usage_line(label: &str, u: &UsageStats, width: usize, theme: &Theme) -> Line<'static> {
    let label_style = Style::default().fg(theme.ink_faint);
    let value_style = Style::default().fg(theme.ink_soft);
    let label_part = side_label_part(label);
    let budget = width.saturating_sub(col_width(&label_part) + 1);
    let full = format!(
        "{} tok · {} tools · ${:.4}",
        compact_num(u.tokens.total, CompactNumStyle::Decimal),
        u.tool_calls,
        u.cost_usd
    );
    let value = if col_width(&full) <= budget {
        full
    } else {
        let mid = format!(
            "{} tok · {} tools",
            compact_num(u.tokens.total, CompactNumStyle::Decimal),
            u.tool_calls,
        );
        if col_width(&mid) <= budget {
            truncate_cols(&mid, budget)
        } else {
            truncate_cols(
                &format!(
                    "{}·{}·${:.1}",
                    compact_num(u.tokens.total, CompactNumStyle::Decimal),
                    u.tool_calls,
                    u.cost_usd
                ),
                budget,
            )
        }
    };
    Line::from(vec![
        Span::styled(label_part, label_style),
        Span::raw(" "),
        Span::styled(value, value_style),
    ])
}

pub(crate) fn translatable(ch: &Chapter) -> bool {
    matches!(ch.kind, ChapterKind::Prose)
        && (!ch.status.is_terminal() || ch.status == ChapterStatus::Failed)
}

/// (done, total) chapter counts across every volume, for the dashboard gauge.
/// NeedsReview counts as done (content exists); Appended too.
fn project_progress(p: &Project) -> (usize, usize) {
    let mut done = 0;
    let mut total = 0;
    for v in &p.volumes {
        for c in &v.chapters {
            total += 1;
            if counts_as_done(c.status) {
                done += 1;
            }
        }
    }
    (done, total)
}

fn vol_tally(v: &Volume) -> (u32, u32, u32, u32) {
    tally_chapters(&v.chapters)
}

/// Done for progress: `Done` | `Appended` | `NeedsReview` (content exists).
/// The per-chapter row still shows the warn glyph/label for `NeedsReview`.
pub(crate) fn counts_as_done(s: ChapterStatus) -> bool {
    matches!(
        s,
        ChapterStatus::Done | ChapterStatus::Appended | ChapterStatus::NeedsReview
    )
}

/// (done, working, pending, failed) over any chapter slice — shared with the
/// shelf roll-up so the buckets cannot drift between screens.
pub(crate) fn tally_chapters(chapters: &[Chapter]) -> (u32, u32, u32, u32) {
    let mut done = 0;
    let mut working = 0;
    let mut pending = 0;
    let mut failed = 0;
    for ch in chapters {
        match ch.status {
            s if counts_as_done(s) => done += 1,
            ChapterStatus::Failed => failed += 1,
            s if s.is_active() || s == ChapterStatus::Paused => working += 1,
            _ => pending += 1,
        }
    }
    (done, working, pending, failed)
}

fn status_word(s: ChapterStatus) -> &'static str {
    match s {
        ChapterStatus::Pending => "pending",
        ChapterStatus::Chunking => "chunking",
        ChapterStatus::Translating => "translating",
        ChapterStatus::Reviewing => "reviewing",
        ChapterStatus::Appended => "appended",
        ChapterStatus::Done => "done",
        ChapterStatus::NeedsReview => "needs review",
        ChapterStatus::Failed => "failed",
        ChapterStatus::Paused => "paused",
        ChapterStatus::Partial => "partial",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Press a key the way `App` does: resolve the screen's table first, then
    /// dispatch from it. The screen no longer builds its own, so a test that
    /// skipped this step would not be exercising the real path.
    fn press(screen: &mut ProjectScreen, k: KeyEvent, active: &ActiveProject) -> Action {
        let acts = screen.actions(Some(active));
        screen.handle_key(k, Some(active), &acts)
    }
    use crate::model::{ModelSet, Project};
    use crate::workspace::Workspace;
    use ratatui::crossterm::event::{KeyEvent, KeyModifiers};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::empty())
    }

    fn chapter(number: u32) -> Chapter {
        Chapter {
            number,
            title: format!("Chapter {number:03}"),
            kind: ChapterKind::Prose,
            status: ChapterStatus::Pending,
            source_segments: 1,
            total_chunks: 0,
            committed_chunks: 0,
            skipped_chunks: 0,
            last_run: None,
            usage: UsageStats::default(),
            spine_hrefs: Vec::new(),
        }
    }

    /// Paused chapters are in-flight work interrupted, not queued work:
    /// whichever screen tallies them, they count as working.
    #[test]
    fn tally_counts_paused_as_working() {
        let mut paused = chapter(2);
        paused.status = ChapterStatus::Paused;
        let mut failed = chapter(3);
        failed.status = ChapterStatus::Failed;
        let (done, working, pending, failed_n) = tally_chapters(&[chapter(1), paused, failed]);
        assert_eq!((done, working, pending, failed_n), (0, 1, 1, 1));
    }

    fn active_project() -> ActiveProject {
        let dir = std::env::temp_dir().join(format!("shoya_project_screen_{}", std::process::id()));
        active_project_in(dir)
    }

    fn active_project_in(dir: std::path::PathBuf) -> ActiveProject {
        ActiveProject {
            project: Project {
                id: "novel".to_string(),
                dir: dir.clone(),
                title: "Novel".to_string(),
                translated_title: String::new(),
                target_language: crate::model::TargetLanguage::Thai,
                source_language: crate::model::SourceLanguage::Auto,
                domain: crate::model::DomainProfile::Literary,
                created: None,
                touched: None,
                volumes: vec![Volume {
                    number: 1,
                    dir: dir.join("Vol_01"),
                    label: None,
                    chapters: vec![chapter(1), chapter(2)],
                }],
                models: None,
            },
            workspace: Workspace::new(dir, 1),
            clients: Some(crate::llm::ClientSet::single(std::sync::Arc::new(
                crate::llm::mock::MockClient::default(),
            )
                as std::sync::Arc<dyn crate::llm::client::LlmClient>)),
            models: ModelSet::default(),
            vol: 1,
        }
    }

    /// Two-volume project (each volume has chapters 1 & 2), active on Vol.01 —
    /// the fixture for the auto-follow-the-cursor volume-switching tests.
    fn two_vol_project() -> ActiveProject {
        let mut active = active_project();
        let dir = active.project.dir.clone();
        active.project.volumes.push(Volume {
            number: 2,
            dir: dir.join("Vol_02"),
            label: None,
            chapters: vec![chapter(1), chapter(2)],
        });
        active
    }

    #[test]
    fn t_prefers_marked_chapters_and_clears_marks() {
        let active = active_project();
        let mut screen = ProjectScreen::new();

        // Row 0 is the volume header; move to chapter 1 and mark it with Space.
        assert!(matches!(
            press(&mut screen, key(KeyCode::Down), &active),
            Action::None
        ));
        assert!(matches!(
            press(&mut screen, key(KeyCode::Char(' ')), &active),
            Action::None
        ));
        assert!(screen.selected.contains(&(1, 1)));

        // Move the cursor to chapter 2. Pressing `t` must translate the marked
        // chapter, not the cursor row, then clear the mark state.
        assert!(matches!(
            press(&mut screen, key(KeyCode::Down), &active),
            Action::None
        ));
        match press(&mut screen, key(KeyCode::Char('t')), &active) {
            Action::EnqueueChapters { chapters, .. } => assert_eq!(chapters, vec![(1, 1)]),
            other => panic!("expected EnqueueChapters, got {other:?}"),
        }
        assert!(
            screen.selected.is_empty(),
            "marks clear after queueing translation"
        );

        // With no marks, `t` remains the single-chapter shortcut for the cursor row.
        match press(&mut screen, key(KeyCode::Char('t')), &active) {
            Action::EnqueueChapters { chapters, .. } => assert_eq!(chapters, vec![(1, 2)]),
            other => panic!("expected EnqueueChapters, got {other:?}"),
        }
    }

    #[test]
    fn cursor_into_next_volume_switches_active_volume() {
        let active = two_vol_project(); // active.vol == 1, cursor on Vol.01 header
        let mut screen = ProjectScreen::new();

        // Down over Vol.01's two chapters stays in volume 1 (no switch).
        assert!(matches!(
            press(&mut screen, key(KeyCode::Down), &active),
            Action::None
        ));
        assert!(matches!(
            press(&mut screen, key(KeyCode::Down), &active),
            Action::None
        ));
        // The next Down lands on the Vol.02 header → auto-switch the active volume.
        match press(&mut screen, key(KeyCode::Down), &active) {
            Action::SetActiveVolume { vol } => assert_eq!(vol, 2),
            other => panic!("expected SetActiveVolume, got {other:?}"),
        }
    }

    #[test]
    fn switching_volume_preserves_marks() {
        let active = two_vol_project();
        let mut screen = ProjectScreen::new();

        // Mark chapter 1 in Vol.01.
        press(&mut screen, key(KeyCode::Down), &active);
        press(&mut screen, key(KeyCode::Char(' ')), &active);
        assert!(screen.selected.contains(&(1, 1)));

        // Crossing into Vol.02 keeps the marks so cross-volume queueing works.
        press(&mut screen, key(KeyCode::Down), &active);
        let action = press(&mut screen, key(KeyCode::Down), &active);
        assert!(matches!(action, Action::SetActiveVolume { vol: 2 }));
        assert!(
            screen.selected.contains(&(1, 1)),
            "marks persist when leaving a volume"
        );
    }

    #[test]
    fn cross_volume_mark_and_queue() {
        let active = two_vol_project();
        let mut screen = ProjectScreen::new();

        // Mark Vol.01 ch 1.
        press(&mut screen, key(KeyCode::Down), &active);
        press(&mut screen, key(KeyCode::Char(' ')), &active);

        // Move to Vol.02 ch 1 and mark it too.
        press(&mut screen, key(KeyCode::Down), &active);
        press(&mut screen, key(KeyCode::Down), &active);
        press(&mut screen, key(KeyCode::Down), &active);
        press(&mut screen, key(KeyCode::Char(' ')), &active);

        match press(&mut screen, key(KeyCode::Char('t')), &active) {
            Action::EnqueueChapters { chapters, .. } => {
                assert_eq!(chapters, vec![(1, 1), (2, 1)]);
            }
            other => panic!("expected EnqueueChapters, got {other:?}"),
        }
        assert!(
            screen.selected.is_empty(),
            "marks clear after queueing translation"
        );
    }

    #[test]
    fn marks_are_scoped_to_their_volume() {
        // Marking Vol.01's chapter 1 must not ghost-mark Vol.02's chapter 1
        // (the tree renders every volume, and they share chapter numbers).
        let active = two_vol_project();
        let mut screen = ProjectScreen::new();

        press(&mut screen, key(KeyCode::Down), &active);
        press(&mut screen, key(KeyCode::Char(' ')), &active);

        assert!(screen.selected.contains(&(1, 1)));
        assert!(
            !screen.selected.contains(&(2, 1)),
            "same-numbered chapter in another volume must not be marked"
        );
    }

    #[test]
    fn v_key_requests_add_volume() {
        let active = active_project();
        let mut screen = ProjectScreen::new();
        assert!(matches!(
            press(&mut screen, key(KeyCode::Char('V')), &active),
            Action::AddVolume
        ));
    }

    fn click(double: bool, col: u16, row: u16) -> crate::ui::mouse::MouseInput {
        crate::ui::mouse::MouseInput {
            gesture: crate::ui::mouse::MouseGesture::Click { double },
            col,
            row,
        }
    }

    /// Clicking a chapter row selects it; a double-click (or a click on the
    /// selected row) opens it in the Reader.
    #[test]
    fn clicking_a_chapter_selects_then_opens() {
        let active = active_project(); // Vol.01 with chapters 1 & 2
        let mut screen = ProjectScreen::new();
        let acts = screen.actions(Some(&active));
        let (_, zones) = crate::ui::kit::ctx::draw_test(100, 30, |ui, area| {
            screen.render(ui, area, Some(&active), &acts)
        });
        // Rows: 0 = Vol header, 1 = ch 1, 2 = ch 2. Ask the registry where
        // row 1 landed rather than deriving it from the tree area again.
        let rect = zones
            .rect_of(crate::ui::kit::ZoneId::row(1))
            .expect("chapter row");
        let (cx, cy) = (rect.x + 4, rect.y);
        let zone = zones.at(cx, cy);

        let a = screen.handle_mouse(click(false, cx, cy), zone, Some(&active));
        assert!(matches!(a, Action::None));
        assert_eq!(screen.tree.selected(), Some(1));

        // Clicking the selected chapter row opens it.
        match screen.handle_mouse(click(false, cx, cy), zone, Some(&active)) {
            Action::OpenChapter { chapter } => assert_eq!(chapter, 1),
            other => panic!("expected OpenChapter, got {other:?}"),
        }
    }

    /// Clicking a row in another volume switches the active volume first (the same
    /// auto-follow the keyboard does), rather than opening across volumes.
    #[test]
    fn clicking_into_another_volume_follows_it() {
        let active = two_vol_project(); // active.vol == 1
        let mut screen = ProjectScreen::new();
        let acts = screen.actions(Some(&active));
        let (_, zones) = crate::ui::kit::ctx::draw_test(100, 30, |ui, area| {
            screen.render(ui, area, Some(&active), &acts)
        });
        // Rows: 0 Vol.01, 1 ch1, 2 ch2, 3 Vol.02, 4 ch1, 5 ch2.
        let rect = zones
            .rect_of(crate::ui::kit::ZoneId::row(3))
            .expect("second volume header");
        let (cx, cy) = (rect.x + 4, rect.y);
        match screen.handle_mouse(click(false, cx, cy), zones.at(cx, cy), Some(&active)) {
            Action::SetActiveVolume { vol } => assert_eq!(vol, 2),
            other => panic!("expected SetActiveVolume, got {other:?}"),
        }
    }

    /// `Breakpoint::Narrow` (< 80 cols): no side panel is drawn, so none may
    /// be hit-tested (`side_area` stays empty) and the tree owns the width;
    /// a panel focus cannot outlive the collapse. At Medium+ the rail and
    /// its mouse target are back.
    #[test]
    fn narrow_breakpoint_collapses_the_side_panel() {
        for (w, side_visible) in [(70u16, false), (79, false), (80, true), (130, true)] {
            let active = active_project();
            let mut screen = ProjectScreen::new();
            screen.focus_panel = 1;
            let acts = screen.actions(Some(&active));
            crate::ui::kit::ctx::draw_test(w, 24, |ui, area| {
                screen.render(ui, area, Some(&active), &acts)
            });
            if side_visible {
                assert_ne!(
                    screen.side_area,
                    Rect::default(),
                    "side panel mouse target must exist at {w} cols"
                );
                assert_eq!(screen.focus_panel, 1, "focus survives at {w} cols");
            } else {
                assert_eq!(
                    screen.side_area,
                    Rect::default(),
                    "hidden side panel must not be hit-tested at {w} cols"
                );
                assert_eq!(screen.focus_panel, 0, "panel focus resets at {w} cols");
                assert_eq!(
                    screen.tree_area.width,
                    w - 2,
                    "tree takes the full width (minus card border) at {w} cols"
                );
            }
        }
    }

    #[test]
    fn chapter_tree_draws_a_scrollbar_when_overflowing() {
        let mut active = active_project();
        let vol = active.project.volumes.first_mut().unwrap();
        for i in 3..=40 {
            vol.chapters.push(chapter(i));
        }
        let mut screen = ProjectScreen::new();
        let acts = screen.actions(Some(&active));
        let (lines, _) = crate::ui::kit::ctx::draw_test(100, 12, |ui, area| {
            screen.render(ui, area, Some(&active), &acts)
        });

        let outer_right = (screen.tree_area.x + screen.tree_area.width) as usize;
        let mut saw_bar = false;
        for row in screen.tree_area.y..screen.tree_area.y + screen.tree_area.height {
            let cell = lines[row as usize].chars().nth(outer_right);
            if matches!(cell, Some('┃') | Some('│')) {
                saw_bar = true;
                break;
            }
        }
        assert!(
            saw_bar,
            "overflowing chapter tree should render a scrollbar"
        );
    }

    #[test]
    fn z_collapses_all_volumes_and_snaps_to_volume_header() {
        let active = two_vol_project();
        let mut screen = ProjectScreen::new();

        screen.focus_volume(&active, 2);
        press(&mut screen, key(KeyCode::Down), &active);
        assert_eq!(screen.selected_chapter(&active), Some(1));
        assert_eq!(screen.selected_volume(&active), Some(2));

        let action = press(&mut screen, key(KeyCode::Char('z')), &active);
        assert!(
            matches!(action, Action::None | Action::SetActiveVolume { vol: 2 }),
            "unexpected action: {action:?}"
        );
        assert!(
            active
                .project
                .volumes
                .iter()
                .all(|v| screen.collapsed.contains(&v.number)),
            "every volume should be collapsed"
        );
        assert_eq!(
            screen.rows(&active).len(),
            active.project.volumes.len(),
            "only volume headers remain visible"
        );
        assert_eq!(
            screen.selected_volume(&active),
            Some(2),
            "cursor snaps to the current volume header"
        );
        assert!(screen.selected_chapter(&active).is_none());
    }

    #[test]
    fn shift_z_expands_all_volumes() {
        let active = two_vol_project();
        let mut screen = ProjectScreen::new();

        press(&mut screen, key(KeyCode::Char('z')), &active);
        assert_eq!(screen.rows(&active).len(), 2);

        assert!(matches!(
            press(&mut screen, key(KeyCode::Char('Z')), &active),
            Action::None
        ));
        assert!(screen.collapsed.is_empty());
        assert_eq!(
            screen.rows(&active).len(),
            6,
            "both volumes show chapters again"
        );
    }

    #[test]
    fn usage_line_truncates_for_narrow_side_panel() {
        let theme = crate::model::ThemeId::default().build();
        let u = UsageStats {
            tokens: crate::model::TokenUsage {
                total: 164_600_000,
                ..Default::default()
            },
            tool_calls: 4709,
            cost_usd: 70.3614,
        };
        let line = usage_line("project", &u, 30, &theme);
        let rendered: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(
            col_width(&rendered) <= 30,
            "usage line should fit the panel: {rendered} ({})",
            col_width(&rendered)
        );
    }

    #[test]
    fn context_file_line_truncates_long_notes() {
        let theme = crate::model::ThemeId::default().build();
        let line = context_file_line(
            30,
            "●",
            "STYLE.md",
            "in progress · 999/999 ch",
            theme.status_working,
            &theme,
        );
        let rendered: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(
            col_width(&rendered) <= 30,
            "context row should fit the panel: {rendered} ({})",
            col_width(&rendered)
        );
    }

    /// C2: the longest status label keeps two clear columns before the
    /// timestamp. The regression was a 10-col field truncating the 12-col
    /// "needs review" label with the time glued on (`needs rev…18:53`).
    #[test]
    fn chapter_row_leaves_two_spaces_before_the_timestamp() {
        let theme = crate::model::ThemeId::default().build();
        let mut ch = chapter(7);
        ch.title = "第一章：とても長いタイトルで八十列に収まらない章".to_string();
        ch.status = ChapterStatus::NeedsReview;
        ch.last_run = Some(chrono::Utc::now());
        let time = ch
            .last_run
            .map(|t| t.format("%H:%M").to_string())
            .expect("last_run set");
        // Fixed chrome around the name: mark + space + status cell + number +
        // segs + 12-col status + 2-col gap + HH:MM.
        const FIXED: usize = 1 + 1 + 1 + 6 + 11 + 12 + 2 + 5;
        for name_w in [8usize, 20, 44] {
            let line = chapter_row(&ch, false, name_w, &theme);
            let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
            assert_eq!(
                line.width(),
                name_w + FIXED,
                "chapter row must be fixed-width (name_w {name_w}): {text:?}"
            );
            let pos = text.find(&time).expect("timestamp missing");
            assert!(
                text[..pos].ends_with("  "),
                "timestamp glued to its label (name_w {name_w}): {text:?}"
            );
            assert!(
                !text.contains('�'),
                "stray chars in chapter row (name_w {name_w}): {text:?}"
            );
        }
    }

    /// C2 repro at 80 cols: CJK + long titles across every status, all stamped
    /// with a run time — no row may fuse its status label into its time.
    #[test]
    fn chapter_rows_never_fuse_status_and_time_at_80_cols() {
        let mut active = active_project();
        let statuses = [
            ChapterStatus::Pending,
            ChapterStatus::Chunking,
            ChapterStatus::Translating,
            ChapterStatus::Reviewing,
            ChapterStatus::Appended,
            ChapterStatus::Done,
            ChapterStatus::NeedsReview,
            ChapterStatus::Failed,
            ChapterStatus::Paused,
            ChapterStatus::Partial,
        ];
        {
            let vol = active.project.volumes.first_mut().unwrap();
            vol.chapters.clear();
            for (i, status) in statuses.iter().enumerate() {
                let mut c = chapter(i as u32 + 1);
                c.title = format!("第{i:02}章とても長いタイトル〜あの夏の物語の続きと長い尾");
                c.status = *status;
                c.last_run = Some(chrono::Utc::now());
                vol.chapters.push(c);
            }
        }
        let times: Vec<String> = active
            .project
            .volumes
            .iter()
            .flat_map(|v| v.chapters.iter())
            .filter_map(|c| c.last_run.map(|t| t.format("%H:%M").to_string()))
            .collect();
        assert!(!times.is_empty(), "fixture needs stamped chapters");
        let mut screen = ProjectScreen::new();
        let acts = screen.actions(Some(&active));
        let (lines, _) = crate::ui::kit::ctx::draw_test(80, 24, |ui, area| {
            screen.render(ui, area, Some(&active), &acts);
        });
        for row in &lines {
            assert!(!row.contains('�'), "stray chars at 80 cols: {row:?}");
            for time in &times {
                if row.contains(time) {
                    assert!(
                        row.contains(&format!("  {time}")),
                        "status/time collision at 80 cols: {row:?}"
                    );
                }
            }
        }
    }

    /// C3: the STYLE.md context row reports the file's real line count, not
    /// chapter progress (which already has the dashboard gauge).
    #[test]
    fn style_context_row_shows_real_line_count() {
        let dir = std::env::temp_dir().join(format!("shoya_style_lines_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("STYLE.md"),
            "one\ntwo\nthree\nfour\nfive\nsix\nseven\n",
        )
        .unwrap();
        let active = active_project_in(dir);
        let mut screen = ProjectScreen::new();
        let acts = screen.actions(Some(&active));
        let (lines, _) = crate::ui::kit::ctx::draw_test(120, 30, |ui, area| {
            screen.render(ui, area, Some(&active), &acts);
        });
        let row = lines
            .iter()
            .find(|l| l.contains("STYLE.md"))
            .expect("STYLE.md context row");
        assert!(
            row.contains("7 lines"),
            "STYLE.md row must show its line count: {row:?}"
        );
        assert!(
            !row.contains(" ch"),
            "STYLE.md row must not show chapter progress: {row:?}"
        );
    }

    /// C3: the volume-images hint is the detail panel's footer in both
    /// branches — same wording, pinned to the last inner row — and the empty
    /// branch still reports project/chapter stats.
    #[test]
    fn detail_panel_anchors_images_hint_at_bottom_in_both_branches() {
        for collapsed in [false, true] {
            let active = active_project();
            let mut screen = ProjectScreen::new();
            if collapsed {
                screen.collapsed.insert(1);
            } else {
                // Cursor starts on the volume header; step onto chapter 2 so
                // this iteration exercises the chapter branch.
                screen.tree.select(Some(2));
            }
            let acts = screen.actions(Some(&active));
            let (lines, _) = crate::ui::kit::ctx::draw_test(120, 30, |ui, area| {
                screen.render(ui, area, Some(&active), &acts);
            });
            let title_y = lines
                .iter()
                .position(|l| l.contains("Selected"))
                .expect("detail panel title");
            // Side column height = frame minus the 2-row dashboard + toolbar.
            let (_, detail_h) = screen.side_layout_heights(&active, 30 - 3);
            let last_inner = title_y + detail_h as usize - 2;
            assert!(
                lines[last_inner].contains("M update volume images"),
                "M hint not anchored at bottom (collapsed={collapsed}): {:?}",
                lines[title_y..title_y + detail_h as usize].join("\n")
            );
            if collapsed {
                let body = lines[title_y..title_y + detail_h as usize].join("\n");
                assert!(
                    body.contains("0/2 done"),
                    "empty detail should report chapter stats: {body:?}"
                );
                assert!(
                    body.contains("1 vol"),
                    "empty detail should report volume stats: {body:?}"
                );
            } else {
                assert!(
                    lines[title_y..title_y + detail_h as usize]
                        .join("\n")
                        .contains("t queue"),
                    "chapter detail should keep its t hint (collapsed={collapsed})"
                );
            }
        }
    }

    /// C3 audit at 80 cols: the Context / Selected titles and the M hint draw
    /// on their own rows with no stray or replacement characters.
    #[test]
    fn side_panels_render_cleanly_at_80_cols() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let theme = crate::model::ThemeId::default().build();
        for selected in [None, Some(2)] {
            let active = active_project();
            let mut screen = ProjectScreen::new();
            if let Some(idx) = selected {
                screen.tree.select(Some(idx));
            }
            let mut term = Terminal::new(TestBackend::new(80, 27)).unwrap();
            term.draw(|f| {
                let area = f.area();
                let top = Rect { height: 7, ..area };
                let bottom = Rect {
                    y: area.y + 7,
                    height: area.height - 7,
                    ..area
                };
                screen.render_context(f, top, &active, &theme);
                screen.render_detail(f, bottom, &active, &theme);
            })
            .unwrap();
            let buf = term.backend().buffer().clone();
            let rendered: Vec<String> = (0u16..27)
                .map(|y| {
                    (0u16..80)
                        .map(|x| buf[(x, y)].symbol().to_string())
                        .collect()
                })
                .collect();
            let text = rendered.join("\n");
            assert!(
                text.contains("Context"),
                "Context title missing (selected={selected:?}):\n{text}"
            );
            assert!(
                text.contains("Selected"),
                "Selected title missing (selected={selected:?}):\n{text}"
            );
            assert!(
                text.contains("M update volume images"),
                "M hint missing (selected={selected:?}):\n{text}"
            );
            assert!(
                !text.contains('�'),
                "stray chars in side panels (selected={selected:?}):\n{text}"
            );
        }
    }

    #[test]
    fn side_layout_gives_detail_a_comfortable_minimum() {
        let active = active_project();
        let mut screen = ProjectScreen::new();
        press(&mut screen, key(KeyCode::Down), &active);
        let (_, detail_h) = screen.side_layout_heights(&active, 40);
        assert!(
            detail_h >= 22,
            "selected chapter detail should not feel cramped: {detail_h}"
        );
    }

    #[test]
    fn focus_volume_moves_cursor_to_the_volume_header() {
        let active = two_vol_project();
        let mut screen = ProjectScreen::new();
        screen.focus_volume(&active, 2);
        // The selected row must now be the Vol.02 header.
        assert_eq!(screen.selected_volume(&active), Some(2));
        assert!(
            screen.selected_chapter(&active).is_none(),
            "cursor sits on the header, not a chapter"
        );
    }
}

#[cfg(test)]
mod mark_tests {
    use super::*;

    #[test]
    fn marking_is_a_toggle_and_the_count_follows_it() {
        let mut p = ProjectScreen::default();
        assert_eq!(p.marked_count(), 0);
        assert!(!p.is_marked(1, 3));

        p.toggle_mark(1, 3);
        assert!(p.is_marked(1, 3));
        assert_eq!(p.marked_count(), 1);

        // Marks span volumes, which is what batch delete needs.
        p.toggle_mark(2, 7);
        assert_eq!(p.marked_count(), 2);
        assert!(p.is_marked(2, 7));

        p.toggle_mark(1, 3);
        assert!(!p.is_marked(1, 3));
        assert_eq!(p.marked_count(), 1);

        p.clear_marks();
        assert_eq!(p.marked_count(), 0);
    }
}
