//! Refine screen unit tests (moved verbatim from `refine.rs`; behavior unchanged).

use super::popup::popup_window_start;
use super::scope::CHILD_TRANSCRIPT_CAP;
use super::session_ui::RefinePending;
use super::transcript::wrapped_line_count;
use super::*;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::Line;
use crate::app::Action;
use crate::app::refine_blocks::{self as blocks, ToolStatus};
use crate::model::{AppEvent, PlanStep, PlanStepStatus, Project, RefineQuestion, RefineSubagentStatus};
use crate::ui::mouse::{MouseGesture, MouseInput};
use crate::workspace::refine_session::SessionMeta;

/// Press a key the way `App` does: resolve the table first, then dispatch
/// from it. The screen no longer builds its own.
fn press(s: &mut RefineScreen, k: KeyEvent, project: Option<&Project>) -> Action {
    let acts = s.actions(project);
    s.handle_key(k, project, &acts)
}

#[test]
fn parse_scope_extracts_chapters_and_resources() {
    let scope = parse_scope("fix @v1/c3 and update @glossary please");
    assert_eq!(
        scope,
        vec![
            MentionTarget::Chapter { vol: 1, ch: 3 },
            MentionTarget::Glossary
        ]
    );
}

#[test]
fn parse_scope_handles_volume_and_trailing_punctuation() {
    let scope = parse_scope("redo @v2, then check @recap.");
    assert_eq!(
        scope,
        vec![MentionTarget::Volume { vol: 2 }, MentionTarget::Recap]
    );
}

#[test]
fn parse_scope_dedups_and_ignores_plain_words() {
    let scope = parse_scope("@v1 @v1 hello world @style");
    assert_eq!(
        scope,
        vec![MentionTarget::Volume { vol: 1 }, MentionTarget::Style]
    );
}

#[test]
fn parse_mention_rejects_garbage() {
    assert_eq!(parse_mention("vabc"), None);
    assert_eq!(parse_mention("nonsense"), None);
    assert_eq!(parse_mention("v3/c"), None);
}

#[test]
fn slash_popup_filters_by_prefix() {
    let mut s = RefineScreen::new();
    s.input = "/cl".to_string();
    s.cursor = s.input.len();
    s.refresh_popup(None);
    match &s.popup {
        Popup::Slash { items, .. } => {
            assert_eq!(items.len(), 1);
            assert_eq!(SLASH_COMMANDS[items[0]].0, "/clear");
        }
        _ => panic!("expected a slash popup"),
    }
}

#[test]
fn popup_window_follows_selection_past_first_page() {
    assert_eq!(popup_window_start(17, 0, 6), 0);
    assert_eq!(popup_window_start(17, 5, 6), 0);
    assert_eq!(popup_window_start(17, 6, 6), 1);
    assert_eq!(popup_window_start(17, 16, 6), 11);
}

#[test]
fn fix_review_needed_slash_submits_triage_prompt_with_scope() {
    for cmd in ["/fix-review-needed", "/fix-needed-reviews"] {
        let mut s = RefineScreen::new();

        let action = s.run_slash(&format!("{cmd} @v5/c3"));

        match action {
            Action::RefineSubmit { text } => {
                assert!(text.contains("Investigate and fix `honya:review-needed` chunks"));
                assert!(text.contains("dialogue/POV/pronoun/register"));
                assert!(text.contains("`自分` inside dialogue"));
                assert!(text.contains("Treat the reviewer reason as a clue"));
                assert!(text.contains("Scope hint: @v5/c3"));
            }
            other => panic!("expected RefineSubmit for {cmd}, got {other:?}"),
        }
    }
}

#[test]
fn mention_popup_opens_for_at_token() {
    let mut s = RefineScreen::new();
    s.input = "fix @gl".to_string();
    s.cursor = s.input.len();
    s.refresh_popup(None);
    match &s.popup {
        Popup::Mention { items, .. } => {
            assert!(items.iter().any(|c| c.insert == "@glossary"));
        }
        _ => panic!("expected a mention popup"),
    }
}

#[test]
fn display_blocks_reconstructs_from_messages() {
    use crate::llm::{FunctionCall, Message, Role, ToolCall};
    let messages = vec![
        Message::user("fix the prose\n\n(In scope: volume 1 chapter 1. Active volume: 1.)"),
        Message::user(
            "also update tone\n\n[Mid-run steering: hidden note]\n\n[Approval mode: auto]",
        ),
        Message {
            role: Role::Assistant,
            content: None,
            tool_calls: Some(vec![ToolCall {
                id: "c1".to_string(),
                kind: "function".to_string(),
                function: FunctionCall {
                    name: "edit_chapter".to_string(),
                    arguments: "{}".to_string(),
                },
            }]),
            tool_call_id: None,
            name: None,
        },
        Message::tool_result("c1", "{\"ok\":true}"),
        Message::assistant("done — tightened the phrasing"),
    ];
    let out = display_blocks(&messages, COMPACT_SUMMARY_PREFIX);
    assert_eq!(out.len(), 4);
    assert_eq!(out[0].role(), TurnRole::User);
    assert_eq!(out[0].body, "fix the prose"); // scope hint stripped
    assert_eq!(out[1].role(), TurnRole::User);
    assert_eq!(out[1].body, "also update tone"); // steering metadata stripped
    assert_eq!(out[2].role(), TurnRole::Tool);
    assert_eq!(out[2].tool_name(), Some("edit_chapter"));
    assert_eq!(out[3].role(), TurnRole::Assistant);

    // Ids are unique, or a cached render could be handed to another block.
    let mut ids: Vec<_> = out.iter().map(|b| b.id).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), out.len());
}

#[test]
fn in_flight_reflects_running_turn_state() {
    let mut s = RefineScreen::new();
    assert!(!s.is_in_flight());
    s.begin_turn();
    assert!(s.is_in_flight());
    s.on_app_event(&AppEvent::RefineMessageDone);
    assert!(!s.is_in_flight());
}

