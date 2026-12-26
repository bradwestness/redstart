//! Fleet-wide Agent Hub aggregation (`scope=all`), remote DAG child reconciliation, and
//! single-hop peer action forwarding (`fork`, `steer`, `cancel`, `wake-dag`, `rewind-retry`).

use std::collections::HashMap;
use std::sync::Arc;

use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use futures_util::stream::{self, StreamExt};
use redstart_protocol::agent_hub::{
    AgentHubAvailableActions, AgentHubFilter, AgentHubNode, AgentHubNodeInput, AgentHubNodeKind,
    AgentHubSnapshot, MAX_AGENT_HUB_NODE_ID_CHARS, build_agent_hub_snapshot,
    filter_agent_hub_snapshot, sanitize_hub_text,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tracing::warn;

use crate::agent_hub::collect_local_agent_hub_inputs;
use crate::auth::{AuthPrincipal, CapabilitySet};
use crate::db_attention::now_epoch_millis;
use crate::fleet_aggregate::{MAX_FLEET_CONCURRENCY, effective_self_identity, enabled_peers};
use crate::fleet_client::{peer_get_json, peer_post_json};
use crate::fleet_routes::{is_self_target, resolve_target_peer};
use crate::fleet_sessions_types::parse_fleet_hop;
use crate::fleet_store::FleetPeerRecord;
use crate::run_routes::run_error_response;
use crate::server::RouterState;
use crate::web_partials::encode_query_component;

/// Scope lens for Agent Hub aggregation (`local` vs `all` hosts across the trusted fleet).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum AgentHubScope {
    #[default]
    Local,
    All,
}

impl AgentHubScope {
    #[must_use]
    pub(crate) fn parse_lossy(raw: Option<&str>) -> Self {
        match raw
            .map(|s| s.trim().to_ascii_lowercase())
            .as_deref()
            .unwrap_or("local")
        {
            "all" | "fleet" => Self::All,
            _ => Self::Local,
        }
    }

    #[must_use]
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::All => "all",
        }
    }
}

/// Request body for `POST /api/agent-hub/run-action` (`wake-dag` / `rewind-retry`).
#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct HubRunActionRequest {
    #[serde(default)]
    pub host_id: Option<String>,
    pub run_id: String,
    pub action: String,
}

/// Resolves the effective single-hop fleet depth from both query `?fleet_hop=` and headers.
#[must_use]
pub(crate) fn effective_fleet_hop(headers: &HeaderMap, query: &HashMap<String, String>) -> u8 {
    let header_hop = parse_fleet_hop(headers);
    let query_hop = query
        .get("fleet_hop")
        .and_then(|v| v.trim().parse::<u8>().ok())
        .unwrap_or(0);
    header_hop.max(query_hop)
}

