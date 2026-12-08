use maud::{Markup, html};

use crate::fleet_aggregate::{
    FleetAttentionItem, FleetInboxResponse, FleetScheduleItem, FleetSchedulesResponse,
    FleetSearchResponse,
};
use crate::web::{ICON_REFRESH, lucide};
pub use crate::web_fleet_health_partial::render_fleet_health_partial;
use crate::web_partials::encode_query_component;

const ICON_BELL_LOCAL: &str = r#"<path d="M6 8a6 6 0 0 1 12 0c0 7 3 9 3 9H3s3-2 3-9"/><path d="M10.3 21a1.94 1.94 0 0 0 3.4 0"/>"#;
const ICON_PLAY_LOCAL: &str = r#"<polygon points="6 3 20 12 6 21 6 3"/>"#;
const ICON_SEARCH_LOCAL: &str = r#"<circle cx="11" cy="11" r="8"/><path d="m21 21-4.3-4.3"/>"#;

const ICON_GLOBE: &str = r#"<circle cx="12" cy="12" r="10"/><path d="M12 2a14.5 14.5 0 0 0 0 20 14.5 14.5 0 0 0 0-20"/><path d="M2 12h20"/>"#;
const ICON_ACTIVITY: &str = r#"<path d="M22 12h-2.48a2 2 0 0 0-1.93 1.46l-2.35 8.36a.25.25 0 0 1-.48 0L9.24 2.18a.25.25 0 0 0-.48 0l-2.35 8.36A2 2 0 0 1 4.49 12H2"/>"#;
const ICON_CLOCK: &str = r#"<circle cx="12" cy="12" r="10"/><polyline points="12 6 12 12 16 14"/>"#;
const ICON_EXTERNAL: &str = r#"<path d="M15 3h6v6"/><path d="M10 14 21 3"/><path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"/>"#;
const ICON_CHECK: &str = r#"<path d="M20 6 9 17l-5-5"/>"#;
const ICON_X: &str = r#"<path d="M18 6 6 18"/><path d="m6 6 12 12"/>"#;
const ICON_SYNC: &str = r#"<path d="m17 2 4 4-4 4"/><path d="M3 11v-1a4 4 0 0 1 4-4h14"/><path d="m7 22-4-4 4-4"/><path d="M21 13v1a4 4 0 0 1-4 4H3"/>"#;

/// Renders the topbar Fleet Command Center and MCP Hub buttons.
#[must_use]
pub(crate) fn render_fleet_topbar_button() -> Markup {
    html! {
        (crate::web_mcp_hub_partial::render_mcp_hub_topbar_button())
        button type="button" class="outline secondary rs-icon-btn"
            id="rs-fleet-btn"
            title="Multi-Host Fleet Command Center"
            aria-label="Multi-Host Fleet Command Center" {
            (lucide(ICON_GLOBE, 18))
        }
    }
}

