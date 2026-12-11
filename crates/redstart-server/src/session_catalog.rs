use axum::Router;
use axum::extract::{DefaultBodyLimit, Path as AxumPath, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json};
use axum::routing::{get, post};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tracing::warn;

use crate::agent::{ActiveTurnInfo, AgentHandle};
use crate::agent_list_fanout::{
    collect_cwd_hints_for_agent, execute_session_list_fanout, plan_session_list_fanout_async,
};
use crate::auth::RequestAuth;
use crate::db_types::{PersistedSessionEvent, SessionMeta};
use crate::registry::AgentActiveTurn;
use crate::server::RouterState;
use crate::session_list_paging::ListPagingLimits;
use crate::session_omp_enrich::{
    OmpDiskSnapshot, SessionMetaEnrichment, collect_omp_disk_snapshot, enrich_and_fold_catalog,
    extract_upstream_session_meta, is_omp_agent_id,
};

const CATALOG_RPC_TIMEOUT: Duration = Duration::from_secs(10);
static CATALOG_RPC_COUNTER: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Serialize)]
pub struct CatalogSessionEntry {
    pub session_id: String,
    pub title: Option<String>,
    pub cwd: Option<String>,
    pub updated_at: i64,
    pub pinned: bool,
    pub archived: bool,
    pub active_turn: Option<AgentActiveTurn>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_role: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live_state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision_count: Option<u32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionCatalogResponse {
    pub agent_id: String,
    pub sessions: Vec<CatalogSessionEntry>,
    pub active_turns: Vec<AgentActiveTurn>,
}

/// Builds the Axum sub-router for host session catalog, legacy history, and active-turn APIs.
pub(crate) fn routes() -> Router<RouterState> {
    let create_route = Router::new()
        .route(
            "/api/sessions/create",
            post(crate::session_create::create_session_handler),
        )
        .route(
            "/acp/api/sessions/create",
            post(crate::session_create::create_session_handler),
        )
        .layer(DefaultBodyLimit::max(16 * 1024));

    Router::new()
        .route("/api/sessions", get(session_catalog_handler))
        .route("/acp/api/sessions", get(session_catalog_handler))
        .route(
            "/api/sessions/all",
            get(crate::fleet_sessions::host_all_sessions_handler),
        )
        .route(
            "/acp/api/sessions/all",
            get(crate::fleet_sessions::host_all_sessions_handler),
        )
        .route("/api/active-turns", get(active_turns_handler))
        .route("/acp/api/active-turns", get(active_turns_handler))
        .route("/api/sessions/{id}/history", get(session_history_handler))
        .route(
            "/acp/api/sessions/{id}/history",
            get(session_history_handler),
        )
        .merge(create_route)
}

pub(crate) fn next_catalog_seq() -> u64 {
    CATALOG_RPC_COUNTER.fetch_add(1, Ordering::Relaxed)
}

/// Ensures `agent` has completed ACP `initialize` before sending server-initiated RPCs.
pub(crate) async fn ensure_agent_initialized(agent: &AgentHandle, id_prefix: &str) -> bool {
    let seq = next_catalog_seq();
    let init_id = format!("{id_prefix}-init-{seq}");
    let init_req = crate::agent_rpc_waiter::build_host_initialize_request(&init_id);
    if agent
        .try_handle_initialize_coalesced(&init_req)
        .await
        .is_some()
    {
        return true;
    }
    let mut guard = agent.guard_pending_init(init_id.clone());
    if let Ok(v) = agent
        .call_internal_rpc(&init_id, init_req, CATALOG_RPC_TIMEOUT)
        .await
    {
        guard.disarm();
        v.get("error").is_none_or(Value::is_null)
    } else {
        false
    }
}

/// Lists an agent's raw `session/list` records (fanout-merged or `nextCursor`-paginated within
/// `limits`, whose total budget starts with the first `session/list` request).
pub(crate) async fn fetch_agent_session_list(
    state: &RouterState,
    agent_id: &str,
    agent: &AgentHandle,
    limits: ListPagingLimits,
) -> Vec<Value> {
    if !ensure_agent_initialized(agent, "rs-cat").await {
        return Vec::new();
    }
    let seq = next_catalog_seq();
    let req_id = format!("rs-cat-list-{seq}");
    let list_req = json!({
        "jsonrpc": "2.0",
        "id": req_id,
        "method": "session/list",
        "params": {}
    })
    .to_string();

    if agent.is_per_cwd_lister() {
        let hints = collect_cwd_hints_for_agent(&state.db, Some(agent_id)).await;
        if let Some((fanout_id, extra_cwds)) =
            plan_session_list_fanout_async(agent, &list_req, hints).await
            && let Some(merged_line) =
                execute_session_list_fanout(agent, fanout_id, extra_cwds).await
            && let Ok(val) = serde_json::from_str::<Value>(&merged_line)
        {
            return val
                .get("result")
                .and_then(|r| r.get("sessions"))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
        }
    }

    let started = tokio::time::Instant::now();
    let sessions = match agent
        .call_internal_rpc(&req_id, list_req, CATALOG_RPC_TIMEOUT)
        .await
    {
        Ok(first) => {
            crate::session_list_paging::fetch_remaining_pages(agent, first, started, limits).await
        }
        Err(_) => Vec::new(),
    };
    if sessions.is_empty() && crate::session_disk_catalog::is_gemini_agent_id(agent_id) {
        let disk_sessions = crate::session_disk_catalog::collect_gemini_disk_sessions_async().await;
        agent.observe_session_list_entries(&disk_sessions);
        return disk_sessions;
    }
    sessions
}

fn parse_epoch_secs(val: Option<&Value>) -> Option<i64> {
    let v = val?;
    if let Some(n) = v.as_i64() {
        return Some(if n > 1_000_000_000_000 { n / 1000 } else { n });
    }
    if let Some(s) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
        if let Ok(n) = s.parse::<i64>() {
            return Some(if n > 1_000_000_000_000 { n / 1000 } else { n });
        }
        if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s) {
            return Some(dt.timestamp());
        }
    }
    None
}

