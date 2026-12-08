//! Shared terminal layout and emphasis; keep local and cloud panes consistent.
use ratatui::{
    layout::Rect,
    style::{Color, Modifier, Style},
    text::Span,
    widgets::{
        Block, BorderType, Borders, Padding, Paragraph, Scrollbar, ScrollbarOrientation,
        ScrollbarState,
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

#[derive(Clone, Copy)]
pub(crate) struct PaletteSnapshot(Colors);
pub(crate) fn palette_snapshot() -> PaletteSnapshot { COLORS.with(|colors| PaletteSnapshot(colors.get())) }
pub(crate) fn apply_palette(snapshot: PaletteSnapshot) { COLORS.set(snapshot.0); }

pub(crate) fn configure(name: Option<&str>) -> Result<(), String> {
    let colors = match name.unwrap_or("mocha") {
        "mocha" | "catppuccin-mocha" => Colors::catppuccin(catppuccin::PALETTE.mocha.colors),
        "latte" | "catppuccin-latte" => Colors::catppuccin(catppuccin::PALETTE.latte.colors),
        "frappe" | "catppuccin-frappe" => Colors::catppuccin(catppuccin::PALETTE.frappe.colors),
        "macchiato" | "catppuccin-macchiato" => {
            Colors::catppuccin(catppuccin::PALETTE.macchiato.colors)
        }
        "nord" => Colors::nord(),
        "terminal" => Colors::terminal(),
        _ => {
            return Err(
                "Unknown TUI theme; choose mocha, latte, frappe, macchiato, nord or terminal"
                    .into(),
            );
        }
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

/// Semantic code colours reuse the currently selected TUI palette.
pub(crate) fn syntax(token: u8) -> Style {
    match token {
        1 => accent(),
        2 => code(),
        3 => reasoning(),
        4 => muted(),
        5 => user(),
        6 => error(),
        _ => Style::default(),
    }
    .remove_modifier(Modifier::BOLD)
}

pub(crate) fn surface() -> Style {
    COLORS.with(|colors| {
        let c = colors.get();
        Style::default().fg(c.text).bg(c.surface)
    })
}

/// Background of the main content and sidebar surfaces.
pub(crate) fn content_surface() -> Style {
    COLORS.with(|colors| {
        let c = colors.get();
        Style::default().fg(c.text).bg(c.panel)
    })
}

/// A continuous navigation surface, including the gaps between sidebar controls.
pub(crate) fn sidebar() -> Block<'static> {
    Block::default().style(content_surface())
}

/// A low-contrast surface with the same one-cell content inset as a bordered block.
pub(crate) fn panel(title: &str) -> Block<'_> {
    let style = COLORS.with(|colors| {
        let c = colors.get();
        Style::default().fg(c.text).bg(c.panel)
    });
    let block = Block::default()
        .style(style)
        .padding(Padding::new(1, 1, 0, 1));
    if title.is_empty() {
        block
    } else {
        block.title(Span::styled(
            title,
            Style::default().add_modifier(Modifier::BOLD),
        ))
    }
}

/// Main content is a filled surface, separated from adjacent areas by the layout gap.
pub(crate) fn content_panel(title: &str) -> Block<'_> {
    panel(title)
}

/// Modal windows retain an explicit boundary.
pub(crate) fn dialog(title: &str) -> Block<'_> {
    Block::default()
        .style(base())
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(muted())
        .title(Span::styled(
            title,
            Style::default().add_modifier(Modifier::BOLD),
        ))
}

pub(crate) fn input_panel(title: &str) -> Block<'_> {
    // The composer is a solid surface with the same inset as transcript content.
    // Keeping geometry shared also keeps mouse focus and IME caret coordinates aligned.
    panel(title)
}

/// One shared page origin for all four sections, below the two-row navigation.
pub(crate) fn page_areas(area: Rect) -> [Rect; 2] {
    let content_offset = area.height.min(2);
    let margin = u16::from(area.width >= 3);
    let x = area.x.saturating_add(margin);
    let width = area.width.saturating_sub(margin * 2);
    [
        Rect::new(x, area.y, width, area.height.min(1)),
        Rect::new(
            x,
            area.y.saturating_add(content_offset),
            width,
            area.height.saturating_sub(content_offset),
        ),
    ]
}

