use std::sync::Arc;

use futures_util::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};

use crate::fleet_aggregate::{MAX_FLEET_CONCURRENCY, effective_self_identity, enabled_peers};
use crate::fleet_client::{
    PeerGpuSummary, fetch_peer_active_turn_count, fetch_peer_stats, fetch_peer_update_check,
    probe_peer_health, trigger_peer_update,
};
use crate::fleet_store::{FleetPeerRecord, update_peer_observed_identity};
use crate::host_identity::HostIdentity;
use crate::self_update::{UpdateChannel, UpdateSource};
use crate::self_update_cache::check_for_update_cached;
use crate::server::RouterState;
use crate::workspace::collect_host_stats;

/// Live health & telemetry card for one host in the Fleet Health Dashboard.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FleetHostHealth {
    pub peer_id: String,
    pub host_id: String,
    pub host_name: String,
    pub web_url: String,
    pub ws_url: String,
    pub is_self: bool,
    pub online: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latency_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest_version: Option<String>,
    pub update_available: bool,
    pub can_self_update: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_os: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_arch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_cores: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_usage_pct: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mem_used_mb: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mem_total_mb: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu: Option<PeerGpuSummary>,
    pub active_turns: usize,
    pub installed_agents: Vec<String>,
    pub running_agents: Vec<String>,
    pub can_wake: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mac_address: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Aggregated Fleet Health response (`GET /api/fleet/health`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FleetHealthResponse {
    pub hosts: Vec<FleetHostHealth>,
    pub total_hosts: usize,
    pub online_hosts: usize,
    pub outdated_hosts: usize,
    pub total_active_turns: usize,
}

/// Outcome of rolling self-update for one host.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FleetUpdateHostResult {
    pub host_id: String,
    pub host_name: String,
    pub ok: bool,
    pub status: String,
    pub detail: String,
}

/// Collects live health, CPU/RAM/GPU telemetry, active turns, and optional update checks across the fleet.
pub(crate) async fn collect_fleet_health(
    state: &RouterState,
    check_updates: bool,
) -> FleetHealthResponse {
    let identity = effective_self_identity(state);
    let db = state.db().await;
    let self_card = collect_self_health(state, &identity, check_updates).await;
    let peers = enabled_peers(state).await;
    let self_id = Arc::new(identity.host_id.clone());
    let pool_opt = db.map(|d| d.pool().clone());

    let mut peer_cards: Vec<FleetHostHealth> = stream::iter(peers)
        .map(|peer| {
            let sid = Arc::clone(&self_id);
            let pool = pool_opt.clone();
            async move { collect_peer_health(peer, &sid, check_updates, pool).await }
        })
        .buffer_unordered(MAX_FLEET_CONCURRENCY)
        .collect()
        .await;

    peer_cards.sort_by(|a, b| {
        b.online
            .cmp(&a.online)
            .then_with(|| a.host_name.to_lowercase().cmp(&b.host_name.to_lowercase()))
    });

    let mut hosts = Vec::with_capacity(1 + peer_cards.len());
    hosts.push(self_card);
    hosts.extend(peer_cards);

    let total_hosts = hosts.len();
    let online_hosts = hosts.iter().filter(|h| h.online).count();
    let outdated_hosts = hosts
        .iter()
        .filter(|h| h.online && h.update_available)
        .count();
    let total_active_turns = hosts.iter().map(|h| h.active_turns).sum();

    FleetHealthResponse {
        hosts,
        total_hosts,
        online_hosts,
        outdated_hosts,
        total_active_turns,
    }
}

fn is_local_agent_id(id: &str) -> bool {
    !id.starts_with("remote_")
}

