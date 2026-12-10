use maud::{Markup, html};

use crate::fleet_aggregate::{
    FleetAttentionItem, FleetInboxResponse, FleetScheduleItem, FleetSchedulesResponse,
    FleetSearchResponse,
};
use crate::web::lucide;
pub use crate::web_fleet_health_partial::render_fleet_health_partial;
use crate::web_partials::encode_query_component;

const ICON_PLAY_LOCAL: &str = r#"<polygon points="6 3 20 12 6 21 6 3"/>"#;
const ICON_ROTATE_CCW: &str =
    r#"<path d="M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8"/><path d="M3 3v5h5"/>"#;
const ICON_EXTERNAL: &str = r#"<path d="M15 3h6v6"/><path d="M10 14 21 3"/><path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"/>"#;
const ICON_CHECK: &str = r#"<path d="M20 6 9 17l-5-5"/>"#;
const ICON_X: &str = r#"<path d="M18 6 6 18"/><path d="m6 6 12 12"/>"#;

/// Renders the companion MCP Hub dialog (the standalone Fleet Command Center dialog is unified into existing surfaces).
#[must_use]
pub(crate) fn render_fleet_dialog(_base_prefix: &str) -> Markup {
    crate::web_mcp_hub_partial::render_mcp_hub_dialog()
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
                "All clear across your hosts — no pending approvals, elicitations, or unread turns."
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
    let jump_url = build_jump_url(&entry.host_web_url, &it.session_id, Some(&it.agent_id));
    let kind_label = match it.kind.as_str() {
        "permission" => "Approval",
        "elicitation" => "Input",
        "interrupted_run" => "Interrupted",
        "parked_wait" => crate::web_attention_waits::parked_wait_kind_label(it),
        _ => "Finished",
    };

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
            @if let Some(run) = it.interrupted_run.as_ref() {
                @if run.diff_summary.is_some() || run.worktree_path.is_some() {
                    div class="rs-fleet-badges" {
                        @if let Some(diff) = run.diff_summary.as_deref() {
                            span class="rs-host-pill rs-mono" { (diff) }
                        }
                        @if run.worktree_path.is_some() {
                            span class="rs-host-pill rs-mono" { "worktree" }
                        }
                    }
                }
            }
            @if let Some(wait) = it.parked_wait.as_ref() {
                (crate::web_attention_waits::render_parked_wait_meta(
                    wait,
                    crate::db_attention::now_epoch_millis(),
                ))
            }
            div class="rs-fleet-card-actions" {
                (render_fleet_inbox_card_actions(entry, base_prefix))
            }
        }
    }
}

