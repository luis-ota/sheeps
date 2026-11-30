//! Reusable multi-line text editor with UTF-8 char indexing, soft wrapping,
//! vertical scrolling, mouse click/drag selection, and keyboard editing.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// Default maximum visible rows for an auto-growing chat composer before scrolling.
pub(crate) const DEFAULT_MAX_VISIBLE_ROWS: usize = 5;

/// Outcome of handling a key event in [`TextEditor::handle_key`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EditOutcome {
    Changed,
    Moved,
    Ignored,
}

/// A single wrapped visual line with char offsets `start..end` into [`TextEditor::text`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VisualLine {
    pub start: usize,
    pub end: usize,
    pub text: String,
}

/// Multi-line text editor using validated character offsets so multi-byte UTF-8 never panics.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct TextEditor {
    text: String,
    cursor: usize,
    anchor: Option<usize>,
    scroll_offset: usize,
}

fn byte_index_for_char(text: &str, char_index: usize) -> usize {
    text.char_indices()
        .nth(char_index)
        .map_or(text.len(), |(byte_idx, _)| byte_idx)
}

impl TextEditor {
    /// Creates an empty text editor.
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Returns the underlying text buffer.
    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    /// Returns `true` when the editor contains no text.
    pub(crate) fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Returns the current cursor position as a Unicode scalar (char) index.
    pub(crate) fn cursor_char_index(&self) -> usize {
        self.cursor
    }

    /// Returns the current vertical scroll offset in visual lines.
    pub(crate) fn scroll_offset(&self) -> usize {
        self.scroll_offset
    }

    fn char_len(&self) -> usize {
        self.text.chars().count()
    }

    /// Computes soft-wrapped visual lines for `wrap_width`, respecting explicit `\n` breaks.
    pub(crate) fn visual_lines(&self, wrap_width: usize) -> Vec<VisualLine> {
        let width = wrap_width.max(1);
        let chars: Vec<char> = self.text.chars().collect();
        let mut lines = Vec::new();
        let mut para_start = 0usize;

        for (idx, &ch) in chars.iter().enumerate() {
            if ch == '\n' {
                push_wrapped_paragraph(&chars, para_start, idx, width, &mut lines);
                para_start = idx + 1;
            }
        }
        push_wrapped_paragraph(&chars, para_start, chars.len(), width, &mut lines);

        lines
    }

    /// Returns the auto-growing composer height clamped to `1..=max_visible_rows`.
    pub(crate) fn desired_height(&self, wrap_width: usize, max_visible_rows: usize) -> usize {
        let max_rows = max_visible_rows.max(1);
        self.visual_lines(wrap_width).len().clamp(1, max_rows)
    }

    /// Adjusts `scroll_offset` so the cursor's visual row stays within the visible viewport.
    pub(crate) fn ensure_cursor_visible(&mut self, wrap_width: usize, visible_rows: usize) {
        let visible = visible_rows.max(1);
        let lines = self.visual_lines(wrap_width);
        let max_scroll = lines.len().saturating_sub(visible);
        let (cursor_row, _) = cursor_visual_pos_in(&lines, self.cursor);

        if cursor_row < self.scroll_offset {
            self.scroll_offset = cursor_row;
        } else if cursor_row >= self.scroll_offset + visible {
            self.scroll_offset = cursor_row + 1 - visible;
        }
        self.scroll_offset = self.scroll_offset.min(max_scroll);
    }

    /// Scrolls the viewport upward by `lines` visual rows.
    pub(crate) fn scroll_up(&mut self, lines: usize) {
        self.scroll_offset = self.scroll_offset.saturating_sub(lines);
    }

    /// Scrolls the viewport downward by `lines` visual rows, clamped to the content height.
    pub(crate) fn scroll_down(&mut self, lines: usize, wrap_width: usize, visible_rows: usize) {
        let visible = visible_rows.max(1);
        let total = self.visual_lines(wrap_width).len();
        let max_scroll = total.saturating_sub(visible);
        self.scroll_offset = self.scroll_offset.saturating_add(lines).min(max_scroll);
    }

    /// Returns the cursor's absolute visual `(row, col)` coordinates for `wrap_width`.
    pub(crate) fn cursor_visual_pos(&self, wrap_width: usize) -> (usize, usize) {
        let lines = self.visual_lines(wrap_width);
        cursor_visual_pos_in(&lines, self.cursor)
    }

