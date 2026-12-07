//! Composer display cells and caret use the same grapheme layout.
use ratatui::{
    layout::{Position, Rect},
    text::Span,
};

use unicode_segmentation::UnicodeSegmentation;

/// Byte offset always lies at a grapheme boundary. `default` follows the end
/// until the first operation, preserving existing end-of-draft behavior.
#[derive(Clone, Debug, Default)]
pub(crate) struct EditorCursor {
    byte: Option<usize>,
}
impl EditorCursor {
    pub(crate) fn sync(&mut self, text: &str) {
        let requested = self.byte.unwrap_or(text.len()).min(text.len());
        self.byte = Some(
            text.grapheme_indices(true)
                .map(|(i, _)| i)
                .chain(std::iter::once(text.len()))
                .take_while(|i| *i <= requested)
                .last()
                .unwrap_or(0),
        );
    }
    pub(crate) fn byte(&self, text: &str) -> usize {
        self.byte.unwrap_or(text.len()).min(text.len())
    }
    pub(crate) fn set_byte(&mut self, text: &str, byte: usize) {
        self.byte = Some(byte);
        self.sync(text);
    }
    pub(crate) fn move_left(&mut self, text: &str) {
        self.sync(text);
        let at = self.byte(text);
        self.byte = Some(
            text.grapheme_indices(true)
                .map(|(i, _)| i)
                .take_while(|i| *i < at)
                .last()
                .unwrap_or(0),
        );
    }
    pub(crate) fn move_right(&mut self, text: &str) {
        self.sync(text);
        let at = self.byte(text);
        self.byte = Some(
            text.grapheme_indices(true)
                .map(|(i, _)| i)
                .find(|i| *i > at)
                .unwrap_or(text.len()),
        );
    }
    pub(crate) fn move_home(&mut self, text: &str) {
        self.sync(text);
        let at = self.byte(text);
        self.byte = Some(text[..at].rfind('\n').map(|i| i + 1).unwrap_or(0));
    }
    pub(crate) fn move_end(&mut self, text: &str) {
        self.sync(text);
        let at = self.byte(text);
        self.byte = Some(text[at..].find('\n').map(|i| at + i).unwrap_or(text.len()));
    }
    pub(crate) fn backspace(&mut self, text: &mut String) {
        self.sync(text);
        let end = self.byte(text);
        self.move_left(text);
        let start = self.byte(text);
        text.replace_range(start..end, "");
    }
    pub(crate) fn delete(&mut self, text: &mut String) {
        self.sync(text);
        let start = self.byte(text);
        self.move_right(text);
        let end = self.byte(text);
        text.replace_range(start..end, "");
        self.byte = Some(start);
    }
    /// Reject a whole insertion when it would exceed the existing byte limit.
    pub(crate) fn insert(&mut self, text: &mut String, value: &str, max_bytes: usize) -> bool {
        if text.len().saturating_add(value.len()) > max_bytes {
            return false;
        }
        self.sync(text);
        let at = self.byte(text);
        text.insert_str(at, value);
        self.byte = Some(at + value.len());
        self.sync(text);
        true
    }
}

/// Rows and coordinate map are produced together, so clicks and caret match
/// exactly the same wrapping and grapheme widths used by rendering.
pub(crate) struct DraftLayout {
    pub(crate) rows: Vec<String>,
    pub(crate) cursor_row: usize,
    pub(crate) cursor_col: usize,
    cells: Vec<Vec<usize>>,
}
impl DraftLayout {
    pub(crate) fn visible_start(&self, height: usize) -> usize {
        if height == 0 {
            return 0;
        }
        self.cursor_row
            .saturating_add(1)
            .saturating_sub(height)
            .min(self.rows.len().saturating_sub(height))
    }
    pub(crate) fn position(&self, inner: Rect) -> Option<Position> {
        if inner.width == 0 || inner.height == 0 {
            return None;
        }
        let start = self.visible_start(inner.height as usize);
        Some(Position::new(
            inner.x + self.cursor_col.min(inner.width.saturating_sub(1) as usize) as u16,
            inner.y
                + self
                    .cursor_row
                    .saturating_sub(start)
                    .min(inner.height.saturating_sub(1) as usize) as u16,
        ))
    }
    pub(crate) fn byte_at(&self, x: usize, y: usize, viewport_start: usize) -> usize {
        let row = viewport_start
            .saturating_add(y)
            .min(self.cells.len().saturating_sub(1));
        let cells = &self.cells[row];
        cells[x.min(cells.len().saturating_sub(1))]
    }
}

