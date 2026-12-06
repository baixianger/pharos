//! Shared navigation and object header geometry for the local TUI.
use ratatui::{layout::Rect, style::{Modifier, Style}, widgets::Paragraph};

pub(crate) fn sidebar_width(width: u16) -> u16 {
    (width / 5).clamp(23, 28).min(width.saturating_sub(32))
}

pub(crate) fn navigation(frame: &mut ratatui::Frame<'_>, area: Rect, selected: usize, mouse_on: bool) -> ([Rect; 4], Rect, Rect, Rect) {
    let labels = ["Super Agent (F1)", "Channel (F2)", "Session (F3)", "Machine (F4)", "Settings (F5)"];
    let mut x = area.x;
    let mut rects = [Rect::default(); 5];
    // Reserve room for Help and Mouse when the terminal is wide enough.
    let stacked = area.width < 100 && area.height >= 2;
    let right_width = area.width.min(25);
    let end = if stacked { area.right() } else { area.right().saturating_sub(right_width) };
    for (i, label) in labels.iter().enumerate() {
        let width = ((label.len() + 2) as u16).min(end.saturating_sub(x));
        rects[i] = if stacked { Rect::new(x, area.y + 1, width, 1) } else { Rect::new(x, area.y, width, area.height) };
        x = x.saturating_add(width);
        let line = Rect::new(rects[i].x, rects[i].y + rects[i].height / 2, rects[i].width, u16::from(rects[i].height > 0));
        frame.render_widget(Paragraph::new(format!(" {label} ")).style(if i == selected { crate::tui_style::accent().add_modifier(Modifier::REVERSED) } else { Style::default() }), line);
    }
    let right_x = if stacked { area.right().saturating_sub(right_width) } else { end.max(x) };
    let control_y = area.y;
    let control_height = if stacked { 1 } else { area.height };
    let help = Rect::new(right_x, control_y, right_width.min(11), control_height);
    let mouse = Rect::new(help.right(), control_y, area.right().saturating_sub(help.right()), control_height);
    let line = |r: Rect| Rect::new(r.x, r.y + r.height / 2, r.width, u16::from(r.height > 0));
    frame.render_widget(Paragraph::new("Help (F6)"), line(help));
    frame.render_widget(Paragraph::new(if mouse_on { "Mouse on (F7)" } else { "Mouse off (F7)" }), line(mouse));
    ([rects[0], rects[1], rects[2], rects[3]], help, mouse, rects[4])
}

pub(crate) fn object_title_style() -> Style { crate::tui_style::base().add_modifier(Modifier::BOLD) }

pub(crate) fn object_title<'a>(title: &'a str) -> ratatui::widgets::Block<'a> {
    crate::tui_style::content_panel("").title(ratatui::text::Span::styled(title, object_title_style()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn navigation_keeps_controls_separate_and_titles_visible() {
        for width in [80, 100, 120, 158] {
          for mouse_on in [true, false] {
            let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, 24)).unwrap();
            terminal.draw(|frame| {
                let (tabs, help, mouse, settings) = navigation(frame, Rect::new(0, 0, width, 2), 0, mouse_on);
                assert!(tabs.iter().all(|r| r.width > 0));
                assert!(settings.width > 0 && help.width > 0 && mouse.width > 0);
                assert!(help.intersection(mouse).is_empty());
                if width < 100 { assert!(help.intersection(tabs[0]).is_empty()); }
                else { assert!(tabs[3].right() <= help.x && settings.right() <= help.x); }
            }).unwrap();
            let buffer = terminal.backend().buffer();
            let visible: String = buffer.content().iter().map(|c| c.symbol()).collect();
            assert!(visible.contains("Super Agent (F1)") && visible.contains("Settings (F5)"));
            assert!(visible.contains(if mouse_on { "Mouse on (F7)" } else { "Mouse off (F7)" }));
          }
        }
    }
}
