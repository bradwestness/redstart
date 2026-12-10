use std::sync::Arc;

use futures_util::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};

use crate::attention::{AttentionCounts, AttentionItem, collect_attention_inbox};
use crate::db_types::ScheduledTask;
use crate::fleet_client::{
    exchange_peer_sync, fetch_peer_attention, fetch_peer_schedules, search_peer_sessions,
};
use crate::fleet_store::{FleetPeerRecord, list_fleet_peers};
use crate::fleet_sync::{FleetSyncMergeStats, collect_local_sync_bundle, merge_remote_sync_bundle};
use crate::host_identity::{HostIdentity, current_host_identity};
use crate::server::RouterState;

pub(crate) const MAX_FLEET_CONCURRENCY: usize = 8;
const MAX_FLEET_INBOX_ITEMS: usize = 128;
const MAX_FLEET_SEARCH_HITS: usize = 60;

/// Per-host error or status entry when a peer could not be queried.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FleetHostError {
    pub host_id: String,
    pub host_name: String,
    pub error: String,
}

/// A fleet-wide "Needs Attention" item tagged with its originating host.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FleetAttentionItem {
    pub host_id: String,
    pub host_name: String,
    pub host_web_url: String,
    pub host_ws_url: String,
    pub is_self: bool,
    #[serde(flatten)]
    pub item: AttentionItem,
}

/// Aggregated Fleet-Wide Attention Inbox response (`GET /api/fleet/inbox`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FleetInboxResponse {
    pub counts: AttentionCounts,
    pub items: Vec<FleetAttentionItem>,
    pub host_count: usize,
    pub reachable_hosts: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<FleetHostError>,
}

/// A recurring scheduled task tagged with its originating host.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FleetScheduleItem {
    pub host_id: String,
    pub host_name: String,
    pub host_web_url: String,
    pub is_self: bool,
    #[serde(flatten)]
    pub task: ScheduledTask,
}

/// Aggregated Fleet-Wide Schedules response (`GET /api/fleet/schedules`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FleetSchedulesResponse {
    pub schedules: Vec<FleetScheduleItem>,
    pub host_count: usize,
    pub reachable_hosts: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<FleetHostError>,
}

/// One federated FTS5 session search hit tagged with its originating host.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FleetSearchHit {
    pub host_id: String,
    pub host_name: String,
    pub host_web_url: String,
    pub host_ws_url: String,
    pub is_self: bool,
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    pub snippet: String,
}

/// Aggregated Federated Search response (`GET /api/fleet/search`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FleetSearchResponse {
    pub query: String,
    pub hits: Vec<FleetSearchHit>,
    pub searched_hosts: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<FleetHostError>,
}