/// Renders the outer `<dialog id="rs-fleet-dialog">` shell for the Multi-Host Fleet Command Center.
#[must_use]
pub(crate) fn render_fleet_dialog(base_prefix: &str) -> Markup {
    let inbox_url = format!("{base_prefix}/partials/fleet/inbox");
    let health_url = format!("{base_prefix}/partials/fleet/health");
    let schedules_url = format!("{base_prefix}/partials/fleet/schedules");
    let search_url = format!("{base_prefix}/partials/fleet/search");
    let sync_url = format!("{base_prefix}/partials/fleet/sync");

    html! {
        dialog id="rs-fleet-dialog" {
            article class="rs-fleet-dialog-card" {
                header class="rs-fleet-header" {
                    div style="display:flex;align-items:center;gap:0.5rem;" {
                        (lucide(ICON_GLOBE, 18))
                        strong { "Fleet Command Center" }
                    }
                    div style="display:flex;align-items:center;gap:0.35rem;" {
                        button type="button" class="outline secondary rs-mini-btn"
                            id="rs-fleet-sync-btn"
                            title="Sync memories, bookmarks & preferences across peers"
                            hx-post=(sync_url)
                            hx-target="#rs-fleet-feedback"
                            hx-swap="innerHTML" {
                            (lucide(ICON_SYNC, 13))
                            " Sync"
                        }
                        button type="button" class="outline secondary rs-icon-btn"
                            id="rs-fleet-refresh-btn"
                            title="Refresh active fleet tab"
                            aria-label="Refresh active fleet tab" {
                            (lucide(ICON_REFRESH, 15))
                        }
                        button type="button" class="outline secondary rs-icon-btn"
                            id="rs-fleet-close"
                            title="Close"
                            aria-label="Close" {
                            (lucide(ICON_X, 16))
                        }
                    }
                }
                nav class="rs-fleet-tabs" role="tablist" aria-label="Fleet tabs"
                    hx-sync="#rs-fleet-body:replace" {
                    button type="button" class="rs-fleet-tab active" role="tab"
                        data-fleet-tab="inbox"
                        hx-get=(inbox_url)
                        hx-target="#rs-fleet-body"
                        hx-swap="innerHTML" {
                        (lucide(ICON_BELL_LOCAL, 14))
                        " Inbox"
                    }
                    button type="button" class="rs-fleet-tab" role="tab"
                        data-fleet-tab="health"
                        hx-get=(health_url)
                        hx-target="#rs-fleet-body"
                        hx-swap="innerHTML" {
                        (lucide(ICON_ACTIVITY, 14))
                        " Health"
                    }
                    button type="button" class="rs-fleet-tab" role="tab"
                        data-fleet-tab="schedules"
                        hx-get=(schedules_url)
                        hx-target="#rs-fleet-body"
                        hx-swap="innerHTML" {
                        (lucide(ICON_CLOCK, 14))
                        " Schedules"
                    }
                    button type="button" class="rs-fleet-tab" role="tab"
                        data-fleet-tab="search"
                        hx-get=(search_url)
                        hx-target="#rs-fleet-body"
                        hx-swap="innerHTML" {
                        (lucide(ICON_SEARCH_LOCAL, 14))
                        " Search"
                    }
                }
                div id="rs-fleet-feedback" aria-live="polite" {}
                div id="rs-fleet-body" hx-sync="#rs-fleet-body:replace" {
                    div class="rs-muted" { "Loading fleet status…" }
                }
            }
        }
        (crate::web_mcp_hub_partial::render_mcp_hub_dialog())
    }
}

/// Renders the Fleet-Wide "Needs Attention" Inbox tab partial.
#[must_use]
pub fn render_fleet_inbox_partial(
    inbox: &FleetInboxResponse,
    base_prefix: &str,
    feedback: Option<&str>,
) -> Markup {
    html! {
        @if let Some(msg) = feedback {
            div class="rs-fleet-notice" role="status" { (msg) }
        }
        div class="rs-fleet-meta-bar" {
            span class="rs-muted" {
                (inbox.counts.total) " item" (if inbox.counts.total == 1 { "" } else { "s" })
                " across " (inbox.reachable_hosts) "/" (inbox.host_count) " hosts"
            }
            @if !inbox.errors.is_empty() {
                span class="rs-fleet-warn" {
                    (inbox.errors.len()) " offline/unreachable"
                }
            }
        }
        @if inbox.items.is_empty() {
            div class="rs-fleet-empty rs-muted" {
                "All clear across your fleet — no pending approvals, elicitations, or unread turns."
            }
        } @else {
            div class="rs-fleet-list" {
                @for entry in &inbox.items {
                    (render_fleet_inbox_card(entry, base_prefix))
                }
            }
        }
    }
}

