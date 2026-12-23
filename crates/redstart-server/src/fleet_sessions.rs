//! Unified single-host and cross-host session catalog (`GET /api/sessions/all`,
//! `POST /api/sessions/create`, `GET /api/fleet/sessions`).

use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json};
use futures_util::stream::{self, StreamExt};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::time::Duration;
use tracing::warn;

use crate::auth::{CapabilitySet, RequestAuth};
use crate::db_types::SessionMeta;
use crate::fleet_aggregate::{
    FleetHostError, MAX_FLEET_CONCURRENCY, effective_self_identity, enabled_peers,
};
use crate::fleet_client::{peer_endpoint_url, peer_headers, peer_http_client, read_bounded_bytes};
pub use crate::fleet_sessions_types::{
    CreateSessionRequest, CreateSessionResponse, FleetSessionAgentSummary, FleetSessionHostSummary,
    FleetSessionsResponse, HostAgentSessionEntry, HostAllSessionsResponse, UnifiedSessionItem,
};
use crate::fleet_sessions_types::{
    RunningAgentCatalog, entry_from_catalog, sort_host_entries, sort_unified_sessions,
};
use crate::fleet_store::FleetPeerRecord;
use crate::mcp_fleet::parse_fleet_hop;
use crate::server::RouterState;
use crate::session_catalog::{fetch_agent_session_list, merge_and_enrich_session_catalog};
use crate::session_list_paging::ListPagingLimits;
use crate::session_omp_disk::collect_omp_disk_snapshot;
use crate::session_omp_enrich::is_omp_agent_id;

const DEFAULT_SESSION_LIMIT: usize = 30;
const MAX_SESSION_LIMIT: usize = 80;
const PEER_SESSIONS_TIMEOUT: Duration = Duration::from_secs(4);
const MAX_PEER_SESSIONS_BYTES: usize = 512 * 1024;
fn parse_limit(query: &HashMap<String, String>) -> usize {
    query
        .get("limit")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(DEFAULT_SESSION_LIMIT)
        .clamp(1, MAX_SESSION_LIMIT)
}

fn parse_include_archived(query: &HashMap<String, String>) -> bool {
    query
        .get("include_archived")
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
}

