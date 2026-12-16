//! Timmy mode keeps the metrics fixed and uses leftover space for context.

use multitop_agent::{
    consts::{CPU_HIGH_PCT, DISK_HIGH_PCT, MEM_HIGH_PCT},
    palette_view::PaletteView,
    render::Snapshot,
    surface::Rgb,
};
use ratatui::{
    layout::Rect,
    style::Modifier,
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};

use crate::history::{History, Series};

use super::{fleet_compact, fleet_stats_style::StatsStyle, meters};

const SUSTAINED_SAMPLES: usize = 3;
const IO_BUSY_PCT: f64 = 20.0;
const TREND_SAMPLES: usize = 30;
const TREND_LABEL_WIDTH: u16 = 13;
const MIN_TREND_WIDTH: u16 = 12;

struct Signal<'a> {
    reason: String,
    label: &'static str,
    series: &'a Series,
    low_disk: bool,
}

fn signals<'a>(snap: &Snapshot, history: &'a History) -> impl Iterator<Item = Signal<'a>> {
    let io = snap.io_pressure.map(|value| f64::from(value.some_avg10));
    [
        (snap.disk.total > 0 && snap.disk.pct >= DISK_HIGH_PCT).then(|| Signal {
            reason: format!("Disk {:.0}% free", 100.0 - snap.disk.pct),
            label: "Disk trend",
            series: &history.disk,
            low_disk: true,
        }),
        io.filter(|&pct| pct >= IO_BUSY_PCT).map(|pct| Signal {
            reason: format!("I/O wait {pct:.0}%"),
            label: "I/O trend",
            series: &history.io_pressure,
            low_disk: false,
        }),
        history
            .cpu
            .recent_at_least(SUSTAINED_SAMPLES, CPU_HIGH_PCT)
            .then(|| Signal {
                reason: format!("CPU {:.0}% busy", snap.cpu_pct),
                label: "CPU trend",
                series: &history.cpu,
                low_disk: false,
            }),
        (snap.mem.total > 0 && history.mem.recent_at_least(SUSTAINED_SAMPLES, MEM_HIGH_PCT)).then(
            || Signal {
                reason: format!("Memory {:.0}% used", snap.mem.pct),
                label: "Memory trend",
                series: &history.mem,
                low_disk: false,
            },
        ),
    ]
    .into_iter()
    .flatten()
}

pub(super) fn draw(
    f: &mut Frame,
    snap: &Snapshot,
    history: &History,
    area: Rect,
    pal: &PaletteView,
    text: Option<Rgb>,
) {
    let style = StatsStyle::new(pal, text);
    let lower = fleet_compact::draw_meters(f, snap, area, style, None, 1);
    let (status, rest) = meters::split_y(lower, 1);
    let mut signals = signals(snap, history);
    let primary = signals.next();
    let (label, tone) = match &primary {
        None => ("Normal", pal.meter_low()),
        Some(signal) if signal.low_disk => ("Needs attention", pal.meter_high()),
        Some(_) => ("Busy", pal.meter_mid()),
    };
    let mut line = vec![Span::styled(
        label,
        meters::style(tone).add_modifier(Modifier::BOLD),
    )];
    if let Some(signal) = &primary {
        line.push(Span::styled(format!(" · {}", signal.reason), style.text()));
    }
    f.render_widget(Paragraph::new(Line::from(line)), status);

    let trend_area = if let Some(secondary) = signals.next().filter(|_| !rest.is_empty()) {
        let (detail, trend) = meters::split_y(rest, 1);
        f.render_widget(
            Paragraph::new(format!("Also · {}", secondary.reason))
                .style(meters::style(pal.muted())),
            detail,
        );
        trend
    } else {
        rest
    };
    if trend_area.height == 0 || trend_area.width < TREND_LABEL_WIDTH + MIN_TREND_WIDTH {
        return;
    }
    let (label, series) = primary.map_or(("CPU trend", &history.cpu), |signal| {
        (signal.label, signal.series)
    });
    let (title, plot) = meters::split_x(
        Rect {
            height: 1,
            ..trend_area
        },
        TREND_LABEL_WIDTH,
    );
    let values = series.tail(TREND_SAMPLES.min(usize::from(plot.width) * 2));
    if values.len() >= 2 {
        f.render_widget(
            Paragraph::new(label).style(meters::style(pal.muted())),
            title,
        );
        meters::plot(f, plot, &values, pal);
    }
}
