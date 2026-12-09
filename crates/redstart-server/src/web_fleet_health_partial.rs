use maud::{Markup, html};

use crate::fleet_health::{FleetHealthResponse, FleetHostHealth};
use crate::fleet_store::{FleetPeerPublic, PeerSource};
use crate::host_peers::DiscoveredTailnetHost;
use crate::web::{ICON_REFRESH, lucide};
use crate::web_partials::encode_query_component;

const ICON_POWER: &str = r#"<path d="M12 2v10"/><path d="M18.4 6.6a9 9 0 1 1-12.77.04"/>"#;
const ICON_DOWNLOAD_CLOUD: &str = r#"<path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><polyline points="7 10 12 15 17 10"/><line x1="12" x2="12" y1="15" y2="3"/>"#;
const ICON_EXTERNAL: &str = r#"<path d="M15 3h6v6"/><path d="M10 14 21 3"/><path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"/>"#;
const ICON_TRASH: &str = r#"<path d="M3 6h18"/><path d="M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6"/><path d="M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2"/>"#;

/// Renders the Fleet Health Dashboard + Rolling Self-Update + Wake-on-LAN + Trusted Peers tab.
#[must_use]
pub fn render_fleet_health_partial(
    health: &FleetHealthResponse,
    peers: &[FleetPeerPublic],
    discovered: &[DiscoveredTailnetHost],
    base_prefix: &str,
    feedback: Option<&str>,
) -> Markup {
    let check_updates_url = format!("{base_prefix}/partials/fleet/health?check_updates=1");
    let rolling_update_url = format!("{base_prefix}/partials/fleet/update");
    let add_peer_url = format!("{base_prefix}/partials/fleet/peers");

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
                    hx-get=(check_updates_url)
                    hx-target="#rs-hosts-list"
                    hx-swap="innerHTML" {
                    (lucide(ICON_REFRESH, 12)) " Check updates"
                }
                @if health.outdated_hosts > 0 {
                    form hx-post=(rolling_update_url) hx-target="#rs-hosts-list" hx-swap="innerHTML" {
                        input type="hidden" name="include_self" value="true";
                        button type="submit" class="rs-mini-btn" {
                            (lucide(ICON_DOWNLOAD_CLOUD, 12))
                            " Rolling update (" (health.outdated_hosts) ")"
                        }
                    }
                }
            }
        }

        div class="rs-fleet-grid" {
            @for h in &health.hosts {
                @let peer_meta = peers.iter().find(|p| p.id == h.peer_id || p.host_id.as_deref() == Some(h.host_id.as_str()));
                (render_fleet_health_card(h, peer_meta, base_prefix))
            }
        }

        (render_trusted_peers_panel(peers, discovered, &add_peer_url, base_prefix, feedback.is_some()))
    }
}

