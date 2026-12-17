//! Session-local inventory, visibility and live samples for the Boat dashboard.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Instant;

use crate::boat::{identity, offline, Sandbox, Usage, POLL_INTERVAL};
use crate::config::Server;
use crate::panel::Panel;
use multitop_agent::{proto::Payload, render::Snapshot};

use ratatui::backend::WindowSize;

pub(crate) struct CompactTile {
    pub(crate) min_columns: u16,
    pub(crate) max_rows: u16,
}

impl Default for CompactTile {
    fn default() -> Self {
        Self {
            min_columns: 60,
            max_rows: 7,
        }
    }
}

impl From<WindowSize> for CompactTile {
    fn from(size: WindowSize) -> Self {
        let mut tile = Self::default();
        if size.pixels.width != 0 && size.columns_rows.width != 0 {
            let columns =
                (600 * u32::from(size.columns_rows.width)).div_ceil(u32::from(size.pixels.width));
            tile.min_columns = u16::try_from(columns).unwrap_or(u16::MAX);
        }
        if size.pixels.height != 0 && size.columns_rows.height != 0 {
            let rows = 140 * u32::from(size.columns_rows.height) / u32::from(size.pixels.height);
            tile.max_rows = u16::try_from(rows).unwrap_or(u16::MAX);
        }
        tile
    }
}

// Terminal support and the animation clock belong to this session only.
pub(crate) enum Fire {
    Unavailable,
    Available(Instant),
}

impl Default for Fire {
    fn default() -> Self {
        Self::Available(Instant::now())
    }
}

#[derive(Default)]
pub struct State {
    pub(crate) ssh_servers: Vec<Server>,
    pub inventory: Vec<Sandbox>,
    pub visible: BTreeSet<String>,
    pub samples: BTreeMap<String, Instant>,
    pub(crate) usage: BTreeMap<String, Usage>,
    pub auto_clear: bool,
    pub(crate) display: Display,
    pub(crate) fire: Fire,
    pub(crate) stats_text: Option<multitop_agent::surface::Rgb>,
    pub(crate) compact_tile: CompactTile,
    pub list_open: bool,
    pub list_scroll: usize,
    pub discovery_notice: Option<String>,
    pub discovered: bool,
    pub(crate) new_high_score: Option<usize>,
    pub(crate) high_score_dismiss: std::cell::Cell<Option<ratatui::layout::Rect>>,
    dismissed: BTreeSet<String>,
    /// T3 Code catalogs from the fleet, keyed by the host that supplied each one.
    pub(crate) threads: std::sync::Arc<crate::t3::Catalogs>,
    pub(crate) process_hover: std::cell::RefCell<crate::boat_process_hover::ProcessHover>,
    /// Where the last frame drew each thing in a process table that a click
    /// acts on, and what the click does.
    pub(crate) row_clicks: std::sync::Mutex<Vec<(ratatui::layout::Rect, RowClick)>>,
    /// The groups whose processes are shown, as (panel, group). Every other
    /// group is one row: its name and totals.
    pub(crate) expanded: BTreeSet<(String, String)>,
    pub(crate) group_kill_confirm: Option<GroupKill>,
    pub(crate) group_kill_buttons: std::cell::Cell<Option<crate::ui::group_kill_modal::Buttons>>,
    pub(crate) open_link: Opener,
}

/// What a click on a group's row does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RowClick {
    /// On a thread's title: open it in T3 Code, by this link.
    Open(String),
    /// On a group's process count: show or hide its processes.
    Toggle {
        panel: String,
        group: String,
        reveal_below: bool,
    },
    /// A right click on a group row opens a confirmation.
    Kill(GroupKill),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GroupKill {
    pub(crate) panel: String,
    pub(crate) host: String,
    pub(crate) identity: String,
    pub(crate) name: String,
    pub(crate) count: u32,
    pub(crate) groups: multitop_agent::proc_terminate::Groups,
}

/// What a click on a thread does with its link. A field, so a test can watch
/// the click without launching anything.
pub(crate) struct Opener(pub(crate) fn(&str));

impl Default for Opener {
    fn default() -> Self {
        Self(crate::t3::open)
    }
}

#[derive(Clone, Copy)]
pub(crate) enum StatsPanel {
    Cpu,
    Network,
    Processes,
    Disks,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub(crate) struct Display {
    fire: bool,
    tim_fire: bool,
    pub(crate) tim_mode: bool,
    pub(crate) tim_auto_clear: bool,
    pub(crate) hide_memory: bool,
    pub(crate) compact_boats: bool,
    hide_cpu: bool,
    hide_network: bool,
    hide_processes: bool,
    hide_disks: bool,
}

impl Default for Display {
    fn default() -> Self {
        Self {
            fire: false,
            tim_fire: true,
            tim_mode: false,
            tim_auto_clear: true,
            hide_memory: false,
            compact_boats: false,
            hide_cpu: false,
            hide_network: false,
            hide_processes: false,
            hide_disks: true,
        }
    }
}

impl Display {
    const fn fire_enabled(self) -> bool {
        if self.tim_mode {
            self.tim_fire
        } else {
            self.fire
        }
    }

