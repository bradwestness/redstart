use chrono::{Datelike, Local, NaiveDate, TimeZone, Timelike};

const MAX_SEARCH_YEARS: i32 = 8;

/// Parsed 5-field cron schedule (`minute hour day-of-month month day-of-week`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CronSchedule {
    minutes: Vec<u32>,
    hours: Vec<u32>,
    days_of_month: Vec<u32>,
    months: Vec<u32>,
    days_of_week: Vec<u32>,
    dom_is_wildcard: bool,
    dow_is_wildcard: bool,
}

impl CronSchedule {
    /// Parses standard 5-field cron expressions and common `@` aliases (`@hourly`, `@daily`,
    /// `@midnight`, `@weekly`, `@monthly`).
    pub fn parse(expr: &str) -> Result<Self, String> {
        let trimmed = expr.trim();
        let expanded = match trimmed.to_ascii_lowercase().as_str() {
            "@hourly" => "0 * * * *",
            "@daily" | "@midnight" => "0 0 * * *",
            "@weekly" => "0 0 * * 0",
            "@monthly" => "0 0 1 * *",
            _ => trimmed,
        };
        let fields: Vec<&str> = expanded.split_whitespace().collect();
        if fields.len() != 5 {
            return Err(
                "cron expression must have 5 fields: minute hour day-of-month month day-of-week"
                    .to_owned(),
            );
        }
        let minutes = parse_cron_field(fields[0], 0, 59, false)?;
        let hours = parse_cron_field(fields[1], 0, 23, false)?;
        let days_of_month = parse_cron_field(fields[2], 1, 31, false)?;
        let months = parse_cron_field(fields[3], 1, 12, false)?;
        let days_of_week = parse_cron_field(fields[4], 0, 7, true)?;

        Ok(Self {
            minutes,
            hours,
            days_of_month,
            months,
            days_of_week,
            dom_is_wildcard: fields[2] == "*",
            dow_is_wildcard: fields[4] == "*",
        })
    }

    /// Computes the next local wall-clock occurrence strictly after `after_unix_secs`, returned as
    /// a UTC Unix timestamp.
    #[must_use]
    pub fn next_after(&self, after_unix_secs: i64) -> Option<i64> {
        self.next_after_in_tz(after_unix_secs, &Local)
    }

    /// Computes the next wall-clock occurrence in `tz` strictly after `after_unix_secs`, using
    /// calendar arithmetic so month transitions and DST spring-forward/fall-back boundaries are
    /// handled accurately without skipping runs or double-firing.
    #[must_use]
    pub fn next_after_in_tz<Tz: TimeZone>(&self, after_unix_secs: i64, tz: &Tz) -> Option<i64> {
        let min_utc = after_unix_secs
            .checked_sub(after_unix_secs.rem_euclid(60))?
            .checked_add(60)?;
        let start_dt = tz.timestamp_opt(min_utc, 0).single()?;
        let mut date = start_dt.date_naive();
        let mut hour = start_dt.hour();
        let mut minute = start_dt.minute();
        let max_year = date.year().saturating_add(MAX_SEARCH_YEARS);

        while date.year() <= max_year {
            if !self.months.contains(&date.month()) {
                date = next_matching_month_start(date, &self.months)?;
                hour = 0;
                minute = 0;
                continue;
            }
            if !self.day_matches(date) {
                date = date.succ_opt()?;
                hour = 0;
                minute = 0;
                continue;
            }
            let Some(&next_hour) = self.hours.iter().find(|&&h| h >= hour) else {
                date = date.succ_opt()?;
                hour = 0;
                minute = 0;
                continue;
            };
            if next_hour > hour {
                hour = next_hour;
                minute = 0;
            }
            let Some(&next_minute) = self.minutes.iter().find(|&&m| m >= minute) else {
                advance_one_hour(&mut date, &mut hour, &mut minute)?;
                continue;
            };
            minute = next_minute;

            let naive = date.and_hms_opt(hour, minute, 0)?;
            if let Some(resolved) = tz.from_local_datetime(&naive).earliest()
                && resolved.timestamp() > after_unix_secs
            {
                return Some(resolved.timestamp());
            }
            advance_one_minute(&mut date, &mut hour, &mut minute)?;
        }
        None
    }