/// Collects sessions across all configured agents on THIS host without cold-spawning idle agents.
#[allow(clippy::too_many_lines)]
pub(crate) async fn collect_host_all_sessions(
    state: &RouterState,
    limit: usize,
    include_archived: bool,
) -> HostAllSessionsResponse {
    let catalog_rev = state.app.registry.catalog_rev().current();
    let self_id = effective_self_identity(state);
    let catalog = state.app.registry.list_agents();
    let default_agent_id = catalog.default.clone();
    let label_by_id: HashMap<String, String> = catalog
        .agents
        .iter()
        .map(|a| (a.id.clone(), a.label.clone()))
        .collect();

    let (meta_list, auto_archive_days): (Vec<SessionMeta>, u32) = match state.db().await {
        Some(db) => {
            let meta = db.list_meta().await.unwrap_or_else(|err| {
                warn!(error = %err, "Failed loading session_meta for unified catalog");
                Vec::new()
            });
            let days = crate::session_auto_archive::load_auto_archive_days(db).await;
            (meta, days)
        }
        None => (Vec::new(), 0),
    };
    let now_secs = crate::db::now_epoch_secs();
    let auto_cutoff = if auto_archive_days > 0 {
        Some(now_secs.saturating_sub(i64::from(auto_archive_days) * 86_400))
    } else {
        None
    };
    let all_active_turns = state.app.registry.active_turns();
    let paging = ListPagingLimits::fleet(limit);
    let running_handles = state.app.registry.running_handles_with_labels();

    let mut entries: Vec<HostAgentSessionEntry> = Vec::new();
    let mut seen_keys: HashSet<(String, String)> = HashSet::new();
    let mut seen_session_ids: HashSet<String> = HashSet::new();

    let running_results: Vec<RunningAgentCatalog> = stream::iter(running_handles)
        .map(|(agent_id, agent_label, handle)| {
            let state = state.clone();
            let meta_list = meta_list.clone();
            async move {
                let mut raw = fetch_agent_session_list(&state, &agent_id, &handle, paging).await;
                let snap = handle.session_snapshot();
                let turns = crate::agent_session_snapshot::snapshot_active_turns_for_agent(
                    &agent_id, &snap,
                );
                crate::agent_live_empty::append_missing_live_empty_raw_sessions(
                    &mut raw,
                    &snap.live_empty_user,
                );
                let raw_ids: Vec<String> = raw
                    .iter()
                    .filter_map(|item| {
                        item.get("sessionId")
                            .or_else(|| item.get("id"))
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned)
                    })
                    .collect();
                let hidden_ids: Vec<String> = snap.live_empty_hidden_ids.iter().cloned().collect();
                let mut loaded: HashSet<String> = (*snap.loaded_sessions).clone();
                for sid in &hidden_ids {
                    loaded.remove(sid);
                }
                let omp_disk = if is_omp_agent_id(&agent_id) {
                    let sids = raw_ids.clone();
                    tokio::task::spawn_blocking(move || collect_omp_disk_snapshot(&sids))
                        .await
                        .ok()
                } else {
                    None
                };
                let mut merged = merge_and_enrich_session_catalog(
                    &raw,
                    &meta_list,
                    &turns,
                    &loaded,
                    omp_disk.as_ref(),
                );
                crate::session_claude_disk::filter_claude_sessions_if_applicable(
                    &agent_id,
                    &mut merged,
                )
                .await;
                crate::session_auto_archive::apply_auto_archive_cutoff(
                    &mut merged,
                    auto_archive_days,
                    now_secs,
                );
                RunningAgentCatalog {
                    agent_id,
                    agent_label,
                    raw_ids,
                    hidden_ids,
                    loaded,
                    merged,
                }
            }
        })
        .buffer_unordered(4)
        .collect()
        .await;

    let mut loaded_by_agent: HashMap<String, HashSet<String>> = HashMap::new();
    for RunningAgentCatalog {
        agent_id,
        agent_label,
        raw_ids,
        hidden_ids,
        loaded,
        merged,
    } in running_results
    {
        // Record ALL raw session IDs (including filtered subagents and folded revisions) and
        // hidden internal background empty sessions so the SQLite `meta_list` fallback never
        // resurrects hidden or superseded sessions.
        seen_session_ids.extend(raw_ids);
        seen_session_ids.extend(hidden_ids);
        loaded_by_agent.insert(agent_id.clone(), loaded);
        for item in merged {
            if !include_archived && item.archived {
                continue;
            }
            seen_session_ids.insert(item.session_id.clone());
            if seen_keys.insert((agent_id.clone(), item.session_id.clone())) {
                entries.push(entry_from_catalog(&agent_id, &agent_label, item));
            }
        }
    }

    for meta in &meta_list {
        if seen_session_ids.contains(&meta.session_id) {
            continue;
        }
        let active_turn = all_active_turns
            .iter()
            .find(|t| t.session_id == meta.session_id)
            .cloned();
        let agent_id = meta
            .agent_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && label_by_id.contains_key(*s))
            .unwrap_or(default_agent_id.as_str())
            .to_owned();
        let agent_turn = active_turn.filter(|t| t.agent_id == agent_id);
        let live_state = if agent_turn.is_some() {
            Some("active_turn".to_owned())
        } else if loaded_by_agent
            .get(&agent_id)
            .is_some_and(|set| set.contains(&meta.session_id))
        {
            Some("live_local".to_owned())
        } else {
            None
        };
        let effective_archived = meta.archived
            || auto_cutoff.is_some_and(|cutoff| {
                crate::session_auto_archive::is_entry_auto_archivable(
                    meta.pinned,
                    meta.archived,
                    agent_turn.is_some(),
                    live_state.as_deref(),
                    meta.updated_at,
                    cutoff,
                )
            });
        if !include_archived && effective_archived {
            continue;
        }
        let agent_label = label_by_id
            .get(&agent_id)
            .cloned()
            .unwrap_or_else(|| agent_id.clone());
        if !seen_keys.insert((agent_id.clone(), meta.session_id.clone())) {
            continue;
        }
        entries.push(HostAgentSessionEntry {
            agent_id,
            agent_label,
            session_id: meta.session_id.clone(),
            title: meta.title.clone(),
            cwd: meta.cwd.clone(),
            updated_at: meta.updated_at,
            pinned: meta.pinned,
            archived: effective_archived,
            active_turn: agent_turn,
            live_state,
            message_count: None,
            revision_count: None,
        });
    }

    sort_host_entries(&mut entries);
    entries.truncate(limit);

    HostAllSessionsResponse {
        host_id: self_id.host_id,
        host_name: self_id.host_name,
        default_agent_id,
        catalog_rev,
        sessions: entries,
    }
}

