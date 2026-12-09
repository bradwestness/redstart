//! Maud HTMX partial rendering helpers for `parked_wait` Needs Attention Inbox cards.

use maud::{Markup, html};

use crate::attention::AttentionItem;
use crate::attention_waits::AttentionParkedWaitData;
use crate::web::lucide;
use crate::web_partials::encode_query_component;

const ICON_MESSAGE_SQUARE: &str =
    r#"<path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"/>"#;
const ICON_MOON: &str = r#"<path d="M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9Z"/>"#;
const ICON_RADIO: &str = r#"<path d="M4.9 19.1C1 15.2 1 8.8 4.9 4.9"/><path d="M7.8 16.2c-2.3-2.3-2.3-6.1 0-8.5"/><circle cx="12" cy="12" r="2"/><path d="M16.2 7.8c2.3 2.3 2.3 6.1 0 8.5"/><path d="M19.1 4.9C23 8.8 23 15.1 19.1 19"/>"#;
const ICON_GIT_BRANCH: &str = r#"<line x1="6" x2="6" y1="3" y2="15"/><circle cx="18" cy="6" r="3"/><circle cx="6" cy="18" r="3"/><path d="M18 9a9 9 0 0 1-9 9"/>"#;
const ICON_PLAY: &str = r#"<polygon points="6 3 20 12 6 21 6 3"/>"#;
const ICON_CHECK: &str = r#"<path d="M20 6 9 17l-5-5"/>"#;
const ICON_X: &str = r#"<path d="M18 6 6 18"/><path d="m6 6 12 12"/>"#;

/// Returns the human-readable badge label for a `parked_wait` attention item.
#[must_use]
pub(crate) fn parked_wait_kind_label(item: &AttentionItem) -> &'static str {
    match item
        .parked_wait
        .as_ref()
        .map_or_default(|w| w.wait_kind.as_str())
    {
        "human" => "Waiting for you",
        "timer" => "Sleeping",
        "event" => "Waiting for event",
        "children" => "Waiting on sub-agents",
        _ => "Parked run",
    }
}

/// Returns the Lucide SVG icon for a `parked_wait` attention item.
#[must_use]
pub(crate) fn render_parked_wait_icon(item: &AttentionItem, size: u8) -> Markup {
    match item
        .parked_wait
        .as_ref()
        .map_or_default(|w| w.wait_kind.as_str())
    {
        "human" => lucide(ICON_MESSAGE_SQUARE, size),
        "timer" => lucide(ICON_MOON, size),
        "children" => lucide(ICON_GIT_BRANCH, size),
        _ => lucide(ICON_RADIO, size),
    }
}

/// Renders compact metadata pills (topic, countdown, hibernated badge) inside a `parked_wait` card.
#[must_use]
pub(crate) fn render_parked_wait_meta(wait: &AttentionParkedWaitData, now_ms: i64) -> Markup {
    let countdown = wait
        .wake_at_ms
        .map(|target| format_wake_countdown(target, now_ms));
    let has_meta = wait.topic.is_some() || countdown.is_some() || wait.hibernated;
    if !has_meta {
        return html! {};
    }
    html! {
        div class="rs-attention-run-meta" {
            @if let Some(ref topic) = wait.topic {
                span class="rs-attention-sched-pill rs-mono" { (topic) }
            }
            @if let Some(ref cd) = countdown {
                span class="rs-attention-sched-pill rs-mono" { (cd) }
            }
            @if wait.hibernated {
                span class="rs-attention-agent-pill rs-mono" { "hibernated" }
            }
        }
    }
}