/// Outcome of peer-to-peer sync for one host.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FleetPeerSyncOutcome {
    pub host_id: String,
    pub host_name: String,
    pub ok: bool,
    pub merged_from_peer: FleetSyncMergeStats,
    pub merged_on_peer: FleetSyncMergeStats,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Aggregated Fleet Sync response (`POST /api/fleet/sync`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FleetSyncRunResponse {
    pub peers_synced: usize,
    pub peers_failed: usize,
    pub results: Vec<FleetPeerSyncOutcome>,
}

pub(crate) fn effective_self_identity(state: &RouterState) -> HostIdentity {
    let mut id = current_host_identity();
    if let Some(p) = state.app.pairing.as_ref() {
        if let Some(hid) = p.host_id.as_ref() {
            id.host_id.clone_from(hid);
        }
        if let Some(name) = p.name.as_ref() {
            id.host_name.clone_from(name);
        }
        id.public_url.clone_from(&p.url);
    }
    id
}

pub(crate) async fn all_effective_peers(state: &RouterState) -> Vec<FleetPeerRecord> {
    let self_host_id = effective_self_identity(state).host_id;
    let manual = match state.db().await {
        Some(db) => list_fleet_peers(db.pool()).await.unwrap_or_default(),
        None => Vec::new(),
    };
    let mesh = state.mesh.cached_peers().await;
    crate::mesh_registry::merge_effective_peers(manual, &mesh, &self_host_id, false)
}

pub(crate) async fn enabled_peers(state: &RouterState) -> Vec<FleetPeerRecord> {
    let self_host_id = effective_self_identity(state).host_id;
    let manual = match state.db().await {
        Some(db) => list_fleet_peers(db.pool()).await.unwrap_or_default(),
        None => Vec::new(),
    };
    let mesh = state.mesh.cached_peers().await;
    crate::mesh_registry::merge_effective_peers(manual, &mesh, &self_host_id, true)
}

/// Aggregates pending permissions, elicitations, and unread turns across self + enabled peers.
pub(crate) async fn collect_fleet_inbox(state: &RouterState) -> FleetInboxResponse {
    let identity = effective_self_identity(state);
    let local = collect_attention_inbox(state).await;
    let peers = enabled_peers(state).await;
    let host_count = 1 + peers.len();

    let mut items: Vec<FleetAttentionItem> = local
        .items
        .into_iter()
        .map(|item| FleetAttentionItem {
            host_id: identity.host_id.clone(),
            host_name: identity.host_name.clone(),
            host_web_url: identity.web_url.clone(),
            host_ws_url: identity.public_url.clone(),
            is_self: true,
            item,
        })
        .collect();

    let mut reachable_hosts = 1usize;
    let mut errors = Vec::new();
    let self_id = Arc::new(identity.host_id.clone());

    let peer_results: Vec<_> = stream::iter(peers)
        .map(|peer| {
            let sid = Arc::clone(&self_id);
            async move {
                let res = fetch_peer_attention(&peer, Some(&sid)).await;
                (peer, res)
            }
        })
        .buffer_unordered(MAX_FLEET_CONCURRENCY)
        .collect()
        .await;

    for (peer, res) in peer_results {
        let host_id = peer.host_id.clone().unwrap_or_else(|| peer.id.clone());
        match res {
            Ok(inbox) => {
                reachable_hosts += 1;
                for item in inbox.items {
                    items.push(FleetAttentionItem {
                        host_id: host_id.clone(),
                        host_name: peer.name.clone(),
                        host_web_url: peer.web_url.clone(),
                        host_ws_url: peer.ws_url.clone(),
                        is_self: false,
                        item,
                    });
                }
            }
            Err(err) => errors.push(FleetHostError {
                host_id,
                host_name: peer.name,
                error: err.to_string(),
            }),
        }
    }

    items.sort_by(|a, b| {
        a.item
            .priority
            .cmp(&b.item.priority)
            .then_with(|| b.item.created_at_ms.cmp(&a.item.created_at_ms))
            .then_with(|| a.host_name.cmp(&b.host_name))
    });
    items.truncate(MAX_FLEET_INBOX_ITEMS);

    let mut counts = AttentionCounts::default();
    for entry in &items {
        counts.total += 1;
        match entry.item.kind.as_str() {
            "permission" => counts.permissions += 1,
            "elicitation" => counts.elicitations += 1,
            "interrupted_run" => counts.interrupted_runs += 1,
            "parked_wait" => {
                counts.parked_waits += 1;
                if entry.item.priority <= 2 {
                    counts.waiting_human += 1;
                }
            }
            _ => counts.unread_turns += 1,
        }
    }

    FleetInboxResponse {
        counts,
        items,
        host_count,
        reachable_hosts,
        errors,
    }
}

/// Aggregates recurring cron schedules across self + enabled peers.
pub(crate) async fn collect_fleet_schedules(state: &RouterState) -> FleetSchedulesResponse {
    let identity = effective_self_identity(state);
    let db = state.db().await;
    let local_tasks = match db {
        Some(d) => d.list_scheduled_tasks().await.unwrap_or_default(),
        None => Vec::new(),
    };
    let peers = enabled_peers(state).await;
    let host_count = 1 + peers.len();

    let mut schedules: Vec<FleetScheduleItem> = local_tasks
        .into_iter()
        .map(|task| FleetScheduleItem {
            host_id: identity.host_id.clone(),
            host_name: identity.host_name.clone(),
            host_web_url: identity.web_url.clone(),
            is_self: true,
            task,
        })
        .collect();

    let mut reachable_hosts = 1usize;
    let mut errors = Vec::new();
    let self_id = Arc::new(identity.host_id.clone());

    let peer_results: Vec<_> = stream::iter(peers)
        .map(|peer| {
            let sid = Arc::clone(&self_id);
            async move {
                let res = fetch_peer_schedules(&peer, Some(&sid)).await;
                (peer, res)
            }
        })
        .buffer_unordered(MAX_FLEET_CONCURRENCY)
        .collect()
        .await;

    for (peer, res) in peer_results {
        let host_id = peer.host_id.clone().unwrap_or_else(|| peer.id.clone());
        match res {
            Ok(tasks) => {
                reachable_hosts += 1;
                for task in tasks {
                    schedules.push(FleetScheduleItem {
                        host_id: host_id.clone(),
                        host_name: peer.name.clone(),
                        host_web_url: peer.web_url.clone(),
                        is_self: false,
                        task,
                    });
                }
            }
            Err(err) => errors.push(FleetHostError {
                host_id,
                host_name: peer.name,
                error: err.to_string(),
            }),
        }
    }

    schedules.sort_by(|a, b| {
        b.task
            .enabled
            .cmp(&a.task.enabled)
            .then_with(|| a.host_name.cmp(&b.host_name))
            .then_with(|| a.task.name.cmp(&b.task.name))
    });

    FleetSchedulesResponse {
        schedules,
        host_count,
        reachable_hosts,
        errors,
    }
}

/// Federated FTS5 session transcript search across self + enabled peers.
pub(crate) async fn collect_fleet_search(
    state: &RouterState,
    query: &str,
    limit_per_host: usize,
) -> FleetSearchResponse {
    let trimmed = query.trim();
    if trimmed.len() < 2 {
        return FleetSearchResponse {
            query: trimmed.to_owned(),
            hits: Vec::new(),
            searched_hosts: 0,
            errors: Vec::new(),
        };
    }

    let identity = effective_self_identity(state);
    let db = state.db().await;
    let per_host = limit_per_host.clamp(1, 25);

    let mut hits = Vec::new();
    let mut searched_hosts = 1usize;
    let mut errors = Vec::new();

    if let Some(d) = db
        && let Ok(local_hits) = d
            .search(trimmed, i64::try_from(per_host).unwrap_or(10))
            .await
    {
        let metas = d.list_meta().await.unwrap_or_default();
        for h in local_hits {
            let meta = metas.iter().find(|m| m.session_id == h.session_id);
            hits.push(FleetSearchHit {
                host_id: identity.host_id.clone(),
                host_name: identity.host_name.clone(),
                host_web_url: identity.web_url.clone(),
                host_ws_url: identity.public_url.clone(),
                is_self: true,
                session_id: h.session_id,
                agent_id: h.agent_id.or_else(|| meta.and_then(|m| m.agent_id.clone())),
                session_title: meta.and_then(|m| m.title.clone()),
                cwd: meta.and_then(|m| m.cwd.clone()),
                snippet: h.snippet,
            });
        }
    }

    let peers = enabled_peers(state).await;
    let self_id = Arc::new(identity.host_id.clone());
    let query_owned = trimmed.to_owned();

    let peer_results: Vec<_> = stream::iter(peers)
        .map(|peer| {
            let sid = Arc::clone(&self_id);
            let q = query_owned.clone();
            async move {
                let res = search_peer_sessions(&peer, &q, per_host, Some(&sid)).await;
                (peer, res)
            }
        })
        .buffer_unordered(MAX_FLEET_CONCURRENCY)
        .collect()
        .await;

    for (peer, res) in peer_results {
        let host_id = peer.host_id.clone().unwrap_or_else(|| peer.id.clone());
        match res {
            Ok(remote_hits) => {
                searched_hosts += 1;
                for h in remote_hits {
                    hits.push(FleetSearchHit {
                        host_id: host_id.clone(),
                        host_name: peer.name.clone(),
                        host_web_url: peer.web_url.clone(),
                        host_ws_url: peer.ws_url.clone(),
                        is_self: false,
                        session_id: h.session_id,
                        agent_id: h.agent_id,
                        session_title: None,
                        cwd: None,
                        snippet: h.snippet,
                    });
                }
            }
            Err(err) => errors.push(FleetHostError {
                host_id,
                host_name: peer.name,
                error: err.to_string(),
            }),
        }
    }

    hits.truncate(MAX_FLEET_SEARCH_HITS);

    FleetSearchResponse {
        query: trimmed.to_owned(),
        hits,
        searched_hosts,
        errors,
    }
}

/// Runs bidirectional LWW sync against all enabled trusted peers.
pub(crate) async fn run_fleet_sync(state: &RouterState) -> anyhow::Result<FleetSyncRunResponse> {
    let db = state
        .db()
        .await
        .ok_or_else(|| anyhow::anyhow!("database unavailable"))?;
    let identity = effective_self_identity(state);
    // Never push local global memories/bookmarks/prefs to untrusted sandbox peers or merge
    // untrusted sync bundles/tombstones back from them.
    let peers: Vec<FleetPeerRecord> = enabled_peers(state)
        .await
        .into_iter()
        .filter(|p| p.role.as_deref() != Some("sandbox"))
        .collect();
    let mut results = Vec::with_capacity(peers.len());
    let mut peers_synced = 0usize;
    let mut peers_failed = 0usize;

    for peer in peers {
        let host_id = peer.host_id.clone().unwrap_or_else(|| peer.id.clone());
        let local_bundle = collect_local_sync_bundle(db, &identity.host_id).await?;
        match exchange_peer_sync(&peer, &local_bundle, Some(&identity.host_id)).await {
            Ok(resp) => match merge_remote_sync_bundle(db, &resp.bundle).await {
                Ok(local_merged) => {
                    peers_synced += 1;
                    results.push(FleetPeerSyncOutcome {
                        host_id,
                        host_name: peer.name,
                        ok: true,
                        merged_from_peer: local_merged,
                        merged_on_peer: resp.merged,
                        error: None,
                    });
                }
                Err(err) => {
                    peers_failed += 1;
                    results.push(FleetPeerSyncOutcome {
                        host_id,
                        host_name: peer.name,
                        ok: false,
                        merged_from_peer: FleetSyncMergeStats::default(),
                        merged_on_peer: resp.merged,
                        error: Some(err.to_string()),
                    });
                }
            },
            Err(err) => {
                peers_failed += 1;
                results.push(FleetPeerSyncOutcome {
                    host_id,
                    host_name: peer.name,
                    ok: false,
                    merged_from_peer: FleetSyncMergeStats::default(),
                    merged_on_peer: FleetSyncMergeStats::default(),
                    error: Some(err.to_string()),
                });
            }
        }
    }

    Ok(FleetSyncRunResponse {
        peers_synced,
        peers_failed,
        results,
    })
}
