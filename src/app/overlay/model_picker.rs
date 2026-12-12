//! Model picker: a filterable per-provider model list inside Settings.
//!
//! Enter on an agent's model row opens the picker for that row's provider.
//! The list shows the disk cache instantly (SWR: a refresh is already on its
//! way), each row names why it is offered — current, remembered, or the
//! provider default — and confirming writes the choice through the normal
//! `save_action` path, so config and the shared cache files stay in step.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use crate::app::Action;
use crate::app::settings_defs::SField;
use crate::model::{AgentModel, Provider};

use super::SettingsState;

/// Zone id base for picker rows, clear of the Settings form's field ids.
pub const PICKER_ROW_BASE: u32 = 10_000;
/// Transient picker state; `None` on [`SettingsState`] means closed.
#[derive(Debug, Clone)]
pub struct ModelPickerState {
    /// Which agent model row opened the picker.
    pub field: SField,
    /// Provider being browsed (Left/Right cycles).
    pub provider: Provider,
    pub query: String,
    pub cursor: usize,
    pub sel: usize,
    /// Merged cache + seeds for `provider`.
    pub models: Vec<String>,
    /// The agent's model when the picker opened.
    pub configured: String,
    /// The agent's remembered ids for `provider`.
    pub remembered: Vec<String>,
    pub loading: bool,
}

impl ModelPickerState {
    fn matches_in(&self, items: &[crate::ui::kit::picker::Item]) -> Vec<usize> {
        crate::ui::kit::picker::filter(&self.query, items)
    }

    /// Marker naming why `model` is offered, if it needs one.
    pub fn marker(&self, model: &str) -> Option<&'static str> {
        if model == self.configured {
            Some("current")
        } else if self.remembered.iter().any(|m| m == model) {
            Some("saved")
        } else if model == self.provider.default_model() {
            Some("default")
        } else {
            None
        }
    }
}

/// True for the four agent model rows the picker serves.
pub fn is_model_row(field: SField) -> bool {
    matches!(
        field,
        SField::OrchModel | SField::TransModel | SField::ReviewModel | SField::RefineModel
    )
}

fn agent_label(field: SField) -> &'static str {
    match field {
        SField::OrchModel => "Orchestrator",
        SField::TransModel => "Translator",
        SField::ReviewModel => "Reviewer",
        _ => "Refine",
    }
}

fn items_of(pk: &ModelPickerState) -> Vec<crate::ui::kit::picker::Item> {
    pk.models
        .iter()
        .map(|m| match pk.marker(m) {
            Some(mark) => crate::ui::kit::picker::Item::new(m.clone()).detail(mark),
            None => crate::ui::kit::picker::Item::new(m.clone()),
        })
        .collect()
}

fn agent_ref(st: &SettingsState, field: SField) -> Option<&AgentModel> {
    Some(match field {
        SField::OrchModel => &st.models.orchestrator,
        SField::TransModel => &st.models.translator,
        SField::ReviewModel => &st.models.reviewer,
        SField::RefineModel => &st.models.refine,
        _ => return None,
    })
}

fn remembered_for(st: &SettingsState, field: SField, provider: Provider) -> Vec<String> {
    agent_ref(st, field)
        .and_then(|a| a.provider_models.get(&provider).cloned())
        .map(|m| vec![m])
        .unwrap_or_default()
}

/// Merge the provider's cached ids with `seeds` for display.
fn cached_ids(provider: Provider, seeds: &[String]) -> Vec<String> {
    let seed_refs: Vec<&str> = seeds.iter().map(String::as_str).collect();
    crate::llm::models::with_seeds(crate::llm::models::list_cached(provider), &seed_refs)
        .into_iter()
        .map(|m| m.id)
        .collect()
}

