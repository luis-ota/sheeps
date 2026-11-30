//! System clipboard integration (local tools + OSC-52) and terminal screen drag selection.

use std::io::{self, ErrorKind, IsTerminal, Read, Write};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use base64::Engine;
use ratatui::buffer::{Buffer, CellDiffOption};
use ratatui::layout::{Position, Rect};
use ratatui::style::Color;
use ratatui::text::Span;

const LOCAL_COPY_TIMEOUT: Duration = Duration::from_millis(500);
const LOCAL_COPY_POLL: Duration = Duration::from_millis(10);
/// Maximum raw byte length emitted via OSC-52 (~100 KB base64).
const MAX_OSC52_BYTES: usize = 74_994;

const COPY_TOOLS: &[(&str, &[&str])] = &[
    ("wl-copy", &[]),
    ("xclip", &["-selection", "clipboard"]),
    ("xsel", &["-ib"]),
    ("pbcopy", &[]),
];

const PASTE_TOOLS: &[(&str, &[&str])] = &[
    ("wl-paste", &["--no-newline"]),
    ("xclip", &["-o", "-selection", "clipboard"]),
    ("xsel", &["-ob"]),
    ("pbpaste", &[]),
];

/// Returns whether the current process appears to be running inside tmux.
fn is_in_tmux() -> bool {
    std::env::var_os("TMUX").is_some_and(|value| !value.is_empty())
}

/// Builds an OSC-52 clipboard sequence, optionally wrapped in a tmux DCS passthrough.
pub(crate) fn osc52_sequence_with_tmux(text: &str, in_tmux: bool) -> String {
    let encoded = base64::engine::general_purpose::STANDARD.encode(text.as_bytes());
    if in_tmux {
        format!("\x1bPtmux;\x1b\x1b]52;c;{encoded}\x07\x1b\\")
    } else {
        format!("\x1b]52;c;{encoded}\x07")
    }
}

/// Builds an OSC-52 clipboard sequence for the current terminal environment.
pub(crate) fn osc52_sequence(text: &str) -> String {
    osc52_sequence_with_tmux(text, is_in_tmux())
}

/// Writes an OSC-52 clipboard sequence directly to the provided writer and flushes it.
pub(crate) fn emit_osc52(writer: &mut impl Write, text: &str) -> io::Result<()> {
    if text.len() > MAX_OSC52_BYTES {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            format!("payload exceeds osc52 limit ({MAX_OSC52_BYTES} bytes)"),
        ));
    }
    writer.write_all(osc52_sequence(text).as_bytes())?;
    writer.flush()
}

/// Copies `text` to the system clipboard via an available local tool and OSC-52.
///
/// Succeeds if either a local clipboard utility or OSC-52 emission succeeds.
pub(crate) fn copy(text: &str) -> Result<(), String> {
    let local_result = copy_local(text);
    let osc52_result = {
        let mut stdout = io::stdout();
        if !stdout.is_terminal() {
            Err("stdout is not a terminal".to_owned())
        } else {
            emit_osc52(&mut stdout, text).map_err(|err| err.to_string().to_lowercase())
        }
    };

    if local_result.is_ok() || osc52_result.is_ok() {
        Ok(())
    } else {
        let local_err = local_result.err().unwrap_or_default();
        let osc52_err = osc52_result.err().unwrap_or_default();
        Err(format!(
            "clipboard copy failed: {local_err}; osc52: {osc52_err}"
        ))
    }
}

fn copy_local(text: &str) -> Result<(), String> {
    let mut saw_tool = false;
    let mut last_error = String::new();

    for &(program, args) in COPY_TOOLS {
        match run_copy_tool(program, args, text.as_bytes()) {
            Ok(()) => return Ok(()),
            Err(ToolError::NotFound) => continue,
            Err(ToolError::Failed(msg)) => {
                saw_tool = true;
                last_error = msg;
            }
        }
    }

    if saw_tool {
        Err(last_error)
    } else {
        Err("no clipboard tool found".to_owned())
    }
}

enum ToolError {
    NotFound,
    Failed(String),
}

fn wait_with_timeout(
    child: &mut Child,
    program: &str,
    deadline: Instant,
) -> Result<ExitStatus, ToolError> {
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(ToolError::Failed(format!("{program} timed out")));
                }
                thread::sleep(LOCAL_COPY_POLL);
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(ToolError::Failed(format!(
                    "{program} wait failed: {}",
                    err.to_string().to_lowercase()
                )));
            }
        }
    }
}

