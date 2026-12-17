//! Boat tiles. Structured samples supply the visual layout; errors and other
//! views still pass through the existing notice/scrollback composer.

use crate::{
    app::App,
    boat,
    boat_fleet::{Display, StatsPanel},
    history::{History, Series},
    panel::Mode,
};
use multitop_agent::{fmt::fmt_size, proto::Payload, render::Snapshot};
use ratatui::{
    layout::Rect,
    text::Line,
    widgets::{Block, Paragraph, Wrap},
    Frame,
};

use super::{fleet_stats::fmt_memory, meters, windowing::pane_lines};

/// `None` leaves ordinary SSH mode on its original renderer.
pub fn draw(f: &mut Frame, app: &App, index: usize, area: Rect) -> Option<usize> {
    let panel = &app.panels[index];
    let pal = app.current_theme();
    let state = app.boat.as_ref()?;
    let snapshot = state.fresh_sample(panel);
    let offline = boat::offline(&panel.server.host);
    let compact = state.is_compact_boat(app, panel);
    let tim = state.display.tim_mode && panel.mode == Mode::Monitor;
    let graphs = (panel.mode == Mode::Graphs || compact) && !offline;
    let sandbox = boat::identity(&panel.server.host)
        .filter(|_| graphs || tim)
        .and_then(|id| state.inventory.iter().find(|sandbox| sandbox.id == id));
    let graph_title = sandbox.map(boat::Sandbox::title);
    let name = graph_title
        .as_deref()
        .or(panel.server.name.as_deref())
        .unwrap_or(&panel.server.host);
    let swap = snapshot
        .filter(|_| !state.display.hide_memory && !tim)
        .map(|snap| swap_label(snap, panel.mode));
    let suffix = if snapshot.is_none() && panel.last_monitor.is_some() && !offline {
        " | no live sample".into()
    } else {
        swap.as_deref()
            .filter(|_| !graphs)
            .map_or_else(String::new, |swap| format!(" | {swap}"))
    };
    let name = crate::layout::fit_banner(
        "",
        name,
        usize::from(area.width).saturating_sub(suffix.chars().count() + 4),
    );
    let title = format!(" {name}{suffix} ");
    let mut border = meters::block(title, &pal);
    if index == app.selected_panel {
        border = border.border_style(meters::style(pal.primary()));
    }
    let inner = border.inner(area);
    f.render_widget(border, area);
    if offline {
        super::dead::draw(f, inner, &pal);
        return Some(0);
    }
    if graphs && !panel.history.is_empty() {
        let content = metric_area(f, panel, inner, &pal, snapshot.is_none());
        draw_graphs(
            f,
            panel,
            content,
            &pal,
            app.graph_zoom,
            state.display,
            GraphDetails {
                size: sandbox.map(|sandbox| super::boat_list::size_label(sandbox.size())),
                swap: swap.as_deref(),
                compact,
            },
        );
        return Some(0);
    }
    if let Some(snap) = snapshot.filter(|_| !graphs && panel.mode == Mode::Monitor) {
        return Some(draw_monitor(f, panel, snap, inner, &pal, state));
    }
    if matches!(panel.mode, Mode::Monitor | Mode::Graphs) {
        let status = panel
            .last_frame
            .as_ref()
            .filter(|lines| lines.len() <= 2)
            .or_else(|| (panel.view.len() <= 2).then_some(&panel.view));
        let mut lines = status.map_or_else(
            || vec!["Waiting for fresh metrics.".into()],
            |lines| lines.iter().skip(1).cloned().collect(),
        );
        lines.extend(panel.notes.iter().cloned());
        f.render_widget(
            Paragraph::new(crate::ansi::to_text(&lines)).wrap(Wrap { trim: false }),
            inner,
        );
        return Some(0);
    }
    let scroll = if panel.mode == Mode::Fetch {
        panel.scroll_offset
    } else {
        0
    };
    let (lines, offset) = pane_lines(
        app,
        index,
        usize::from(inner.height) + 1,
        usize::from(inner.width),
        scroll,
    );
    // The outer frame owns the title; pane_lines' placeholder row is omitted.
    let body: Vec<_> = lines.into_iter().skip(1).collect();
    f.render_widget(Paragraph::new(crate::ansi::to_text(&body)), inner);
    Some(offset)
}

fn swap_label(snap: &Snapshot, mode: Mode) -> String {
    let format_size = if mode == Mode::Monitor {
        fmt_memory
    } else {
        fmt_size
    };
    snap.swap.map_or_else(
        || "SWAP unavailable".into(),
        |usage| {
            format!(
                "SWAP {}/{}",
                format_size(usage.used),
                format_size(usage.total)
            )
        },
    )
}

fn draw_monitor(
    f: &mut Frame,
    panel: &crate::panel::Panel,
    snap: &Snapshot,
    area: Rect,
    pal: &multitop_agent::palette_view::PaletteView,
    state: &crate::boat_fleet::State,
) -> usize {
    let content = metric_area(f, panel, area, pal, false);
    if state.display.tim_mode {
        super::fleet_tim::draw(f, snap, &panel.history, content, pal, state.stats_text);
        0
    } else {
        super::fleet_stats::draw(f, panel, snap, content, pal, state)
    }
}

