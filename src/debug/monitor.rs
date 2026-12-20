//! Second-terminal debug monitor (`shoya debug-monitor`, launched via `sha debug`).
//!
//! Reads the file-backed [`crate::debug::bus`] transport — no sockets, no
//! coupling to the running app's event channel:
//!
//! ```text
//! ┌─ CALLS (live + recent) ─┬─ LOG (events · API · tools) ─┐
//! │ model/agent/ctx · t/s   │ all feed lines, selectable    │
//! ├─ DETAIL ────────────────┤                               │
//! │ selected row / call     │                               │
//! └─────────────────────────┴───────────────────────────────┘
//! ```
//!
//! `q`/Esc quits, arrows move, `f` toggles log follow, Tab switches panes.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use ratatui::Frame;
use ratatui::crossterm::event::{Event, KeyEventKind};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, Paragraph, Row, Table, Wrap};

use crate::debug::bus::{ActiveCallView, DebugSnapshot};
use crate::debug::feed::{FeedTail, MonitorPaths, MonitorRow, RowKind, call_ctx, paths};
use crate::debug::keys::Pane;

/// Cap for rows kept in memory (the feed file itself is the archive).
const ROW_CAP: usize = 500;
/// Recent finished calls kept beside the live table.
const FINISHED_CAP: usize = 12;
/// Snapshot older than this counts as a stale/offline source.
const STALE_AFTER: Duration = Duration::from_secs(5);

/// One call for the top-left table: live (estimated t/s) or finished (exact).
#[derive(Debug, Clone)]
pub(crate) struct CallView {
    id: String,
    provider: String,
    model: String,
    agent: String,
    ctx: String,
    state: String,
    elapsed_ms: u64,
    ttft_ms: Option<u64>,
    tps: f64,
    tps_estimated: bool,
    prompt: u32,
    completion: u32,
    cost_usd: f64,
    error: Option<String>,
    result: Option<String>,
}

impl CallView {
    fn from_active(v: &ActiveCallView) -> Self {
        Self {
            id: v.id.clone(),
            provider: v.provider.clone(),
            model: v.model.clone(),
            agent: v.agent.clone(),
            ctx: call_ctx(v.chapter, v.chunk, v.attempt),
            state: if v.stream {
                "stream".to_string()
            } else {
                "live".to_string()
            },
            elapsed_ms: v.elapsed_ms,
            ttft_ms: v.ttft_ms,
            tps: v.est_tokens_per_sec,
            tps_estimated: true,
            prompt: 0,
            completion: 0,
            cost_usd: 0.0,
            error: None,
            result: None,
        }
    }
}

pub(crate) struct Monitor {
    paths: MonitorPaths,
    tail: FeedTail,
    pub(crate) rows: VecDeque<MonitorRow>,
    calls: HashMap<String, CallView>,
    finished: VecDeque<CallView>,
    snapshot: Option<DebugSnapshot>,
    pub(crate) log_sel: usize,
    pub(crate) call_sel: usize,
    pub(crate) pane: Pane,
    pub(crate) follow: bool,
    started_at: Instant,
}

impl Monitor {
    pub(crate) fn new(paths: MonitorPaths) -> Self {
        let tail = FeedTail::new(paths.feed.clone());
        Self {
            paths,
            tail,
            rows: VecDeque::new(),
            calls: HashMap::new(),
            finished: VecDeque::new(),
            snapshot: None,
            log_sel: 0,
            call_sel: 0,
            pane: Pane::Log,
            follow: true,
            started_at: Instant::now(),
        }
    }

    fn tick(&mut self) {
        for row in self.tail.poll() {
            self.ingest(row);
        }
        self.refresh_snapshot();
    }

