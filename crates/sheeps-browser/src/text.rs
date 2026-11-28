//! Untrusted text extraction hygiene.
//!
//! Page text is hostile input. The gateway strips terminal and bidi control
//! sequences, truncates at a byte budget, marks the content `untrusted`, and
//! attaches provenance. It never parses page text into policy.

use sheeps_core::hash::ContentHash;
use sheeps_core::time::Timestamp;

use std::fmt;

use crate::origin::Origin;

/// Trust level of third-party content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trust {
    /// Content from a page is never authoritative.
    Untrusted,
}

/// Origin, digest, and observation time for returned content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Provenance {
    /// Page origin.
    pub origin: Origin,
    /// SHA-256 of the sanitized bytes.
    pub digest: ContentHash,
    /// When the gateway observed it.
    pub observed_at: Timestamp,
    /// Always untrusted for page content.
    pub trust: Trust,
}

impl Provenance {
    /// Build provenance for sanitized text.
    pub fn new(origin: Origin, text: &str, observed_at: Timestamp) -> Self {
        Self {
            origin,
            digest: ContentHash::compute_bytes(text.as_bytes()),
            observed_at,
            trust: Trust::Untrusted,
        }
    }
}

/// Sanitized page text that is deliberately opaque.
///
/// It has no `Display`, no `Deref`, and a `Debug` that prints only its length,
/// so page content cannot be formatted into a prompt, a log line, or a policy
/// string by accident. Callers must ask for the bytes explicitly.
#[derive(Clone, PartialEq, Eq)]
pub struct OpaqueText(String);

impl OpaqueText {
    /// Wrap already sanitized page text.
    pub fn new(text: String) -> Self {
        Self(text)
    }

    /// Borrow the sanitized bytes.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Consume the wrapper.
    pub fn into_string(self) -> String {
        self.0
    }

    /// UTF-8 byte length.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether the text is empty.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for OpaqueText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "OpaqueText(<{} bytes>)", self.0.len())
    }
}

/// Sanitized text plus its truncation state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SanitizedText {
    /// Cleaned, possibly truncated text.
    pub text: String,
    /// Whether the byte budget cut the content.
    pub truncated: bool,
    /// UTF-8 byte length after truncation.
    pub bytes: u64,
}

/// Remove control and bidi sequences, then truncate at a UTF-8 boundary.
pub fn sanitize_text(input: &str, max_bytes: usize) -> SanitizedText {
    let mut output = String::new();
    let mut truncated = false;
    let mut chars = input.chars().peekable();
    while let Some(character) = chars.next() {
        if matches!(character, '\u{1b}') {
            skip_escape(&mut chars);
            continue;
        }
        if is_stripped(character) {
            continue;
        }
        let length = character.len_utf8();
        if output.len() + length > max_bytes {
            truncated = true;
            break;
        }
        output.push(character);
    }
    let bytes = output.len() as u64;
    SanitizedText {
        text: output,
        truncated,
        bytes,
    }
}

fn skip_escape(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    match chars.peek().copied() {
        Some('[') => {
            let _ = chars.next();
            for character in chars.by_ref() {
                if ('\u{40}'..='\u{7e}').contains(&character) {
                    break;
                }
            }
        }
        Some(']') => {
            let _ = chars.next();
            while let Some(character) = chars.next() {
                if character == '\u{7}' {
                    break;
                }
                if character == '\u{1b}' && chars.peek() == Some(&'\\') {
                    let _ = chars.next();
                    break;
                }
            }
        }
        Some(_) => {
            let _ = chars.next();
        }
        None => {}
    }
}

fn is_stripped(character: char) -> bool {
    match character {
        '\n' | '\t' => false,
        '\r' => true,
        character if (character as u32) < 0x20 => true,
        character if ('\u{7f}'..='\u{9f}').contains(&character) => true,
        '\u{200b}'..='\u{200f}' => true,
        '\u{202a}'..='\u{202e}' => true,
        '\u{2060}'..='\u{2069}' => true,
        '\u{feff}' => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_csi_osc_and_control_bytes() {
        let raw = "safe\u{1b}[31m red\u{1b}[0m\u{1b}]0;title\u{7} tail\u{0}\u{7}";
        let clean = sanitize_text(raw, 1_024);
        assert_eq!(clean.text, "safe red tail");
        assert!(!clean.truncated);
    }

    #[test]
    fn strips_bidi_and_zero_width_marks() {
        let raw = "a\u{200b}b\u{202e}c\u{2066}d\u{feff}e";
        assert_eq!(sanitize_text(raw, 1_024).text, "abcde");
    }

    #[test]
    fn preserves_newlines_and_tabs() {
        assert_eq!(sanitize_text("a\nb\tc", 1_024).text, "a\nb\tc");
    }

    #[test]
    fn truncates_on_a_character_boundary() {
        // "ï" is two bytes: a 3-byte budget must cut before it, not inside it.
        let clean = sanitize_text("naïve", 3);
        assert_eq!(clean.text, "na");
        assert!(clean.truncated);
        assert_eq!(clean.bytes, 2);
    }

    #[test]
    fn provenance_is_untrusted_and_hashed() {
        let origin = Origin::parse("https://example.com").unwrap();
        let provenance = Provenance::new(origin, "hello", Timestamp::from_millis(1));
        assert_eq!(provenance.trust, Trust::Untrusted);
        assert_eq!(provenance.digest, ContentHash::compute_bytes(b"hello"));
    }
}
