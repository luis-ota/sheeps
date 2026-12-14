//! Routine scheduler: pure-Rust cron + IANA timezone (DST-aware) evaluator,
//! concurrency limits, exclusive workspace leases, human-preempts-routine priority
//! queue, missed-occurrence policies, exponential backoff with jitter, auto-pause,
//! and pre-dispatch budget hook.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::error::{DomainError, DomainResult};
use crate::ids::{BotId, RunId, ScheduleId};
use crate::model::OccurrenceKey;
use crate::model::schedule::{CronSpec, MissedPolicy, Schedule, ScheduleState, ScheduleTrigger};
use crate::time::Timestamp;

/// Coordinator concurrency limits (backwards-compatible with initial placeholder).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchedulerLimits {
    /// Maximum concurrent bots (foundation doc default: 8).
    pub max_concurrent_bots: usize,
}

impl Default for SchedulerLimits {
    fn default() -> Self {
        Self {
            max_concurrent_bots: 8,
        }
    }
}

/// Full scheduler policy controlling concurrency, backoff, jitter, and auto-pause.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchedulerPolicy {
    /// Maximum concurrent active bots across the coordinator.
    pub max_concurrent_bots: usize,
    /// Base backoff in seconds after a schedule/run failure.
    pub restart_backoff_seconds: u64,
    /// Upper bound for exponential backoff in seconds.
    pub max_backoff_seconds: u64,
    /// Deterministic jitter percentage in `0..=100` added on top of backoff.
    pub jitter_percent: u8,
    /// Consecutive failures before a schedule is auto-paused.
    pub max_consecutive_failures: u32,
    /// Maximum number of missed occurrences dispatched under [`MissedPolicy::Backfill`].
    pub max_backfill_occurrences: usize,
    /// Whether an arriving human run can preempt a running routine at capacity.
    pub allow_human_preemption: bool,
}

impl Default for SchedulerPolicy {
    fn default() -> Self {
        Self {
            max_concurrent_bots: SchedulerLimits::default().max_concurrent_bots,
            restart_backoff_seconds: 5,
            max_backoff_seconds: 300,
            jitter_percent: 20,
            max_consecutive_failures: 3,
            max_backfill_occurrences: 10,
            allow_human_preemption: true,
        }
    }
}

impl From<SchedulerLimits> for SchedulerPolicy {
    fn from(limits: SchedulerLimits) -> Self {
        Self {
            max_concurrent_bots: limits.max_concurrent_bots,
            ..Self::default()
        }
    }
}

impl SchedulerPolicy {
    /// Validates policy bounds.
    pub fn validate(&self) -> DomainResult<()> {
        if self.max_concurrent_bots == 0 {
            return Err(DomainError::invalid_value("max_concurrent_bots"));
        }
        if self.restart_backoff_seconds == 0 {
            return Err(DomainError::invalid_value("restart_backoff_seconds"));
        }
        if self.max_backoff_seconds < self.restart_backoff_seconds {
            return Err(DomainError::invalid_value("max_backoff_seconds"));
        }
        if self.jitter_percent > 100 {
            return Err(DomainError::invalid_value("jitter_percent"));
        }
        if self.max_consecutive_failures == 0 {
            return Err(DomainError::invalid_value("max_consecutive_failures"));
        }
        if self.max_backfill_occurrences == 0 {
            return Err(DomainError::invalid_value("max_backfill_occurrences"));
        }
        Ok(())
    }
}

/// Priority class of a run request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunPriority {
    /// Interactive human-initiated run; preempts scheduled routines.
    Human = 0,
    /// Scheduled routine run.
    Routine = 1,
}

/// Outcome of the pre-dispatch budget check hook.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BudgetCheckResult {
    /// Budget allows dispatching the run.
    Allow,
    /// Budget exhausted or blocked; dispatch must not proceed.
    Deny {
        /// Sanitized reason code or description.
        reason: String,
    },
}

/// Hook invoked before dispatching a run to enforce budget/quota limits.
pub trait BudgetCheckHook {
    /// Checks whether `bot_id` has sufficient budget to dispatch a run of `priority`.
    fn check_budget(&self, bot_id: BotId, priority: RunPriority)
    -> DomainResult<BudgetCheckResult>;
}

/// Default budget hook that permits all dispatches.
#[derive(Debug, Default, Clone, Copy)]
pub struct AllowAllBudgetHook;

impl BudgetCheckHook for AllowAllBudgetHook {
    fn check_budget(
        &self,
        _bot_id: BotId,
        _priority: RunPriority,
    ) -> DomainResult<BudgetCheckResult> {
        Ok(BudgetCheckResult::Allow)
    }
}

/// Trait for evaluating cron expressions with an explicit IANA timezone.
pub trait CronEvaluator {
    /// Computes the next fire timestamp strictly after `after`.
    fn next_fire_at(&self, spec: &CronSpec, after: Timestamp) -> DomainResult<Timestamp>;

    /// Computes all due occurrences in `(after, up_to]`, capped at `max_count`.
    fn due_occurrences(
        &self,
        spec: &CronSpec,
        after: Timestamp,
        up_to: Timestamp,
        max_count: usize,
    ) -> DomainResult<Vec<Timestamp>>;
}

/// Pure-Rust cron + IANA timezone evaluator with DST gap/fold handling.
#[derive(Debug, Default, Clone, Copy)]
pub struct PureRustCronEvaluator;

impl CronEvaluator for PureRustCronEvaluator {
    fn next_fire_at(&self, spec: &CronSpec, after: Timestamp) -> DomainResult<Timestamp> {
        let cron = CronExpression::parse(&spec.expression)?;
        let tz = IanaTimezone::parse(&spec.timezone)?;
        cron.next_fire_after(after, &tz)
    }

    fn due_occurrences(
        &self,
        spec: &CronSpec,
        after: Timestamp,
        up_to: Timestamp,
        max_count: usize,
    ) -> DomainResult<Vec<Timestamp>> {
        if up_to <= after || max_count == 0 {
            return Ok(Vec::new());
        }
        let cron = CronExpression::parse(&spec.expression)?;
        let tz = IanaTimezone::parse(&spec.timezone)?;
        let mut cursor = after;
        let mut out = Vec::new();
        while out.len() < max_count {
            let next = cron.next_fire_after(cursor, &tz)?;
            if next > up_to {
                break;
            }
            out.push(next);
            cursor = next;
        }
        Ok(out)
    }
}

