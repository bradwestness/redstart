use maud::{Markup, html};

use crate::host_peers::{DiscoveredTailnetHost, HostsOverviewResponse, SavedHostBookmark};
use crate::web::{ICON_REFRESH, lucide};

const ICON_SERVER: &str = r#"<rect width="20" height="8" x="2" y="2" rx="2" ry="2"/><rect width="20" height="8" x="2" y="14" rx="2" ry="2"/><line x1="6" x2="6.01" y1="6" y2="6"/><line x1="6" x2="6.01" y1="18" y2="18"/>"#;
const ICON_ACTIVITY: &str = r#"<path d="M22 12h-2.48a2 2 0 0 0-1.93 1.46l-2.35 8.36a.25.25 0 0 1-.48 0L9.24 2.18a.25.25 0 0 0-.48 0l-2.35 8.36A2 2 0 0 1 4.49 12H2"/>"#;
const ICON_SYNC: &str = r#"<path d="m17 2 4 4-4 4"/><path d="M3 11v-1a4 4 0 0 1 4-4h14"/><path d="m7 22-4-4 4-4"/><path d="M21 13v1a4 4 0 0 1-4 4H3"/>"#;
const ICON_EXTERNAL_LINK: &str = r#"<path d="M15 3h6v6"/><path d="M10 14 21 3"/><path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"/>"#;
const ICON_TRASH: &str = r#"<path d="M3 6h18"/><path d="M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6"/><path d="M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2"/>"#;
const ICON_CHECK: &str = r#"<path d="M20 6 9 17l-5-5"/>"#;
const ICON_X_LOCAL: &str = r#"<path d="M18 6 6 18"/><path d="m6 6 12 12"/>"#;

/// Renders the unified `<dialog id="rs-hosts-dialog">` shell for Host Switching, Health & Trusted Hosts.
#[must_use]
pub(crate) fn render_hosts_dialog(base_prefix: &str) -> Markup {
    let hosts_partial_url = format!("{base_prefix}/partials/hosts");
    let health_partial_url = format!("{base_prefix}/partials/fleet/health");
    let sync_url = format!("{base_prefix}/partials/fleet/sync");

    html! {
        dialog id="rs-hosts-dialog" {
            article class="rs-hosts-dialog-card" {
                header class="rs-hosts-header" {
                    div style="display:flex;align-items:center;gap:0.5rem;" {
                        (lucide(ICON_SERVER, 18))
                        strong { "Hosts" }
                    }
                    div style="display:flex;align-items:center;gap:0.35rem;" {
                        button type="button" class="outline secondary rs-mini-btn"
                            id="rs-hosts-sync-btn"
                            title="Sync memories, bookmarks & preferences across trusted hosts"
                            hx-post=(sync_url)
                            hx-target="#rs-hosts-feedback"
                            hx-swap="innerHTML" {
                            (lucide(ICON_SYNC, 13))
                            " Sync"
                        }
                        button type="button" class="outline secondary rs-icon-btn"
                            id="rs-hosts-refresh-btn"
                            title="Refresh hosts"
                            aria-label="Refresh hosts" {
                            (lucide(ICON_REFRESH, 15))
                        }
                        button type="button" class="outline secondary rs-icon-btn"
                            id="rs-hosts-close"
                            title="Close"
                            aria-label="Close" {
                            (lucide(ICON_X_LOCAL, 16))
                        }
                    }
                }
                nav class="rs-fleet-tabs" role="tablist" aria-label="Hosts sections"
                    hx-sync="#rs-hosts-list:replace" {
                    button type="button" class="rs-fleet-tab active" role="tab"
                        data-hosts-tab="switch"
                        aria-selected="true"
                        hx-get=(hosts_partial_url)
                        hx-target="#rs-hosts-list"
                        hx-swap="innerHTML" {
                        (lucide(ICON_SERVER, 14))
                        " Switch & Bookmarks"
                    }
                    button type="button" class="rs-fleet-tab" role="tab"
                        data-hosts-tab="health"
                        aria-selected="false"
                        hx-get=(health_partial_url)
                        hx-target="#rs-hosts-list"
                        hx-swap="innerHTML" {
                        (lucide(ICON_ACTIVITY, 14))
                        " Health & Trusted"
                    }
                }
                div id="rs-hosts-feedback" aria-live="polite" {}
                div id="rs-hosts-list"
                    hx-sync="#rs-hosts-list:replace" {
                    div class="rs-muted" { "Discovering hosts on your tailnet…" }
                }
            }
        }
    }
}

