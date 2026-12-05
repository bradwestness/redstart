use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::get;
use axum::{Json, Router};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::broadcast;
use tracing::warn;

use crate::agent::{ActiveTurnInfo, AgentHandle};
use crate::agent_list_fanout::{collect_cwd_hints, execute_session_list_fanout};
use crate::db_types::{PersistedSessionEvent, SessionMeta};
use crate::registry::AgentActiveTurn;
use crate::server::{RouterState, is_authorized};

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
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionCatalogResponse {
    pub agent_id: String,
    pub sessions: Vec<CatalogSessionEntry>,
    pub active_turns: Vec<AgentActiveTurn>,
}

/// Builds the Axum sub-router for host session catalog, legacy history, and active-turn APIs.
pub(crate) fn routes() -> Router<RouterState> {
    Router::new()
        .route("/api/sessions", get(session_catalog_handler))
        .route("/acp/api/sessions", get(session_catalog_handler))
        .route("/api/active-turns", get(active_turns_handler))
        .route("/acp/api/active-turns", get(active_turns_handler))
        .route("/api/sessions/{id}/history", get(session_history_handler))
        .route(
            "/acp/api/sessions/{id}/history",
            get(session_history_handler),
        )
}

pub(crate) fn next_catalog_seq() -> u64 {
    CATALOG_RPC_COUNTER.fetch_add(1, Ordering::Relaxed)
}

/// Ensures `agent` has completed ACP `initialize` before sending server-initiated RPCs.
pub(crate) async fn ensure_agent_initialized(agent: &AgentHandle, id_prefix: &str) -> bool {
    let seq = next_catalog_seq();
    let init_id = format!("{id_prefix}-init-{seq}");
    let init_req = json!({
        "jsonrpc": "2.0",
        "id": init_id,
        "method": "initialize",
        "params": {
            "protocolVersion": 1,
            "clientCapabilities": {},
            "clientInfo": { "name": "redstart-server", "version": env!("CARGO_PKG_VERSION") },
            "_meta": { "redstart": { "supportedCanonicalVersions": [1] } }
        }
    })
    .to_string();
    if agent.try_handle_initialize(&init_req).is_some() {
        return true;
    }
    let mut rx = agent.subscribe();
    let mut gen_rx = agent.child_generation();
    let start_gen = *gen_rx.borrow_and_update();
    if agent.send_line(init_req).await.is_err() {
        return false;
    }
    await_rpc_response(
        &mut rx,
        &mut gen_rx,
        &init_id,
        start_gen,
        CATALOG_RPC_TIMEOUT,
    )
    .await
    .is_some_and(|v| v.get("error").is_none_or(Value::is_null))
}

/// Waits for a JSON-RPC response matching `req_id` on an `AgentHandle` broadcast stream.
pub(crate) async fn await_rpc_response(
    rx: &mut broadcast::Receiver<crate::agent::OutboundFrame>,
    gen_rx: &mut tokio::sync::watch::Receiver<u64>,
    req_id: &str,
    start_gen: u64,
    timeout: Duration,
) -> Option<Value> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if *gen_rx.borrow() != start_gen {
            return None;
        }
        let rem = deadline.saturating_duration_since(tokio::time::Instant::now());
        if rem.is_zero() {
            return None;
        }
        tokio::select! {
            res = tokio::time::timeout(rem, rx.recv()) => match res {
                Ok(Ok(frame)) => {
                    if !frame.line.contains(req_id) {
                        continue;
                    }
                    let Ok(val) = serde_json::from_str::<Value>(&frame.line) else {
                        continue;
                    };
                    if val.get("method").is_none()
                        && val.get("id").and_then(Value::as_str) == Some(req_id)
                    {
                        return Some(val);
                    }
                }
                Ok(Err(broadcast::error::RecvError::Lagged(_))) => {}
                Ok(Err(broadcast::error::RecvError::Closed)) | Err(_) => return None,
            },
            changed = gen_rx.changed() => {
                if changed.is_err() || *gen_rx.borrow() != start_gen {
                    return None;
                }
            }
        }
    }
}

async fn fetch_agent_session_list(state: &RouterState, agent: &AgentHandle) -> Vec<Value> {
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

    let hints = collect_cwd_hints(&state.db).await;
    if let Some((fanout_id, extra_cwds)) = agent.plan_session_list_fanout(&list_req, &hints)
        && let Some(merged_line) = execute_session_list_fanout(agent, fanout_id, extra_cwds).await
        && let Ok(val) = serde_json::from_str::<Value>(&merged_line)
    {
        return val
            .get("result")
            .and_then(|r| r.get("sessions"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
    }

    let mut rx = agent.subscribe();
    let mut gen_rx = agent.child_generation();
    let start_gen = *gen_rx.borrow_and_update();
    if agent.send_line(list_req).await.is_err() {
        return Vec::new();
    }
    await_rpc_response(
        &mut rx,
        &mut gen_rx,
        &req_id,
        start_gen,
        CATALOG_RPC_TIMEOUT,
    )
    .await
    .and_then(|v| {
        v.get("result")
            .and_then(|r| r.get("sessions"))
            .and_then(Value::as_array)
            .cloned()
    })
    .unwrap_or_default()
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

/// Merges raw ACP `session/list` records with persisted SQLite metadata and live active turns,
/// sorted pinned-first then recency descending.
#[must_use]
pub fn merge_session_catalog(
    raw_sessions: &[Value],
    meta_list: &[SessionMeta],
    active_turns: &[AgentActiveTurn],
) -> Vec<CatalogSessionEntry> {
    let meta_by_id: HashMap<&str, &SessionMeta> = meta_list
        .iter()
        .map(|m| (m.session_id.as_str(), m))
        .collect();
    let turn_by_id: HashMap<&str, &AgentActiveTurn> = active_turns
        .iter()
        .map(|t| (t.session_id.as_str(), t))
        .collect();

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
        let meta = meta_by_id.get(sid).copied();
        let acp_title = item
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let meta_title = meta
            .and_then(|m| m.title.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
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
            },
        ));
    }

    indexed.sort_by(|(idx_a, a), (idx_b, b)| {
        b.pinned
            .cmp(&a.pinned)
            .then_with(|| b.updated_at.cmp(&a.updated_at))
            .then_with(|| idx_a.cmp(idx_b))
    });

    indexed.into_iter().map(|(_, entry)| entry).collect()
}

async fn session_catalog_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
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

    let raw_sessions = fetch_agent_session_list(&state, &agent_handle).await;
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
    let sessions = merge_session_catalog(&raw_sessions, &meta_list, &active_turns);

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
    AxumPath(session_id): AxumPath<String>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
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
    let active_turn = state
        .app
        .registry
        .active_turns()
        .into_iter()
        .find(|t| t.session_id == session_id)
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
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    Json(state.app.registry.active_turns()).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_meta_active_turns_and_sorts_pinned_then_recent() {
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
            },
            SessionMeta {
                session_id: "s1".to_owned(),
                pinned: false,
                archived: true,
                title: None,
                cwd: None,
                updated_at: 200,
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
        assert_eq!(merged[0].session_id, "s3");
        assert!(merged[0].pinned);
        assert_eq!(merged[0].title.as_deref(), Some("Custom Pinned"));
        assert_eq!(merged[1].session_id, "s2");
        assert_eq!(
            merged[1].active_turn.as_ref().map(|t| t.label.as_str()),
            Some("Thinking…")
        );
        assert_eq!(merged[2].session_id, "s1");
        assert!(merged[2].archived);
    }
}
