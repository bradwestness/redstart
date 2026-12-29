use maud::{Html, html};

use crate::fleet_health::{FleetHealthResponse, FleetHostHealth};
use crate::fleet_store::{FleetPeerPublic, PeerSource};
use crate::host_peers::{DiscoveredTailnetHost, SavedHostBookmark};
use crate::web::lucide;
use crate::web_partials::encode_query_component;

const ICON_POWER: &str = r#"<path d="M12 2v10"/><path d="M18.4 6.6a9 9 0 1 1-12.77.04"/>"#;
const ICON_DOWNLOAD_CLOUD: &str = r#"<path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><polyline points="7 10 12 15 17 10"/><line x1="12" x2="12" y1="15" y2="3"/>"#;
const ICON_ARROW_LEFT_RIGHT: &str =
    r#"<path d="M8 3 4 7l4 4"/><path d="M4 7h16"/><path d="m16 21 4-4-4-4"/><path d="M20 17H4"/>"#;
const ICON_EXTERNAL: &str = r#"<path d="M15 3h6v6"/><path d="M10 14 21 3"/><path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"/>"#;
const ICON_CHECK: &str = r#"<path d="M20 6 9 17l-5-5"/>"#;
const ICON_TRASH: &str = r#"<path d="M3 6h18"/><path d="M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6"/><path d="M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2"/>"#;
/// Renders the unified tabless Hosts body: live host cards (switch, telemetry, updates, `WoL`, mute/remove),
/// muted hosts, extra saved bookmarks, and a single collapsed `+ Add host` disclosure.
#[must_use]
pub fn render_fleet_health_partial(
    health: &FleetHealthResponse,
    peers: &[FleetPeerPublic],
    discovered: &[DiscoveredTailnetHost],
    saved_bookmarks: &[SavedHostBookmark],
    base_prefix: &str,
    feedback: Option<&str>,
) -> Html {
    let check_updates_url = format!("{base_prefix}/partials/fleet/health?check_updates=1");
    let sync_url = format!("{base_prefix}/partials/fleet/sync");
    let add_peer_url = format!("{base_prefix}/partials/fleet/peers");
    let self_host = health.hosts.iter().find(|h| h.is_self);
    let self_outdated = self_host.is_some_and(|h| h.online && h.update_available);
    let muted_peers: Vec<&FleetPeerPublic> = peers.iter().filter(|p| !p.enabled).collect();
    let extra_bookmarks: Vec<&SavedHostBookmark> = saved_bookmarks
        .iter()
        .filter(|b| {
            !health
                .hosts
                .iter()
                .any(|h| h.web_url.eq_ignore_ascii_case(&b.web_url))
        })
        .collect();

    html! {
        @if let Some(msg) = feedback {
            div class="rs-fleet-notice" role="status" { (msg) }
        }
        div class="rs-fleet-meta-bar" {
            span class="rs-muted" {
                (health.online_hosts) "/" (health.total_hosts) " online · "
                (health.total_active_turns) " active turn" (if health.total_active_turns == 1 { "" } else { "s" })
            }
            div style="display:flex;gap:0.35rem;flex-wrap:wrap;" {
                button type="button" class="outline secondary rs-mini-btn"
                    id="rs-hosts-sync-btn"
                    title="Sync memories, bookmarks & preferences across trusted hosts"
                    hx-post=(sync_url)
                    hx-target="#rs-hosts-feedback"
                    hx-swap="innerHTML" {
                    (lucide(ICON_ARROW_LEFT_RIGHT, 12)) " Sync settings"
                }
                button type="button" class="outline secondary rs-mini-btn"
                    id="rs-hosts-check-updates-btn"
                    hx-get=(check_updates_url)
                    hx-target="#rs-hosts-list"
                    hx-swap="innerHTML" {
                    (lucide(ICON_DOWNLOAD_CLOUD, 12)) " Check updates"
                }
                @if health.outdated_hosts > 0 {
                    button type="button" class="rs-mini-btn"
                        data-fleet-update="1"
                        data-include-self=(if self_outdated { "1" } else { "0" })
                        data-from-version=(self_host.and_then(|h| h.server_version.as_deref()).unwrap_or(""))
                        data-target-version=(self_host.and_then(|h| h.latest_version.as_deref()).unwrap_or("")) {
                        (lucide(ICON_DOWNLOAD_CLOUD, 12))
                        " Update all (" (health.outdated_hosts) ")"
                    }
                }
            }
        }

        div class="rs-fleet-grid" {
            @for h in &health.hosts {
                @let peer_meta = peers.iter().find(|p| p.id == h.peer_id || p.host_id.as_deref() == Some(h.host_id.as_str()));
                (render_fleet_health_card(h, peer_meta, &add_peer_url, base_prefix))
            }
        }

        (render_muted_peers_section(&muted_peers, &add_peer_url))
        (render_extra_bookmarks_section(&extra_bookmarks, base_prefix))
        (render_add_host_panel(discovered, &add_peer_url, feedback.is_some()))
        p class="rs-muted" style="font-size:0.74rem;margin:0.25rem 0 0;" {
            "Zero-relay direct switching: each host authenticates directly on its own Tailscale origin."
        }
    }
}

