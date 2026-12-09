use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use redstart_protocol::MAX_JSONRPC_STRING_ID_BYTES;
use serde_json::{Value, json};
use tokio::sync::broadcast;

use crate::agent_rpc_waiter::extract_param_session_id;

const MAX_PENDING_INTERACTIVE: usize = 64;

/// Matches `redstart_protocol::serialize_valid_jsonrpc_id`: only integer numbers and bounded
/// strings are valid interactive JSON-RPC request IDs (rejecting `null` and floating-point IDs).
fn is_valid_interactive_rpc_id(id: &Value) -> bool {
    match id {
        Value::String(s) => s.len() <= MAX_JSONRPC_STRING_ID_BYTES,
        Value::Number(n) => n.is_u64() || n.is_i64(),
        _ => false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InteractiveKind {
    Elicitation,
    Permission,
}

impl InteractiveKind {
    #[must_use]
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Elicitation => "elicitation",
            Self::Permission => "permission",
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ResolvedInteractive {
    pub(crate) session_id: String,
    pub(crate) kind: InteractiveKind,
    pub(crate) request_id: Value,
    pub(crate) elicitation_id: Option<String>,
}

/// Read-only snapshot of a live unresolved permission or elicitation prompt on an agent.
#[derive(Debug, Clone)]
pub(crate) struct PendingInteractiveSnapshot {
    pub(crate) kind: InteractiveKind,
    pub(crate) session_id: String,
    pub(crate) request_id_json: String,
    pub(crate) elicitation_id: Option<String>,
    pub(crate) frame: Value,
    pub(crate) created_at_ms: i64,
}

#[derive(Debug, Clone)]
struct PendingInteractiveEntry {
    kind: InteractiveKind,
    session_id: String,
    request_id_json: String,
    request_id: Value,
    elicitation_id: Option<String>,
    frame: Value,
    created_at_ms: i64,
}

#[derive(Default)]
struct HostAttentionContext {
    agent_id: Option<String>,
    phone_action_tx: Option<broadcast::Sender<String>>,
    push_dispatcher: Option<crate::push_dispatch::PushDispatcher>,
}

/// Bounded per-agent store for unresolved permission/elicitation prompts and host attention pushes.
#[derive(Clone, Default)]
pub(crate) struct PendingInteractiveStore {
    entries: Arc<Mutex<VecDeque<PendingInteractiveEntry>>>,
    host_ctx: Arc<Mutex<HostAttentionContext>>,
}

impl PendingInteractiveStore {
    fn lock_entries(&self) -> std::sync::MutexGuard<'_, VecDeque<PendingInteractiveEntry>> {
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn set_agent_id(&self, agent_id: String) {
        self.host_ctx
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .agent_id = Some(agent_id);
    }

    pub(crate) fn set_phone_action_tx(&self, tx: broadcast::Sender<String>) {
        self.host_ctx
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .phone_action_tx = Some(tx);
    }

    pub(crate) fn set_push_dispatcher(&self, push: crate::push_dispatch::PushDispatcher) {
        self.host_ctx
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push_dispatcher = Some(push);
    }

    #[must_use]
    pub(crate) fn agent_id(&self) -> Option<String> {
        self.host_ctx
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .agent_id
            .clone()
    }

    pub(crate) fn notify_attention_changed(&self, session_id: Option<&str>) {
        let (tx, agent_id) = {
            let guard = self
                .host_ctx
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            (guard.phone_action_tx.clone(), guard.agent_id.clone())
        };
        if let Some(tx) = tx {
            crate::indexer_state::broadcast_attention_changed(&tx, agent_id.as_deref(), session_id);
        }
    }

    pub(crate) fn record(&self, kind: InteractiveKind, val: &Value) {
        let Some(req_id) = val
            .get("id")
            .filter(|v| is_valid_interactive_rpc_id(v))
            .cloned()
        else {
            return;
        };
        let Ok(req_id_json) = serde_json::to_string(&req_id) else {
            return;
        };
        let Some(sid) = extract_param_session_id(val).map(str::to_owned) else {
            return;
        };
        let elicitation_id = val
            .get("params")
            .and_then(|p| p.get("elicitationId"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        {
            let mut entries = self.lock_entries();
            entries.retain(|e| e.request_id_json != req_id_json);
            if entries.len() >= MAX_PENDING_INTERACTIVE {
                entries.pop_front();
            }
            entries.push_back(PendingInteractiveEntry {
                kind,
                session_id: sid.clone(),
                request_id_json: req_id_json,
                request_id: req_id,
                elicitation_id,
                frame: val.clone(),
                created_at_ms: crate::db_attention::now_epoch_millis(),
            });
        }
        self.notify_attention_changed(Some(&sid));
        let (push, agent_id) = {
            let guard = self
                .host_ctx
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            (guard.push_dispatcher.clone(), guard.agent_id.clone())
        };
        if let Some(push) = push {
            let (title, body) = crate::push_dispatch::extract_interactive_push_summary(kind, val);
            let event = match kind {
                InteractiveKind::Permission => crate::push_dispatch::PushEventKind::Permission,
                InteractiveKind::Elicitation => crate::push_dispatch::PushEventKind::Elicitation,
            };
            push.dispatch(crate::push_dispatch::PushEventPayload {
                event,
                title,
                body,
                agent_id,
                session_id: Some(sid),
                priority: Some(crate::push_dispatch::PushPriority::High),
            });
        }
    }

    pub(crate) fn remove_by_elicitation_id(&self, eid: &str) {
        let removed_sid = {
            let mut entries = self.lock_entries();
            let sid = entries
                .iter()
                .find(|e| e.elicitation_id.as_deref() == Some(eid))
                .map(|e| e.session_id.clone());
            entries.retain(|e| e.elicitation_id.as_deref() != Some(eid));
            sid
        };
        if let Some(sid) = removed_sid {
            self.notify_attention_changed(Some(&sid));
        }
    }

    pub(crate) fn clear_session(&self, session_id: &str) {
        let removed = {
            let mut entries = self.lock_entries();
            let before = entries.len();
            entries.retain(|e| e.session_id != session_id);
            entries.len() != before
        };
        if removed {
            self.notify_attention_changed(Some(session_id));
        }
    }

    #[must_use]
    pub(crate) fn resolve_by_client_response(&self, line: &str) -> Option<ResolvedInteractive> {
        if self.lock_entries().is_empty() || !line.contains("\"id\"") {
            return None;
        }
        let val = serde_json::from_str::<Value>(line).ok()?;
        if val.get("method").is_some()
            || (val.get("result").is_none() && val.get("error").is_none_or(Value::is_null))
        {
            return None;
        }
        let resp_id = val.get("id").filter(|v| is_valid_interactive_rpc_id(v))?;
        let resp_id_json = serde_json::to_string(resp_id).ok()?;
        let entry = {
            let mut entries = self.lock_entries();
            let pos = entries
                .iter()
                .position(|e| e.request_id_json == resp_id_json)?;
            entries.remove(pos)?
        };
        self.notify_attention_changed(Some(&entry.session_id));
        Some(ResolvedInteractive {
            session_id: entry.session_id,
            kind: entry.kind,
            request_id: entry.request_id,
            elicitation_id: entry.elicitation_id,
        })
    }

    #[must_use]
    pub(crate) fn peek(
        &self,
        kind: InteractiveKind,
        session_id: &str,
        request_id_json: &str,
    ) -> Option<PendingInteractiveSnapshot> {
        self.lock_entries()
            .iter()
            .find(|e| {
                e.kind == kind && e.session_id == session_id && e.request_id_json == request_id_json
            })
            .map(entry_to_snapshot)
    }

    #[must_use]
    pub(crate) fn resolve_by_key(
        &self,
        kind: InteractiveKind,
        session_id: &str,
        request_id_json: &str,
    ) -> Option<ResolvedInteractive> {
        let entry = {
            let mut entries = self.lock_entries();
            let pos = entries.iter().position(|e| {
                e.kind == kind && e.session_id == session_id && e.request_id_json == request_id_json
            })?;
            entries.remove(pos)?
        };
        self.notify_attention_changed(Some(&entry.session_id));
        Some(ResolvedInteractive {
            session_id: entry.session_id,
            kind: entry.kind,
            request_id: entry.request_id,
            elicitation_id: entry.elicitation_id,
        })
    }

    #[must_use]
    pub(crate) fn pending_for_session(&self, session_id: &str) -> (Vec<Value>, Vec<Value>) {
        let entries = self.lock_entries();
        let mut elicitations = Vec::new();
        let mut permissions = Vec::new();
        for entry in entries.iter() {
            if entry.session_id == session_id {
                match entry.kind {
                    InteractiveKind::Elicitation => elicitations.push(entry.frame.clone()),
                    InteractiveKind::Permission => permissions.push(entry.frame.clone()),
                }
            }
        }
        (elicitations, permissions)
    }

    #[must_use]
    pub(crate) fn all_pending(&self) -> Vec<PendingInteractiveSnapshot> {
        self.lock_entries().iter().map(entry_to_snapshot).collect()
    }

    #[must_use]
    pub(crate) fn has_for_session(&self, session_id: &str) -> bool {
        self.lock_entries()
            .iter()
            .any(|e| e.session_id == session_id)
    }

    pub(crate) fn reset(&self) {
        let had = {
            let mut entries = self.lock_entries();
            let was_non_empty = !entries.is_empty();
            entries.clear();
            was_non_empty
        };
        if had {
            self.notify_attention_changed(None);
        }
    }
}

fn entry_to_snapshot(entry: &PendingInteractiveEntry) -> PendingInteractiveSnapshot {
    PendingInteractiveSnapshot {
        kind: entry.kind,
        session_id: entry.session_id.clone(),
        request_id_json: entry.request_id_json.clone(),
        elicitation_id: entry.elicitation_id.clone(),
        frame: entry.frame.clone(),
        created_at_ms: entry.created_at_ms,
    }
}

/// Builds a canonical `_redstart_interactive_resolved` broadcast notification so other connected
/// clients immediately dismiss an elicitation or permission card answered on another device.
#[must_use]
pub(crate) fn build_interactive_resolved_frame(resolved: &ResolvedInteractive) -> String {
    json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": resolved.session_id,
            "update": {
                "sessionUpdate": "_redstart_interactive_resolved",
                "kind": resolved.kind.as_str(),
                "requestId": resolved.request_id,
                "elicitationId": resolved.elicitation_id,
            }
        }
    })
    .to_string()
}