    pub(crate) const fn hidden(self, panel: StatsPanel) -> bool {
        match panel {
            StatsPanel::Cpu => self.hide_cpu,
            StatsPanel::Network => self.hide_network,
            StatsPanel::Processes => self.hide_processes,
            StatsPanel::Disks => self.hide_disks,
        }
    }

    pub(crate) fn toggle(&mut self, panel: StatsPanel) {
        let hidden = match panel {
            StatsPanel::Cpu => &mut self.hide_cpu,
            StatsPanel::Network => &mut self.hide_network,
            StatsPanel::Processes => &mut self.hide_processes,
            StatsPanel::Disks => &mut self.hide_disks,
        };
        *hidden = !*hidden;
    }

    pub(crate) fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| toml::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub(crate) fn save(self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent().filter(|path| !path.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(|err| err.to_string())?;
        }
        let text = toml::to_string(&self).map_err(|err| err.to_string())?;
        crate::state::write_atomic(path, &text)
    }
}

/// Stable across inventory refreshes and Boat state changes.
pub(crate) fn panel_key(server: &Server) -> Cow<'_, str> {
    if let Some(id) = identity(&server.host) {
        Cow::Borrowed(id)
    } else if crate::ssh::is_local(server) {
        Cow::Borrowed("localhost")
    } else {
        Cow::Owned(format!("ssh:{}:{}", server.target(), server.port))
    }
}

impl State {
    fn running_count(&self) -> usize {
        self.inventory
            .iter()
            .filter(|boat| boat.is_running())
            .count()
    }

    pub(crate) fn toggle_fire(&mut self) {
        let Fire::Available(started) = &mut self.fire else {
            return;
        };
        let enabled = if self.display.tim_mode {
            &mut self.display.tim_fire
        } else {
            &mut self.display.fire
        };
        *enabled = !*enabled;
        if *enabled {
            *started = Instant::now();
        }
    }

    pub(crate) fn fire(&self) -> Option<(usize, Instant)> {
        let Fire::Available(started) = self.fire else {
            return None;
        };
        if !self.display.fire_enabled() {
            return None;
        }
        let running = self.running_count();
        (running > 4).then_some((running, started))
    }

    fn showing_stats(&self, app: &crate::app::App) -> bool {
        !self.list_open
            && app
                .panels
                .first()
                .is_some_and(|panel| panel.mode == crate::panel::Mode::Monitor)
    }

    pub(crate) fn showing_tim_stats(&self, app: &crate::app::App) -> bool {
        self.display.tim_mode && self.showing_stats(app)
    }

    pub(crate) const fn auto_clear_enabled(&self) -> bool {
        if self.display.tim_mode {
            self.display.tim_auto_clear
        } else {
            self.auto_clear
        }
    }

    pub(crate) const fn toggle_auto_clear(&mut self) {
        if self.display.tim_mode {
            self.display.tim_auto_clear = !self.display.tim_auto_clear;
        } else {
            self.auto_clear = !self.auto_clear;
        }
    }

    pub(crate) fn is_compact_boat(&self, app: &crate::app::App, panel: &Panel) -> bool {
        !self.display.tim_mode
            && self.display.compact_boats
            && panel.mode == crate::panel::Mode::Monitor
            && identity(&panel.server.host).is_some()
            && self.showing_stats(app)
    }

    pub(crate) fn new(ssh_servers: Vec<Server>) -> Self {
        Self {
            ssh_servers,
            ..Self::default()
        }
    }

    pub fn select(&mut self, inventory: Vec<Sandbox>) -> Vec<Server> {
        self.inventory = inventory;
        self.discovered = true;
        self.usage.retain(|id, _| {
            self.inventory
                .iter()
                .any(|boat| &boat.id == id && boat.is_running())
        });
        self.visible
            .retain(|id| self.inventory.iter().any(|boat| &boat.id == id));
        self.dismissed.retain(|id| {
            self.inventory
                .iter()
                .any(|boat| &boat.id == id && !boat.is_running())
        });
        self.samples.retain(|id, _| {
            id == "localhost"
                || self
                    .ssh_servers
                    .iter()
                    .any(|server| panel_key(server) == id.as_str())
                || self
                    .inventory
                    .iter()
                    .any(|boat| &boat.id == id && boat.is_running())
        });
        for boat in &self.inventory {
            if boat.is_running() {
                self.visible.insert(boat.id.clone());
            }
        }
        if self.auto_clear_enabled() {
            self.clear_dead();
        }
        self.servers()
    }

