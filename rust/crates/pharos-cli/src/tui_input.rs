//! Composer display cells and caret use the same grapheme layout.
use ratatui::{
    layout::{Position, Rect},
    style::Style,
    text::{Line, Span},
};

pub(crate) fn draft_lines(text: &str, width: usize) -> (Vec<String>, usize) {
    let width = width.max(1);
    let expanded = text.replace('\t', "    ");
    let mut rows = vec![String::new()];
    let mut column = 0;
    for (index, line) in expanded.split('\n').enumerate() {
        if index > 0 {
            rows.push(String::new());
            column = 0;
        }
        let line = Line::raw(line);
        for glyph in line.styled_graphemes(Style::default()) {
            let cells = Span::raw(glyph.symbol).width();
            if column > 0 && column + cells > width {
                rows.push(String::new());
                column = 0;
            }
            if cells > width {
                rows.last_mut().unwrap().push('�');
                column += 1;
            } else {
                rows.last_mut().unwrap().push_str(glyph.symbol);
                column += cells;
            }
        }
    }
    // Reserve the next visible cell when text ends exactly at the right edge.
    if column == width {
        rows.push(String::new());
        column = 0;
    }
    (rows, column)
}

pub(crate) fn end_cursor(inner: Rect, row_count: usize, column: usize) -> Option<Position> {
    if inner.width == 0 || inner.height == 0 {
        return None;
    }
    Some(Position::new(
        inner.x + column.min(usize::from(inner.width - 1)) as u16,
        inner.y
            + row_count
                .saturating_sub(1)
                .min(usize::from(inner.height - 1)) as u16,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chinese_combining_and_joined_emoji_share_display_cells() {
        assert_eq!(draft_lines("中", 1), (vec!["�".into(), "".into()], 0));
        assert_eq!(
            draft_lines("中a文", 3),
            (vec!["中a".into(), "文".into()], 2)
        );
        assert_eq!(
            draft_lines("e\u{301}👩\u{200d}💻", 4),
            (vec!["e\u{301}👩\u{200d}💻".into()], 3)
        );
        assert_eq!(draft_lines("中文", 4), (vec!["中文".into(), "".into()], 0));
        assert_eq!(
            draft_lines("a\t中\nb", 8),
            (vec!["a    中".into(), "b".into()], 1)
        );
    }
    #[test]
    fn caret_stays_inside_the_actual_scrolled_composer() {
        assert_eq!(
            end_cursor(Rect::new(34, 20, 10, 3), 9, 4),
            Some(Position::new(38, 22))
        );
        assert_eq!(
            end_cursor(Rect::new(34, 20, 10, 3), 1, 0),
            Some(Position::new(34, 20))
        );
        assert_eq!(end_cursor(Rect::new(0, 3, 0, 1), 1, 0), None);
    }
}