    /// Maps an absolute visual `(row, col)` position to the corresponding char index.
    pub(crate) fn offset_for_visual_pos(&self, row: usize, col: usize, wrap_width: usize) -> usize {
        let lines = self.visual_lines(wrap_width);
        offset_for_visual_pos_in(&lines, row, col)
    }

    /// Places the cursor at a visible `(visible_row, visible_col)` inside the scrolled viewport.
    pub(crate) fn click_at(&mut self, visible_row: usize, visible_col: usize, wrap_width: usize) {
        let abs_row = visible_row.saturating_add(self.scroll_offset);
        self.cursor = self.offset_for_visual_pos(abs_row, visible_col, wrap_width);
        self.anchor = None;
    }

    /// Extends the selection to a visible `(visible_row, visible_col)` inside the scrolled viewport.
    pub(crate) fn drag_to(&mut self, visible_row: usize, visible_col: usize, wrap_width: usize) {
        let abs_row = visible_row.saturating_add(self.scroll_offset);
        let target = self.offset_for_visual_pos(abs_row, visible_col, wrap_width);
        if self.anchor.is_none() {
            self.anchor = Some(self.cursor);
        }
        self.cursor = target;
        if self.anchor == Some(self.cursor) {
            self.anchor = None;
        }
    }

    /// Selects the entire text buffer.
    pub(crate) fn select_all(&mut self) {
        let len = self.char_len();
        if len == 0 {
            self.anchor = None;
            self.cursor = 0;
        } else {
            self.anchor = Some(0);
            self.cursor = len;
        }
    }

    /// Returns the normalized `(start, end)` char index range of the active selection.
    pub(crate) fn selected_range(&self) -> Option<(usize, usize)> {
        let anchor = self.anchor?;
        if anchor == self.cursor {
            None
        } else {
            Some((anchor.min(self.cursor), anchor.max(self.cursor)))
        }
    }

    /// Returns the currently selected text, if any.
    #[cfg(test)]
    pub(crate) fn selected_text(&self) -> Option<String> {
        let (start, end) = self.selected_range()?;
        let start_byte = byte_index_for_char(&self.text, start);
        let end_byte = byte_index_for_char(&self.text, end);
        Some(self.text[start_byte..end_byte].to_owned())
    }

    /// Deletes the active selection and places the cursor at its start.
    ///
    /// Returns `true` if a non-empty selection was deleted.
    pub(crate) fn delete_selection(&mut self) -> bool {
        let Some((start, end)) = self.selected_range() else {
            self.anchor = None;
            return false;
        };
        let start_byte = byte_index_for_char(&self.text, start);
        let end_byte = byte_index_for_char(&self.text, end);
        self.text.replace_range(start_byte..end_byte, "");
        self.cursor = start;
        self.anchor = None;
        true
    }

    /// Inserts a single character at the cursor, replacing any active selection.
    pub(crate) fn insert_char(&mut self, ch: char) {
        self.delete_selection();
        let byte_idx = byte_index_for_char(&self.text, self.cursor);
        self.text.insert(byte_idx, ch);
        self.cursor += 1;
        self.anchor = None;
    }

    /// Inserts a string at the cursor, replacing any active selection, normalizing CRLF to LF,
    /// and stripping control characters other than `\n` and `\t`.
    pub(crate) fn insert_str(&mut self, s: &str) {
        let sanitized = sanitize_inserted_text(s);
        if sanitized.is_empty() {
            return;
        }
        self.delete_selection();
        let byte_idx = byte_index_for_char(&self.text, self.cursor);
        self.text.insert_str(byte_idx, &sanitized);
        self.cursor += sanitized.chars().count();
        self.anchor = None;
    }

    /// Inserts a newline at the cursor, replacing any active selection.
    pub(crate) fn insert_newline(&mut self) {
        self.insert_char('\n');
    }

    /// Deletes the active selection, or the character before the cursor.
    pub(crate) fn backspace(&mut self) {
        if self.delete_selection() {
            return;
        }
        if self.cursor == 0 {
            return;
        }
        let end_byte = byte_index_for_char(&self.text, self.cursor);
        let start_byte = byte_index_for_char(&self.text, self.cursor - 1);
        self.text.replace_range(start_byte..end_byte, "");
        self.cursor -= 1;
    }