    fn ingest(&mut self, row: MonitorRow) {
        if let Some(id) = row.call_id.clone() {
            match row.kind {
                RowKind::LlmFinish => {
                    if let Some(mut view) = self.calls.remove(&id) {
                        apply_finish(&mut view, &row);
                        self.push_finished(view);
                    } else {
                        self.push_finished(finish_only_view(&row));
                    }
                }
                RowKind::ToolFinish => {
                    self.push_finished(finish_only_view(&row));
                }
                _ => {}
            }
        }
        if self.rows.len() >= ROW_CAP {
            self.rows.pop_front();
            self.log_sel = self.log_sel.saturating_sub(1);
        }
        self.rows.push_back(row);
        if self.follow {
            self.log_sel = self.rows.len().saturating_sub(1);
        }
    }

    fn push_finished(&mut self, view: CallView) {
        if self.finished.len() >= FINISHED_CAP {
            self.finished.pop_front();
        }
        self.finished.push_back(view);
    }

    fn refresh_snapshot(&mut self) {
        let text = match std::fs::read_to_string(&self.paths.snapshot) {
            Ok(t) => t,
            Err(_) => return,
        };
        let Ok(snap) = serde_json::from_str::<DebugSnapshot>(&text) else {
            return;
        };
        let live_ids: std::collections::HashSet<&str> =
            snap.active_calls.iter().map(|c| c.id.as_str()).collect();
        self.calls.retain(|id, _| live_ids.contains(id.as_str()));
        for active in &snap.active_calls {
            self.calls
                .entry(active.id.clone())
                .and_modify(|v| {
                    *v = CallView::from_active(active);
                })
                .or_insert_with(|| CallView::from_active(active));
        }
        self.snapshot = Some(snap);
    }

    fn source_status(&self) -> (String, bool) {
        // Staleness is measured from the producer's own `generated_ms`,
        // not from our last read: re-reading a frozen snapshot file every
        // tick must not read as "fresh" (the old read-time check could
        // never trip while the file existed).
        let Some(snap) = self.snapshot.as_ref().filter(|s| s.generated_ms > 0) else {
            return ("waiting for source".to_string(), false);
        };
        let now_ms = crate::debug::bus::snapshot_now_ms();
        let age_ms = now_ms.saturating_sub(snap.generated_ms);
        if age_ms > STALE_AFTER.as_millis() as u64 {
            return (format!("source stale ({}s ago)", age_ms / 1000), false);
        }
        let run = snap.run_active;
        let cache = snap
            .cache
            .as_ref()
            .filter(|c| c.prompt_tokens > 0)
            .map(|c| {
                format!(
                    " · cache {:.0}% ({}/{})",
                    c.cache_hit_rate * 100.0,
                    c.cached_tokens,
                    c.prompt_tokens
                )
            })
            .unwrap_or_default();
        let (agg_calls, agg_completion, agg_duration) = snap
            .call_stats
            .iter()
            .fold((0u64, 0u64, 0u64), |(c, t, d), s| {
                (c + s.calls, t + s.completion_tokens, d + s.duration_ms)
            });
        let agg = if agg_calls > 0 && agg_duration > 0 {
            format!(
                " · avg {:.0} tok/s · {agg_calls} calls",
                agg_completion as f64 / (agg_duration as f64 / 1000.0)
            )
        } else {
            String::new()
        };
        let dropped = if snap.dropped_lines > 0 {
            format!(" · dropped {}", snap.dropped_lines)
        } else {
            String::new()
        };
        (
            format!(
                "live · pid {} · {}{}{}{} · hb {}s ago",
                snap.pid,
                if run { "run active" } else { "idle" },
                cache,
                agg,
                dropped,
                age_ms / 1000
            ),
            true,
        )
    }

    fn selected_row(&self) -> Option<&MonitorRow> {
        self.rows.get(self.log_sel)
    }

    pub(crate) fn table_rows(&self) -> Vec<CallView> {
        let mut live: Vec<CallView> = self.calls.values().cloned().collect();
        live.sort_by(|a, b| a.id.cmp(&b.id));
        let mut out = live;
        let mut done: Vec<CallView> = self.finished.iter().cloned().collect();
        done.sort_by(|a, b| b.id.cmp(&a.id));
        out.extend(done.into_iter().take(FINISHED_CAP));
        out
    }
}

