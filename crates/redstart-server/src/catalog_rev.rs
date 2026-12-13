//! Host-wide strictly monotonic session catalog revision clock (`CatalogRevClock`) and
//! `redstart/phone_action` `session_catalog_changed` broadcast helpers.
//!
//! # Ordering invariant
//! Writers MUST commit their authoritative state mutation (publishing a fresh
//! `AgentSessionSnapshot` to `watch` or committing SQLite metadata) BEFORE calling
//! [`CatalogRevClock::bump`]. Readers MUST sample [`CatalogRevClock::current`] BEFORE reading
//! catalog or snapshot state. Because both operations use `Ordering::SeqCst`, any HTTP response
//! stamped with `catalog_rev = R` is guaranteed to reflect every mutation with `rev <= R`, and
//! clients can safely discard any response with `incoming.catalog_rev < applied_rev`.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::broadcast;

use crate::db_types::SessionMeta;

/// Lock-free host-wide monotonic revision clock shared across [`crate::registry::AgentRegistry`],
/// every [`crate::agent_session_actor::AgentSessionActor`], and HTTP catalog/meta handlers.
#[derive(Debug, Clone)]
pub struct CatalogRevClock {
    rev: Arc<AtomicU64>,
}

impl Default for CatalogRevClock {
    fn default() -> Self {
        Self::new()
    }
}

impl CatalogRevClock {
    /// Creates a new clock initialized to revision `1` (`0` is reserved for legacy servers).
    #[must_use]
    pub fn new() -> Self {
        Self {
            rev: Arc::new(AtomicU64::new(1)),
        }
    }

    /// Reads the current host-wide catalog revision.
    #[must_use]
    pub fn current(&self) -> u64 {
        self.rev.load(Ordering::SeqCst)
    }

    /// Advances the host-wide catalog revision by 1 and returns the new revision (`>= 1`).
    #[must_use]
    pub fn bump(&self) -> u64 {
        loop {
            let cur = self.rev.load(Ordering::SeqCst);
            let next = cur.wrapping_add(1).max(1);
            if self
                .rev
                .compare_exchange(cur, next, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
            {
                return next;
            }
        }
    }
}

/// High-level reason attached to `redstart/phone_action` `session_catalog_changed` notifications.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatalogChangeReason {
    SessionCreated,
    SessionLoaded,
    TurnStarted,
    TurnFinished,
    SessionClosed,
    ChildReset,
    MetaUpdated,
}

impl CatalogChangeReason {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SessionCreated => "session_created",
            Self::SessionLoaded => "session_loaded",
            Self::TurnStarted => "turn_started",
            Self::TurnFinished => "turn_finished",
            Self::SessionClosed => "session_closed",
            Self::ChildReset => "child_reset",
            Self::MetaUpdated => "meta_updated",
        }
    }
}

/// Lightweight optional session delta embedded in `session_catalog_changed` pushes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogSessionDelta {
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_state: Option<String>,
}

impl CatalogSessionDelta {
    #[must_use]
    pub fn live_created(session_id: String, cwd: Option<String>, updated_at: i64) -> Self {
        Self {
            session_id,
            cwd,
            updated_at: Some(updated_at),
            live_state: Some("live_local".to_owned()),
            ..Self::default()
        }
    }

    #[must_use]
    pub fn live_state_only(session_id: String, live_state: Option<&str>) -> Self {
        Self {
            session_id,
            live_state: live_state.map(str::to_owned),
            ..Self::default()
        }
    }

    #[must_use]
    pub fn from_meta(meta: &SessionMeta) -> Self {
        Self {
            session_id: meta.session_id.clone(),
            title: meta.title.clone(),
            cwd: meta.cwd.clone(),
            updated_at: Some(meta.updated_at),
            pinned: Some(meta.pinned),
            archived: Some(meta.archived),
            live_state: None,
        }
    }
}

/// Complete `session_catalog_changed` event emitted over `phone_action_tx`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogChangedEvent {
    pub rev: u64,
    pub reason: CatalogChangeReason,
    pub agent_id: Option<String>,
    pub host_id: Option<String>,
    pub session_id: Option<String>,
    pub session: Option<CatalogSessionDelta>,
}

