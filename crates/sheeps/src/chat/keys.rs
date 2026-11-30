//! Chat key mapping. Pure, testable and independent of the terminal.
//!
//! `enter` only sends in the composer. Inside a gate it decides nothing; the
//! decision requires `a`, `t`, `f` or `d` after the exact visible command.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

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
    Quit,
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
        Mode::Palette | Mode::Help | Mode::Queue | Mode::Diag | Mode::PolicyReview => {
            match key.code {
                KeyCode::Esc => UiAction::CloseOverlay,
                _ => UiAction::Ignore,
            }
        }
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
            KeyCode::Char('y') if control(&key) => UiAction::CopyLast,
            KeyCode::Char('?') => UiAction::Help,
            _ => UiAction::Ignore,
        },
    }
}

/// Applies a text edit. Returns `true` when the buffer changed.
pub fn edit_composer(key: KeyEvent, text: &mut String, cursor: &mut usize) -> bool {
    if control(&key) {
        return match key.code {
            KeyCode::Char('u') => {
                let changed = !text.is_empty();
                text.clear();
                *cursor = 0;
                changed
            }
            KeyCode::Char('j') => {
                insert(text, cursor, '\n');
                true
            }
            _ => false,
        };
    }
    match key.code {
        KeyCode::Char(character) => {
            insert(text, cursor, character);
            true
        }
        KeyCode::Enter => {
            insert(text, cursor, '\n');
            true
        }
        KeyCode::Backspace => {
            if *cursor == 0 {
                return false;
            }
            let index = byte_index(text, *cursor - 1);
            let next = byte_index(text, *cursor);
            text.replace_range(index..next, "");
            *cursor -= 1;
            true
        }
        KeyCode::Delete => {
            if *cursor >= text.chars().count() {
                return false;
            }
            let index = byte_index(text, *cursor);
            let next = byte_index(text, *cursor + 1);
            text.replace_range(index..next, "");
            true
        }
        KeyCode::Left => {
            *cursor = cursor.saturating_sub(1);
            false
        }
        KeyCode::Right => {
            if *cursor < text.chars().count() {
                *cursor += 1;
            }
            false
        }
        KeyCode::Home => {
            *cursor = 0;
            false
        }
        KeyCode::End => {
            *cursor = text.chars().count();
            false
        }
        _ => false,
    }
}

fn insert(text: &mut String, cursor: &mut usize, character: char) {
    let index = byte_index(text, *cursor);
    text.insert(index, character);
    *cursor += 1;
}

fn byte_index(text: &str, character_index: usize) -> usize {
    text.char_indices()
        .nth(character_index)
        .map(|(index, _)| index)
        .unwrap_or(text.len())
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
    fn editing_respects_cursor_and_unicode() {
        let mut text = String::from("ab");
        let mut cursor = 2;
        assert!(edit_composer(
            key(KeyCode::Char('ç'), KeyModifiers::NONE),
            &mut text,
            &mut cursor
        ));
        assert_eq!(text, "abç");
        assert_eq!(cursor, 3);
        assert!(edit_composer(
            key(KeyCode::Backspace, KeyModifiers::NONE),
            &mut text,
            &mut cursor
        ));
        assert_eq!(text, "ab");
        assert_eq!(cursor, 2);
        edit_composer(
            key(KeyCode::Home, KeyModifiers::NONE),
            &mut text,
            &mut cursor,
        );
        assert!(edit_composer(
            key(KeyCode::Delete, KeyModifiers::NONE),
            &mut text,
            &mut cursor
        ));
        assert_eq!(text, "b");
    }

    #[test]
    fn ctrl_u_clears_without_breaking_cursor() {
        let mut text = String::from("hello");
        let mut cursor = 5;
        assert!(edit_composer(
            key(KeyCode::Char('u'), KeyModifiers::CONTROL),
            &mut text,
            &mut cursor
        ));
        assert!(text.is_empty());
        assert_eq!(cursor, 0);
    }
}