/// Parsed 5-field cron expression (`minute hour dom month dow`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CronExpression {
    minutes: Vec<bool>, // 0..60
    hours: Vec<bool>,   // 0..24
    dom: Vec<bool>,     // 1..=31 (index 0 unused)
    dom_wildcard: bool,
    months: Vec<bool>, // 1..=12 (index 0 unused)
    dow: Vec<bool>,    // 0..7 (0 = Sunday)
    dow_wildcard: bool,
}

impl CronExpression {
    /// Parses a standard 5-field cron expression or `@hourly`/`@daily`/`@weekly`/`@monthly`/`@yearly`.
    pub fn parse(raw: &str) -> DomainResult<Self> {
        let trimmed = raw.trim();
        let expanded = match trimmed {
            "@yearly" | "@annually" => "0 0 1 1 *",
            "@monthly" => "0 0 1 * *",
            "@weekly" => "0 0 * * 0",
            "@daily" | "@midnight" => "0 0 * * *",
            "@hourly" => "0 * * * *",
            _ => trimmed,
        };
        let parts: Vec<&str> = expanded.split_whitespace().collect();
        if parts.len() != 5 {
            return Err(DomainError::invalid_value("cron_expression"));
        }
        let (minutes, _) = parse_field(parts[0], 0, 59, FieldKind::Numeric)?;
        let (hours, _) = parse_field(parts[1], 0, 23, FieldKind::Numeric)?;
        let (dom, dom_wildcard) = parse_field(parts[2], 1, 31, FieldKind::Numeric)?;
        let (months, _) = parse_field(parts[3], 1, 12, FieldKind::Month)?;
        let (dow, dow_wildcard) = parse_field(parts[4], 0, 7, FieldKind::Weekday)?;

        Ok(Self {
            minutes,
            hours,
            dom,
            dom_wildcard,
            months,
            dow,
            dow_wildcard,
        })
    }

    /// Finds the next fire timestamp strictly after `after` in `tz`.
    pub fn next_fire_after(&self, after: Timestamp, tz: &IanaTimezone) -> DomainResult<Timestamp> {
        let after_secs = (after.as_millis() / 1000) as i64;
        let start_min = after_secs.div_euclid(60) + 1;
        // Search up to 4 years (covers Feb 29 leap years) to avoid infinite loops on impossible dates.
        const MAX_MINUTES: i64 = 4 * 366 * 24 * 60;

        for offset_min in 0..MAX_MINUTES {
            let utc_min = start_min + offset_min;
            let utc_secs = utc_min * 60;
            let local = tz.local_datetime(utc_secs);

            if !self.matches(&local) {
                continue;
            }

            // On a DST fall-back (fold), the same local wall-clock time occurs twice,
            // 60 minutes apart. Fire only on the first (DST) occurrence.
            let prev_local = tz.local_datetime(utc_secs - 3600);
            if prev_local == local {
                continue;
            }

            let millis = u64::try_from(utc_secs * 1000)
                .map_err(|_| DomainError::invalid_value("timestamp"))?;
            return Ok(Timestamp::from_millis(millis));
        }

        Err(DomainError::invalid_value("cron_expression"))
    }

    fn matches(&self, dt: &LocalDateTime) -> bool {
        if !self.minutes[dt.minute as usize]
            || !self.hours[dt.hour as usize]
            || !self.months[dt.month as usize]
        {
            return false;
        }
        let dom_match = self.dom[dt.day as usize];
        let dow_match = self.dow[dt.weekday as usize];
        match (self.dom_wildcard, self.dow_wildcard) {
            (true, true) => true,
            (false, true) => dom_match,
            (true, false) => dow_match,
            (false, false) => dom_match || dow_match,
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum FieldKind {
    Numeric,
    Month,
    Weekday,
}

fn parse_field(
    raw: &str,
    min: usize,
    max: usize,
    kind: FieldKind,
) -> DomainResult<(Vec<bool>, bool)> {
    let size = if matches!(kind, FieldKind::Weekday) {
        7
    } else {
        max + 1
    };
    let mut table = vec![false; size];
    let wildcard = raw == "*";

    for segment in raw.split(',') {
        if segment.is_empty() {
            return Err(DomainError::invalid_value("cron_expression"));
        }
        let (range_part, step) = match segment.split_once('/') {
            Some((lhs, rhs)) => {
                let step: usize = rhs
                    .parse()
                    .map_err(|_| DomainError::invalid_value("cron_expression"))?;
                if step == 0 {
                    return Err(DomainError::invalid_value("cron_expression"));
                }
                (lhs, step)
            }
            None => (segment, 1),
        };

        let (start, end) = if range_part == "*" {
            (min, max)
        } else if let Some((a, b)) = range_part.split_once('-') {
            let start = parse_atom(a, min, max, kind)?;
            let end = parse_atom(b, min, max, kind)?;
            if start > end {
                return Err(DomainError::invalid_value("cron_expression"));
            }
            (start, end)
        } else {
            let val = parse_atom(range_part, min, max, kind)?;
            if step == 1 { (val, val) } else { (val, max) }
        };

        let mut cur = start;
        while cur <= end {
            let idx = if matches!(kind, FieldKind::Weekday) && cur == 7 {
                0
            } else {
                cur
            };
            table[idx] = true;
            cur += step;
        }
    }

    if !table.iter().any(|&b| b) {
        return Err(DomainError::invalid_value("cron_expression"));
    }
    Ok((table, wildcard))
}

fn parse_atom(raw: &str, min: usize, max: usize, kind: FieldKind) -> DomainResult<usize> {
    let upper = raw.to_ascii_uppercase();
    let val = match kind {
        FieldKind::Month => match upper.as_str() {
            "JAN" => 1,
            "FEB" => 2,
            "MAR" => 3,
            "APR" => 4,
            "MAY" => 5,
            "JUN" => 6,
            "JUL" => 7,
            "AUG" => 8,
            "SEP" => 9,
            "OCT" => 10,
            "NOV" => 11,
            "DEC" => 12,
            _ => raw
                .parse::<usize>()
                .map_err(|_| DomainError::invalid_value("cron_expression"))?,
        },
        FieldKind::Weekday => match upper.as_str() {
            "SUN" => 0,
            "MON" => 1,
            "TUE" => 2,
            "WED" => 3,
            "THU" => 4,
            "FRI" => 5,
            "SAT" => 6,
            _ => raw
                .parse::<usize>()
                .map_err(|_| DomainError::invalid_value("cron_expression"))?,
        },
        FieldKind::Numeric => raw
            .parse::<usize>()
            .map_err(|_| DomainError::invalid_value("cron_expression"))?,
    };
    if val < min || val > max {
        return Err(DomainError::invalid_value("cron_expression"));
    }
    Ok(val)
}

/// Local wall-clock date/time components.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalDateTime {
    /// Year (proleptic Gregorian).
    pub year: i32,
    /// Month `1..=12`.
    pub month: u8,
    /// Day of month `1..=31`.
    pub day: u8,
    /// Hour `0..=23`.
    pub hour: u8,
    /// Minute `0..=59`.
    pub minute: u8,
    /// Day of week `0..=6` (`0` = Sunday).
    pub weekday: u8,
}

/// DST rule family for pure-Rust IANA timezone evaluation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DstRule {
    /// Fixed UTC offset in seconds (no DST).
    Fixed(i32),
    /// US/Canada rule: 2nd Sunday of March 02:00 local -> 1st Sunday of November 02:00 local.
    Us { std_offset_secs: i32 },
    /// EU/UK rule: last Sunday of March 01:00 UTC -> last Sunday of October 01:00 UTC.
    Eu { std_offset_secs: i32 },
    /// Chile rule: 1st Sunday of September 04:00 UTC -> 1st Sunday of April 03:00 UTC.
    Chile { std_offset_secs: i32 },
    /// Australia rule: 1st Sunday of October 02:00 local -> 1st Sunday of April 03:00 local.
    Australia { std_offset_secs: i32 },
    /// New Zealand rule: last Sunday of September 02:00 local -> 1st Sunday of April 03:00 local.
    NewZealand { std_offset_secs: i32 },
}

/// Pure-Rust IANA timezone with DST transition support.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IanaTimezone {
    rule: DstRule,
}

