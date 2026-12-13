//! Tracks newly created `session/new` sessions that have not yet run a prompt on the current
//! ACP child process.

use std::collections::{HashMap, VecDeque};
#[cfg(test)]
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tracing::debug;

use crate::agent_frame_security::{frame_has_json_escapes, has_jsonrpc_method, rpc_ids_equal};
use crate::agent_load_tracker::{MAX_RPC_SESSION_ID_BYTES, is_reserved_internal_rpc_id_str};

const MAX_LIVE_EMPTY_SESSIONS: usize = 64;
const MAX_PENDING_NEW_IDS: usize = 32;
const MAX_CWD_BYTES: usize = 4096;

/// Metadata for a live, user-created empty session not yet persisted by the upstream ACP agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveEmptyUserSession {
    pub session_id: String,
    pub cwd: Option<String>,
    pub created_at: i64,
}

#[derive(Clone)]
struct EmptySessionRecord {
    result: Value,
    cwd: Option<String>,
    created_at: i64,
    is_user: bool,
}

#[derive(Default)]
pub(crate) struct LiveEmptyState {
    pending_new_ids: Vec<(Value, Option<String>, bool)>,
    pending_config_ids: Vec<(Value, String)>,
    empty_sessions: HashMap<String, EmptySessionRecord>,
    insertion_order: VecDeque<String>,
}

impl LiveEmptyState {
    /// Observes a parsed inbound ACP request; returns `true` if `empty_sessions` changed.
    pub(crate) fn observe_stdin_value(&mut self, value: &Value) -> bool {
        let Some(method) = value.get("method").and_then(Value::as_str) else {
            return false;
        };
        match method {
            "session/new" => {
                if let Some(id) = value.get("id").filter(|v| !v.is_null()).cloned() {
                    let cwd = value
                        .get("params")
                        .and_then(|p| p.get("cwd"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty() && s.len() <= MAX_CWD_BYTES)
                        .map(str::to_owned);
                    let is_user = is_user_create_rpc_id(&id);
                    if self.pending_new_ids.len() >= MAX_PENDING_NEW_IDS {
                        self.pending_new_ids.remove(0);
                    }
                    self.pending_new_ids.push((id, cwd, is_user));
                }
                false
            }
            "session/prompt" | "session/close" => {
                if let Some(sid) = value
                    .get("params")
                    .and_then(|p| p.get("sessionId"))
                    .and_then(Value::as_str)
                {
                    let removed = self.empty_sessions.remove(sid).is_some();
                    if removed {
                        self.insertion_order.retain(|s| s != sid);
                    }
                    return removed;
                }
                false
            }
            "session/set_config_option" => {
                if let Some(id) = value.get("id").filter(|v| !v.is_null()).cloned()
                    && let Some(sid) = value
                        .get("params")
                        .and_then(|p| p.get("sessionId"))
                        .and_then(Value::as_str)
                    && self.empty_sessions.contains_key(sid)
                {
                    if self.pending_config_ids.len() >= MAX_PENDING_NEW_IDS {
                        self.pending_config_ids.remove(0);
                    }
                    self.pending_config_ids.push((id, sid.to_owned()));
                }
                false
            }
            _ => false,
        }
    }

    /// Observes a parsed outbound ACP JSON-RPC response; returns `true` if `empty_sessions` changed.
    pub(crate) fn observe_stdout_value(&mut self, value: &Value) -> bool {
        if self.pending_new_ids.is_empty() && self.pending_config_ids.is_empty() {
            return false;
        }
        if has_jsonrpc_method(value) {
            return false;
        }
        let Some(id) = value.get("id") else {
            return false;
        };
        if let Some(pos) = self
            .pending_new_ids
            .iter()
            .position(|(p, _, _)| rpc_ids_equal(p, id))
        {
            let (_, cwd, is_user) = self.pending_new_ids.remove(pos);
            if let Some(result) = value.get("result").filter(|r| r.is_object())
                && let Some(sid) = result
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty() && s.len() <= MAX_RPC_SESSION_ID_BYTES)
            {
                let sid_owned = sid.to_owned();
                let prev_user = self
                    .empty_sessions
                    .get(&sid_owned)
                    .is_some_and(|r| r.is_user);
                if !self.empty_sessions.contains_key(&sid_owned) {
                    while self.empty_sessions.len() >= MAX_LIVE_EMPTY_SESSIONS
                        && let Some(evicted) = self.insertion_order.pop_front()
                    {
                        self.empty_sessions.remove(&evicted);
                    }
                    self.insertion_order.push_back(sid_owned.clone());
                }
                self.empty_sessions.insert(
                    sid_owned,
                    EmptySessionRecord {
                        result: result.clone(),
                        cwd,
                        created_at: crate::db::now_epoch_secs(),
                        is_user: is_user || prev_user,
                    },
                );
                return true;
            }
            return false;
        }
        if let Some(pos) = self
            .pending_config_ids
            .iter()
            .position(|(p, _)| rpc_ids_equal(p, id))
        {
            let (_, sid) = self.pending_config_ids.remove(pos);
            if let Some(new_opts) = value
                .get("result")
                .and_then(|r| r.get("configOptions"))
                .filter(|v| v.is_array())
                && let Some(rec) = self.empty_sessions.get_mut(&sid)
                && let Some(obj) = rec.result.as_object_mut()
            {
                obj.insert("configOptions".to_owned(), new_opts.clone());
            }
        }
        false
    }

