//! Immutable point-in-time session lifecycle snapshot ([`AgentSessionSnapshot`]) and explicit
//! side-effect descriptors ([`SessionWorldEffect`]) emitted by
//! [`crate::agent_session_world::AgentSessionWorld`].

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde_json::Value;

#[cfg(test)]
use crate::agent_interactive::CreatedSessionEvent;
use crate::agent_interactive::InteractiveKind;
use crate::agent_live_empty::LiveEmptyUserSession;
use crate::agent_prompt_wait::ActiveTurnInfo;
use crate::agent_turn_state::SuppressedTurnFinish;
use crate::catalog_rev::{CatalogChangeReason, CatalogSessionDelta};

/// Immutable, point-in-time session & turn lifecycle snapshot published on `tokio::sync::watch`
/// after every catalog/lifecycle transition.
#[derive(Debug, Clone)]
pub struct AgentSessionSnapshot {
    /// Strictly monotonic revision across all transitions (never resets across child restarts).
    pub rev: u64,
    /// Current ACP child-process generation.
    pub child_gen: u64,
    /// Whether the supervised ACP subprocess is currently running.
    pub running: bool,
    /// Session IDs currently loaded in the live ACP subprocess.
    pub loaded_sessions: Arc<HashSet<String>>,
    /// Ordered loaded session IDs (oldest first).
    pub loaded_order: Arc<Vec<String>>,
    /// User-created live empty sessions not yet persisted by the upstream ACP agent (newest first).
    pub live_empty_user: Arc<Vec<LiveEmptyUserSession>>,
    /// Internal/background live empty session IDs (`sched-*`, `delegate-*`, `rs-run-*`) hidden
    /// from user session catalogs until they run a prompt.
    pub live_empty_hidden_ids: Arc<HashSet<String>>,
    /// Authoritative `cwd`s captured from live empty `session/new` requests.
    pub live_empty_cwds: Arc<HashMap<String, String>>,
    /// Currently active foreground prompt turns merged with open background tool turns.
    pub active_turns: Arc<Vec<ActiveTurnInfo>>,
}

impl Default for AgentSessionSnapshot {
    fn default() -> Self {
        Self {
            rev: 0,
            child_gen: 0,
            running: false,
            loaded_sessions: Arc::new(HashSet::new()),
            loaded_order: Arc::new(Vec::new()),
            live_empty_user: Arc::new(Vec::new()),
            live_empty_hidden_ids: Arc::new(HashSet::new()),
            live_empty_cwds: Arc::new(HashMap::new()),
            active_turns: Arc::new(Vec::new()),
        }
    }
}

/// Side effects emitted by pure [`crate::agent_session_world::AgentSessionWorld`] transitions for
/// execution strictly outside the world lock.
#[derive(Debug)]
pub(crate) enum SessionWorldEffect {
    EmitUserSessionCreated {
        session_id: String,
        cwd: Option<String>,
    },
    EmitSessionAgent {
        session_id: String,
    },
    EmitTurnFinished {
        session_id: String,
        finish: Box<SuppressedTurnFinish>,
    },
    EmitChildExited {
        session_ids: Vec<String>,
    },
    NotifyAttentionChanged {
        session_id: Option<String>,
    },
    DispatchInteractivePush {
        kind: InteractiveKind,
        session_id: String,
        frame: Value,
    },
    BroadcastCatalogChanged {
        rev: u64,
        reason: CatalogChangeReason,
        session_id: Option<String>,
        session: Option<CatalogSessionDelta>,
    },
    NotifyIdle,
}

/// Output of applying one outbound ACP stdout frame to
/// [`crate::agent_session_world::AgentSessionWorld`].
#[derive(Debug, Default)]
pub(crate) struct StdoutWorldOutcome {
    #[cfg(test)]
    pub(crate) created: Option<CreatedSessionEvent>,
    pub(crate) finished_session_id: Option<String>,
    pub(crate) loading_session_id: Option<String>,
    pub(crate) snapshot_changed: bool,
    pub(crate) effects: Vec<SessionWorldEffect>,
}

/// Deferred out-of-lock notifications and RPC waiter drops produced by
/// [`crate::agent_session_actor::AgentSessionActor::begin_reset_for_new_child`].
pub(crate) struct PendingChildReset {
    pub(crate) effects: Vec<SessionWorldEffect>,
    pub(crate) protocol: crate::agent_protocol_world::ProtocolResetOutcome,
}

