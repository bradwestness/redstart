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

/// Summary returned to `SupervisorState::deliver_stdout_frame` after
/// [`crate::agent_session_actor::AgentSessionActor::observe_stdout_line`] executes effects.
#[derive(Debug, Default)]
pub(crate) struct StdoutDispatchResult {
    pub(crate) finished_session_id: Option<String>,
    pub(crate) loading_session_id: Option<String>,
    pub(crate) created_user_sessions: Vec<(String, Option<String>)>,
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
