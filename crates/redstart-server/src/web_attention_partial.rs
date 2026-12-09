use maud::{Markup, html};

use crate::attention::{AttentionInboxResponse, AttentionItem, AttentionPermissionOption};
use crate::db_attention::now_epoch_millis;
use crate::web::lucide;
use crate::web_attention_waits::{
    parked_wait_kind_label, render_parked_wait_actions, render_parked_wait_icon,
    render_parked_wait_meta,
};
use crate::web_partials::encode_query_component;

pub(crate) const ICON_BELL: &str = r#"<path d="M6 8a6 6 0 0 1 12 0c0 7 3 9 3 9H3s3-2 3-9"/><path d="M10.3 21a1.94 1.94 0 0 0 3.4 0"/>"#;
const ICON_SHIELD_ALERT: &str = r#"<path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"/><path d="M12 8v4"/><path d="M12 16h.01"/>"#;
const ICON_HELP_CIRCLE: &str = r#"<circle cx="12" cy="12" r="10"/><path d="M9.09 9a3 3 0 0 1 5.83 1c0 2-3 3-3 3"/><path d="M12 17h.01"/>"#;
const ICON_CHECK_CIRCLE: &str =
    r#"<path d="M21.801 10A10 10 0 1 1 17 3.335"/><path d="m9 11 3 3L22 4"/>"#;
const ICON_ALERT_CIRCLE: &str = r#"<circle cx="12" cy="12" r="10"/><line x1="12" x2="12" y1="8" y2="12"/><line x1="12" x2="12.01" y1="16" y2="16"/>"#;
const ICON_CHECK: &str = r#"<path d="M20 6 9 17l-5-5"/>"#;
const ICON_ARROW_UP_RIGHT: &str = r#"<path d="M7 7h10v10"/><path d="M7 17 17 7"/>"#;
const ICON_CLOCK_SM: &str =
    r#"<circle cx="12" cy="12" r="10"/><polyline points="12 6 12 12 16 14"/>"#;
const ICON_ROTATE_CCW: &str =
    r#"<path d="M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8"/><path d="M3 3v5h5"/>"#;
const ICON_PLAY: &str = r#"<polygon points="6 3 20 12 6 21 6 3"/>"#;

/// Renders the attention strip (swapped into `#rs-attention-host`) plus HTMX OOB updates for
/// `#rs-inbox-badge` and `#rs-attention-popover-body`.
#[must_use]
pub fn render_attention_partial(
    inbox: &AttentionInboxResponse,
    base_prefix: &str,
    active_session: &str,
    feedback: Option<&str>,
) -> Markup {
    let blocking_count = inbox.counts.permissions
        + inbox.counts.elicitations
        + inbox.counts.interrupted_runs
        + inbox.counts.waiting_human;
    let total = inbox.counts.total;
    let badge_class = if blocking_count > 0 {
        "rs-inbox-badge is-blocking"
    } else if total > 0 {
        "rs-inbox-badge is-unread"
    } else {
        "rs-inbox-badge"
    };
    let badge_label = if total > 99 {
        "99+".to_owned()
    } else {
        total.to_string()
    };

    let strip_item = pick_strip_item(&inbox.items, active_session);
    let now_ms = now_epoch_millis();

    html! {
        // Out-of-band update for the top-bar Inbox badge.
        span id="rs-inbox-badge" class=(badge_class) hx-swap-oob="outerHTML" hidden[total == 0] {
            @if total > 0 { (badge_label) }
        }

        // Out-of-band update for the expandable Inbox popover content (preserves open/closed state).
        div id="rs-attention-popover-body" hx-swap-oob="innerHTML" {
            (render_popover_body(inbox, base_prefix, active_session, feedback, now_ms))
        }

        // Hidden summary anchor read by `attention.ts` to sync cross-agent tab/favicon status.
        div id="rs-attention-summary"
            data-total=(inbox.counts.total)
            data-permissions=(inbox.counts.permissions)
            data-elicitations=(inbox.counts.elicitations)
            data-interrupted=(inbox.counts.interrupted_runs)
            data-waiting-human=(inbox.counts.waiting_human)
            data-parked=(inbox.counts.parked_waits)
            data-unread=(inbox.counts.unread_turns)
            data-feedback=[feedback]
            hidden {}

        @if let Some(item) = strip_item {
            (render_attention_strip(item, total, base_prefix, active_session))
        }
    }
}