pub(crate) fn layout(text: &str, width: usize, cursor: &EditorCursor) -> DraftLayout {
    let width = width.max(1);
    let mut rows = vec![String::new()];
    let mut cells = vec![vec![0usize]];
    let mut col = 0usize;
    let mut cursor_pos = (0, 0);
    let mut edit = cursor.clone();
    edit.sync(text);
    let target = edit.byte(text);
    for (start, g) in text.grapheme_indices(true) {
        let end = start + g.len();
        if g == "\n" {
            if target == start {
                cursor_pos = (rows.len() - 1, col);
            }
            rows.push(String::new());
            cells.push(vec![end]);
            col = 0;
            if target == end {
                cursor_pos = (rows.len() - 1, 0);
            }
            continue;
        }
        let rendered = if g == "\t" { "    " } else { g };
        let units: Vec<&str> = if g == "\t" {
            vec![" "; 4]
        } else {
            vec![rendered]
        };
        for (u, glyph) in units.iter().enumerate() {
            let size = Span::raw(*glyph).width();
            if col > 0 && col + size > width {
                rows.push(String::new());
                cells.push(vec![start]);
                col = 0;
            }
            if target == start && u == 0 {
                cursor_pos = (rows.len() - 1, col);
            }
            let size = if size > width {
                rows.last_mut().unwrap().push('�');
                1
            } else {
                rows.last_mut().unwrap().push_str(glyph);
                size
            };
            for k in 0..size {
                cells
                    .last_mut()
                    .unwrap()
                    .push(if u + 1 == units.len() && k + 1 == size {
                        end
                    } else {
                        start
                    });
            }
            col += size;
        }
        if target == end {
            cursor_pos = (rows.len() - 1, col);
        }
    }
    if col == width {
        rows.push(String::new());
        cells.push(vec![text.len()]);
        if target == text.len() {
            cursor_pos = (rows.len() - 1, 0);
        }
    }
    DraftLayout {
        rows,
        cursor_row: cursor_pos.0,
        cursor_col: cursor_pos.1,
        cells,
    }
}

pub(crate) fn draft_lines(text: &str, width: usize) -> (Vec<String>, usize) {
    let result = layout(text, width, &EditorCursor::default());
    (result.rows, result.cursor_col)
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
    #[test]
    fn click_and_edit_unicode_graphemes_across_wrapped_rows() {
        let mut text = "中e\u{301}👩\u{200d}💻文\n끝".to_owned();
        let mut cursor = EditorCursor::default();
        let l = layout(&text, 4, &cursor);
        assert_eq!(l.rows, vec!["中e\u{301}", "👩\u{200d}💻文", "끝"]);
        cursor.set_byte(&text, l.byte_at(2, 0, 0));
        assert!(cursor.insert(&mut text, "한", 16384));
        assert_eq!(text, "中한e\u{301}👩\u{200d}💻文\n끝");
        cursor.move_right(&text);
        cursor.delete(&mut text);
        assert_eq!(text, "中한e\u{301}文\n끝");
        cursor.backspace(&mut text);
        assert_eq!(text, "中한文\n끝");
    }
    #[test]
    fn viewport_follows_cursor_and_click_clamps_to_graphemes() {
        let text = "中a\nbb\n👩\u{200d}💻c\nlast";
        let mut c = EditorCursor::default();
        let l = layout(text, 3, &c);
        let start = l.visible_start(2);
        assert!(start > 0);
        let b = l.byte_at(1, 0, start);
        c.set_byte(text, b);
        let l2 = layout(text, 5, &c);
        assert!(text.is_char_boundary(c.byte(text)));
        assert!(l2.position(Rect::new(4, 8, 5, 2)).is_some());
        let mut copy = text.to_owned();
        assert!(!c.insert(&mut copy, "x", text.len()));
        assert_eq!(copy, text);
    }
    #[test]
    fn tabs_and_short_width_never_split_bytes() {
        let text = "a\t中";
        let c = EditorCursor::default();
        let l = layout(text, 2, &c);
        for row in 0..l.rows.len() {
            for x in 0..4 {
                assert!(text.is_char_boundary(l.byte_at(x, row, 0)));
            }
        }
    }
}