/// Merges raw ACP `session/list` records with persisted SQLite metadata, live active turns,
/// ACP v2-aligned `_meta` enrichment, subagent filtering, and revision family folding.
#[must_use]
pub fn merge_session_catalog(
    raw_sessions: &[Value],
    meta_list: &[SessionMeta],
    active_turns: &[AgentActiveTurn],
) -> Vec<CatalogSessionEntry> {
    let empty_loaded = HashSet::new();
    merge_and_enrich_session_catalog(raw_sessions, meta_list, active_turns, &empty_loaded, None)
}

/// Full catalog merge including loaded-session ownership and optional `omp` host enrichment.
#[must_use]
pub fn merge_and_enrich_session_catalog<S: std::hash::BuildHasher>(
    raw_sessions: &[Value],
    meta_list: &[SessionMeta],
    active_turns: &[AgentActiveTurn],
    loaded_sessions: &HashSet<String, S>,
    omp_disk: Option<&OmpDiskSnapshot>,
) -> Vec<CatalogSessionEntry> {
    let meta_by_id: HashMap<&str, &SessionMeta> = meta_list
        .iter()
        .map(|m| (m.session_id.as_str(), m))
        .collect();
    let turn_by_id: HashMap<&str, &AgentActiveTurn> = active_turns
        .iter()
        .map(|t| (t.session_id.as_str(), t))
        .collect();

    let mut raw_meta_by_id: HashMap<String, SessionMetaEnrichment> =
        HashMap::with_capacity(raw_sessions.len());
    let mut indexed: Vec<(usize, CatalogSessionEntry)> = Vec::with_capacity(raw_sessions.len());
    for (idx, item) in raw_sessions.iter().enumerate() {
        let Some(sid) = item
            .get("sessionId")
            .or_else(|| item.get("id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        raw_meta_by_id.insert(sid.to_owned(), extract_upstream_session_meta(item));
        let meta = meta_by_id.get(sid).copied();
        let acp_title = item
            .get("title")
            .and_then(Value::as_str)
            .and_then(redstart_protocol::sanitize_session_title);
        let meta_title = meta
            .and_then(|m| m.title.as_deref())
            .and_then(redstart_protocol::sanitize_session_title);
        let title = meta_title.or(acp_title);

        let acp_cwd = item
            .get("cwd")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let meta_cwd = meta
            .and_then(|m| m.cwd.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let cwd = acp_cwd.or(meta_cwd);

        let acp_ts = parse_epoch_secs(
            item.get("updatedAt")
                .or_else(|| item.get("updated_at"))
                .or_else(|| item.get("createdAt"))
                .or_else(|| item.get("created_at")),
        )
        .unwrap_or(0);
        let meta_ts = meta.map_or(0, |m| m.updated_at);
        let updated_at = acp_ts.max(meta_ts);

        indexed.push((
            idx,
            CatalogSessionEntry {
                session_id: sid.to_owned(),
                title,
                cwd,
                updated_at,
                pinned: meta.is_some_and(|m| m.pinned),
                archived: meta.is_some_and(|m| m.archived),
                active_turn: turn_by_id.get(sid).copied().cloned(),
                session_role: None,
                parent_session_id: None,
                live_state: None,
                message_count: None,
                revision_count: None,
            },
        ));
    }

    indexed.sort_by(|(idx_a, a), (idx_b, b)| {
        b.pinned
            .cmp(&a.pinned)
            .then_with(|| b.updated_at.cmp(&a.updated_at))
            .then_with(|| idx_a.cmp(idx_b))
    });

    let base: Vec<CatalogSessionEntry> = indexed.into_iter().map(|(_, entry)| entry).collect();
    let mut enriched = enrich_and_fold_catalog(base, &raw_meta_by_id, loaded_sessions, omp_disk);
    crate::session_omp_enrich::sort_catalog_entries(&mut enriched);
    enriched
}

async fn session_catalog_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !auth.is_authenticated() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let requested_agent = query
        .get("agent")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());
    let (agent_id, agent_handle) = if let Some(id) = requested_agent {
        let Some(handle) = state.app.registry.get_or_spawn(id) else {
            return (StatusCode::NOT_FOUND, format!("Unknown ACP agent `{id}`")).into_response();
        };
        (id.to_owned(), handle)
    } else {
        let default_id = state.app.registry.list_agents().default;
        (default_id, state.app.registry.default_agent())
    };

    let raw_sessions =
        fetch_agent_session_list(&state, &agent_id, &agent_handle, ListPagingLimits::CATALOG).await;
    let meta_list = if let Some(db) = state.db().await {
        match db.list_meta().await {
            Ok(list) => list,
            Err(err) => {
                warn!(error = %err, "Failed loading session metadata for catalog");
                Vec::new()
            }
        }
    } else {
        Vec::new()
    };
    let active_turns = state.app.registry.active_turns();
    let agent_active_turns: Vec<AgentActiveTurn> = active_turns
        .iter()
        .filter(|t| t.agent_id == agent_id)
        .cloned()
        .collect();
    let loaded_sessions: HashSet<String> = agent_handle
        .interactive()
        .loaded_sessions_except("")
        .into_iter()
        .collect();
    let omp_disk = if is_omp_agent_id(&agent_id) {
        let session_ids: Vec<String> = raw_sessions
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
        tokio::task::spawn_blocking(move || collect_omp_disk_snapshot(&session_ids))
            .await
            .ok()
    } else {
        None
    };
    let mut sessions = merge_and_enrich_session_catalog(
        &raw_sessions,
        &meta_list,
        &agent_active_turns,
        &loaded_sessions,
        omp_disk.as_ref(),
    );
    if let Some(db) = state.db().await {
        let auto_days = crate::session_auto_archive::load_auto_archive_days(db).await;
        crate::session_auto_archive::apply_auto_archive_cutoff(
            &mut sessions,
            auto_days,
            crate::db::now_epoch_secs(),
        );
    }

    Json(SessionCatalogResponse {
        agent_id,
        sessions,
        active_turns,
    })
    .into_response()
}

#[derive(Debug, Serialize)]
struct SessionHistoryResponse {
    session_id: String,
    items: Vec<PersistedSessionEvent>,
    plan_json: Option<String>,
    active_turn: Option<ActiveTurnInfo>,
}

async fn session_history_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    AxumPath(session_id): AxumPath<String>,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !auth.is_authenticated() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(db) = state.db().await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let limit = query
        .get("limit")
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(500);
    let all_events = match db.list_session_events(&session_id, limit).await {
        Ok(list) => list,
        Err(err) => return (StatusCode::INTERNAL_SERVER_ERROR, err.to_string()).into_response(),
    };
    let plan_json = db.latest_plan_json(&session_id).await.ok().flatten();
    let items: Vec<PersistedSessionEvent> = all_events
        .into_iter()
        .filter(|ev| ev.kind != "plan")
        .collect();
    let requested_agent = query
        .get("agent")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());
    let active_turn = state
        .app
        .registry
        .active_turns()
        .into_iter()
        .find(|t| t.session_id == session_id && requested_agent.is_none_or(|aid| t.agent_id == aid))
        .map(|t| ActiveTurnInfo {
            session_id: t.session_id,
            label: t.label,
            started_at: t.started_at,
        });
    Json(SessionHistoryResponse {
        session_id,
        items,
        plan_json,
        active_turn,
    })
    .into_response()
}

