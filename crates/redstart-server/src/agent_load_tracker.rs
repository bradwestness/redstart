use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::time::Instant;

const MAX_LOADING_SESSIONS: usize = 256;
const MAX_IDS_PER_SESSION: usize = 64;
const LOADING_SESSION_TTL: Duration = Duration::from_secs(120);

const MAX_CLIENT_LOAD_SESSIONS: usize = 128;
const MAX_CLIENT_LOAD_IDS: usize = 32;
const MAX_CLIENT_REWRITTEN_IDS: usize = 256;
pub(crate) const MAX_RPC_SESSION_ID_BYTES: usize = 256;
pub(crate) const MAX_RPC_ID_BYTES: usize = 256;

static CLIENT_SCOPED_RPC_SEQ: AtomicU64 = AtomicU64::new(1);

const RESERVED_HOST_RPC_PREFIXES: &[&str] = &[
    "rs-list-",
    "rs-prompt-",
    "rs-cat-",
    "rs-open-",
    "rs-pending-",
    "rs-cload-",
    "rs-ccomp-",
    "qinit-",
    "qload-",
    "qprompt-",
    "sched-",
];

/// Returns `true` if `id_str` uses a reserved host-internal JSON-RPC ID prefix.
#[must_use]
pub fn is_reserved_internal_rpc_id_str(id_str: &str) -> bool {
    RESERVED_HOST_RPC_PREFIXES
        .iter()
        .any(|prefix| id_str.starts_with(prefix))
}

/// Returns `true` if `line` is an internal host JSON-RPC response frame that must not be
/// forwarded raw to WebSocket clients.
#[must_use]
pub fn is_internal_host_rpc_frame(line: &str) -> bool {
    if !line.contains("\"id\"") {
        return false;
    }
    let Ok(val) = serde_json::from_str::<Value>(line) else {
        return false;
    };
    if val.get("method").is_some() {
        return false;
    }
    val.get("id")
        .and_then(Value::as_str)
        .is_some_and(is_reserved_internal_rpc_id_str)
}

/// Returns `true` if `id` is a valid bounded JSON-RPC 2.0 identifier (`null`, number, or string
/// within `MAX_RPC_ID_BYTES`).
#[must_use]
pub(crate) fn is_valid_rpc_id(id: &Value) -> bool {
    match id {
        Value::Null | Value::Number(_) => true,
        Value::String(s) => s.len() <= MAX_RPC_ID_BYTES,
        Value::Bool(_) | Value::Array(_) | Value::Object(_) => false,
    }
}

const ERR_RESERVED_ID: &str = "Reserved internal JSON-RPC request ID prefix";
const ERR_INVALID_ID: &str = "Invalid or oversized JSON-RPC id";
const ERR_OVERSIZED_SID: &str = "sessionId exceeds maximum allowed length";

/// Builds a JSON-RPC 2.0 error response frame.
#[must_use]
pub(crate) fn build_rpc_error_response(id: &Value, code: i64, message: &str) -> Option<String> {
    serde_json::to_string(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message }
    }))
    .ok()
}

/// Rejects inbound client JSON-RPC frames carrying a reserved internal host ID prefix (whether or
/// not `"method"` is present) so a client can never spoof/hijack an in-flight `PendingRpcMap`
/// oneshot or `ActiveTurnTracker` ID.
#[must_use]
pub fn reject_reserved_client_rpc_id(line: &str) -> Option<String> {
    if !line.contains('\\') && !line.contains("\"id\"") {
        return None;
    }
    let val = serde_json::from_str::<Value>(line).ok()?;
    let id = val.get("id")?;
    id.as_str()
        .filter(|s| is_reserved_internal_rpc_id_str(s))
        .and_then(|_| build_rpc_error_response(id, -32600, ERR_RESERVED_ID))
}