/// Summary returned by test helper [`crate::agent_session_actor::AgentSessionActor::observe_stdout_line`].
#[cfg(test)]
#[derive(Debug, Default)]
pub(crate) struct StdoutDispatchResult {
    pub(crate) finished_session_id: Option<String>,
    pub(crate) loading_session_id: Option<String>,
}

/// Builds an immutable point-in-time [`AgentSessionSnapshot`] from the world's sub-states.
#[must_use]
pub(crate) fn build_session_snapshot(
    rev: u64,
    child_gen: u64,
    running: bool,
    turns: &crate::agent_turn_world::TurnWorldState,
    interactive: &crate::agent_interactive_state::InteractiveState,
    live_empty: &crate::agent_live_empty::LiveEmptyState,
) -> Arc<AgentSessionSnapshot> {
    let active = crate::agent_prompt_wait::merge_active_and_bg_turns(
        turns.active_turns_snapshot(),
        interactive.open_background_turns_readonly(std::time::Instant::now()),
    );
    Arc::new(AgentSessionSnapshot {
        rev,
        child_gen,
        running,
        loaded_sessions: Arc::new(interactive.loaded_set_snapshot()),
        loaded_order: Arc::new(interactive.loaded_order_snapshot()),
        live_empty_user: Arc::new(live_empty.user_sessions()),
        live_empty_hidden_ids: Arc::new(live_empty.non_user_session_ids().into_iter().collect()),
        live_empty_cwds: Arc::new(live_empty.cwd_map()),
        active_turns: Arc::new(active),
    })
}

/// Maps an [`AgentSessionSnapshot`]'s active turns into `AgentActiveTurn` DTOs tagged with `agent_id`.
#[must_use]
pub(crate) fn snapshot_active_turns_for_agent(
    agent_id: &str,
    snap: &AgentSessionSnapshot,
) -> Vec<crate::registry::AgentActiveTurn> {
    snap.active_turns
        .iter()
        .map(|turn| crate::registry::AgentActiveTurn {
            agent_id: agent_id.to_owned(),
            session_id: turn.session_id.clone(),
            label: turn.label.clone(),
            started_at: turn.started_at,
        })
        .collect()
}

/// Stamps the authoritative host-wide `catalog_rev` onto any [`SessionWorldEffect::BroadcastCatalogChanged`]
/// entries emitted during a world transition (after `watch` snapshot publication).
pub(crate) fn stamp_catalog_rev_on_effects(effects: &mut [SessionWorldEffect], catalog_rev: u64) {
    for eff in effects {
        if let SessionWorldEffect::BroadcastCatalogChanged { rev, .. } = eff {
            *rev = catalog_rev;
        }
    }
}

/// Appends a [`SessionWorldEffect::BroadcastCatalogChanged`] for inbound ACP stdin frames that
/// transition session catalog state (`session/prompt` turn start or `session/close`).
pub(crate) fn push_stdin_catalog_effect(
    val: &Value,
    turn_changed: bool,
    loaded_or_bg_changed: bool,
    empty_changed: bool,
    effects: &mut Vec<SessionWorldEffect>,
) {
    let Some(method) = val.get("method").and_then(Value::as_str) else {
        return;
    };
    let Some(sid) = crate::agent_rpc_waiter::extract_param_session_id(val) else {
        return;
    };
    match method {
        "session/prompt" | "session/compact" if turn_changed => {
            effects.push(SessionWorldEffect::BroadcastCatalogChanged {
                rev: 0,
                reason: CatalogChangeReason::TurnStarted,
                session_id: Some(sid.to_owned()),
                session: Some(CatalogSessionDelta::live_state_only(
                    sid.to_owned(),
                    Some("active_turn"),
                )),
            });
        }
        "session/close" if loaded_or_bg_changed || empty_changed || turn_changed => {
            effects.push(SessionWorldEffect::BroadcastCatalogChanged {
                rev: 0,
                reason: CatalogChangeReason::SessionClosed,
                session_id: Some(sid.to_owned()),
                session: Some(CatalogSessionDelta::live_state_only(sid.to_owned(), None)),
            });
        }
        "session/cancel" if loaded_or_bg_changed => {
            effects.push(SessionWorldEffect::BroadcastCatalogChanged {
                rev: 0,
                reason: CatalogChangeReason::TurnFinished,
                session_id: Some(sid.to_owned()),
                session: Some(CatalogSessionDelta::live_state_only(
                    sid.to_owned(),
                    Some("live_local"),
                )),
            });
        }
        _ => {}
    }
}

