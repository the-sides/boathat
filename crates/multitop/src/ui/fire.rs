//! Animated color beneath the dashboard's text, borders and graphs.

use multitop_agent::surface::Rgb;
use ratatui::{buffer::Cell, style::Color, Frame};

use crate::app::App;

// The height of the tallest tongues as a fraction of the dashboard body.
const HEIGHTS: [(u16, f32); 6] = [
    (5, 0.028),
    (8, 0.13),
    (12, 0.28),
    (20, 0.59),
    (50, 1.16),
    (100, 1.75),
];

fn peak_height(boats: usize) -> f32 {
    let boats = u16::try_from(boats).unwrap_or(u16::MAX);
    for pair in HEIGHTS.windows(2) {
        let [(start, low), (end, high)] = [pair[0], pair[1]];
        if boats <= end {
            let t = f32::from(boats.saturating_sub(start)) / f32::from(end - start);
            return lerp(low, high, t);
        }
    }
    HEIGHTS[HEIGHTS.len() - 1].1
}

pub(super) fn draw(f: &mut Frame, app: &App) {
    let Some((boats, started)) = app.boat.as_ref().and_then(crate::boat_fleet::State::fire) else {
        return;
    };
    let base = app
        .background
        .or_theme(multitop_agent::color::THEMES[app.theme_idx].own_background());
    let text = app.current_theme().page.text;
    let area = f.area();
    let height = area.height.saturating_sub(1);
    let time = started.elapsed().as_secs_f32();
    let peak = peak_height(boats);
    let fury = (peak - 0.68).clamp(0.0, 1.0);
    let gain = peak.mul_add(1.6, 0.20).min(1.0);
    let flow = time * peak.mul_add(0.65, 0.70);
    let buffer = f.buffer_mut();

    for x in 0..area.width {
        let column = f32::from(x);
        let broad = noise(column.mul_add(0.07, -flow * 0.35), flow * 1.1);
        let fine = noise(column.mul_add(0.19, flow * 0.36), flow * 1.9);
        let base_lift = fury.mul_add(0.30, 0.13);
        let crest = broad.mul_add(0.51, fine.mul_add(0.39, base_lift));
        let top = (peak * f32::from(height) * crest).max(0.55);
        let spark_clock = time.mul_add(0.92 + peak, hash(i64::from(x), 91) * 9.0);
        let age = spark_clock.fract();
        let cycle = multitop_agent::conv::whole_i64(f64::from(spark_clock.floor()));
        let spark = hash(i64::from(x), cycle) > fury.mul_add(-0.11, 0.93);
        let spark_y = age.mul_add(top.mul_add(0.62, 1.0), top * 0.82);

        for y in 0..height {
            let z = f32::from(height - y - 1);
            let tint = |z: f32| {
                if spark && (spark_y - z).abs() < 0.34 {
                    return tint_color(base, 0.80, gain * age.mul_add(-0.75, 1.0));
                }
                let edge = ((top - z) / top.mul_add(0.14, 0.62)).clamp(0.0, 1.0);
                if edge < 0.035 {
                    return base;
                }
                let fold = noise(column.mul_add(0.23, z * 0.13), flow.mul_add(-7.0, z) * 0.24);
                let core = (1.0 - z / top).max(0.0);
                let heat = core.mul_add(0.63, fold.mul_add(0.33, fury * 0.3)).min(1.0);
                tint_color(base, heat, gain * edge * heat.mul_add(0.51, 0.49))
            };
            let upper = tint(z + 0.75);
            let lower = tint(z + 0.25);
            if upper == base && lower == base {
                continue;
            }
            if let Some(cell) = buffer.cell_mut((area.x + x, area.y + y)) {
                paint(cell, base, upper, lower, text);
            }
        }
    }
}

fn paint(cell: &mut Cell, base: Rgb, upper: Rgb, lower: Rgb, text: Option<Rgb>) {
    // Explicit backgrounds belong to widgets such as selections and meters.
    if cell.bg != Color::Reset {
        return;
    }
    if matches!(cell.symbol(), " " | "⠀") {
        if upper != lower {
            cell.set_symbol("▀").set_fg(super::ink(Some(upper)));
        }
        cell.set_bg(super::ink(Some(lower)));
    } else {
        let foreground = match cell.fg {
            Color::Rgb(r, g, b) => Some(Rgb::new(r, g, b)),
            Color::Reset => text,
            _ => None,
        };
        let shaded = blend(base, blend(upper, lower, 0.5), 0.28);
        if foreground
            .is_some_and(|fg| fg.contrast_ratio(shaded) >= fg.contrast_ratio(base).min(4.5))
        {
            cell.set_bg(super::ink(Some(shaded)));
        }
    }
}

fn tint_color(base: Rgb, heat: f32, opacity: f32) -> Rgb {
    let hot = if heat < 0.6 {
        blend(Rgb::new(101, 12, 9), Rgb::new(255, 81, 9), heat / 0.6)
    } else {
        blend(
            Rgb::new(255, 81, 9),
            Rgb::new(255, 227, 134),
            (heat - 0.6) / 0.4,
        )
    };
    blend(base, hot, opacity)
}

fn blend(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let channel = |a, b| {
        u8::try_from(multitop_agent::conv::whole_u64(f64::from(
            lerp(f32::from(a), f32::from(b), t).round(),
        )))
        .unwrap_or(u8::MAX)
    };
    Rgb::new(channel(a.r, b.r), channel(a.g, b.g), channel(a.b, b.b))
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    (b - a).mul_add(t, a)
}

fn noise(x: f32, y: f32) -> f32 {
    let floor = |v: f32| multitop_agent::conv::whole_i64(f64::from(v.floor()));
    let smooth = |v: f32| v * v * 2.0f32.mul_add(-v, 3.0);
    let (column, row) = (floor(x), floor(y));
    let (horizontal, vertical) = (smooth(x - x.floor()), smooth(y - y.floor()));
    lerp(
        lerp(hash(column, row), hash(column + 1, row), horizontal),
        lerp(hash(column, row + 1), hash(column + 1, row + 1), horizontal),
        vertical,
    )
}

fn hash(x: i64, y: i64) -> f32 {
    let seed = x
        .wrapping_mul(374_761_393)
        .wrapping_add(y.wrapping_mul(668_265_263));
    let mixed = (seed ^ (seed >> 13)).wrapping_mul(1_274_126_177);
    f32::from((mixed ^ (mixed >> 16)).to_le_bytes()[0]) / 255.0
}