    /// Deletes the active selection, or the character at the cursor.
    pub(crate) fn delete(&mut self) {
        if self.delete_selection() {
            return;
        }
        if self.cursor >= self.char_len() {
            return;
        }
        let start_byte = byte_index_for_char(&self.text, self.cursor);
        let end_byte = byte_index_for_char(&self.text, self.cursor + 1);
        self.text.replace_range(start_byte..end_byte, "");
    }

    /// Deletes the active selection, or the word immediately before the cursor.
    pub(crate) fn delete_word_backward(&mut self) {
        if self.delete_selection() {
            return;
        }
        if self.cursor == 0 {
            return;
        }
        let chars: Vec<char> = self.text.chars().take(self.cursor).collect();
        let mut idx = chars.len();

        if chars[idx - 1] == '\n' {
            idx -= 1;
        } else {
            while idx > 0 && chars[idx - 1].is_whitespace() && chars[idx - 1] != '\n' {
                idx -= 1;
            }
            while idx > 0 && !chars[idx - 1].is_whitespace() {
                idx -= 1;
            }
        }

        let start_byte = byte_index_for_char(&self.text, idx);
        let end_byte = byte_index_for_char(&self.text, self.cursor);
        self.text.replace_range(start_byte..end_byte, "");
        self.cursor = idx;
    }

    /// Clears all text, selection, cursor, and scroll state.
    pub(crate) fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
        self.anchor = None;
        self.scroll_offset = 0;
    }

    /// Replaces the entire buffer content, placing the cursor at the end.
    pub(crate) fn set_text(&mut self, text: &str) {
        self.text = text.replace("\r\n", "\n").replace('\r', "\n");
        self.cursor = self.char_len();
        self.anchor = None;
        self.scroll_offset = 0;
    }

    /// Places the cursor at `char_idx` (clamped to buffer length) and clears any selection.
    pub(crate) fn set_cursor(&mut self, char_idx: usize) {
        self.cursor = char_idx.min(self.char_len());
        self.anchor = None;
    }

    fn move_cursor_to(&mut self, target: usize, extend: bool) {
        let clamped = target.min(self.char_len());
        if extend {
            if self.anchor.is_none() {
                self.anchor = Some(self.cursor);
            }
            self.cursor = clamped;
            if self.anchor == Some(self.cursor) {
                self.anchor = None;
            }
        } else {
            self.cursor = clamped;
            self.anchor = None;
        }
    }

    /// Moves the cursor one character left, optionally extending the selection.
    pub(crate) fn move_left(&mut self, extend: bool) {
        if !extend && let Some((start, _)) = self.selected_range() {
            self.cursor = start;
            self.anchor = None;
            return;
        }
        self.move_cursor_to(self.cursor.saturating_sub(1), extend);
    }

    /// Moves the cursor one character right, optionally extending the selection.
    pub(crate) fn move_right(&mut self, extend: bool) {
        if !extend && let Some((_, end)) = self.selected_range() {
            self.cursor = end;
            self.anchor = None;
            return;
        }
        self.move_cursor_to(self.cursor.saturating_add(1), extend);
    }

    /// Moves the cursor to the start of the current logical line.
    pub(crate) fn move_home(&mut self, extend: bool) {
        let chars: Vec<char> = self.text.chars().take(self.cursor).collect();
        let target = chars
            .iter()
            .rposition(|&ch| ch == '\n')
            .map_or(0, |pos| pos + 1);
        self.move_cursor_to(target, extend);
    }

    /// Moves the cursor to the end of the current logical line.
    pub(crate) fn move_end(&mut self, extend: bool) {
        let target = self
            .text
            .chars()
            .skip(self.cursor)
            .position(|ch| ch == '\n')
            .map_or_else(|| self.char_len(), |offset| self.cursor + offset);
        self.move_cursor_to(target, extend);
    }

    /// Moves the cursor up one visual row for `wrap_width`, optionally extending the selection.
    pub(crate) fn move_up(&mut self, wrap_width: usize, extend: bool) {
        let lines = self.visual_lines(wrap_width);
        let (row, col) = cursor_visual_pos_in(&lines, self.cursor);
        if row == 0 {
            self.move_cursor_to(0, extend);
        } else {
            let target = offset_for_visual_pos_in(&lines, row - 1, col);
            self.move_cursor_to(target, extend);
        }
    }

    /// Moves the cursor down one visual row for `wrap_width`, optionally extending the selection.
    pub(crate) fn move_down(&mut self, wrap_width: usize, extend: bool) {
        let lines = self.visual_lines(wrap_width);
        let (row, col) = cursor_visual_pos_in(&lines, self.cursor);
        if row + 1 >= lines.len() {
            self.move_cursor_to(self.char_len(), extend);
        } else {
            let target = offset_for_visual_pos_in(&lines, row + 1, col);
            self.move_cursor_to(target, extend);
        }
    }

    /// Applies a keyboard edit or navigation key to the editor.
    pub(crate) fn handle_key(&mut self, key: KeyEvent, wrap_width: usize) -> EditOutcome {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        if ctrl {
            return match key.code {
                KeyCode::Char('a') | KeyCode::Char('A') => {
                    self.select_all();
                    EditOutcome::Moved
                }
                KeyCode::Char('u') | KeyCode::Char('U') => {
                    if self.is_empty() {
                        EditOutcome::Ignored
                    } else {
                        self.clear();
                        EditOutcome::Changed
                    }
                }
                KeyCode::Char('w') | KeyCode::Char('W') | KeyCode::Backspace => {
                    let before = self.text.len();
                    self.delete_word_backward();
                    if self.text.len() != before {
                        EditOutcome::Changed
                    } else {
                        EditOutcome::Ignored
                    }
                }
                KeyCode::Char('j') | KeyCode::Char('J') => {
                    self.insert_newline();
                    EditOutcome::Changed
                }
                KeyCode::Left => {
                    self.move_home(shift);
                    EditOutcome::Moved
                }
                KeyCode::Right => {
                    self.move_end(shift);
                    EditOutcome::Moved
                }
                _ => EditOutcome::Ignored,
            };
        }
        match key.code {
            KeyCode::Char(character) if !alt => {
                self.insert_char(character);
                EditOutcome::Changed
            }
            KeyCode::Enter => {
                self.insert_newline();
                EditOutcome::Changed
            }
            KeyCode::Backspace => {
                let before = self.text.len();
                self.backspace();
                if self.text.len() != before {
                    EditOutcome::Changed
                } else {
                    EditOutcome::Ignored
                }
            }
            KeyCode::Delete => {
                let before = self.text.len();
                self.delete();
                if self.text.len() != before {
                    EditOutcome::Changed
                } else {
                    EditOutcome::Ignored
                }
            }
            KeyCode::Left => {
                self.move_left(shift);
                EditOutcome::Moved
            }
            KeyCode::Right => {
                self.move_right(shift);
                EditOutcome::Moved
            }
            KeyCode::Up => {
                self.move_up(wrap_width, shift);
                EditOutcome::Moved
            }
            KeyCode::Down => {
                self.move_down(wrap_width, shift);
                EditOutcome::Moved
            }
            KeyCode::Home => {
                self.move_home(shift);
                EditOutcome::Moved
            }
            KeyCode::End => {
                self.move_end(shift);
                EditOutcome::Moved
            }
            _ => EditOutcome::Ignored,
        }
    }
}