fn render_fleet_inbox_card(entry: &FleetAttentionItem, base_prefix: &str) -> Markup {
    let it = &entry.item;
    let host_badge = format!("{} · {}", entry.host_name, it.agent_label);
    let jump_url = build_jump_url(&entry.host_web_url, &it.session_id);
    let kind_label = match it.kind.as_str() {
        "permission" => "Approval",
        "elicitation" => "Input",
        _ => "Finished",
    };
    let perm_post = format!("{base_prefix}/partials/fleet/inbox/permission");
    let elicit_post = format!("{base_prefix}/partials/fleet/inbox/elicitation");
    let read_post = format!("{base_prefix}/partials/fleet/inbox/read");

    html! {
        div class="rs-fleet-card" data-fleet-host=(entry.host_id) {
            div class="rs-fleet-card-top" {
                div class="rs-fleet-badges" {
                    span class="rs-host-pill rs-mono" { (host_badge) }
                    span class="rs-fleet-kind-pill" { (kind_label) }
                }
                button type="button" class="outline secondary rs-mini-btn"
                    data-fleet-jump="1"
                    data-fleet-is-self=(if entry.is_self { "1" } else { "0" })
                    data-fleet-url=(jump_url)
                    data-fleet-session=(it.session_id)
                    data-fleet-agent=(it.agent_id) {
                    (lucide(ICON_EXTERNAL, 12))
                    (if entry.is_self { " Open" } else { " Switch" })
                }
            }
            div class="rs-fleet-card-title" { (it.session_title) }
            @if !it.summary.is_empty() {
                div class="rs-fleet-card-sub rs-muted" { (it.summary) }
            }
            div class="rs-fleet-card-actions" {
                @if let Some(perm) = it.permission.as_ref() {
                    @if let Some(opt) = perm.options.first() {
                        form hx-post=(perm_post) hx-target="#rs-fleet-body" hx-swap="innerHTML" {
                            input type="hidden" name="host_id" value=(entry.host_id);
                            input type="hidden" name="agent_id" value=(it.agent_id);
                            input type="hidden" name="session_id" value=(it.session_id);
                            input type="hidden" name="request_id_json" value=(perm.request_id_json);
                            input type="hidden" name="option_id" value=(opt.option_id);
                            button type="submit" class="rs-mini-btn" {
                                (lucide(ICON_CHECK, 12)) " " (opt.name)
                            }
                        }
                    }
                    form hx-post=(perm_post) hx-target="#rs-fleet-body" hx-swap="innerHTML" {
                        input type="hidden" name="host_id" value=(entry.host_id);
                        input type="hidden" name="agent_id" value=(it.agent_id);
                        input type="hidden" name="session_id" value=(it.session_id);
                        input type="hidden" name="request_id_json" value=(perm.request_id_json);
                        input type="hidden" name="cancelled" value="true";
                        button type="submit" class="outline secondary rs-mini-btn" {
                            (lucide(ICON_X, 12)) " Deny"
                        }
                    }
                } @else if let Some(el) = it.elicitation.as_ref() {
                    form hx-post=(elicit_post) hx-target="#rs-fleet-body" hx-swap="innerHTML" {
                        input type="hidden" name="host_id" value=(entry.host_id);
                        input type="hidden" name="agent_id" value=(it.agent_id);
                        input type="hidden" name="session_id" value=(it.session_id);
                        input type="hidden" name="request_id_json" value=(el.request_id_json);
                        input type="hidden" name="action" value="decline";
                        button type="submit" class="outline secondary rs-mini-btn" {
                            (lucide(ICON_X, 12)) " Decline"
                        }
                    }
                } @else {
                    form hx-post=(read_post) hx-target="#rs-fleet-body" hx-swap="innerHTML" {
                        input type="hidden" name="host_id" value=(entry.host_id);
                        input type="hidden" name="session_id" value=(it.session_id);
                        button type="submit" class="outline secondary rs-mini-btn" {
                            (lucide(ICON_CHECK, 12)) " Mark read"
                        }
                    }
                }
            }
        }
    }
}

/// Renders the Fleet-Wide Schedules tab partial.
#[must_use]
pub fn render_fleet_schedules_partial(
    resp: &FleetSchedulesResponse,
    base_prefix: &str,
    feedback: Option<&str>,
) -> Markup {
    html! {
        @if let Some(msg) = feedback {
            div class="rs-fleet-notice" role="status" { (msg) }
        }
        div class="rs-fleet-meta-bar" {
            span class="rs-muted" {
                (resp.schedules.len()) " schedule" (if resp.schedules.len() == 1 { "" } else { "s" })
                " across " (resp.reachable_hosts) "/" (resp.host_count) " hosts"
            }
        }
        @if resp.schedules.is_empty() {
            div class="rs-fleet-empty rs-muted" { "No scheduled tasks configured across the fleet." }
        } @else {
            div class="rs-fleet-list" {
                @for s in &resp.schedules {
                    (render_fleet_schedule_card(s, base_prefix))
                }
            }
        }
    }
}