/// `GET /api/sessions/all` — single-host unified recent sessions across all configured agents.
pub(crate) async fn host_all_sessions_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if let Err(err) = auth.require_json(CapabilitySet::SESSIONS) {
        return err.into_response();
    }
    let resp =
        collect_host_all_sessions(&state, parse_limit(&query), parse_include_archived(&query))
            .await;
    Json(resp).into_response()
}

async fn fetch_peer_sessions(
    peer: &FleetPeerRecord,
    limit: usize,
    include_archived: bool,
    self_host_id: &str,
) -> Result<HostAllSessionsResponse, String> {
    let archived_flag = if include_archived { "true" } else { "false" };
    let path = format!("/api/sessions/all?limit={limit}&include_archived={archived_flag}");
    let url = peer_endpoint_url(peer, &path).map_err(|e| e.to_string())?;
    let mut headers = peer_headers(peer, Some(self_host_id)).map_err(|e| e.to_string())?;
    if let Ok(v) = reqwest::header::HeaderValue::from_str("1") {
        headers.insert("x-redstart-fleet-hop", v);
    }
    let resp = peer_http_client()
        .get(&url)
        .headers(headers)
        .timeout(PEER_SESSIONS_TIMEOUT)
        .send()
        .await
        .map_err(|e| format!("request failed: {e}"))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(format!("peer returned HTTP {status}"));
    }
    let bytes = read_bounded_bytes(resp, MAX_PEER_SESSIONS_BYTES)
        .await
        .map_err(|e| e.to_string())?;
    serde_json::from_slice::<HostAllSessionsResponse>(&bytes)
        .map_err(|e| format!("invalid peer sessions payload: {e}"))
}
#[allow(clippy::too_many_arguments)]
fn push_unified(
    out: &mut Vec<UnifiedSessionItem>,
    agent_map: &mut HashMap<String, String>,
    host_id: &str,
    host_name: &str,
    host_web_url: &str,
    host_ws_url: &str,
    is_self: bool,
    entries: Vec<HostAgentSessionEntry>,
) {
    for e in entries {
        if !e.agent_id.starts_with("remote_") {
            agent_map
                .entry(e.agent_id.clone())
                .or_insert_with(|| e.agent_label.clone());
        }
        out.push(UnifiedSessionItem {
            host_id: host_id.to_owned(),
            host_name: host_name.to_owned(),
            host_web_url: host_web_url.to_owned(),
            host_ws_url: host_ws_url.to_owned(),
            is_self,
            agent_id: e.agent_id,
            agent_label: e.agent_label,
            session_id: e.session_id,
            title: e.title,
            cwd: e.cwd,
            updated_at: e.updated_at,
            pinned: e.pinned,
            archived: e.archived,
            active_turn: e.active_turn,
            live_state: e.live_state,
            message_count: e.message_count,
            revision_count: e.revision_count,
        });
    }
}