fn sanitize_inserted_text(s: &str) -> String {
    s.replace("\r\n", "\n")
        .replace('\r', "\n")
        .chars()
        .filter(|&ch| ch == '\n' || ch == '\t' || !ch.is_control())
        .collect()
}

fn cursor_visual_pos_in(lines: &[VisualLine], cursor: usize) -> (usize, usize) {
    for (row, line) in lines.iter().enumerate() {
        let has_soft_next = lines
            .get(row + 1)
            .is_some_and(|next| next.start == line.end);

        let matches = if has_soft_next {
            cursor >= line.start && cursor < line.end
        } else {
            cursor >= line.start && cursor <= line.end
        };
        if matches {
            return (row, cursor - line.start);
        }
    }

    let last_row = lines.len().saturating_sub(1);
    let last_col = lines.last().map_or(0, |line| line.end - line.start);
    (last_row, last_col)
}

fn offset_for_visual_pos_in(lines: &[VisualLine], row: usize, col: usize) -> usize {
    if lines.is_empty() {
        return 0;
    }
    let target_row = row.min(lines.len() - 1);
    let line = &lines[target_row];
    let line_len = line.end - line.start;
    let has_soft_next = lines
        .get(target_row + 1)
        .is_some_and(|next| next.start == line.end);

    let max_col = if has_soft_next && line_len > 0 {
        line_len - 1
    } else {
        line_len
    };
    line.start + col.min(max_col)
}