fn apply_finish(view: &mut CallView, row: &MonitorRow) {
    view.state = if row.level == "error" {
        "error".to_string()
    } else {
        "done".to_string()
    };
    for (k, v) in &row.detail {
        match k.as_str() {
            "duration" => {
                view.elapsed_ms = v
                    .split_whitespace()
                    .next()
                    .and_then(|n| n.parse().ok())
                    .unwrap_or(view.elapsed_ms)
            }
            "ttft" => view.ttft_ms = v.split_whitespace().next().and_then(|n| n.parse().ok()),
            "tok/s" => {
                view.tps = v.parse().unwrap_or(0.0);
                view.tps_estimated = false;
            }
            "prompt" => view.prompt = v.parse().unwrap_or(view.prompt),
            "completion" => view.completion = v.parse().unwrap_or(view.completion),
            "cost" => view.cost_usd = v.trim_start_matches('$').parse().unwrap_or(0.0),
            "error" => view.error = Some(v.clone()),
            _ => {}
        }
    }
}

fn finish_only_view(row: &MonitorRow) -> CallView {
    let mut view = CallView {
        id: row.call_id.clone().unwrap_or_default(),
        provider: "-".to_string(),
        model: "-".to_string(),
        agent: "tool".to_string(),
        ctx: "-".to_string(),
        state: if row.level == "error" {
            "error".to_string()
        } else {
            "done".to_string()
        },
        elapsed_ms: 0,
        ttft_ms: None,
        tps: 0.0,
        tps_estimated: false,
        prompt: 0,
        completion: 0,
        cost_usd: 0.0,
        error: None,
        result: None,
    };
    if row.kind == RowKind::LlmFinish {
        view.agent = "unknown".to_string();
        for (k, v) in &row.detail {
            match k.as_str() {
                "provider" => view.provider = v.clone(),
                "model" => view.model = v.clone(),
                "agent" => view.agent = v.clone(),
                "ctx" => view.ctx = v.clone(),
                "prompt" => view.prompt = v.parse().unwrap_or(0),
                "completion" => view.completion = v.parse().unwrap_or(0),
                _ => {}
            }
        }
    } else if row.kind == RowKind::ToolFinish {
        for (k, v) in &row.detail {
            match k.as_str() {
                "tool" => view.model = v.clone(),
                "context" => view.ctx = v.clone(),
                "result" => view.result = Some(v.clone()),
                _ => {}
            }
        }
    }
    apply_finish(&mut view, row);
    view
}

fn level_color(level: &str) -> Color {
    match level {
        "error" => Color::Red,
        "warn" => Color::Yellow,
        "trace" => Color::DarkGray,
        _ => Color::Green,
    }
}

fn fmt_time(ts_ms: u64) -> String {
    use chrono::{DateTime, Local};
    DateTime::<Local>::from(std::time::UNIX_EPOCH + Duration::from_millis(ts_ms))
        .format("%H:%M:%S")
        .to_string()
}

fn fmt_ms(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms}ms")
    } else if ms < 60_000 {
        format!("{:.1}s", ms as f64 / 1000.0)
    } else {
        format!("{}m{:02}s", ms / 60_000, ms % 60_000 / 1000)
    }
}