/// Collects a local or fleet-wide Agent Hub snapshot, reconciling remote DAG children with live
/// peer snapshots whenever `scope == AgentHubScope::All` and `fleet_hop == 0`.
pub(crate) async fn collect_fleet_agent_hub_snapshot(
    state: &RouterState,
    filter: AgentHubFilter,
    cwd_filter: Option<&str>,
    scope: AgentHubScope,
    fleet_hop: u8,
) -> AgentHubSnapshot {
    let now_ms = now_epoch_millis();
    let self_id = effective_self_identity(state);
    let peers: Vec<FleetPeerRecord> = enabled_peers(state)
        .await
        .into_iter()
        .filter(|p| p.role.as_deref() != Some("sandbox"))
        .collect();
    let host_count = u32::try_from(1 + peers.len()).unwrap_or(u32::MAX);

    let mut inputs = collect_local_agent_hub_inputs(state, cwd_filter).await;
    stamp_local_host_metadata(&mut inputs, &self_id, &peers);

    if scope == AgentHubScope::Local || fleet_hop > 0 || peers.is_empty() {
        let mut full = build_agent_hub_snapshot(inputs, now_ms);
        full.host_count = host_count;
        full.reachable_hosts = 1;
        return filter_agent_hub_snapshot(&full, filter);
    }

    let peer_query = build_peer_hub_query(cwd_filter);
    let self_host_id = Arc::new(self_id.host_id.clone());
    let peer_results: Vec<_> = stream::iter(peers)
        .map(|peer| {
            let sid = Arc::clone(&self_host_id);
            let pq = peer_query.clone();
            async move {
                let res = peer_get_json::<AgentHubSnapshot>(&peer, &pq, Some(&sid)).await;
                (peer, res)
            }
        })
        .buffer_unordered(MAX_FLEET_CONCURRENCY)
        .collect()
        .await;

    let mut reachable_hosts = 1u32;
    let mut remote_batches = Vec::new();
    for (peer, res) in peer_results {
        match res {
            Ok(snap) => {
                reachable_hosts = reachable_hosts.saturating_add(1);
                remote_batches.push((peer, snap));
            }
            Err(err) => {
                warn!(peer = %peer.name, error = %err, "Failed fetching Agent Hub from fleet peer");
            }
        }
    }

    merge_remote_peer_hubs(&mut inputs, remote_batches);
    let mut full = build_agent_hub_snapshot(inputs, now_ms);
    full.host_count = host_count;
    full.reachable_hosts = reachable_hosts;
    filter_agent_hub_snapshot(&full, filter)
}

fn build_peer_hub_query(cwd_filter: Option<&str>) -> String {
    match cwd_filter.map(str::trim).filter(|s| !s.is_empty()) {
        Some(cwd) => format!(
            "/api/agent-hub?filter=all&scope=local&fleet_hop=1&cwd={}",
            encode_query_component(cwd)
        ),
        None => "/api/agent-hub?filter=all&scope=local&fleet_hop=1".to_owned(),
    }
}

fn is_self_host_label(raw: &str, self_id: &crate::host_identity::HostIdentity) -> bool {
    let t = raw.trim();
    t.is_empty()
        || t.eq_ignore_ascii_case("self")
        || t.eq_ignore_ascii_case("local")
        || t == self_id.host_id
        || t.eq_ignore_ascii_case(&self_id.host_name)
}

fn find_peer_for_host_label<'a>(
    raw: &str,
    peers: &'a [FleetPeerRecord],
) -> Option<&'a FleetPeerRecord> {
    let t = raw.trim();
    if t.is_empty() {
        return None;
    }
    peers
        .iter()
        .find(|p| p.id == t)
        .or_else(|| peers.iter().find(|p| p.host_id.as_deref() == Some(t)))
        .or_else(|| peers.iter().find(|p| p.name.eq_ignore_ascii_case(t)))
}

fn placeholder_matches_peer(expected_host: &str, peer: &FleetPeerRecord) -> bool {
    let expected = expected_host.trim();
    !expected.is_empty()
        && (peer.id == expected
            || peer.host_id.as_deref() == Some(expected)
            || peer.name.eq_ignore_ascii_case(expected))
}

fn stamp_local_host_metadata(
    inputs: &mut [AgentHubNodeInput],
    self_id: &crate::host_identity::HostIdentity,
    peers: &[FleetPeerRecord],
) {
    for node in inputs {
        if let Some(remote_hid) = node.host_id.as_deref()
            && !is_self_host_label(remote_hid, self_id)
        {
            if let Some(peer) = find_peer_for_host_label(remote_hid, peers) {
                node.host_id = Some(peer.id.clone());
                node.host_name = Some(peer.name.clone());
                node.host_web_url = Some(peer.web_url.clone());
                node.host_ws_url = Some(peer.ws_url.clone());
            }
            continue;
        }
        node.host_id = Some(self_id.host_id.clone());
        node.host_name = Some(self_id.host_name.clone());
        node.host_web_url = Some(self_id.web_url.clone());
        node.host_ws_url = Some(self_id.public_url.clone());
    }
}