async fn active_turns_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
) -> impl IntoResponse {
    if !auth.is_authenticated() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    Json(state.app.registry.active_turns()).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_meta_active_turns_and_sorts_live_then_pinned_then_recent() {
        let raw = vec![
            json!({"sessionId": "s1", "title": "Older", "cwd": "/a", "updatedAt": "2026-01-01T00:00:00Z"}),
            json!({"sessionId": "s2", "title": "Newer", "cwd": "/b", "updatedAt": "2026-06-01T00:00:00Z"}),
            json!({"sessionId": "s3", "title": "Pinned", "cwd": "/c", "updatedAt": "2025-01-01T00:00:00Z"}),
        ];
        let meta = vec![
            SessionMeta {
                session_id: "s3".to_owned(),
                pinned: true,
                archived: false,
                title: Some("Custom Pinned".to_owned()),
                cwd: None,
                updated_at: 100,
                agent_id: None,
            },
            SessionMeta {
                session_id: "s1".to_owned(),
                pinned: false,
                archived: true,
                title: None,
                cwd: None,
                updated_at: 200,
                agent_id: None,
            },
        ];
        let turns = vec![AgentActiveTurn {
            agent_id: "agy".to_owned(),
            session_id: "s2".to_owned(),
            label: "Thinking…".to_owned(),
            started_at: 500,
        }];

        let merged = merge_session_catalog(&raw, &meta, &turns);
        assert_eq!(merged.len(), 3);
        assert_eq!(merged[0].session_id, "s2");
        assert_eq!(
            merged[0].active_turn.as_ref().map(|t| t.label.as_str()),
            Some("Thinking…")
        );
        assert_eq!(merged[1].session_id, "s3");
        assert!(merged[1].pinned);
        assert_eq!(merged[1].title.as_deref(), Some("Custom Pinned"));
        assert_eq!(merged[2].session_id, "s1");
        assert!(merged[2].archived);
    }
}