fn render_fleet_inbox_card_actions(entry: &FleetAttentionItem, base_prefix: &str) -> Markup {
    let it = &entry.item;
    let perm_post = format!("{base_prefix}/partials/fleet/inbox/permission");
    let elicit_post = format!("{base_prefix}/partials/fleet/inbox/elicitation");
    let read_post = format!("{base_prefix}/partials/fleet/inbox/read");
    let run_post = format!("{base_prefix}/partials/fleet/inbox/run");

    html! {
        @if let Some(perm) = it.permission.as_ref() {
            @if let Some(opt) = perm.options.first() {
                form hx-post=(perm_post) hx-target="#rs-attention-all-hosts-body" hx-swap="innerHTML" {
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
            form hx-post=(perm_post) hx-target="#rs-attention-all-hosts-body" hx-swap="innerHTML" {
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
            form hx-post=(elicit_post) hx-target="#rs-attention-all-hosts-body" hx-swap="innerHTML" {
                input type="hidden" name="host_id" value=(entry.host_id);
                input type="hidden" name="agent_id" value=(it.agent_id);
                input type="hidden" name="session_id" value=(it.session_id);
                input type="hidden" name="request_id_json" value=(el.request_id_json);
                input type="hidden" name="action" value="decline";
                button type="submit" class="outline secondary rs-mini-btn" {
                    (lucide(ICON_X, 12)) " Decline"
                }
            }
        } @else if let Some(run) = it.interrupted_run.as_ref() {
            form hx-post=(run_post) hx-target="#rs-attention-all-hosts-body" hx-swap="innerHTML" {
                input type="hidden" name="host_id" value=(entry.host_id);
                input type="hidden" name="run_id" value=(run.run_id);
                input type="hidden" name="action" value="resume";
                button type="submit" class="rs-mini-btn" {
                    (lucide(ICON_PLAY_LOCAL, 12)) " Resume"
                }
            }
            @if run.has_checkpoint {
                form hx-post=(run_post) hx-target="#rs-attention-all-hosts-body" hx-swap="innerHTML" {
                    input type="hidden" name="host_id" value=(entry.host_id);
                    input type="hidden" name="run_id" value=(run.run_id);
                    input type="hidden" name="action" value="rewind-retry";
                    button type="submit" class="outline secondary rs-mini-btn" {
                        (lucide(ICON_ROTATE_CCW, 12)) " Rewind & Retry"
                    }
                }
            }
            form hx-post=(run_post) hx-target="#rs-attention-all-hosts-body" hx-swap="innerHTML" {
                input type="hidden" name="host_id" value=(entry.host_id);
                input type="hidden" name="run_id" value=(run.run_id);
                input type="hidden" name="action" value="cancel";
                button type="submit" class="outline secondary rs-mini-btn" {
                    (lucide(ICON_X, 12)) " Cancel"
                }
            }
        } @else if let Some(wait) = it.parked_wait.as_ref() {
            (crate::web_attention_waits::render_fleet_parked_wait_actions(
                &entry.host_id,
                wait,
                base_prefix,
            ))
        } @else {
            form hx-post=(read_post) hx-target="#rs-attention-all-hosts-body" hx-swap="innerHTML" {
                input type="hidden" name="host_id" value=(entry.host_id);
                input type="hidden" name="session_id" value=(it.session_id);
                button type="submit" class="outline secondary rs-mini-btn" {
                    (lucide(ICON_CHECK, 12)) " Mark read"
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
            div class="rs-fleet-empty rs-muted" { "No scheduled tasks configured across your hosts." }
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
                    form hx-post=(toggle_url) hx-target="#rs-schedules-all-hosts" hx-swap="innerHTML" {
                        input type="hidden" name="enabled" value=(if s.task.enabled { "false" } else { "true" });
                        button type="submit" class="outline secondary rs-mini-btn" {
                            (if s.task.enabled { "Pause" } else { "Enable" })
                        }
                    }
                    form hx-post=(run_url) hx-target="#rs-schedules-all-hosts" hx-swap="innerHTML" {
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
                    @let jump_url = build_jump_url(&hit.host_web_url, &hit.session_id, hit.agent_id.as_deref());
                    div class="rs-fleet-card" {
                        div class="rs-fleet-card-top" {
                            span class="rs-host-pill rs-mono" { (hit.host_name) }
                            button type="button" class="outline secondary rs-mini-btn"
                                data-fleet-jump="1"
                                data-fleet-is-self=(if hit.is_self { "1" } else { "0" })
                                data-fleet-url=(jump_url)
                                data-fleet-session=(hit.session_id)
                                data-fleet-agent=(hit.agent_id.as_deref().unwrap_or("")) {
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

fn build_jump_url(host_web_url: &str, session_id: &str, agent_id: Option<&str>) -> String {
    let trimmed = host_web_url.trim().split('#').next().unwrap_or("");
    let base = trimmed
        .strip_suffix("/ui/")
        .map_or(trimmed, |_| &trimmed[..trimmed.len() - 1]);
    let encoded = encode_query_component(session_id);
    let agent_suffix = agent_id
        .map(str::trim)
        .filter(|a| !a.is_empty())
        .map(|a| format!("&agent={}", encode_query_component(a)))
        .unwrap_or_default();
    if base.contains('?') {
        format!("{base}&session={encoded}{agent_suffix}")
    } else if base
        .split_once("://")
        .is_some_and(|(_, rest)| !rest.contains('/'))
    {
        format!("{base}/?session={encoded}{agent_suffix}")
    } else {
        format!("{base}?session={encoded}{agent_suffix}")
    }
}