    /// What a click at `(x, y)` on the last frame does, if it landed on a
    /// group's row.
    pub(crate) fn row_click_at(&self, x: u16, y: u16, right: bool) -> Option<RowClick> {
        let clicks = self.row_clicks.lock().ok()?;
        clicks
            .iter()
            .find(|(area, action)| {
                right == matches!(action, RowClick::Kill(_))
                    && area.contains(ratatui::layout::Position { x, y })
            })
            .map(|(_, click)| click.clone())
    }

    /// Toggle a group and return whether it is now expanded.
    pub(crate) fn toggle_group(&mut self, panel: String, group: String) -> bool {
        let key = (panel, group);
        if self.expanded.remove(&key) {
            return false;
        }
        self.expanded.insert(key)
    }

    pub fn dismiss(&mut self, id: &str) {
        self.visible.remove(id);
        self.dismissed.insert(id.to_owned());
    }

    pub fn clear_dead(&mut self) {
        for boat in self.inventory.iter().filter(|boat| boat.is_dead()) {
            self.visible.remove(&boat.id);
            self.dismissed.insert(boat.id.clone());
        }
    }

    pub fn list_rows(&self) -> impl Iterator<Item = &Sandbox> {
        let shown = || {
            self.inventory
                .iter()
                .filter(|boat| !self.dismissed.contains(&boat.id))
        };
        shown()
            .filter(|boat| !boat.is_dead())
            .chain(shown().filter(|boat| boat.is_dead()))
    }

    pub fn servers(&self) -> Vec<Server> {
        std::iter::once(crate::boat::local_server())
            .chain(self.ssh_servers.iter().cloned())
            .chain(
                self.list_rows()
                    .filter(|boat| self.visible.contains(&boat.id))
                    .map(Sandbox::server),
            )
            .collect()
    }

    pub(crate) fn fresh_sample<'a>(&self, panel: &'a Panel) -> Option<&'a Snapshot> {
        if offline(&panel.server.host)
            || self
                .samples
                .get(panel_key(&panel.server).as_ref())
                .is_none_or(|at| at.elapsed() > POLL_INTERVAL)
        {
            return None;
        }
        match panel.last_monitor.as_ref()? {
            Payload::Monitor(snapshot) => Some(snapshot),
            _ => None,
        }
    }
}

/// Compute from fresh samples only, weighted by each reporting VM's core count.
/// Missing hosts are named as missing coverage rather than counted as idle.
#[must_use]
pub fn summary(app: &crate::app::App) -> String {
    let Some(state) = &app.boat else {
        return String::new();
    };
    let running = state.running_count();
    let hidden = state
        .inventory
        .iter()
        .filter(|boat| boat.is_dead() && !state.visible.contains(&boat.id))
        .count();
    let mut weighted = 0.0;
    let mut cores = 0_u32;
    let mut reporting = 0;
    for panel in &app.panels {
        if identity(&panel.server.host).is_none() {
            continue;
        }
        if let Some(snap) = state.fresh_sample(panel) {
            if !snap.cpu_pct.is_finite() {
                continue;
            }
            let count = u32::try_from(snap.cores.len()).unwrap_or(u32::MAX).max(1);
            weighted = snap.cpu_pct.mul_add(f64::from(count), weighted);
            cores = cores.saturating_add(count);
            reporting += 1;
        }
    }
    let cpu = if cores == 0 {
        "--".into()
    } else {
        format!("{:.1}%", weighted / f64::from(cores))
    };
    let auto = if state.auto_clear_enabled() {
        "on"
    } else {
        "off"
    };
    let view = if state.list_open { "l grid" } else { "l list" };
    let hidden = if state.list_open || hidden == 0 {
        String::new()
    } else {
        format!(" | {hidden} stopped hidden")
    };
    let memory = if state.display.hide_memory {
        "m show mem"
    } else {
        "m hide mem"
    };
    let disk_key = if state.display.hidden(StatsPanel::Disks) {
        "show"
    } else {
        "hide"
    };
    let tim = if state.display.tim_mode { "on" } else { "off" };
    let fire = match state.fire {
        Fire::Unavailable => "unavailable",
        Fire::Available(_) if state.display.fire_enabled() => "on",
        Fire::Available(_) => "off",
    };
    let controls = if state.showing_tim_stats(app) {
        String::new()
    } else {
        format!("  {memory}  d {disk_key} disks")
    };
    let compact = if state.showing_stats(app) && !state.display.tim_mode {
        if state.display.compact_boats {
            "  b full boats"
        } else {
            "  b compact boats"
        }
    } else {
        ""
    };
    format!("{view}  f fire {fire}  F fetch  t Timmy {tim}  T theme  c clear  C auto {auto}{compact}{controls}  G graphs  s stats | {running} up | Fleet CPU {cpu} ({reporting}/{running} reporting){hidden} | / filter  q quit")
}