/// Aggregates GPU telemetry across all GPUs on a host so multi-GPU workstations report
/// combined VRAM (e.g. RTX 3090 24G + RTX 4060 Ti 16G -> 40G) instead of only GPU 0.
pub(crate) fn aggregate_peer_gpus(
    primary: Option<&PeerGpuSummary>,
    all: &[PeerGpuSummary],
) -> Option<PeerGpuSummary> {
    if all.is_empty() {
        return primary.cloned();
    }
    if all.len() == 1 {
        return Some(all[0].clone());
    }
    let first = &all[0];
    let name = format!("{} (+{})", first.name, all.len() - 1);
    let temp_c = all.iter().filter_map(|g| g.temp_c).max();
    let util_pct = all.iter().filter_map(|g| g.util_pct).max();
    let mem_used_mb = all
        .iter()
        .filter_map(|g| g.mem_used_mb)
        .reduce(u64::saturating_add);
    let mem_total_mb = all
        .iter()
        .filter_map(|g| g.mem_total_mb.filter(|&m| m > 0))
        .reduce(u64::saturating_add);
    Some(PeerGpuSummary {
        name,
        temp_c,
        util_pct,
        mem_used_mb,
        mem_total_mb,
    })
}

async fn collect_self_health(
    state: &RouterState,
    identity: &HostIdentity,
    check_updates: bool,
) -> FleetHostHealth {
    let catalog = state.app.registry.list_agents();
    let installed_agents: Vec<String> = catalog
        .agents
        .iter()
        .filter(|a| a.remote_host_id.is_none() && is_local_agent_id(&a.id))
        .map(|a| a.id.clone())
        .collect();
    let running_agents: Vec<String> = catalog
        .agents
        .iter()
        .filter(|a| a.running && a.remote_host_id.is_none() && is_local_agent_id(&a.id))
        .map(|a| a.id.clone())
        .collect();
    let active_turns = state.app.registry.active_turns().len();
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let host_stats = collect_host_stats(&cwd, running_agents.clone()).await;

    let (latest_version, update_available, can_self_update) = if check_updates {
        match check_for_update_cached(
            &UpdateSource::default(),
            Some(UpdateChannel::Stable),
            None,
            true,
        )
        .await
        {
            Ok(chk) => (
                chk.latest_version,
                chk.update_available,
                chk.eligible && chk.asset_available,
            ),
            Err(_) => (None, false, false),
        }
    } else {
        (None, false, true)
    };

    let primary_gpu = host_stats.gpu.map(|g| PeerGpuSummary {
        name: g.name,
        temp_c: g.temp_c,
        util_pct: g.util_pct,
        mem_used_mb: g.mem_used_mb,
        mem_total_mb: g.mem_total_mb,
    });
    let all_gpus: Vec<PeerGpuSummary> = host_stats
        .gpus
        .into_iter()
        .map(|g| PeerGpuSummary {
            name: g.name,
            temp_c: g.temp_c,
            util_pct: g.util_pct,
            mem_used_mb: g.mem_used_mb,
            mem_total_mb: g.mem_total_mb,
        })
        .collect();
    let gpu = aggregate_peer_gpus(primary_gpu.as_ref(), &all_gpus);

    FleetHostHealth {
        peer_id: identity.host_id.clone(),
        host_id: identity.host_id.clone(),
        host_name: identity.host_name.clone(),
        web_url: identity.web_url.clone(),
        ws_url: identity.public_url.clone(),
        is_self: true,
        online: true,
        latency_ms: Some(0),
        server_version: Some(env!("CARGO_PKG_VERSION").to_owned()),
        latest_version,
        update_available,
        can_self_update,
        host_os: Some(identity.host_os.clone()),
        host_arch: Some(identity.host_arch.clone()),
        cpu_cores: Some(host_stats.cpu_cores),
        cpu_usage_pct: host_stats.cpu_usage_pct,
        mem_used_mb: host_stats.mem_used_mb,
        mem_total_mb: host_stats.mem_total_mb,
        gpu,
        active_turns,
        installed_agents,
        running_agents,
        can_wake: false,
        mac_address: None,
        error: None,
    }
}

