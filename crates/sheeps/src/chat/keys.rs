//! Chat key mapping. Pure, testable and independent of the terminal.
//!
//! `enter` only sends in the composer. Inside a gate it decides nothing; the
//! decision requires `a`, `t`, `f` or `d` after the exact visible command.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::text_editor::TextEditor;

/// Active screen region.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Composer,
    Gate,
    AutoContinuePrompt,
    Palette,
    Help,
    Queue,
    Diag,
    PolicyReview,
    Sessions,
    Artifact,
    QuitConfirm,
}

/// Resolved UI action. It carries no domain payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiAction {
    Send,
    Queue,
    Newline,
    Cancel,
    ApproveOnce,
    ApproveTurn,
    ApproveFlock,
    Deny,
    AutoContinueOnce,
    AutoContinueAlways,
    AutoContinueManual,
    ToggleSidebar,
    Palette,
    CloseOverlay,
    Help,
    Diag,
    CopyLast,
    Paste,
    Quit,
    QuitConfirmYes,
    QuitConfirmNo,
    MoveUp,
    MoveDown,
    Select,
    CancelQueueItem,
    ResendQueueItem,
    MarkDelivered,
    RevokeGrant,
    ArchiveSession,
    NewSession,
    Ignore,
}

/// Action exposed to the coordinator and the palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComposerAction {
    Send,
    Queue,
    Cancel,
    ApproveOnce,
    ApproveTurn,
    ApproveFlock,
    Deny,
    ToggleSidebar,
    OpenQueue,
    CopyLast,
    Help,
    Diag,
    Quiet,
    Quit,
    Diff,
    Log,
    Checks,
    Export,
    Bots,
    Sessions,
    NewSession,
    ArchiveSession,
    Reconnect,
    ResumeSession,
    OpenArtifact,
}

fn control(key: &KeyEvent) -> bool {
    key.modifiers.contains(KeyModifiers::CONTROL)
}

fn shift(key: &KeyEvent) -> bool {
    key.modifiers.contains(KeyModifiers::SHIFT)
}

/// Translates one key in the current region.
pub fn map_key(mode: Mode, key: KeyEvent) -> UiAction {
    match mode {
        Mode::Palette | Mode::Help | Mode::PolicyReview | Mode::Artifact => match key.code {
            KeyCode::Esc => UiAction::CloseOverlay,
            KeyCode::Up => UiAction::MoveUp,
            KeyCode::Down => UiAction::MoveDown,
            _ => UiAction::Ignore,
        },
        Mode::Queue => match key.code {
            KeyCode::Esc => UiAction::CloseOverlay,
            KeyCode::Up | KeyCode::Char('k') => UiAction::MoveUp,
            KeyCode::Down | KeyCode::Char('j') => UiAction::MoveDown,
            KeyCode::Char('c') => UiAction::CancelQueueItem,
            KeyCode::Char('r') => UiAction::ResendQueueItem,
            KeyCode::Char('m') => UiAction::MarkDelivered,
            _ => UiAction::Ignore,
        },
        Mode::Diag => match key.code {
            KeyCode::Esc => UiAction::CloseOverlay,
            KeyCode::Up | KeyCode::Char('k') => UiAction::MoveUp,
            KeyCode::Down | KeyCode::Char('j') => UiAction::MoveDown,
            KeyCode::Char('x') => UiAction::RevokeGrant,
            _ => UiAction::Ignore,
        },
        Mode::Sessions => match key.code {
            KeyCode::Esc => UiAction::CloseOverlay,
            KeyCode::Up | KeyCode::Char('k') => UiAction::MoveUp,
            KeyCode::Down | KeyCode::Char('j') => UiAction::MoveDown,
            KeyCode::Enter => UiAction::Select,
            KeyCode::Char('a') => UiAction::ArchiveSession,
            KeyCode::Char('n') => UiAction::NewSession,
            _ => UiAction::Ignore,
        },
        Mode::QuitConfirm => match key.code {
            KeyCode::Char('y') | KeyCode::Char('Y') => UiAction::QuitConfirmYes,
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => UiAction::QuitConfirmNo,
            _ => UiAction::Ignore,
        },
        Mode::Gate => match key.code {
            KeyCode::Char(character) => match character.to_ascii_lowercase() {
                'a' => UiAction::ApproveOnce,
                't' => UiAction::ApproveTurn,
                'f' => UiAction::ApproveFlock,
                'd' => UiAction::Deny,
                _ => UiAction::Ignore,
            },
            _ => UiAction::Ignore,
        },
        Mode::AutoContinuePrompt => match key.code {
            KeyCode::Char('1') => UiAction::AutoContinueOnce,
            KeyCode::Char('2') => UiAction::AutoContinueAlways,
            KeyCode::Char('3') | KeyCode::Esc => UiAction::AutoContinueManual,
            _ => UiAction::Ignore,
        },
        Mode::Composer => match key.code {
            KeyCode::Enter if control(&key) => UiAction::Queue,
            KeyCode::Enter if shift(&key) => UiAction::Newline,
            KeyCode::Enter => UiAction::Send,
            KeyCode::Char('j') if control(&key) => UiAction::Newline,
            KeyCode::Esc => UiAction::Cancel,
            KeyCode::Char('p') if control(&key) => UiAction::Palette,
            KeyCode::Char('b') if control(&key) => UiAction::ToggleSidebar,
            KeyCode::Char('q') if control(&key) => UiAction::Quit,
            KeyCode::Char('v') if control(&key) => UiAction::Paste,
            KeyCode::Char('y') if control(&key) => UiAction::CopyLast,
            KeyCode::Char('?') => UiAction::Help,
            _ => UiAction::Ignore,
        },
    }
}

