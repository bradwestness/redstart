//! Account quota wire models and single-hop fleet quota aggregation (`scope=all`).

use std::sync::Arc;

use futures_util::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::agent_quota::collect_agent_quotas;
use crate::fleet_aggregate::{MAX_FLEET_CONCURRENCY, effective_self_identity, enabled_peers};
use crate::fleet_client::peer_get_json;
use crate::server::RouterState;
use crate::web_partials::encode_query_component;

const fn default_quota_host_count() -> u32 {
    1
}

/// A single rate-limit / quota window bucket (e.g. 5-hour or weekly limit).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AgentQuotaBucket {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining_fraction: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_fraction: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset_time: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// Logical model group sharing one or more quota buckets.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AgentQuotaGroup {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub buckets: Vec<AgentQuotaBucket>,
}

/// Normalized account quota snapshot for a single configured/discovered ACP agent.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct AgentQuotaEntry {
    pub agent_id: String,
    pub label: String,
    pub status: String,
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub groups: Vec<AgentQuotaGroup>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default)]
    pub fetched_at: u64,
    #[serde(default)]
    pub cached: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_name: Option<String>,
}

/// Response payload for `GET /api/agents/quota` and the `agent_quota` MCP tool.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AgentQuotaResponse {
    pub fetched_at: u64,
    #[serde(default)]
    pub agents: Vec<AgentQuotaEntry>,
    #[serde(default = "default_quota_host_count")]
    pub host_count: u32,
}

fn is_sandbox_peer(peer: &crate::fleet_store::FleetPeerRecord) -> bool {
    peer.role
        .as_deref()
        .is_some_and(|r| r.trim().eq_ignore_ascii_case("sandbox"))
        || peer
            .tailscale_tags
            .iter()
            .any(|t| t.trim().eq_ignore_ascii_case("tag:redstart-sandbox"))
}

fn build_peer_quota_query(agent_filter: Option<&str>, force_refresh: bool) -> String {
    let mut parts = vec!["scope=local".to_owned(), "fleet_hop=1".to_owned()];
    if let Some(a) = agent_filter.map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(format!("agent={}", encode_query_component(a)));
    }
    if force_refresh {
        parts.push("refresh=1".to_owned());
    }
    format!("/api/agents/quota?{}", parts.join("&"))
}

/// Collects account quotas locally or across non-sandbox trusted fleet peers (`scope_all`).
pub(crate) async fn collect_fleet_agent_quotas(
    state: &RouterState,
    agent_filter: Option<&str>,
    force_refresh: bool,
    scope_all: bool,
    fleet_hop: u8,
    can_fleet_read: bool,
) -> AgentQuotaResponse {
    if !can_fleet_read {
        let mut local =
            collect_agent_quotas(&state.app.registry, agent_filter, force_refresh).await;
        local.host_count = 1;
        return local;
    }

    let self_id = effective_self_identity(state);
    let peers: Vec<_> = enabled_peers(state)
        .await
        .into_iter()
        .filter(|p| !is_sandbox_peer(p))
        .collect();
    let host_count = u32::try_from(1 + peers.len()).unwrap_or(u32::MAX);
    if !scope_all || fleet_hop > 0 || peers.is_empty() {
        let mut local =
            collect_agent_quotas(&state.app.registry, agent_filter, force_refresh).await;
        local.host_count = host_count;
        return local;
    }

    let query = build_peer_quota_query(agent_filter, force_refresh);
    let self_host_id = Arc::new(self_id.host_id.clone());
    let peer_fanout = async {
        stream::iter(peers)
            .map(|peer| {
                let sid = Arc::clone(&self_host_id);
                let q = query.clone();
                async move {
                    let res = peer_get_json::<AgentQuotaResponse>(&peer, &q, Some(&sid)).await;
                    (peer, res)
                }
            })
            .buffered(MAX_FLEET_CONCURRENCY)
            .collect::<Vec<_>>()
            .await
    };

    let (mut local, results) = tokio::join!(
        collect_agent_quotas(&state.app.registry, agent_filter, force_refresh),
        peer_fanout,
    );
    local.host_count = host_count;
    for entry in &mut local.agents {
        entry.host_id = Some(self_id.host_id.clone());
        entry.host_name = Some(self_id.host_name.clone());
    }

    for (peer, res) in results {
        match res {
            Ok(remote) => {
                let peer_host_id = peer.host_id.clone().unwrap_or_else(|| peer.id.clone());
                for mut entry in remote.agents {
                    entry.host_id = Some(peer_host_id.clone());
                    entry.host_name = Some(peer.name.clone());
                    local.agents.push(entry);
                }
            }
            Err(err) => {
                warn!(peer = %peer.name, error = %err, "Failed fetching agent quotas from fleet peer");
            }
        }
    }
    local
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_peer(role: Option<&str>) -> crate::fleet_store::FleetPeerRecord {
        crate::fleet_store::FleetPeerRecord {
            id: "peer-1".to_owned(),
            name: "gpu-box".to_owned(),
            web_url: "https://gpu-box.tailnet.ts.net".to_owned(),
            ws_url: "wss://gpu-box.tailnet.ts.net/acp".to_owned(),
            host_id: Some("host-gpu".to_owned()),
            tailnet_dns_name: Some("gpu-box.tailnet.ts.net".to_owned()),
            token: Some("secret".to_owned()),
            mac_address: None,
            wol_broadcast: None,
            enabled: true,
            created_at: 0,
            updated_at: 0,
            source: crate::fleet_store::PeerSource::Manual,
            role: role.map(str::to_owned),
            tailscale_tags: Vec::new(),
        }
    }

    #[test]
    fn sandbox_peer_filter_excludes_sandbox_role_case_insensitively() {
        assert!(is_sandbox_peer(&sample_peer(Some("sandbox"))));
        assert!(is_sandbox_peer(&sample_peer(Some(" SANDBOX "))));
        assert!(!is_sandbox_peer(&sample_peer(Some("workstation"))));
        assert!(!is_sandbox_peer(&sample_peer(None)));
    }

    #[test]
    fn build_peer_quota_query_enforces_local_scope_and_hop() {
        assert_eq!(
            build_peer_quota_query(None, false),
            "/api/agents/quota?scope=local&fleet_hop=1"
        );
        assert_eq!(
            build_peer_quota_query(Some("agy"), true),
            "/api/agents/quota?scope=local&fleet_hop=1&agent=agy&refresh=1"
        );
    }

    #[test]
    fn quota_response_deserializes_legacy_payload_with_default_host_count() {
        let raw = r#"{"fetched_at":1796600000,"agents":[{"agent_id":"agy","label":"Antigravity","status":"ok","source":"cli:agy","groups":[],"fetched_at":1796600000,"cached":false}]}"#;
        let parsed: AgentQuotaResponse = serde_json::from_str(raw).expect("valid quota json");
        assert_eq!(parsed.host_count, 1);
        assert_eq!(parsed.agents.len(), 1);
        assert_eq!(parsed.agents[0].host_id, None);
        assert_eq!(parsed.agents[0].host_name, None);
    }
}