fn render(f: &mut Frame, m: &Monitor) {
    let area = f.area();
    if area.width < 40 || area.height < 12 {
        f.render_widget(Paragraph::new("min 40x12").wrap(Wrap { trim: true }), area);
        return;
    }
    let (status, _) = m.source_status();
    let uptime = m.started_at.elapsed().as_secs();
    let header = Paragraph::new(Line::from(vec![
        Span::styled(
            " shoya debug ",
            Style::default().add_modifier(Modifier::BOLD),
        ),
        Span::raw(format!(
            "· {status} · up {uptime}s · f follow ({}) · tab · q quit",
            if m.follow { "on" } else { "off" }
        )),
    ]));
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(0)])
        .split(area);
    f.render_widget(header, chunks[0]);

    let body = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(45), Constraint::Percentage(55)])
        .split(chunks[1]);
    let left = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Percentage(58), Constraint::Percentage(42)])
        .split(body[0]);

    render_calls(f, m, left[0]);
    render_detail(f, m, left[1]);
    render_log(f, m, body[1]);
}

fn render_calls(f: &mut Frame, m: &Monitor, area: Rect) {
    let focused = m.pane == Pane::Calls;
    let rows = m.table_rows();
    let widths = [
        Constraint::Length(14),
        Constraint::Length(10),
        Constraint::Length(9),
        Constraint::Length(8),
        Constraint::Length(9),
        Constraint::Length(7),
    ];
    let header = Row::new(vec!["MODEL", "AGENT", "CTX", "ELAPSED", "TOK/S", "STATE"]);
    let body: Vec<Row> = rows
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let model = short_model(&c.model);
            let tps = if c.tps_estimated {
                format!("~{:.1}", c.tps)
            } else {
                format!("{:.1}", c.tps)
            };
            let mut cells = vec![
                model,
                c.agent.clone(),
                c.ctx.clone(),
                fmt_ms(c.elapsed_ms),
                tps,
                c.state.clone(),
            ];
            if c.state == "error" {
                cells[5] = format!("ERR {}", c.error.as_deref().unwrap_or_default());
            }
            let mut row = Row::new(cells);
            if focused && i == m.call_sel {
                row = row.style(Style::default().add_modifier(Modifier::REVERSED));
            } else if c.state == "live" || c.state == "stream" {
                row = row.style(Style::default().fg(Color::Cyan));
            } else if c.state == "error" {
                row = row.style(Style::default().fg(Color::Red));
            }
            row
        })
        .collect();
    let title = format!(
        " CALLS · live {}/recent {} ",
        m.calls.len(),
        m.finished.len()
    );
    let table = Table::new(body, widths)
        .header(header.style(Style::default().add_modifier(Modifier::BOLD)))
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(title)
                .border_style(Style::default().fg(if focused {
                    Color::Yellow
                } else {
                    Color::DarkGray
                })),
        );
    f.render_widget(table, area);
}

fn short_model(model: &str) -> String {
    let short = model.rsplit('/').next().unwrap_or(model);
    if short.chars().count() > 14 {
        short.chars().take(13).collect::<String>() + "…"
    } else {
        short.to_string()
    }
}