impl IanaTimezone {
    /// Parses an IANA timezone name or fixed UTC offset (`+HH:MM`, `-HH:MM`, `Etc/GMT[+-]N`).
    pub fn parse(name: &str) -> DomainResult<Self> {
        let trimmed = name.trim();
        let rule = match trimmed {
            "UTC" | "Etc/UTC" | "GMT" | "Etc/GMT" | "Z" => DstRule::Fixed(0),
            // North America (US/Canada DST)
            "America/New_York" | "America/Detroit" | "America/Toronto" | "US/Eastern" => {
                DstRule::Us {
                    std_offset_secs: -5 * 3600,
                }
            }
            "America/Chicago" | "America/Winnipeg" | "US/Central" => DstRule::Us {
                std_offset_secs: -6 * 3600,
            },
            "America/Denver" | "America/Edmonton" | "US/Mountain" => DstRule::Us {
                std_offset_secs: -7 * 3600,
            },
            "America/Los_Angeles" | "America/Vancouver" | "US/Pacific" => DstRule::Us {
                std_offset_secs: -8 * 3600,
            },
            "America/Anchorage" | "US/Alaska" => DstRule::Us {
                std_offset_secs: -9 * 3600,
            },
            "America/Phoenix" | "US/Arizona" => DstRule::Fixed(-7 * 3600),
            "Pacific/Honolulu" | "US/Hawaii" => DstRule::Fixed(-10 * 3600),
            // Europe (EU/UK DST)
            "Europe/London" | "Europe/Dublin" | "Europe/Lisbon" => {
                DstRule::Eu { std_offset_secs: 0 }
            }
            "Europe/Paris" | "Europe/Berlin" | "Europe/Madrid" | "Europe/Rome"
            | "Europe/Amsterdam" | "Europe/Brussels" | "Europe/Zurich" | "Europe/Vienna"
            | "Europe/Warsaw" | "Europe/Stockholm" => DstRule::Eu {
                std_offset_secs: 3600,
            },
            "Europe/Athens" | "Europe/Helsinki" | "Europe/Bucharest" => DstRule::Eu {
                std_offset_secs: 2 * 3600,
            },
            "Europe/Istanbul" | "Europe/Moscow" => DstRule::Fixed(3 * 3600),
            // Latin America
            "America/Sao_Paulo" | "America/Argentina/Buenos_Aires" => DstRule::Fixed(-3 * 3600),
            "America/Santiago" => DstRule::Chile {
                std_offset_secs: -4 * 3600,
            },
            "America/Bogota" | "America/Lima" => DstRule::Fixed(-5 * 3600),
            "America/Mexico_City" => DstRule::Fixed(-6 * 3600),
            // Asia / Pacific
            "Asia/Dubai" => DstRule::Fixed(4 * 3600),
            "Asia/Kolkata" | "Asia/Calcutta" => DstRule::Fixed(5 * 3600 + 1800),
            "Asia/Shanghai" | "Asia/Hong_Kong" | "Asia/Singapore" | "Asia/Taipei" => {
                DstRule::Fixed(8 * 3600)
            }
            "Asia/Tokyo" | "Asia/Seoul" => DstRule::Fixed(9 * 3600),
            "Australia/Perth" => DstRule::Fixed(8 * 3600),
            "Australia/Brisbane" => DstRule::Fixed(10 * 3600),
            "Australia/Sydney" | "Australia/Melbourne" => DstRule::Australia {
                std_offset_secs: 10 * 3600,
            },
            "Pacific/Auckland" => DstRule::NewZealand {
                std_offset_secs: 12 * 3600,
            },
            _ => {
                if let Some(offset) = parse_fixed_offset(trimmed) {
                    DstRule::Fixed(offset)
                } else {
                    return Err(DomainError::invalid_value("cron_timezone"));
                }
            }
        };
        Ok(Self { rule })
    }