    pub(crate) fn try_handle_load_or_resume(&self, line: &str) -> Option<String> {
        if !frame_has_json_escapes(line)
            && !line.contains("\"session/load\"")
            && !line.contains("\"session/resume\"")
        {
            return None;
        }
        let value = serde_json::from_str::<Value>(line).ok()?;
        let method = value.get("method").and_then(Value::as_str)?;
        if method != "session/load" && method != "session/resume" {
            return None;
        }
        let id = value.get("id").filter(|v| !v.is_null())?.clone();
        let sid = value
            .get("params")
            .and_then(|p| p.get("sessionId"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())?;
        let mut cached = self.empty_sessions.get(sid)?.result.clone();
        if let Some(obj) = cached.as_object_mut() {
            obj.insert("_redstartLiveEmpty".to_owned(), Value::Bool(true));
        }
        debug!(
            session_id = sid,
            method, "Short-circuited empty live session restore"
        );
        serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": cached,
        }))
        .ok()
    }

    pub(crate) fn update_config_options(&mut self, session_id: &str, config_options: &Value) {
        if !config_options.is_array() {
            return;
        }
        if let Some(rec) = self.empty_sessions.get_mut(session_id)
            && let Some(obj) = rec.result.as_object_mut()
        {
            obj.insert("configOptions".to_owned(), config_options.clone());
        }
    }

    pub(crate) fn mark_user_created(&mut self, session_id: &str) -> bool {
        if let Some(rec) = self.empty_sessions.get_mut(session_id.trim())
            && !rec.is_user
        {
            rec.is_user = true;
            return true;
        }
        false
    }

    #[must_use]
    pub(crate) fn is_user_live_empty(&self, session_id: &str) -> bool {
        self.empty_sessions
            .get(session_id.trim())
            .is_some_and(|rec| rec.is_user)
    }

    #[must_use]
    pub(crate) fn session_cwd(&self, session_id: &str) -> Option<String> {
        self.empty_sessions
            .get(session_id.trim())
            .and_then(|rec| rec.cwd.clone())
    }

    #[must_use]
    pub(crate) fn user_sessions(&self) -> Vec<LiveEmptyUserSession> {
        self.insertion_order
            .iter()
            .rev()
            .filter_map(|sid| {
                let rec = self.empty_sessions.get(sid)?;
                rec.is_user.then(|| LiveEmptyUserSession {
                    session_id: sid.clone(),
                    cwd: rec.cwd.clone(),
                    created_at: rec.created_at,
                })
            })
            .collect()
    }

    #[must_use]
    pub(crate) fn non_user_session_ids(&self) -> Vec<String> {
        self.empty_sessions
            .iter()
            .filter(|(_, rec)| !rec.is_user)
            .map(|(sid, _)| sid.clone())
            .collect()
    }

    #[must_use]
    pub(crate) fn cwd_map(&self) -> HashMap<String, String> {
        self.empty_sessions
            .iter()
            .filter_map(|(sid, rec)| rec.cwd.as_ref().map(|c| (sid.clone(), c.clone())))
            .collect()
    }

    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }
}

fn is_user_create_rpc_id(id: &Value) -> bool {
    match id.as_str() {
        None => true,
        Some(s) => {
            !is_reserved_internal_rpc_id_str(s)
                || s.starts_with("rs-launch-")
                || s.starts_with("rs-handoff-")
        }
    }
}

#[cfg(test)]
#[derive(Clone, Default)]
pub(crate) struct LiveEmptySessionCache {
    inner: Arc<Mutex<LiveEmptyState>>,
}

#[cfg(test)]
impl LiveEmptySessionCache {
    fn lock(&self) -> std::sync::MutexGuard<'_, LiveEmptyState> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn observe_stdin_line(&self, line: &str) {
        if let Ok(value) = serde_json::from_str::<Value>(line) {
            self.lock().observe_stdin_value(&value);
        }
    }

    pub(crate) fn observe_stdout_line(&self, line: &str) {
        if let Ok(value) = serde_json::from_str::<Value>(line) {
            self.lock().observe_stdout_value(&value);
        }
    }

    #[must_use]
    pub(crate) fn is_user_live_empty(&self, session_id: &str) -> bool {
        self.lock().is_user_live_empty(session_id)
    }

    #[must_use]
    pub(crate) fn session_cwd(&self, session_id: &str) -> Option<String> {
        self.lock().session_cwd(session_id)
    }

    #[must_use]
    pub(crate) fn user_sessions(&self) -> Vec<LiveEmptyUserSession> {
        self.lock().user_sessions()
    }

    #[must_use]
    pub(crate) fn non_user_session_ids(&self) -> Vec<String> {
        self.lock().non_user_session_ids()
    }
}