fn render_muted_peers_section(muted_peers: &[&FleetPeerPublic], add_peer_url: &str) -> Html {
    if muted_peers.is_empty() {
        return html! {};
    }
    html! {
        div class="rs-hosts-section-label" { "Muted Hosts (" (muted_peers.len()) ")" }
        div class="rs-fleet-peer-rows" {
            @for p in muted_peers {
                div class="rs-fleet-peer-row" {
                    div style="min-width:0;flex:1;" {
                        strong { (p.name) }
                        " "
                        span class="rs-muted rs-mono" style="font-size:0.76rem;" { (p.web_url) }
                    }
                    form hx-post=(add_peer_url) hx-target="#rs-hosts-list" hx-swap="innerHTML" style="display:inline;" {
                        input type="hidden" name="name" value=(p.name);
                        input type="hidden" name="url" value=(p.web_url);
                        @if let Some(hid) = p.host_id.as_deref() {
                            input type="hidden" name="host_id" value=(hid);
                        }
                        @if let Some(dns) = p.tailnet_dns_name.as_deref() {
                            input type="hidden" name="tailnet_dns_name" value=(dns);
                        }
                        input type="hidden" name="enabled" value="true";
                        button type="submit" class="outline secondary rs-mini-btn" { "Unmute" }
                    }
                }
            }
        }
    }
}

fn render_extra_bookmarks_section(
    extra_bookmarks: &[&SavedHostBookmark],
    base_prefix: &str,
) -> Html {
    if extra_bookmarks.is_empty() {
        return html! {};
    }
    html! {
        div class="rs-hosts-section-label" { "Saved Bookmarks" }
        div class="rs-fleet-peer-rows" {
            @for b in extra_bookmarks {
                @let del_url = format!("{base_prefix}/partials/fleet/bookmarks/{}", encode_query_component(&b.id));
                div class="rs-fleet-peer-row" {
                    div style="min-width:0;flex:1;" {
                        strong { (b.name) }
                        " "
                        span class="rs-muted rs-mono" style="font-size:0.76rem;" { (b.web_url) }
                    }
                    a class="outline secondary rs-mini-btn" href=(b.web_url) {
                        (lucide(ICON_EXTERNAL, 12)) " Open"
                    }
                    button type="button" class="outline secondary rs-icon-btn"
                        title="Remove bookmark"
                        aria-label="Remove bookmark"
                        hx-delete=(del_url)
                        hx-target="#rs-hosts-list"
                        hx-swap="innerHTML" {
                        (lucide(ICON_TRASH, 13))
                    }
                }
            }
        }
    }
}

