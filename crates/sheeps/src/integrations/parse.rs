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

/// Returns `true` when an rclone config INI contains a remote `token` JSON
/// with an `expiry` timestamp at or before `now_secs`.
pub fn rclone_has_expired_token(config_text: &str, now_secs: u64) -> bool {
    for line in config_text.lines() {
        let trimmed = line.trim();
        let Some((key, value)) = trimmed.split_once('=') else {
            continue;
        };
        if key.trim() != "token" {
            continue;
        }
        let Ok(token_json) = serde_json::from_str::<serde_json::Value>(value.trim()) else {
            continue;
        };
        if let Some(expiry) = token_json.get("expiry").and_then(|v| v.as_str())
            && let Some(exp_secs) = parse_rfc3339_unix_secs(expiry)
            && exp_secs <= now_secs
        {
            return true;
        }
    }
    false
}

/// Returns `true` when an instabox local `auth.json` contains an `expires_at`
/// (unix seconds or RFC3339 string) at or before `now_secs`.
pub fn instabox_auth_expired(bytes: &[u8], now_secs: u64) -> bool {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return false;
    };
    match value.get("expires_at") {
        Some(serde_json::Value::Number(num)) => num.as_u64().is_some_and(|exp| exp <= now_secs),
        Some(serde_json::Value::String(s)) => {
            parse_rfc3339_unix_secs(s).is_some_and(|exp| exp <= now_secs)
        }
        _ => false,
    }
}

/// Parses an RFC3339 timestamp prefix (`YYYY-MM-DDTHH:MM:SS...`) into unix seconds.
fn parse_rfc3339_unix_secs(s: &str) -> Option<u64> {
    let bytes = s.as_bytes();
    if bytes.len() < 19 || bytes[4] != b'-' || bytes[7] != b'-' || bytes[10] != b'T' {
        return None;
    }
    let year: i64 = s.get(0..4)?.parse().ok()?;
    let month: i64 = s.get(5..7)?.parse().ok()?;
    let day: i64 = s.get(8..10)?.parse().ok()?;
    let hour: i64 = s.get(11..13)?.parse().ok()?;
    let min: i64 = s.get(14..16)?.parse().ok()?;
    let sec: i64 = s.get(17..19)?.parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m = month + if month > 2 { -3 } else { 9 };
    let doy = (153 * m + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let secs = days * 86_400 + hour * 3_600 + min * 60 + sec;
    u64::try_from(secs).ok()
}
