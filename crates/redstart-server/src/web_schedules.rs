use maud::{Markup, html};

use crate::db::ScheduledTask;
use crate::web::{ICON_X, lucide};
use crate::web_partials::encode_query_component;
pub use crate::web_schedules_cron::describe_cron_human;
use crate::web_schedules_cron::{
    DAY_SHORT, format_local_short_datetime, strip_markdown_preview, truncate_chars,
};

const ICON_PLUS: &str = r#"<path d="M5 12h14"/><path d="M12 5v14"/>"#;
const ICON_ARROW_LEFT: &str = r#"<path d="m12 19-7-7 7-7"/><path d="M19 12H5"/>"#;
const ICON_PLAY: &str = r#"<polygon points="6 3 20 12 6 21 6 3"/>"#;
const ICON_EDIT: &str = r#"<path d="M12 20h9"/><path d="M16.376 3.622a1 1 0 0 1 3.002 3.002L7.368 18.635a2 2 0 0 1-.855.506l-2.872.838a.5.5 0 0 1-.62-.62l.838-2.872a2 2 0 0 1 .506-.854z"/>"#;
const ICON_TRASH: &str = r#"<path d="M3 6h18"/><path d="M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6"/><path d="M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2"/>"#;
const ICON_EXT: &str = r#"<path d="M15 3h6v6"/><path d="M10 14 21 3"/><path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"/>"#;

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

