use chrono::{Local, TimeZone};

pub(crate) const DAY_SHORT: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

pub(crate) fn format_local_short_datetime(unix_secs: Option<i64>) -> String {
    let Some(ts) = unix_secs else {
        return "—".to_owned();
    };
    Local.timestamp_opt(ts, 0).single().map_or_else(
        || ts.to_string(),
        |dt| dt.format("%b %-d, %H:%M").to_string(),
    )
}

pub(crate) fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut out: String = s.chars().take(max_chars).collect();
    if s.chars().count() > max_chars {
        out.push('…');
    }
    out
}

fn format_clock_12h(hour: u32, minute: u32) -> String {
    let suffix = if hour >= 12 { "PM" } else { "AM" };
    let h12 = match hour % 12 {
        0 => 12,
        n => n,
    };
    format!("{h12}:{minute:02} {suffix}")
}

fn ordinal_day(day: u32) -> String {
    let suffix = match (day % 10, day % 100) {
        (1, 11) | (2, 12) | (3, 13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{day}{suffix}")
}

fn parse_dow_set(field: &str) -> Option<Vec<usize>> {
    let mut out = Vec::new();
    for seg in field.split(',') {
        let (start, end) = if let Some((a, b)) = seg.split_once('-') {
            (a.parse::<usize>().ok()?, b.parse::<usize>().ok()?)
        } else {
            let d = seg.parse::<usize>().ok()?;
            (d, d)
        };
        if start > end || end > 7 {
            return None;
        }
        for d in start..=end {
            let norm = if d == 7 { 0 } else { d };
            if !out.contains(&norm) {
                out.push(norm);
            }
        }
    }
    out.sort_unstable();
    (!out.is_empty()).then_some(out)
}

/// Converts common 5-field cron expressions (and `@` aliases) into a concise human summary.
#[must_use]
pub fn describe_cron_human(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let expanded = match trimmed.to_ascii_lowercase().as_str() {
        "@hourly" => "0 * * * *",
        "@daily" | "@midnight" => "0 0 * * *",
        "@weekly" => "0 0 * * 0",
        "@monthly" => "0 0 1 * *",
        _ => trimmed,
    };
    let parts: Vec<&str> = expanded.split_whitespace().collect();
    if parts.len() != 5 {
        return None;
    }
    let (minute_field, hour_field, monthday_field, month_field, weekday_field) =
        (parts[0], parts[1], parts[2], parts[3], parts[4]);
    if month_field != "*" {
        return None;
    }
    if let Some(step) = minute_field.strip_prefix("*/")
        && hour_field == "*"
        && monthday_field == "*"
        && weekday_field == "*"
        && let Ok(n) = step.parse::<u32>()
    {
        return Some(if n == 1 {
            "Every minute".to_owned()
        } else {
            format!("Every {n} minutes")
        });
    }
    let min = minute_field.parse::<u32>().ok()?;
    if min > 59 {
        return None;
    }
    if monthday_field == "*" && weekday_field == "*" {
        if hour_field == "*" {
            return Some(if min == 0 {
                "Every hour".to_owned()
            } else {
                format!("Hourly at :{min:02}")
            });
        }
        if let Some(step) = hour_field.strip_prefix("*/")
            && let Ok(n) = step.parse::<u32>()
        {
            return Some(if min == 0 {
                format!("Every {n} hours")
            } else {
                format!("Every {n} hours at :{min:02}")
            });
        }
    }
    let hour = hour_field.parse::<u32>().ok()?;
    if hour > 23 {
        return None;
    }
    let clock = format_clock_12h(hour, min);
    if monthday_field == "*" && weekday_field == "*" {
        return Some(format!("Every day at {clock}"));
    }
    if monthday_field == "*" && weekday_field != "*" {
        let dows = parse_dow_set(weekday_field)?;
        let label = match dows.as_slice() {
            [0, 1, 2, 3, 4, 5, 6] => "Every day".to_owned(),
            [1, 2, 3, 4, 5] => "Weekdays".to_owned(),
            [0, 6] => "Weekends".to_owned(),
            days => days
                .iter()
                .map(|&d| DAY_SHORT[d])
                .collect::<Vec<_>>()
                .join(", "),
        };
        return Some(format!("{label} at {clock}"));
    }
    if weekday_field == "*"
        && let Ok(dom) = monthday_field.parse::<u32>()
        && (1..=31).contains(&dom)
    {
        return Some(format!("Monthly on the {} at {clock}", ordinal_day(dom)));
    }
    None
}

fn is_markdown_table_divider(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.contains('|')
        && trimmed
            .chars()
            .all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t'))
}

/// Strips Markdown headings, bold/italic/code punctuation, and pipe-table dividers so schedule
/// prompts and last-reply previews read as clean plain text.
#[must_use]
pub(crate) fn strip_markdown_preview(raw: &str) -> String {
    let mut parts = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || is_markdown_table_divider(trimmed) {
            continue;
        }
        let no_heading = trimmed.trim_start_matches('#').trim_start();
        let no_quote = no_heading.trim_start_matches('>').trim_start();
        let cleaned: String = no_quote
            .replace("**", "")
            .replace("__", "")
            .replace(['`', '*', '|'], " ");
        let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
        if !collapsed.is_empty() {
            parts.push(collapsed);
        }
    }
    parts.join(" · ")
}
