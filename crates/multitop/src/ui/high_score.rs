use multitop_agent::palette_view::PaletteView;
use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Clear, Paragraph},
    Frame,
};

const LETTERING: [&str; 5] = [
    "█  █ ███ ████ █  █   ████ ████ ████ ███  ████",
    "█  █  █  █    █  █   █    █    █  █ █  █ █",
    "████  █  █ ██ ████   ████ █    █  █ ███  ███",
    "█  █  █  █  █ █  █      █ █    █  █ █ █  █",
    "█  █ ███ ████ █  █   ████ ████ ████ █  █ ████",
];

pub(super) fn draw(f: &mut Frame, score: usize, theme: &PaletteView) -> Option<Rect> {
    let screen = f.area();
    let (width, height) = (screen.width.min(62), screen.height.min(14));
    let card = Rect::new(
        screen.x + (screen.width - width) / 2,
        screen.y + (screen.height - height) / 2,
        width,
        height,
    );
    let bold = Style::default().add_modifier(Modifier::BOLD);
    let accent = bold.fg(super::ink(theme.page.accent));
    let gold = bold.fg(super::ink(theme.page.warn));
    let alert = bold.fg(super::ink(theme.page.alert));
    let frame = Block::bordered()
        .border_type(BorderType::Double)
        .border_style(accent);

    f.buffer_mut()
        .set_style(screen, Style::default().add_modifier(Modifier::DIM));
    f.render_widget(Clear, card);
    let body = if width >= 12 && height >= 4 {
        let inner = frame.inner(card);
        f.render_widget(frame, card);
        inner
    } else {
        card
    };
    if body.is_empty() {
        return None;
    }

    let tally = if score == 1 { "BOAT" } else { "BOATS" };
    let rows = if body.width >= 46 && body.height >= 11 {
        let mut rows = vec![Line::styled("*  +  *  +  *", gold)];
        // Pad every lettering row to the same width so the letters line up.
        rows.extend(
            LETTERING
                .into_iter()
                .zip([gold, gold, alert, alert, accent])
                .map(|(text, style)| Line::styled(format!("{text:44}"), style)),
        );
        rows.push(Line::default());
        rows.push(Line::styled(
            format!("<<  {score} {tally} RUNNING AT ONCE  >>"),
            gold,
        ));
        rows
    } else if body.width >= 24 && body.height >= 3 {
        vec![
            Line::styled("HIGH SCORE!", gold),
            Line::styled(format!("{score} {tally} AT ONCE"), accent),
        ]
    } else {
        vec![Line::from(vec![
            Span::styled("HIGH SCORE! ", gold),
            Span::styled(score.to_string(), accent),
        ])]
    };
    let rows_height = u16::try_from(rows.len()).ok()?;
    let show_button = body.height > rows_height;
    let gap = u16::from(body.height > rows_height + 2);
    let content_height = rows_height + u16::from(show_button) + gap;
    let y = body.y + body.height.saturating_sub(content_height) / 2;
    f.render_widget(
        Paragraph::new(rows).centered(),
        Rect {
            y,
            height: rows_height,
            ..body
        },
    );
    if !show_button {
        return None;
    }

    let (label, width) = if body.width >= 24 {
        (" Dismiss / Esc or Enter ", 24)
    } else {
        (" Esc ", body.width.min(5))
    };
    let button = Rect::new(
        body.x + (body.width - width) / 2,
        y + rows_height + gap,
        width,
        1,
    );
    f.render_widget(
        Paragraph::new(label)
            .centered()
            .style(accent.add_modifier(Modifier::REVERSED)),
        button,
    );
    Some(button)
}