/// Renders the list-first Scheduled Tasks modal dialog with a 3-step Create/Edit wizard.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn render_schedules_dialog(schedules_post_url: &str) -> Markup {
    html! {
        dialog id="rs-schedules-dialog" class="rs-viewer-dialog" {
            article class="rs-viewer-article rs-sched-article" style="max-width:740px;" {
                header class="rs-viewer-hdr" {
                    div style="display:flex;align-items:center;gap:0.55rem;min-width:0;flex:1;" {
                        button type="button" class="rs-icon-btn" id="rs-sched-back-list-btn" title="Back to scheduled tasks" aria-label="Back to scheduled tasks" hidden {
                            (lucide(ICON_ARROW_LEFT, 15))
                        }
                        div class="rs-viewer-title-wrap" {
                            strong id="rs-sched-dialog-title" { "Scheduled Tasks" }
                            div class="rs-muted" id="rs-sched-dialog-subtitle" style="font-size:0.75rem;" {
                                "Automated prompts that run on redstart-server and notify your devices"
                            }
                        }
                    }
                    div class="rs-viewer-actions" {
                        button type="button" class="rs-sm-btn rs-btn-accent" id="rs-sched-new-btn" {
                            (lucide(ICON_PLUS, 13))
                            span { "New Task" }
                        }
                        button type="button" class="rs-icon-btn" id="rs-schedules-close" aria-label="Close" title="Close" {
                            (lucide(ICON_X, 15))
                        }
                    }
                }
                div class="rs-viewer-body rs-sched-body" {
                    div id="rs-sched-error" class="rs-sched-error" role="alert" hidden {}
                    div id="rs-sched-list-view" {
                        div class="rs-scope-bar" id="rs-sched-scope-bar" role="tablist" aria-label="Schedule scope" {
                            button type="button" class="rs-scope-tab active" role="tab" data-sched-scope="local" aria-selected="true" { "This host" }
                            button type="button" class="rs-scope-tab" role="tab" data-sched-scope="all" hx-sync="#rs-schedules-all-hosts:abort" aria-selected="false" { "All hosts" }
                        }
                        div id="rs-schedules-list" class="rs-sched-list" {
                            div class="rs-muted" style="padding:1rem;" { "Loading schedules…" }
                        }
                        div id="rs-schedules-all-hosts" class="rs-multi-host-body" hx-sync="this:queue all" hidden {
                            div class="rs-muted" style="padding:1rem;" { "Loading schedules across hosts…" }
                        }
                    }
                    form id="rs-schedule-form"
                        class="rs-sched-wizard"
                        hx-post=(schedules_post_url)
                        hx-target="#rs-schedules-list"
                        hx-swap="innerHTML"
                        hx-sync="this:drop"
                        novalidate
                        hidden {
                        input type="hidden" id="rs-sched-id" name="id" value="";
                        input type="hidden" id="rs-sched-cron" name="cron_expr" value="0 8 * * 1-5";
                        span id="rs-sched-form-title" hidden { "New Scheduled Task" }

                        div class="rs-underline-tabs rs-sched-stepper" id="rs-sched-stepper" role="tablist" aria-label="Schedule setup steps" {
                            button type="button" class="rs-underline-tab active" role="tab" data-sched-step="1" aria-selected="true" {
                                span class="rs-step-num" { "1" }
                                span { "Task & Prompt" }
                            }
                            button type="button" class="rs-underline-tab" role="tab" data-sched-step="2" aria-selected="false" {
                                span class="rs-step-num" { "2" }
                                span { "Schedule" }
                            }
                            button type="button" class="rs-underline-tab" role="tab" data-sched-step="3" aria-selected="false" {
                                span class="rs-step-num" { "3" }
                                span { "Target & Review" }
                            }
                        }

                        div class="rs-sched-wizard-body" {
                            div class="rs-sched-step-pane" id="rs-sched-step-1" data-sched-step-pane="1" {
                                div class="rs-sched-field" {
                                    label class="rs-sched-field-lbl" for="rs-sched-name" { "Task name" }
                                    input type="text" id="rs-sched-name" name="name" placeholder="e.g. Morning CI check" required style="margin:0;";
                                }
                                div class="rs-sched-field" {
                                    label class="rs-sched-field-lbl" for="rs-sched-prompt" { "Prompt" }
                                    textarea id="rs-sched-prompt" name="prompt" rows="5" placeholder="Check git status, run tests, and notify me if anything fails…" required style="margin:0;" {}
                                }
                            }

                            div class="rs-sched-step-pane" id="rs-sched-step-2" data-sched-step-pane="2" hidden {
                                (render_schedule_builder())
                            }

                            div class="rs-sched-step-pane" id="rs-sched-step-3" data-sched-step-pane="3" hidden {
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
                                label class="rs-sched-check-row" {
                                    input type="checkbox" id="rs-sched-reuse" name="reuse_session" value="true" style="margin:0;";
                                    span { "Reuse previous session instead of starting fresh each run" }
                                }
                                div class="rs-sched-review" id="rs-sched-review" {
                                    div class="rs-sched-field-lbl" { "Review" }
                                    div class="rs-sched-review-grid" {
                                        span class="rs-muted" { "Task" }
                                        strong id="rs-sched-review-name" { "—" }
                                        span class="rs-muted" { "Schedule" }
                                        span id="rs-sched-review-when" { "Weekdays at 8:00 AM" }
                                        span class="rs-muted" { "Target" }
                                        span class="rs-mono" id="rs-sched-review-target" { "—" }
                                    }
                                }
                            }
                        }

                        div class="rs-sched-wizard-footer" {
                            button type="button" class="rs-sm-btn" id="rs-sched-prev-btn" hidden { "Back" }
                            button type="button" class="rs-sm-btn" id="rs-sched-reset-btn" { "Cancel" }
                            div style="margin-left:auto;display:flex;gap:0.45rem;" {
                                button type="button" class="rs-sm-btn rs-btn-accent" id="rs-sched-next-btn" { "Next" }
                                button type="submit" class="rs-sm-btn rs-btn-accent rs-sched-save-btn" id="rs-sched-save-btn" hidden { "Save Schedule" }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn render_schedule_builder() -> Markup {
    html! {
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
    }
}

/// Renders the Scheduled Tasks list partial with declarative HTMX actions.
#[must_use]
pub fn render_schedules_list(items: &[ScheduledTask], base_prefix: &str) -> Markup {
    html! {
        (render_schedule_error(None))
        @if items.is_empty() {
            div class="rs-sched-empty" {
                div class="rs-muted" {
                    "No scheduled tasks configured yet — create one or ask any agent to schedule a task for you."
                }
                button type="button" class="rs-sm-btn rs-btn-accent" data-sched-start-new="1" {
                    (lucide(ICON_PLUS, 13))
                    span { "Create your first task" }
                }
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
            class="rs-sched-error"
            role="alert"
            hx-swap-oob="outerHTML"
            hidden[error_msg.is_none()] {
            @if let Some(msg) = error_msg {
                (msg)
            }
        }
    }
}

fn render_schedule_actions(task: &ScheduledTask, run_url: &str, del_url: &str) -> Markup {
    let edit_json = serde_json::to_string(task).unwrap_or_default();
    html! {
        div class="rs-sched-row-actions" {
            button type="button"
                class="rs-sm-btn rs-sched-run"
                title="Run now"
                hx-post=(run_url)
                hx-target="#rs-schedules-list"
                hx-swap="innerHTML" {
                (lucide(ICON_PLAY, 12))
                span { "Run" }
            }
            @if let Some(sid) = task.last_session_id.as_deref() {
                button type="button"
                    class="rs-sm-btn rs-sched-open"
                    title="Open last run"
                    data-open-session=(sid)
                    data-open-cwd=(task.cwd)
                    data-open-title=(task.name) {
                    (lucide(ICON_EXT, 12))
                    span { "Open" }
                }
            }
            button type="button"
                class="rs-icon-btn rs-sched-edit"
                title="Edit task"
                aria-label="Edit task"
                data-edit-schedule=(edit_json) {
                (lucide(ICON_EDIT, 14))
            }
            button type="button"
                class="rs-icon-btn rs-btn-danger rs-sched-del"
                title="Delete task"
                aria-label="Delete task"
                hx-delete=(del_url)
                hx-target="#rs-schedules-list"
                hx-swap="innerHTML" {
                (lucide(ICON_TRASH, 14))
            }
        }
    }
}

fn render_schedule_card(task: &ScheduledTask, base_prefix: &str) -> Markup {
    let id_q = encode_query_component(&task.id);
    let toggle_url = format!("{base_prefix}/partials/schedules/{id_q}/toggle");
    let run_url = format!("{base_prefix}/partials/schedules/{id_q}/run");
    let del_url = format!("{base_prefix}/partials/schedules/{id_q}");
    let human_schedule = describe_cron_human(&task.cron_expr);
    let status_color = match task.last_status.as_deref() {
        Some("ok") => "var(--rs-ok-text)",
        Some("error") => "var(--rs-err-text)",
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
        div class="rs-sched-row" {
            div class="rs-sched-row-top" {
                div class="rs-sched-row-title" {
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
                        span class="rs-sched-when" title=(format!("Cron: {}", task.cron_expr)) { (human) }
                    } @else {
                        span class="rs-mono rs-muted" style="font-size:0.72rem;" { (task.cron_expr) }
                    }
                    @if let Some(status) = task.last_status.as_deref() {
                        span class="rs-mono" style=(format!("font-size:0.72rem;color:{status_color};")) {
                            (status)
                        }
                    }
                }
                (render_schedule_actions(task, &run_url, &del_url))
            }
            div class="rs-muted" style="font-size:0.79rem;" {
                (truncate_chars(&strip_markdown_preview(&task.prompt), 180))
            }
            div class="rs-muted rs-mono" style="font-size:0.72rem;display:flex;gap:0.75rem;flex-wrap:wrap;" {
                span { "Next: " (next_label) }
                span { "Last: " (last_label) }
                span { (agent_label) " · " (task.cwd) }
            }
            @if let Some(err) = task.last_error.as_deref().filter(|s| !s.is_empty()) {
                div style="color:var(--rs-err-text);font-size:0.75rem;" { "Error: " (err) }
            } @else if let Some(prev) = task.last_preview.as_deref().filter(|s| !s.is_empty()) {
                div class="rs-muted" style="font-size:0.75rem;" {
                    "Last reply: " (truncate_chars(&strip_markdown_preview(prev), 130))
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
        assert!(rendered.contains(r#"title="Cron: 0 8 * * 1-5""#));
    }

    #[test]
    fn strip_markdown_preview_cleans_headings_bold_code_and_tables() {
        let raw = "# Weekly Digest\n\n| Repo | Status |\n|---|---|\n| **redstart** | `ok` |\n";
        assert_eq!(
            strip_markdown_preview(raw),
            "Weekly Digest · Repo Status · redstart ok"
        );
    }
}
