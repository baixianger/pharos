//! Shared terminal layout and emphasis; keep local and cloud panes consistent.
use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::Span,
    widgets::{
        Block, BorderType, Borders, Padding, Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState,
        Tabs,
    },
};
use std::cell::Cell;

#[derive(Clone, Copy)]
struct Colors {
    text: Color,
    background: Color,
    surface: Color,
    panel: Color,
    accent: Color,
    muted: Color,
    code: Color,
    reasoning: Color,
    error: Color,
    user: Color,
}
impl Colors {
    fn catppuccin(palette: catppuccin::FlavorColors) -> Self {
        let rgb = |c: catppuccin::Color| Color::Rgb(c.rgb.r, c.rgb.g, c.rgb.b);
        Self {
            text: rgb(palette.text),
            background: rgb(palette.base),
            surface: rgb(palette.surface0),
            panel: rgb(palette.mantle),
            accent: rgb(palette.blue),
            muted: rgb(palette.overlay1),
            code: rgb(palette.green),
            reasoning: rgb(palette.mauve),
            error: rgb(palette.red),
            user: rgb(palette.lavender),
        }
    }
    fn nord() -> Self {
        // Official Nord palette: nord4, nord0, nord8 and nord9.
        // https://www.nordtheme.com/docs/colors-and-palettes/
        Self {
            text: Color::Rgb(216, 222, 233),
            background: Color::Rgb(46, 52, 64),
            surface: Color::Rgb(67, 76, 94),
            panel: Color::Rgb(59, 66, 82),
            accent: Color::Rgb(136, 192, 208),
            muted: Color::Rgb(129, 161, 193),
            code: Color::Rgb(163, 190, 140),
            reasoning: Color::Rgb(180, 142, 173),
            error: Color::Rgb(191, 97, 106),
            user: Color::Rgb(143, 188, 187),
        }
    }
    const fn terminal() -> Self {
        Self {
            text: Color::Reset,
            background: Color::Reset,
            surface: Color::Reset,
            panel: Color::Reset,
            accent: Color::Cyan,
            muted: Color::DarkGray,
            code: Color::Green,
            reasoning: Color::Magenta,
            error: Color::Red,
            user: Color::Cyan,
        }
    }
}
thread_local! {
    static COLORS: Cell<Colors> = Cell::new(Colors::catppuccin(catppuccin::PALETTE.mocha.colors));
}

pub(crate) fn configure(name: Option<&str>) -> Result<(), String> {
    let colors = match name.unwrap_or("mocha") {
        "mocha" | "catppuccin-mocha" => Colors::catppuccin(catppuccin::PALETTE.mocha.colors),
        "latte" | "catppuccin-latte" => Colors::catppuccin(catppuccin::PALETTE.latte.colors),
        "frappe" | "catppuccin-frappe" => Colors::catppuccin(catppuccin::PALETTE.frappe.colors),
        "macchiato" | "catppuccin-macchiato" => Colors::catppuccin(catppuccin::PALETTE.macchiato.colors),
        "nord" => Colors::nord(),
        "terminal" => Colors::terminal(),
        _ => return Err("Unknown TUI theme; choose mocha, latte, frappe, macchiato, nord or terminal".into()),
    };
    COLORS.set(colors);
    Ok(())
}

pub(crate) fn base() -> Style {
    COLORS.with(|colors| {
        let c = colors.get();
        Style::default().fg(c.text).bg(c.background)
    })
}

pub(crate) fn sidebar_width(width: u16) -> u16 {
    (width / 4).clamp(24, 32).min(width.saturating_sub(32))
}

pub(crate) fn accent() -> Style {
    Style::default()
        .fg(COLORS.with(|c| c.get().accent))
        .add_modifier(Modifier::BOLD)
}

pub(crate) fn muted() -> Style {
    Style::default().fg(COLORS.with(|c| c.get().muted))
}

pub(crate) fn code() -> Style {
    Style::default().fg(COLORS.with(|c| c.get().code))
}

pub(crate) fn reasoning() -> Style {
    Style::default().fg(COLORS.with(|c| c.get().reasoning))
}

pub(crate) fn error() -> Style {
    Style::default().fg(COLORS.with(|c| c.get().error))
}

