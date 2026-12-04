use chrono::{Local, TimeZone};
use maud::{Markup, PreEscaped, html};

use crate::db::ScheduledTask;
use crate::web_partials::encode_query_component;

const ICON_X: &str = r#"<path d="M18 6 6 18"/><path d="m6 6 12 12"/>"#;
const INTERVAL_PRESETS: [(&str, &str); 8] = [
    ("5m", "*/5 * * * *"),
    ("15m", "*/15 * * * *"),
    ("30m", "*/30 * * * *"),
    ("1h", "0 * * * *"),
    ("2h", "0 */2 * * *"),
    ("4h", "0 */4 * * *"),
    ("6h", "0 */6 * * *"),
    ("12h", "0 */12 * * *"),
];
const DAY_SHORT: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

fn format_local_short_datetime(unix_secs: Option<i64>) -> String {
    let Some(ts) = unix_secs else {
        return "—".to_owned();
    };
    Local.timestamp_opt(ts, 0).single().map_or_else(
        || ts.to_string(),
        |dt| dt.format("%b %-d, %H:%M").to_string(),
    )
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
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

/// Renders the Scheduled Tasks modal dialog with the visual Schedule Builder form.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn render_schedules_dialog(schedules_post_url: &str) -> Markup {
    html! {
        dialog id="rs-schedules-dialog" class="rs-viewer-dialog" {
            article class="rs-viewer-article" style="max-width:760px;" {
                header class="rs-viewer-hdr" {
                    div class="rs-viewer-title-wrap" {
                        strong { "Scheduled Tasks" }
                        div class="rs-muted" style="font-size:0.76rem;" {
                            "Automated prompts that run on redstart-server and notify your devices"
                        }
                    }
                    button type="button" class="outline secondary rs-icon-btn" id="rs-schedules-close" aria-label="Close" title="Close" {
                        svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" style="display:block;flex-shrink:0;" {
                            (PreEscaped(ICON_X))
                        }
                    }
                }
                div class="rs-viewer-body" style="display:flex;flex-direction:column;gap:0.9rem;" {
                    div id="rs-schedules-list" style="display:flex;flex-direction:column;gap:0.55rem;" {
                        div class="rs-muted" { "Loading schedules…" }
                    }
                    form id="rs-schedule-form"
                        hx-post=(schedules_post_url)
                        hx-target="#rs-schedules-list"
                        hx-swap="innerHTML"
                        style="border-top:1px solid var(--rs-border);padding-top:0.85rem;display:flex;flex-direction:column;gap:0.65rem;margin:0;" {
                        strong id="rs-sched-form-title" { "New Scheduled Task" }
                        input type="hidden" id="rs-sched-id" name="id" value="";
                        input type="hidden" id="rs-sched-cron" name="cron_expr" value="0 8 * * 1-5";

                        div class="rs-sched-field" {
                            label class="rs-sched-field-lbl" for="rs-sched-name" { "Task name" }
                            input type="text" id="rs-sched-name" name="name" placeholder="e.g. Morning CI check" required style="margin:0;";
                        }
                        div class="rs-sched-field" {
                            span class="rs-sched-field-lbl" { "Schedule" }
                            div class="rs-sched-builder" id="rs-sched-builder" {
                                div class="rs-sched-modes" id="rs-sched-modes" role="tablist" aria-label="Schedule frequency" {
                                    button type="button" class="rs-seg-tab" data-sched-mode="interval" { "Interval" }
                                    button type="button" class="rs-seg-tab" data-sched-mode="daily" { "Daily" }
                                    button type="button" class="rs-seg-tab active" data-sched-mode="weekly" { "Weekly" }
                                    button type="button" class="rs-seg-tab" data-sched-mode="monthly" { "Monthly" }
                                    button type="button" class="rs-seg-tab" data-sched-mode="custom" { "Custom" }
                                }
                                div class="rs-sched-pane" id="rs-sched-pane-interval" hidden {
                                    div class="rs-sched-subrow" {
                                        span class="rs-sched-sub-lbl" { "Every" }
                                        div class="rs-chips" id="rs-sched-interval-chips" {
                                            @for (label, expr) in INTERVAL_PRESETS {
                                                button type="button" class="rs-quiet-chip rs-mono" data-interval-cron=(expr) { (label) }
                                            }
                                        }
                                    }
                                }
                                div class="rs-sched-pane" id="rs-sched-pane-time" {
                                    div class="rs-sched-time-row" {
                                        label class="rs-sched-sub-lbl" for="rs-sched-time" { "Time" }
                                        input type="time" id="rs-sched-time" value="08:00" class="rs-mono rs-sched-time-input";
                                        div class="rs-chips" id="rs-sched-time-presets" {
                                            button type="button" class="rs-quiet-chip" data-time="08:00" { "8 AM" }
                                            button type="button" class="rs-quiet-chip" data-time="09:00" { "9 AM" }
                                            button type="button" class="rs-quiet-chip" data-time="12:00" { "12 PM" }
                                            button type="button" class="rs-quiet-chip" data-time="18:00" { "6 PM" }
                                        }
                                    }
                                }
                                div class="rs-sched-pane" id="rs-sched-pane-weekly" {
                                    div class="rs-sched-week-hdr" {
                                        span class="rs-sched-sub-lbl" { "Days" }
                                        div class="rs-chips" id="rs-sched-dow-shortcuts" {
                                            button type="button" class="rs-quiet-chip" data-dow-set="1,2,3,4,5" { "Weekdays" }
                                            button type="button" class="rs-quiet-chip" data-dow-set="0,6" { "Weekends" }
                                            button type="button" class="rs-quiet-chip" data-dow-set="0,1,2,3,4,5,6" { "Every day" }
                                        }
                                    }
                                    div class="rs-dow-seg" id="rs-sched-dow-row" {
                                        @for (dow, label) in DAY_SHORT.iter().enumerate() {
                                            button type="button" class="rs-dow-btn" data-dow=(dow) aria-pressed="false" { (label) }
                                        }
                                    }
                                }
                                div class="rs-sched-pane" id="rs-sched-pane-monthly" hidden {
                                    div class="rs-sched-sub-lbl" style="margin-bottom:0.35rem;" { "Day of month" }
                                    div class="rs-dom-grid" id="rs-sched-dom-grid" {
                                        @for day in 1u8..=31u8 {
                                            button type="button" class="rs-dom-btn" data-dom=(day) { (day) }
                                        }
                                    }
                                }
                                div class="rs-sched-pane" id="rs-sched-pane-custom" hidden {
                                    input type="text" id="rs-sched-cron-custom" class="rs-mono" placeholder="min hour dom month dow (e.g. 0 8 * * 1-5)" style="margin:0;";
                                    div class="rs-muted" style="font-size:0.74rem;margin-top:0.25rem;" {
                                        "5-field local-time cron or @hourly / @daily / @weekly / @monthly"
                                    }
                                }
                                div class="rs-sched-summary-bar" {
                                    span id="rs-sched-summary" class="rs-sched-summary-text" { "Weekdays at 8:00 AM" }
                                    span id="rs-sched-cron-preview" class="rs-sched-cron-code rs-mono" { "0 8 * * 1-5" }
                                }
                            }
                        }
                        div class="rs-sched-two-col" {
                            div class="rs-sched-field" {
                                label class="rs-sched-field-lbl" for="rs-sched-agent" { "Agent" }
                                select id="rs-sched-agent" name="agent_id" style="margin:0;" {}
                            }
                            div class="rs-sched-field" {
                                label class="rs-sched-field-lbl" for="rs-sched-cwd" { "Working directory" }
                                input type="text" id="rs-sched-cwd" name="cwd" class="rs-mono" placeholder="/path/to/repo" style="margin:0;";
                            }
                        }
                        div class="rs-chips" id="rs-sched-recent-cwds" hidden {}
                        div class="rs-sched-field" {
                            label class="rs-sched-field-lbl" for="rs-sched-prompt" { "Prompt" }
                            textarea id="rs-sched-prompt" name="prompt" rows="3" placeholder="Check git status, run tests, and notify me if anything fails…" required style="margin:0;" {}
                        }
                        div style="display:flex;align-items:center;justify-content:space-between;gap:0.6rem;flex-wrap:wrap;padding-top:0.15rem;" {
                            label style="display:flex;align-items:center;gap:0.45rem;margin:0;font-size:0.82rem;color:var(--rs-muted);cursor:pointer;" {
                                input type="checkbox" id="rs-sched-reuse" name="reuse_session" value="true" style="margin:0;";
                                span { "Reuse previous session" }
                            }
                            div style="display:flex;gap:0.45rem;" {
                                button type="button" class="outline secondary rs-sm-btn" id="rs-sched-reset-btn" { "Clear" }
                                button type="submit" class="rs-sm-btn rs-sched-save-btn" id="rs-sched-save-btn" { "Save Schedule" }
                            }
                        }
                        div id="rs-sched-error" style="color:#f87171;font-size:0.8rem;" hidden {}
                    }
                }
            }
        }
    }
}

