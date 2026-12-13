use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};

use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::watch;
use tracing::warn;

use crate::agent::AgentHandle;
use crate::agent_load_tracker::MAX_RPC_SESSION_ID_BYTES;
use crate::plan_store::CanonicalPlanStep;
use crate::registry::AgentActiveTurn;
use crate::session_reconcile::SnapshotItem;

pub(crate) const MAX_IN_FLIGHT_LOADS: usize = 128;
const MAX_CWD_BYTES: usize = 4096;
const MAX_MCP_SERVERS: usize = 64;

#[derive(Debug, Default, Deserialize)]
pub(crate) struct OpenSessionRequest {
    pub(crate) agent_id: Option<String>,
    pub(crate) cwd: Option<String>,
    #[serde(default)]
    pub(crate) mcp_servers: Vec<Value>,
}

/// Complete host-owned session snapshot returned by `POST /api/sessions/{id}/open` and
/// `GET /api/sessions/{id}/snapshot`.
#[derive(Debug, Default, Clone, Serialize)]
pub struct SessionSnapshotResponse {
    pub session_id: String,
    pub agent_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    pub loaded_from_agent: bool,
    pub short_circuited: bool,
    pub replay_seq: u64,
    #[serde(default)]
    pub catalog_rev: u64,
    pub items: Vec<SnapshotItem>,
    pub plan: Vec<CanonicalPlanStep>,
    pub config_options: Vec<Value>,
    pub available_commands: Vec<Value>,
    pub usage: Option<Value>,
    pub active_turn: Option<AgentActiveTurn>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_elicitations: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_permissions: Vec<Value>,
}

pub(crate) fn validate_session_id(raw: &str) -> Result<String, (StatusCode, &'static str)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "session_id must not be empty"));
    }
    if trimmed.len() > MAX_RPC_SESSION_ID_BYTES {
        return Err((
            StatusCode::BAD_REQUEST,
            "session_id exceeds maximum allowed length",
        ));
    }
    Ok(trimmed.to_owned())
}

pub(crate) fn parse_open_request(
    session_id: &str,
    body: &axum::body::Bytes,
) -> Result<OpenSessionRequest, (StatusCode, &'static str)> {
    let req: OpenSessionRequest = if body.iter().all(u8::is_ascii_whitespace) {
        OpenSessionRequest::default()
    } else {
        serde_json::from_slice(body).map_err(|err| {
            warn!(session_id, error = %err, "Rejecting malformed JSON body on /open");
            (StatusCode::BAD_REQUEST, "invalid JSON request body")
        })?
    };
    if req.cwd.as_deref().is_some_and(|c| c.len() > MAX_CWD_BYTES) {
        return Err((
            StatusCode::BAD_REQUEST,
            "cwd exceeds maximum allowed length",
        ));
    }
    if req.mcp_servers.len() > MAX_MCP_SERVERS {
        return Err((
            StatusCode::BAD_REQUEST,
            "mcp_servers exceeds maximum allowed count",
        ));
    }
    Ok(req)
}

pub(crate) fn empty_snapshot_response(
    session_id: String,
    agent_id: String,
    agent: &AgentHandle,
    catalog_rev: u64,
) -> SessionSnapshotResponse {
    SessionSnapshotResponse {
        session_id,
        agent_id,
        replay_seq: agent.latest_seq(),
        catalog_rev,
        available_commands: agent.cached_available_commands(),
        ..SessionSnapshotResponse::default()
    }
}

pub(crate) fn merge_replay_usage(
    usage_state: &mut Option<redstart_protocol::ContextUsage>,
    usage_json: &mut Option<Value>,
    frame: &Value,
    raw_usage: Option<&Value>,
    meta: Option<&Value>,
) {
    if let Some(parsed) = redstart_protocol::parse_context_usage(frame) {
        match usage_state {
            Some(acc) => acc.merge(&parsed),
            None => *usage_state = Some(parsed),
        }
    }
    let mut map = usage_json
        .take()
        .and_then(|v| match v {
            Value::Object(m) => Some(m),
            _ => None,
        })
        .unwrap_or_default();
    if let Some(Value::Object(inc)) = raw_usage {
        for (k, v) in inc {
            if v.is_null() {
                continue;
            }
            if matches!(k.as_str(), "size" | "contextWindow") && v.as_u64().is_none_or(|n| n == 0) {
                continue;
            }
            if k == "_meta" {
                merge_meta_object(&mut map, v);
            } else {
                map.insert(k.clone(), v.clone());
            }
        }
    }
    if let Some(m) = meta {
        merge_meta_object(&mut map, m);
    }
    if let Some(st) = usage_state {
        if st.used_tokens > 0 || st.max_tokens > 0 {
            map.insert("used".to_owned(), serde_json::json!(st.used_tokens));
        }
        if st.max_tokens > 0 {
            map.insert("size".to_owned(), serde_json::json!(st.max_tokens));
        }
        for (k, opt) in [
            ("inputTokens", st.input_tokens),
            ("outputTokens", st.output_tokens),
            ("thoughtTokens", st.thought_tokens),
            ("cachedReadTokens", st.cached_read_tokens),
            ("cachedWriteTokens", st.cached_write_tokens),
        ] {
            if let Some(n) = opt {
                map.insert(k.to_owned(), serde_json::json!(n));
            }
        }
        if let Some(amount) = st.cost_amount {
            let currency = st.cost_currency.as_deref().unwrap_or("USD");
            map.insert(
                "cost".to_owned(),
                serde_json::json!({ "amount": amount, "currency": currency }),
            );
        }
    }
    if !map.is_empty() {
        *usage_json = Some(Value::Object(map));
    }
}