fn pick_strip_item<'a>(
    items: &'a [AttentionItem],
    active_session: &str,
) -> Option<&'a AttentionItem> {
    if items.is_empty() {
        return None;
    }
    if !active_session.is_empty()
        && let Some(other) = items.iter().find(|it| it.session_id != active_session)
    {
        return Some(other);
    }
    items.first()
}

fn render_attention_strip(
    item: &AttentionItem,
    total: usize,
    base_prefix: &str,
    active_session: &str,
) -> Markup {
    let severity_cls = if item.priority <= 2 {
        "rs-attention-strip is-blocking"
    } else if is_error_status(item.status.as_deref()) {
        "rs-attention-strip is-error"
    } else {
        "rs-attention-strip"
    };
    html! {
        div class=(severity_cls) role="region" aria-label="Needs attention" {
            button type="button" class="rs-attention-strip-main"
                data-attention-jump="1"
                data-agent-id=(item.agent_id)
                data-session-id=(item.session_id)
                data-cwd=(item.cwd.as_deref().unwrap_or(""))
                data-title=(item.session_title) {
                span class="rs-attention-icon" { (render_kind_icon(item, 15)) }
                span class="rs-attention-agent-pill rs-mono" { (item.agent_label) }
                strong class="rs-attention-strip-title" { (item.session_title) }
                span class="rs-attention-strip-summary" { (item.summary) }
            }
            div class="rs-attention-strip-actions" {
                (render_inline_quick_actions(item, base_prefix, active_session, true))
                @if total > 1 {
                    button type="button" class="rs-sm-btn rs-attention-all-btn" data-attention-toggle="1" {
                        "Inbox (" (total) ")"
                    }
                }
            }
        }
    }
}

fn render_popover_body(
    inbox: &AttentionInboxResponse,
    base_prefix: &str,
    active_session: &str,
    feedback: Option<&str>,
    now_ms: i64,
) -> Markup {
    let mark_all_url = format!("{base_prefix}/partials/attention/mark-all-read");
    html! {
        div class="rs-attention-pop-header" {
            div class="rs-attention-pop-title" {
                strong { "Needs Attention" }
                @if inbox.counts.total > 0 {
                    span class="rs-muted rs-mono" { "· " (inbox.counts.total) }
                }
            }
            @if inbox.counts.unread_turns > 0 {
                form hx-post=(mark_all_url) hx-target="#rs-attention-host" hx-swap="innerHTML" hx-sync="#rs-attention-host:queue all" data-attention-form="1" style="margin:0;" {
                    input type="hidden" name="active_session" value=(active_session);
                    button type="submit" class="rs-sm-btn rs-attention-ghost-btn" hx-disabled-elt="this" {
                        (lucide(ICON_CHECK, 13))
                        span { "Mark all read" }
                    }
                }
            }
        }
        @if let Some(msg) = feedback {
            div class="rs-attention-feedback" role="status" { (msg) }
        }
        @if inbox.items.is_empty() {
            div class="rs-attention-empty" {
                (lucide(ICON_CHECK_CIRCLE, 18))
                span { "All caught up — no agents need attention." }
            }
        } @else {
            div class="rs-attention-list" {
                @for item in &inbox.items {
                    (render_inbox_item(item, base_prefix, active_session, now_ms))
                }
            }
        }
    }
}