fn offline_peer_card(
    peer: FleetPeerRecord,
    fallback_host_id: String,
    err: String,
) -> FleetHostHealth {
    FleetHostHealth {
        peer_id: peer.id,
        host_id: fallback_host_id,
        host_name: peer.name,
        web_url: peer.web_url,
        ws_url: peer.ws_url,
        is_self: false,
        online: false,
        latency_ms: None,
        server_version: None,
        latest_version: None,
        update_available: false,
        can_self_update: false,
        host_os: None,
        host_arch: None,
        cpu_cores: None,
        cpu_usage_pct: None,
        mem_used_mb: None,
        mem_total_mb: None,
        gpu: None,
        active_turns: 0,
        installed_agents: Vec::new(),
        running_agents: Vec::new(),
        can_wake: peer.mac_address.is_some(),
        mac_address: peer.mac_address,
        error: Some(err),
    }
}

async fn collect_peer_health(
    peer: FleetPeerRecord,
    self_host_id: &str,
    check_updates: bool,
    pool: Option<sqlx::SqlitePool>,
) -> FleetHostHealth {
    let fallback_host_id = peer.host_id.clone().unwrap_or_else(|| peer.id.clone());
    match probe_peer_health(&peer, Some(self_host_id)).await {
        Ok((health, latency_ms)) => {
            if let Some(p) = pool.as_ref() {
                let _ = update_peer_observed_identity(
                    p,
                    &peer.id,
                    health.host_id.as_deref(),
                    health.tailnet_dns_name.as_deref(),
                )
                .await;
            }
            let (stats_res, turns_res, update_res) = tokio::join!(
                fetch_peer_stats(&peer, Some(self_host_id)),
                fetch_peer_active_turn_count(&peer, Some(self_host_id)),
                async {
                    if check_updates {
                        Some(fetch_peer_update_check(&peer, Some(self_host_id)).await)
                    } else {
                        None
                    }
                }
            );
            let stats = stats_res.ok();
            let active_turns = turns_res.unwrap_or(0);
            let (latest_version, update_available, can_self_update) = match update_res {
                Some(Ok(u)) => (
                    u.latest_version,
                    u.update_available,
                    u.eligible && u.asset_available,
                ),
                _ => (
                    None,
                    false,
                    health
                        .capabilities
                        .as_ref()
                        .is_some_and(|caps| caps.iter().any(|c| c == "self_update")),
                ),
            };
            FleetHostHealth {
                peer_id: peer.id.clone(),
                host_id: health.host_id.unwrap_or(fallback_host_id),
                host_name: peer.name.clone(),
                web_url: peer.web_url.clone(),
                ws_url: peer.ws_url.clone(),
                is_self: false,
                online: true,
                latency_ms: Some(latency_ms),
                server_version: health.server_version,
                latest_version,
                update_available,
                can_self_update,
                host_os: health
                    .host_os
                    .or_else(|| stats.as_ref().map(|s| s.os.clone())),
                host_arch: stats
                    .as_ref()
                    .map(|s| s.arch.clone())
                    .filter(|s| !s.is_empty()),
                cpu_cores: stats.as_ref().map(|s| s.cpu_cores),
                cpu_usage_pct: stats.as_ref().and_then(|s| s.cpu_usage_pct),
                mem_used_mb: stats.as_ref().and_then(|s| s.mem_used_mb),
                mem_total_mb: stats.as_ref().and_then(|s| s.mem_total_mb),
                gpu: stats
                    .as_ref()
                    .and_then(|s| aggregate_peer_gpus(s.gpu.as_ref(), &s.gpus)),
                active_turns,
                installed_agents: health
                    .agents
                    .into_iter()
                    .filter(|a| is_local_agent_id(a))
                    .collect(),
                running_agents: stats.map_or_default(|s| {
                    s.running_agents
                        .into_iter()
                        .filter(|a| is_local_agent_id(a))
                        .collect()
                }),
                can_wake: peer.mac_address.is_some(),
                mac_address: peer.mac_address,
                error: None,
            }
        }
        Err(err) => offline_peer_card(peer, fallback_host_id, err.to_string()),
    }
}

