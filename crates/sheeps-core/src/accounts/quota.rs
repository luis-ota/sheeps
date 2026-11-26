//! Conservative normalization of Codex quota and retry metadata.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{QuotaWindow, UNKNOWN_RESET_CHECK_MS};

/// Stable issue codes. Raw provider text is never persisted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuotaParseIssue {
    MissingRateLimits,
    InvalidBucket,
    InvalidUsedPercent,
    InvalidReset,
    InvalidWindowDuration,
    UnknownLimitState,
}

impl QuotaParseIssue {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MissingRateLimits => "missing_rate_limits",
            Self::InvalidBucket => "invalid_bucket",
            Self::InvalidUsedPercent => "invalid_used_percent",
            Self::InvalidReset => "invalid_reset",
            Self::InvalidWindowDuration => "invalid_window_duration",
            Self::UnknownLimitState => "unknown_limit_state",
        }
    }
}

/// A normalized window before the coordinator assigns its durable identity.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NormalizedWindow {
    pub limit_id: String,
    pub dimension: String,
    pub model_family: Option<String>,
    pub used_percent: Option<f64>,
    pub reset_at_ms: Option<i64>,
    pub not_before_ms: Option<i64>,
    pub blocking: bool,
    pub blocking_known: bool,
    pub window_duration_mins: Option<u64>,
}

/// Result of parsing a structured `account/rateLimits/read` response.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NormalizedQuota {
    pub windows: Vec<NormalizedWindow>,
    pub issues: Vec<QuotaParseIssue>,
}

impl NormalizedQuota {
    pub fn into_windows(
        self,
        account_id: &str,
        scope_key: &str,
        observed_at_ms: i64,
        window_prefix: &str,
    ) -> Vec<QuotaWindow> {
        self.windows
            .into_iter()
            .enumerate()
            .map(|(index, window)| QuotaWindow {
                window_id: format!("{window_prefix}_{index}"),
                account_id: account_id.to_owned(),
                scope_key: scope_key.to_owned(),
                limit_id: window.limit_id,
                dimension: window.dimension,
                model_family: window.model_family,
                used_percent: window.used_percent,
                reset_at_ms: window.reset_at_ms,
                not_before_ms: window.not_before_ms,
                source: "codex_account_rate_limits".to_owned(),
                confidence: "provider_reported".to_owned(),
                blocking: window.blocking,
                observed_at_ms,
                expires_at_ms: None,
                revision: 0,
            })
            .collect()
    }
}

/// Canonical durable probe-lock key for one account runtime.
///
/// Direct checks and ticket-driven probes must use this exact key so they
/// cannot overlap. Quota scopes affect admission, not runtime ownership.
pub fn probe_scope_key(account_id: &str) -> String {
    format!("account:{account_id}")
}

/// Parses the documented multi-bucket response and its single-bucket fallback.
///
/// Missing or malformed fields stay unknown. A non-null unfamiliar
/// `rateLimitReachedType` is treated conservatively as blocking.
pub fn parse_codex_rate_limits(response: &Value) -> NormalizedQuota {
    let result = if let Some(result) = response.get("result") {
        result
    } else if response.get("rateLimits").is_some() {
        return parse_single(response);
    } else {
        return NormalizedQuota {
            windows: Vec::new(),
            issues: vec![QuotaParseIssue::MissingRateLimits],
        };
    };

    if let Some(by_id) = result
        .get("rateLimitsByLimitId")
        .filter(|value| !value.is_null())
    {
        if let Some(buckets) = by_id.as_object() {
            if !buckets.is_empty() {
                let mut windows = Vec::new();
                let mut issues = Vec::new();
                for (limit_id, bucket) in buckets {
                    match parse_bucket(limit_id, bucket) {
                        Ok(parsed) => {
                            windows.extend(parsed.windows);
                            issues.extend(parsed.issues);
                        }
                        Err(issue) => issues.push(issue),
                    }
                }
                windows.sort_by(|left, right| {
                    (&left.limit_id, &left.dimension).cmp(&(&right.limit_id, &right.dimension))
                });
                return NormalizedQuota { windows, issues };
            }
        }
        return NormalizedQuota {
            windows: Vec::new(),
            issues: vec![QuotaParseIssue::InvalidBucket],
        };
    }

    if let Some(rate_limits) = result.get("rateLimits") {
        return parse_single(rate_limits);
    }

    NormalizedQuota {
        windows: Vec::new(),
        issues: vec![QuotaParseIssue::MissingRateLimits],
    }
}