fn render_inbox_item(
    item: &AttentionItem,
    base_prefix: &str,
    active_session: &str,
    now_ms: i64,
) -> Markup {
    let card_cls = if item.priority <= 2 {
        "rs-attention-card is-blocking"
    } else if is_error_status(item.status.as_deref()) {
        "rs-attention-card is-error"
    } else {
        "rs-attention-card"
    };
    let kind_label = match item.kind.as_str() {
        "permission" => "Approval needed",
        "elicitation" => "Input needed",
        "interrupted_run" => "Interrupted run",
        "parked_wait" => parked_wait_kind_label(item),
        _ if is_error_status(item.status.as_deref()) => "Turn failed",
        _ => "Finished",
    };
    html! {
        article class=(card_cls) data-attention-kind=(item.kind) {
            div class="rs-attention-card-meta" {
                span class="rs-attention-kind-tag" {
                    (render_kind_icon(item, 13))
                    span { (kind_label) }
                }
                span class="rs-attention-agent-pill rs-mono" { (item.agent_label) }
                @if let Some(ref sched) = item.schedule_name {
                    span class="rs-attention-sched-pill" title="Scheduled task" {
                        (lucide(ICON_CLOCK_SM, 11))
                        span { (sched) }
                    }
                }
                span class="rs-attention-age rs-mono" { (format_relative_age(item.created_at_ms, now_ms)) }
            }
            button type="button" class="rs-attention-card-body"
                data-attention-jump="1"
                data-agent-id=(item.agent_id)
                data-session-id=(item.session_id)
                data-cwd=(item.cwd.as_deref().unwrap_or(""))
                data-title=(item.session_title) {
                div class="rs-attention-card-title" { (item.session_title) }
                div class="rs-attention-card-summary" { (item.summary) }
                @if let Some(ref run) = item.interrupted_run {
                    @if run.diff_summary.is_some() || run.worktree_path.is_some() {
                        div class="rs-attention-run-meta" {
                            @if let Some(ref diff) = run.diff_summary {
                                span class="rs-attention-sched-pill rs-mono" { (diff) }
                            }
                            @if run.worktree_path.is_some() {
                                span class="rs-attention-agent-pill rs-mono" { "worktree" }
                            }
                        }
                    }
                }
                @if let Some(ref wait) = item.parked_wait {
                    (render_parked_wait_meta(wait, now_ms))
                }
            }
            div class="rs-attention-card-actions" {
                (render_inline_quick_actions(item, base_prefix, active_session, false))
                button type="button" class="rs-sm-btn rs-attention-jump-btn"
                    data-attention-jump="1"
                    data-agent-id=(item.agent_id)
                    data-session-id=(item.session_id)
                    data-cwd=(item.cwd.as_deref().unwrap_or(""))
                    data-title=(item.session_title) {
                    span {
                        @if item.kind == "elicitation"
                            || item.permission.as_ref().is_some_and(|p| p.has_questions)
                        {
                            "Jump to answer"
                        } @else {
                            "Open"
                        }
                    }
                    (lucide(ICON_ARROW_UP_RIGHT, 13))
                }
            }
        }
    }
}

fn render_inline_quick_actions(
    item: &AttentionItem,
    base_prefix: &str,
    active_session: &str,
    compact: bool,
) -> Markup {
    match item.kind.as_str() {
        "permission" => render_permission_actions(item, base_prefix, active_session, compact),
        "elicitation" => render_elicitation_actions(item, base_prefix, active_session, compact),
        "interrupted_run" => {
            render_interrupted_run_actions(item, base_prefix, active_session, compact)
        }
        "parked_wait" => render_parked_wait_actions(item, base_prefix, active_session, compact),
        _ => render_unread_actions(item, base_prefix, active_session),
    }
}

