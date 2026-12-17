//! Periodic Boat discovery and identity-preserving panel reconciliation.

use std::path::Path;

use crate::app::App;
use crate::boat::Sandbox;
use crate::boat_fleet::{panel_key, State, StatsPanel};
use crate::config::Server;
use crate::panel::{Mode, Panel};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};

mod feed;
mod high_score;
pub(super) use feed::{next, Feed};

const STALE: &str = "Boat discovery unavailable; fleet state may be stale: ";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum View {
    List,
    #[default]
    Graphs,
    Stats,
}

impl View {
    pub fn current(app: &App) -> Option<Self> {
        if app.boat.as_ref()?.list_open {
            return Some(Self::List);
        }
        match app.panels.first()?.mode {
            Mode::Graphs => Some(Self::Graphs),
            Mode::Monitor => Some(Self::Stats),
            _ => None,
        }
    }

    pub fn load(path: &Path) -> Self {
        match std::fs::read_to_string(path).as_deref().map(str::trim) {
            Ok("list") => Self::List,
            Ok("stats") => Self::Stats,
            _ => Self::Graphs,
        }
    }

    pub fn save(self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent).map_err(|err| err.to_string())?;
        }
        let value = match self {
            Self::List => "list\n",
            Self::Graphs => "graphs\n",
            Self::Stats => "stats\n",
        };
        crate::state::write_atomic(path, value)
    }
}

/// Returns true only when the monitor task list must be restarted. A failed
/// discovery keeps the last inventory; a successful one clears the stale note.
pub(super) fn reconcile(app: &mut App, update: Result<Vec<Sandbox>, String>) -> bool {
    let Some(state) = &mut app.boat else {
        return false;
    };
    let servers = match update {
        Ok(inventory) => {
            state.discovery_notice = None;
            state.select(inventory)
        }
        Err(error) => {
            let message = format!("{STALE}{error}");
            state.discovery_notice = Some(message.clone());
            for p in &mut app.panels {
                p.notes.retain(|n| !n.starts_with(STALE));
                p.note(message.clone());
            }
            return false;
        }
    };
    for p in &mut app.panels {
        p.notes.retain(|n| !n.starts_with(STALE));
    }
    rebuild_panels(app, servers)
}

fn rebuild_panels(app: &mut App, servers: Vec<Server>) -> bool {
    if app.panels.iter().map(|p| &p.server).eq(servers.iter()) {
        return false;
    }
    // User-started upgrades retain their task ownership until complete.
    if app.upgrades_in_flight() {
        return false;
    }
    let selected = app
        .panels
        .get(app.selected_panel)
        .map(|p| panel_key(&p.server).into_owned());
    let focused = app
        .focused_panel
        .and_then(|i| app.panels.get(i))
        .map(|p| panel_key(&p.server).into_owned());
    app.panels_epoch += 1;
    let generation = app.panels.iter().map(|p| p.gen).max().unwrap_or(0) + 1;
    // View switches apply to the fleet. The permanent local tile keeps that
    // choice even when the selected boat stops and shows its offline status.
    let fleet_mode = app
        .panels
        .iter()
        .find(|p| crate::ssh::is_local(&p.server))
        .or_else(|| {
            app.panels
                .iter()
                .find(|p| !crate::boat::offline(&p.server.host))
        })
        .map_or(Mode::Monitor, |p| match p.mode {
            Mode::Fetch => Mode::Fetch,
            mode => mode.for_startup(),
        });
    let mut old = std::mem::take(&mut app.panels);
    for server in servers {
        let key = panel_key(&server);
        let previous = old.iter().position(|p| panel_key(&p.server) == key);
        let mut panel = previous.map_or_else(|| Panel::new(server.clone()), |i| old.remove(i));
        let changed = panel.server.host != server.host;
        if changed {
            panel.last_fetch = None;
        }
        panel.server = server;
        panel.gen = generation;
        panel.mode = if fleet_mode == Mode::Fetch || previous.is_none() || changed {
            fleet_mode
        } else {
            panel.mode.for_startup()
        };
        panel.last_upgrade.set_cap(app.upgrade_history_lines);
        if crate::boat::offline(&panel.server.host) {
            panel.last_monitor = None;
            panel.last_frame = None;
            panel.mode = Mode::Monitor;
            panel.show_body(["Not running. No SSH connection or automatic resume.".into()]);
        } else if changed {
            panel.last_monitor = None;
            panel.last_frame = None;
            panel.show_body([if panel.mode == Mode::Fetch {
                "Fetching system info…".into()
            } else {
                "Connecting to Boat…".into()
            }]);
        } else if previous.is_none() && panel.mode == Mode::Fetch {
            panel.show_body(["Fetching system info…".into()]);
        }
        app.panels.push(panel);
    }
    let position = |key: &str| app.panels.iter().position(|p| panel_key(&p.server) == key);
    app.selected_panel = selected.as_deref().and_then(position).unwrap_or(0);
    app.focused_panel = focused.as_deref().and_then(position);
    true
}

