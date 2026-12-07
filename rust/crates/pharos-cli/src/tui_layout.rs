//! Shared navigation and object header geometry for the local TUI.
use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    widgets::Paragraph,
};

pub(crate) fn sidebar_width(width: u16) -> u16 {
    (width / 5).clamp(23, 28).min(width.saturating_sub(32))
}

/// Sidebar and content have a one-cell page-background gutter when possible.
pub(crate) fn panes(area: Rect) -> [Rect; 2] {
    let left = sidebar_width(area.width);
    let gap = u16::from(area.width > left);
    [
        Rect::new(area.x, area.y, left, area.height),
        Rect::new(
            area.x.saturating_add(left).saturating_add(gap),
            area.y,
            area.width.saturating_sub(left).saturating_sub(gap),
            area.height,
        ),
    ]
}

/// Content, optional context line, and composer; gutters remain background.
pub(crate) fn conversation(area: Rect, context_height: u16, composer_height: u16) -> [Rect; 3] {
    let composer = composer_height.min(area.height);
    let gap_before_composer = u16::from(area.height > composer);
    let after_composer = area.height.saturating_sub(composer + gap_before_composer);
    let context = context_height.min(after_composer);
    let gap_before_context = u16::from(context > 0 && after_composer > context);
    let history = after_composer.saturating_sub(context + gap_before_context);
    let context_y = area
        .y
        .saturating_add(history)
        .saturating_add(gap_before_context);
    let composer_y = context_y
        .saturating_add(context)
        .saturating_add(gap_before_composer);
    [
        Rect::new(area.x, area.y, area.width, history),
        Rect::new(area.x, context_y, area.width, context),
        Rect::new(area.x, composer_y, area.width, composer),
    ]
}

pub(crate) fn navigation(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    selected: usize,
    mouse_on: bool,
) -> ([Rect; 4], Rect, Rect, Rect) {
    frame.render_widget(crate::tui_style::sidebar(), area);
    let labels: [&str; 5] = if area.width >= 105 {
        ["Super Agent (F1)", "Channel (F2)", "Session (F3)", "Machine (F4)", "Settings (F5)"]
    } else {
        ["SA (F1)", "Channel (F2)", "Session (F3)", "Machine (F4)", "Settings (F5)"]
    };
    let mut x = area.x;
    let mut rects = [Rect::default(); 5];
    let controls = if area.width >= 105 { ["Help (F6)", if mouse_on { "Mouse on (F7)" } else { "Mouse off (F7)" }] } else { ["Help F6", "Mouse F7"] };
    let control_width = (controls[0].len() + controls[1].len() + 2) as u16;
    let end = area.right().saturating_sub(control_width.min(area.width));
    for (i, label) in labels.iter().enumerate() {
        let width = ((label.len() + 1) as u16).min(end.saturating_sub(x));
        rects[i] = Rect::new(x, area.y, width, area.height.min(1));
        x = x.saturating_add(width);
        frame.render_widget(Paragraph::new(format!("{label} ")).style(if i == selected {
            crate::tui_style::accent().add_modifier(Modifier::REVERSED)
        } else { Style::default() }), rects[i]);
    }
    let help = Rect::new(end, area.y, (controls[0].len() as u16 + 1).min(area.right().saturating_sub(end)), area.height.min(1));
    let mouse = Rect::new(help.right(), area.y, area.right().saturating_sub(help.right()), area.height.min(1));
    frame.render_widget(Paragraph::new(controls[0]), help);
    frame.render_widget(Paragraph::new(controls[1]), mouse);
    (
        [rects[0], rects[1], rects[2], rects[3]],
        help,
        mouse,
        rects[4],
    )
}

pub(crate) fn object_title_style() -> Style {
    Style::default().add_modifier(Modifier::BOLD)
}

pub(crate) fn object_title<'a>(title: &'a str) -> ratatui::widgets::Block<'a> {
    crate::tui_style::content_panel("")
        .padding(ratatui::widgets::Padding::new(1, 1, 1, 1))
        .title(ratatui::text::Span::styled(title, object_title_style()))
}

pub(crate) fn object_title_inner(area: Rect) -> Rect {
    object_title(" ").inner(area)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn surface_gutters_preserve_bounds_at_supported_and_tiny_sizes() {
        for (width, height) in [(80, 24), (120, 40), (158, 48), (3, 3), (1, 1), (0, 0)] {
            let area = Rect::new(0, 0, width, height);
            let [left, right] = panes(area);
            assert!(left.right() <= right.x && right.right() <= area.right());
            if right.width > 0 {
                assert_eq!(right.x, left.right() + 1);
            }
            for context in [0, 1, 2] {
                let [history, status, composer] = conversation(right, context, 5);
                assert!(
                    history.bottom() <= status.y
                        && status.bottom() <= composer.y
                        && composer.bottom() <= area.bottom()
                );
                if history.height > 0 && status.height > 0 {
                    assert_eq!(status.y, history.bottom() + 1);
                }
                if composer.height > 0 && (history.height > 0 || status.height > 0) {
                    assert_eq!(composer.y, status.bottom() + 1);
                }
            }
        }
    }
    #[test]
    fn navigation_keeps_controls_separate_and_titles_visible() {
        for width in [80, 100, 120, 158] {
            for mouse_on in [true, false] {
                let mut terminal =
                    ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, 24)).unwrap();
                terminal
                    .draw(|frame| {
                        let (tabs, help, mouse, settings) =
                            navigation(frame, Rect::new(0, 0, width, 2), 0, mouse_on);
                        assert!(tabs.iter().all(|r| r.width > 0));
                        assert!(settings.width > 0 && help.width > 0 && mouse.width > 0);
                        assert!(help.intersection(mouse).is_empty());
                        if width < 100 {
                            assert!(help.intersection(tabs[0]).is_empty());
                        } else {
                            assert!(tabs[3].right() <= help.x && settings.right() <= help.x);
                        }
                    })
                    .unwrap();
                let buffer = terminal.backend().buffer();
                let visible: String = buffer.content().iter().map(|c| c.symbol()).collect();
                assert!(visible.contains(if width < 105 { "SA (F1)" } else { "Super Agent (F1)" }) && visible.contains("Settings (F5)"));
                assert!(visible.contains(if mouse_on {
                    if width < 105 { "Mouse F7" } else { "Mouse on (F7)" }
                } else {
                    if width < 105 { "Mouse F7" } else { "Mouse off (F7)" }
                }));
            }
        }
    }
    #[test]
    fn title_body_has_one_blank_row() {
        let area = Rect::new(3, 5, 40, 12);
        let inner = object_title_inner(area);
        assert_eq!(inner.y, area.y + 2);
        assert_eq!(inner, object_title("Example").inner(area));
    }

}
