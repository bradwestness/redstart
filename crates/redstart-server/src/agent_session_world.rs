//! Pure, lock-free session lifecycle state machine (`AgentSessionWorld`) and immutable
//! point-in-time snapshot (`AgentSessionSnapshot`).
//!
//! All transitions are pure synchronous functions with zero locks and zero `.await` points:
//! side effects (indexer writes, pending interactive prompt mutations) are returned as explicit
//! [`SessionWorldEffect`] values and executed by [`crate::agent_session_actor::AgentSessionActor`]
//! after releasing the single world lock.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use serde_json::Value;

use crate::agent_auto_close_state::AutoCloseState;
use crate::agent_frame_security::frame_has_json_escapes;
use crate::agent_interactive::{CreatedSessionEvent, InteractiveKind, PendingInteractiveState};
use crate::agent_interactive_state::InteractiveState;
use crate::agent_live_empty::{LiveEmptyState, LiveEmptyUserSession};
use crate::agent_turn_coord::ActiveTurnInfo;
use crate::db::ServerDb;

/// Immutable, point-in-time session lifecycle snapshot published on `tokio::sync::watch`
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
        }
    }
}

/// Side effects emitted by pure [`AgentSessionWorld`] transitions for execution outside the lock.
#[derive(Debug)]
pub(crate) enum SessionWorldEffect {
    EmitUserSessionCreated {
        session_id: String,
        cwd: Option<String>,
    },
    EmitSessionAgent {
        session_id: String,
    },
    NotifyAttentionChanged {
        session_id: Option<String>,
    },
    DispatchInteractivePush {
        kind: InteractiveKind,
        session_id: String,
        frame: Value,
    },
}

/// Plain, lock-free session lifecycle world owned exclusively by
/// [`crate::agent_session_actor::AgentSessionActor`].
#[derive(Default)]
pub(crate) struct AgentSessionWorld {
    rev: u64,
    child_gen: u64,
    running: bool,
    live_empty: LiveEmptyState,
    auto_close: AutoCloseState,
    interactive: InteractiveState,
    pending: PendingInteractiveState,
}

impl AgentSessionWorld {
    #[must_use]
    pub(crate) fn snapshot(&self) -> Arc<AgentSessionSnapshot> {
        Arc::new(AgentSessionSnapshot {
            rev: self.rev,
            child_gen: self.child_gen,
            running: self.running,
            loaded_sessions: Arc::new(self.interactive.loaded_set_snapshot()),
            loaded_order: Arc::new(self.interactive.loaded_order_snapshot()),
            live_empty_user: Arc::new(self.live_empty.user_sessions()),
            live_empty_hidden_ids: Arc::new(
                self.live_empty.non_user_session_ids().into_iter().collect(),
            ),
            live_empty_cwds: Arc::new(self.live_empty.cwd_map()),
        })
    }

    #[must_use]
    pub(crate) const fn child_gen(&self) -> u64 {
        self.child_gen
    }

    /// Sets the running flag; returns `true` if it changed (requiring snapshot publication).
    pub(crate) fn set_running(&mut self, running: bool) -> bool {
        if self.running == running {
            return false;
        }
        self.running = running;
        self.rev = self.rev.wrapping_add(1);
        true
    }

    /// Atomically resets per-child state (`live_empty`, `interactive`, `pending`), bumps
    /// `child_gen` and `rev`, and returns `(next_gen, interrupted_bg_session_ids, effects)` so
    /// callers can emit `ChildExited` and attention notifications without racing the reset.
    pub(crate) fn reset_for_new_child(
        &mut self,
        now: Instant,
    ) -> (u64, Vec<String>, Vec<SessionWorldEffect>) {
        let bg_sids: Vec<String> = self
            .interactive
            .open_background_turns_at(now)
            .into_iter()
            .map(|t| t.session_id)
            .collect();
        self.child_gen = self.child_gen.wrapping_add(1);
        self.rev = self.rev.wrapping_add(1);
        self.live_empty.reset();
        self.interactive.reset();
        let mut effects = Vec::new();
        if self.pending.reset() {
            effects.push(SessionWorldEffect::NotifyAttentionChanged { session_id: None });
        }
        (self.child_gen, bg_sids, effects)
    }

