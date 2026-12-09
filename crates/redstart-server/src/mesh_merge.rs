//! Effective peer merging, deduplication, and lookup across manual SQLite `fleet_peers`
//! rows and auto-discovered Tailscale mesh peers.

use std::collections::{HashMap, HashSet};

use crate::fleet_store::FleetPeerRecord;
use crate::mesh_registry::{PeerSource, VerifiedMeshPeer};

/// Normalizes a peer upsert `id`: synthetic `mesh-<host_id>` IDs are converted into a
/// `host_id` lookup hint so SQLite always stores a standard `peer-*` primary key.
pub(crate) fn normalize_mesh_lookup_id<'a>(
    req_id: Option<&'a str>,
    host_id: &mut Option<String>,
) -> Option<&'a str> {
    match req_id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) if raw.starts_with("mesh-") => {
            if host_id.is_none()
                && let Some(stripped) = raw.strip_prefix("mesh-")
                && redstart_protocol::is_valid_host_id(stripped)
            {
                *host_id = Some(stripped.to_owned());
            }
            None
        }
        other => other,
    }
}

/// Finds a matching effective peer using strict precedence tiers so a sandbox name can never
/// hijack a host addressed by its exact `id`, `host_id`, or `tailnet_dns_name`:
/// 1. Exact `id` or `host_id` (including `mesh-` stripped), preferring non-sandbox peers.
/// 2. Exact `tailnet_dns_name`, preferring non-sandbox peers.
/// 3. Exact `name` (case-insensitive), preferring non-sandbox peers.
#[must_use]
pub fn find_effective_peer(peers: Vec<FleetPeerRecord>, target: &str) -> Option<FleetPeerRecord> {
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return None;
    }
    let stripped_mesh = trimmed.strip_prefix("mesh-");
    let pick = |pred: &dyn Fn(&FleetPeerRecord) -> bool| -> Option<usize> {
        peers
            .iter()
            .enumerate()
            .find(|(_, p)| p.role.as_deref() != Some("sandbox") && pred(p))
            .or_else(|| peers.iter().enumerate().find(|(_, p)| pred(p)))
            .map(|(i, _)| i)
    };
    let idx = pick(&|p| {
        p.id.eq_ignore_ascii_case(trimmed)
            || p.host_id.as_deref().is_some_and(|h| {
                h.eq_ignore_ascii_case(trimmed)
                    || stripped_mesh.is_some_and(|m| h.eq_ignore_ascii_case(m))
            })
    })
    .or_else(|| {
        pick(&|p| {
            p.tailnet_dns_name
                .as_deref()
                .is_some_and(|d| d.eq_ignore_ascii_case(trimmed))
        })
    })
    .or_else(|| pick(&|p| p.name.eq_ignore_ascii_case(trimmed)))?;
    peers.into_iter().nth(idx)
}

fn extract_url_host_lower(raw_url: &str) -> Option<String> {
    let (_, rest) = raw_url.trim().split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = host_port
        .strip_prefix('[')
        .and_then(|s| s.split(']').next())
        .unwrap_or_else(|| host_port.split(':').next().unwrap_or(""));
    let clean = host.trim().trim_end_matches('.').to_ascii_lowercase();
    (!clean.is_empty()).then_some(clean)
}