#[test]
fn display_blocks_shows_compacted_history_as_a_notice() {
    let messages = vec![crate::llm::Message::user(format!(
        "{COMPACT_SUMMARY_PREFIX}\nUser: earlier request"
    ))];
    let turns = display_blocks(&messages, COMPACT_SUMMARY_PREFIX);
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].role(), TurnRole::Tool);
    assert!(turns[0].body.contains("context summarized"));
}

#[test]
fn picker_navigates_and_selects() {
    let mut s = RefineScreen::new();
    let sessions = vec![
        SessionMeta {
            id: "a".to_string(),
            title: "first".to_string(),
            updated: chrono::Utc::now(),
            message_count: 2,
        },
        SessionMeta {
            id: "b".to_string(),
            title: "second".to_string(),
            updated: chrono::Utc::now(),
            message_count: 1,
        },
    ];
    s.open_picker(sessions, "a".to_string());
    assert!(s.picker_open() && s.is_capturing());
    let action = press(
        &mut s,
        ratatui::crossterm::event::KeyEvent::new(
            KeyCode::Down,
            ratatui::crossterm::event::KeyModifiers::empty(),
        ),
        None,
    );
    assert!(matches!(action, Action::None));
    let action = press(
        &mut s,
        ratatui::crossterm::event::KeyEvent::new(
            KeyCode::Enter,
            ratatui::crossterm::event::KeyModifiers::empty(),
        ),
        None,
    );
    match action {
        Action::RefineSwitchSession { id } => assert_eq!(id, "b"),
        other => panic!("expected switch to b, got {other:?}"),
    }
    assert!(!s.picker_open());
}

/// The mouse drives the session picker: the wheel walks the list, a click
/// selects, a second click on the selection opens it, and a right-click (or a
/// click off the modal) closes the picker.
#[test]
fn picker_mouse_selects_opens_and_dismisses() {
    use crate::ui::mouse::{MouseGesture, MouseInput};

    let sessions = vec![
        SessionMeta {
            id: "a".to_string(),
            title: "first".to_string(),
            updated: chrono::Utc::now(),
            message_count: 2,
        },
        SessionMeta {
            id: "b".to_string(),
            title: "second".to_string(),
            updated: chrono::Utc::now(),
            message_count: 1,
        },
    ];
    let mut s = RefineScreen::new();
    s.open_picker(sessions.clone(), "a".to_string());
    // Geometry normally set on render.
    s.picker_area = Rect {
        x: 10,
        y: 5,
        width: 40,
        height: 4,
    };
    s.picker_start = 0;

    let click = |col, row| MouseInput {
        gesture: MouseGesture::Click { double: false },
        col,
        row,
    };

    // Wheel walks the selection.
    s.handle_mouse(
        MouseInput {
            gesture: MouseGesture::ScrollDown,
            col: 0,
            row: 0,
        },
        None,
    );
    assert_eq!(s.picker, Some(1));

    // Click row 0 selects it; a second click opens that session.
    assert!(matches!(s.handle_mouse(click(12, 5), None), Action::None));
    assert_eq!(s.picker, Some(0));
    match s.handle_mouse(click(12, 5), None) {
        Action::RefineSwitchSession { id } => assert_eq!(id, "a"),
        other => panic!("expected switch to a, got {other:?}"),
    }
    assert!(!s.picker_open());

    // Right-click closes without switching.
    s.open_picker(sessions, "a".to_string());
    s.handle_mouse(
        MouseInput {
            gesture: MouseGesture::RightClick,
            col: 0,
            row: 0,
        },
        None,
    );
    assert!(!s.picker_open());
}

#[test]
fn reasoning_streams_then_folds_itself_when_the_answer_starts() {
    let mut s = RefineScreen::new();
    s.on_app_event(&AppEvent::RefineReasoning {
        delta: "weighing the options\nthen deciding".to_string(),
    });
    assert_eq!(s.blocks.len(), 1);
    assert_eq!(s.blocks[0].role(), TurnRole::Reasoning);
    assert!(s.blocks[0].streaming, "reasoning streams live");
    assert!(s.blocks[0].open, "and is open while it does");
    assert!(s.visible_text(80).contains("weighing the options"));

    s.on_app_event(&AppEvent::RefineDelta {
        delta: "Here is the fix.".to_string(),
    });
    assert!(
        !s.blocks[0].streaming,
        "reasoning stops when the answer starts"
    );
    assert!(!s.blocks[0].open, "and folds itself away");
    assert_eq!(s.blocks[1].role(), TurnRole::Assistant);

    let shown = s.visible_text(80);
    assert!(shown.contains("thinking —"), "{shown}");
    assert!(!shown.contains("weighing the options"), "{shown}");

    // ...and only that block reopens, which is the whole point.
    s.selected = Some(0);
    s.fold_selected(true);
    let shown = s.visible_text(80);
    assert!(shown.contains("weighing the options"), "{shown}");
}

#[test]
fn only_the_selected_block_folds() {
    let mut s = RefineScreen::new();
    for n in 0..3 {
        s.on_app_event(&tool_invoked(&format!("c{n}"), "read_chapter", "ch1"));
    }
    assert!(s.blocks.iter().all(|b| !b.open));

    s.selected = Some(1);
    s.fold_selected(true);
    assert!(!s.blocks[0].open);
    assert!(s.blocks[1].open, "the selected one opened");
    assert!(!s.blocks[2].open, "and only that one");

    // ⌃R is the deliberate all-at-once, and it is a separate gesture.
    s.fold_all();
    assert!(s.blocks.iter().all(|b| b.open));
    s.fold_all();
    assert!(s.blocks.iter().all(|b| !b.open));
}