fn render_permission_actions(
    item: &AttentionItem,
    base_prefix: &str,
    active_session: &str,
    compact: bool,
) -> Markup {
    let Some(ref perm) = item.permission else {
        return html! {};
    };
    let post_url = format!("{base_prefix}/partials/attention/permission");
    let max_opts = if compact { 2 } else { 3 };
    let primary_opts: Vec<&AttentionPermissionOption> = if perm.has_questions {
        Vec::new()
    } else {
        perm.options.iter().take(max_opts).collect()
    };
    let has_reject_opt = primary_opts.iter().any(|o| is_reject_option(&o.kind));

    html! {
        @for opt in &primary_opts {
            form hx-post=(post_url) hx-target="#rs-attention-host" hx-swap="innerHTML" hx-sync="#rs-attention-host:queue all" data-attention-form="1" style="margin:0;" {
                input type="hidden" name="agent_id" value=(item.agent_id);
                input type="hidden" name="session_id" value=(item.session_id);
                input type="hidden" name="request_id_json" value=(perm.request_id_json);
                input type="hidden" name="option_id" value=(opt.option_id);
                input type="hidden" name="active_session" value=(active_session);
                button type="submit"
                    class=(if is_reject_option(&opt.kind) { "rs-sm-btn rs-attention-deny-btn" } else { "rs-sm-btn rs-attention-approve-btn" })
                    hx-disabled-elt="this" {
                    (opt.name)
                }
            }
        }
        @if !has_reject_opt {
            form hx-post=(post_url) hx-target="#rs-attention-host" hx-swap="innerHTML" hx-sync="#rs-attention-host:queue all" data-attention-form="1" style="margin:0;" {
                input type="hidden" name="agent_id" value=(item.agent_id);
                input type="hidden" name="session_id" value=(item.session_id);
                input type="hidden" name="request_id_json" value=(perm.request_id_json);
                input type="hidden" name="cancelled" value="true";
                input type="hidden" name="active_session" value=(active_session);
                button type="submit" class="rs-sm-btn rs-attention-deny-btn" hx-disabled-elt="this" {
                    "Deny"
                }
            }
        }
    }
}

fn render_elicitation_actions(
    item: &AttentionItem,
    base_prefix: &str,
    active_session: &str,
    compact: bool,
) -> Markup {
    let Some(ref elic) = item.elicitation else {
        return html! {};
    };
    let post_url = format!("{base_prefix}/partials/attention/elicitation");
    let can_quick_accept = elic.mode != "form" || elic.required_fields_count == 0;
    html! {
        @if can_quick_accept && !compact {
            form hx-post=(post_url) hx-target="#rs-attention-host" hx-swap="innerHTML" hx-sync="#rs-attention-host:queue all" data-attention-form="1" style="margin:0;" {
                input type="hidden" name="agent_id" value=(item.agent_id);
                input type="hidden" name="session_id" value=(item.session_id);
                input type="hidden" name="request_id_json" value=(elic.request_id_json);
                input type="hidden" name="action" value="accept";
                input type="hidden" name="active_session" value=(active_session);
                button type="submit" class="rs-sm-btn rs-attention-approve-btn" hx-disabled-elt="this" {
                    "Confirm"
                }
            }
        }
        form hx-post=(post_url) hx-target="#rs-attention-host" hx-swap="innerHTML" hx-sync="#rs-attention-host:queue all" data-attention-form="1" style="margin:0;" {
            input type="hidden" name="agent_id" value=(item.agent_id);
            input type="hidden" name="session_id" value=(item.session_id);
            input type="hidden" name="request_id_json" value=(elic.request_id_json);
            input type="hidden" name="action" value="decline";
            input type="hidden" name="active_session" value=(active_session);
            button type="submit" class="rs-sm-btn rs-attention-deny-btn" hx-disabled-elt="this" {
                "Decline"
            }
        }
    }
}

