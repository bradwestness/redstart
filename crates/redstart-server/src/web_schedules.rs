use chrono::{Local, TimeZone};
use maud::{Markup, html};

use crate::db::ScheduledTask;
use crate::web_partials::encode_query_component;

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

/// Renders the Scheduled Tasks list partial with declarative HTMX actions.
#[must_use]
pub fn render_schedules_list(items: &[ScheduledTask], base_prefix: &str) -> Markup {
    html! {
        (render_schedule_error(None))
        @if items.is_empty() {
            div class="rs-muted" {
                "No scheduled tasks yet. Create one below or ask an agent to schedule a task for you."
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
            div style="display:flex;align-items:center;justify-content:space-between;gap:0.5rem;" {
                div style="display:flex;align-items:center;gap:0.45rem;min-width:0;" {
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
    fn schedules_partial_emits_declarative_htmx_actions() {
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
        assert!(rendered.contains(r#"hx-post="/partials/schedules/sched-1/toggle""#));
        assert!(rendered.contains(r#"hx-post="/partials/schedules/sched-1/run""#));
        assert!(rendered.contains(r#"hx-delete="/partials/schedules/sched-1""#));
        assert!(rendered.contains(r#"data-open-session="sess-1""#));
    }
}