/// Triggers a rolling self-update sequentially across selected sibling peers.
pub async fn trigger_peer_rolling_updates(
    peers: Vec<FleetPeerRecord>,
    channel: Option<&str>,
    self_host_id: &str,
) -> Vec<FleetUpdateHostResult> {
    let mut results = Vec::with_capacity(peers.len());
    for peer in peers {
        let host_id = peer.host_id.clone().unwrap_or_else(|| peer.id.clone());
        match trigger_peer_update(&peer, channel, Some(self_host_id)).await {
            Ok((status_code, body)) => {
                let status = if status_code == 202 {
                    "updating".to_owned()
                } else {
                    "up_to_date".to_owned()
                };
                let detail = body
                    .get("message")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Update request accepted")
                    .to_owned();
                results.push(FleetUpdateHostResult {
                    host_id,
                    host_name: peer.name,
                    ok: true,
                    status,
                    detail,
                });
            }
            Err(err) => {
                results.push(FleetUpdateHostResult {
                    host_id,
                    host_name: peer.name,
                    ok: false,
                    status: "failed".to_owned(),
                    detail: err.to_string(),
                });
            }
        }
    }
    results
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aggregate_peer_gpus_sums_multi_gpu_vram_and_preserves_single() {
        let gpu0 = PeerGpuSummary {
            name: "NVIDIA GeForce RTX 3090".to_owned(),
            temp_c: Some(31),
            util_pct: Some(0),
            mem_used_mb: Some(128),
            mem_total_mb: Some(24_576),
        };
        let gpu1 = PeerGpuSummary {
            name: "NVIDIA GeForce RTX 4060 Ti".to_owned(),
            temp_c: Some(43),
            util_pct: Some(20),
            mem_used_mb: Some(7_168),
            mem_total_mb: Some(16_384),
        };
        let agg = aggregate_peer_gpus(Some(&gpu0), &[gpu0.clone(), gpu1]).expect("agg");
        assert_eq!(agg.name, "NVIDIA GeForce RTX 3090 (+1)");
        assert_eq!(agg.mem_used_mb, Some(7_296));
        assert_eq!(agg.mem_total_mb, Some(40_960));
        assert_eq!(agg.temp_c, Some(43));
        assert_eq!(agg.util_pct, Some(20));

        let single = aggregate_peer_gpus(Some(&gpu0), std::slice::from_ref(&gpu0)).expect("single");
        assert_eq!(single.name, "NVIDIA GeForce RTX 3090");
        assert_eq!(single.mem_total_mb, Some(24_576));

        let fallback = aggregate_peer_gpus(Some(&gpu0), &[]).expect("fallback");
        assert_eq!(fallback.name, "NVIDIA GeForce RTX 3090");

        // Windows multi-GPU reports mem_used_mb=None and mem_total_mb=Some(...) — never fabricate 0.
        let intel_gpu = PeerGpuSummary {
            name: "Intel UHD".to_owned(),
            temp_c: None,
            util_pct: None,
            mem_used_mb: None,
            mem_total_mb: Some(4_096),
        };
        let nvidia_gpu = PeerGpuSummary {
            name: "RTX 4090".to_owned(),
            temp_c: None,
            util_pct: None,
            mem_used_mb: None,
            mem_total_mb: Some(u64::MAX),
        };
        let win_agg = aggregate_peer_gpus(None, &[intel_gpu, nvidia_gpu]).expect("win");
        assert_eq!(win_agg.mem_used_mb, None);
        assert_eq!(win_agg.mem_total_mb, Some(u64::MAX));
    }

    #[test]
    fn local_agent_id_excludes_remote_tunnel_proxies() {
        assert!(is_local_agent_id("agy"));
        assert!(is_local_agent_id("qwen"));
        assert!(!is_local_agent_id("remote_ml-j1qvpm2fw9_agy_98ce2596"));
    }
}