    fn record_pending(
        &mut self,
        kind: InteractiveKind,
        val: Value,
        effects: &mut Vec<SessionWorldEffect>,
    ) {
        if let Some(sid) = self.pending.record(kind, &val) {
            effects.push(SessionWorldEffect::NotifyAttentionChanged {
                session_id: Some(sid.clone()),
            });
            effects.push(SessionWorldEffect::DispatchInteractivePush {
                kind,
                session_id: sid,
                frame: val,
            });
        }
    }

    /// Atomically observes one inbound ACP stdin JSON-RPC line across `live_empty`, `interactive`,
    /// and `pending`. Returns `(snapshot_changed, effects)`.
    pub(crate) fn observe_stdin_line(&mut self, line: &str) -> (bool, Vec<SessionWorldEffect>) {
        if !frame_has_json_escapes(line) && !line.contains("\"method\"") {
            return (false, Vec::new());
        }
        let Ok(val) = serde_json::from_str::<Value>(line) else {
            return (false, Vec::new());
        };
        let empty_changed = self.live_empty.observe_stdin_value(&val);
        let (clear_sid, loaded_changed) = self.interactive.observe_stdin_value(&val);
        let mut effects = Vec::new();
        if let Some(sid) = clear_sid
            && self.pending.clear_session(&sid)
        {
            effects.push(SessionWorldEffect::NotifyAttentionChanged {
                session_id: Some(sid),
            });
        }
        let changed = empty_changed || loaded_changed;
        if changed {
            self.rev = self.rev.wrapping_add(1);
        }
        (changed, effects)
    }

    /// Atomically observes one outbound ACP stdout JSON-RPC frame across `live_empty`,
    /// `interactive`, `pending`, and `auto_close` in a single transaction—eliminating lock-release
    /// gaps between session creation, pending interactive prompts, auto-close protection, and
    /// loaded-set visibility.
    ///
    /// Returns `(created_event, snapshot_changed, effects)`.
    pub(crate) fn observe_stdout_line(
        &mut self,
        line: &str,
        is_loading: bool,
        now: Instant,
    ) -> (Option<CreatedSessionEvent>, bool, Vec<SessionWorldEffect>) {
        let Ok(val) = serde_json::from_str::<Value>(line) else {
            return (None, false, Vec::new());
        };
        let mut effects = Vec::new();
        let empty_changed = self.live_empty.observe_stdout_value(&val);

        if let Some(method) = val
            .get("method")
            .and_then(Value::as_str)
            .filter(|m| !m.trim().is_empty())
        {
            match method {
                "elicitation/create" | "session/create_elicitation" => {
                    self.record_pending(InteractiveKind::Elicitation, val, &mut effects);
                }
                "session/request_permission" => {
                    self.record_pending(InteractiveKind::Permission, val, &mut effects);
                }
                "elicitation/complete" => {
                    if let Some(eid) = val
                        .get("params")
                        .and_then(|p| p.get("elicitationId"))
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        && let Some(sid) = self.pending.remove_by_elicitation_id(eid)
                    {
                        effects.push(SessionWorldEffect::NotifyAttentionChanged {
                            session_id: Some(sid),
                        });
                    }
                }
                "session/update" if !is_loading => {
                    self.interactive.observe_background_tool_update(&val, now);
                }
                _ => {}
            }
            if empty_changed {
                self.rev = self.rev.wrapping_add(1);
            }
            return (None, empty_changed, effects);
        }

        let Some(resp_id) = val.get("id") else {
            if empty_changed {
                self.rev = self.rev.wrapping_add(1);
            }
            return (None, empty_changed, effects);
        };

        let outcome = self.interactive.observe_stdout_response(resp_id, &val);
        let mut loaded_changed = outcome.membership_changed;
        let created_ev = if let Some((ev, sid, is_native_new)) = outcome.created {
            match &ev {
                CreatedSessionEvent::User(new_sid) => {
                    self.auto_close.note_session_created_at(new_sid, now);
                    effects.push(SessionWorldEffect::EmitUserSessionCreated {
                        session_id: new_sid.clone(),
                        cwd: self.live_empty.session_cwd(new_sid),
                    });
                }
                CreatedSessionEvent::InternalBg { req_id, session_id } => {
                    let _ = self
                        .auto_close
                        .pin_bg_created_if_waiting(req_id, session_id);
                    effects.push(SessionWorldEffect::EmitSessionAgent {
                        session_id: session_id.clone(),
                    });
                }
            }
            if self.interactive.mark_loaded(&sid, is_native_new) {
                loaded_changed = true;
            }
            Some(ev)
        } else {
            if let Some(sid) = outcome.clear_pending_sid
                && self.pending.clear_session(&sid)
            {
                effects.push(SessionWorldEffect::NotifyAttentionChanged {
                    session_id: Some(sid),
                });
            }
            None
        };

        let changed = empty_changed || loaded_changed;
        if changed {
            self.rev = self.rev.wrapping_add(1);
        }
        (created_ev, changed, effects)
    }