fn render_add_host_panel(
    discovered: &[DiscoveredTailnetHost],
    add_peer_url: &str,
    force_open: bool,
) -> Html {
    let open_panel = force_open && !discovered.is_empty();
    html! {
        details class="rs-disclosure-section rs-fleet-peers-panel" open[open_panel] {
            summary { "+ Add host" }
            @if !discovered.is_empty() {
                div class="rs-fleet-discovered" {
                    div class="rs-muted" style="font-size:0.78rem;margin-bottom:0.3rem;" {
                        "Discovered on Tailnet — quick add:"
                    }
                    div style="display:flex;gap:0.35rem;flex-wrap:wrap;" {
                        @for d in discovered {
                            form hx-post=(add_peer_url) hx-target="#rs-hosts-list" hx-swap="innerHTML" {
                                input type="hidden" name="name" value=(d.host_name);
                                input type="hidden" name="url" value=(d.web_url);
                                input type="hidden" name="tailnet_dns_name" value=(d.dns_name);
                                button type="submit" class="outline secondary rs-mini-btn" {
                                    "+ " (d.host_name)
                                }
                            }
                        }
                    }
                }
            }
            form class="rs-fleet-peer-form"
                hx-post=(add_peer_url)
                hx-target="#rs-hosts-list"
                hx-swap="innerHTML" {
                input type="text" name="name" placeholder="Host name (e.g. gpu-rig)";
                input type="text" name="url" placeholder="https://gpu-rig.ts.net:8444 or redstart:// pairing URI";
                input type="password" name="token" placeholder="Bearer token (optional if open)";
                input type="text" name="mac_address" placeholder="WoL MAC (optional, AA:BB:CC:DD:EE:FF)";
                input type="text" name="wol_broadcast" placeholder="WoL broadcast IP (optional, e.g. 192.168.1.255)";
                button type="submit" class="rs-mini-btn" { "Save host" }
            }
        }
    }
}

fn format_gib(mb: u64) -> String {
    #[allow(clippy::cast_precision_loss)]
    let gib = mb as f64 / 1024.0;
    if gib < 10.0 && !mb.is_multiple_of(1024) {
        format!("{gib:.1}")
    } else {
        format!("{gib:.0}")
    }
}

fn render_fleet_metrics(h: &FleetHostHealth) -> Html {
    html! {
        div class="rs-fleet-metrics rs-mono" {
            @if let Some(cpu) = h.cpu_usage_pct {
                span { "CPU " (format!("{cpu:.0}%")) }
            }
            @if let (Some(used), Some(total)) = (h.mem_used_mb, h.mem_total_mb) {
                span { "RAM " (used / 1024) "/" (total / 1024) "G" }
            }
            @if let Some(gpu) = h.gpu.as_ref() {
                @if let (Some(gu), Some(gt)) = (gpu.mem_used_mb, gpu.mem_total_mb) {
                    @if gt > 0 {
                        span title=(gpu.name) { "VRAM " (format_gib(gu)) "/" (format_gib(gt)) "G" }
                    }
                }
            }
            span { (h.active_turns) " turn" (if h.active_turns == 1 { "" } else { "s" }) }
            @if let Some(ms) = h.latency_ms {
                @if !h.is_self {
                    span { (ms) "ms" }
                }
            }
        }
    }
}