/// Builds the JSON-RPC `redstart/phone_action` notification payload for a catalog revision change.
#[must_use]
pub fn build_catalog_changed_frame(event: &CatalogChangedEvent) -> Value {
    let mut params = serde_json::Map::new();
    params.insert("action".to_owned(), json!("session_catalog_changed"));
    params.insert("rev".to_owned(), json!(event.rev));
    params.insert("reason".to_owned(), json!(event.reason.as_str()));
    if let Some(aid) = event
        .agent_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        params.insert("agentId".to_owned(), json!(aid));
    }
    if let Some(hid) = event
        .host_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        params.insert("hostId".to_owned(), json!(hid));
    }
    if let Some(sid) = event
        .session_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        params.insert("sessionId".to_owned(), json!(sid));
    }
    if let Some(ref session) = event.session
        && let Ok(val) = serde_json::to_value(session)
    {
        params.insert("session".to_owned(), val);
    }
    json!({
        "jsonrpc": "2.0",
        "method": "redstart/phone_action",
        "params": Value::Object(params),
    })
}

/// Broadcasts `event` on `phone_action_tx` (best-effort; ignores lag/no-subscriber errors).
pub fn broadcast_catalog_changed(
    phone_action_tx: &broadcast::Sender<String>,
    event: &CatalogChangedEvent,
) {
    let frame = build_catalog_changed_frame(event);
    let _ = phone_action_tx.send(frame.to_string());
}

/// Bumps `clock` and broadcasts a `meta_updated` catalog change notification.
pub(crate) fn bump_and_broadcast_meta_updated(
    clock: &CatalogRevClock,
    phone_action_tx: &broadcast::Sender<String>,
    host_id: Option<&str>,
    meta: &SessionMeta,
) -> u64 {
    let rev = clock.bump();
    broadcast_catalog_changed(
        phone_action_tx,
        &CatalogChangedEvent {
            rev,
            reason: CatalogChangeReason::MetaUpdated,
            agent_id: meta.agent_id.clone(),
            host_id: host_id.map(str::to_owned),
            session_id: Some(meta.session_id.clone()),
            session: Some(CatalogSessionDelta::from_meta(meta)),
        },
    );
    rev
}

/// Bumps `clock` and broadcasts a `session_created` catalog change notification.
pub(crate) fn bump_and_broadcast_session_created(
    clock: &CatalogRevClock,
    phone_action_tx: &broadcast::Sender<String>,
    agent_id: &str,
    session_id: &str,
    cwd: Option<&str>,
    title: Option<&str>,
) -> u64 {
    let rev = clock.bump();
    let mut delta = CatalogSessionDelta::live_created(
        session_id.to_owned(),
        cwd.map(str::to_owned),
        crate::db::now_epoch_secs(),
    );
    delta.title = title.map(str::to_owned);
    broadcast_catalog_changed(
        phone_action_tx,
        &CatalogChangedEvent {
            rev,
            reason: CatalogChangeReason::SessionCreated,
            agent_id: Some(agent_id.to_owned()),
            host_id: None,
            session_id: Some(session_id.to_owned()),
            session: Some(delta),
        },
    );
    rev
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_starts_at_one_and_is_strictly_monotonic() {
        let clock = CatalogRevClock::new();
        assert_eq!(clock.current(), 1);
        assert_eq!(clock.bump(), 2);
        assert_eq!(clock.bump(), 3);
        assert_eq!(clock.current(), 3);
    }

    #[test]
    fn clock_wraps_past_u64_max_without_emitting_zero() {
        let clock = CatalogRevClock {
            rev: Arc::new(AtomicU64::new(u64::MAX)),
        };
        assert_eq!(clock.bump(), 1);
        assert_eq!(clock.bump(), 2);
    }

    #[test]
    fn build_frame_encodes_optional_fields_cleanly() {
        let frame = build_catalog_changed_frame(&CatalogChangedEvent {
            rev: 42,
            reason: CatalogChangeReason::SessionCreated,
            agent_id: Some("claude".to_owned()),
            host_id: None,
            session_id: Some("s-fresh-1".to_owned()),
            session: Some(CatalogSessionDelta::live_created(
                "s-fresh-1".to_owned(),
                Some("/repo/redstart".to_owned()),
                1_765_630_000,
            )),
        });
        assert_eq!(frame["method"], "redstart/phone_action");
        let params = &frame["params"];
        assert_eq!(params["action"], "session_catalog_changed");
        assert_eq!(params["rev"], 42);
        assert_eq!(params["reason"], "session_created");
        assert_eq!(params["agentId"], "claude");
        assert_eq!(params["sessionId"], "s-fresh-1");
        assert!(params.get("hostId").is_none());
        assert_eq!(params["session"]["session_id"], "s-fresh-1");
        assert_eq!(params["session"]["cwd"], "/repo/redstart");
        assert_eq!(params["session"]["updated_at"], 1_765_630_000);
        assert_eq!(params["session"]["live_state"], "live_local");
    }
}