fn run_copy_tool(program: &str, args: &[&str], bytes: &[u8]) -> Result<(), ToolError> {
    let mut child = match Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(err) if err.kind() == ErrorKind::NotFound => return Err(ToolError::NotFound),
        Err(err) => {
            return Err(ToolError::Failed(format!(
                "{program} failed to start: {}",
                err.to_string().to_lowercase()
            )));
        }
    };

    let writer_handle = child.stdin.take().map(|mut stdin| {
        let payload = bytes.to_vec();
        thread::spawn(move || stdin.write_all(&payload))
    });

    let deadline = Instant::now() + LOCAL_COPY_TIMEOUT;
    let status = wait_with_timeout(&mut child, program, deadline)?;

    let write_result = writer_handle.map(|handle| {
        handle
            .join()
            .map_err(|_| ToolError::Failed(format!("{program} stdin writer panicked")))
    });

    if !status.success() {
        return Err(ToolError::Failed(format!(
            "{program} exited with status {status}"
        )));
    }

    if let Some(res) = write_result {
        match res? {
            Ok(()) => {}
            Err(err) => {
                return Err(ToolError::Failed(format!(
                    "{program} stdin write failed: {}",
                    err.to_string().to_lowercase()
                )));
            }
        }
    }

    Ok(())
}

fn run_paste_tool(program: &str, args: &[&str]) -> Result<Vec<u8>, ToolError> {
    let mut child = match Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(err) if err.kind() == ErrorKind::NotFound => return Err(ToolError::NotFound),
        Err(err) => {
            return Err(ToolError::Failed(format!(
                "{program} failed to run: {}",
                err.to_string().to_lowercase()
            )));
        }
    };

    let reader_handle = child.stdout.take().map(|mut stdout| {
        thread::spawn(move || {
            let mut out = Vec::new();
            stdout.read_to_end(&mut out).map(|_| out)
        })
    });

    let deadline = Instant::now() + LOCAL_COPY_TIMEOUT;
    let status = wait_with_timeout(&mut child, program, deadline)?;

    let read_result = reader_handle.map(|handle| {
        handle
            .join()
            .map_err(|_| ToolError::Failed(format!("{program} stdout reader panicked")))
    });

    if !status.success() {
        return Err(ToolError::Failed(format!(
            "{program} exited with status {status}"
        )));
    }

    match read_result {
        Some(res) => res?.map_err(|err| {
            ToolError::Failed(format!(
                "{program} stdout read failed: {}",
                err.to_string().to_lowercase()
            ))
        }),
        None => Ok(Vec::new()),
    }
}

/// Reads UTF-8 text from the system clipboard using the first working local tool on `PATH`.
pub(crate) fn paste() -> Result<String, String> {
    let mut saw_tool = false;
    let mut last_error = String::new();

    for &(program, args) in PASTE_TOOLS {
        let stdout = match run_paste_tool(program, args) {
            Ok(bytes) => bytes,
            Err(ToolError::NotFound) => continue,
            Err(ToolError::Failed(msg)) => {
                saw_tool = true;
                last_error = msg;
                continue;
            }
        };

        let text = String::from_utf8(stdout)
            .map_err(|_| "clipboard does not contain valid utf-8".to_owned())?;
        if text.is_empty() {
            return Err("clipboard is empty".to_owned());
        }
        return Ok(text);
    }

    if saw_tool {
        Err(last_error)
    } else {
        Err("no clipboard tool found".to_owned())
    }
}

/// Tracks a mouse drag selection across a rendered Ratatui [`Buffer`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ScreenSelection {
    anchor: Option<(u16, u16)>,
    current: Option<(u16, u16)>,
}

impl ScreenSelection {
    /// Creates an empty screen selection.
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Starts a new selection at `(col, row)`.
    pub(crate) fn start(&mut self, col: u16, row: u16) {
        self.anchor = Some((col, row));
        self.current = Some((col, row));
    }

    /// Updates the moving endpoint of an active selection.
    pub(crate) fn update(&mut self, col: u16, row: u16) {
        if self.anchor.is_some() {
            self.current = Some((col, row));
        }
    }

    /// Clears the selection state.
    pub(crate) fn clear(&mut self) {
        self.anchor = None;
        self.current = None;
    }

    /// Returns `true` if a selection has been started.
    pub(crate) fn is_active(&self) -> bool {
        self.anchor.is_some() && self.current.is_some()
    }

    /// Returns `true` if the pointer moved away from the anchor cell.
    pub(crate) fn has_drag(&self) -> bool {
        matches!((self.anchor, self.current), (Some(anchor), Some(current)) if anchor != current)
    }