fn render_fleet_health_card(
    h: &FleetHostHealth,
    peer_meta: Option<&FleetPeerPublic>,
    add_peer_url: &str,
    base_prefix: &str,
) -> Html {
    let wake_api_path = format!(
        "/api/fleet/peers/{}/wake",
        encode_query_component(&h.peer_id)
    );
    let card_class = if h.is_self {
        "rs-fleet-health-card online rs-host-card-active"
    } else if h.online {
        "rs-fleet-health-card online"
    } else {
        "rs-fleet-health-card offline"
    };
    let is_mesh = peer_meta.is_some_and(|p| p.source == PeerSource::TailscaleMesh);

    html! {
        div class=(card_class) {
            div class="rs-fleet-card-top" {
                div class="rs-host-card-title" {
                    span class=(if h.online { "rs-host-dot online" } else { "rs-host-dot" }) aria-hidden="true" {}
                    strong { (h.host_name) }
                    @if h.is_self {
                        span class="rs-host-pill" {
                            (lucide(ICON_CHECK, 11))
                            "Active"
                        }
                    }
                    @if is_mesh {
                        span class="rs-host-pill" { "Mesh" }
                    }
                    @if peer_meta.and_then(|p| p.role.as_deref()) == Some("sandbox") {
                        span class="rs-host-pill" { "Sandbox" }
                    }
                    @if let Some(os) = h.host_os.as_deref() {
                        span class="rs-muted" style="font-size:0.74rem;" { (os) }
                    }
                    @if let Some(ver) = h.server_version.as_deref() {
                        span class="rs-muted rs-mono" style="font-size:0.74rem;" { "v" (ver) }
                    }
                }
                (render_fleet_card_controls(h, peer_meta, is_mesh, add_peer_url, base_prefix))
            }
            @if h.online {
                (render_fleet_metrics(h))
                @if !h.installed_agents.is_empty() {
                    div class="rs-fleet-agents" {
                        @for a in &h.installed_agents {
                            @let is_run = h.running_agents.iter().any(|r| r == a);
                            span class=(if is_run { "rs-host-pill" } else { "rs-fleet-agent-chip" }) { (a) }
                        }
                    }
                }
                @if h.update_available {
                    div class="rs-fleet-card-actions" {
                        button type="button" class="rs-mini-btn"
                            data-fleet-update="1"
                            data-host-id=(h.host_id)
                            data-host-name=(h.host_name)
                            data-is-self=(if h.is_self { "1" } else { "0" })
                            data-from-version=(h.server_version.as_deref().unwrap_or(""))
                            data-target-version=(h.latest_version.as_deref().unwrap_or("")) {
                            (lucide(ICON_DOWNLOAD_CLOUD, 12))
                            " Update to v" (h.latest_version.as_deref().unwrap_or("latest"))
                        }
                    }
                }
            } @else {
                div class="rs-muted" style="font-size:0.78rem;" {
                    (h.error.as_deref().unwrap_or("Host offline"))
                }
                @if h.can_wake {
                    div class="rs-fleet-card-actions" {
                        button type="button" class="rs-mini-btn"
                            data-fleet-wake="1"
                            data-fleet-wake-url=(wake_api_path)
                            data-fleet-target-web=(h.web_url)
                            data-fleet-target-name=(h.host_name) {
                            (lucide(ICON_POWER, 12)) " Wake-on-LAN"
                        }
                    }
                }
            }
        }
    }
}

fn render_fleet_card_controls(
    h: &FleetHostHealth,
    peer_meta: Option<&FleetPeerPublic>,
    is_mesh: bool,
    add_peer_url: &str,
    base_prefix: &str,
) -> Html {
    html! {
        div style="display:flex;align-items:center;gap:0.3rem;" {
            @if !h.is_self {
                a class="outline secondary rs-mini-btn" href=(h.web_url) {
                    (lucide(ICON_EXTERNAL, 12)) " Open"
                }
            }
            @if let Some(p) = peer_meta {
                @if !h.is_self && is_mesh {
                    form hx-post=(add_peer_url) hx-target="#rs-hosts-list" hx-swap="innerHTML" style="display:inline;" {
                        input type="hidden" name="name" value=(p.name);
                        input type="hidden" name="url" value=(p.web_url);
                        @if let Some(hid) = p.host_id.as_deref() {
                            input type="hidden" name="host_id" value=(hid);
                        }
                        @if let Some(dns) = p.tailnet_dns_name.as_deref() {
                            input type="hidden" name="tailnet_dns_name" value=(dns);
                        }
                        input type="hidden" name="enabled" value="false";
                        button type="submit" class="outline secondary rs-mini-btn" title="Hide this mesh peer from multi-host views" {
                            "Mute"
                        }
                    }
                } @else if !h.is_self {
                    @let del_url = format!("{base_prefix}/partials/fleet/peers/{}", encode_query_component(&p.id));
                    button type="button" class="outline secondary rs-icon-btn"
                        title="Remove host"
                        aria-label="Remove host"
                        hx-delete=(del_url)
                        hx-target="#rs-hosts-list"
                        hx-swap="innerHTML" {
                        (lucide(ICON_TRASH, 13))
                    }
                }
            }
        }
    }
}