    pub(crate) fn note_user_session_created(&mut self, session_id: &str, now: Instant) -> bool {
        let changed = self.live_empty.mark_user_created(session_id);
        self.auto_close.note_session_created_at(session_id, now);
        if changed {
            self.rev = self.rev.wrapping_add(1);
        }
        changed
    }

    pub(crate) fn update_live_empty_config_options(
        &mut self,
        session_id: &str,
        config_options: &Value,
    ) {
        self.live_empty
            .update_config_options(session_id, config_options);
    }

    #[must_use]
    pub(crate) fn try_handle_live_empty_load(&self, line: &str) -> Option<String> {
        self.live_empty.try_handle_load_or_resume(line)
    }

    #[must_use]
    pub(crate) fn is_user_live_empty(&self, session_id: &str) -> bool {
        self.live_empty.is_user_live_empty(session_id)
    }

    /// Atomically verifies idle-closeability (including zero pending interactive prompts and zero
    /// open background tools), auto-close / hibernation authorization (rejecting protected or
    /// user live-empty sessions during regular sweeps), and records the close frame across
    /// `live_empty`, `interactive`, and `pending`.
    pub(crate) fn try_authorize_and_record_idle_close(
        &mut self,
        session_id: &str,
        close_req: &str,
        hibernation_clients: Option<bool>,
        now: Instant,
    ) -> (bool, bool, Vec<SessionWorldEffect>) {
        if !self.is_idle_closeable_at(session_id, now) {
            return (false, false, Vec::new());
        }
        let allowed = match hibernation_clients {
            Some(has_clients) => {
                self.auto_close
                    .try_authorize_hibernation_at(session_id, has_clients, true, now)
            }
            None => {
                !self.auto_close.is_protected(session_id)
                    && !self.live_empty.is_user_live_empty(session_id)
            }
        };
        if !allowed {
            return (false, false, Vec::new());
        }
        let (changed, effects) = self.observe_stdin_line(close_req);
        (true, changed, effects)
    }

    // --- Auto-close & pin transitions ---

    pub(crate) fn begin_session_open_at(&mut self, sid: &str, now: Instant) -> u64 {
        self.auto_close.begin_session_open_at(sid, now)
    }

    pub(crate) fn finish_session_open(
        &mut self,
        sid: Option<String>,
        open_seq: u64,
        should_sweep: bool,
        can_sweep: bool,
        db: Option<ServerDb>,
    ) -> bool {
        self.auto_close
            .finish_session_open(sid, open_seq, should_sweep, can_sweep, db)
    }