/// Validates inbound WebSocket JSON-RPC metadata bounds (`id` type/length, reserved host prefixes,
/// and `params.sessionId` byte length) before any server tracker stores or forwards the frame.
#[must_use]
pub fn validate_client_rpc_metadata(line: &str) -> Option<String> {
    if !line.contains('\\') && !line.contains("\"id\"") && !line.contains("\"sessionId\"") {
        return None;
    }
    let val = serde_json::from_str::<Value>(line).ok()?;
    if let Some(id) = val.get("id") {
        if !is_valid_rpc_id(id) {
            return build_rpc_error_response(&Value::Null, -32600, ERR_INVALID_ID);
        }
        if id.as_str().is_some_and(is_reserved_internal_rpc_id_str) {
            return build_rpc_error_response(id, -32600, ERR_RESERVED_ID);
        }
    }
    if val
        .get("params")
        .and_then(|p| p.get("sessionId"))
        .and_then(Value::as_str)
        .is_some_and(|s| s.len() > MAX_RPC_SESSION_ID_BYTES)
    {
        let reply_id = val.get("id").unwrap_or(&Value::Null);
        return build_rpc_error_response(reply_id, -32602, ERR_OVERSIZED_SID);
    }
    None
}

type LoadingSessionMap = HashMap<String, Vec<(Value, Instant)>>;

/// Agent-wide bounded tracker for in-flight `session/load` replays with automatic TTL expiry.
#[derive(Clone, Default)]
pub(crate) struct SessionLoadTracker {
    loading_sessions: Arc<Mutex<LoadingSessionMap>>,
}

impl SessionLoadTracker {
    fn lock_loads(&self) -> std::sync::MutexGuard<'_, LoadingSessionMap> {
        self.loading_sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn prune_expired(loads: &mut LoadingSessionMap, now: Instant) {
        loads.retain(|_, entries| {
            entries.retain(|(_, inserted_at)| {
                now.saturating_duration_since(*inserted_at) < LOADING_SESSION_TTL
            });
            !entries.is_empty()
        });
    }

    pub(crate) fn record_load(&self, session_id: &str, id: Value) {
        if session_id.len() > MAX_RPC_SESSION_ID_BYTES || !is_valid_rpc_id(&id) {
            return;
        }
        let now = Instant::now();
        let mut loads = self.lock_loads();
        Self::prune_expired(&mut loads, now);
        if loads.len() >= MAX_LOADING_SESSIONS
            && !loads.contains_key(session_id)
            && let Some(oldest) = loads
                .iter()
                .min_by_key(|(_, v)| v.first().map_or(now, |(_, t)| *t))
                .map(|(k, _)| k.clone())
        {
            loads.remove(&oldest);
        }
        let ids = loads.entry(session_id.to_owned()).or_default();
        if !ids.iter().any(|(existing, _)| existing == &id) {
            if ids.len() >= MAX_IDS_PER_SESSION {
                ids.remove(0);
            }
            ids.push((id, now));
        }
    }

    pub(crate) fn unregister(&self, session_id: &str, id: &Value) {
        let mut loads = self.lock_loads();
        if let Some(ids) = loads.get_mut(session_id) {
            ids.retain(|(existing, _)| existing != id);
            if ids.is_empty() {
                loads.remove(session_id);
            }
        }
    }

    pub(crate) fn complete_by_response_id(&self, resp_id: &Value) {
        let now = Instant::now();
        let mut loads = self.lock_loads();
        Self::prune_expired(&mut loads, now);
        loads.retain(|_, ids| {
            ids.retain(|(id, _)| id != resp_id);
            !ids.is_empty()
        });
    }

    pub(crate) fn has_any(&self) -> bool {
        !self.lock_loads().is_empty()
    }

    pub(crate) fn is_loading(&self, session_id: &str) -> bool {
        let now = Instant::now();
        let mut loads = self.lock_loads();
        Self::prune_expired(&mut loads, now);
        loads.contains_key(session_id)
    }

    pub(crate) fn clear(&self) {
        self.lock_loads().clear();
    }
}

/// RAII cleanup guard ensuring an internal `session/load` RPC ID is unregistered if sending fails
/// before the request reaches the child; disarmed once `session/load` is committed to stdin so
/// `complete_by_response_id` / child reset / TTL own cleanup while replay frames are still streaming.
pub(crate) struct LoadingSessionGuard {
    agent: crate::agent::AgentHandle,
    session_id: String,
    load_id: Value,
    armed: bool,
}

impl LoadingSessionGuard {
    pub(crate) fn new(agent: &crate::agent::AgentHandle, session_id: &str, load_id: &str) -> Self {
        Self {
            agent: agent.clone(),
            session_id: session_id.to_owned(),
            load_id: Value::String(load_id.to_owned()),
            armed: true,
        }
    }