    /// Returns normalized `((start_col, start_row), (end_col, end_row))` in reading order.
    fn normalized_bounds(&self) -> Option<((u16, u16), (u16, u16))> {
        let (a_col, a_row) = self.anchor?;
        let (c_col, c_row) = self.current?;
        if (a_row, a_col) <= (c_row, c_col) {
            Some(((a_col, a_row), (c_col, c_row)))
        } else {
            Some(((c_col, c_row), (a_col, a_row)))
        }
    }

    /// Computes `(row, col_lo, col_hi)` inclusive spans clipped to `area` for an active drag.
    fn selected_row_ranges(&self, area: Rect) -> Vec<(u16, u16, u16)> {
        if !self.has_drag() || area.width == 0 || area.height == 0 {
            return Vec::new();
        }
        let Some(((start_col, start_row), (end_col, end_row))) = self.normalized_bounds() else {
            return Vec::new();
        };

        let min_x = area.left();
        let max_x = area.right().saturating_sub(1);
        let min_y = area.top();
        let max_y = area.bottom().saturating_sub(1);

        if end_row < min_y || start_row > max_y {
            return Vec::new();
        }

        let mut ranges = Vec::new();
        for row in start_row.max(min_y)..=end_row.min(max_y) {
            let row_start = if row == start_row { start_col } else { min_x };
            let row_end = if row == end_row { end_col } else { max_x };
            let col_lo = row_start.max(min_x);
            let col_hi = row_end.min(max_x);
            if col_lo <= col_hi {
                ranges.push((row, col_lo, col_hi));
            }
        }
        ranges
    }

    /// Finishes the selection, clears internal state, and extracts selected text if dragged.
    ///
    /// Returns `None` for a simple click without drag or when the selection contains no text.
    pub(crate) fn finish(&mut self, buf: &Buffer) -> Option<String> {
        let ranges = self.selected_row_ranges(buf.area);
        self.clear();
        if ranges.is_empty() {
            return None;
        }

        let mut lines = Vec::with_capacity(ranges.len());
        for (row, col_lo, col_hi) in ranges {
            let mut line = String::new();
            let mut skip_cols = 0usize;
            for col in col_lo..=col_hi {
                if skip_cols > 0 {
                    skip_cols -= 1;
                    continue;
                }
                if let Some(cell) = buf.cell((col, row))
                    && cell.diff_option != CellDiffOption::Skip
                {
                    let sym = cell.symbol();
                    line.push_str(sym);
                    let width = Span::raw(sym).width();
                    if width > 1 {
                        skip_cols = width - 1;
                    }
                }
            }
            lines.push(line.trim_end_matches(' ').to_owned());
        }

        if lines.iter().all(|line| line.is_empty()) {
            return None;
        }

        Some(lines.join("\n"))
    }

    /// Finishes the selection, copies any extracted text to the clipboard, and returns it.
    pub(crate) fn finish_and_copy(&mut self, buf: &Buffer) -> Option<Result<String, String>> {
        let text = self.finish(buf)?;
        Some(copy(&text).map(|()| text))
    }

