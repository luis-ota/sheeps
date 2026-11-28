//! Parsers for vendor CLI answers.
//!
//! Answers are data. Parsers return counts and booleans, never raw text, and
//! reject any shape they do not recognize, so a changed CLI fails closed.

use serde_json::Value;

fn json(bytes: &[u8]) -> Result<Value, &'static str> {
    serde_json::from_slice(bytes).map_err(|_| "the cli answer is not json")
}

const UNEXPECTED: &str = "the cli answer has an unexpected shape";

/// Number of sandboxes in `instabox ls --json`. Accepts a bare list or an object
/// with `machines`. Entries without a name are not counted.
pub fn instabox_count(bytes: &[u8]) -> Result<usize, &'static str> {
    let value = json(bytes)?;
    let items = match &value {
        Value::Array(items) => items,
        Value::Object(map) => match map.get("machines") {
            Some(Value::Array(items)) => items,
            _ => return Err(UNEXPECTED),
        },
        _ => return Err(UNEXPECTED),
    };
    Ok(items
        .iter()
        .filter(|item| {
            item.get("name")
                .and_then(Value::as_str)
                .is_some_and(|name| !name.trim().is_empty())
        })
        .count())
}

/// Number of accounts marked `ACTIVE` in `gcloud auth list --format=json`.
/// Account names are never returned.
pub fn gcloud_active(bytes: &[u8]) -> Result<usize, &'static str> {
    match json(bytes)? {
        Value::Array(items) => Ok(items
            .iter()
            .filter(|item| item.get("status").and_then(Value::as_str) == Some("ACTIVE"))
            .count()),
        _ => Err(UNEXPECTED),
    }
}

/// The `authenticated` flag of `stripe whoami --json`.
pub fn stripe_authenticated(bytes: &[u8]) -> Result<bool, &'static str> {
    json(bytes)?
        .get("authenticated")
        .and_then(Value::as_bool)
        .ok_or(UNEXPECTED)
}

/// Number of valid remote names in `rclone listremotes`, one `name:` per line.
/// Names are checked against a conservative charset and never shown.
pub fn rclone_remotes(bytes: &[u8]) -> Result<usize, &'static str> {
    let text = std::str::from_utf8(bytes).map_err(|_| "the cli answer is not text")?;
    Ok(text
        .lines()
        .filter_map(|line| line.trim().strip_suffix(':'))
        .filter(|name| valid_remote(name))
        .count())
}

fn valid_remote(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.'))
}