fn peer_node_id(peer_id: &str, raw_id: &str) -> Option<String> {
    let clean_raw = sanitize_hub_text(raw_id, 512)?;
    let clean_peer = sanitize_hub_text(peer_id, 64).unwrap_or_else(|| "peer".to_owned());
    let candidate = format!("peer:{clean_peer}:{clean_raw}");
    if candidate.chars().count() <= MAX_AGENT_HUB_NODE_ID_CHARS {
        return Some(candidate);
    }
    let digest = crate::fleet_transfer::sha256_hex(format!("{clean_peer}\0{clean_raw}").as_bytes());
    let peer_prefix: String = clean_peer.chars().take(48).collect();
    Some(format!("peer:{peer_prefix}:h:{}", &digest[..32]))
}

struct LocalRemotePlaceholder {
    expected_host: String,
    parent_ids: Vec<String>,
    reconciled: bool,
}

fn merge_remote_peer_hubs(
    local_inputs: &mut Vec<AgentHubNodeInput>,
    remote_batches: Vec<(FleetPeerRecord, AgentHubSnapshot)>,
) {
    // Map local placeholder remote DAG child `run_id` -> expected peer + parent_ids so only
    // matching non-sandbox peers can replace non-actionable placeholders, at most once.
    let mut placeholders: HashMap<String, LocalRemotePlaceholder> = HashMap::new();
    for item in local_inputs.iter() {
        if item.session_id.is_none()
            && item.kind == AgentHubNodeKind::DagChild
            && let Some(rid) = item.run_id.as_deref()
            && item.node_id == format!("run:{rid}")
            && let Some(expected_host) = item
                .host_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            placeholders.insert(
                rid.to_owned(),
                LocalRemotePlaceholder {
                    expected_host: expected_host.to_owned(),
                    parent_ids: item.parent_ids.clone(),
                    reconciled: false,
                },
            );
        }
    }

    let mut appended: Vec<AgentHubNodeInput> = Vec::new();
    for (peer, snap) in remote_batches {
        if peer.role.as_deref() == Some("sandbox") {
            continue;
        }
        for node in snap.nodes {
            if let Some(converted) = convert_remote_node(&peer, node, &mut placeholders) {
                appended.push(converted);
            }
        }
    }

    if placeholders.values().any(|ph| ph.reconciled) {
        local_inputs.retain(|item| {
            !(item.session_id.is_none()
                && item.kind == AgentHubNodeKind::DagChild
                && item.run_id.as_deref().is_some_and(|rid| {
                    item.node_id == format!("run:{rid}")
                        && placeholders.get(rid).is_some_and(|ph| ph.reconciled)
                }))
        });
    }
    local_inputs.extend(appended);
}

fn convert_remote_node(
    peer: &FleetPeerRecord,
    node: AgentHubNode,
    placeholders: &mut HashMap<String, LocalRemotePlaceholder>,
) -> Option<AgentHubNodeInput> {
    let node_id = peer_node_id(&peer.id, &node.node_id)?;
    let mut parent_ids: Vec<String> = node
        .parent_ids
        .into_iter()
        .filter_map(|p| peer_node_id(&peer.id, &p))
        .collect();
    if node.kind.is_dag()
        && let Some(rid) = node.run_id.as_deref()
        && let Some(ph) = placeholders.get_mut(rid)
        && !ph.reconciled
        && placeholder_matches_peer(&ph.expected_host, peer)
    {
        ph.reconciled = true;
        parent_ids.clone_from(&ph.parent_ids);
    }
    let actions = AgentHubAvailableActions {
        can_jump: node.actions.can_jump && node.session_id.is_some(),
        can_steer: node.actions.can_steer && node.session_id.is_some(),
        can_fork: node.actions.can_fork && node.session_id.is_some(),
        can_wake_dag: node.actions.can_wake_dag && node.run_id.is_some(),
        can_rewind_retry: node.actions.can_rewind_retry && node.run_id.is_some(),
        can_cancel: node.actions.can_cancel && (node.session_id.is_some() || node.run_id.is_some()),
    };
    Some(AgentHubNodeInput {
        node_id,
        parent_ids,
        kind: node.kind,
        status: node.status,
        title: node.title,
        subtitle: node.subtitle,
        agent_id: node.agent_id,
        session_id: node.session_id,
        run_id: node.run_id,
        host_id: Some(peer.id.clone()),
        host_name: Some(peer.name.clone()),
        host_web_url: Some(peer.web_url.clone()),
        host_ws_url: Some(peer.ws_url.clone()),
        cwd: node.cwd,
        role: node.role,
        updated_at: node.updated_at,
        telemetry: node.telemetry,
        actions,
    })
}