fn render_interrupted_run_actions(
    item: &AttentionItem,
    base_prefix: &str,
    active_session: &str,
    compact: bool,
) -> Markup {
    let Some(ref run) = item.interrupted_run else {
        return html! {};
    };
    let encoded_id = encode_query_component(&run.run_id);
    let resume_url = format!("{base_prefix}/partials/attention/run/{encoded_id}/resume");
    let rewind_url = format!("{base_prefix}/partials/attention/run/{encoded_id}/rewind-retry");
    let cancel_url = format!("{base_prefix}/partials/attention/run/{encoded_id}/cancel");
    html! {
        form hx-post=(resume_url) hx-target="#rs-attention-host" hx-swap="innerHTML" hx-sync="#rs-attention-host:queue all" data-attention-form="1" style="margin:0;" {
            input type="hidden" name="active_session" value=(active_session);
            button type="submit" class="rs-sm-btn rs-attention-approve-btn" hx-disabled-elt="this" {
                (lucide(ICON_PLAY, 12))
                span { "Resume" }
            }
        }
        @if run.has_checkpoint {
            form hx-post=(rewind_url) hx-target="#rs-attention-host" hx-swap="innerHTML" hx-sync="#rs-attention-host:queue all" data-attention-form="1" style="margin:0;" {
                input type="hidden" name="active_session" value=(active_session);
                button type="submit" class="rs-sm-btn rs-attention-ghost-btn" hx-disabled-elt="this" {
                    (lucide(ICON_ROTATE_CCW, 12))
                    span {
                        @if compact { "Rewind" } @else { "Rewind & Retry" }
                    }
                }
            }
        }
        form hx-post=(cancel_url) hx-target="#rs-attention-host" hx-swap="innerHTML" hx-sync="#rs-attention-host:queue all" data-attention-form="1" style="margin:0;" {
            input type="hidden" name="active_session" value=(active_session);
            button type="submit" class=(if compact { "rs-sm-btn rs-attention-ghost-btn" } else { "rs-sm-btn rs-attention-deny-btn" }) hx-disabled-elt="this" {
                @if compact { "Dismiss" } @else { "Cancel" }
            }
        }
    }
}

fn render_unread_actions(item: &AttentionItem, base_prefix: &str, active_session: &str) -> Markup {
    let read_url = format!(
        "{base_prefix}/partials/attention/{}/read",
        encode_query_component(&item.session_id)
    );
    html! {
        form hx-post=(read_url) hx-target="#rs-attention-host" hx-swap="innerHTML" hx-sync="#rs-attention-host:queue all" data-attention-form="1" style="margin:0;" {
            input type="hidden" name="active_session" value=(active_session);
            button type="submit" class="rs-sm-btn rs-attention-ghost-btn" title="Mark read" aria-label="Mark read" hx-disabled-elt="this" {
                (lucide(ICON_CHECK, 13))
                span { "Dismiss" }
            }
        }
    }
}

fn render_kind_icon(item: &AttentionItem, size: u8) -> Markup {
    match item.kind.as_str() {
        "permission" => lucide(ICON_SHIELD_ALERT, size),
        "elicitation" => lucide(ICON_HELP_CIRCLE, size),
        "interrupted_run" => lucide(ICON_ROTATE_CCW, size),
        "parked_wait" => render_parked_wait_icon(item, size),
        _ if is_error_status(item.status.as_deref()) => lucide(ICON_ALERT_CIRCLE, size),
        _ => lucide(ICON_CHECK_CIRCLE, size),
    }
}

fn is_reject_option(kind: &str) -> bool {
    let k = kind.to_ascii_lowercase();
    k.contains("reject") || k.contains("deny") || k.contains("cancel")
}

fn is_error_status(status: Option<&str>) -> bool {
    status.is_some_and(|s| s.eq_ignore_ascii_case("error") || s.eq_ignore_ascii_case("failed"))
}

fn format_relative_age(created_at_ms: i64, now_ms: i64) -> String {
    let delta_secs = now_ms.saturating_sub(created_at_ms).max(0) / 1000;
    if delta_secs < 60 {
        "now".to_owned()
    } else if delta_secs < 3600 {
        format!("{}m", delta_secs / 60)
    } else if delta_secs < 86_400 {
        format!("{}h", delta_secs / 3600)
    } else {
        format!("{}d", delta_secs / 86_400)
    }
}