fn push_wrapped_paragraph(
    chars: &[char],
    start: usize,
    end: usize,
    width: usize,
    out: &mut Vec<VisualLine>,
) {
    if start == end {
        out.push(VisualLine {
            start,
            end,
            text: String::new(),
        });
        return;
    }

    let mut pos = start;
    while pos < end {
        if end - pos <= width {
            let text: String = chars[pos..end].iter().collect();
            out.push(VisualLine {
                start: pos,
                end,
                text,
            });
            break;
        }

        let limit = pos + width;
        let break_at = chars[pos..limit]
            .iter()
            .rposition(|&ch| ch == ' ' || ch == '\t')
            .map_or(limit, |rel| pos + rel + 1);

        let text: String = chars[pos..break_at].iter().collect();
        out.push(VisualLine {
            start: pos,
            end: break_at,
            text,
        });
        pos = break_at;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_accents_insert_move_and_delete_safely() {
        let mut editor = TextEditor::new();
        editor.insert_str("ação café");
        assert_eq!(editor.text(), "ação café");
        assert_eq!(editor.cursor_char_index(), 9);

        editor.move_left(false);
        editor.move_left(false);
        editor.insert_char('!');
        assert_eq!(editor.text(), "ação ca!fé");

        editor.backspace();
        assert_eq!(editor.text(), "ação café");

        editor.move_home(false);
        editor.move_right(true);
        editor.move_right(true);
        assert_eq!(editor.selected_text().as_deref(), Some("aç"));
        editor.insert_str("é");
        assert_eq!(editor.text(), "éão café");
    }

    #[test]
    fn click_to_cursor_on_wrapped_and_multiline_text() {
        let mut editor = TextEditor::new();
        editor.set_text("hello world\nsecond line");

        let lines = editor.visual_lines(7);
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[0].text, "hello ");
        assert_eq!(lines[1].text, "world");
        assert_eq!(lines[2].text, "second ");
        assert_eq!(lines[3].text, "line");

        editor.click_at(1, 2, 7);
        assert_eq!(editor.cursor_char_index(), 8); // 'r' in "world"
        assert_eq!(editor.cursor_visual_pos(7), (1, 2));

        editor.click_at(3, 1, 7);
        assert_eq!(editor.cursor_char_index(), 20); // 'i' in "line"
        assert_eq!(editor.cursor_visual_pos(7), (3, 1));
    }

    #[test]
    fn drag_selection_and_backspace_or_replace() {
        let mut editor = TextEditor::new();
        editor.set_text("alpha beta gamma");

        editor.click_at(0, 6, 40);
        editor.drag_to(0, 10, 40);
        assert_eq!(editor.selected_range(), Some((6, 10)));
        assert_eq!(editor.selected_text().as_deref(), Some("beta"));

        editor.insert_str("delta");
        assert_eq!(editor.text(), "alpha delta gamma");
        assert_eq!(editor.selected_range(), None);

        editor.click_at(0, 11, 40);
        editor.drag_to(0, 5, 40);
        assert_eq!(editor.selected_text().as_deref(), Some(" delta"));
        editor.backspace();
        assert_eq!(editor.text(), "alpha gamma");
    }

    #[test]
    fn select_all_and_delete() {
        let mut editor = TextEditor::new();
        editor.set_text("line one\nline two");
        editor.select_all();
        assert_eq!(
            editor.selected_text().as_deref(),
            Some("line one\nline two")
        );

        editor.delete();
        assert!(editor.is_empty());
        assert_eq!(editor.cursor_char_index(), 0);
        assert_eq!(editor.selected_range(), None);
    }

    #[test]
    fn insert_str_normalizes_crlf_and_replaces_selection() {
        let mut editor = TextEditor::new();
        editor.set_text("hello world");
        editor.click_at(0, 6, 40);
        editor.drag_to(0, 11, 40);
        editor.insert_str("line1\r\nline2");

        assert_eq!(editor.text(), "hello line1\nline2");
        assert_eq!(editor.cursor_char_index(), 17);
    }

    #[test]
    fn move_up_and_down_across_wrapped_lines() {
        let mut editor = TextEditor::new();
        editor.set_text("hi world again");

        // wrap_width = 6:
        // row 0: "hi " (0..3)
        // row 1: "world " (3..9)
        // row 2: "again" (9..14)
        let lines = editor.visual_lines(6);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].text, "hi ");
        assert_eq!(lines[1].text, "world ");
        assert_eq!(lines[2].text, "again");

        // Cursor starts at end (row 2, col 5)
        assert_eq!(editor.cursor_visual_pos(6), (2, 5));

        editor.move_up(6, false);
        assert_eq!(editor.cursor_visual_pos(6), (1, 5));

        editor.move_up(6, false);
        assert_eq!(editor.cursor_visual_pos(6), (0, 2));

        editor.move_down(6, false);
        assert_eq!(editor.cursor_visual_pos(6), (1, 2));

        editor.move_down(6, false);
        assert_eq!(editor.cursor_visual_pos(6), (2, 2));
    }

    #[test]
    fn shift_left_and_right_extend_selection() {
        let mut editor = TextEditor::new();
        editor.set_text("abcdef");
        editor.click_at(0, 3, 20);

        editor.move_left(true);
        editor.move_left(true);
        assert_eq!(editor.selected_text().as_deref(), Some("bc"));

        editor.move_right(true);
        assert_eq!(editor.selected_text().as_deref(), Some("c"));

        editor.move_right(true);
        assert_eq!(editor.selected_range(), None);

        editor.move_right(true);
        assert_eq!(editor.selected_text().as_deref(), Some("d"));
    }

    #[test]
    fn auto_grow_height_scrolling_and_scrolled_mouse_selection() {
        let mut editor = TextEditor::new();
        editor.set_text("r0\nr1\nr2\nr3\nr4\nr5\nr6");

        assert_eq!(editor.desired_height(20, DEFAULT_MAX_VISIBLE_ROWS), 5);

        // Cursor is on row 6; ensure_cursor_visible scrolls to show rows 2..=6.
        editor.ensure_cursor_visible(20, DEFAULT_MAX_VISIBLE_ROWS);
        assert_eq!(editor.scroll_offset(), 2);

        // Visible row 0 corresponds to absolute row 2 ("r2").
        editor.click_at(0, 0, 20);
        editor.drag_to(0, 2, 20);
        assert_eq!(editor.selected_text().as_deref(), Some("r2"));

        // Wheel scroll up and down.
        editor.scroll_up(1);
        assert_eq!(editor.scroll_offset(), 1);
        editor.scroll_down(10, 20, DEFAULT_MAX_VISIBLE_ROWS);
        assert_eq!(editor.scroll_offset(), 2);

        // Moving cursor to top and ensuring visibility resets scroll_offset to 0.
        editor.click_at(0, 0, 20); // abs row 2
        editor.move_up(20, false);
        editor.move_up(20, false);
        editor.ensure_cursor_visible(20, DEFAULT_MAX_VISIBLE_ROWS);
        assert_eq!(editor.scroll_offset(), 0);
    }

    #[test]
    fn delete_word_backward_removes_previous_word() {
        let mut editor = TextEditor::new();
        editor.set_text("hello world   ");
        editor.delete_word_backward();
        assert_eq!(editor.text(), "hello ");
        editor.delete_word_backward();
        assert_eq!(editor.text(), "");
    }

    #[test]
    fn insert_str_sanitizes_control_chars_while_keeping_newlines_and_tabs() {
        let mut editor = TextEditor::new();
        editor.insert_str("hi\x1b[31m\x00\x07\tthere\r\nnext\x7f!");
        assert_eq!(editor.text(), "hi[31m\tthere\nnext!");
    }

    #[test]
    fn set_cursor_clamps_and_clears_selection() {
        let mut editor = TextEditor::new();
        editor.set_text("ação");
        editor.select_all();
        assert!(editor.selected_range().is_some());

        editor.set_cursor(2);
        assert_eq!(editor.cursor_char_index(), 2);
        assert_eq!(editor.selected_range(), None);

        editor.set_cursor(99);
        assert_eq!(editor.cursor_char_index(), 4);
    }

    #[test]
    fn handle_key_covers_editing_and_navigation() {
        let mut editor = TextEditor::new();
        assert_eq!(
            editor.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE), 20),
            EditOutcome::Changed
        );
        assert_eq!(
            editor.handle_key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE), 20),
            EditOutcome::Changed
        );
        assert_eq!(
            editor.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::CONTROL), 20),
            EditOutcome::Moved
        );
        assert_eq!(editor.cursor_char_index(), 0);
        assert_eq!(
            editor.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL), 20),
            EditOutcome::Changed
        );
        assert!(editor.is_empty());
        assert_eq!(
            editor.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL), 20),
            EditOutcome::Ignored
        );
    }
}