/// `GET /api/fleet/sessions` — aggregated recent sessions across self + enabled sibling hosts.
#[allow(clippy::too_many_lines)]
pub(crate) async fn fleet_sessions_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if let Err(err) = auth.require_json(CapabilitySet::FLEET_READ.union(CapabilitySet::SESSIONS)) {
        return err.into_response();
    }
    if parse_fleet_hop(&headers) >= 1 {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "fleet session fan-out is single-hop only" })),
        )
            .into_response();
    }

    let limit = parse_limit(&query);
    let include_archived = parse_include_archived(&query);
    let per_host_limit = limit.min(30);
    let self_id = effective_self_identity(&state);
    let peers: Vec<FleetPeerRecord> = enabled_peers(&state)
        .await
        .into_iter()
        .filter(|p| p.role.as_deref() != Some("sandbox"))
        .collect();

    let (local_res, peer_results) = tokio::join!(
        collect_host_all_sessions(&state, per_host_limit, include_archived),
        async {
            let sid = self_id.host_id.clone();
            stream::iter(peers.iter().cloned())
                .map(|peer| {
                    let sid = sid.clone();
                    async move {
                        let res =
                            fetch_peer_sessions(&peer, per_host_limit, include_archived, &sid)
                                .await;
                        (peer, res)
                    }
                })
                .buffer_unordered(MAX_FLEET_CONCURRENCY)
                .collect::<Vec<_>>()
                .await
        }
    );

    let mut sessions: Vec<UnifiedSessionItem> = Vec::new();
    let mut hosts = vec![FleetSessionHostSummary {
        host_id: self_id.host_id.clone(),
        host_name: self_id.host_name.clone(),
        is_self: true,
        reachable: true,
    }];
    let mut agent_map: HashMap<String, String> = state
        .app
        .registry
        .list_agents()
        .agents
        .into_iter()
        .filter(|a| a.remote_host_id.is_none() && !a.id.starts_with("remote_"))
        .map(|a| (a.id, a.label))
        .collect();
    let mut errors: Vec<FleetHostError> = Vec::new();
    let mut reachable_hosts = 1_usize;

    push_unified(
        &mut sessions,
        &mut agent_map,
        &self_id.host_id,
        &self_id.host_name,
        &self_id.web_url,
        &self_id.public_url,
        true,
        local_res.sessions,
    );

    for (peer, outcome) in peer_results {
        let host_id = peer.host_id.clone().unwrap_or_else(|| peer.id.clone());
        match outcome {
            Ok(payload) => {
                reachable_hosts += 1;
                hosts.push(FleetSessionHostSummary {
                    host_id: host_id.clone(),
                    host_name: peer.name.clone(),
                    is_self: false,
                    reachable: true,
                });
                push_unified(
                    &mut sessions,
                    &mut agent_map,
                    &host_id,
                    &peer.name,
                    &peer.web_url,
                    &peer.ws_url,
                    false,
                    payload.sessions,
                );
            }
            Err(err) => {
                hosts.push(FleetSessionHostSummary {
                    host_id: host_id.clone(),
                    host_name: peer.name.clone(),
                    is_self: false,
                    reachable: false,
                });
                errors.push(FleetHostError {
                    host_id,
                    host_name: peer.name,
                    error: err,
                });
            }
        }
    }

    sort_unified_sessions(&mut sessions);
    sessions.truncate(limit);

    let mut agents: Vec<FleetSessionAgentSummary> = agent_map
        .into_iter()
        .map(|(id, label)| FleetSessionAgentSummary { id, label })
        .collect();
    agents.sort_by_key(|a| a.label.to_lowercase());

    let host_count = hosts.len();
    Json(FleetSessionsResponse {
        self_host_id: self_id.host_id,
        self_host_name: self_id.host_name,
        catalog_rev: local_res.catalog_rev,
        host_count,
        reachable_hosts,
        has_multiple_hosts: host_count > 1,
        hosts,
        agents,
        sessions,
        errors,
    })
    .into_response()
}