pub(crate) fn user() -> Style {
    Style::default()
        .fg(COLORS.with(|c| c.get().user))
        .add_modifier(Modifier::BOLD)
}

pub(crate) fn surface() -> Style {
    COLORS.with(|colors| { let c = colors.get(); Style::default().fg(c.text).bg(c.surface) })
}

/// A low-contrast surface with the same one-cell content inset as a bordered block.
pub(crate) fn panel(title: &str) -> Block<'_> {
    let style = COLORS.with(|colors| { let c = colors.get(); Style::default().fg(c.text).bg(c.panel) });
    Block::default().style(style).padding(Padding::new(1, 1, 0, 1))
        .title(Span::styled(title, Style::default().add_modifier(Modifier::BOLD)))
}

/// Inputs and modal windows retain an explicit boundary.
pub(crate) fn dialog(title: &str) -> Block<'_> {
    Block::default().style(base()).borders(Borders::ALL).border_type(BorderType::Rounded)
        .border_style(muted()).title(Span::styled(title, Style::default().add_modifier(Modifier::BOLD)))
}

pub(crate) fn input_panel(title: &str) -> Block<'_> { dialog(title) }

pub(crate) fn navigation(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    selected: usize,
    mouse: bool,
) -> ([Rect; 4], Rect, Rect, Rect) {
    const LABELS: [&str; 4] = ["Super Agent", "Channel", "Session", "Machine"];
    let columns = Layout::horizontal([
        Constraint::Length(43),
        Constraint::Length(9),
        Constraint::Length(13),
        Constraint::Min(0),
    ])
    .split(area);
    let mut x = columns[0].x;
    let rects = std::array::from_fn(|i| {
        // Tabs uses one space on each side and a one-column divider between titles.
        let width = (LABELS[i].len() as u16 + 2 + u16::from(i < 3))
            .min(columns[0].right().saturating_sub(x));
        let rect = Rect::new(x, area.y, width, area.height);
        x += width;
        rect
    });
    frame.render_widget(
        Tabs::new(LABELS)
            .select(selected)
            .padding(" ", " ")
            .divider(" ")
            .highlight_style(accent().add_modifier(Modifier::REVERSED)),
        columns[0],
    );
    frame.render_widget(Paragraph::new("F1 Help"), columns[1]);
    frame.render_widget(
        Paragraph::new(if mouse { "F2 Mouse on" } else { "F2 Mouse off" }),
        columns[2],
    );
    frame.render_widget(Paragraph::new("F4 Settings"), columns[3]);
    (rects, columns[1], columns[2], columns[3])
}

/// `total` and `position` are measured in rendered rows, not unseen remote history.
pub(crate) fn draw_scrollbar(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    total: usize,
    position: usize,
    viewport: usize,
) {
    if viewport == 0 || total <= viewport || area.width == 0 {
        return;
    }
    let positions = total.saturating_sub(viewport) + 1;
    let mut state = ScrollbarState::new(positions)
        .position(position.min(positions - 1))
        .viewport_content_length(viewport);
    frame.render_stateful_widget(
        Scrollbar::new(ScrollbarOrientation::VerticalRight)
            .begin_symbol(None)
            .end_symbol(None)
            .thumb_style(accent())
            .track_style(muted()),
        area.inner(ratatui::layout::Margin::new(0, 1)),
        &mut state,
    );
}

#[cfg(test)]
mod tests {
 use super::*;
 #[test] fn surface_keeps_border_geometry() {
  for area in [Rect::new(0,0,80,24),Rect::new(0,0,20,5),Rect::new(0,0,2,2)] {
   assert_eq!(panel("Title").inner(area),dialog("Title").inner(area));
  }
 }
 #[test] fn palette_surfaces_use_official_colors() {
  for name in ["mocha","latte","frappe","macchiato","nord"] {
   configure(Some(name)).unwrap(); let mut b=ratatui::buffer::Buffer::empty(Rect::new(0,0,20,5)); ratatui::widgets::Widget::render(panel("Title"),Rect::new(0,0,20,5),&mut b); assert_ne!(base().bg,Some(b[(1,1)].bg)); assert_ne!(surface().bg,Some(b[(1,1)].bg));
  }
  configure(Some("terminal")).unwrap();assert_eq!(base().bg,surface().bg);
  configure(Some("mocha")).unwrap();
 }
}