/// Shaped like the real event: the collapsed summary the agent sends is
/// the flattened arguments, which is what a reload derives it from too.
fn tool_invoked(id: &str, tool: &str, summary: &str) -> AppEvent {
    let args = format!("{{\"note\":\"{summary}\"}}");
    AppEvent::RefineToolInvoked {
        id: id.to_string(),
        tool: tool.to_string(),
        summary: args.clone(),
        args,
    }
}

#[test]
fn expanded_reasoning_renders_bold_without_comment_dividers() {
    let mut s = RefineScreen::new();
    s.on_app_event(&AppEvent::RefineReasoning {
        delta: "**Inferring character names and traits** <!-- -->**Confirming character presence and POV** <!-- -->".to_string(),
    });

    let theme = crate::model::ThemeId::default().build();
    s.rebuild_renders(100, &theme);
    let lines: Vec<_> = s.renders.iter().flat_map(|r| r.lines.clone()).collect();
    let visible = lines
        .iter()
        .flat_map(|line| &line.spans)
        .map(|span| span.content.as_ref())
        .collect::<String>();
    assert!(!visible.contains("<!--"));
    for expected in [
        "Inferring character names and traits",
        "Confirming character presence and POV",
    ] {
        let span = lines
            .iter()
            .flat_map(|line| &line.spans)
            .find(|span| span.content == expected)
            .expect("bold reasoning span");
        assert!(span.style.add_modifier.contains(Modifier::BOLD));
    }
}

#[test]
fn a_tool_call_shows_its_name_always_and_its_detail_on_request() {
    let mut s = RefineScreen::new();
    for (n, (tool, summary)) in [
        ("read_chapter", "ch1"),
        ("grep_chapter", "ดาบ"),
        ("edit_chapter", "ch1: 1 edit(s)"),
    ]
    .into_iter()
    .enumerate()
    {
        s.on_app_event(&tool_invoked(&format!("c{n}"), tool, summary));
    }
    // What ran is never hidden — it used to coalesce into "3 actions".
    let shown = s.visible_text(80);
    for tool in ["read_chapter", "grep_chapter", "edit_chapter"] {
        assert!(shown.contains(tool), "{tool} missing from: {shown}");
    }
    assert!(
        !shown.contains("→"),
        "the result is hidden when folded: {shown}"
    );

    s.on_app_event(&AppEvent::RefineToolReturned {
        id: "c1".to_string(),
        ok: true,
        detail: "9 matches in v1/c3".to_string(),
    });
    s.selected = Some(1);
    s.fold_selected(true);
    let shown = s.visible_text(80);
    assert!(shown.contains("9 matches"), "{shown}");
}

#[test]
fn a_failed_tool_call_is_marked_without_being_opened() {
    let mut s = RefineScreen::new();
    s.on_app_event(&tool_invoked("c1", "edit_chapter", "ch1"));
    s.on_app_event(&AppEvent::RefineToolReturned {
        id: "c1".to_string(),
        ok: false,
        detail: "old text not found".to_string(),
    });
    assert!(!s.blocks[0].open);
    assert!(matches!(
        s.blocks[0].kind,
        blocks::BlockKind::Tool {
            status: ToolStatus::Failed,
            ..
        }
    ));
}

#[test]
fn every_visible_block_registers_a_zone_and_a_click_lands_on_it() {
    let mut s = RefineScreen::new();
    s.on_app_event(&AppEvent::RefineDelta {
        delta: "here is what I found".to_string(),
    });
    s.on_app_event(&AppEvent::RefineMessageDone);
    for n in 0..3 {
        s.on_app_event(&tool_invoked(&format!("c{n}"), "read_chapter", "ch1"));
    }

    let acts = s.acts(true);
    let (_, zones) =
        crate::ui::kit::ctx::draw_test(100, 40, |ui, area| s.render(ui, area, true, &acts));

    for i in 0..s.blocks.len() {
        let id = crate::ui::kit::ZoneId::new(crate::ui::kit::ZoneKind::Row, i as u32);
        let rect = zones
            .rect_of(id)
            .unwrap_or_else(|| panic!("block {i} drew but registered no zone"));
        let (col, row) = (rect.x + 1, rect.y);
        s.handle_mouse(
            MouseInput {
                gesture: MouseGesture::Click { double: false },
                col,
                row,
            },
            zones.at(col, row),
        );
        assert_eq!(
            s.selected,
            Some(i),
            "clicking block {i} selected something else"
        );
    }
}

#[test]
fn a_click_on_a_folded_block_also_opens_it() {
    let mut s = RefineScreen::new();
    s.on_app_event(&tool_invoked("c0", "grep_chapter", "先輩"));
    let acts = s.acts(true);
    let (_, zones) =
        crate::ui::kit::ctx::draw_test(100, 20, |ui, area| s.render(ui, area, true, &acts));
    let rect = zones
        .rect_of(crate::ui::kit::ZoneId::new(
            crate::ui::kit::ZoneKind::Row,
            0,
        ))
        .expect("the tool block registered a zone");
    let (col, row) = (rect.x + 1, rect.y);
    s.handle_mouse(
        MouseInput {
            gesture: MouseGesture::Click { double: false },
            col,
            row,
        },
        zones.at(col, row),
    );
    assert!(s.blocks[0].open);
}

#[test]
fn shift_arrow_jumps_between_your_own_turns() {
    let mut s = RefineScreen::new();
    for n in 0..3 {
        let id = s.block_id();
        s.push_block(blocks::Block::user(id, format!("ask {n}")));
        s.on_app_event(&tool_invoked(&format!("c{n}"), "read_chapter", "ch1"));
        s.on_app_event(&AppEvent::RefineDelta {
            delta: format!("answer {n}"),
        });
        s.on_app_event(&AppEvent::RefineMessageDone);
    }
    let mine: Vec<usize> = s
        .blocks
        .iter()
        .enumerate()
        .filter(|(_, b)| b.role() == TurnRole::User)
        .map(|(i, _)| i)
        .collect();
    assert_eq!(mine.len(), 3);

    // From the bottom, back up through the three things you said.
    s.selected = None;
    press(&mut s, shift(KeyCode::Up), None);
    assert_eq!(s.selected, Some(mine[2]));
    press(&mut s, shift(KeyCode::Up), None);
    assert_eq!(s.selected, Some(mine[1]));
    press(&mut s, shift(KeyCode::Down), None);
    assert_eq!(s.selected, Some(mine[2]));
    // ...and it stops rather than wrapping round.
    press(&mut s, shift(KeyCode::Down), None);
    assert_eq!(s.selected, Some(mine[2]));
}