/// Open the picker for the focused model row: cache shows instantly, the
/// caller fires `RefreshModels` for the SWR revalidation.
pub fn open_picker(st: &mut SettingsState) -> Provider {
    let field = st.current();
    let provider = agent_ref(st, field)
        .map(|a| a.provider)
        .unwrap_or(Provider::OpenRouter);
    let configured = agent_ref(st, field)
        .map(|a| a.model.clone())
        .unwrap_or_default();
    let remembered = remembered_for(st, field, provider);
    let seeds = crate::llm::models::seeds_for(&st.models, provider);
    let models = cached_ids(provider, &seeds);
    // Fresh cache needs no network; the caller only revalidates when stale.
    let loading = !crate::llm::models::cache_fresh(provider);
    st.model_picker = Some(ModelPickerState {
        field,
        provider,
        query: String::new(),
        cursor: 0,
        sel: 0,
        models,
        configured,
        remembered,
        loading,
    });
    provider
}

/// The open picker's provider when its cache is stale and a refresh is due.
/// `None` means closed or fresh — no network needed.
pub fn picker_needs_refresh(st: &SettingsState) -> Option<Provider> {
    st.model_picker
        .as_ref()
        .filter(|pk| pk.loading)
        .map(|pk| pk.provider)
}

/// Switch the open picker to another provider (cache first, refresh follows).
pub fn cycle_picker_provider(st: &mut SettingsState, forward: bool) -> Provider {
    let next = match st.model_picker.as_ref() {
        Some(pk) => pk.provider.cycled(forward),
        None => Provider::OpenRouter,
    };
    let field = st.model_picker.as_ref().map(|pk| pk.field);
    let remembered = field
        .map(|f| remembered_for(st, f, next))
        .unwrap_or_default();
    if let Some(pk) = st.model_picker.as_mut() {
        pk.provider = next;
        pk.query.clear();
        pk.cursor = 0;
        pk.sel = 0;
        pk.loading = !crate::llm::models::cache_fresh(next);
        let seeds = crate::llm::models::seeds_for(&st.models, next);
        pk.models = cached_ids(next, &seeds);
        pk.remembered = remembered;
    }
    next
}

/// Confirm the selection: writes the agent's provider + model, closes the
/// picker. False when there is nothing to pick.
pub fn confirm_picker(st: &mut SettingsState) -> bool {
    let chosen = st.model_picker.as_ref().and_then(|pk| {
        let items = items_of(pk);
        let matches = pk.matches_in(&items);
        matches.get(pk.sel).and_then(|&i| pk.models.get(i).cloned())
    });
    let Some(model) = chosen else {
        return false;
    };
    if let Some(pk) = st.model_picker.clone()
        && let Some(agent) = st.agent_for(pk.field)
    {
        agent.provider = pk.provider;
        agent.set_model(model);
    }
    st.model_picker = None;
    true
}

/// A click on a picker row: select, and confirm on double click (or when the
/// row was already selected).
pub fn click_picker_row(st: &mut SettingsState, index: u32, double: bool) -> Action {
    let target = index.saturating_sub(PICKER_ROW_BASE) as usize;
    let (len, already) = match st.model_picker.as_mut() {
        Some(pk) => {
            let items = items_of(pk);
            let len = pk.matches_in(&items).len();
            let already = pk.sel == target && target < len;
            if target < len {
                pk.sel = target;
            }
            (len, already)
        }
        None => return Action::None,
    };
    if len > 0 && (double || already) && confirm_picker(st) {
        st.save_action()
    } else {
        Action::None
    }
}

