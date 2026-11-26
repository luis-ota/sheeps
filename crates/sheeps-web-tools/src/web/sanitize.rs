//! Sanitization for untrusted Firecrawl text.

/// Remove terminal controls, bidi overrides, zero-width characters, and decode
/// basic HTML entities. Newlines and tabs remain readable structure.
pub fn sanitize_text(raw: &str) -> String {
    // Decode entities first, then filter. Otherwise `&#27;` and `&lt;` survive
    // as literal text and become active controls/markup only after decoding.
    let decoded = decode_entities(raw);
    let mut output = String::with_capacity(decoded.len());
    let mut characters = decoded.chars();
    while let Some(character) = characters.next() {
        match character {
            '\u{1b}' => match characters.next() {
                Some('[') => skip_csi(&mut characters),
                Some(']' | 'P' | 'X' | '^' | '_') => skip_string_sequence(&mut characters),
                Some(_) | None => {}
            },
            '\u{9b}' => skip_csi(&mut characters),
            '\u{90}' | '\u{98}' | '\u{9d}' | '\u{9e}' | '\u{9f}' => {
                skip_string_sequence(&mut characters)
            }
            '\n' | '\t' => output.push(character),
            character if character.is_control() => {}
            '\u{200b}' | '\u{200c}' | '\u{200d}' | '\u{2060}' | '\u{feff}' => {}
            '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => {}
            _ => output.push(character),
        }
    }
    output
}

/// Truncate at a UTF-8 character boundary without splitting a code point.
pub fn truncate_utf8(raw: &str, max_bytes: usize) -> &str {
    if raw.len() <= max_bytes {
        return raw;
    }
    let mut boundary = max_bytes;
    while !raw.is_char_boundary(boundary) {
        boundary -= 1;
    }
    &raw[..boundary]
}

fn skip_csi(characters: &mut std::str::Chars<'_>) {
    for character in characters.by_ref() {
        if ('\u{40}'..='\u{7e}').contains(&character) {
            break;
        }
    }
}

fn skip_string_sequence(characters: &mut std::str::Chars<'_>) {
    let mut escape = false;
    for character in characters.by_ref() {
        if escape {
            escape = false;
            if character == '\\' {
                break;
            }
            continue;
        }
        if character == '\u{7}' {
            break;
        }
        if character == '\u{1b}' {
            escape = true;
        }
    }
}

fn decode_entities(raw: &str) -> String {
    let mut output = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find('&') {
        output.push_str(&rest[..start]);
        let tail = &rest[start..];
        let Some(end) = tail.find(';') else {
            output.push_str(tail);
            return output;
        };
        let entity = &tail[..=end];
        let replacement = match entity {
            "&amp;" => Some('&'),
            "&lt;" => Some('<'),
            "&gt;" => Some('>'),
            "&quot;" => Some('"'),
            "&#39;" | "&apos;" => Some('\''),
            "&nbsp;" => Some('\u{a0}'),
            _ if entity.starts_with("&#") && entity.ends_with(';') => {
                let digits = &entity[2..entity.len() - 1];
                let (radix, digits) = if let Some(hex) = digits
                    .strip_prefix('x')
                    .or_else(|| digits.strip_prefix('X'))
                {
                    (16, hex)
                } else {
                    (10, digits)
                };
                u32::from_str_radix(digits, radix)
                    .ok()
                    .and_then(char::from_u32)
            }
            _ => None,
        };
        if let Some(replacement) = replacement {
            output.push(replacement);
        } else {
            output.push_str(entity);
        }
        rest = &tail[end + 1..];
    }
    output.push_str(rest);
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controls_bidi_and_zero_width_are_removed() {
        let raw = "\u{1b}[31mred\u{1b}[0m\u{7}\u{202e}hidden\u{202c}\u{200b}";
        assert_eq!(sanitize_text(raw), "redhidden");
        assert_eq!(sanitize_text("\u{9b}31mred\u{9b}0m"), "red");
        assert_eq!(sanitize_text("\u{9d}title\u{7}visible"), "visible");
    }

    #[test]
    fn entities_are_decoded_and_unknown_ones_are_kept() {
        assert_eq!(
            sanitize_text("&lt;tag&gt; &amp; &#65; &unknown;"),
            "<tag> & A &unknown;"
        );
    }

    #[test]
    fn truncation_respects_utf8_boundaries() {
        assert_eq!(truncate_utf8("éclair", 1), "");
        assert_eq!(truncate_utf8("éclair", 2), "é");
    }
}