/// Renders the HTMX inner body of the Host Switcher dialog.
#[must_use]
pub fn render_hosts_list_partial(
    overview: &HostsOverviewResponse,
    base_prefix: &str,
    error_msg: Option<&str>,
) -> Markup {
    let post_url = format!("{base_prefix}/partials/hosts");
    let self_dns = overview
        .self_host
        .tailnet_dns_name
        .as_deref()
        .unwrap_or(&overview.self_host.public_url);

    html! {
        @if let Some(err) = error_msg {
            div class="rs-host-error" role="alert" { (err) }
        }

        div class="rs-hosts-section-label" { "Current Host" }
        div class="rs-host-card rs-host-card-active" {
            div class="rs-host-card-main" {
                div class="rs-host-card-title" {
                    span class="rs-host-dot online" aria-hidden="true" {}
                    strong { (&overview.self_host.host_name) }
                    span class="rs-host-pill" {
                        (lucide(ICON_CHECK, 11))
                        "Active"
                    }
                }
                div class="rs-muted rs-mono rs-host-card-sub" {
                    (self_dns)
                    " · "
                    (&overview.self_host.host_os)
                    " · v"
                    (overview.self_host.server_version)
                }
            }
        }

        div class="rs-hosts-section-label" {
            "Tailnet Hosts"
            @if let Some(tn) = overview.tailnet_name.as_deref() {
                span class="rs-muted rs-mono" style="font-weight:400;margin-left:0.35rem;" { "(" (tn) ")" }
            }
        }
        @if overview.discovered_peers.is_empty() {
            div class="rs-muted rs-host-empty" {
                @if overview.tailscale_available {
                    "No other Redstart hosts detected online on this tailnet."
                } @else {
                    "Tailscale CLI unavailable on this host — add machines manually below."
                }
            }
        } @else {
            div class="rs-hosts-group" {
                @for peer in &overview.discovered_peers {
                    (render_discovered_peer_row(peer))
                }
            }
        }

        @if !overview.saved_hosts.is_empty() {
            div class="rs-hosts-section-label" { "Saved Bookmarks" }
            div class="rs-hosts-group" {
                @for bookmark in &overview.saved_hosts {
                    (render_saved_bookmark_row(bookmark, base_prefix))
                }
            }
        }

        details class="rs-disclosure-section" open[error_msg.is_some()] {
            summary { "+ Add host bookmark" }
            form class="rs-host-add-form"
                hx-post=(post_url)
                hx-target="#rs-hosts-list"
                hx-swap="innerHTML" {
                input type="text" name="name" placeholder="Host name (e.g. homelab)" required maxlength="128" autocomplete="off";
                input type="url" name="url" placeholder="https://homelab.tailnet.ts.net:8444/" required maxlength="1024" autocomplete="off";
                button type="submit" class="rs-sm-btn rs-btn-accent" { "Save Host" }
            }
        }
        p class="rs-muted" style="font-size:0.74rem;margin:0.5rem 0 0;" {
            "Zero-relay direct switching: each host authenticates directly on its own Tailscale origin."
        }
    }
}

fn render_discovered_peer_row(peer: &DiscoveredTailnetHost) -> Markup {
    html! {
        div class="rs-host-card" {
            a class="rs-host-card-link" href=(&peer.web_url) {
                div class="rs-host-card-title" {
                    span class="rs-host-dot online" aria-hidden="true" {}
                    strong { (&peer.host_name) }
                    span class="rs-muted rs-mono" style="font-size:0.72rem;" { (&peer.os) }
                    @if peer.mesh_verified {
                        span class="rs-host-pill" { "Mesh" }
                    } @else if peer.tailscale_auth {
                        span class="rs-host-pill" { "Zero-token" }
                    }
                    @if peer.role.as_deref() == Some("sandbox") {
                        span class="rs-host-pill" { "Sandbox" }
                    }
                }
                div class="rs-muted rs-mono rs-host-card-sub" { (&peer.dns_name) }
            }
            a class="outline secondary rs-icon-btn rs-host-newtab"
                href=(&peer.web_url)
                target="_blank"
                rel="noopener noreferrer"
                title=(format!("Open {} in new tab", peer.host_name))
                aria-label=(format!("Open {} in new tab", peer.host_name)) {
                (lucide(ICON_EXTERNAL_LINK, 14))
            }
        }
    }
}

fn render_saved_bookmark_row(bookmark: &SavedHostBookmark, base_prefix: &str) -> Markup {
    let del_url = format!("{base_prefix}/partials/hosts/{}", bookmark.id);
    html! {
        div class="rs-host-card" {
            a class="rs-host-card-link" href=(&bookmark.web_url) {
                div class="rs-host-card-title" {
                    strong { (&bookmark.name) }
                }
                div class="rs-muted rs-mono rs-host-card-sub" { (&bookmark.web_url) }
            }
            div style="display:flex;align-items:center;gap:0.25rem;" {
                a class="outline secondary rs-icon-btn rs-host-newtab"
                    href=(&bookmark.web_url)
                    target="_blank"
                    rel="noopener noreferrer"
                    title=(format!("Open {} in new tab", bookmark.name))
                    aria-label=(format!("Open {} in new tab", bookmark.name)) {
                    (lucide(ICON_EXTERNAL_LINK, 14))
                }
                button type="button"
                    class="outline secondary rs-icon-btn rs-host-del"
                    hx-delete=(del_url)
                    hx-target="#rs-hosts-list"
                    hx-swap="innerHTML"
                    title=(format!("Remove {}", bookmark.name))
                    aria-label=(format!("Remove {}", bookmark.name)) {
                    (lucide(ICON_TRASH, 14))
                }
            }
        }
    }
}
