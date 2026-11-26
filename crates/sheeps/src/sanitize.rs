//! Terminal text sanitizing.
//!
//! Every string that reaches a terminal, a log line or a rendered cell passes
//! through here. Control characters would let a name or a parse error move the
//! cursor, clear the screen or forge a prompt, and unicode format characters
//! would make two different names render the same. Both are dropped.

/// Whether a character may reach the terminal.
pub(crate) fn keeps(ch: char) -> bool {
    !ch.is_control() && !is_format(ch)
}

/// Drops control and unicode format characters from one line of text.
pub(crate) fn text(input: &str) -> String {
    input.chars().filter(|ch| keeps(*ch)).collect()
}

/// Unicode `Cf` (format) code points that have no place in a terminal cell.
fn is_format(ch: char) -> bool {
    matches!(
        ch,
        '\u{00AD}'
            | '\u{061C}'
            | '\u{070F}'
            | '\u{0890}'..='\u{0891}'
            | '\u{08E2}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206F}'
            | '\u{FEFF}'
            | '\u{FFF9}'..='\u{FFFB}'
            | '\u{110BD}'
            | '\u{110CD}'
            | '\u{1BCA0}'..='\u{1BCA3}'
            | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0001}'
            | '\u{E0020}'..='\u{E007F}'
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drops_escape_and_cursor_control() {
        let dirty = "safe\u{1b}[2J\u{1b}[31mred\u{7}\u{0}";
        assert_eq!(text(dirty), "safe[2J[31mred");
    }

    #[test]
    fn drops_bidi_and_zero_width_characters() {
        let dirty = "scout\u{200b}\u{202e}fx\u{feff}";
        assert_eq!(text(dirty), "scoutfx");
    }

    #[test]
    fn keeps_ordinary_text_and_ornaments() {
        let text_value = "bento · #sheeps ~ ok";
        assert_eq!(text(text_value), text_value);
    }
}