fn parse_single(value: &Value) -> NormalizedQuota {
    let limit_id = value
        .get("limitId")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .unwrap_or("codex");
    match parse_bucket(limit_id, value) {
        Ok(parsed) => parsed,
        Err(issue) => NormalizedQuota {
            windows: Vec::new(),
            issues: vec![issue],
        },
    }
}

fn parse_bucket(limit_id: &str, bucket: &Value) -> Result<NormalizedQuota, QuotaParseIssue> {
    let object = bucket.as_object().ok_or(QuotaParseIssue::InvalidBucket)?;
    let limit_id = object
        .get("limitId")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .unwrap_or(limit_id);
    let model_family = object
        .get("modelFamily")
        .or_else(|| object.get("model_family"))
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned);
    let reached = object.get("rateLimitReachedType");
    let reached_known = reached.is_some_and(|value| !value.is_null());
    let reached_text = reached.and_then(Value::as_str).unwrap_or_default();
    let unknown_limit_state = reached_known && reached_text.trim().is_empty();

    let mut windows = Vec::new();
    let mut issues = Vec::new();
    for dimension in ["primary", "secondary"] {
        let Some(window) = object.get(dimension) else {
            continue;
        };
        if window.is_null() {
            continue;
        }
        let Some(window) = window.as_object() else {
            issues.push(QuotaParseIssue::InvalidBucket);
            continue;
        };

        let used_percent = match window.get("usedPercent") {
            None | Some(Value::Null) => None,
            Some(Value::Number(number)) => number
                .as_f64()
                .filter(|value| value.is_finite() && *value >= 0.0),
            _ => {
                issues.push(QuotaParseIssue::InvalidUsedPercent);
                None
            }
        };
        let reset_at_ms = match window.get("resetsAt") {
            None | Some(Value::Null) => None,
            Some(value) => match parse_reset_timestamp(value) {
                Some(timestamp) => Some(timestamp),
                None => {
                    issues.push(QuotaParseIssue::InvalidReset);
                    None
                }
            },
        };
        let not_before_ms = match window.get("notBefore") {
            None | Some(Value::Null) => None,
            Some(value) => parse_reset_timestamp(value),
        };
        let window_duration_mins = match window.get("windowDurationMins") {
            None | Some(Value::Null) => None,
            Some(Value::Number(number)) => number.as_u64().filter(|value| *value > 0),
            _ => {
                issues.push(QuotaParseIssue::InvalidWindowDuration);
                None
            }
        };

        // Validate the optional duration without hard-coding it or changing
        // the durable primary/secondary window identity.
        let dimension = dimension.to_owned();
        let used_exhausted = used_percent.is_some_and(|percent| percent >= 100.0);
        let blocking_known = (used_percent.is_some() || reached_known) && !unknown_limit_state;
        let blocking = used_exhausted || (reached_known && !reached_text.trim().is_empty());
        if unknown_limit_state {
            issues.push(QuotaParseIssue::UnknownLimitState);
        }
        windows.push(NormalizedWindow {
            limit_id: limit_id.to_owned(),
            dimension,
            model_family: model_family.clone(),
            used_percent,
            reset_at_ms,
            not_before_ms,
            blocking,
            blocking_known,
            window_duration_mins,
        });
    }

    if windows.is_empty() && issues.is_empty() {
        issues.push(QuotaParseIssue::InvalidBucket);
    }
    Ok(NormalizedQuota { windows, issues })
}

/// Parses Unix seconds/milliseconds or an HTTP date into UTC milliseconds.
pub fn parse_reset_timestamp(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number
            .as_i64()
            .and_then(normalize_unix_timestamp)
            .or_else(|| {
                number
                    .as_u64()
                    .and_then(|value| i64::try_from(value).ok())
                    .and_then(normalize_unix_timestamp)
            }),
        Value::String(raw) => {
            let raw = raw.trim();
            raw.parse::<i64>()
                .ok()
                .and_then(normalize_unix_timestamp)
                .or_else(|| parse_http_date(raw))
        }
        _ => None,
    }
}

fn normalize_unix_timestamp(raw: i64) -> Option<i64> {
    if raw <= 0 {
        return None;
    }
    let millis = if raw < 100_000_000_000 {
        raw.checked_mul(1_000)
    } else {
        Some(raw)
    };
    millis.filter(|value| *value > 0)
}