pub(crate) fn navigation(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    selected: usize,
    _mouse: bool,
) -> ([Rect; 4], Rect, Rect, Rect) {
    const LABELS: [&str; 4] = ["Super Agent", "Channel", "Session", "Machine"];
    let mut x = area.x;
    let rects = std::array::from_fn(|i| {
        let width = (LABELS[i].len() as u16 + 4).min(area.right().saturating_sub(x));
        let rect = Rect::new(x, area.y, width, area.height);
        x += width;
        rect
    });
    let settings = Rect::new(
        x,
        area.y,
        12.min(area.right().saturating_sub(x)),
        area.height,
    );
    x += settings.width;
    let right_x = area.right().saturating_sub(20).max(x);
    let help = Rect::new(
        right_x,
        area.y,
        8.min(area.right().saturating_sub(right_x)),
        area.height,
    );
    let mouse = Rect::new(
        help.right(),
        area.y,
        12.min(area.right().saturating_sub(help.right())),
        area.height,
    );
    let line = |r: Rect| Rect::new(r.x, r.y + r.height / 2, r.width, u16::from(r.height > 0));
    for (i, label) in LABELS.iter().enumerate() {
        let style = if i == selected {
            accent().add_modifier(Modifier::REVERSED)
        } else {
            Style::default()
        };
        frame.render_widget(
            Paragraph::new(format!("F{} {label} ", i + 1)).style(style),
            line(rects[i]),
        );
    }
    frame.render_widget(Paragraph::new("F5 Settings"), line(settings));
    frame.render_widget(Paragraph::new("F6 Help"), line(help));
    frame.render_widget(
        Paragraph::new(if _mouse {
            "F7 Mouse on"
        } else {
            "F7 Mouse off"
        }),
        line(mouse),
    );
    (rects, help, mouse, settings)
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
    let height = viewport.min(usize::from(area.height)) as u16;
    let top = area.height.saturating_sub(height.saturating_add(1)).min(1);
    frame.render_stateful_widget(
        Scrollbar::new(ScrollbarOrientation::VerticalRight)
            .begin_symbol(None)
            .end_symbol(None)
            .thumb_style(accent())
            .track_style(muted()),
        Rect::new(area.x, area.y.saturating_add(top), area.width, height),
        &mut state,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn surface_keeps_border_geometry() {
        for area in [
            Rect::new(0, 0, 80, 24),
            Rect::new(0, 0, 20, 5),
            Rect::new(0, 0, 2, 2),
        ] {
            assert_eq!(panel("Title").inner(area), dialog("Title").inner(area));
            assert_eq!(
                content_panel("Title").inner(area),
                panel("Title").inner(area)
            );
        }
    }
    #[test]
    fn untitled_sidebar_starts_at_its_first_row() {
        let area = Rect::new(5, 7, 24, 10);
        assert_eq!(panel("").inner(area).y, area.y);
        assert_eq!(panel("Title").inner(area).y, area.y + 1);
        assert_eq!(panel("").inner(area).x, area.x + 1);
    }
    #[test]
    fn content_and_input_are_filled_surfaces() {
        configure(Some("mocha")).unwrap();
        let area = Rect::new(0, 0, 20, 5);
        let mut b = ratatui::buffer::Buffer::empty(area);
        ratatui::widgets::Widget::render(content_panel(""), area, &mut b);
        assert_ne!(b[(5, 2)].bg, base().bg.unwrap());
        ratatui::widgets::Widget::render(input_panel(""), area, &mut b);
        assert_eq!(b[(5, 2)].bg, content_surface().bg.unwrap());
    }
    #[test]
    fn palette_surfaces_use_official_colors() {
        for name in ["mocha", "latte", "frappe", "macchiato", "nord"] {
            configure(Some(name)).unwrap();
            let mut b = ratatui::buffer::Buffer::empty(Rect::new(0, 0, 20, 5));
            ratatui::widgets::Widget::render(panel("Title"), Rect::new(0, 0, 20, 5), &mut b);
            assert_ne!(base().bg, Some(b[(1, 1)].bg));
            assert_ne!(surface().bg, Some(b[(1, 1)].bg));
        }
        configure(Some("terminal")).unwrap();
        assert_eq!(base().bg, surface().bg);
        configure(Some("mocha")).unwrap();
    }
}

#[cfg(test)]
mod navigation_layout_tests {
    use super::*;
    #[test]
    fn every_page_starts_below_the_same_navigation_and_gap() {
        for (width, height) in [(80, 24), (120, 40), (158, 48), (20, 2), (2, 1)] {
            let area = Rect::new(0, 0, width, height);
            let [nav, content] = page_areas(area);
            assert_eq!(nav.height, height.min(1));
            assert_eq!(content.y, height.min(2));
            assert_eq!(content.height, height.saturating_sub(2));
            assert!(nav.bottom() <= content.y && content.bottom() <= area.bottom());
        }
    }
    #[test]
    fn navigation_buttons_are_centered_and_nonoverlapping() {
        for width in [80, 120, 158] {
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, 8)).unwrap();
            terminal
                .draw(|f| {
                    let (tabs, help, mouse, settings) =
                        navigation(f, Rect::new(0, 0, width, 2), 0, true);
                    let all = [tabs[0], tabs[1], tabs[2], tabs[3], settings, help, mouse];
                    assert!(all.iter().all(|r| r.height == 2 && r.right() <= width));
                    assert!(all.windows(2).all(|pair| pair[0].right() <= pair[1].x));
                })
                .unwrap();
            let buffer = terminal.backend().buffer();
            assert_eq!(buffer[(1, 0)].symbol(), " ");
            assert_eq!(buffer[(0, 1)].symbol(), "F");
            assert_eq!(buffer[(width - 20, 1)].symbol(), "F");
        }
    }
}

/// Text fallback stays useful when images or terminal colour are unavailable.
pub(crate) fn provider_code(provider: &str) -> &'static str {
    match provider.to_ascii_lowercase().as_str() { "codex" => "CX", "claude" | "claude-code" | "claude code" => "CL", "dsh" | "deepseek" => "DS", "agy" | "antigravity" => "AG", "cursor" | "cursor-acp" => "CU", "opencode" => "OC", _ => "??" }
}
pub(crate) fn provider_style(provider: &str) -> Style {
    match provider_code(provider) { "CX" => accent(), "CL" => reasoning(), "DS" => code(), "AG" => user(), "CU" => muted(), "OC" => error(), _ => muted() }
}

#[cfg(test)]
mod provider_alias_tests {
    use super::*;
    #[test]
    fn known_names_map_without_conflating_gemini() {
        assert_eq!(provider_code("Claude Code"), "CL");
        assert_eq!(provider_code("DeepSeek"), "DS");
        assert_eq!(provider_code("Gemini"), "??");
    }
}