    /// Returns the UTC offset in seconds at the given Unix epoch seconds.
    pub fn offset_seconds_at(&self, utc_secs: i64) -> i32 {
        match self.rule {
            DstRule::Fixed(offset) => offset,
            DstRule::Us { std_offset_secs } => {
                let (year, _, _) = civil_from_days(utc_secs.div_euclid(86_400));
                let spring_day = nth_sunday_of_month(year, 3, 2);
                let fall_day = nth_sunday_of_month(year, 11, 1);
                let spring_utc = spring_day * 86_400 + 2 * 3600 - i64::from(std_offset_secs);
                let fall_utc = fall_day * 86_400 + 2 * 3600 - i64::from(std_offset_secs + 3600);
                if utc_secs >= spring_utc && utc_secs < fall_utc {
                    std_offset_secs + 3600
                } else {
                    std_offset_secs
                }
            }
            DstRule::Eu { std_offset_secs } => {
                let (year, _, _) = civil_from_days(utc_secs.div_euclid(86_400));
                let spring_day = last_sunday_of_month(year, 3);
                let fall_day = last_sunday_of_month(year, 10);
                let spring_utc = spring_day * 86_400 + 3600;
                let fall_utc = fall_day * 86_400 + 3600;
                if utc_secs >= spring_utc && utc_secs < fall_utc {
                    std_offset_secs + 3600
                } else {
                    std_offset_secs
                }
            }
            DstRule::Chile { std_offset_secs } => {
                let (year, _, _) = civil_from_days(utc_secs.div_euclid(86_400));
                let fall_day = nth_sunday_of_month(year, 4, 1);
                let spring_day = nth_sunday_of_month(year, 9, 1);
                let fall_utc = fall_day * 86_400 + 3 * 3600;
                let spring_utc = spring_day * 86_400 + 4 * 3600;
                if utc_secs < fall_utc || utc_secs >= spring_utc {
                    std_offset_secs + 3600
                } else {
                    std_offset_secs
                }
            }
            DstRule::Australia { std_offset_secs } => {
                let (year, _, _) = civil_from_days(utc_secs.div_euclid(86_400));
                let fall_day = nth_sunday_of_month(year, 4, 1);
                let spring_day = nth_sunday_of_month(year, 10, 1);
                let fall_utc = fall_day * 86_400 + 3 * 3600 - i64::from(std_offset_secs + 3600);
                let spring_utc = spring_day * 86_400 + 2 * 3600 - i64::from(std_offset_secs);
                if utc_secs < fall_utc || utc_secs >= spring_utc {
                    std_offset_secs + 3600
                } else {
                    std_offset_secs
                }
            }
            DstRule::NewZealand { std_offset_secs } => {
                let (year, _, _) = civil_from_days(utc_secs.div_euclid(86_400));
                let fall_day = nth_sunday_of_month(year, 4, 1);
                let spring_day = last_sunday_of_month(year, 9);
                let fall_utc = fall_day * 86_400 + 3 * 3600 - i64::from(std_offset_secs + 3600);
                let spring_utc = spring_day * 86_400 + 2 * 3600 - i64::from(std_offset_secs);
                if utc_secs < fall_utc || utc_secs >= spring_utc {
                    std_offset_secs + 3600
                } else {
                    std_offset_secs
                }
            }
        }
    }

    /// Converts Unix epoch seconds to local wall-clock [`LocalDateTime`].
    pub fn local_datetime(&self, utc_secs: i64) -> LocalDateTime {
        let local_secs = utc_secs + i64::from(self.offset_seconds_at(utc_secs));
        let days = local_secs.div_euclid(86_400);
        let secs_of_day = local_secs.rem_euclid(86_400);
        let (year, month, day) = civil_from_days(days);
        let hour = (secs_of_day / 3600) as u8;
        let minute = ((secs_of_day % 3600) / 60) as u8;
        let weekday = (days + 4).rem_euclid(7) as u8;
        LocalDateTime {
            year,
            month,
            day,
            hour,
            minute,
            weekday,
        }
    }
}

fn parse_fixed_offset(raw: &str) -> Option<i32> {
    if let Some(rest) = raw.strip_prefix("Etc/GMT") {
        // POSIX Etc/GMT sign convention: Etc/GMT+5 is UTC-5, Etc/GMT-5 is UTC+5.
        let hours: i32 = rest.parse().ok()?;
        if !(-14..=12).contains(&hours) {
            return None;
        }
        return Some(-hours * 3600);
    }
    let sign = if raw.starts_with('+') {
        1
    } else if raw.starts_with('-') {
        -1
    } else {
        return None;
    };
    let rest = &raw[1..];
    let (h_str, m_str) = rest.split_once(':')?;
    let hours: i32 = h_str.parse().ok()?;
    let mins: i32 = m_str.parse().ok()?;
    if hours > 14 || mins >= 60 {
        return None;
    }
    Some(sign * (hours * 3600 + mins * 60))
}

/// Howard Hinnant's `days_from_civil` (days since 1970-01-01).
fn days_from_civil(y: i32, m: u8, d: u8) -> i64 {
    let y = i64::from(y) - if m <= 2 { 1 } else { 0 };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m = i64::from(m);
    let d = i64::from(d);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Howard Hinnant's `civil_from_days`.
fn civil_from_days(z: i64) -> (i32, u8, u8) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    (year as i32, m as u8, d as u8)
}

fn days_in_month(year: i32, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            let leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
            if leap { 29 } else { 28 }
        }
        _ => 30,
    }
}

fn nth_sunday_of_month(year: i32, month: u8, nth: u8) -> i64 {
    let first_day = days_from_civil(year, month, 1);
    let first_wday = (first_day + 4).rem_euclid(7);
    let offset = (7 - first_wday) % 7;
    first_day + offset + i64::from(nth - 1) * 7
}

fn last_sunday_of_month(year: i32, month: u8) -> i64 {
    let dim = days_in_month(year, month);
    let last_day = days_from_civil(year, month, dim);
    let last_wday = (last_day + 4).rem_euclid(7);
    last_day - last_wday
}

/// Per-schedule failure and backoff state tracked by [`RoutineScheduler`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleRuntimeState {
    /// Number of consecutive dispatch/execution failures.
    pub consecutive_failures: u32,
    /// Earliest timestamp when the schedule may attempt again.
    pub backoff_until: Option<Timestamp>,
    /// Whether repeated failures have auto-paused the schedule.
    pub auto_paused: bool,
}

/// Outcome of recording a failure on a schedule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureOutcome {
    /// Schedule enters exponential backoff until `retry_after`.
    Backoff {
        /// Updated consecutive failure count.
        consecutive_failures: u32,
        /// Timestamp after which the schedule may retry.
        retry_after: Timestamp,
    },
    /// Failure threshold reached; caller must pause the schedule.
    AutoPause {
        /// Consecutive failure count that triggered auto-pause.
        consecutive_failures: u32,
    },
}