/// Parses `Retry-After` delay-seconds or HTTP-date without a clock dependency.
pub fn parse_retry_after(raw: &str, now_ms: i64) -> Option<i64> {
    let raw = raw.trim();
    if let Ok(seconds) = raw.parse::<i64>() {
        return seconds
            .checked_mul(1_000)
            .and_then(|delay| now_ms.checked_add(delay.max(0)));
    }
    parse_http_date(raw)
}

fn parse_http_date(raw: &str) -> Option<i64> {
    // IMF-fixdate: Sun, 06 Nov 1994 08:49:37 GMT
    if let Some((date_time, zone)) = raw.rsplit_once(' ') {
        if matches!(zone, "GMT" | "UTC") {
            if date_time.contains('-') {
                // RFC 850: Sunday, 06-Nov-94 08:49:37 GMT
                let mut parts = date_time.split_whitespace();
                let _weekday = parts.next()?;
                let mut date = parts.next()?.split('-');
                let day = date.next()?.parse::<i64>().ok()?;
                let month = parse_month(date.next()?)?;
                let short_year = date.next()?.parse::<i64>().ok()?;
                if date.next().is_some() || !(0..=99).contains(&short_year) {
                    return None;
                }
                let year = if short_year >= 70 {
                    1900 + short_year
                } else {
                    2000 + short_year
                };
                return timestamp_parts(year, month, day, parts.next()?);
            }
            if date_time.contains(',') {
                let mut parts = date_time.split_whitespace();
                let _weekday = parts.next()?;
                let day = parts.next()?.parse::<i64>().ok()?;
                let month = parse_month(parts.next()?)?;
                let year = parts.next()?.parse::<i64>().ok()?;
                return timestamp_parts(year, month, day, parts.next()?);
            }
        }
    }
    // asctime: Sun Nov  6 08:49:37 1994
    let mut parts = raw.split_whitespace();
    let _weekday = parts.next()?;
    let month = parse_month(parts.next()?)?;
    let day = parts.next()?.parse::<i64>().ok()?;
    let clock = parts.next()?;
    let year = parts.next()?.parse::<i64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    timestamp_parts(year, month, day, clock)
}

fn parse_month(raw: &str) -> Option<i64> {
    Some(match raw {
        "Jan" => 1,
        "Feb" => 2,
        "Mar" => 3,
        "Apr" => 4,
        "May" => 5,
        "Jun" => 6,
        "Jul" => 7,
        "Aug" => 8,
        "Sep" => 9,
        "Oct" => 10,
        "Nov" => 11,
        "Dec" => 12,
        _ => return None,
    })
}

fn timestamp_parts(year: i64, month: i64, day: i64, clock: &str) -> Option<i64> {
    let mut clock = clock.split(':');
    let hour = clock.next()?.parse::<i64>().ok()?;
    let minute = clock.next()?.parse::<i64>().ok()?;
    let second = clock.next()?.parse::<i64>().ok()?;
    if clock.next().is_some()
        || !(1..=31).contains(&day)
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&minute)
        || !(0..=60).contains(&second)
    {
        return None;
    }
    let days = days_from_civil(year, month, day);
    days.checked_mul(86_400)?
        .checked_add(hour * 3_600 + minute * 60 + second)?
        .checked_mul(1_000)
}