fn shift(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::SHIFT)
}

#[test]
fn a_streamed_delta_rerenders_only_the_tail_block() {
    let theme = crate::model::ThemeId::default().build();
    let mut s = RefineScreen::new();
    for n in 0..4 {
        s.on_app_event(&tool_invoked(&format!("c{n}"), "read_chapter", "ch1"));
    }
    s.on_app_event(&AppEvent::RefineDelta {
        delta: "partial".to_string(),
    });
    s.rebuild_renders(80, &theme);
    let before: Vec<_> = s.renders.iter().map(|r| r.key).collect();

    s.on_app_event(&AppEvent::RefineDelta {
        delta: " more".to_string(),
    });
    s.rebuild_renders(80, &theme);
    let after: Vec<_> = s.renders.iter().map(|r| r.key).collect();

    assert_eq!(
        before[..before.len() - 1],
        after[..after.len() - 1],
        "a delta must not invalidate the messages above it"
    );
    assert_ne!(before.last(), after.last(), "the tail did change");
}

#[test]
fn a_reloaded_session_shows_what_the_live_one_did() {
    use crate::llm::{FunctionCall, Message, Role, ToolCall};
    let mut live = RefineScreen::new();
    let id = live.block_id();
    live.push_block(blocks::Block::user(id, "fix chapter 3".to_string()));
    live.on_app_event(&tool_invoked("c1", "read_chapter", "v1/c3"));
    live.on_app_event(&AppEvent::RefineToolReturned {
        id: "c1".to_string(),
        ok: true,
        detail: "read 40 lines".to_string(),
    });
    live.on_app_event(&AppEvent::RefineDelta {
        delta: "tightened it".to_string(),
    });
    live.on_app_event(&AppEvent::RefineMessageDone);

    let messages = vec![
        Message::user("fix chapter 3"),
        Message {
            role: Role::Assistant,
            content: None,
            tool_calls: Some(vec![ToolCall {
                id: "c1".to_string(),
                kind: "function".to_string(),
                function: FunctionCall {
                    name: "read_chapter".to_string(),
                    arguments: r#"{"note":"v1/c3"}"#.to_string(),
                },
            }]),
            tool_call_id: None,
            name: None,
        },
        Message::tool_result("c1", r#"{"ok":true,"message":"read 40 lines"}"#),
        Message::assistant("tightened it"),
    ];
    let mut reloaded = RefineScreen::new();
    reloaded.load_blocks(
        display_blocks(&messages, COMPACT_SUMMARY_PREFIX),
        String::new(),
    );

    let roles = |s: &RefineScreen| s.blocks.iter().map(|b| b.role()).collect::<Vec<_>>();
    assert_eq!(roles(&live), roles(&reloaded));
    assert_eq!(
        live.blocks
            .iter()
            .map(|b| b.body.clone())
            .collect::<Vec<_>>(),
        reloaded
            .blocks
            .iter()
            .map(|b| b.body.clone())
            .collect::<Vec<_>>()
    );
}

fn with_runs() -> RefineScreen {
    let mut s = RefineScreen::new();
    for (n, (title, status)) in [
        ("sweep ch12", RefineSubagentStatus::Running),
        ("glossary pass", RefineSubagentStatus::Succeeded),
        ("synopsis", RefineSubagentStatus::Running),
    ]
    .into_iter()
    .enumerate()
    {
        let id = format!("call_{n}");
        s.on_app_event(&AppEvent::RefineSubagentStarted {
            id: id.clone(),
            depth: 0,
            title: title.to_string(),
            role: "explore".to_string(),
            model: "openrouter/gemini".to_string(),
            background: true,
        });
        if status != RefineSubagentStatus::Running {
            s.on_app_event(&AppEvent::RefineSubagentFinished {
                id,
                status,
                summary: "done".to_string(),
            });
        }
    }
    s
}

#[test]
fn the_tasks_pane_owns_the_keyboard_while_it_is_up() {
    let mut s = with_runs();
    assert!(!s.owns_keyboard());
    s.toggle_tasks();
    assert!(s.owns_keyboard());
    // ...so its single letters are not the screen's globals.
    assert!(s.is_capturing());

    // Newest first, so the selection starts on the most recent run.
    assert_eq!(s.task_rows(), vec![2, 1, 0]);
    press(&mut s, key(KeyCode::Down), None);
    assert_eq!(s.tasks, Some(1));
    press(&mut s, typed('j'), None);
    assert_eq!(s.tasks, Some(2));
    press(&mut s, typed('j'), None);
    assert_eq!(s.tasks, Some(2), "the list stops rather than wrapping");

    press(&mut s, key(KeyCode::Esc), None);
    assert!(s.tasks.is_none());
    assert!(!s.owns_keyboard());
}

#[test]
fn hiding_completed_runs_leaves_the_running_ones() {
    let mut s = with_runs();
    s.toggle_tasks();
    press(&mut s, typed('h'), None);
    assert!(s.tasks_hide_done);
    assert_eq!(s.task_rows(), vec![2, 0], "only the running two");
    assert_eq!(s.tasks, Some(0), "and the selection is valid again");
    press(&mut s, typed('h'), None);
    assert_eq!(s.task_rows(), vec![2, 1, 0]);
}

#[test]
fn stopping_from_the_tasks_pane_targets_that_one_run() {
    let mut s = with_runs();
    s.toggle_tasks();
    // Row 0 is `call_2`, which is running.
    match press(&mut s, typed('x'), None) {
        Action::RefineCancelSubagent { id } => assert_eq!(id, "call_2"),
        other => panic!("expected a cancel, got {other:?}"),
    }
    // Row 1 is `call_1`, which already finished — nothing to stop.
    s.tasks = Some(1);
    assert!(matches!(press(&mut s, typed('x'), None), Action::None));
}

#[test]
fn enter_on_a_subagent_block_opens_its_transcript() {
    let mut s = with_runs();
    s.on_app_event(&AppEvent::RefineSubagentTurn {
        id: "call_0".to_string(),
        text: "· read_chapter {\"ch\":12}".to_string(),
    });
    let i = s
        .blocks
        .iter()
        .position(|b| b.subagent_id() == Some("call_0"))
        .expect("a sub-agent gets a block in the conversation");

    s.focused = false;
    s.selected = Some(i);
    press(&mut s, key(KeyCode::Enter), None);
    assert_eq!(s.child.as_deref(), Some("call_0"));
    assert!(s.child_transcript("call_0").contains("read_chapter"));
    assert!(s.owns_keyboard());

    // Read-only, and ⌃C stops that child rather than the turn.
    match press(
        &mut s,
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
        None,
    ) {
        Action::RefineCancelSubagent { id } => assert_eq!(id, "call_0"),
        other => panic!("expected a cancel, got {other:?}"),
    }
    press(&mut s, typed('q'), None);
    assert!(s.child.is_none());
}

#[test]
fn a_child_transcript_is_capped_and_says_it_was() {
    let mut s = with_runs();
    for n in 0..(CHILD_TRANSCRIPT_CAP + 50) {
        s.on_app_event(&AppEvent::RefineSubagentTurn {
            id: "call_0".to_string(),
            text: format!("line {n}"),
        });
    }
    let kept = s.child_transcript("call_0");
    assert!(kept.lines().count() <= CHILD_TRANSCRIPT_CAP + 1);
    assert!(kept.contains("earlier line(s) dropped"), "{}", &kept[..80]);
    assert!(
        kept.contains(&format!("line {}", CHILD_TRANSCRIPT_CAP + 49)),
        "the newest line is the one worth keeping"
    );
}

#[test]
fn compaction_event_adds_a_visible_notice() {
    let mut s = RefineScreen::new();
    s.on_app_event(&AppEvent::RefineContextCompacted {
        dropped_messages: 4,
        token_estimate: 120_000,
        context_max: 128_000,
    });
    assert_eq!(s.blocks.len(), 1);
    assert_eq!(s.blocks[0].role(), TurnRole::Tool);
    let shown = s.visible_text(80);
    assert!(shown.contains("context summarized"), "{shown}");
    assert!(shown.contains("4 old message"), "{shown}");
}

#[test]
fn subagent_events_populate_panel_state_and_clear() {
    let mut s = RefineScreen::new();

    s.on_app_event(&started("call_1", "audit volume 2"));

    assert_eq!(s.subagents.len(), 1);
    assert_eq!(s.subagents[0].depth, 1);
    assert_eq!(s.subagents[0].title, "audit volume 2");
    assert_eq!(s.subagents[0].role, "explore");
    assert_eq!(s.subagents[0].status, RefineSubagentStatus::Running);
    assert_eq!(s.subagents[0].activity, "starting");

    s.on_app_event(&AppEvent::RefineSubagentActivity {
        id: "call_1".to_string(),
        activity: "reading chapter · {\"ch\":2}".to_string(),
    });

    assert_eq!(s.subagents[0].title, "audit volume 2");
    assert_eq!(s.subagents[0].status, RefineSubagentStatus::Running);
    assert!(s.subagents[0].activity.contains("reading chapter"));

    s.on_app_event(&AppEvent::RefineSubagentFinished {
        id: "call_1".to_string(),
        status: RefineSubagentStatus::Succeeded,
        summary: "sub-agent finished (3 tool call(s))".to_string(),
    });

    assert_eq!(s.subagents.len(), 1);
    assert_eq!(s.subagents[0].title, "audit volume 2");
    assert_eq!(s.subagents[0].status, RefineSubagentStatus::Succeeded);
    assert!(s.subagents[0].summary.contains("3 tool"));
    assert!(s.subagents[0].activity.is_empty());
    // The elapsed time stops at the end rather than ticking forever.
    let settled = s.subagents[0].elapsed();
    assert_eq!(settled, s.subagents[0].elapsed());

    s.clear();
    assert!(s.subagents.is_empty());
}

fn started(id: &str, title: &str) -> AppEvent {
    AppEvent::RefineSubagentStarted {
        id: id.to_string(),
        depth: 1,
        title: title.to_string(),
        role: "explore".to_string(),
        model: "m".to_string(),
        background: false,
    }
}

#[test]
fn an_activity_line_for_an_unknown_subagent_invents_nothing() {
    let mut s = RefineScreen::new();
    s.on_app_event(&AppEvent::RefineSubagentActivity {
        id: "ghost".to_string(),
        activity: "thinking".to_string(),
    });
    assert!(s.subagents.is_empty());

    // ...and nor does an ending for one that never started.
    s.on_app_event(&AppEvent::RefineSubagentFinished {
        id: "ghost".to_string(),
        status: RefineSubagentStatus::Canceled,
        summary: "cancelled by the user".to_string(),
    });
    assert!(s.subagents.is_empty());
}

#[test]
fn a_finished_subagent_stops_reporting_activity() {
    let mut s = RefineScreen::new();
    s.on_app_event(&started("call_1", "sweep"));
    s.on_app_event(&AppEvent::RefineSubagentFinished {
        id: "call_1".to_string(),
        status: RefineSubagentStatus::Succeeded,
        summary: "done".to_string(),
    });
    s.on_app_event(&AppEvent::RefineSubagentActivity {
        id: "call_1".to_string(),
        activity: "thinking".to_string(),
    });
    assert!(s.subagents[0].activity.is_empty());
    assert_eq!(s.subagents[0].status, RefineSubagentStatus::Succeeded);
}

#[test]
fn subagents_keep_separate_plans_without_replacing_main_plan() {
    let mut s = RefineScreen::new();
    s.plan = vec![PlanStep {
        step: "main task".to_string(),
        status: PlanStepStatus::InProgress,
    }];

    for id in ["call_1", "call_2"] {
        s.on_app_event(&started(id, &format!("run {id}")));
    }
    s.on_app_event(&AppEvent::RefineSubagentPlanUpdated {
        id: "call_1".to_string(),
        steps: vec![PlanStep {
            step: "first child task".to_string(),
            status: PlanStepStatus::InProgress,
        }],
    });
    s.on_app_event(&AppEvent::RefineSubagentPlanUpdated {
        id: "call_2".to_string(),
        steps: vec![PlanStep {
            step: "second child task".to_string(),
            status: PlanStepStatus::Pending,
        }],
    });

    assert_eq!(s.plan[0].step, "main task");
    assert_eq!(s.subagents[0].plan[0].step, "first child task");
    assert_eq!(s.subagents[1].plan[0].step, "second child task");

    s.on_app_event(&AppEvent::RefineSubagentPlanUpdated {
        id: "call_1".to_string(),
        steps: Vec::new(),
    });
    assert_eq!(s.plan[0].step, "main task");
    assert!(s.subagents[0].plan.is_empty());
    assert_eq!(s.subagents[1].plan[0].step, "second child task");
}

#[test]
fn end_moves_chat_input_cursor_to_back() {
    let mut s = RefineScreen::new();
    s.input = "draft".to_string();
    s.cursor = 0;
    s.last_bottom = 12;
    s.scroll = 3;
    s.follow = false;

    let action = press(
        &mut s,
        ratatui::crossterm::event::KeyEvent::new(
            KeyCode::End,
            ratatui::crossterm::event::KeyModifiers::empty(),
        ),
        None,
    );

    assert!(matches!(action, Action::None));
    assert!(!s.follow);
    assert_eq!(s.scroll, 3);
    assert_eq!(s.cursor, s.input.len());
}

#[test]
fn ctrl_end_jumps_to_bottom_even_with_input_text() {
    let mut s = RefineScreen::new();
    s.input = "draft".to_string();
    s.cursor = 0;
    s.last_bottom = 9;
    s.scroll = 2;
    s.follow = false;

    let action = press(
        &mut s,
        ratatui::crossterm::event::KeyEvent::new(
            KeyCode::End,
            ratatui::crossterm::event::KeyModifiers::CONTROL,
        ),
        None,
    );

    assert!(matches!(action, Action::None));
    assert!(s.follow);
    assert_eq!(s.scroll, 9);
    assert_eq!(s.cursor, 0, "Ctrl+End scrolls instead of moving the caret");
}

#[test]
fn ctrl_c_interrupts_in_flight_refine_turn() {
    let mut s = RefineScreen::new();
    s.begin_turn();

    let action = press(
        &mut s,
        ratatui::crossterm::event::KeyEvent::new(
            KeyCode::Char('c'),
            ratatui::crossterm::event::KeyModifiers::CONTROL,
        ),
        None,
    );

    assert!(matches!(action, Action::RefineCancel));
}

#[test]
fn esc_unfocuses_input_even_while_refine_turn_is_in_flight() {
    let mut s = RefineScreen::new();
    s.begin_turn();
    assert!(s.focused);

    let action = press(
        &mut s,
        ratatui::crossterm::event::KeyEvent::new(
            KeyCode::Esc,
            ratatui::crossterm::event::KeyModifiers::empty(),
        ),
        None,
    );

    assert!(matches!(action, Action::None));
    assert!(!s.focused);
    assert!(s.in_flight);
}

#[test]
fn streaming_follows_only_when_already_at_bottom() {
    let mut at_bottom = RefineScreen::new();
    at_bottom.follow = false;
    at_bottom.last_bottom = 10;
    at_bottom.scroll = 10;
    at_bottom.on_app_event(&AppEvent::RefineDelta {
        delta: "new text".to_string(),
    });
    assert!(
        at_bottom.follow,
        "bottom viewport keeps following streamed text"
    );

    let mut scrolled_up = RefineScreen::new();
    scrolled_up.follow = false;
    scrolled_up.last_bottom = 10;
    scrolled_up.scroll = 4;
    scrolled_up.on_app_event(&AppEvent::RefineDelta {
        delta: "new text".to_string(),
    });
    assert!(
        !scrolled_up.follow,
        "scrolled-up viewport is not forced to bottom"
    );
    assert_eq!(scrolled_up.scroll, 4);
}

#[test]
fn wrapped_line_count_matches_display_rows() {
    let lines = vec![Line::raw("abcdefghij"), Line::raw("")];
    assert_eq!(wrapped_line_count(&lines, 4), 4);
    assert_eq!(wrapped_line_count(&lines, 80), 2);
}

#[test]
fn plan_event_populates_pinned_checklist() {
    let mut s = RefineScreen::new();
    assert!(s.plan.is_empty());
    s.on_app_event(&AppEvent::RefinePlanUpdated {
        steps: vec![
            PlanStep {
                step: "read ch1".to_string(),
                status: PlanStepStatus::Completed,
            },
            PlanStep {
                step: "fix the term".to_string(),
                status: PlanStepStatus::InProgress,
            },
        ],
    });
    assert_eq!(s.plan.len(), 2);
    s.input = "do something".to_string();
    s.cursor = s.input.len();
    let _ = s.submit();
    assert_eq!(
        s.plan.len(),
        2,
        "the TODO list is persistent — it survives across turns"
    );
}

#[test]
fn token_and_elapsed_formatting() {
    assert_eq!(fmt_tokens(950), "950");
    assert_eq!(fmt_tokens(1500), "1.5k");
    assert_eq!(fmt_tokens(12_000), "12k");
    assert_eq!(fmt_tokens(120_000), "120k");
    use std::time::Duration;
    assert_eq!(fmt_elapsed(Duration::from_secs(45)), "45s");
    assert_eq!(fmt_elapsed(Duration::from_secs(70)), "1m 10s");
    assert_eq!(fmt_elapsed(Duration::from_secs(3720)), "1h 2m");
}

#[test]
fn usage_accumulates_and_turn_lifecycle_clears_in_flight() {
    let mut s = RefineScreen::new();
    s.begin_turn();
    assert!(s.in_flight);
    s.on_app_event(&AppEvent::RefineUsage {
        prompt_tokens: 1000,
        completion_tokens: 200,
    });
    s.on_app_event(&AppEvent::RefineUsage {
        prompt_tokens: 1500,
        completion_tokens: 300,
    });
    assert_eq!(s.turn_tokens, (2500, 500));
    assert_eq!(s.session_tokens, (2500, 500));
    s.on_app_event(&AppEvent::RefineMessageDone);
    assert!(!s.in_flight, "done ends the in-flight turn");
    assert!(s.last_turn_elapsed.is_some(), "elapsed is banked");
    assert_eq!(
        s.session_tokens,
        (2500, 500),
        "session total persists across turns"
    );
}

#[test]
fn a_slash_completes_only_at_the_start_of_the_line() {
    let offers = completions("/mod", 4, None);
    assert!(offers.iter().any(|c| c.insert == "/model"), "{offers:?}");
    // Mid-line a slash is a slash, not a command.
    assert!(completions("tighten /mod", 12, None).is_empty());
}

#[test]
fn an_at_completes_the_reference_data_anywhere_in_the_line() {
    let offers = completions("also check @gloss", 17, None);
    assert!(offers.iter().any(|c| c.insert == "@glossary"), "{offers:?}");
}

#[test]
fn nothing_is_offered_for_an_ordinary_word() {
    assert!(completions("tighten the prose", 17, None).is_empty());
    assert!(completions("", 0, None).is_empty());
}

#[test]
fn accepting_replaces_the_token_and_leaves_the_caret_after_it() {
    let mut input = "also check @gloss".to_string();
    let mut cursor = input.len();
    accept_completion(&mut input, &mut cursor, "@glossary");
    assert_eq!(input, "also check @glossary ");
    assert_eq!(cursor, input.len());

    // ...and only that token: what follows the caret is untouched.
    let mut input = "@ch and more".to_string();
    let mut cursor = 3;
    accept_completion(&mut input, &mut cursor, "@characters");
    assert_eq!(input, "@characters and more");
}

#[test]
fn accept_popup_replaces_partial_token() {
    let mut s = RefineScreen::new();
    s.input = "fix @gl".to_string();
    s.cursor = s.input.len();
    s.refresh_popup(None);
    if let Popup::Mention { items, sel } = &mut s.popup {
        *sel = items.iter().position(|c| c.insert == "@glossary").unwrap();
    }
    s.accept_popup();
    assert_eq!(s.input, "fix @glossary ");
    assert_eq!(s.cursor, s.input.len());
    assert!(matches!(s.popup, Popup::None));
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::from(code)
}

fn typed(c: char) -> KeyEvent {
    KeyEvent::from(KeyCode::Char(c))
}

fn ask(questions: Vec<RefineQuestion>) -> AppEvent {
    AppEvent::RefineDecisionRequest { id: 7, questions }
}

fn q(text: &str, options: &[&str]) -> RefineQuestion {
    RefineQuestion {
        question: text.to_string(),
        options: options.iter().map(|s| s.to_string()).collect(),
        multiple: false,
    }
}

/// The fall-through this replaced: a free-text answer used to be typed into
/// the shared chat buffer, so it survived the card and went to the agent as
/// the next message.
#[test]
fn typing_an_answer_never_reaches_the_chat_input() {
    let mut s = RefineScreen::new();
    s.on_app_event(&ask(vec![q("Which rendering?", &[])]));
    for c in "ทาคาฮาชิ".chars() {
        press(&mut s, typed(c), None);
    }
    assert!(s.input.is_empty(), "the chat buffer must stay untouched");
    let Some(RefinePending::Ask(sess)) = s.pending.front() else {
        panic!("the card should still be up");
    };
    assert_eq!(sess.answer().text, "ทาคาฮาชิ");
}

/// `/` used to open the slash-command popup over a blocking question,
/// because the key gate only claimed Enter and Esc.
#[test]
fn a_slash_does_not_open_the_command_popup_while_a_question_is_up() {
    let mut s = RefineScreen::new();
    s.on_app_event(&ask(vec![q("Which rendering?", &[])]));
    press(&mut s, typed('/'), None);
    assert!(
        matches!(s.popup, Popup::None),
        "a blocking question owns the keyboard"
    );
    assert!(s.is_capturing(), "and says so, so globals stay suppressed");
}

/// Several questions in one call are one card, and the reply carries every
/// answer in order — which is the whole reason the agent is told to batch.
#[test]
fn every_question_in_one_call_is_asked_and_answered_in_order() {
    let mut s = RefineScreen::new();
    s.on_app_event(&ask(vec![
        q("Rendering for 高橋?", &["ทาคาฮาชิ", "ทากาฮาชิ"]),
        q("Keep the honorific?", &["yes", "no"]),
    ]));

    // First question: pick the second option, which advances.
    press(&mut s, key(KeyCode::Down), None);
    assert!(matches!(
        press(&mut s, key(KeyCode::Enter), None),
        Action::None
    ));
    // Second question: type instead of picking.
    for c in "only for elders".chars() {
        press(&mut s, typed(c), None);
    }
    let action = press(&mut s, key(KeyCode::Enter), None);
    let Action::RefineRespondInteraction { id, answer } = action else {
        panic!("the last question should submit, got {action:?}");
    };
    assert_eq!(id, 7);
    assert_eq!(
        serde_json::from_str::<Vec<String>>(&answer).unwrap(),
        vec!["ทากาฮาชิ".to_string(), "only for elders".to_string()]
    );
    assert!(s.pending.is_empty(), "the card goes when it is answered");
}

/// ←→ revisit an earlier question instead of a separate review step.
#[test]
fn arrows_revisit_an_earlier_question_without_losing_its_answer() {
    let mut s = RefineScreen::new();
    s.on_app_event(&ask(vec![q("One?", &["a", "b"]), q("Two?", &["c", "d"])]));
    press(&mut s, key(KeyCode::Enter), None);
    press(&mut s, key(KeyCode::Left), None);

    let Some(RefinePending::Ask(sess)) = s.pending.front() else {
        panic!("card gone");
    };
    assert_eq!(sess.at, 0, "← should go back a question");
    assert_eq!(
        sess.answers[0].picked,
        vec![0],
        "and keep what was answered"
    );
}

/// Two sub-agents can each raise a question. The second used to overwrite
/// the first, stranding a oneshot the agent was still awaiting.
#[test]
fn a_second_request_does_not_orphan_the_first() {
    let mut s = RefineScreen::new();
    s.on_app_event(&ask(vec![q("First?", &[])]));
    s.on_app_event(&AppEvent::RefineDecisionRequest {
        id: 8,
        questions: vec![q("Second?", &[])],
    });
    assert_eq!(s.pending.len(), 2);

    for c in "one".chars() {
        press(&mut s, typed(c), None);
    }
    let first = press(&mut s, key(KeyCode::Enter), None);
    assert!(
        matches!(first, Action::RefineRespondInteraction { id: 7, .. }),
        "the front card answers first, got {first:?}"
    );
    assert_eq!(s.pending.len(), 1, "the queued one is still there");
    let Some(RefinePending::Ask(sess)) = s.pending.front() else {
        panic!("card gone");
    };
    assert_eq!(sess.id, 8);
    assert!(
        sess.answer().text.is_empty(),
        "and did not inherit the first card's typing"
    );
}

/// Dismissal is still an empty reply, which is what the agent reads as one.
#[test]
fn esc_dismisses_and_confirms_first_when_something_was_typed() {
    let mut s = RefineScreen::new();
    s.on_app_event(&ask(vec![q("Which?", &[])]));
    assert!(
        matches!(press(&mut s, key(KeyCode::Esc), None), Action::RefineRespondInteraction { answer, .. } if answer.is_empty()),
        "an untouched card goes on the first Esc"
    );

    s.on_app_event(&ask(vec![q("Which?", &[])]));
    press(&mut s, typed('x'), None);
    assert!(
        matches!(press(&mut s, key(KeyCode::Esc), None), Action::None),
        "a typed answer is not thrown away by one keystroke"
    );
    assert!(matches!(
        press(&mut s, key(KeyCode::Esc), None),
        Action::RefineRespondInteraction { .. }
    ));
}

/// A question that offers options can still be answered in prose, and what
/// was typed wins — typing it is the more specific act.
#[test]
fn a_typed_answer_beats_a_picked_option() {
    let mut s = RefineScreen::new();
    s.on_app_event(&ask(vec![q("Which?", &["a", "b"])]));
    press(&mut s, key(KeyCode::Down), None);
    press(&mut s, key(KeyCode::Down), None);
    for c in "neither".chars() {
        press(&mut s, typed(c), None);
    }
    let Action::RefineRespondInteraction { answer, .. } =
        press(&mut s, key(KeyCode::Enter), None)
    else {
        panic!("should submit");
    };
    assert_eq!(
        serde_json::from_str::<Vec<String>>(&answer).unwrap(),
        vec!["neither".to_string()]
    );
}

/// The agent opts into several answers, and then Enter accumulates rather
/// than moving on — otherwise the second pick is unreachable.
#[test]
fn a_multiple_choice_question_accumulates_picks() {
    let mut s = RefineScreen::new();
    s.on_app_event(&ask(vec![RefineQuestion {
        question: "Which chapters?".into(),
        options: vec!["1".into(), "2".into(), "3".into()],
        multiple: true,
    }]));
    press(&mut s, key(KeyCode::Enter), None);
    press(&mut s, key(KeyCode::Down), None);
    press(&mut s, key(KeyCode::Down), None);
    press(&mut s, key(KeyCode::Enter), None);

    let Some(RefinePending::Ask(sess)) = s.pending.front() else {
        panic!("a multi-select card must not submit on the first Enter");
    };
    assert_eq!(sess.answers[0].picked, vec![0, 2]);
    let Action::RefineRespondInteraction { answer, .. } = press(
        &mut s,
        KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL),
        None,
    ) else {
        panic!("^s should send");
    };
    assert_eq!(
        serde_json::from_str::<Vec<String>>(&answer).unwrap(),
        vec!["1, 3".to_string()]
    );
}

/// The diff used to stop at twenty lines with no way to see the rest, which
/// is a poor basis for approving an edit.
#[test]
fn a_long_diff_scrolls_rather_than_truncating() {
    let mut s = RefineScreen::new();
    let diff = (0..60)
        .map(|i| format!("+line {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    s.on_app_event(&AppEvent::RefineApprovalRequest {
        id: 3,
        summary: "rewrite ch.3".into(),
        diff,
    });
    press(&mut s, key(KeyCode::Down), None);
    press(&mut s, key(KeyCode::PageDown), None);
    let Some(RefinePending::Approval { scroll, .. }) = s.pending.front() else {
        panic!("approval gone");
    };
    assert_eq!(*scroll, 11, "the diff scrolls");
}