    pub(crate) fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for LoadingSessionGuard {
    fn drop(&mut self) {
        if self.armed {
            self.agent
                .unregister_loading_session(&self.session_id, &self.load_id);
        }
    }
}

/// Tracks in-flight `session/load` and `session/compact` requests initiated by a single WebSocket
/// connection, rewriting their JSON-RPC IDs to globally unique host-scoped IDs (`rs-cload-*`,
/// `rs-ccomp-*`) so:
/// 1. Historical `session/update` replay bursts are never broadcast into unrelated client timelines.
/// 2. Two clients sharing numeric `id: 1` can never prematurely clear each other's `session/load`
///    or `session/compact` tracking in `ActiveTurnTracker`.
#[derive(Default)]
pub(crate) struct ClientLoadTracker {
    loads: HashMap<String, Vec<String>>,
    rewritten_ids: HashMap<String, (Instant, Value)>,
}

impl ClientLoadTracker {
    /// Rewrites inbound `session/load` and `session/compact` request IDs to globally unique
    /// host-scoped IDs and records ownership for this WebSocket connection.
    pub(crate) fn rewrite_inbound(&mut self, line: String) -> String {
        if !line.contains("\"session/load\"") && !line.contains("\"session/compact\"") {
            return line;
        }
        let Ok(mut value) = serde_json::from_str::<Value>(&line) else {
            return line;
        };
        let Some(method) = value.get("method").and_then(Value::as_str) else {
            return line;
        };
        let prefix = match method {
            "session/load" => "rs-cload",
            "session/compact" => "rs-ccomp",
            _ => return line,
        };
        let Some(orig_id) = value
            .get("id")
            .filter(|v| !v.is_null() && is_valid_rpc_id(v))
            .cloned()
        else {
            return line;
        };
        let Some(sid) = value
            .get("params")
            .and_then(|p| p.get("sessionId"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty() && s.len() <= MAX_RPC_SESSION_ID_BYTES)
            .map(str::to_owned)
        else {
            return line;
        };

        let seq = CLIENT_SCOPED_RPC_SEQ.fetch_add(1, Ordering::Relaxed);
        let mapped_id = format!("{prefix}-{seq}");
        self.insert_rewritten_id(mapped_id.clone(), orig_id);
        if method == "session/load" {
            self.record_client_load(&sid, mapped_id.clone());
        }
        if let Some(obj) = value.as_object_mut() {
            obj.insert("id".to_owned(), Value::String(mapped_id));
        }
        serde_json::to_string(&value).unwrap_or(line)
    }

    fn insert_rewritten_id(&mut self, mapped_id: String, orig_id: Value) {
        if self.rewritten_ids.len() >= MAX_CLIENT_REWRITTEN_IDS
            && let Some(oldest) = self
                .rewritten_ids
                .iter()
                .min_by_key(|(_, (t, _))| *t)
                .map(|(k, _)| k.clone())
        {
            self.rewritten_ids.remove(&oldest);
            self.remove_load_id(&oldest);
        }
        self.rewritten_ids
            .insert(mapped_id, (Instant::now(), orig_id));
    }

    fn record_client_load(&mut self, sid: &str, mapped_id: String) {
        if self.loads.len() >= MAX_CLIENT_LOAD_SESSIONS
            && !self.loads.contains_key(sid)
            && let Some(evict_sid) = self.loads.keys().next().cloned()
        {
            self.loads.remove(&evict_sid);
        }
        let ids = self.loads.entry(sid.to_owned()).or_default();
        if ids.len() >= MAX_CLIENT_LOAD_IDS {
            ids.remove(0);
        }
        ids.push(mapped_id);
    }

    fn remove_load_id(&mut self, mapped_id: &str) {
        self.loads.retain(|_, ids| {
            ids.retain(|id| id != mapped_id);
            !ids.is_empty()
        });
    }

    /// Filters foreign `session/load` replays and internal host RPC responses, restoring the
    /// client's original JSON-RPC `id` for `session/load` / `session/compact` replies owned by
    /// this connection.
    pub(crate) fn transform_outbound(
        &mut self,
        frame: &crate::agent::OutboundFrame,
    ) -> Option<String> {
        if let Some(ref load_sid) = frame.loading_session_id {
            return self
                .loads
                .contains_key(load_sid)
                .then(|| frame.line.clone());
        }
        if frame.line.contains("\"id\"")
            && let Ok(mut value) = serde_json::from_str::<Value>(&frame.line)
            && value.get("method").is_none()
            && let Some(id_str) = value.get("id").and_then(Value::as_str).map(str::to_owned)
        {
            if let Some((_, orig_id)) = self.rewritten_ids.remove(&id_str) {
                self.remove_load_id(&id_str);
                if let Some(obj) = value.as_object_mut() {
                    obj.insert("id".to_owned(), orig_id);
                }
                return serde_json::to_string(&value).ok();
            }
            if is_reserved_internal_rpc_id_str(&id_str) {
                return None;
            }
        }
        Some(frame.line.clone())
    }

    pub(crate) fn clear(&mut self) {
        self.loads.clear();
        self.rewritten_ids.clear();
    }
}

/// Short-circuits a `session/load` request when `is_active(session_id)` is true.
#[must_use]
pub(crate) fn try_short_circuit_active_session_load(
    line: &str,
    is_active: impl FnOnce(&str) -> bool,
) -> Option<String> {
    if !line.contains("\"session/load\"") {
        return None;
    }
    let value = serde_json::from_str::<Value>(line).ok()?;
    if value.get("method").and_then(Value::as_str) != Some("session/load") {
        return None;
    }
    let session_id = value
        .get("params")
        .and_then(|p| p.get("sessionId"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())?;
    if !is_active(session_id) {
        return None;
    }
    let id = value.get("id")?.clone();
    serde_json::to_string(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": { "_redstartActiveTurn": true }
    }))
    .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::OutboundFrame;