fn render_trusted_peers_panel(
    peers: &[FleetPeerPublic],
    discovered: &[DiscoveredTailnetHost],
    add_peer_url: &str,
    base_prefix: &str,
    force_open: bool,
) -> Markup {
    let open_panel = force_open || peers.is_empty() || peers.iter().any(|p| !p.enabled);
    html! {
        details class="rs-fleet-peers-panel" open[open_panel] {
            summary class="rs-hosts-section-label" {
                "Trusted Hosts (" (peers.len()) ")"
            }
            @if !discovered.is_empty() {
                div class="rs-fleet-discovered" {
                    div class="rs-muted" style="font-size:0.78rem;margin-bottom:0.3rem;" {
                        "Discovered on Tailnet — pair as trusted host:"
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
            @if !peers.is_empty() {
                div class="rs-fleet-peer-rows" {
                    @for p in peers {
                        @let del_url = format!("{base_prefix}/partials/fleet/peers/{}", encode_query_component(&p.id));
                        @let is_mesh = p.source == PeerSource::TailscaleMesh;
                        div class="rs-fleet-peer-row" {
                            div style="min-width:0;flex:1;" {
                                strong { (p.name) }
                                " "
                                @if is_mesh {
                                    span class="rs-host-pill" { "Tailscale Mesh" }
                                    " "
                                }
                                @if p.role.as_deref() == Some("sandbox") {
                                    span class="rs-host-pill" { "Sandbox" }
                                    " "
                                }
                                @if !p.enabled {
                                    span class="rs-host-pill" { "Muted" }
                                    " "
                                }
                                span class="rs-muted rs-mono" style="font-size:0.76rem;" { (p.web_url) }
                                @if let Some(mac) = p.mac_address.as_deref() {
                                    span class="rs-muted rs-mono" style="font-size:0.72rem;" { " · WoL " (mac) }
                                }
                            }
                            @if is_mesh {
                                form hx-post=(add_peer_url) hx-target="#rs-hosts-list" hx-swap="innerHTML" style="display:inline;" {
                                    input type="hidden" name="name" value=(p.name);
                                    input type="hidden" name="url" value=(p.web_url);
                                    @if let Some(hid) = p.host_id.as_deref() {
                                        input type="hidden" name="host_id" value=(hid);
                                    }
                                    @if let Some(dns) = p.tailnet_dns_name.as_deref() {
                                        input type="hidden" name="tailnet_dns_name" value=(dns);
                                    }
                                    input type="hidden" name="enabled" value=(if p.enabled { "false" } else { "true" });
                                    button type="submit" class="outline secondary rs-mini-btn" {
                                        (if p.enabled { "Mute" } else { "Unmute" })
                                    }
                                }
                            }
                            @if !is_mesh {
                                button type="button" class="outline secondary rs-icon-btn"
                                    title="Remove trusted host"
                                    aria-label="Remove trusted host"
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
            form class="rs-fleet-peer-form"
                hx-post=(add_peer_url)
                hx-target="#rs-hosts-list"
                hx-swap="innerHTML" {
                input type="text" name="name" placeholder="Host name (e.g. gpu-rig)";
                input type="text" name="url" placeholder="https://gpu-rig.ts.net:8444 or redstart:// pairing URI";
                input type="password" name="token" placeholder="Bearer token (optional if open)";
                input type="text" name="mac_address" placeholder="WoL MAC (optional, AA:BB:CC:DD:EE:FF)";
                input type="text" name="wol_broadcast" placeholder="WoL broadcast IP (optional, e.g. 192.168.1.255)";
                button type="submit" class="rs-mini-btn" { "Save trusted host" }
            }
        }
    }
}

fn render_fleet_health_card(
    h: &FleetHostHealth,
    peer_meta: Option<&FleetPeerPublic>,
    base_prefix: &str,
) -> Markup {
    let wake_api_path = format!(
        "/api/fleet/peers/{}/wake",
        encode_query_component(&h.peer_id)
    );
    let update_url = format!("{base_prefix}/partials/fleet/update");

    html! {
        div class=(if h.online { "rs-fleet-health-card online" } else { "rs-fleet-health-card offline" }) {
            div class="rs-fleet-card-top" {
                div class="rs-host-card-title" {
                    span class=(if h.online { "rs-host-dot online" } else { "rs-host-dot" }) aria-hidden="true" {}
                    strong { (h.host_name) }
                    @if h.is_self {
                        span class="rs-host-pill" { "This host" }
                    }
                    @if peer_meta.is_some_and(|p| p.source == PeerSource::TailscaleMesh) {
                        span class="rs-host-pill" { "Mesh" }
                    }
                    @if peer_meta.and_then(|p| p.role.as_deref()) == Some("sandbox") {
                        span class="rs-host-pill" { "Sandbox" }
                    }
                    @if let Some(ver) = h.server_version.as_deref() {
                        span class="rs-muted rs-mono" style="font-size:0.74rem;" { "v" (ver) }
                    }
                }
                @if !h.is_self {
                    a class="outline secondary rs-mini-btn" href=(h.web_url) {
                        (lucide(ICON_EXTERNAL, 12)) " Open"
                    }
                }
            }
            @if h.online {
                div class="rs-fleet-metrics rs-mono" {
                    @if let Some(cpu) = h.cpu_usage_pct {
                        span { "CPU " (format!("{cpu:.0}%")) }
                    }
                    @if let (Some(used), Some(total)) = (h.mem_used_mb, h.mem_total_mb) {
                        span { "RAM " (used / 1024) "/" (total / 1024) "G" }
                    }
                    @if let Some(gpu) = h.gpu.as_ref() {
                        @if let (Some(gu), Some(gt)) = (gpu.mem_used_mb, gpu.mem_total_mb) {
                            span { "VRAM " (gu / 1024) "/" (gt / 1024) "G" }
                        }
                    }
                    span { (h.active_turns) " turns" }
                    @if let Some(ms) = h.latency_ms {
                        @if !h.is_self {
                            span { (ms) "ms" }
                        }
                    }
                }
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
                        form hx-post=(update_url) hx-target="#rs-hosts-list" hx-swap="innerHTML" {
                            input type="hidden" name="host_id" value=(h.host_id);
                            button type="submit" class="rs-mini-btn" {
                                (lucide(ICON_DOWNLOAD_CLOUD, 12))
                                " Update to v" (h.latest_version.as_deref().unwrap_or("latest"))
                            }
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