fn render_fleet_schedule_card(s: &FleetScheduleItem, base_prefix: &str) -> Markup {
    let run_url = format!(
        "{base_prefix}/partials/fleet/schedules/{}/{}/run",
        encode_query_component(&s.host_id),
        encode_query_component(&s.task.id)
    );
    let toggle_url = format!(
        "{base_prefix}/partials/fleet/schedules/{}/{}/toggle",
        encode_query_component(&s.host_id),
        encode_query_component(&s.task.id)
    );
    let agent_tag = s.task.agent_id.as_deref().unwrap_or("default");
    let badge = format!("{} · {agent_tag}", s.host_name);

    html! {
        div class="rs-fleet-card" {
            div class="rs-fleet-card-top" {
                div class="rs-fleet-badges" {
                    span class="rs-host-pill rs-mono" { (badge) }
                    span class="rs-fleet-kind-pill rs-mono" { (s.task.cron_expr) }
                }
                div style="display:flex;gap:0.35rem;" {
                    form hx-post=(toggle_url) hx-target="#rs-fleet-body" hx-swap="innerHTML" {
                        input type="hidden" name="enabled" value=(if s.task.enabled { "false" } else { "true" });
                        button type="submit" class="outline secondary rs-mini-btn" {
                            (if s.task.enabled { "Pause" } else { "Enable" })
                        }
                    }
                    form hx-post=(run_url) hx-target="#rs-fleet-body" hx-swap="innerHTML" {
                        button type="submit" class="rs-mini-btn" {
                            (lucide(ICON_PLAY_LOCAL, 12)) " Run"
                        }
                    }
                }
            }
            div class="rs-fleet-card-title" { (s.task.name) }
            div class="rs-fleet-card-sub rs-muted" { (s.task.prompt) }
        }
    }
}

/// Renders the Federated Cross-Host FTS5 Search tab partial.
#[must_use]
pub fn render_fleet_search_partial(resp: &FleetSearchResponse, base_prefix: &str) -> Markup {
    let search_url = format!("{base_prefix}/partials/fleet/search");
    html! {
        form class="rs-fleet-search-bar"
            hx-get=(search_url)
            hx-target="#rs-fleet-body"
            hx-sync="#rs-fleet-body:replace"
            hx-swap="innerHTML" {
            input type="search"
                id="rs-fleet-search-input"
                name="q"
                value=(resp.query)
                placeholder="Search transcripts across all hosts (min 2 chars)…"
                hx-get=(search_url)
                hx-trigger="keyup changed delay:220ms, search"
                hx-target="#rs-fleet-body"
                hx-sync="#rs-fleet-body:replace"
                hx-swap="innerHTML";
        }
        @if resp.query.len() < 2 {
            div class="rs-fleet-empty rs-muted" {
                "Type at least 2 characters to search FTS5 session transcripts across all trusted hosts."
            }
        } @else if resp.hits.is_empty() {
            div class="rs-fleet-empty rs-muted" {
                "No matches across " (resp.searched_hosts) " host" (if resp.searched_hosts == 1 { "" } else { "s" }) "."
            }
        } @else {
            div class="rs-fleet-meta-bar" {
                span class="rs-muted" {
                    (resp.hits.len()) " match" (if resp.hits.len() == 1 { "" } else { "es" })
                    " across " (resp.searched_hosts) " host" (if resp.searched_hosts == 1 { "" } else { "s" })
                }
            }
            div class="rs-fleet-list" {
                @for hit in &resp.hits {
                    @let jump_url = build_jump_url(&hit.host_web_url, &hit.session_id);
                    div class="rs-fleet-card" {
                        div class="rs-fleet-card-top" {
                            span class="rs-host-pill rs-mono" { (hit.host_name) }
                            button type="button" class="outline secondary rs-mini-btn"
                                data-fleet-jump="1"
                                data-fleet-is-self=(if hit.is_self { "1" } else { "0" })
                                data-fleet-url=(jump_url)
                                data-fleet-session=(hit.session_id)
                                data-fleet-agent="" {
                                (lucide(ICON_EXTERNAL, 12))
                                (if hit.is_self { " Open" } else { " Switch" })
                            }
                        }
                        div class="rs-fleet-card-title" {
                            (hit.session_title.as_deref().unwrap_or(&hit.session_id))
                        }
                        div class="rs-fleet-card-sub rs-muted" { (hit.snippet) }
                    }
                }
            }
        }
    }
}

fn build_jump_url(host_web_url: &str, session_id: &str) -> String {
    let trimmed = host_web_url.trim().split('#').next().unwrap_or("");
    let base = trimmed
        .strip_suffix("/ui/")
        .map_or(trimmed, |_| &trimmed[..trimmed.len() - 1]);
    let encoded = encode_query_component(session_id);
    if base.contains('?') {
        format!("{base}&session={encoded}")
    } else if base
        .split_once("://")
        .is_some_and(|(_, rest)| !rest.contains('/'))
    {
        format!("{base}/?session={encoded}")
    } else {
        format!("{base}?session={encoded}")
    }
}