// Howard Hinnant's civil-calendar conversion, with 1970-01-01 as day zero.
fn days_from_civil(mut year: i64, month: i64, day: i64) -> i64 {
    year -= i64::from(month <= 2);
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let shifted_month = month + if month > 2 { -3 } else { 9 };
    let doy = (153 * shifted_month + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Next sparse check for an unknown reset. It is never labeled as a reset.
pub fn unknown_reset_next_check(now_ms: i64, probe_count: u32) -> i64 {
    let exponent = probe_count.saturating_sub(1).min(8);
    let delay_ms = UNKNOWN_RESET_CHECK_MS.saturating_mul(1_i64 << exponent);
    now_ms.saturating_add(delay_ms)
}

/// Earliest fully eligible account time from its required blocking windows.
pub fn account_ready_at(windows: &[QuotaWindow], now_ms: i64) -> Option<i64> {
    let blocking: Vec<_> = windows.iter().filter(|window| window.blocking).collect();
    if blocking.is_empty() {
        return None;
    }
    let mut ready_at = now_ms;
    for window in blocking {
        let ready = match (window.reset_at_ms, window.not_before_ms) {
            (Some(reset), Some(not_before)) => reset.max(not_before),
            (Some(reset), None) | (None, Some(reset)) => reset,
            (None, None) => return None,
        };
        ready_at = ready_at.max(ready).max(now_ms);
    }
    Some(ready_at)
}

/// Groups windows by durable `(limit_id, dimension)` identity.
pub fn window_map(windows: &[QuotaWindow]) -> BTreeMap<(String, String), &QuotaWindow> {
    windows
        .iter()
        .map(|window| ((window.limit_id.clone(), window.dimension.clone()), window))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn multi_bucket_response_preserves_primary_and_secondary() {
        let parsed = parse_codex_rate_limits(&json!({
            "result": {
                "rateLimitsByLimitId": {
                    "codex_other": {
                        "limitId": "codex_other",
                        "primary": {"usedPercent": 100, "windowDurationMins": 300, "resetsAt": 1_800_000_000},
                        "secondary": null
                    },
                    "codex": {
                        "limitId": "codex",
                        "primary": {"usedPercent": 25, "windowDurationMins": 15, "resetsAt": 1_700_000_000},
                        "secondary": {"usedPercent": 90, "windowDurationMins": 10080, "resetsAt": 1_900_000_000}
                    }
                },
                "rateLimits": {"limitId": "codex", "primary": {"usedPercent": 1}}
            }
        }));
        assert!(parsed.issues.is_empty());
        assert_eq!(parsed.windows.len(), 3);
        assert_eq!(parsed.windows[0].limit_id, "codex");
        assert!(parsed.windows[0].dimension.starts_with("primary"));
        assert_eq!(parsed.windows[0].reset_at_ms, Some(1_700_000_000_000));
    }

    #[test]
    fn null_multi_bucket_view_falls_back_to_the_single_bucket() {
        let parsed = parse_codex_rate_limits(&json!({
            "result": {
                "rateLimitsByLimitId": null,
                "rateLimits": {
                    "limitId": "codex",
                    "primary": {"usedPercent": 25, "resetsAt": 1_700_000_000}
                }
            }
        }));
        assert!(parsed.issues.is_empty());
        assert_eq!(parsed.windows.len(), 1);
        assert_eq!(parsed.windows[0].used_percent, Some(25.0));
    }

    #[test]
    fn malformed_reset_stays_unknown_and_exhaustion_blocks() {
        let parsed = parse_codex_rate_limits(&json!({
            "result": {
                "rateLimits": {
                    "limitId": "codex",
                    "primary": {"usedPercent": 100, "resetsAt": "not-a-date", "futureField": true}
                }
            }
        }));
        assert_eq!(parsed.issues, vec![QuotaParseIssue::InvalidReset]);
        assert!(parsed.windows[0].blocking);
        assert_eq!(parsed.windows[0].reset_at_ms, None);
    }

    #[test]
    fn unfamiliar_limit_state_is_conservative() {
        let parsed = parse_codex_rate_limits(&json!({
            "result": {
                "rateLimits": {
                    "limitId": "codex",
                    "primary": {"usedPercent": null, "resetsAt": null},
                    "rateLimitReachedType": "new_provider_state"
                }
            }
        }));
        assert!(parsed.windows[0].blocking);
        assert!(parsed.windows[0].blocking_known);
    }

    #[test]
    fn http_date_and_retry_after_are_parsed() {
        assert_eq!(
            parse_http_date("Thu, 26 Nov 2026 12:00:00 GMT"),
            Some(1_795_694_400_000)
        );
        assert_eq!(
            parse_http_date("Thursday, 26-Nov-26 12:00:00 GMT"),
            Some(1_795_694_400_000)
        );
        assert_eq!(
            parse_http_date("Thu Nov 26 12:00:00 2026"),
            Some(1_795_694_400_000)
        );
        assert_eq!(parse_retry_after("120", 1_000), Some(121_000));
        assert_eq!(
            parse_retry_after("Thu, 26 Nov 2026 12:00:00 GMT", 1_000),
            Some(1_795_694_400_000)
        );
        assert_eq!(parse_retry_after("-1", 1_000), Some(1_000));
    }

    #[test]
    fn unknown_reset_backoff_has_a_positive_floor_and_a_cap() {
        assert_eq!(unknown_reset_next_check(0, 0), 900_000);
        assert_eq!(unknown_reset_next_check(0, 3), 3_600_000);
        assert_eq!(unknown_reset_next_check(0, 99), 230_400_000);
    }
}
