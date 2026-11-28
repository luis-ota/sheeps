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

/// What `stripe whoami --json` says about the login.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StripeStatus {
    /// The `authenticated` flag.
    pub authenticated: bool,
    /// Some available key has an `expires_at` at or before `now`.
    pub expired: bool,
}

/// Reads `stripe whoami --json`. Each key object may carry `available` and
/// `expires_at`. `expires_at` is unix seconds, or null or absent for keys that
/// do not expire. Any other format is refused rather than guessed, because a
/// wrong guess would say "signed in" for an expired key.
pub fn stripe_status(bytes: &[u8], now_secs: u64) -> Result<StripeStatus, &'static str> {
    let value = json(bytes)?;
    let authenticated = value
        .get("authenticated")
        .and_then(Value::as_bool)
        .ok_or(UNEXPECTED)?;
    let mut expired = false;
    for key in ["test_mode_key", "live_mode_key"] {
        let Some(key_value) = value.get(key) else {
            continue;
        };
        let available = key_value
            .get("available")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        match key_value.get("expires_at") {
            None | Some(Value::Null) => {}
            Some(Value::Number(number)) => {
                let at = number.as_u64().ok_or(UNEXPECTED)?;
                if available && at <= now_secs {
                    expired = true;
                }
            }
            Some(_) => return Err("stripe key expiry has an unrecognized format"),
        }
    }
    Ok(StripeStatus {
        authenticated,
        expired,
    })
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