/// Notices take fixed space from the plots instead of turning the entire tile
/// back into a scrolling cached text frame.
fn metric_area(
    f: &mut Frame,
    panel: &crate::panel::Panel,
    area: Rect,
    pal: &multitop_agent::palette_view::PaletteView,
    stale: bool,
) -> Rect {
    let mut notes = panel.notes.clone();
    if stale {
        // Connection/status frames carry at most a body line plus row zero.
        // Longer last_frame values are old metric frames, not diagnostics.
        let errors = panel.last_frame.as_ref().filter(|lines| lines.len() <= 2);
        if let Some(errors) = errors {
            notes.extend(errors.iter().skip(1).cloned());
        } else {
            notes.push("Waiting for fresh metrics; showing previous history.".into());
        }
    }
    let lines: Vec<_> = notes
        .iter()
        .flat_map(|note| {
            crate::layout::wrap_words(
                &multitop_agent::color::strip_ansi(note),
                usize::from(area.width),
            )
        })
        .collect();
    let budget = (area.height / 3).max(1).min(area.height.saturating_sub(2));
    let height = u16::try_from(lines.len()).unwrap_or(u16::MAX).min(budget);
    let (content, notice_area) = meters::split_y(area, area.height.saturating_sub(height));
    f.render_widget(
        Paragraph::new(lines.join("\n")).style(meters::style(pal.meter_mid())),
        notice_area,
    );
    content
}

/// Prefer I/O pressure. Capacity is labeled explicitly when it is the fallback.
pub(super) fn disk_metric<'a>(
    snapshot: Option<&Snapshot>,
    history: &'a History,
) -> (String, Option<&'a Series>) {
    let Some(snapshot) = snapshot else {
        return ("I/O unavailable".into(), None);
    };
    match (snapshot.io_pressure, snapshot.disk.total) {
        (Some(pressure), _) => (
            format!("I/O {:.0}% (10s)", pressure.some_avg10),
            Some(&history.io_pressure),
        ),
        (None, 0) => ("I/O unavailable".into(), None),
        (None, _) => (
            format!("Disk space {:.0}%", snapshot.disk.pct),
            Some(&history.disk),
        ),
    }
}

#[derive(Clone, Copy)]
struct GraphDetails<'a> {
    size: Option<&'a str>,
    swap: Option<&'a str>,
    compact: bool,
}

fn draw_graphs(
    f: &mut Frame,
    panel: &crate::panel::Panel,
    area: Rect,
    pal: &multitop_agent::palette_view::PaletteView,
    zoom: u8,
    display: Display,
    details: GraphDetails<'_>,
) {
    let history = &panel.history;
    let snapshot = match panel.last_monitor.as_ref() {
        Some(Payload::Monitor(reading)) => Some(reading),
        _ => None,
    };
    let (disk_title, disk_series) = disk_metric(snapshot, history);
    let metrics = [
        (
            !details.compact || !display.hidden(StatsPanel::Cpu),
            format!("CPU {:.0}%", history.cpu.latest().unwrap_or_default()),
            Some(&history.cpu),
            details.size,
        ),
        (
            !display.hide_memory,
            format!("MEM {:.0}%", history.mem.latest().unwrap_or_default()),
            Some(&history.mem),
            details.swap,
        ),
        (
            !details.compact && !display.hidden(StatsPanel::Disks),
            disk_title,
            disk_series,
            None,
        ),
    ];
    let visible = metrics.into_iter().filter(|(show, ..)| *show);
    let count = u16::try_from(visible.clone().count()).unwrap_or(1);
    let columns = details.compact && area.height < count && area.width >= 12 * count;
    if area.height < count && !columns {
        let summary = visible
            .map(|(_, title, ..)| title)
            .collect::<Vec<_>>()
            .join("  ");
        f.render_widget(
            Paragraph::new(summary).style(meters::style(pal.primary())),
            area,
        );
        return;
    }
    // A compact tile can have only one row per metric. Put the title beside
    // its plot when stacking titles over plots would use up those rows.
    let inline = details.compact && area.height < if columns { 2 } else { count * 2 };
    let mut remaining = area;
    for ((_, title, series, detail), sections) in visible.zip((1..=count).rev()) {
        let (rect, leftover) = if columns {
            meters::split_x(remaining, remaining.width.div_ceil(sections))
        } else {
            meters::split_y(remaining, remaining.height.div_ceil(sections))
        };
        remaining = leftover;
        let title = format!(" {title} ");
        let plot = if inline {
            let width = rect.width;
            let extra = detail.map(|detail| format!("{title}· {detail} "));
            let title = extra
                .filter(|title| Line::from(title.as_str()).width() + 8 <= usize::from(width))
                .unwrap_or(title);
            let title_width = u16::try_from(Line::from(title.as_str()).width()).unwrap_or(width);
            let (label, plot) = meters::split_x(rect, title_width);
            f.render_widget(
                Paragraph::new(title).style(meters::style(pal.primary())),
                label,
            );
            plot
        } else {
            draw_graph_heading(f, rect, title, detail, pal)
        };
        if let Some(series) = series.filter(|_| !plot.is_empty()) {
            let samples = meters::samples(series, plot.width, zoom);
            meters::plot(f, plot, &samples, pal);
        }
    }
}

fn draw_graph_heading(
    f: &mut Frame,
    rect: Rect,
    title: String,
    detail: Option<&str>,
    pal: &multitop_agent::palette_view::PaletteView,
) -> Rect {
    let framed = rect.height >= 3;
    let title = Line::from(title);
    let detail = detail
        .map(|detail| Line::from(format!(" {detail} ")).right_aligned())
        .filter(|detail| {
            let available = usize::from(rect.width).saturating_sub(usize::from(framed) * 2);
            title.width() + detail.width() < available
        });
    let mut block = if framed {
        meters::block(title, pal)
    } else {
        Block::new()
            .title_top(title)
            .title_style(meters::style(pal.primary()))
    };
    if let Some(detail) = detail {
        block = block.title_top(detail);
    }
    let plot = block.inner(rect);
    f.render_widget(block, rect);
    plot
}