pub(super) fn handle_picker_key(st: &mut SettingsState, key: KeyEvent) -> Action {
    use crate::ui::input::{self, EditOpts};

    match key.code {
        KeyCode::Esc => {
            st.model_picker = None;
            Action::None
        }
        KeyCode::Enter => {
            if confirm_picker(st) {
                st.save_action()
            } else {
                Action::None
            }
        }
        KeyCode::Up
        | KeyCode::Down
        | KeyCode::Home
        | KeyCode::End
        | KeyCode::PageUp
        | KeyCode::PageDown => {
            move_picker(st, key.code);
            Action::None
        }
        KeyCode::Left | KeyCode::Right => {
            // With a query typed, arrows move the caret; on an empty query
            // they cycle the provider instead.
            let empty = st
                .model_picker
                .as_ref()
                .is_some_and(|pk| pk.query.is_empty());
            if empty {
                cycle_picker_provider(st, matches!(key.code, KeyCode::Right));
                match picker_needs_refresh(st) {
                    Some(provider) => Action::RefreshModels {
                        provider,
                        forced: false,
                    },
                    None => Action::None,
                }
            } else {
                move_caret(st, matches!(key.code, KeyCode::Right));
                Action::None
            }
        }
        // Manual revalidate, same as the automatic SWR trigger on open.
        KeyCode::Char('r') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            match st.model_picker.as_ref() {
                Some(pk) => Action::RefreshModels {
                    provider: pk.provider,
                    forced: true,
                },
                None => Action::None,
            }
        }
        _ => {
            let changed = match st.model_picker.as_mut() {
                Some(pk) => {
                    let mut cursor = pk.cursor;
                    let out = input::handle(&mut pk.query, &mut cursor, key, EditOpts::default());
                    pk.cursor = cursor;
                    !matches!(out, crate::ui::input::Edited::Ignored)
                }
                None => false,
            };
            if changed && let Some(pk) = st.model_picker.as_mut() {
                pk.sel = 0;
            }
            Action::None
        }
    }
}

fn move_caret(st: &mut SettingsState, right: bool) {
    if let Some(pk) = st.model_picker.as_mut() {
        let max = pk.query.len();
        pk.cursor = if right {
            pk.cursor.saturating_add(1).min(max)
        } else {
            pk.cursor.saturating_sub(1)
        };
    }
}

fn move_picker(st: &mut SettingsState, code: KeyCode) {
    if let Some(pk) = st.model_picker.as_mut() {
        let items = items_of(pk);
        let len = pk.matches_in(&items).len();
        if len == 0 {
            pk.sel = 0;
            return;
        }
        match code {
            KeyCode::Up => pk.sel = pk.sel.saturating_sub(1),
            KeyCode::Down => pk.sel = (pk.sel + 1).min(len - 1),
            KeyCode::Home => pk.sel = 0,
            KeyCode::End => pk.sel = len - 1,
            KeyCode::PageUp => pk.sel = pk.sel.saturating_sub(10),
            KeyCode::PageDown => pk.sel = (pk.sel + 10).min(len - 1),
            _ => {}
        }
    }
}