/// Renders inline HTMX actions for a `parked_wait` item (Approve/Decline/Choice/Text or Wake/Cancel).
#[must_use]
pub(crate) fn render_parked_wait_actions(
    item: &AttentionItem,
    base_prefix: &str,
    active_session: &str,
    compact: bool,
) -> Markup {
    let Some(ref wait) = item.parked_wait else {
        return html! {};
    };
    let encoded_id = encode_query_component(&wait.wait_id);
    let respond_url = format!("{base_prefix}/partials/attention/wait/{encoded_id}/respond");
    let wake_url = format!("{base_prefix}/partials/attention/wait/{encoded_id}/wake");
    let cancel_url = format!("{base_prefix}/partials/attention/wait/{encoded_id}/cancel");

    if wait.wait_kind == "human" {
        let mode = wait.input_kind.as_deref().unwrap_or("confirm");
        return html! {
            @if mode == "choice" && !wait.options.is_empty() {
                @for opt in wait.options.iter().take(if compact { 2 } else { 4 }) {
                    form hx-post=(respond_url) hx-target="#rs-attention-host" hx-swap="innerHTML" hx-sync="#rs-attention-host:queue all" data-attention-form="1" style="margin:0;" {
                        input type="hidden" name="selected_option" value=(opt);
                        input type="hidden" name="approved" value="true";
                        input type="hidden" name="active_session" value=(active_session);
                        button type="submit" class="rs-sm-btn rs-attention-approve-btn" hx-disabled-elt="this" {
                            (opt)
                        }
                    }
                }
            } @else if mode == "text" && !compact {
                form hx-post=(respond_url) hx-target="#rs-attention-host" hx-swap="innerHTML" hx-sync="#rs-attention-host:queue all" data-attention-form="1" style="margin:0;display:flex;gap:0.35rem;flex:1 1 100%;" {
                    input type="hidden" name="approved" value="true";
                    input type="hidden" name="active_session" value=(active_session);
                    input type="text" name="text" placeholder="Type reply…" required style="margin:0;padding:0.2rem 0.45rem;height:auto;font-size:0.78rem;flex:1;" {}
                    button type="submit" class="rs-sm-btn rs-attention-approve-btn" hx-disabled-elt="this" {
                        "Send"
                    }
                }
            } @else {
                form hx-post=(respond_url) hx-target="#rs-attention-host" hx-swap="innerHTML" hx-sync="#rs-attention-host:queue all" data-attention-form="1" style="margin:0;" {
                    input type="hidden" name="approved" value="true";
                    input type="hidden" name="active_session" value=(active_session);
                    button type="submit" class="rs-sm-btn rs-attention-approve-btn" hx-disabled-elt="this" {
                        "Approve"
                    }
                }
                form hx-post=(respond_url) hx-target="#rs-attention-host" hx-swap="innerHTML" hx-sync="#rs-attention-host:queue all" data-attention-form="1" style="margin:0;" {
                    input type="hidden" name="approved" value="false";
                    input type="hidden" name="active_session" value=(active_session);
                    button type="submit" class="rs-sm-btn rs-attention-deny-btn" hx-disabled-elt="this" {
                        "Decline"
                    }
                }
            }
            @if !compact {
                form hx-post=(cancel_url) hx-target="#rs-attention-host" hx-swap="innerHTML" hx-sync="#rs-attention-host:queue all" data-attention-form="1" style="margin:0;" {
                    input type="hidden" name="active_session" value=(active_session);
                    button type="submit" class="rs-sm-btn rs-attention-deny-btn" hx-disabled-elt="this" {
                        "Cancel"
                    }
                }
            }
        };
    }

    html! {
        form hx-post=(wake_url) hx-target="#rs-attention-host" hx-swap="innerHTML" hx-sync="#rs-attention-host:queue all" data-attention-form="1" style="margin:0;" {
            input type="hidden" name="active_session" value=(active_session);
            button type="submit" class="rs-sm-btn rs-attention-approve-btn" hx-disabled-elt="this" {
                (lucide(ICON_PLAY, 12))
                span { "Wake now" }
            }
        }
        @if !compact {
            form hx-post=(cancel_url) hx-target="#rs-attention-host" hx-swap="innerHTML" hx-sync="#rs-attention-host:queue all" data-attention-form="1" style="margin:0;" {
                input type="hidden" name="active_session" value=(active_session);
                button type="submit" class="rs-sm-btn rs-attention-deny-btn" hx-disabled-elt="this" {
                    "Cancel"
                }
            }
        }
    }
}