fn merge_meta_object(dst: &mut serde_json::Map<String, Value>, incoming: &Value) {
    let Some(inc_obj) = incoming.as_object() else {
        return;
    };
    let entry = dst
        .entry("_meta".to_owned())
        .or_insert_with(|| Value::Object(serde_json::Map::new()));
    if let Some(dst_meta) = entry.as_object_mut() {
        for (k, v) in inc_obj {
            if k != "usage" && !v.is_null() {
                dst_meta.insert(k.clone(), v.clone());
            }
        }
    }
}
/// Shared result of a single-flight `session/load` operation.
#[derive(Clone)]
pub(crate) struct AgentLoadOutcome {
    pub(crate) loaded_from_agent: bool,
    pub(crate) short_circuited: bool,
    pub(crate) items: Vec<SnapshotItem>,
    pub(crate) plan: Vec<CanonicalPlanStep>,
    pub(crate) config_options: Vec<Value>,
    pub(crate) usage: Option<Value>,
}

impl AgentLoadOutcome {
    pub(crate) fn from_cache(
        agent: &AgentHandle,
        session_id: &str,
        loaded: bool,
        short: bool,
    ) -> Self {
        Self {
            loaded_from_agent: loaded,
            short_circuited: short,
            items: Vec::new(),
            plan: Vec::new(),
            config_options: agent.cached_config_options(session_id).unwrap_or_default(),
            usage: None,
        }
    }
}

type InFlightMap = HashMap<(String, String), watch::Receiver<Option<Arc<AgentLoadOutcome>>>>;

struct LeaderGuard {
    map: Arc<Mutex<InFlightMap>>,
    key: (String, String),
}

impl Drop for LeaderGuard {
    fn drop(&mut self) {
        self.map
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.key);
    }
}

/// Coalesces concurrent `POST /api/sessions/{id}/open` calls per `(agent_id, session_id)` so
/// multiple clients (e.g. Web + Android) share a single `session/load` replay without interleaving.
#[derive(Clone, Default)]
pub(crate) struct SessionLoadCoordinator {
    in_flight: Arc<Mutex<InFlightMap>>,
}

impl SessionLoadCoordinator {
    /// Runs `loader` in a detached task so leader HTTP disconnects cannot abort replay collection
    /// or poison followers/retries, and enforces a hard `MAX_IN_FLIGHT_LOADS` concurrency ceiling
    /// (returning `None` when saturated so callers fall back cleanly to SQLite snapshots).
    pub(crate) async fn run_or_join<F, Fut>(
        &self,
        agent_id: &str,
        session_id: &str,
        loader: F,
    ) -> Option<Arc<AgentLoadOutcome>>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = AgentLoadOutcome> + Send + 'static,
    {
        let key = (agent_id.to_owned(), session_id.to_owned());
        let (mut rx, leader_tx) = {
            let mut guard = self
                .in_flight
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(existing) = guard.get(&key) {
                (existing.clone(), None)
            } else {
                if guard.len() >= MAX_IN_FLIGHT_LOADS {
                    warn!(
                        agent_id,
                        session_id,
                        in_flight = guard.len(),
                        "SessionLoadCoordinator saturated; falling back to persisted snapshot"
                    );
                    return None;
                }
                let (tx, rx) = watch::channel(None);
                guard.insert(key.clone(), rx.clone());
                (rx, Some(tx))
            }
        };
        if let Some(tx) = leader_tx {
            let map = Arc::clone(&self.in_flight);
            let fut = loader();
            tokio::spawn(async move {
                let _cleanup = LeaderGuard { map, key };
                let outcome = Arc::new(fut.await);
                let _ = tx.send(Some(outcome));
            });
        }
        if let Some(outcome) = rx.borrow().clone() {
            return Some(outcome);
        }
        while rx.changed().await.is_ok() {
            if let Some(outcome) = rx.borrow().clone() {
                return Some(outcome);
            }
        }
        warn!(
            agent_id,
            session_id, "SessionLoadCoordinator leader exited without publishing outcome"
        );
        None
    }
}