/// Forwards an Agent Hub POST action single-hop to a remote peer when `host_id` targets a
/// sibling host; returns `None` when the target is the local host.
pub(crate) async fn maybe_forward_hub_post<B: Serialize>(
    state: &RouterState,
    auth: &AuthPrincipal,
    headers: &HeaderMap,
    query: &HashMap<String, String>,
    host_id: Option<&str>,
    peer_path: &str,
    body: &B,
) -> Option<Response> {
    let target = host_id.map(str::trim).filter(|s| !s.is_empty())?;
    if is_self_target(state, target) {
        return None;
    }
    if let Err(err) = auth.require_json(CapabilitySet::SESSIONS.union(CapabilitySet::FLEET_EXEC)) {
        return Some(err.into_response());
    }
    if effective_fleet_hop(headers, query) >= 1 {
        return Some(
            (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "fleet forwarding hop limit exceeded" })),
            )
                .into_response(),
        );
    }
    let peer = match resolve_target_peer(state, target).await {
        Ok(p) => p,
        Err(err) => return Some(err.into_response()),
    };
    let self_id = effective_self_identity(state).host_id;
    let path_with_hop = if peer_path.contains('?') {
        format!("{peer_path}&fleet_hop=1")
    } else {
        format!("{peer_path}?fleet_hop=1")
    };
    match peer_post_json::<_, Value>(&peer, &path_with_hop, body, Some(&self_id), None).await {
        Ok((status, payload)) => {
            let code = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
            Some((code, Json(payload)).into_response())
        }
        Err(err) => Some(
            (
                StatusCode::BAD_GATEWAY,
                Json(json!({ "error": format!("remote host action failed: {err}") })),
            )
                .into_response(),
        ),
    }
}

/// Executes `wake-dag` or `rewind-retry` locally or forwards single-hop to a sibling peer.
pub(crate) async fn hub_run_action_handler(
    state: &RouterState,
    auth: &AuthPrincipal,
    headers: &HeaderMap,
    query: &HashMap<String, String>,
    req: &HubRunActionRequest,
) -> Response {
    let rid = req.run_id.trim();
    if rid.is_empty() || rid.len() > 128 {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "valid run_id is required" })),
        )
            .into_response();
    }
    let action = req.action.trim();
    if !matches!(action, "wake-dag" | "rewind-retry") {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "action must be `wake-dag` or `rewind-retry`" })),
        )
            .into_response();
    }
    let forward_body = HubRunActionRequest {
        host_id: None,
        run_id: rid.to_owned(),
        action: action.to_owned(),
    };
    if let Some(resp) = maybe_forward_hub_post(
        state,
        auth,
        headers,
        query,
        req.host_id.as_deref(),
        "/api/agent-hub/run-action",
        &forward_body,
    )
    .await
    {
        return resp;
    }
    let res = match action {
        "wake-dag" => crate::run_dag::wake_parent_dag_early(&state.runs, rid).await,
        _ => state.runs.rewind_and_retry_run(rid).await,
    };
    match res {
        Ok(run) => Json(json!({ "ok": true, "run": run })).into_response(),
        Err(err) => run_error_response(err),
    }
}

#[cfg(test)]
#[path = "fleet_agent_hub_tests.rs"]
mod tests;
