//! Animated color beneath the dashboard's text, borders and graphs.

use std::time::{Duration, Instant};

use multitop_agent::{
    adapt::{ensure_contrast, MIN_TEXT_CONTRAST},
    chrome::readable_on,
    surface::Rgb,
};
use ratatui::{
    buffer::{Buffer, Cell},
    style::{Color, Modifier},
    Frame,
};

use crate::app::App;

const FIRE_INTERVAL: Duration = Duration::from_micros(62_500);

// Metric updates and input redraw the dashboard between animation ticks.
// Keep the fire identical on those draws so the terminal diff skips it.
fn frame_time(elapsed: Duration) -> Duration {
    let step = FIRE_INTERVAL.as_secs_f64();
    Duration::from_secs_f64((elapsed.as_secs_f64() / step).floor() * step)
}

// Wake on the same frame boundaries used for drawing, even after a slow frame.
pub(crate) fn next_fire_frame(started: Instant) -> Instant {
    started + frame_time(started.elapsed()) + FIRE_INTERVAL
}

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
    let time = frame_time(started.elapsed()).as_secs_f32();
    let peak = peak_height(boats);
    let fury = (peak - 0.68).clamp(0.0, 1.0);
    let gain = peak.mul_add(1.6, 0.20).min(1.0);
    let flow = time * peak.mul_add(0.65, 0.70);
    let buffer = f.buffer_mut();
    let shade = text_shadow(buffer);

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
            let shadow = shade[usize::from(y) * usize::from(area.width) + usize::from(x)];
            let tint = |z: f32| {
                if spark && (spark_y - z).abs() < 0.34 {
                    return tint_color(base, 0.80, gain * age.mul_add(-0.75, 1.0), shadow);
                }
                let edge = ((top - z) / top.mul_add(0.14, 0.62)).clamp(0.0, 1.0);
                if edge < 0.035 {
                    return base;
                }
                let fold = noise(column.mul_add(0.23, z * 0.13), flow.mul_add(-7.0, z) * 0.24);
                let core = (1.0 - z / top).max(0.0);
                let heat = core.mul_add(0.63, fold.mul_add(0.33, fury * 0.3)).min(1.0);
                tint_color(base, heat, gain * edge * heat.mul_add(0.51, 0.49), shadow)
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

fn is_border(cell: &Cell) -> bool {
    matches!(cell.symbol().chars().next(), Some('─'..='╿'))
}

// Roll off the brightest highlights near labels so individual digits don't
// flash between black and white. Fade into the surrounding spaces over two
// rows or four columns (a terminal cell is roughly twice as tall as wide).
fn text_shadow(buffer: &Buffer) -> Vec<f32> {
    const FALLOFF: [f32; 6] = [1.0, 0.75, 0.5, 0.25, 0.0, 0.0];
    let width = usize::from(buffer.area.width);
    let mut shade = vec![0.0_f32; buffer.content.len()];
    let body = shade.len().saturating_sub(width);
    for (i, cell) in buffer.content[..body].iter().enumerate() {
        if cell.bg != Color::Reset || matches!(cell.symbol(), " " | "⠀") || is_border(cell) {
            continue;
        }
        let (x, y) = (i % width, i / width);
        for row in y.saturating_sub(1)..=y + 1 {
            for col in x.saturating_sub(3)..=(x + 3).min(width - 1) {
                let distance = col.abs_diff(x) + 2 * row.abs_diff(y);
                let level = &mut shade[row * width + col];
                *level = level.max(FALLOFF[distance]);
            }
        }
    }
    shade
}

fn paint(cell: &mut Cell, base: Rgb, upper: Rgb, lower: Rgb, text: Option<Rgb>) {
    // Explicit backgrounds belong to widgets such as selections and meters.
    if cell.bg != Color::Reset || cell.modifier.contains(Modifier::REVERSED) {
        return;
    }
    if matches!(cell.symbol(), " " | "⠀") {
        // An explicit RGB copy of the terminal background is opaque even
        // when the window isn't. Leave the unlit half at the default.
        if upper == base {
            cell.set_symbol("▄").set_fg(super::ink(Some(lower)));
        } else {
            if upper != lower {
                cell.set_symbol("▀").set_fg(super::ink(Some(upper)));
            }
            if lower != base {
                cell.set_bg(super::ink(Some(lower)));
            }
        }
        return;
    }

    // A glyph uses the foreground that would otherwise draw the upper half.
    // Give it the mean flame color and adjust only the ink for readability.
    let foreground = match cell.fg {
        Color::Rgb(r, g, b) => Some(Rgb::new(r, g, b)),
        Color::Reset => text,
        _ => None,
    };
    let Some(fg) = foreground else { return };
    let fire = blend(upper, lower, 0.5);
    cell.set_bg(super::ink(Some(fire)));
    if is_border(cell) {
        return;
    }
    let minimum = fg.contrast_ratio(base).min(MIN_TEXT_CONTRAST);
    let adjusted = ensure_contrast(fg, fire, minimum).unwrap_or_else(|| readable_on(fire));
    if adjusted != fg {
        cell.set_fg(super::ink(Some(adjusted)));
    }
}

fn tint_color(base: Rgb, heat: f32, opacity: f32, shadow: f32) -> Rgb {
    // Nearly invisible flame tips otherwise replace translucent cells with
    // opaque patches of almost the terminal's background color.
    if opacity < 0.08 {
        return base;
    }
    let orange = blend(Rgb::new(255, 81, 9), Rgb::new(227, 62, 9), shadow);
    let hot = if heat < 0.6 {
        blend(Rgb::new(101, 12, 9), orange, heat / 0.6)
    } else {
        let gold = blend(Rgb::new(255, 227, 134), Rgb::new(162, 92, 26), shadow);
        blend(orange, gold, (heat - 0.6) / 0.4)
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

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: Rgb = Rgb::new(30, 30, 46);
    const TEXT: Rgb = Rgb::new(248, 248, 242);
    const HOT: Rgb = Rgb::new(250, 196, 108);

    #[test]
    fn metric_redraws_keep_the_same_flame_until_the_next_frame() {
        let frame = |us| frame_time(Duration::from_micros(us));
        assert_eq!(frame(62_499), Duration::ZERO);
        assert_eq!(frame(62_500), FIRE_INTERVAL);
        assert_eq!(frame(124_999), FIRE_INTERVAL);
        assert_eq!(frame(125_000), FIRE_INTERVAL * 2);
    }

    #[test]
    fn glyphs_keep_the_local_fire_color_including_inside_digits() {
        let upper = Rgb::new(100, 20, 10);
        let lower = Rgb::new(140, 32, 14);
        for symbol in ["C", "8", "%", "↑", "─", "⣷"] {
            let mut cell = Cell::new(symbol);
            cell.set_fg(Color::Rgb(248, 248, 242))
                .set_style(Modifier::BOLD);
            paint(&mut cell, BASE, upper, lower, Some(TEXT));
            assert_eq!(cell.symbol(), symbol);
            assert_eq!(cell.bg, Color::Rgb(120, 26, 12));
            assert_eq!(cell.fg, Color::Rgb(248, 248, 242));
            assert!(cell.modifier.contains(Modifier::BOLD));
        }
    }

    #[test]
    fn bright_flames_change_the_ink_instead_of_punching_a_hole_in_the_fire() {
        let mut cell = Cell::new("8");
        paint(&mut cell, BASE, HOT, HOT, Some(TEXT));
        assert_eq!(cell.symbol(), "8");
        assert_eq!(cell.bg, Color::Rgb(250, 196, 108));
        let Color::Rgb(r, g, b) = cell.fg else {
            panic!("expected a readable foreground")
        };
        assert!(Rgb::new(r, g, b).contrast_ratio(HOT) >= MIN_TEXT_CONTRAST);
    }

    #[test]
    fn blank_cells_keep_both_samples_and_widget_backgrounds_are_preserved() {
        for symbol in [" ", "⠀"] {
            let mut cell = Cell::new(symbol);
            paint(&mut cell, BASE, Rgb::new(140, 32, 14), HOT, Some(TEXT));
            assert_eq!(cell.symbol(), "▀");
            assert_eq!(cell.fg, Color::Rgb(140, 32, 14));
            assert_eq!(cell.bg, Color::Rgb(250, 196, 108));
        }
        for symbol in [" ", "C"] {
            let mut cell = Cell::new(symbol);
            cell.set_bg(Color::Blue);
            let before = cell.clone();
            paint(&mut cell, BASE, HOT, HOT, Some(TEXT));
            assert_eq!(cell, before);
        }
    }

    #[test]
    fn unlit_halves_of_flames_and_sparks_keep_the_terminal_background() {
        let faint = tint_color(BASE, 0.2, 0.04, 0.0);
        assert_eq!(faint, BASE);
        for (upper, lower, symbol) in [(faint, HOT, "▄"), (HOT, faint, "▀")] {
            let mut cell = Cell::default();
            paint(&mut cell, BASE, upper, lower, Some(TEXT));
            assert_eq!(cell.symbol(), symbol);
            assert_eq!(cell.fg, Color::Rgb(250, 196, 108));
            assert_eq!(cell.bg, Color::Reset);
        }
    }

    #[test]
    fn highlights_fade_around_text_without_wrapping_or_dimming_the_whole_row() {
        let mut buffer = Buffer::empty(ratatui::layout::Rect::new(0, 0, 8, 3));
        buffer[(0, 1)].set_symbol("C");
        buffer[(7, 0)].set_symbol("│");
        buffer[(7, 2)].set_symbol("f"); // footer
        let shade = text_shadow(&buffer);
        assert_eq!(&shade[8..16], &[1.0, 0.75, 0.5, 0.25, 0.0, 0.0, 0.0, 0.0]);
        assert_eq!(&shade[..8], &[0.5, 0.25, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        for step in 0..=100_u8 {
            let heat = f32::from(step) / 100.0;
            let bg = tint_color(BASE, heat, heat.mul_add(0.51, 0.49), shade[8]);
            assert!(TEXT.contrast_ratio(bg) >= MIN_TEXT_CONTRAST);
        }
    }

    #[test]
    fn leave_selections_and_unmeasurable_terminal_colors_alone() {
        let mut selection = Cell::new("C");
        selection
            .set_style(Modifier::REVERSED)
            .set_fg(Color::Rgb(248, 248, 242));
        let mut indexed = Cell::new("8");
        indexed.set_fg(Color::Indexed(42));
        for mut cell in [selection, indexed, Cell::new("9")] {
            let before = cell.clone();
            paint(&mut cell, BASE, HOT, HOT, None);
            assert_eq!(cell, before);
        }
    }
}