fn render_detail(f: &mut Frame, m: &Monitor, area: Rect) {
    let focused = m.pane == Pane::Log;
    let mut lines: Vec<Line> = Vec::new();
    if m.pane == Pane::Calls {
        if let Some(c) = m.table_rows().get(m.call_sel) {
            if c.agent == "tool" {
                lines.push(Line::from(vec![
                    Span::styled("tool", Style::default().add_modifier(Modifier::BOLD)),
                    Span::raw(format!(" · {}", c.model)),
                ]));
                lines.push(Line::from(format!("ctx {} · {}", c.ctx, c.state)));
                lines.push(Line::from(format!("elapsed {}", fmt_ms(c.elapsed_ms))));
                if let Some(r) = &c.result {
                    lines.push(Line::from(format!("result {r}")));
                }
            } else {
                lines.push(Line::from(vec![
                    Span::styled(c.id.clone(), Style::default().add_modifier(Modifier::BOLD)),
                    Span::raw(format!(" · {} · {}", c.provider, c.model)),
                ]));
                lines.push(Line::from(format!(
                    "agent {} · ctx {} · {}",
                    c.agent, c.ctx, c.state
                )));
                lines.push(Line::from(format!(
                    "elapsed {} · ttft {} · tok/s {}{:.1}",
                    fmt_ms(c.elapsed_ms),
                    c.ttft_ms.map(fmt_ms).unwrap_or_else(|| "-".to_string()),
                    if c.tps_estimated { "~" } else { "" },
                    c.tps,
                )));
                lines.push(Line::from(format!(
                    "tokens {} in / {} out · ${:.6}",
                    c.prompt, c.completion, c.cost_usd
                )));
                if let Some(s) = m.snapshot.as_ref().and_then(|sn| {
                    sn.call_stats
                        .iter()
                        .find(|s| s.agent == c.agent && s.model == c.model)
                }) {
                    lines.push(Line::from(format!(
                        "avg · {:.0} tok/s · {} avg · {} calls ({} err)",
                        s.tokens_per_sec,
                        fmt_ms(s.avg_duration_ms as u64),
                        s.calls,
                        s.failures
                    )));
                }
            }
            if let Some(e) = &c.error {
                lines.push(Line::from(Span::styled(
                    e.clone(),
                    Style::default().fg(Color::Red),
                )));
            }
        } else {
            lines.push(Line::from("no call selected"));
        }
    } else if let Some(row) = m.selected_row() {
        lines.push(Line::from(vec![
            Span::styled(fmt_time(row.ts_ms), Style::default().fg(Color::DarkGray)),
            Span::raw(" "),
            Span::styled(
                row.text.clone(),
                Style::default().fg(level_color(&row.level)),
            ),
        ]));
        for (k, v) in &row.detail {
            lines.push(Line::from(vec![
                Span::styled(
                    format!("{k}: "),
                    Style::default().add_modifier(Modifier::BOLD),
                ),
                Span::raw(v.clone()),
            ]));
        }
    } else {
        lines.push(Line::from(
            "no log row yet — start a run in the main terminal",
        ));
        lines.push(Line::from(format!("feed: {}", m.paths.feed.display())));
    }
    let detail = Paragraph::new(lines).wrap(Wrap { trim: false }).block(
        Block::default()
            .borders(Borders::ALL)
            .title(" DETAIL ")
            .border_style(Style::default().fg(if focused {
                Color::Yellow
            } else {
                Color::DarkGray
            })),
    );
    f.render_widget(detail, area);
}

fn render_log(f: &mut Frame, m: &Monitor, area: Rect) {
    let focused = m.pane == Pane::Log;
    let items: Vec<ListItem> = m
        .rows
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let glyph = match r.kind {
                RowKind::LlmStart => "→",
                RowKind::LlmFinish => "✓",
                RowKind::ToolStart => "⚙",
                RowKind::ToolFinish => "✔",
                RowKind::PhaseStart => "▶",
                RowKind::PhaseFinish => "■",
                RowKind::Log => "·",
            };
            let style = if focused && i == m.log_sel {
                Style::default().add_modifier(Modifier::REVERSED)
            } else {
                Style::default().fg(level_color(&r.level))
            };
            ListItem::new(Line::from(vec![
                Span::styled(format!("{} {} {glyph} ", fmt_time(r.ts_ms), r.level), style),
                Span::styled(r.text.clone(), style),
            ]))
        })
        .collect();
    let title = format!(
        " LOG · {} rows · errs {} ",
        m.rows.len(),
        m.tail.parse_errors
    );
    let list = List::new(items).block(
        Block::default()
            .borders(Borders::ALL)
            .title(title)
            .border_style(Style::default().fg(if focused {
                Color::Yellow
            } else {
                Color::DarkGray
            })),
    );
    f.render_stateful_widget(
        list,
        area,
        &mut ratatui::widgets::ListState::default().with_selected(Some(m.log_sel)),
    );
}