/// Appends a [`SessionWorldEffect::BroadcastCatalogChanged`] for a newly created user session.
pub(crate) fn push_user_created_catalog_effect(
    session_id: String,
    cwd: Option<String>,
    effects: &mut Vec<SessionWorldEffect>,
) {
    let delta =
        CatalogSessionDelta::live_created(session_id.clone(), cwd, crate::db::now_epoch_secs());
    effects.push(SessionWorldEffect::BroadcastCatalogChanged {
        rev: 0,
        reason: CatalogChangeReason::SessionCreated,
        session_id: Some(session_id),
        session: Some(delta),
    });
}

/// Appends a [`SessionWorldEffect::BroadcastCatalogChanged`] when a turn finishes or a session loads.
pub(crate) fn push_live_state_catalog_effect(
    reason: CatalogChangeReason,
    session_id: String,
    live_state: Option<&str>,
    effects: &mut Vec<SessionWorldEffect>,
) {
    effects.push(SessionWorldEffect::BroadcastCatalogChanged {
        rev: 0,
        reason,
        session_id: Some(session_id.clone()),
        session: Some(CatalogSessionDelta::live_state_only(session_id, live_state)),
    });
}

/// Appends a [`SessionWorldEffect::BroadcastCatalogChanged`] when a detached background tool
/// opens or closes outside a foreground turn.
pub(crate) fn push_bg_tool_catalog_effect(
    val: &Value,
    still_active: bool,
    is_loaded: bool,
    effects: &mut Vec<SessionWorldEffect>,
) {
    let Some(sid) = crate::agent_rpc_waiter::extract_param_session_id(val) else {
        return;
    };
    let (reason, live_state) = if still_active {
        (CatalogChangeReason::TurnStarted, Some("active_turn"))
    } else {
        (
            CatalogChangeReason::TurnFinished,
            is_loaded.then_some("live_local"),
        )
    };
    push_live_state_catalog_effect(reason, sid.to_owned(), live_state, effects);
}

/// Emits an `IndexEvent::SessionAgent` record for `sid` if the agent ID has been attached.
pub(crate) fn emit_session_agent_index(
    indexer_tx: &crate::indexer_queue::IndexerSlot,
    attention: &crate::agent_interactive::HostAttentionSink,
    sid: &str,
) {
    if let Some(agent_id) = attention.agent_id() {
        crate::indexer_queue::emit_index(
            indexer_tx,
            crate::indexer::IndexEvent::SessionAgent {
                session_id: sid.to_owned(),
                agent_id,
            },
        );
    }
}

/// Executes indexer, attention, catalog-push, and idle-waiter effects strictly outside the
/// [`crate::agent_session_world::AgentSessionWorld`] lock.
pub(crate) fn dispatch_world_effects(
    effects: Vec<SessionWorldEffect>,
    indexer_tx: &crate::indexer_queue::IndexerSlot,
    attention: &crate::agent_interactive::HostAttentionSink,
    idle_notify: &tokio::sync::Notify,
) -> Vec<(String, Option<String>)> {
    let mut created_user = Vec::new();
    let emit_agent = |sid: &str| emit_session_agent_index(indexer_tx, attention, sid);
    for eff in effects {
        match eff {
            SessionWorldEffect::EmitUserSessionCreated { session_id, cwd } => {
                created_user.push((session_id, cwd));
            }
            SessionWorldEffect::EmitSessionAgent { session_id } => emit_agent(&session_id),
            SessionWorldEffect::EmitTurnFinished { session_id, finish } => {
                emit_agent(&session_id);
                finish.emit_index_events(indexer_tx, session_id);
            }
            SessionWorldEffect::EmitChildExited { session_ids } => {
                crate::indexer_queue::emit_index(
                    indexer_tx,
                    crate::indexer::IndexEvent::ChildExited(session_ids),
                );
            }
            SessionWorldEffect::NotifyAttentionChanged { session_id } => {
                attention.notify_attention_changed(session_id.as_deref());
            }
            SessionWorldEffect::DispatchInteractivePush {
                kind,
                session_id,
                frame,
            } => attention.dispatch_interactive_push(kind, session_id, &frame),
            SessionWorldEffect::BroadcastCatalogChanged {
                rev,
                reason,
                session_id,
                session,
            } => attention.notify_catalog_changed(rev, reason, session_id, session),
            SessionWorldEffect::NotifyIdle => idle_notify.notify_waiters(),
        }
    }
    created_user
}