    #[test]
    fn client_load_tracker_isolates_replays_and_prevents_id_collisions() {
        let mut viewer = ClientLoadTracker::default();
        let mut loader = ClientLoadTracker::default();
        let rewritten = loader.rewrite_inbound(
            r#"{"jsonrpc":"2.0","id":1,"method":"session/load","params":{"sessionId":"s-1"}}"#
                .to_owned(),
        );
        let mapped_id = serde_json::from_str::<Value>(&rewritten).unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(mapped_id.starts_with("rs-cload-"));

        // Unrelated client response with id: 1 must NOT clear loader's session/load state.
        let other_resp = OutboundFrame {
            seq: None,
            line: r#"{"jsonrpc":"2.0","id":1,"result":{"sessions":[]}}"#.to_owned(),
            finished_session_id: None,
            is_loading: false,
            loading_session_id: None,
        };
        assert!(loader.transform_outbound(&other_resp).is_some());

        let replay_frame = OutboundFrame {
            seq: None,
            line: r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-1","update":{"sessionUpdate":"agent_message_chunk"}}}"#.to_owned(),
            finished_session_id: None,
            is_loading: true,
            loading_session_id: Some("s-1".to_owned()),
        };
        assert!(viewer.transform_outbound(&replay_frame).is_none());
        assert!(loader.transform_outbound(&replay_frame).is_some());

        let done_resp = OutboundFrame {
            seq: None,
            line: format!(r#"{{"jsonrpc":"2.0","id":"{mapped_id}","result":{{}}}}"#),
            finished_session_id: None,
            is_loading: false,
            loading_session_id: None,
        };
        assert!(viewer.transform_outbound(&done_resp).is_none());
        let restored = loader
            .transform_outbound(&done_resp)
            .expect("owner receives restored id");
        assert_eq!(serde_json::from_str::<Value>(&restored).unwrap()["id"], 1);
        assert!(loader.transform_outbound(&replay_frame).is_none());
    }

    #[test]
    fn rejects_reserved_internal_rpc_ids_with_or_without_method() {
        for frame in [
            r#"{"jsonrpc":"2.0","id":"qprompt-1-0","method":"_noop"}"#,
            r#"{"jsonrpc":"2.0","id":"qprompt-1-0"}"#,
            r#"{"jsonrpc":"2.0","id":"qprompt-1-0","result":{}}"#,
        ] {
            let spoof =
                reject_reserved_client_rpc_id(frame).expect("spoofed internal id must be rejected");
            let parsed: Value = serde_json::from_str(&spoof).unwrap();
            assert_eq!(parsed["id"], "qprompt-1-0");
            assert_eq!(parsed["error"]["code"], -32600);
        }

        // Normal client requests and legitimate client responses to agent requests are allowed.
        assert!(
            reject_reserved_client_rpc_id(
                r#"{"jsonrpc":"2.0","id":1,"method":"session/list","params":{}}"#
            )
            .is_none()
        );
        assert!(
            reject_reserved_client_rpc_id(r#"{"jsonrpc":"2.0","id":"perm-1","result":{}}"#)
                .is_none()
        );
    }
}