/// Merges manual `fleet_peers` rows with verified Tailscale mesh peers.
///
/// Precedence rules:
/// - Deduplicates by `host_id`, `tailnet_dns_name`, normalized `ws_url`/`web_url`, or URL host.
/// - Manual rows always win on display name, bearer token, `WoL` MAC/broadcast, and `enabled`.
/// - If a manual row has `enabled: false`, the matching mesh peer stays muted.
/// - When `enabled_only` is `true`, muted (`enabled == false`) and self rows are filtered out.
#[must_use]
pub fn merge_effective_peers(
    manual_peers: Vec<FleetPeerRecord>,
    mesh_peers: &[VerifiedMeshPeer],
    self_host_id: &str,
    enabled_only: bool,
) -> Vec<FleetPeerRecord> {
    // Order non-sandbox hosts before sandboxes and never overwrite an existing host_id claim
    // so a colliding sandbox peer cannot hijack a sibling host's identity or routing.
    let mut ordered_mesh: Vec<&VerifiedMeshPeer> = mesh_peers
        .iter()
        .filter(|mp| mp.host_id != self_host_id)
        .collect();
    ordered_mesh.sort_by(|a, b| {
        let a_sb = a.role == "sandbox";
        let b_sb = b.role == "sandbox";
        a_sb.cmp(&b_sb).then_with(|| a.dns_name.cmp(&b.dns_name))
    });
    let mut unique_mesh: Vec<&VerifiedMeshPeer> = Vec::with_capacity(ordered_mesh.len());
    let mut mesh_by_host_id: HashMap<String, &VerifiedMeshPeer> = HashMap::new();
    let mut mesh_by_dns: HashMap<String, &VerifiedMeshPeer> = HashMap::new();
    let mut mesh_by_url: HashMap<String, &VerifiedMeshPeer> = HashMap::new();
    for mp in ordered_mesh {
        let hid_key = mp.host_id.to_ascii_lowercase();
        if mesh_by_host_id.contains_key(&hid_key) {
            continue;
        }
        mesh_by_host_id.insert(hid_key, mp);
        mesh_by_dns.insert(mp.dns_name.to_ascii_lowercase(), mp);
        mesh_by_url.insert(mp.ws_url.trim_end_matches('/').to_ascii_lowercase(), mp);
        mesh_by_url.insert(mp.web_url.trim_end_matches('/').to_ascii_lowercase(), mp);
        unique_mesh.push(mp);
    }

    let mut matched_mesh_ids: HashSet<String> = HashSet::new();
    let mut merged: Vec<FleetPeerRecord> =
        Vec::with_capacity(manual_peers.len() + mesh_peers.len());
    for mut manual in manual_peers {
        if manual.host_id.as_deref() == Some(self_host_id) {
            continue;
        }
        let manual_dns = manual
            .tailnet_dns_name
            .as_deref()
            .map(|d| d.trim().trim_end_matches('.').to_ascii_lowercase())
            .filter(|d| !d.is_empty())
            .or_else(|| extract_url_host_lower(&manual.web_url));
        let mesh_match = manual
            .host_id
            .as_deref()
            .and_then(|hid| mesh_by_host_id.get(&hid.to_ascii_lowercase()).copied())
            .filter(|mp| {
                manual_dns
                    .as_deref()
                    .is_none_or(|md| md.eq_ignore_ascii_case(mp.dns_name.trim_end_matches('.')))
            })
            .or_else(|| {
                manual
                    .tailnet_dns_name
                    .as_deref()
                    .and_then(|dns| mesh_by_dns.get(&dns.to_ascii_lowercase()).copied())
            })
            .or_else(|| {
                mesh_by_url
                    .get(&manual.ws_url.trim_end_matches('/').to_ascii_lowercase())
                    .copied()
            })
            .or_else(|| {
                mesh_by_url
                    .get(&manual.web_url.trim_end_matches('/').to_ascii_lowercase())
                    .copied()
            })
            .or_else(|| {
                extract_url_host_lower(&manual.web_url).and_then(|h| mesh_by_dns.get(&h).copied())
            });
        if let Some(mp) = mesh_match {
            matched_mesh_ids.insert(mp.host_id.to_ascii_lowercase());
            if manual.host_id.is_none() {
                manual.host_id = Some(mp.host_id.clone());
            }
            if manual.tailnet_dns_name.is_none() {
                manual.tailnet_dns_name = Some(mp.dns_name.clone());
            }
            if manual.role.is_none() {
                manual.role = Some(mp.role.clone());
            }
            if manual.tailscale_tags.is_empty() {
                manual.tailscale_tags.clone_from(&mp.tags);
            }
            if manual.token.is_none() {
                manual.source = PeerSource::TailscaleMesh;
            }
        }
        if !enabled_only || manual.enabled {
            merged.push(manual);
        }
    }

    for mp in unique_mesh {
        if matched_mesh_ids.contains(&mp.host_id.to_ascii_lowercase()) {
            continue;
        }
        merged.push(mp.to_fleet_peer_record());
    }

    merged.sort_by_key(|a| a.name.to_ascii_lowercase());
    merged
}