/// Reason a scheduled occurrence was skipped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkipReason {
    /// Skipped per [`MissedPolicy::Skip`].
    MissedPolicySkip,
    /// Bot already has an active run (enforces max 1 active run per bot).
    BotBusy,
    /// Schedule is currently in failure backoff.
    BackoffActive,
    /// Schedule was auto-paused due to repeated failures.
    AutoPaused,
}

/// Currently running slot tracked for capacity and preemption decisions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveRunSlot {
    /// Active run identifier.
    pub run_id: RunId,
    /// Bot executing the run.
    pub bot_id: BotId,
    /// Exclusively leased workspace identifier.
    pub workspace_id: String,
    /// Priority of the active run.
    pub priority: RunPriority,
    /// When the run started.
    pub started_at: Timestamp,
}

/// Queued dispatch candidate awaiting capacity and workspace lease.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueuedDispatch {
    /// Run identifier for human/manual runs, or `None` for newly due schedule occurrences.
    pub run_id: Option<RunId>,
    /// Occurrence key when originating from a schedule.
    pub occurrence: Option<OccurrenceKey>,
    /// Target bot.
    pub bot_id: BotId,
    /// Target workspace requiring an exclusive lease.
    pub workspace_id: String,
    /// Priority class (`Human` preempts `Routine`).
    pub priority: RunPriority,
    /// Queue insertion timestamp (FIFO within same priority).
    pub created_at: Timestamp,
}

/// Concrete scheduling decision emitted by [`RoutineScheduler`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "data")]
pub enum DispatchAction {
    /// Dispatch a queued human/interactive run.
    DispatchHumanRun {
        /// Run identifier.
        run_id: RunId,
        /// Bot identifier.
        bot_id: BotId,
        /// Workspace to lease exclusively.
        workspace_id: String,
    },
    /// Dispatch a due schedule occurrence.
    DispatchScheduleOccurrence {
        /// Occurrence key for idempotent run creation.
        occurrence: OccurrenceKey,
        /// Bot identifier.
        bot_id: BotId,
        /// Workspace to lease exclusively.
        workspace_id: String,
        /// Next scheduled fire time to persist on the schedule.
        next_fire_at: Timestamp,
    },
    /// Preempt an active routine run so an arriving human run can take its slot.
    PreemptRoutine {
        /// Active routine run to pause/stop.
        preempted_run_id: RunId,
        /// Bot running the preempted routine.
        preempted_bot_id: BotId,
        /// Human run that triggered preemption.
        for_human_run_id: RunId,
    },
    /// Skip a schedule occurrence without creating a run.
    SkipScheduleOccurrence {
        /// Occurrence key.
        occurrence: OccurrenceKey,
        /// Next scheduled fire time to persist on the schedule.
        next_fire_at: Timestamp,
        /// Why the occurrence was skipped.
        reason: SkipReason,
    },
    /// Defer dispatch because the workspace already holds an exclusive lease.
    DeferWorkspaceBusy {
        /// Bot identifier.
        bot_id: BotId,
        /// Busy workspace identifier.
        workspace_id: String,
        /// Priority of the deferred request.
        priority: RunPriority,
    },
    /// Skip dispatch because the pre-dispatch budget hook denied it.
    SkipBudgetExhausted {
        /// Bot identifier.
        bot_id: BotId,
        /// Priority of the denied request.
        priority: RunPriority,
        /// Sanitized denial reason.
        reason: String,
    },
}

/// Coordinator routine scheduler.
#[derive(Debug, Clone, Default)]
pub struct RoutineScheduler {
    policy: SchedulerPolicy,
    states: BTreeMap<ScheduleId, ScheduleRuntimeState>,
}

impl RoutineScheduler {
    /// Creates a new scheduler with the given validated policy.
    pub fn new(policy: SchedulerPolicy) -> DomainResult<Self> {
        policy.validate()?;
        Ok(Self {
            policy,
            states: BTreeMap::new(),
        })
    }

    /// Returns the active policy.
    pub const fn policy(&self) -> SchedulerPolicy {
        self.policy
    }

    /// Returns the runtime state for a schedule, if any failures were recorded.
    pub fn schedule_state(&self, schedule_id: ScheduleId) -> ScheduleRuntimeState {
        self.states.get(&schedule_id).copied().unwrap_or_default()
    }

    /// Computes exponential backoff in milliseconds with deterministic jitter.
    pub fn compute_backoff_ms(&self, consecutive_failures: u32, jitter_seed: u64) -> u64 {
        Self::compute_backoff_ms_for_policy(&self.policy, consecutive_failures, jitter_seed)
    }

    fn compute_backoff_ms_for_policy(
        policy: &SchedulerPolicy,
        consecutive_failures: u32,
        jitter_seed: u64,
    ) -> u64 {
        let base_ms = policy.restart_backoff_seconds.saturating_mul(1000);
        let max_ms = policy.max_backoff_seconds.saturating_mul(1000);
        let shift = consecutive_failures.saturating_sub(1).min(30);
        let exp_ms = base_ms.saturating_mul(1u64 << shift).min(max_ms);

        if policy.jitter_percent == 0 {
            return exp_ms;
        }
        // SplitMix64 mixing on jitter_seed for deterministic, allocation-free jitter.
        let mut z = jitter_seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^= z >> 31;

        let max_jitter = exp_ms.saturating_mul(u64::from(policy.jitter_percent)) / 100;
        let jitter = if max_jitter == 0 {
            0
        } else {
            z % (max_jitter + 1)
        };
        exp_ms.saturating_add(jitter).min(max_ms)
    }

    /// Records a schedule failure, returning either exponential backoff or auto-pause.
    pub fn record_failure(
        &mut self,
        schedule_id: ScheduleId,
        now: Timestamp,
        jitter_seed: u64,
    ) -> FailureOutcome {
        let entry = self.states.entry(schedule_id).or_default();
        entry.consecutive_failures = entry.consecutive_failures.saturating_add(1);
        if entry.consecutive_failures >= self.policy.max_consecutive_failures {
            entry.auto_paused = true;
            entry.backoff_until = None;
            FailureOutcome::AutoPause {
                consecutive_failures: entry.consecutive_failures,
            }
        } else {
            let backoff_ms = Self::compute_backoff_ms_for_policy(
                &self.policy,
                entry.consecutive_failures,
                jitter_seed,
            );
            let retry_after = now
                .checked_add(backoff_ms)
                .unwrap_or_else(|| Timestamp::from_millis(u64::MAX));
            entry.backoff_until = Some(retry_after);
            FailureOutcome::Backoff {
                consecutive_failures: entry.consecutive_failures,
                retry_after,
            }
        }
    }

