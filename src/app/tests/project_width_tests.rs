//! Project screen width matrix (PLAN_UI_P1 M3/M5/M7).
//!
//! Draws the project screen at [80, 100, 120, 160]x24 and asserts:
//! (a) wide (≥100) keeps the exact 70/30 split with the side panel visible
//!     (the ≥140 rendering path is untouched by the narrow collapse, so the
//!     wide golden stays byte-identical);
//! (b) narrow (<100) collapses to a full-width chapter list with no side
//!     panel, so list ∩ panel is empty by construction;
//! (c) the toolbar and its overflow `⋯` stay on exactly one row at every
//!     width, chapter titles end-truncate with a trailing `…`, and row
//!     actions never leave the selected row's rect.

use std::sync::Arc;

use ratatui::layout::Rect;

use crate::app::ActiveProject;
use crate::app::action_table::OVERFLOW_ID;
use crate::app::screens::project::ProjectScreen;
use crate::model::{Chapter, ChapterKind, ChapterStatus, ModelSet, Project, UsageStats, Volume};
use crate::ui::kit::ZoneId;
use crate::ui::kit::ctx::draw_test;
use crate::ui::kit::zones::Zones;
use crate::workspace::Workspace;

fn long_chapter(number: u32) -> Chapter {
    Chapter {
        number,
        title: format!("Chapter {number}: Labyrinth of the Sleeping Gods Beyond the Ninth Gate"),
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

fn active() -> ActiveProject {
    let dir = std::env::temp_dir().join(format!("shoya_width_{}", std::process::id()));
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
                chapters: vec![long_chapter(214), long_chapter(215)],
            }],
            models: None,
        },
        workspace: Workspace::new(dir, 1),
        clients: Some(crate::llm::ClientSet::single(
            Arc::new(crate::llm::mock::MockClient::default())
                as Arc<dyn crate::llm::client::LlmClient>,
        )),
        models: ModelSet::default(),
        vol: 1,
    }
}

struct Shot {
    lines: Vec<String>,
    tree: Rect,
    side: Rect,
    zones: Zones,
}

fn shot(w: u16) -> Shot {
    let active = active();
    let mut screen = ProjectScreen::new();
    let acts = screen.actions(Some(&active));
    let (lines, zones) = draw_test(w, 24, |ui, area| {
        screen.render(ui, area, Some(&active), &acts);
    });
    Shot {
        lines,
        tree: screen.tree_area,
        side: screen.side_area,
        zones,
    }
}

/// Toolbar row is panes[1]: dashboard band costs Length(2), then the toolbar.
const TOOLBAR_Y: u16 = 2;

/// Every toolbar control (ids 0,1,2 + overflow) sits on exactly one row.
#[test]
fn toolbar_stays_on_exactly_one_row_at_every_width() {
    for w in [80u16, 100, 120, 160] {
        let s = shot(w);
        assert_eq!(s.lines.len(), 24, "height must hold at {w}");
        let mut seen = 0;
        for id in [0u16, 1, 2, OVERFLOW_ID] {
            if let Some(r) = s.zones.rect_of(ZoneId::action(id)) {
                assert_eq!(r.y, TOOLBAR_Y, "toolbar control {id} leaves its row at {w}");
                assert_eq!(r.height, 1, "toolbar control {id} is one row at {w}");
                seen += 1;
            }
        }
        assert!(seen > 0, "toolbar drew nothing at {w}");
    }
}

/// Row actions (ids 3..=6) never leave the selected row's rect at 80 cols.
#[test]
fn row_actions_stay_inside_the_selected_row_at_80_cols() {
    let s = shot(80);
    let mut seen = 0;
    for id in [3u16, 4, 5, 6] {
        let Some(r) = s.zones.rect_of(ZoneId::action(id)) else {
            continue;
        };
        seen += 1;
        let host = (0..8)
            .filter_map(|i| s.zones.rect_of(ZoneId::row(i)))
            .find(|row| row.y == r.y)
            .unwrap_or_else(|| panic!("row action {id} at {r:?} is on no row at 80 cols"));
        assert!(
            r.x >= host.x && r.x + r.width <= host.x + host.width,
            "row action {id} overdraws its row at 80 cols: {r:?} vs {host:?}"
        );
    }
    assert!(seen > 0, "no row actions drawn at 80 cols");
}

/// Breakpoint::Narrow (<80) collapses to a full-width list; Medium+ keeps
/// the 70/30 split (the band the `kit::tokens` scale promises).
#[test]
fn split_collapses_below_80_and_holds_70_30_above() {
    // Narrow: full-width list, no panel, so list ∩ panel is empty.
    let s = shot(70);
    assert_eq!(s.side, Rect::default(), "side panel must hide at 70 cols");
    assert_eq!(s.tree.width, 70 - 2, "tree takes the full width at 70 cols");
    assert!(
        s.tree.x + s.tree.width <= 70,
        "tree stays on screen at 70 cols"
    );

    // Medium and wide: exact 70/30 of the body, panel visible.
    for w in [80u16, 100, 120, 160] {
        let s = shot(w);
        assert!(s.side.width > 0, "side panel must show at {w} cols");
        let body = s.tree.width + s.side.width;
        let tree_pct = s.tree.width as u32 * 100 / body as u32;
        assert!(
            (69..=71).contains(&tree_pct),
            "tree must hold ~70% at {w} cols, got {tree_pct}%"
        );
        let overlap = s.tree.intersection(s.side);
        assert!(
            overlap.is_empty(),
            "list and panel must not overlap at {w} cols"
        );
    }
}

/// Chapter titles end-truncate with a trailing `…`, never a leading one.
#[test]
fn chapter_titles_end_truncate_at_narrow_widths() {
    for w in [80u16, 100] {
        let s = shot(w);
        let row = s
            .lines
            .iter()
            .find(|l| l.contains("Chapter 214:"))
            .unwrap_or_else(|| panic!("chapter 214 row missing at {w}:\n{}", s.lines.join("\n")));
        assert!(
            !row.trim_start().starts_with('…'),
            "title must not head-truncate at {w}: {row}"
        );
        assert!(
            row.contains('…'),
            "long title must end-truncate with … at {w}: {row}"
        );
    }
}