/// Handles `Ctrl+C` while focused in the composer.
///
/// Clears all composer text (plus selection and scroll) and returns `true` when
/// non-empty; returns `false` when empty so the caller can exit/interrupt.
pub(crate) fn handle_ctrl_c(editor: &mut TextEditor) -> bool {
    if editor.is_empty() {
        false
    } else {
        editor.clear();
        true
    }
}

/// Applies a keyboard edit or navigation key to [`TextEditor`].
///
/// Returns `true` when the text content changed.
pub(crate) fn edit_editor(key: KeyEvent, editor: &mut TextEditor, wrap_width: usize) -> bool {
    editor.handle_key(key, wrap_width) == crate::text_editor::EditOutcome::Changed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    #[test]
    fn enter_sends_and_ctrl_enter_queues() {
        assert_eq!(
            map_key(Mode::Composer, key(KeyCode::Enter, KeyModifiers::NONE)),
            UiAction::Send
        );
        assert_eq!(
            map_key(Mode::Composer, key(KeyCode::Enter, KeyModifiers::CONTROL)),
            UiAction::Queue
        );
        assert_eq!(
            map_key(Mode::Composer, key(KeyCode::Enter, KeyModifiers::SHIFT)),
            UiAction::Newline
        );
    }

    #[test]
    fn enter_never_decides_a_gate() {
        for modifiers in [
            KeyModifiers::NONE,
            KeyModifiers::CONTROL,
            KeyModifiers::SHIFT,
        ] {
            assert_eq!(
                map_key(Mode::Gate, key(KeyCode::Enter, modifiers)),
                UiAction::Ignore
            );
        }
        assert_eq!(
            map_key(Mode::Gate, key(KeyCode::Char('a'), KeyModifiers::NONE)),
            UiAction::ApproveOnce
        );
        assert_eq!(
            map_key(Mode::Gate, key(KeyCode::Char('d'), KeyModifiers::NONE)),
            UiAction::Deny
        );
    }

    #[test]
    fn auto_continue_prompt_maps_one_two_three_and_esc() {
        assert_eq!(
            map_key(
                Mode::AutoContinuePrompt,
                key(KeyCode::Char('1'), KeyModifiers::NONE)
            ),
            UiAction::AutoContinueOnce
        );
        assert_eq!(
            map_key(
                Mode::AutoContinuePrompt,
                key(KeyCode::Char('2'), KeyModifiers::NONE)
            ),
            UiAction::AutoContinueAlways
        );
        assert_eq!(
            map_key(
                Mode::AutoContinuePrompt,
                key(KeyCode::Char('3'), KeyModifiers::NONE)
            ),
            UiAction::AutoContinueManual
        );
        assert_eq!(
            map_key(
                Mode::AutoContinuePrompt,
                key(KeyCode::Esc, KeyModifiers::NONE)
            ),
            UiAction::AutoContinueManual
        );
        assert_eq!(
            map_key(
                Mode::AutoContinuePrompt,
                key(KeyCode::Enter, KeyModifiers::NONE)
            ),
            UiAction::Ignore
        );
    }

    #[test]
    fn ctrl_c_clears_non_empty_composer_and_exits_when_empty() {
        let mut editor = TextEditor::new();
        editor.set_text("line1\nline2\nline3\nline4\nline5\nline6");
        editor.ensure_cursor_visible(20, 5);
        editor.select_all();
        assert!(!editor.is_empty());
        assert!(editor.selected_range().is_some());
        assert!(editor.scroll_offset() > 0);

        // Non-empty: Ctrl+C clears text, selection, and scroll instead of exiting.
        assert!(handle_ctrl_c(&mut editor));
        assert!(editor.is_empty());
        assert_eq!(editor.cursor_char_index(), 0);
        assert_eq!(editor.selected_range(), None);
        assert_eq!(editor.scroll_offset(), 0);

        // Empty: Ctrl+C returns false so the caller exits/interrupts.
        assert!(!handle_ctrl_c(&mut editor));
    }

    #[test]
    fn ctrl_a_select_all_and_delete_or_replace() {
        let mut editor = TextEditor::new();
        editor.set_text("hello world");

        assert!(!edit_editor(
            key(KeyCode::Char('a'), KeyModifiers::CONTROL),
            &mut editor,
            40
        ));
        assert_eq!(editor.selected_text().as_deref(), Some("hello world"));

        assert!(edit_editor(
            key(KeyCode::Delete, KeyModifiers::NONE),
            &mut editor,
            40
        ));
        assert!(editor.is_empty());

        editor.set_text("alpha beta");
        edit_editor(key(KeyCode::Left, KeyModifiers::SHIFT), &mut editor, 40);
        edit_editor(key(KeyCode::Left, KeyModifiers::SHIFT), &mut editor, 40);
        assert_eq!(editor.selected_text().as_deref(), Some("ta"));
        assert!(edit_editor(
            key(KeyCode::Char('!'), KeyModifiers::NONE),
            &mut editor,
            40
        ));
        assert_eq!(editor.text(), "alpha be!");
    }

    #[test]
    fn ctrl_v_maps_to_paste() {
        assert_eq!(
            map_key(
                Mode::Composer,
                key(KeyCode::Char('v'), KeyModifiers::CONTROL)
            ),
            UiAction::Paste
        );
    }
}