    /// Resets failure/backoff state after a successful dispatch or run completion.
    pub fn record_success(&mut self, schedule_id: ScheduleId) {
        self.states.remove(&schedule_id);
    }

    /// Evaluates a single due cron schedule against overlap, workspace lease, backoff,
    /// missed-occurrence policy, and pre-dispatch budget hook.
    #[allow(clippy::too_many_arguments)]
    pub fn evaluate_due_schedule(
        &self,
        schedule: &Schedule,
        now: Timestamp,
        bot_has_active_run: bool,
        workspace_id: &str,
        workspace_leased: bool,
        budget_hook: &dyn BudgetCheckHook,
        evaluator: &dyn CronEvaluator,
    ) -> DomainResult<Vec<DispatchAction>> {
        schedule.validate()?;
        if schedule.state != ScheduleState::Enabled {
            return Ok(Vec::new());
        }
        let ScheduleTrigger::Cron(spec) = &schedule.trigger else {
            return Ok(Vec::new());
        };
        let Some(due_at) = schedule.next_fire_at else {
            return Ok(Vec::new());
        };
        if due_at > now {
            return Ok(Vec::new());
        }

        let runtime_state = self.schedule_state(schedule.id);
        let next_future = evaluator.next_fire_at(spec, now)?;

        if runtime_state.auto_paused {
            return Ok(vec![DispatchAction::SkipScheduleOccurrence {
                occurrence: OccurrenceKey {
                    schedule_id: schedule.id,
                    scheduled_for: due_at,
                },
                next_fire_at: next_future,
                reason: SkipReason::AutoPaused,
            }]);
        }
        if runtime_state.backoff_until.is_some_and(|until| now < until) {
            return Ok(vec![DispatchAction::SkipScheduleOccurrence {
                occurrence: OccurrenceKey {
                    schedule_id: schedule.id,
                    scheduled_for: due_at,
                },
                next_fire_at: next_future,
                reason: SkipReason::BackoffActive,
            }]);
        }

        // Enforce max 1 active run per bot (non-overlapping routines).
        if bot_has_active_run {
            return Ok(vec![DispatchAction::SkipScheduleOccurrence {
                occurrence: OccurrenceKey {
                    schedule_id: schedule.id,
                    scheduled_for: due_at,
                },
                next_fire_at: next_future,
                reason: SkipReason::BotBusy,
            }]);
        }

        // Enforce exclusive workspace lease.
        if workspace_leased {
            return Ok(vec![DispatchAction::DeferWorkspaceBusy {
                bot_id: schedule.bot_id,
                workspace_id: workspace_id.to_string(),
                priority: RunPriority::Routine,
            }]);
        }

        // Pre-dispatch budget hook.
        if let BudgetCheckResult::Deny { reason } =
            budget_hook.check_budget(schedule.bot_id, RunPriority::Routine)?
        {
            return Ok(vec![DispatchAction::SkipBudgetExhausted {
                bot_id: schedule.bot_id,
                priority: RunPriority::Routine,
                reason,
            }]);
        }

        let mut all_due = vec![due_at];
        if schedule.missed_policy == MissedPolicy::Backfill
            && self.policy.max_backfill_occurrences > 1
        {
            let extra = evaluator.due_occurrences(
                spec,
                due_at,
                now,
                self.policy.max_backfill_occurrences - 1,
            )?;
            all_due.extend(extra);
        } else if schedule.missed_policy == MissedPolicy::FireOnce {
            let later = evaluator.due_occurrences(spec, due_at, now, 64)?;
            if let Some(last) = later.last().copied() {
                all_due = vec![last];
            }
        }

        match schedule.missed_policy {
            MissedPolicy::Skip => {
                // Skip missed occurrences if `now` is more than 1 minute past `due_at`.
                let is_missed = now.duration_since(due_at).is_some_and(|lag| lag >= 60_000);
                let occ = OccurrenceKey {
                    schedule_id: schedule.id,
                    scheduled_for: due_at,
                };
                if is_missed {
                    Ok(vec![DispatchAction::SkipScheduleOccurrence {
                        occurrence: occ,
                        next_fire_at: next_future,
                        reason: SkipReason::MissedPolicySkip,
                    }])
                } else {
                    Ok(vec![DispatchAction::DispatchScheduleOccurrence {
                        occurrence: occ,
                        bot_id: schedule.bot_id,
                        workspace_id: workspace_id.to_string(),
                        next_fire_at: next_future,
                    }])
                }
            }
            MissedPolicy::FireOnce | MissedPolicy::Backfill => {
                let mut actions = Vec::with_capacity(all_due.len());
                for (idx, scheduled_for) in all_due.iter().copied().enumerate() {
                    let next = if idx + 1 < all_due.len() {
                        all_due[idx + 1]
                    } else {
                        next_future
                    };
                    actions.push(DispatchAction::DispatchScheduleOccurrence {
                        occurrence: OccurrenceKey {
                            schedule_id: schedule.id,
                            scheduled_for,
                        },
                        bot_id: schedule.bot_id,
                        workspace_id: workspace_id.to_string(),
                        next_fire_at: next,
                    });
                }
                Ok(actions)
            }
        }
    }