pub(super) fn render_picker(ui: &mut crate::ui::kit::Ui, area: Rect, st: &SettingsState) {
    use crate::ui::kit::ZoneKind;
    use crate::ui::kit::list::{self, ListState};
    use crate::ui::kit::modal::{Modal, Sizing};

    let Some(pk) = st.model_picker.as_ref() else {
        return;
    };
    let title = format!(
        "Model picker · {} · {}{}",
        agent_label(pk.field),
        pk.provider.label(),
        if pk.loading { " · refreshing…" } else { "" }
    );
    let frame = Modal::new(&title)
        .sizing(Sizing::large())
        .footer(2)
        .render(ui, area);

    let mut y = frame.body.y;
    let bottom = frame.body.y + frame.body.height;

    // Provider tabs; Left/Right cycles.
    if y < bottom {
        let mut spans = Vec::new();
        for p in Provider::ALL {
            let active = p == pk.provider;
            let style = if active {
                Style::default()
                    .fg(ui.theme.accent)
                    .bg(ui.surface())
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(ui.theme.ink_faint).bg(ui.surface())
            };
            if !spans.is_empty() {
                spans.push(Span::styled(
                    " · ",
                    Style::default().fg(ui.theme.ink_faint).bg(ui.surface()),
                ));
            }
            spans.push(Span::styled(p.label().to_string(), style));
        }
        ui.line(
            Rect {
                height: 1,
                ..frame.body
            },
            Line::from(spans),
            Style::default().bg(ui.surface()),
        );
        y += 1;
    }

    let items = items_of(pk);
    let matches = pk.matches_in(&items);
    if y < bottom {
        crate::ui::kit::picker::render_query(
            ui,
            Rect {
                y,
                height: 1,
                ..frame.body
            },
            &pk.query,
            pk.cursor,
            "filter models",
            Some(matches.len()),
        );
        y += 1;
    }
    if y < bottom {
        crate::ui::kit::card::rule(
            ui,
            Rect {
                y,
                height: 1,
                ..frame.body
            },
        );
        y += 1;
    }
    if matches.is_empty() {
        if y < bottom {
            ui.text(
                Rect {
                    y,
                    height: 1,
                    ..frame.body
                },
                "no matches",
                Style::default().fg(ui.theme.ink_faint).bg(ui.surface()),
            );
        }
    } else if y < bottom {
        let list_rect = Rect {
            y,
            height: bottom.saturating_sub(y),
            ..frame.body
        };
        let mut ls = ListState::new();
        ls.select(Some(pk.sel.min(matches.len() - 1)));
        let bg = ui.surface();
        let faint = ui.theme.ink_faint;
        list::render(
            ui,
            list_rect,
            &mut ls,
            matches.len(),
            list::Opts {
                rail: true,
                scrollbar: true,
                kind: ZoneKind::Row,
                id_base: PICKER_ROW_BASE,
            },
            |i| {
                let item = &items[matches[i]];
                let mut spans = vec![Span::styled(
                    item.label.clone(),
                    Style::default().fg(ui.theme.ink).bg(bg),
                )];
                if let Some(detail) = &item.detail {
                    spans.push(Span::styled(
                        format!("  {detail}"),
                        Style::default().fg(faint).bg(bg),
                    ));
                }
                list::Row::new(Line::from(spans))
            },
        );
    }
    crate::ui::kit::modal::footer_hint(
        ui,
        frame.footer,
        &format!(
            "  {} cached · ↵ select · Esc close · ←→ provider · ^R refresh",
            pk.models.len()
        ),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picker(field: SField, provider: Provider, models: &[&str]) -> ModelPickerState {
        ModelPickerState {
            field,
            provider,
            query: String::new(),
            cursor: 0,
            sel: 0,
            models: models.iter().map(|s| s.to_string()).collect(),
            configured: "current-model".to_string(),
            remembered: vec!["saved-model".to_string()],
            loading: false,
        }
    }

    #[test]
    fn markers_prefer_current_over_saved_over_default() {
        let pk = picker(SField::TransModel, Provider::Google, &[]);
        assert_eq!(pk.marker("current-model"), Some("current"));
        assert_eq!(pk.marker("saved-model"), Some("saved"));
        assert_eq!(pk.marker(Provider::Google.default_model()), Some("default"));
        assert_eq!(pk.marker("other"), None);
    }

    #[test]
    fn filter_narrows_the_list() {
        let mut pk = picker(
            SField::TransModel,
            Provider::OpenRouter,
            &["google/gemini-flash", "openai/gpt-5", "x"],
        );
        let items = items_of(&pk);
        assert_eq!(pk.matches_in(&items).len(), 3);
        pk.query = "gpt".to_string();
        let items = items_of(&pk);
        assert_eq!(pk.matches_in(&items).len(), 1);
    }

    #[test]
    fn only_agent_model_rows_open_the_picker() {
        assert!(is_model_row(SField::TransModel));
        assert!(is_model_row(SField::OrchModel));
        assert!(!is_model_row(SField::TransProvider));
        assert!(!is_model_row(SField::Theme));
    }
}