/// Run the monitor until `q`/Esc. Blocking: owns the terminal like the main TUI.
pub async fn run_debug_monitor() -> anyhow::Result<()> {
    use futures::StreamExt;
    use ratatui::crossterm::event::EventStream;
    use std::io::IsTerminal;

    if !std::io::stdout().is_terminal() {
        anyhow::bail!("debug-monitor needs a terminal; start it via `sha debug`");
    }
    let mut terminal = ratatui::init();
    let mut m = Monitor::new(paths());
    m.tick();
    let mut ticker = tokio::time::interval(Duration::from_millis(250));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut events = EventStream::new();

    loop {
        terminal.draw(|f| render(f, &m))?;
        tokio::select! {
            _ = ticker.tick() => m.tick(),
            maybe_event = events.next() => {
                match maybe_event {
                    Some(Ok(Event::Key(key))) if key.kind == KeyEventKind::Press => {
                        if crate::debug::keys::handle_key(&mut m, key.code, key.modifiers) {
                            break;
                        }
                    }
                    Some(Ok(_)) | Some(Err(_)) | None => {}
                }
            }
        }
    }
    ratatui::restore();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::debug::bus::{FEED_FILE, SNAPSHOT_FILE};
    use crate::debug::feed::MonitorPaths;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn test_paths(tag: &str) -> MonitorPaths {
        let dir = std::env::temp_dir().join(format!("shoya-debugmon-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        MonitorPaths {
            feed: dir.join(FEED_FILE),
            snapshot: dir.join(SNAPSHOT_FILE),
        }
    }

    #[test]
    fn monitor_renders_three_panes_and_empty_state() {
        for (w, h) in [(100u16, 30u16), (60, 20)] {
            let paths = test_paths("render");
            let m = Monitor::new(paths);
            let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
            term.draw(|f| render(f, &m)).unwrap();
            let mut text = String::new();
            for y in 0..h {
                for x in 0..w {
                    text.push_str(term.backend().buffer()[(x, y)].symbol());
                }
                text.push('\n');
            }
            for want in ["CALLS", "LOG", "DETAIL", "shoya debug"] {
                assert!(text.contains(want), "{w}x{h} missing {want}");
            }
        }
    }

    #[test]
    fn monitor_finish_pairs_started_call_and_clears_active() {
        use crate::debug::bus::{ActiveCallView, DebugRecord, DebugSnapshot};
        use crate::debug::feed::row_from_record;

        let paths = test_paths("finish-pair");
        let snapshot_path = paths.snapshot.clone();
        let mut m = Monitor::new(paths);
        m.ingest(row_from_record(DebugRecord::LlmStarted {
            id: "llm-7".to_string(),
            ts_ms: 100,
            provider: "prov".to_string(),
            model: "model-x".to_string(),
            agent: "translator".to_string(),
            vol: Some(1),
            chapter: Some(2),
            chunk: Some(1),
            attempt: Some(0),
            stream: true,
        }));
        let snap = DebugSnapshot {
            version: 1,
            pid: 4242,
            generated_ms: 200,
            run_active: true,
            active_calls: vec![ActiveCallView {
                id: "llm-7".to_string(),
                provider: "prov".to_string(),
                model: "model-x".to_string(),
                agent: "translator".to_string(),
                vol: Some(1),
                chapter: Some(2),
                chunk: Some(1),
                attempt: Some(0),
                stream: true,
                elapsed_ms: 50,
                ttft_ms: Some(10),
                stream_chars: 400,
                reasoning_chars: 0,
                est_tokens_per_sec: 20.0,
            }],
            dropped_lines: 0,
            cache: None,
            call_stats: Vec::new(),
            active_tools: Vec::new(),
            presync_active: false,
            stages: Vec::new(),
            recent_finished: Vec::new(),
            recent_logs: Vec::new(),
        };
        std::fs::write(&snapshot_path, serde_json::to_string(&snap).unwrap()).unwrap();
        m.refresh_snapshot();
        assert!(
            m.calls.contains_key("llm-7"),
            "snapshot populates the live call"
        );

        m.ingest(row_from_record(DebugRecord::LlmFinished {
            id: "llm-7".to_string(),
            ts_ms: 300,
            provider: "prov".to_string(),
            model: "model-x".to_string(),
            agent: "translator".to_string(),
            vol: Some(1),
            chapter: Some(2),
            think_ms: None,
            chunk: Some(1),
            attempt: Some(0),
            ok: true,
            duration_ms: 1234,
            ttft_ms: Some(120),
            prompt_tokens: 100,
            cached_tokens: 0,
            completion_tokens: 50,
            total_tokens: 150,
            tokens_per_sec: 40.5,
            cost_usd: 0.0012,
            error: None,
        }));

        assert!(
            !m.calls.contains_key("llm-7"),
            "finish clears the live call"
        );
        assert_eq!(m.finished.len(), 1);
        assert_eq!(m.rows.len(), 2, "start and finish both land in the log");
        let rows = m.table_rows();
        assert_eq!(rows.len(), 1);
        let done = &rows[0];
        assert_eq!(done.id, "llm-7");
        assert_eq!(done.state, "done");
        assert_eq!(
            done.provider, "prov",
            "paired view keeps the snapshot identity"
        );
        assert_eq!(done.model, "model-x");
        assert_eq!(done.agent, "translator");
        assert_eq!(done.elapsed_ms, 1234);
        assert_eq!(done.ttft_ms, Some(120));
        assert_eq!(done.prompt, 100);
        assert_eq!(done.completion, 50);
        assert!((done.tps - 40.5).abs() < 1e-9);
        assert!(!done.tps_estimated, "finish tok/s is exact, not estimated");
        assert!((done.cost_usd - 0.0012).abs() < 1e-9);
    }

    #[test]
    fn frozen_snapshot_reads_stale_even_when_reread() {
        use crate::debug::bus::DebugSnapshot;
        let paths = test_paths("stale");
        let snapshot_path = paths.snapshot.clone();
        let mut m = Monitor::new(paths);
        // A producer that died: the file still parses on every tick, but
        // its generated_ms ages out — staleness must measure the producer
        // heartbeat, not our read time.
        let stale_ms = crate::debug::bus::snapshot_now_ms() - 60_000;
        let snap = DebugSnapshot {
            version: 1,
            pid: 4242,
            generated_ms: stale_ms,
            run_active: false,
            active_calls: Vec::new(),
            dropped_lines: 3,
            cache: None,
            call_stats: vec![crate::debug::bus::CallStatsView {
                agent: "translator".to_string(),
                model: "model-x".to_string(),
                calls: 4,
                failures: 1,
                prompt_tokens: 400,
                completion_tokens: 200,
                total_tokens: 600,
                duration_ms: 4_000,
                avg_duration_ms: 1_000.0,
                avg_ttft_ms: Some(100.0),
                tokens_per_sec: 50.0,
                cost_usd: 0.01,
            }],
            active_tools: Vec::new(),
            presync_active: false,
            stages: Vec::new(),
            recent_finished: Vec::new(),
            recent_logs: Vec::new(),
        };
        std::fs::write(&snapshot_path, serde_json::to_string(&snap).unwrap()).unwrap();
        m.refresh_snapshot();
        let (status, live) = m.source_status();
        assert!(status.contains("stale"), "{status}");
        assert!(!live);
        // A fresh heartbeat flips back to live and surfaces the aggregates.
        let fresh = DebugSnapshot {
            generated_ms: crate::debug::bus::snapshot_now_ms(),
            ..snap
        };
        std::fs::write(&snapshot_path, serde_json::to_string(&fresh).unwrap()).unwrap();
        m.refresh_snapshot();
        let (status, live) = m.source_status();
        assert!(live, "{status}");
        assert!(status.contains("avg 50 tok/s"), "{status}");
        assert!(status.contains("4 calls"), "{status}");
        assert!(status.contains("dropped 3"), "{status}");
    }
}