/// Emits a `SessionCreated` indexer event for a user-created session so SQLite immediately
/// records its `agent_id`, `cwd`, and timestamp before the first prompt is sent.
pub(crate) fn emit_user_session_created(
    sup: &crate::agent_supervisor_state::SupervisorState,
    session_id: &str,
    live_cwd: Option<String>,
) {
    let Some(aid) = sup.agent_id.as_deref() else {
        return;
    };
    let cwd = live_cwd.or_else(|| sup.canonical.session_cwd(session_id));
    crate::indexer_queue::emit_index(
        &sup.indexer_tx,
        crate::indexer_queue::IndexEvent::SessionCreated {
            session_id: session_id.to_owned(),
            agent_id: aid.to_owned(),
            cwd,
        },
    );
}

/// Appends synthetic raw `session/list` records for any live, user-created empty sessions that
/// the upstream ACP agent has not persisted/returned yet.
pub(crate) fn append_missing_live_empty_raw_sessions(
    raw_sessions: &mut Vec<Value>,
    live_empty: &[LiveEmptyUserSession],
) {
    if live_empty.is_empty() {
        return;
    }
    let existing: std::collections::HashSet<String> = raw_sessions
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
    for entry in live_empty {
        if existing.contains(&entry.session_id) {
            continue;
        }
        let mut obj = serde_json::Map::new();
        obj.insert(
            "sessionId".to_owned(),
            Value::String(entry.session_id.clone()),
        );
        if let Some(ref cwd) = entry.cwd {
            obj.insert("cwd".to_owned(), Value::String(cwd.clone()));
        }
        if entry.created_at > 0 {
            obj.insert("updatedAt".to_owned(), json!(entry.created_at));
        }
        raw_sessions.push(Value::Object(obj));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_user_vs_bg_live_empty_sessions_and_evicts_on_prompt_or_close() {
        let cache = LiveEmptySessionCache::default();
        // Client numeric id + rs-launch + rs-handoff are user sessions; sched-/delegate-/rs-run- are bg.
        cache.observe_stdin_line(
            r#"{"jsonrpc":"2.0","id":7,"method":"session/new","params":{"cwd":"/repo/a"}}"#,
        );
        cache.observe_stdout_line(
            r#"{"jsonrpc":"2.0","id":7,"result":{"sessionId":"s-user-1","configOptions":[]}}"#,
        );
        cache.observe_stdin_line(
            r#"{"jsonrpc":"2.0","id":"rs-launch-1-new","method":"session/new","params":{"cwd":"/repo/b"}}"#,
        );
        cache.observe_stdout_line(
            r#"{"jsonrpc":"2.0","id":"rs-launch-1-new","result":{"sessionId":"s-launch-1"}}"#,
        );
        cache.observe_stdin_line(
            r#"{"jsonrpc":"2.0","id":"sched-1-new","method":"session/new","params":{"cwd":"/repo/bg"}}"#,
        );
        cache.observe_stdout_line(
            r#"{"jsonrpc":"2.0","id":"sched-1-new","result":{"sessionId":"s-bg-1"}}"#,
        );

        assert!(cache.is_user_live_empty("s-user-1"));
        assert!(cache.is_user_live_empty("s-launch-1"));
        assert!(!cache.is_user_live_empty("s-bg-1"));
        assert_eq!(cache.non_user_session_ids(), vec!["s-bg-1".to_owned()]);
        assert_eq!(cache.session_cwd("s-user-1").as_deref(), Some("/repo/a"));

        let user = cache.user_sessions();
        let ids: Vec<&str> = user.iter().map(|s| s.session_id.as_str()).collect();
        assert_eq!(ids, vec!["s-launch-1", "s-user-1"]);

        // Synthesizing missing raw sessions skips duplicates already returned by upstream session/list.
        let mut raw = vec![json!({"sessionId": "s-launch-1", "cwd": "/repo/b"})];
        append_missing_live_empty_raw_sessions(&mut raw, &user);
        assert_eq!(raw.len(), 2);
        assert_eq!(raw[1]["sessionId"], "s-user-1");
        assert_eq!(raw[1]["cwd"], "/repo/a");

        // First prompt evicts from live_empty; explicit close also evicts.
        cache.observe_stdin_line(
            r#"{"jsonrpc":"2.0","id":8,"method":"session/prompt","params":{"sessionId":"s-user-1","prompt":[]}}"#,
        );
        assert!(!cache.is_user_live_empty("s-user-1"));

        cache.observe_stdin_line(
            r#"{"jsonrpc":"2.0","id":9,"method":"session/close","params":{"sessionId":"s-launch-1"}}"#,
        );
        assert!(!cache.is_user_live_empty("s-launch-1"));
        assert_eq!(cache.user_sessions(), Vec::<LiveEmptyUserSession>::new());
        assert_eq!(cache.non_user_session_ids(), vec!["s-bg-1".to_owned()]);

        cache.observe_stdin_line(
            r#"{"jsonrpc":"2.0","id":10,"method":"session/prompt","params":{"sessionId":"s-bg-1","prompt":[]}}"#,
        );
        assert_eq!(cache.non_user_session_ids(), Vec::<String>::new());
    }
}