/// Renders the Scheduled Tasks list partial with declarative HTMX actions.
#[must_use]
pub fn render_schedules_list(items: &[ScheduledTask], base_prefix: &str) -> Markup {
    html! {
        (render_schedule_error(None))
        @if items.is_empty() {
            div class="rs-sched-empty rs-muted" {
                "No scheduled tasks yet — configure one below, or ask any agent to schedule a task for you."
            }
        } @else {
            @for task in items {
                (render_schedule_card(task, base_prefix))
            }
        }
    }
}

/// Renders an HTMX OOB error banner for `#rs-sched-error`.
#[must_use]
pub fn render_schedule_error(error_msg: Option<&str>) -> Markup {
    html! {
        div id="rs-sched-error"
            hx-swap-oob="outerHTML"
            style="color:#f87171;font-size:0.8rem;"
            hidden[error_msg.is_none()] {
            @if let Some(msg) = error_msg {
                (msg)
            }
        }
    }
}

fn render_schedule_card(task: &ScheduledTask, base_prefix: &str) -> Markup {
    let id_q = encode_query_component(&task.id);
    let toggle_url = format!("{base_prefix}/partials/schedules/{id_q}/toggle");
    let run_url = format!("{base_prefix}/partials/schedules/{id_q}/run");
    let del_url = format!("{base_prefix}/partials/schedules/{id_q}");
    let edit_json = serde_json::to_string(task).unwrap_or_default();
    let human_schedule = describe_cron_human(&task.cron_expr);
    let status_color = match task.last_status.as_deref() {
        Some("ok") => "#4ade80",
        Some("error") => "#f87171",
        Some("running") => "var(--rs-accent)",
        _ => "var(--rs-muted)",
    };
    let next_label = if task.enabled {
        format_local_short_datetime(task.next_run_at)
    } else {
        "Paused".to_owned()
    };
    let last_label = format_local_short_datetime(task.last_run_at);
    let agent_label = task.agent_id.as_deref().unwrap_or("default");

    html! {
        div style="border:1px solid var(--rs-border);border-radius:10px;padding:0.65rem 0.75rem;display:flex;flex-direction:column;gap:0.4rem;background:var(--rs-bg);" {
            div style="display:flex;align-items:center;justify-content:space-between;gap:0.5rem;flex-wrap:wrap;" {
                div style="display:flex;align-items:center;gap:0.45rem;min-width:0;flex-wrap:wrap;" {
                    input type="checkbox"
                        class="rs-sched-toggle"
                        checked[task.enabled]
                        style="margin:0;"
                        title="Enable / pause schedule"
                        hx-post=(toggle_url)
                        hx-target="#rs-schedules-list"
                        hx-swap="innerHTML";
                    strong style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap;" {
                        (task.name)
                    }
                    @if let Some(human) = human_schedule.as_deref() {
                        span style="font-size:0.78rem;color:var(--rs-accent);font-weight:500;" {
                            (human)
                        }
                    }
                    span class="rs-branch-pill rs-mono" { (task.cron_expr) }
                    @if let Some(status) = task.last_status.as_deref() {
                        span class="rs-mono" style=(format!("font-size:0.72rem;color:{status_color};")) {
                            (status)
                        }
                    }
                }
                div style="display:flex;gap:0.3rem;flex-shrink:0;" {
                    button type="button"
                        class="outline secondary rs-sm-btn rs-sched-run"
                        hx-post=(run_url)
                        hx-target="#rs-schedules-list"
                        hx-swap="innerHTML" {
                        "Run now"
                    }
                    @if let Some(sid) = task.last_session_id.as_deref() {
                        button type="button"
                            class="outline secondary rs-sm-btn rs-sched-open"
                            data-open-session=(sid)
                            data-open-cwd=(task.cwd)
                            data-open-title=(task.name) {
                            "Open run"
                        }
                    }
                    button type="button"
                        class="outline secondary rs-sm-btn rs-sched-edit"
                        data-edit-schedule=(edit_json) {
                        "Edit"
                    }
                    button type="button"
                        class="outline secondary rs-sm-btn rs-sched-del"
                        style="color:#f87171;"
                        hx-delete=(del_url)
                        hx-target="#rs-schedules-list"
                        hx-swap="innerHTML" {
                        "Delete"
                    }
                }
            }
            div class="rs-muted" style="font-size:0.8rem;white-space:pre-wrap;" {
                (truncate_chars(&task.prompt, 200))
            }
            div class="rs-muted rs-mono" style="font-size:0.74rem;display:flex;gap:0.75rem;flex-wrap:wrap;" {
                span { "Next: " (next_label) }
                span { "Last: " (last_label) }
                span { (agent_label) " · " (task.cwd) }
            }
            @if let Some(err) = task.last_error.as_deref().filter(|s| !s.is_empty()) {
                div style="color:#f87171;font-size:0.76rem;" { "Error: " (err) }
            } @else if let Some(prev) = task.last_preview.as_deref().filter(|s| !s.is_empty()) {
                div class="rs-muted" style="font-size:0.76rem;" {
                    "Last reply: " (truncate_chars(prev, 140))
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describes_common_cron_expressions_in_plain_english() {
        assert_eq!(
            describe_cron_human("*/30 * * * *").as_deref(),
            Some("Every 30 minutes")
        );
        assert_eq!(
            describe_cron_human("0 * * * *").as_deref(),
            Some("Every hour")
        );
        assert_eq!(
            describe_cron_human("0 8 * * *").as_deref(),
            Some("Every day at 8:00 AM")
        );
        assert_eq!(
            describe_cron_human("0 8 * * 1-5").as_deref(),
            Some("Weekdays at 8:00 AM")
        );
        assert_eq!(
            describe_cron_human("30 18 15 * *").as_deref(),
            Some("Monthly on the 15th at 6:30 PM")
        );
    }

    #[test]
    fn schedules_partial_emits_declarative_htmx_actions_and_human_summary() {
        let task = ScheduledTask {
            id: "sched-1".to_owned(),
            name: "Morning CI".to_owned(),
            prompt: "Check CI status".to_owned(),
            cron_expr: "0 8 * * 1-5".to_owned(),
            agent_id: Some("agy".to_owned()),
            cwd: "/repos/redstart".to_owned(),
            reuse_session: false,
            enabled: true,
            last_run_at: None,
            next_run_at: Some(1_700_000_000),
            last_status: Some("ok".to_owned()),
            last_session_id: Some("sess-1".to_owned()),
            last_preview: Some("All green".to_owned()),
            last_error: None,
            created_at: 1_700_000_000,
            updated_at: 1_700_000_000,
        };
        let rendered = render_schedules_list(&[task], "").into_string();
        assert!(rendered.contains("Weekdays at 8:00 AM"));
        assert!(rendered.contains(r#"hx-post="/partials/schedules/sched-1/toggle""#));
        assert!(rendered.contains(r#"hx-post="/partials/schedules/sched-1/run""#));
        assert!(rendered.contains(r#"hx-delete="/partials/schedules/sched-1""#));
        assert!(rendered.contains(r#"data-open-session="sess-1""#));
    }
}