    fn day_matches(&self, date: NaiveDate) -> bool {
        let day_of_month_ok = self.days_of_month.contains(&date.day());
        let weekday_ok = self
            .days_of_week
            .contains(&date.weekday().num_days_from_sunday());
        match (self.dom_is_wildcard, self.dow_is_wildcard) {
            (true, true) => true,
            (true, false) => weekday_ok,
            (false, true) => day_of_month_ok,
            (false, false) => day_of_month_ok || weekday_ok,
        }
    }
}

fn next_matching_month_start(date: NaiveDate, months: &[u32]) -> Option<NaiveDate> {
    if let Some(&next_month) = months.iter().find(|&&m| m > date.month()) {
        NaiveDate::from_ymd_opt(date.year(), next_month, 1)
    } else {
        let first_month = *months.first()?;
        NaiveDate::from_ymd_opt(date.year().checked_add(1)?, first_month, 1)
    }
}

fn advance_one_hour(date: &mut NaiveDate, hour: &mut u32, minute: &mut u32) -> Option<()> {
    if *hour < 23 {
        *hour += 1;
        *minute = 0;
    } else {
        *date = date.succ_opt()?;
        *hour = 0;
        *minute = 0;
    }
    Some(())
}

fn advance_one_minute(date: &mut NaiveDate, hour: &mut u32, minute: &mut u32) -> Option<()> {
    if *minute < 59 {
        *minute += 1;
        Some(())
    } else {
        advance_one_hour(date, hour, minute)
    }
}

fn parse_cron_field(
    field: &str,
    min: u32,
    max: u32,
    wrap_sunday: bool,
) -> Result<Vec<u32>, String> {
    let mut values = Vec::new();
    for part in field.split(',') {
        let part = part.trim();
        if part.is_empty() {
            return Err(format!("empty segment in cron field `{field}`"));
        }
        let (range_part, step) = if let Some((lhs, rhs)) = part.split_once('/') {
            let s: u32 = rhs
                .parse()
                .map_err(|_| format!("invalid step `{rhs}` in `{field}`"))?;
            if s == 0 {
                return Err(format!("step cannot be zero in `{field}`"));
            }
            (lhs, s)
        } else {
            (part, 1)
        };

        let (start, end) = if range_part == "*" {
            (min, if wrap_sunday { 6 } else { max })
        } else if let Some((a, b)) = range_part.split_once('-') {
            let lo: u32 = a
                .parse()
                .map_err(|_| format!("invalid range start `{a}` in `{field}`"))?;
            let hi: u32 = b
                .parse()
                .map_err(|_| format!("invalid range end `{b}` in `{field}`"))?;
            if lo < min || hi > max || lo > hi {
                return Err(format!(
                    "range `{range_part}` out of bounds ({min}..={max}) in `{field}`"
                ));
            }
            (lo, hi)
        } else {
            let single: u32 = range_part
                .parse()
                .map_err(|_| format!("invalid value `{range_part}` in `{field}`"))?;
            if single < min || single > max {
                return Err(format!(
                    "value `{single}` out of bounds ({min}..={max}) in `{field}`"
                ));
            }
            if part.contains('/') {
                (single, if wrap_sunday { 6 } else { max })
            } else {
                (single, single)
            }
        };

        let mut v = start;
        while v <= end {
            let normalized = if wrap_sunday && v == 7 { 0 } else { v };
            if !values.contains(&normalized) {
                values.push(normalized);
            }
            match v.checked_add(step) {
                Some(next) => v = next,
                None => break,
            }
        }
    }
    values.sort_unstable();
    if values.is_empty() {
        return Err(format!("cron field `{field}` matched no values"));
    }
    Ok(values)
}