/// Renders inline HTMX actions for a `parked_wait` item in the All Hosts (Fleet) Inbox.
#[must_use]
pub(crate) fn render_fleet_parked_wait_actions(
    host_id: &str,
    wait: &AttentionParkedWaitData,
    base_prefix: &str,
) -> Markup {
    let wait_post = format!("{base_prefix}/partials/fleet/inbox/wait");
    if wait.wait_kind == "human" {
        let mode = wait.input_kind.as_deref().unwrap_or("confirm");
        return html! {
            @if mode == "choice" && !wait.options.is_empty() {
                @for opt in wait.options.iter().take(4) {
                    form hx-post=(wait_post) hx-target="#rs-attention-all-hosts-body" hx-swap="innerHTML" {
                        input type="hidden" name="host_id" value=(host_id);
                        input type="hidden" name="wait_id" value=(wait.wait_id);
                        input type="hidden" name="action" value="respond";
                        input type="hidden" name="approved" value="true";
                        input type="hidden" name="selected_option" value=(opt);
                        button type="submit" class="rs-mini-btn" {
                            (lucide(ICON_CHECK, 12)) " " (opt)
                        }
                    }
                }
            } @else if mode == "text" {
                form hx-post=(wait_post) hx-target="#rs-attention-all-hosts-body" hx-swap="innerHTML" style="display:flex;gap:0.35rem;flex:1 1 100%;" {
                    input type="hidden" name="host_id" value=(host_id);
                    input type="hidden" name="wait_id" value=(wait.wait_id);
                    input type="hidden" name="action" value="respond";
                    input type="hidden" name="approved" value="true";
                    input type="text" name="text" placeholder="Type reply…" required style="margin:0;padding:0.2rem 0.45rem;height:auto;font-size:0.78rem;flex:1;" {}
                    button type="submit" class="rs-mini-btn" {
                        (lucide(ICON_CHECK, 12)) " Send"
                    }
                }
            } @else {
                form hx-post=(wait_post) hx-target="#rs-attention-all-hosts-body" hx-swap="innerHTML" {
                    input type="hidden" name="host_id" value=(host_id);
                    input type="hidden" name="wait_id" value=(wait.wait_id);
                    input type="hidden" name="action" value="respond";
                    input type="hidden" name="approved" value="true";
                    button type="submit" class="rs-mini-btn" {
                        (lucide(ICON_CHECK, 12)) " Approve"
                    }
                }
                form hx-post=(wait_post) hx-target="#rs-attention-all-hosts-body" hx-swap="innerHTML" {
                    input type="hidden" name="host_id" value=(host_id);
                    input type="hidden" name="wait_id" value=(wait.wait_id);
                    input type="hidden" name="action" value="respond";
                    input type="hidden" name="approved" value="false";
                    button type="submit" class="outline secondary rs-mini-btn" {
                        (lucide(ICON_X, 12)) " Decline"
                    }
                }
            }
            form hx-post=(wait_post) hx-target="#rs-attention-all-hosts-body" hx-swap="innerHTML" {
                input type="hidden" name="host_id" value=(host_id);
                input type="hidden" name="wait_id" value=(wait.wait_id);
                input type="hidden" name="action" value="cancel";
                button type="submit" class="outline secondary rs-mini-btn" {
                    (lucide(ICON_X, 12)) " Cancel"
                }
            }
        };
    }

    html! {
        form hx-post=(wait_post) hx-target="#rs-attention-all-hosts-body" hx-swap="innerHTML" {
            input type="hidden" name="host_id" value=(host_id);
            input type="hidden" name="wait_id" value=(wait.wait_id);
            input type="hidden" name="action" value="wake";
            button type="submit" class="rs-mini-btn" {
                (lucide(ICON_PLAY, 12)) " Wake now"
            }
        }
        form hx-post=(wait_post) hx-target="#rs-attention-all-hosts-body" hx-swap="innerHTML" {
            input type="hidden" name="host_id" value=(host_id);
            input type="hidden" name="wait_id" value=(wait.wait_id);
            input type="hidden" name="action" value="cancel";
            button type="submit" class="outline secondary rs-mini-btn" {
                (lucide(ICON_X, 12)) " Cancel"
            }
        }
    }
}

fn format_wake_countdown(target_ms: i64, now_ms: i64) -> String {
    let rem_secs = target_ms.saturating_sub(now_ms) / 1000;
    if rem_secs <= 0 {
        "waking soon".to_owned()
    } else if rem_secs < 60 {
        format!("wakes in {rem_secs}s")
    } else if rem_secs < 3600 {
        format!("wakes in {}m", rem_secs / 60)
    } else if rem_secs < 86_400 {
        format!("wakes in {}h", rem_secs / 3600)
    } else {
        format!("wakes in {}d", rem_secs / 86_400)
    }
}