    /// Plans dispatches across queued human and routine requests respecting:
    /// - `Human` priority over `Routine` (including preempting a running routine at capacity),
    /// - max 1 active run per bot,
    /// - exclusive workspace leases,
    /// - pre-dispatch budget hook.
    pub fn plan_dispatches(
        &self,
        active_slots: &[ActiveRunSlot],
        pending: &[QueuedDispatch],
        occupied_workspaces: &BTreeSet<String>,
        budget_hook: &dyn BudgetCheckHook,
    ) -> DomainResult<Vec<DispatchAction>> {
        let mut sorted: Vec<&QueuedDispatch> = pending.iter().collect();
        sorted.sort_by_key(|req| (req.priority, req.created_at));

        let mut active_bots: BTreeSet<BotId> = active_slots.iter().map(|s| s.bot_id).collect();
        let mut busy_workspaces = occupied_workspaces.clone();
        let mut used_slots = active_slots.len();
        let mut preemptable_routines: Vec<&ActiveRunSlot> = active_slots
            .iter()
            .filter(|s| s.priority == RunPriority::Routine)
            .collect();
        // Preempt most recently started routine first.
        preemptable_routines.sort_by_key(|s| std::cmp::Reverse(s.started_at));

        let mut actions = Vec::new();

        for req in sorted {
            if active_bots.contains(&req.bot_id) {
                continue;
            }
            if busy_workspaces.contains(&req.workspace_id) {
                actions.push(DispatchAction::DeferWorkspaceBusy {
                    bot_id: req.bot_id,
                    workspace_id: req.workspace_id.clone(),
                    priority: req.priority,
                });
                continue;
            }

            if used_slots >= self.policy.max_concurrent_bots {
                if req.priority == RunPriority::Human && self.policy.allow_human_preemption {
                    let Some(human_run_id) = req.run_id else {
                        continue;
                    };
                    let Some(victim) = preemptable_routines.pop() else {
                        continue;
                    };
                    if let BudgetCheckResult::Deny { reason } =
                        budget_hook.check_budget(req.bot_id, req.priority)?
                    {
                        actions.push(DispatchAction::SkipBudgetExhausted {
                            bot_id: req.bot_id,
                            priority: req.priority,
                            reason,
                        });
                        continue;
                    }
                    active_bots.remove(&victim.bot_id);
                    busy_workspaces.remove(&victim.workspace_id);
                    actions.push(DispatchAction::PreemptRoutine {
                        preempted_run_id: victim.run_id,
                        preempted_bot_id: victim.bot_id,
                        for_human_run_id: human_run_id,
                    });
                    active_bots.insert(req.bot_id);
                    busy_workspaces.insert(req.workspace_id.clone());
                    actions.push(DispatchAction::DispatchHumanRun {
                        run_id: human_run_id,
                        bot_id: req.bot_id,
                        workspace_id: req.workspace_id.clone(),
                    });
                }
                continue;
            }

            if let BudgetCheckResult::Deny { reason } =
                budget_hook.check_budget(req.bot_id, req.priority)?
            {
                actions.push(DispatchAction::SkipBudgetExhausted {
                    bot_id: req.bot_id,
                    priority: req.priority,
                    reason,
                });
                continue;
            }

            match req.priority {
                RunPriority::Human => {
                    if let Some(run_id) = req.run_id {
                        used_slots += 1;
                        active_bots.insert(req.bot_id);
                        busy_workspaces.insert(req.workspace_id.clone());
                        actions.push(DispatchAction::DispatchHumanRun {
                            run_id,
                            bot_id: req.bot_id,
                            workspace_id: req.workspace_id.clone(),
                        });
                    }
                }
                RunPriority::Routine => {
                    if let Some(occurrence) = req.occurrence {
                        used_slots += 1;
                        active_bots.insert(req.bot_id);
                        busy_workspaces.insert(req.workspace_id.clone());
                        actions.push(DispatchAction::DispatchScheduleOccurrence {
                            occurrence,
                            bot_id: req.bot_id,
                            workspace_id: req.workspace_id.clone(),
                            next_fire_at: req.created_at,
                        });
                    }
                }
            }
        }

        Ok(actions)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::EventMeta;
    use crate::ids::{CorrelationId, EventId};
    use crate::model::schedule::RunTemplate;
    use ulid::Ulid;

    fn bot_id(n: u128) -> BotId {
        BotId::from_ulid(Ulid::from_parts(1, n))
    }

    fn run_id(n: u128) -> RunId {
        RunId::from_ulid(Ulid::from_parts(2, n))
    }

    fn schedule_id(n: u128) -> ScheduleId {
        ScheduleId::from_ulid(Ulid::from_parts(3, n))
    }

    fn meta(ts: u64) -> EventMeta {
        EventMeta {
            event_id: EventId::from_ulid(Ulid::from_parts(4, ts.into())),
            occurred_at: Timestamp::from_millis(ts),
            correlation_id: CorrelationId::from_ulid(Ulid::from_parts(5, ts.into())),
        }
    }

    fn make_schedule(
        id: ScheduleId,
        bot: BotId,
        expr: &str,
        tz: &str,
        missed: MissedPolicy,
        next_fire_at: Timestamp,
    ) -> Schedule {
        Schedule::new(
            id,
            bot,
            "routine".into(),
            ScheduleTrigger::Cron(CronSpec::new(expr, tz).unwrap()),
            RunTemplate::new("Check status".into(), vec!["Exit 0".into()]).unwrap(),
            missed,
            Some(next_fire_at),
            Timestamp::from_millis(1),
            meta(1),
        )
        .unwrap()
        .0
    }

    #[test]
    fn default_limit_is_eight_bots() {
        assert_eq!(SchedulerLimits::default().max_concurrent_bots, 8);
        assert_eq!(SchedulerPolicy::default().max_concurrent_bots, 8);
    }

    #[test]
    fn cron_dst_spring_forward_and_fall_back() {
        let eval = PureRustCronEvaluator;
        // 2025-03-09 in America/New_York: 02:00 jumps to 03:00 (spring forward).
        // A cron at 02:30 local MUST skip 2025-03-09 and fire on 2025-03-10 02:30 EDT (06:30 UTC).
        let spec_gap = CronSpec::new("30 2 * * *", "America/New_York").unwrap();
        // 2025-03-09 06:00:00 UTC = 01:00 EST
        let before_gap_ms = (days_from_civil(2025, 3, 9) * 86_400 + 6 * 3600) as u64 * 1000;
        let next_gap = eval
            .next_fire_at(&spec_gap, Timestamp::from_millis(before_gap_ms))
            .unwrap();
        let expected_next_day_ms =
            (days_from_civil(2025, 3, 10) * 86_400 + 6 * 3600 + 30 * 60) as u64 * 1000;
        assert_eq!(next_gap.as_millis(), expected_next_day_ms);

        // 2025-11-02 in America/New_York: 02:00 falls back to 01:00 (fall back).
        // A cron at 01:30 local MUST fire only ONCE (at 01:30 EDT = 05:30 UTC), NOT again at 01:30 EST (06:30 UTC).
        let spec_fold = CronSpec::new("30 1 * * *", "America/New_York").unwrap();
        // 2025-11-02 05:00:00 UTC = 01:00 EDT
        let before_fold_ms = (days_from_civil(2025, 11, 2) * 86_400 + 5 * 3600) as u64 * 1000;
        let first_fire = eval
            .next_fire_at(&spec_fold, Timestamp::from_millis(before_fold_ms))
            .unwrap();
        let expected_first_ms =
            (days_from_civil(2025, 11, 2) * 86_400 + 5 * 3600 + 30 * 60) as u64 * 1000;
        assert_eq!(first_fire.as_millis(), expected_first_ms);

        // Next fire after 01:30 EDT MUST be 2025-11-03 01:30 EST (06:30 UTC), skipping 2025-11-02 01:30 EST.
        let second_fire = eval.next_fire_at(&spec_fold, first_fire).unwrap();
        let expected_second_ms =
            (days_from_civil(2025, 11, 3) * 86_400 + 6 * 3600 + 30 * 60) as u64 * 1000;
        assert_eq!(second_fire.as_millis(), expected_second_ms);
    }

    #[test]
    fn overlap_skips_when_bot_has_active_run() {
        let sched_id = schedule_id(1);
        let bot = bot_id(1);
        let due_ms = (days_from_civil(2025, 6, 1) * 86_400 + 9 * 3600) as u64 * 1000;
        let due = Timestamp::from_millis(due_ms);
        let schedule = make_schedule(
            sched_id,
            bot,
            "0 9 * * *",
            "UTC",
            MissedPolicy::FireOnce,
            due,
        );

        let scheduler = RoutineScheduler::default();
        let actions = scheduler
            .evaluate_due_schedule(
                &schedule,
                due,
                true,
                "ws-1",
                false,
                &AllowAllBudgetHook,
                &PureRustCronEvaluator,
            )
            .unwrap();
        assert!(matches!(
            actions.as_slice(),
            [DispatchAction::SkipScheduleOccurrence {
                reason: SkipReason::BotBusy,
                ..
            }]
        ));
    }

    #[test]
    fn human_run_preempts_routine_at_max_concurrent_bots() {
        let policy = SchedulerPolicy {
            max_concurrent_bots: 1,
            ..SchedulerPolicy::default()
        };
        let scheduler = RoutineScheduler::new(policy).unwrap();

        let routine_bot = bot_id(1);
        let routine_run = run_id(1);
        let human_bot = bot_id(2);
        let human_run = run_id(2);

        let active = vec![ActiveRunSlot {
            run_id: routine_run,
            bot_id: routine_bot,
            workspace_id: "ws-routine".into(),
            priority: RunPriority::Routine,
            started_at: Timestamp::from_millis(100),
        }];
        let pending = vec![QueuedDispatch {
            run_id: Some(human_run),
            occurrence: None,
            bot_id: human_bot,
            workspace_id: "ws-human".into(),
            priority: RunPriority::Human,
            created_at: Timestamp::from_millis(200),
        }];
        let mut occupied = BTreeSet::new();
        occupied.insert("ws-routine".into());

        let actions = scheduler
            .plan_dispatches(&active, &pending, &occupied, &AllowAllBudgetHook)
            .unwrap();
        assert_eq!(
            actions,
            vec![
                DispatchAction::PreemptRoutine {
                    preempted_run_id: routine_run,
                    preempted_bot_id: routine_bot,
                    for_human_run_id: human_run,
                },
                DispatchAction::DispatchHumanRun {
                    run_id: human_run,
                    bot_id: human_bot,
                    workspace_id: "ws-human".into(),
                },
            ]
        );
    }

    #[test]
    fn exponential_backoff_and_auto_pause_after_repeated_failures() {
        let policy = SchedulerPolicy {
            restart_backoff_seconds: 5,
            max_backoff_seconds: 60,
            jitter_percent: 20,
            max_consecutive_failures: 3,
            ..SchedulerPolicy::default()
        };
        let mut scheduler = RoutineScheduler::new(policy).unwrap();
        let sid = schedule_id(42);
        let now = Timestamp::from_millis(1_000_000);

        let f1 = scheduler.record_failure(sid, now, 7);
        assert!(matches!(
            f1,
            FailureOutcome::Backoff {
                consecutive_failures: 1,
                retry_after
            } if retry_after.as_millis() >= 1_005_000 && retry_after.as_millis() <= 1_006_000
        ));

        let f2 = scheduler.record_failure(sid, now, 7);
        assert!(matches!(
            f2,
            FailureOutcome::Backoff {
                consecutive_failures: 2,
                retry_after
            } if retry_after.as_millis() >= 1_010_000 && retry_after.as_millis() <= 1_012_000
        ));

        let f3 = scheduler.record_failure(sid, now, 7);
        assert_eq!(
            f3,
            FailureOutcome::AutoPause {
                consecutive_failures: 3,
            }
        );
        assert!(scheduler.schedule_state(sid).auto_paused);

        scheduler.record_success(sid);
        assert!(!scheduler.schedule_state(sid).auto_paused);
        assert_eq!(scheduler.schedule_state(sid).consecutive_failures, 0);
    }

    #[test]
    fn budget_hook_denies_dispatch_when_exhausted() {
        struct DenyBudget;
        impl BudgetCheckHook for DenyBudget {
            fn check_budget(
                &self,
                _bot_id: BotId,
                _priority: RunPriority,
            ) -> DomainResult<BudgetCheckResult> {
                Ok(BudgetCheckResult::Deny {
                    reason: "monthly_cap_reached".into(),
                })
            }
        }

        let sched_id = schedule_id(9);
        let bot = bot_id(9);
        let due_ms = (days_from_civil(2025, 6, 1) * 86_400 + 9 * 3600) as u64 * 1000;
        let due = Timestamp::from_millis(due_ms);
        let schedule = make_schedule(
            sched_id,
            bot,
            "0 9 * * *",
            "UTC",
            MissedPolicy::FireOnce,
            due,
        );

        let scheduler = RoutineScheduler::default();
        let actions = scheduler
            .evaluate_due_schedule(
                &schedule,
                due,
                false,
                "ws-9",
                false,
                &DenyBudget,
                &PureRustCronEvaluator,
            )
            .unwrap();
        assert_eq!(
            actions,
            vec![DispatchAction::SkipBudgetExhausted {
                bot_id: bot,
                priority: RunPriority::Routine,
                reason: "monthly_cap_reached".into(),
            }]
        );
    }
}