    pub(crate) fn unpin_open_on_drop(&mut self, sid: &str, open_seq: u64) -> bool {
        self.auto_close.unpin_open_on_drop(sid, open_seq)
    }

    pub(crate) fn begin_bg_session_create(&mut self, req_id: &str) -> u64 {
        self.auto_close.begin_bg_session_create(req_id)
    }

    pub(crate) fn unpin_bg_create_on_drop(
        &mut self,
        req_id: &str,
        waiter_id: u64,
        reserved: bool,
    ) -> bool {
        self.auto_close
            .unpin_bg_create_on_drop(req_id, waiter_id, reserved)
    }

    pub(crate) fn request_sweep_at(
        &mut self,
        keep_session_id: &str,
        db: Option<ServerDb>,
        now: Instant,
    ) -> bool {
        self.auto_close.request_sweep_at(keep_session_id, db, now)
    }

    pub(crate) fn request_resweep_current(&mut self) -> bool {
        self.auto_close.request_resweep_current()
    }

    pub(crate) fn snapshot_for_sweep_pass(&self) -> Option<(String, u64, Option<ServerDb>)> {
        self.auto_close.snapshot_for_pass()
    }

    pub(crate) fn try_finish_or_next_sweep_pass(
        &mut self,
        handled_seq: u64,
    ) -> Option<(String, u64, Option<ServerDb>)> {
        self.auto_close.try_finish_or_next(handled_seq)
    }

    pub(crate) fn clear_sweep_running(&mut self) {
        self.auto_close.clear_running();
    }

    #[must_use]
    pub(crate) fn is_protected(&self, session_id: &str) -> bool {
        self.auto_close.is_protected(session_id)
    }

    pub(crate) fn try_authorize_hibernation_at(
        &mut self,
        session_id: &str,
        has_connected_clients: bool,
        clear_keep: bool,
        now: Instant,
    ) -> bool {
        self.auto_close.try_authorize_hibernation_at(
            session_id,
            has_connected_clients,
            clear_keep,
            now,
        )
    }

    // --- Interactive session membership & background tool queries ---

    pub(crate) fn unregister_pending_prompt(&mut self, session_id: &str, id: &Value) {
        self.interactive.unregister_pending_prompt(session_id, id);
    }

    pub(crate) fn unregister_pending_load(&mut self, session_id: &str, id: &Value) {
        self.interactive.unregister_pending_load(session_id, id);
    }

    #[must_use]
    pub(crate) fn open_background_turns_at(&mut self, now: Instant) -> Vec<ActiveTurnInfo> {
        self.interactive.open_background_turns_at(now)
    }

    #[must_use]
    pub(crate) fn has_open_background_tool_at(&mut self, session_id: &str, now: Instant) -> bool {
        self.interactive
            .has_open_background_tool_at(session_id, now)
    }

    #[must_use]
    pub(crate) fn loaded_sessions_except(&self, keep_sid: &str) -> Vec<String> {
        self.interactive.loaded_sessions_except(keep_sid)
    }

    #[must_use]
    pub(crate) fn is_native_session(&self, session_id: &str) -> bool {
        self.interactive.is_native_session(session_id)
    }

    #[must_use]
    pub(crate) fn is_idle_closeable_at(&mut self, session_id: &str, now: Instant) -> bool {
        !self.pending.has_for_session(session_id)
            && self
                .interactive
                .is_idle_closeable_without_pending(session_id, now)
    }

    #[must_use]
    pub(crate) fn pending(&self) -> &PendingInteractiveState {
        &self.pending
    }

    pub(crate) fn pending_mut(&mut self) -> &mut PendingInteractiveState {
        &mut self.pending
    }
}

#[cfg(test)]
#[path = "agent_session_world_tests.rs"]
mod tests;