    /// Highlights all cells covered by an active drag selection in reading order.
    pub(crate) fn highlight(&self, buf: &mut Buffer, bg: Color, fg: Color) {
        for (row, col_lo, col_hi) in self.selected_row_ranges(buf.area) {
            for col in col_lo..=col_hi {
                if let Some(cell) = buf.cell_mut(Position::new(col, row)) {
                    cell.set_bg(bg).set_fg(fg);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buffer_from_lines(lines: &[&str], width: u16) -> Buffer {
        let height = lines.len() as u16;
        let mut buf = Buffer::empty(Rect::new(0, 0, width, height));
        for (row, line) in lines.iter().enumerate() {
            for (col, ch) in line.chars().enumerate() {
                if col < usize::from(width)
                    && let Some(cell) = buf.cell_mut(Position::new(col as u16, row as u16))
                {
                    cell.set_symbol(&ch.to_string());
                }
            }
        }
        buf
    }

    #[test]
    fn osc52_sequence_standard_and_tmux() {
        let standard = osc52_sequence_with_tmux("hello", false);
        assert_eq!(standard, "\x1b]52;c;aGVsbG8=\x07");

        let tmux = osc52_sequence_with_tmux("hello", true);
        assert_eq!(tmux, "\x1bPtmux;\x1b\x1b]52;c;aGVsbG8=\x07\x1b\\");
    }

    #[test]
    fn emit_osc52_writes_sequence_to_writer() {
        let mut out = Vec::new();
        emit_osc52(&mut out, "sheeps").expect("emit_osc52 should succeed");
        let emitted = String::from_utf8(out).expect("osc52 output must be utf-8");
        assert!(emitted.contains("52;c;c2hlZXBz\x07"));
    }

    #[test]
    fn emit_osc52_rejects_oversized_payload() {
        let mut out = Vec::new();
        let oversized = "a".repeat(MAX_OSC52_BYTES + 1);
        let err = emit_osc52(&mut out, &oversized).expect_err("oversized payload should fail");
        assert_eq!(err.kind(), ErrorKind::InvalidInput);
        assert!(out.is_empty());
    }

    #[test]
    fn screen_selection_skips_wide_char_continuation_cells() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 6, 1));
        buf.set_string(0, 0, "🐑hi", ratatui::style::Style::default());

        let mut sel = ScreenSelection::new();
        sel.start(0, 0);
        sel.update(3, 0);
        assert_eq!(sel.finish(&buf).as_deref(), Some("🐑hi"));

        let mut skipped_buf = buffer_from_lines(&["ab cd"], 5);
        skipped_buf[(2, 0)].diff_option = CellDiffOption::Skip;
        sel.start(0, 0);
        sel.update(4, 0);
        assert_eq!(sel.finish(&skipped_buf).as_deref(), Some("abcd"));
    }

    #[test]
    fn screen_selection_single_line() {
        let buf = buffer_from_lines(&["hello world   "], 14);
        let mut sel = ScreenSelection::new();

        assert!(!sel.is_active());
        assert!(!sel.has_drag());

        sel.start(6, 0);
        assert!(sel.is_active());
        assert!(!sel.has_drag());

        sel.update(10, 0);
        assert!(sel.has_drag());

        let extracted = sel.finish(&buf);
        assert_eq!(extracted.as_deref(), Some("world"));
        assert!(!sel.is_active());
        assert!(!sel.has_drag());
    }

    #[test]
    fn screen_selection_multi_line_trims_trailing_spaces() {
        let buf = buffer_from_lines(&["first line   ", "second line  ", "third line   "], 13);
        let mut sel = ScreenSelection::new();

        sel.start(6, 0);
        sel.update(4, 2);

        let extracted = sel.finish(&buf);
        assert_eq!(extracted.as_deref(), Some("line\nsecond line\nthird"));
    }

    #[test]
    fn screen_selection_reverse_drag_bottom_right_to_top_left() {
        let buf = buffer_from_lines(&["alpha beta  ", "gamma delta ", "epsilon zeta"], 12);
        let mut sel = ScreenSelection::new();

        sel.start(6, 2);
        sel.update(6, 0);

        let extracted = sel.finish(&buf);
        assert_eq!(extracted.as_deref(), Some("beta\ngamma delta\nepsilon"));
    }

    #[test]
    fn screen_selection_click_without_drag_returns_none() {
        let buf = buffer_from_lines(&["hello world"], 11);
        let mut sel = ScreenSelection::new();

        sel.start(3, 0);
        assert!(sel.is_active());
        assert!(!sel.has_drag());

        assert_eq!(sel.finish(&buf), None);
        assert!(!sel.is_active());
    }

    #[test]
    fn screen_selection_highlight_mutates_exact_cells() {
        let mut buf = buffer_from_lines(&["abcde", "fghij", "klmno"], 5);
        let mut sel = ScreenSelection::new();

        // Reverse drag from (2, 2) to (3, 0):
        // row 0: cols 3..=4
        // row 1: cols 0..=4
        // row 2: cols 0..=2
        sel.start(2, 2);
        sel.update(3, 0);
        sel.highlight(&mut buf, Color::Blue, Color::White);

        for row in 0..3u16 {
            for col in 0..5u16 {
                let expected_highlighted = match row {
                    0 => col >= 3,
                    1 => true,
                    2 => col <= 2,
                    _ => false,
                };
                let cell = &buf[(col, row)];
                if expected_highlighted {
                    assert_eq!(cell.bg, Color::Blue, "expected bg at ({col}, {row})");
                    assert_eq!(cell.fg, Color::White, "expected fg at ({col}, {row})");
                } else {
                    assert_eq!(cell.bg, Color::Reset, "unexpected bg at ({col}, {row})");
                    assert_eq!(cell.fg, Color::Reset, "unexpected fg at ({col}, {row})");
                }
            }
        }
    }
}
