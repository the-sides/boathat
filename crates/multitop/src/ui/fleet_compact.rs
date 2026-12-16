//! A fixed metric summary for short tiles; only the process table below it
//! receives the panel's scroll offset.

use crate::{
    boat_fleet::{Display, StatsPanel},
    panel::Panel,
};
use multitop_agent::{fmt::fmt_rate, render::Snapshot};
use ratatui::{
    layout::{Alignment, Rect},
    text::Line,
    widgets::Paragraph,
    Frame,
};

use super::fleet_stats::fmt_memory;
use super::fleet_stats_style::{StatsStyle, CPU, SWAP, USED};
use super::meters::{split_x, split_y};

const LABEL_WIDTH: u16 = 10;
const VALUES_WIDTH: u16 = 27;
const MIN_BAR_WIDTH: u16 = 4;

pub fn draw(
    f: &mut Frame,
    panel: &Panel,
    snap: &Snapshot,
    area: Rect,
    style: StatsStyle,
    state: &crate::boat_fleet::State,
) -> usize {
    let display = state.display;
    let lower = draw_meters(f, snap, area, style, Some(display), 0);
    let process_rows = if display.hidden(StatsPanel::Processes) {
        0
    } else {
        3
    };
    let disk_height = if display.hidden(StatsPanel::Disks) {
        0
    } else {
        lower.height.saturating_sub(process_rows).clamp(1, 4)
    };
    let (disk, processes) = split_y(lower, disk_height);
    if !disk.is_empty() {
        super::fleet_stats::draw_disk(f, panel, snap, disk, style);
    }
    if display.hidden(StatsPanel::Processes) {
        0
    } else {
        super::fleet_stats::draw_processes(f, panel, snap, processes, style, state)
    }
}

/// Timmy mode uses the same meters, with CPU, memory and swap fixed in place.
/// Reserve room for its status even when the tile is too short for all three.
pub(super) fn draw_meters(
    f: &mut Frame,
    snap: &Snapshot,
    area: Rect,
    style: StatsStyle,
    display: Option<Display>,
    reserve_rows: u16,
) -> Rect {
    let swap_values = snap.swap.map_or_else(
        || "unavailable".into(),
        |usage| format!("{} / {}", fmt_memory(usage.used), fmt_memory(usage.total)),
    );
    let memory_values = format!(
        "{} / {}",
        fmt_memory(snap.mem.used),
        fmt_memory(snap.mem.total)
    );
    let preferred_width = if display.is_some() {
        VALUES_WIDTH
    } else {
        u16::try_from(memory_values.len().max(swap_values.len()))
            .unwrap_or(VALUES_WIDTH)
            .saturating_add(1)
    };
    let metrics = [
        (
            display.is_none_or(|display| !display.hidden(StatsPanel::Cpu)),
            "CPU",
            Some(snap.cpu_pct),
            String::new(),
            CPU,
        ),
        (
            display.is_none_or(|display| !display.hide_memory),
            "MEM",
            Some(snap.mem.pct),
            memory_values,
            USED,
        ),
        (
            display.is_none_or(|display| !display.hide_memory),
            "SWAP",
            snap.swap.map(|usage| usage.pct),
            swap_values,
            SWAP,
        ),
        (
            display.is_some_and(|display| !display.hidden(StatsPanel::Network)),
            "NET",
            None,
            format!("↑ {} ↓ {}", fmt_rate(snap.tx_rate), fmt_rate(snap.rx_rate)),
            CPU,
        ),
    ];
    let visible = metrics.into_iter().filter(|(show, ..)| *show);
    let row_count = u16::try_from(visible.clone().count()).unwrap_or(0);
    let (summary, lower) = split_y(
        area,
        row_count.min(area.height.saturating_sub(reserve_rows)),
    );
    for ((_, name, pct, values, colors), y) in visible.zip(summary.y..summary.bottom()) {
        let row = Rect {
            y,
            height: 1,
            ..summary
        };
        let (label, rest) = split_x(row, LABEL_WIDTH);
        let label_text = pct.map_or_else(|| name.to_owned(), |pct| format!("{name} {pct:>3.0}%"));
        f.render_widget(Paragraph::new(label_text).style(style.text()), label);
        let value_width = preferred_width.min(rest.width.saturating_sub(MIN_BAR_WIDTH));
        let (bar, value) = split_x(rest, rest.width - value_width);
        let meter = pct.map_or_else(Line::default, |pct| style.meter(pct, bar.width, colors));
        f.render_widget(Paragraph::new(meter), bar);
        f.render_widget(
            Paragraph::new(values)
                .alignment(Alignment::Right)
                .style(style.text()),
            value,
        );
    }
    lower
}