/// Validates a cron expression and returns the next local run timestamp (UTC Unix seconds).
pub fn compute_next_run(expr: &str, now_unix: i64) -> Result<i64, String> {
    let parsed = CronSchedule::parse(expr)?;
    parsed
        .next_after(now_unix)
        .ok_or_else(|| format!("cron expression `{expr}` has no upcoming run"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{FixedOffset, MappedLocalTime, NaiveDateTime};

    /// Deterministic US Central-like timezone for testing 2026 DST transitions:
    /// - CST (-06:00) outside DST
    /// - Spring forward: 2026-03-08 02:00 CST -> 03:00 CDT (UTC 2026-03-08 08:00)
    /// - Fall back: 2026-11-01 02:00 CDT -> 01:00 CST (UTC 2026-11-01 07:00)
    #[derive(Clone, Copy)]
    struct TestCentralTz;

    impl TestCentralTz {
        fn cst() -> FixedOffset {
            FixedOffset::west_opt(6 * 3600).expect("cst")
        }

        fn cdt() -> FixedOffset {
            FixedOffset::west_opt(5 * 3600).expect("cdt")
        }

        fn spring_utc() -> NaiveDateTime {
            NaiveDate::from_ymd_opt(2026, 3, 8)
                .expect("d")
                .and_hms_opt(8, 0, 0)
                .expect("t")
        }

        fn fall_utc() -> NaiveDateTime {
            NaiveDate::from_ymd_opt(2026, 11, 1)
                .expect("d")
                .and_hms_opt(7, 0, 0)
                .expect("t")
        }
    }

    impl TimeZone for TestCentralTz {
        type Offset = FixedOffset;

        fn from_offset(offset: &Self::Offset) -> Self {
            let _ = offset;
            Self
        }

        fn offset_from_local_date(&self, local: &NaiveDate) -> MappedLocalTime<Self::Offset> {
            let noon = local.and_hms_opt(12, 0, 0).expect("noon");
            self.offset_from_local_datetime(&noon)
        }

        fn offset_from_local_datetime(
            &self,
            local: &NaiveDateTime,
        ) -> MappedLocalTime<Self::Offset> {
            let spring_start = NaiveDate::from_ymd_opt(2026, 3, 8)
                .expect("d")
                .and_hms_opt(2, 0, 0)
                .expect("t");
            let spring_end = NaiveDate::from_ymd_opt(2026, 3, 8)
                .expect("d")
                .and_hms_opt(3, 0, 0)
                .expect("t");
            let fall_start = NaiveDate::from_ymd_opt(2026, 11, 1)
                .expect("d")
                .and_hms_opt(1, 0, 0)
                .expect("t");
            let fall_end = NaiveDate::from_ymd_opt(2026, 11, 1)
                .expect("d")
                .and_hms_opt(2, 0, 0)
                .expect("t");

            if *local >= spring_start && *local < spring_end {
                MappedLocalTime::None
            } else if *local >= fall_start && *local < fall_end {
                MappedLocalTime::Ambiguous(Self::cdt(), Self::cst())
            } else if *local >= spring_end && *local < fall_start {
                MappedLocalTime::Single(Self::cdt())
            } else {
                MappedLocalTime::Single(Self::cst())
            }
        }

        fn offset_from_utc_date(&self, utc: &NaiveDate) -> Self::Offset {
            let noon = utc.and_hms_opt(12, 0, 0).expect("noon");
            self.offset_from_utc_datetime(&noon)
        }

        fn offset_from_utc_datetime(&self, utc: &NaiveDateTime) -> Self::Offset {
            if *utc >= Self::spring_utc() && *utc < Self::fall_utc() {
                Self::cdt()
            } else {
                Self::cst()
            }
        }
    }

    #[test]
    fn parses_standard_cron_expressions_and_aliases() {
        let hourly = CronSchedule::parse("@hourly").expect("@hourly");
        assert_eq!(hourly.minutes, vec![0]);
        assert_eq!(hourly.hours.len(), 24);

        let weekdays = CronSchedule::parse("30 8 * * 1-5").expect("weekdays");
        assert_eq!(weekdays.minutes, vec![30]);
        assert_eq!(weekdays.hours, vec![8]);
        assert_eq!(weekdays.days_of_week, vec![1, 2, 3, 4, 5]);

        let stepped = CronSchedule::parse("*/15 * * * 0,7").expect("stepped + sunday 7");
        assert_eq!(stepped.minutes, vec![0, 15, 30, 45]);
        assert_eq!(stepped.days_of_week, vec![0]);

        assert!(CronSchedule::parse("invalid").is_err());
        assert!(CronSchedule::parse("60 * * * *").is_err());
        assert!(CronSchedule::parse("*/0 * * * *").is_err());
    }

    #[test]
    fn month_jump_does_not_skip_day_one_morning() {
        let tz = TestCentralTz;
        let sched = CronSchedule::parse("0 8 1 2 *").expect("feb 1 08:00");
        let jan31_1500 = tz
            .with_ymd_and_hms(2026, 1, 31, 15, 0, 0)
            .single()
            .expect("jan31")
            .timestamp();
        let expected = tz
            .with_ymd_and_hms(2026, 2, 1, 8, 0, 0)
            .single()
            .expect("feb1")
            .timestamp();
        assert_eq!(sched.next_after_in_tz(jan31_1500, &tz), Some(expected));
    }

    #[test]
    fn spring_forward_does_not_skip_next_day_midnight_and_skips_gap() {
        let tz = TestCentralTz;
        let monday_midnight = CronSchedule::parse("0 0 * * 1").expect("mon 00:00");
        let sun_0031 = tz
            .with_ymd_and_hms(2026, 3, 8, 0, 31, 0)
            .single()
            .expect("sun")
            .timestamp();
        let expected_mon = tz
            .with_ymd_and_hms(2026, 3, 9, 0, 0, 0)
            .single()
            .expect("mon")
            .timestamp();
        assert_eq!(
            monday_midnight.next_after_in_tz(sun_0031, &tz),
            Some(expected_mon)
        );

        // Nonexistent 02:30 on spring-forward Sunday advances to Monday 02:30 CDT.
        let gap_job = CronSchedule::parse("30 2 * * *").expect("02:30");
        let expected_gap_next = tz
            .with_ymd_and_hms(2026, 3, 9, 2, 30, 0)
            .single()
            .expect("mon 02:30")
            .timestamp();
        assert_eq!(
            gap_job.next_after_in_tz(sun_0031, &tz),
            Some(expected_gap_next)
        );
    }

    #[test]
    fn fall_back_does_not_double_fire_ambiguous_hour() {
        let tz = TestCentralTz;
        let job = CronSchedule::parse("30 1 * * *").expect("01:30 daily");
        let before = tz
            .with_ymd_and_hms(2026, 11, 1, 0, 30, 0)
            .single()
            .expect("before")
            .timestamp();
        let first_run = job
            .next_after_in_tz(before, &tz)
            .expect("first 01:30 CDT run");
        let first_dt = tz.timestamp_opt(first_run, 0).single().expect("dt");
        assert_eq!(
            (
                first_dt.month(),
                first_dt.day(),
                first_dt.hour(),
                first_dt.minute()
            ),
            (11, 1, 1, 30)
        );

        let second_run = job
            .next_after_in_tz(first_run, &tz)
            .expect("next day 01:30 CST run");
        let second_dt = tz.timestamp_opt(second_run, 0).single().expect("dt2");
        assert_eq!(
            (
                second_dt.month(),
                second_dt.day(),
                second_dt.hour(),
                second_dt.minute()
            ),
            (11, 2, 1, 30),
            "must NOT fire a second time at 01:30 CST on the same night"
        );
    }

    #[test]
    fn leap_day_succeeds_and_impossible_dates_fail_fast() {
        let tz = TestCentralTz;
        let base = tz
            .with_ymd_and_hms(2026, 1, 1, 0, 0, 0)
            .single()
            .expect("2026")
            .timestamp();

        let leap = CronSchedule::parse("0 0 29 2 *").expect("feb 29");
        let leap_ts = leap.next_after_in_tz(base, &tz).expect("2028-02-29");
        let leap_dt = tz.timestamp_opt(leap_ts, 0).single().expect("dt");
        assert_eq!(
            (leap_dt.year(), leap_dt.month(), leap_dt.day()),
            (2028, 2, 29)
        );

        let started = std::time::Instant::now();
        let impossible = CronSchedule::parse("0 0 31 2 *").expect("feb 31 parses");
        assert_eq!(impossible.next_after_in_tz(base, &tz), None);
        assert!(
            started.elapsed() < std::time::Duration::from_millis(250),
            "impossible cron must terminate quickly"
        );
    }
}