fn toggle_tim_mode(app: &mut App, in_stats_view: bool) {
    let Some(state) = &mut app.boat else {
        return;
    };
    state.display.tim_mode = !state.display.tim_mode;
    if !state.display.tim_mode {
        return;
    }
    state.list_open = false;
    if state.auto_clear_enabled() {
        state.clear_dead();
        let servers = state.servers();
        rebuild_panels(app, servers);
    }
    if !in_stats_view {
        let _ = app.switch_stats();
    }
}

pub(super) fn high_score_keys(key: KeyEvent, app: &mut App) -> bool {
    if app.visible_boat_high_score().is_none() {
        return false;
    }
    match key.code {
        KeyCode::Esc | KeyCode::Enter => {
            if let Some(state) = &mut app.boat {
                state.new_high_score = None;
            }
        }
        KeyCode::Char('q' | 'Q') => app.request_quit(),
        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => app.request_quit(),
        _ => {}
    }
    true
}

/// Boat-specific keys. Run after text entry and confirmation have had a turn.
pub(super) fn keys(key: KeyEvent, app: &mut App, dims: (u16, u16)) -> bool {
    let in_stats_view = View::current(app) == Some(View::Stats);
    let Some(state) = &mut app.boat else {
        return false;
    };
    if key.code == KeyCode::Char('f') && key.modifiers.is_empty() {
        state.fire_started = state.fire_started.is_none().then(std::time::Instant::now);
        return true;
    }
    if key.code == KeyCode::Char('t') && key.modifiers.is_empty() {
        toggle_tim_mode(app, in_stats_view);
        return true;
    }
    if key.modifiers.is_empty() {
        if in_stats_view
            && state.display.tim_mode
            && matches!(key.code, KeyCode::Char('b' | 'm' | 'd' | '1'..='4'))
        {
            return true;
        }
        if key.code == KeyCode::Char('m') {
            state.display.hide_memory = !state.display.hide_memory;
            app.rerender_all(dims);
            return true;
        }
        if key.code == KeyCode::Char('d') {
            state.display.toggle(StatsPanel::Disks);
            return true;
        }
        if in_stats_view {
            if key.code == KeyCode::Char('b') {
                state.display.compact_boats = !state.display.compact_boats;
                return true;
            }
            let panel = match key.code {
                KeyCode::Char('1') => Some(StatsPanel::Cpu),
                KeyCode::Char('2') => {
                    state.display.hide_memory = !state.display.hide_memory;
                    return true;
                }
                KeyCode::Char('3') => Some(StatsPanel::Network),
                KeyCode::Char('4') => Some(StatsPanel::Processes),
                _ => None,
            };
            if let Some(panel) = panel {
                state.display.toggle(panel);
                return true;
            }
        }
    }
    if matches!(key.code, KeyCode::Char('c' | 'C'))
        && !key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
    {
        if key.code == KeyCode::Char('C') {
            state.toggle_auto_clear();
        }
        if key.code == KeyCode::Char('c') || state.auto_clear_enabled() {
            state.clear_dead();
            let servers = state.servers();
            rebuild_panels(app, servers);
        }
        return true;
    }
    if matches!(key.code, KeyCode::Char('l' | 'L')) {
        state.list_open = !state.list_open;
        state.list_scroll = 0;
        app.focused_panel = None;
        return true;
    }
    if !state.list_open {
        return false;
    }
    list_key(key, state, app.filter_query.trim().is_empty())
}

