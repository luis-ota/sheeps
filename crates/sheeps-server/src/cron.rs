//! Five-field cron, minute resolution, in UTC.
//!
//! This lean edge accepts only `UTC`; IANA timezones belong to the calendar
//! adapter. The expression is configuration data, never code: there is no
//! `@reboot`, shell or free evaluation.

use crate::error::{ServerError, ServerResult};

/// Already compiled cron expression.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CronSchedule {
    minutes: [bool; 64],
    hours: [bool; 64],
    days_of_month: [bool; 64],
    months: [bool; 64],
    days_of_week: [bool; 64],
    dom_any: bool,
    dow_any: bool,
}

const MINUTE_MS: i64 = 60_000;
const SEARCH_DAYS: i64 = 366 * 5;

impl CronSchedule {
    /// Compiles a five-field expression.
    pub fn parse(expression: &str) -> ServerResult<Self> {
        if expression.len() > 512 {
            return Err(ServerError::BadRequest("cron too long"));
        }
        let fields: Vec<&str> = expression.split_whitespace().collect();
        if fields.len() != 5 {
            return Err(ServerError::BadRequest("cron needs five fields"));
        }
        let mut minutes = [false; 64];
        let mut hours = [false; 64];
        let mut days_of_month = [false; 64];
        let mut months = [false; 64];
        let mut days_of_week = [false; 64];
        fill(&mut minutes, parse_field(fields[0], 0, 59)?);
        fill(&mut hours, parse_field(fields[1], 0, 23)?);
        fill(&mut days_of_month, parse_field(fields[2], 1, 31)?);
        fill(&mut months, parse_field(fields[3], 1, 12)?);
        for value in parse_field(fields[4], 0, 7)? {
            days_of_week[(value % 7) as usize] = true;
        }
        Ok(Self {
            minutes,
            hours,
            days_of_month,
            months,
            days_of_week,
            dom_any: fields[2].starts_with('*'),
            dow_any: fields[4].starts_with('*'),
        })
    }

    /// Next occurrence strictly after `after_ms`, in UTC.
    pub fn next_after_ms(&self, after_ms: i64) -> Option<i64> {
        if after_ms < 0 {
            return None;
        }
        let first_minute = after_ms / MINUTE_MS + 1;
        let limit = first_minute + SEARCH_DAYS * 1440;
        for minute_index in first_minute..=limit {
            let day = minute_index.div_euclid(1440);
            let minute_of_day = minute_index.rem_euclid(1440);
            let hour = (minute_of_day / 60) as usize;
            let minute = (minute_of_day % 60) as usize;
            if !self.hours[hour] || !self.minutes[minute] {
                continue;
            }
            let (_, month, day_of_month) = civil_from_days(day);
            let weekday = (day + 4).rem_euclid(7);
            if self.day_matches(month, day_of_month, weekday) {
                return Some(minute_index * MINUTE_MS);
            }
        }
        None
    }

    fn day_matches(&self, month: u32, day: u32, weekday: i64) -> bool {
        if !self.months[month as usize] {
            return false;
        }
        let dom = self.days_of_month[day as usize];
        let dow = self.days_of_week[weekday as usize];
        match (self.dom_any, self.dow_any) {
            (true, true) => true,
            (false, true) => dom,
            (true, false) => dow,
            // Classic cron: with both restricted, the day matches by OR.
            (false, false) => dom || dow,
        }
    }
}

fn parse_field(field: &str, minimum: u32, maximum: u32) -> ServerResult<Vec<u32>> {
    let mut values = Vec::new();
    for part in field.split(',') {
        if part.is_empty() {
            return Err(ServerError::BadRequest("empty cron term"));
        }
        let (range, step) = match part.split_once('/') {
            Some((range, step)) => {
                let step: u32 = step
                    .parse()
                    .map_err(|_| ServerError::BadRequest("invalid cron step"))?;
                if step == 0 {
                    return Err(ServerError::BadRequest("invalid cron step"));
                }
                (range, step)
            }
            None => (part, 1),
        };
        let (start, end) = if range == "*" {
            (minimum, maximum)
        } else if let Some((start, end)) = range.split_once('-') {
            let start: u32 = start
                .parse()
                .map_err(|_| ServerError::BadRequest("invalid cron range"))?;
            let end: u32 = end
                .parse()
                .map_err(|_| ServerError::BadRequest("invalid cron range"))?;
            (start, end)
        } else {
            let value: u32 = range
                .parse()
                .map_err(|_| ServerError::BadRequest("invalid cron value"))?;
            if part.contains('/') {
                (value, maximum)
            } else {
                (value, value)
            }
        };
        if start < minimum || end > maximum || start > end {
            return Err(ServerError::BadRequest("cron value out of range"));
        }
        let mut value = start;
        while value <= end {
            values.push(value);
            value = value.saturating_add(step);
        }
    }
    Ok(values)
}

fn fill(target: &mut [bool; 64], values: Vec<u32>) {
    for value in values {
        target[value as usize] = true;
    }
}

/// Civil date from days since 1970-01-01 (Hinnant's algorithm).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { year + 1 } else { year };
    (year, month as u32, day as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY_MS: i64 = 86_400_000;

    fn at(year: i64, month: u32, day: u32, hour: u32, minute: u32) -> i64 {
        days_from_civil(year, month, day) * DAY_MS
            + i64::from(hour) * 3_600_000
            + i64::from(minute) * MINUTE_MS
    }

    fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
        let year = if month <= 2 { year - 1 } else { year };
        let era = if year >= 0 { year } else { year - 399 } / 400;
        let yoe = year - era * 400;
        let mp = if month > 2 {
            i64::from(month) - 3
        } else {
            i64::from(month) + 9
        };
        let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146_097 + doe - 719_468
    }

    #[test]
    fn every_minute_advances_one_minute() {
        let schedule = CronSchedule::parse("* * * * *").unwrap();
        let now = at(2026, 11, 25, 12, 34) + 1_000;
        assert_eq!(schedule.next_after_ms(now), Some(at(2026, 11, 25, 12, 35)));
    }

    #[test]
    fn weekdays_at_eight_am() {
        let schedule = CronSchedule::parse("0 8 * * 1-5").unwrap();
        let friday = at(2026, 11, 27, 8, 0);
        assert_eq!(
            schedule.next_after_ms(friday + 1),
            Some(at(2026, 11, 30, 8, 0)),
            "Friday 08:00 must skip the weekend"
        );
    }

    #[test]
    fn step_and_list_are_respected() {
        let schedule = CronSchedule::parse("*/15 9-10 * * *").unwrap();
        let now = at(2026, 11, 25, 9, 16);
        assert_eq!(schedule.next_after_ms(now), Some(at(2026, 11, 25, 9, 30)));
    }

    #[test]
    fn invalid_expression_is_rejected() {
        for invalid in [
            "",
            "* * * *",
            "* * * * * *",
            "60 * * * *",
            "* 24 * * *",
            "@reboot",
        ] {
            assert!(CronSchedule::parse(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn leap_february_twenty_ninth_is_reached() {
        let schedule = CronSchedule::parse("0 0 29 2 *").unwrap();
        let now = at(2026, 3, 1, 0, 0);
        assert_eq!(schedule.next_after_ms(now), Some(at(2028, 2, 29, 0, 0)));
    }

    #[test]
    fn civil_date_round_trips_to_the_epoch() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20_000), (2024, 10, 4));
    }
}
