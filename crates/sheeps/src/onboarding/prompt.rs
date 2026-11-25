//! One-key confirmation for the detected engine.
//!
//! The prompt is deliberately a single line: `enter` accepts the
//! recommendation, typing an engine id overrides it and `q` leaves without
//! writing anything.

use std::io::{self, BufRead, Write};

use sheeps_core::onboarding::{is_supported_engine, supported_engine_ids};

/// What the human chose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Choice {
    /// Accept the current recommendation.
    Accept,
    /// Use another supported engine id.
    Engine(String),
    /// Leave onboarding without writing a config.
    Quit,
}

/// Reads one answer. Blank input accepts, `q`/`quit` exits, anything else is
/// interpreted as an engine id.
pub(crate) fn read_choice<R: BufRead, W: Write>(
    reader: &mut R,
    writer: &mut W,
    recommended: &str,
) -> io::Result<Choice> {
    write!(
        writer,
        "accept {recommended}? [enter] yes - type an engine id to change - [q] quit\n> "
    )?;
    writer.flush()?;

    let mut line = String::new();
    let read = reader.read_line(&mut line)?;
    if read == 0 {
        return Ok(Choice::Accept);
    }
    let value = line.trim().to_lowercase();
    if value.is_empty() {
        Ok(Choice::Accept)
    } else if value == "q" || value == "quit" {
        Ok(Choice::Quit)
    } else {
        Ok(Choice::Engine(value))
    }
}

/// Lowercase list of supported ids, used after an invalid answer.
pub(crate) fn supported_list() -> String {
    supported_engine_ids().join(", ")
}

/// Whether the typed value can be an engine at all.
pub(crate) fn is_known_engine(value: &str) -> bool {
    is_supported_engine(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(input: &str) -> Choice {
        let mut reader = io::Cursor::new(input.as_bytes().to_vec());
        let mut output = Vec::new();
        read_choice(&mut reader, &mut output, "opencode").expect("prompt reads")
    }

    #[test]
    fn enter_accepts_the_recommendation() {
        assert_eq!(answer("\n"), Choice::Accept);
        assert_eq!(answer("   \n"), Choice::Accept);
    }

    #[test]
    fn typing_an_engine_overrides_it() {
        assert_eq!(answer("CODEX\n"), Choice::Engine("codex".to_owned()));
    }

    #[test]
    fn q_quits_without_writing() {
        assert_eq!(answer("q\n"), Choice::Quit);
        assert_eq!(answer("quit\n"), Choice::Quit);
    }

    #[test]
    fn eof_accepts_the_default() {
        assert_eq!(answer(""), Choice::Accept);
    }

    #[test]
    fn supported_list_is_lowercase() {
        let list = supported_list();
        assert!(list.contains("opencode"));
        assert!(!list.chars().any(char::is_uppercase));
        assert!(is_known_engine("codex"));
        assert!(!is_known_engine("unknown-engine"));
    }
}