fn list_key(key: KeyEvent, state: &mut State, filter_is_empty: bool) -> bool {
    match key.code {
        _ if super::handle_key::is_fetch_key(key) => {
            state.list_open = false;
            return false;
        }
        KeyCode::Char('D' | 'd')
            if key.modifiers == KeyModifiers::SHIFT
                || (key.code == KeyCode::Char('D') && key.modifiers.is_empty()) =>
        {
            state.list_open = false;
            return false;
        }
        KeyCode::Char('g' | 'G' | 's' | 'S') => {
            state.list_open = false;
            return false;
        }
        KeyCode::Esc if filter_is_empty => state.list_open = false,
        KeyCode::Up | KeyCode::Char('k' | 'K') => {
            state.list_scroll = state.list_scroll.saturating_sub(1);
        }
        KeyCode::Down | KeyCode::Char('j' | 'J') => {
            state.list_scroll = state.list_scroll.saturating_add(1);
        }
        KeyCode::PageUp => state.list_scroll = state.list_scroll.saturating_sub(15),
        KeyCode::PageDown => state.list_scroll = state.list_scroll.saturating_add(15),
        KeyCode::Home => state.list_scroll = 0,
        KeyCode::End => state.list_scroll = usize::MAX,
        KeyCode::Esc | KeyCode::Char('/' | 'q' | 'Q' | 't' | 'T') => return false,
        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => return false,
        _ => {}
    }
    true
}

/// The list scrolls independently. A click in the grid can dismiss a dead tile.
pub(super) fn handle_mouse(app: &mut App, mouse: MouseEvent, size: Option<(u16, u16)>) -> bool {
    use crossterm::event::MouseButton;
    let high_score_visible = app.visible_boat_high_score().is_some();
    let Some(state) = &mut app.boat else {
        return false;
    };
    let pointer = ratatui::layout::Position::new(mouse.column, mouse.row);
    state.process_hover.get_mut().pointer = Some(pointer);
    if high_score_visible {
        if mouse.kind == MouseEventKind::Down(MouseButton::Left)
            && state
                .high_score_dismiss
                .get()
                .is_some_and(|area| area.contains(pointer))
        {
            state.new_high_score = None;
        }
        return true;
    }
    if state.list_open {
        match mouse.kind {
            MouseEventKind::ScrollUp => state.list_scroll = state.list_scroll.saturating_sub(3),
            MouseEventKind::ScrollDown => state.list_scroll = state.list_scroll.saturating_add(3),
            _ => {}
        }
        return true;
    }
    let right = mouse.kind == MouseEventKind::Down(MouseButton::Right);
    if !right && mouse.kind != MouseEventKind::Down(MouseButton::Left) {
        return false;
    }
    if app.active_confirm().is_some()
        || app.overlay != crate::app::Overlay::None
        || app.password_manager.is_some()
    {
        return true;
    }
    let state = app.boat.as_mut().expect("Boat mode checked above");
    match state.row_click_at(mouse.column, mouse.row, right) {
        Some(crate::boat_fleet::RowClick::Kill(mut target)) => {
            state.threads.include_group_sources(
                &target.panel,
                &target.identity,
                &mut target.groups,
            );
            state.group_kill_confirm = Some(target);
            return true;
        }
        Some(crate::boat_fleet::RowClick::Open(link)) => {
            (state.open_link.0)(&link);
            return true;
        }
        Some(crate::boat_fleet::RowClick::Toggle {
            panel,
            group,
            reveal_below,
        }) => {
            let reveal = reveal_below
                .then(|| {
                    app.panels
                        .iter()
                        .position(|p| panel_key(&p.server) == panel)
                })
                .flatten();
            let expanded = state.toggle_group(panel, group);
            if let Some(index) = reveal.filter(|_| expanded) {
                app.scroll_panel_down(index, 1);
            }
            return true;
        }
        None => {}
    }
    if right {
        return false;
    }
    let Some((w, h)) = size else { return false };
    let Some(i) = super::event_loop::visible_panel_at_pos(
        app,
        mouse.column,
        mouse.row,
        ratatui::layout::Rect::new(0, 0, w, h),
    ) else {
        return false;
    };
    let host = &app.panels[i].server.host;
    if !crate::boat::offline(host) {
        return false;
    }
    let Some(id) = crate::boat::identity(host) else {
        return false;
    };
    let Some(state) = &mut app.boat else {
        return false;
    };
    state.dismiss(id);
    let servers = state.servers();
    rebuild_panels(app, servers)
}

#[cfg(test)]
#[path = "boat_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "boat_thread_tests.rs"]
mod thread_tests;
