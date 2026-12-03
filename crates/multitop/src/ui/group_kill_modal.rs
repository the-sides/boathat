use crate::boat_fleet::{GroupKill, State};
use ratatui::{
    layout::{Margin, Rect},
    style::{Modifier, Style},
    widgets::{Block, BorderType, Clear, Paragraph, Wrap},
    Frame,
};

#[derive(Clone, Copy)]
pub(crate) struct Buttons {
    pub(crate) cancel: Rect,
    pub(crate) kill: Rect,
}

pub(super) fn draw(
    f: &mut Frame,
    state: &State,
    target: &GroupKill,
    theme: &multitop_agent::palette_view::PaletteView,
) {
    use super::ink;

    let screen = f.area();
    let (width, height) = (screen.width.min(60), screen.height.min(12));
    let card = Rect::new(
        screen.x + (screen.width - width) / 2,
        screen.y + (screen.height - height) / 2,
        width,
        height,
    );
    f.buffer_mut()
        .set_style(screen, Style::default().add_modifier(Modifier::DIM));
    f.render_widget(Clear, card);
    let page = &theme.page;
    let frame = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(ink(page.border)));
    let inner = frame.inner(card);
    f.render_widget(frame, card);
    let body = if inner.width >= 18 {
        inner.inner(Margin {
            horizontal: 2,
            vertical: 0,
        })
    } else {
        inner
    };
    if body.is_empty() {
        return;
    }
    let text = Style::default().fg(ink(page.text));
    let title = Rect {
        y: body.y + u16::from(body.height >= 8),
        height: 1,
        ..body
    };
    f.render_widget(
        Paragraph::new("Kill process group?").style(text.add_modifier(Modifier::BOLD)),
        title,
    );

    if body.height >= 3 && body.width >= 11 {
        let gap = if body.width >= 28 { 2 } else { 1 };
        let cancel_width = if body.width >= 28 { 14 } else { 6 };
        let kill_width = if body.width >= 28 { 12 } else { 4 };
        let y = body.bottom() - if body.height >= 8 { 2 } else { 1 };
        let kill = Rect::new(body.right() - kill_width, y, kill_width, 1);
        let cancel = Rect::new(kill.x - gap - cancel_width, y, cancel_width, 1);
        let description = Rect {
            y: title.bottom(),
            height: y.saturating_sub(title.bottom()),
            ..body
        };
        f.render_widget(
            Paragraph::new(format!(
                "{}\n{} · {} processes listed",
                target.name, target.host, target.count
            ))
            .style(text)
            .wrap(Wrap { trim: true }),
            description,
        );
        f.render_widget(
            Paragraph::new(if cancel_width > 6 {
                "Cancel  Esc"
            } else {
                "Cancel"
            })
            .centered()
            .style(text.add_modifier(Modifier::REVERSED)),
            cancel,
        );
        f.render_widget(
            Paragraph::new(if kill_width > 4 { "Kill  K" } else { "Kill" })
                .centered()
                .style(
                    Style::default()
                        .fg(ink(page.alert))
                        .add_modifier(Modifier::BOLD | Modifier::REVERSED),
                ),
            kill,
        );
        state.group_kill_buttons.set(Some(Buttons { cancel, kill }));
    }
}
