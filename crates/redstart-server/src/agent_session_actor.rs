//! Single-owner session lifecycle actor handle (`AgentSessionActor`).
//!
//! Owns [`AgentSessionWorld`] behind a single leaf mutex (never held across `.await` and never
//! nested with any other subsystem lock), publishes strictly monotonic immutable
//! [`AgentSessionSnapshot`] values on `tokio::sync::watch`, and executes all emitted
//! [`SessionWorldEffect`] side effects strictly outside the lock.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde_json::Value;
use tokio::sync::{broadcast, watch};

use crate::agent::AgentHandle;
use crate::agent_auto_close::{AutoCloseRunningGuard, BgSessionCreateGuard, SessionOpenGuard};
use crate::agent_frame_security::frame_has_json_escapes;
use crate::agent_interactive::{
    CreatedSessionEvent, HostAttentionSink, InteractiveKind, PendingInteractiveSnapshot,
    ResolvedInteractive, extract_client_response_id_json,
};
use crate::agent_session_world::{AgentSessionSnapshot, AgentSessionWorld, SessionWorldEffect};
use crate::agent_turn_coord::ActiveTurnInfo;
use crate::db::ServerDb;

/// Single-writer coordinator for per-agent session lifecycle, live-empty cache, auto-close pins,
/// loaded session membership, child generation, and running state.
#[derive(Clone)]
pub(crate) struct AgentSessionActor {
    world: Arc<Mutex<AgentSessionWorld>>,
    snapshot_tx: watch::Sender<Arc<AgentSessionSnapshot>>,
    child_gen_tx: watch::Sender<u64>,
    attention: HostAttentionSink,
}

impl Default for AgentSessionActor {
    fn default() -> Self {
        let world = AgentSessionWorld::default();
        let initial = world.snapshot();
        let (snapshot_tx, _) = watch::channel(initial);
        let (child_gen_tx, _) = watch::channel(0u64);
        Self {
            world: Arc::new(Mutex::new(world)),
            snapshot_tx,
            child_gen_tx,
            attention: HostAttentionSink::default(),
        }
    }
}

impl AgentSessionActor {
    fn lock_world(&self) -> std::sync::MutexGuard<'_, AgentSessionWorld> {
        self.world
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Runs a mutation against [`AgentSessionWorld`], publishing an atomic `watch` snapshot
    /// whenever `changed` is `true` while holding the single leaf lock so published `rev`s are
    /// strictly monotonic.
    fn mutate<R>(&self, f: impl FnOnce(&mut AgentSessionWorld) -> (R, bool)) -> R {
        let mut world = self.lock_world();
        let (res, changed) = f(&mut world);
        if changed {
            self.snapshot_tx.send_replace(world.snapshot());
        }
        res
    }

    fn apply_attention_effects(&self, effects: &[SessionWorldEffect]) {
        for eff in effects {
            match eff {
                SessionWorldEffect::NotifyAttentionChanged { session_id } => {
                    self.attention
                        .notify_attention_changed(session_id.as_deref());
                }
                SessionWorldEffect::DispatchInteractivePush {
                    kind,
                    session_id,
                    frame,
                } => {
                    self.attention
                        .dispatch_interactive_push(*kind, session_id.clone(), frame);
                }
                SessionWorldEffect::EmitUserSessionCreated { .. }
                | SessionWorldEffect::EmitSessionAgent { .. } => {}
            }
        }
    }

    // --- Zero-lock atomic snapshot & generation subscriptions ---

    /// Returns the latest immutable point-in-time [`AgentSessionSnapshot`] without acquiring
    /// the writer mutex.
    #[must_use]
    pub(crate) fn snapshot(&self) -> Arc<AgentSessionSnapshot> {
        self.snapshot_tx.borrow().clone()
    }

    /// Subscribes to atomic [`AgentSessionSnapshot`] updates.
    #[must_use]
    pub(crate) fn subscribe_snapshot(&self) -> watch::Receiver<Arc<AgentSessionSnapshot>> {
        self.snapshot_tx.subscribe()
    }

    /// Subscribes to ACP child-process generation updates.
    #[must_use]
    pub(crate) fn child_generation(&self) -> watch::Receiver<u64> {
        self.child_gen_tx.subscribe()
    }

    #[must_use]
    pub(crate) fn current_child_gen(&self) -> u64 {
        *self.child_gen_tx.borrow()
    }

    #[must_use]
    pub(crate) fn is_running(&self) -> bool {
        self.snapshot_tx.borrow().running
    }

    pub(crate) fn set_running(&self, running: bool) {
        self.mutate(|w| ((), w.set_running(running)));
    }

    /// Atomically resets per-child state (`live_empty`, `interactive`, `pending`), bumps
    /// `child_gen` and `rev`, publishes a fresh snapshot, and dispatches attention notifications
    /// strictly outside the lock. Returns `(next_child_gen, interrupted_bg_session_ids)`.
    pub(crate) fn reset_for_new_child(&self) -> (u64, Vec<String>) {
        let now = Instant::now();
        let (next_gen, bg_sids, effects) = self.mutate(|w| {
            let (g, bg, effs) = w.reset_for_new_child(now);
            self.child_gen_tx.send_replace(g);
            ((g, bg, effs), true)
        });
        self.apply_attention_effects(&effects);
        (next_gen, bg_sids)
    }

    // --- Inbound / outbound ACP frame transitions ---

    pub(crate) fn observe_stdin_line(&self, line: &str) {
        let effects = self.mutate(|w| {
            let (changed, effs) = w.observe_stdin_line(line);
            (effs, changed)
        });
        self.apply_attention_effects(&effects);
    }

    /// Observes an inbound retry line only if `child_gen` still equals `expected_gen`.
    /// Returns `true` when the generation matched and the transition was applied.
    pub(crate) fn observe_stdin_line_if_gen(&self, expected_gen: u64, line: &str) -> bool {
        let (matched, effects) = self.mutate(|w| {
            if w.child_gen() != expected_gen {
                return ((false, Vec::new()), false);
            }
            let (changed, effs) = w.observe_stdin_line(line);
            ((true, effs), changed)
        });
        if matched {
            self.apply_attention_effects(&effects);
        }
        matched
    }

    /// Atomically observes an outbound ACP stdout frame across all session state (including
    /// pending interactive prompts), then dispatches attention/push effects outside the lock.
    /// Returns `(created_event, effects)` so the supervisor can emit indexer events outside locks.
    pub(crate) fn observe_stdout_line(
        &self,
        line: &str,
        is_loading: bool,
    ) -> (Option<CreatedSessionEvent>, Vec<SessionWorldEffect>) {
        let now = Instant::now();
        let (created, effects) = self.mutate(|w| {
            let (ev, changed, effs) = w.observe_stdout_line(line, is_loading, now);
            ((ev, effs), changed)
        });
        self.apply_attention_effects(&effects);
        (created, effects)
    }

    pub(crate) fn note_user_session_created(&self, session_id: &str) {
        let now = Instant::now();
        self.mutate(|w| ((), w.note_user_session_created(session_id, now)));
    }

    pub(crate) fn update_live_empty_config_options(
        &self,
        session_id: &str,
        config_options: &Value,
    ) {
        self.lock_world()
            .update_live_empty_config_options(session_id, config_options);
    }

    #[must_use]
    pub(crate) fn try_handle_live_empty_load(&self, line: &str) -> Option<String> {
        self.lock_world().try_handle_live_empty_load(line)
    }

    #[must_use]
    pub(crate) fn is_user_live_empty(&self, session_id: &str) -> bool {
        self.lock_world().is_user_live_empty(session_id)
    }

    #[must_use]
    pub(crate) fn live_empty_session_cwd(&self, session_id: &str) -> Option<String> {
        self.snapshot()
            .live_empty_cwds
            .get(session_id.trim())
            .cloned()
    }

    /// Atomically verifies idle-closeability, idle-close/hibernation authorization, and records
    /// the `session/close` frame (evicting session state and pending prompts) under the single
    /// world lock, then dispatches attention notifications strictly outside the lock.
    pub(crate) fn try_authorize_and_record_idle_close(
        &self,
        session_id: &str,
        close_req: &str,
        hibernation_clients: Option<bool>,
    ) -> bool {
        let now = Instant::now();
        let (committed, effects) = self.mutate(|w| {
            let (ok, changed, effs) = w.try_authorize_and_record_idle_close(
                session_id,
                close_req,
                hibernation_clients,
                now,
            );
            ((ok, effs), changed)
        });
        if committed {
            self.apply_attention_effects(&effects);
        }
        committed
    }

    // --- Auto-close & pin guards ---

    pub(crate) fn begin_session_open(
        &self,
        agent: Option<AgentHandle>,
        session_id: &str,
    ) -> SessionOpenGuard {
        let sid = session_id.trim();
        if sid.is_empty() {
            return SessionOpenGuard::for_actor(self.clone(), None, None, 0);
        }
        let open_seq = self.lock_world().begin_session_open_at(sid, Instant::now());
        SessionOpenGuard::for_actor(self.clone(), agent, Some(sid.to_owned()), open_seq)
    }

    pub(crate) fn finish_session_open(
        &self,
        mut guard: SessionOpenGuard,
        should_sweep: bool,
        can_sweep: bool,
        db: Option<ServerDb>,
    ) -> Option<AutoCloseRunningGuard> {
        let (sid, open_seq) = guard.disarm_for_finish();
        self.lock_world()
            .finish_session_open(sid, open_seq, should_sweep, can_sweep, db)
            .then(|| AutoCloseRunningGuard::for_actor(self.clone()))
    }

    pub(crate) fn unpin_open_on_drop(&self, sid: &str, open_seq: u64) -> bool {
        self.lock_world().unpin_open_on_drop(sid, open_seq)
    }

    pub(crate) fn begin_bg_session_create(
        &self,
        agent: Option<AgentHandle>,
        req_id: &str,
    ) -> BgSessionCreateGuard {
        let req_id = req_id.trim();
        if req_id.is_empty() {
            return BgSessionCreateGuard::for_actor(self.clone(), None, None, 0);
        }
        let waiter_id = self.lock_world().begin_bg_session_create(req_id);
        BgSessionCreateGuard::for_actor(self.clone(), agent, Some(req_id.to_owned()), waiter_id)
    }

    pub(crate) fn unpin_bg_create_on_drop(
        &self,
        req_id: &str,
        waiter_id: u64,
        reserved: bool,
    ) -> bool {
        self.lock_world()
            .unpin_bg_create_on_drop(req_id, waiter_id, reserved)
    }

    pub(crate) fn request_sweep(
        &self,
        keep_session_id: &str,
        db: Option<ServerDb>,
    ) -> Option<AutoCloseRunningGuard> {
        self.lock_world()
            .request_sweep_at(keep_session_id, db, Instant::now())
            .then(|| AutoCloseRunningGuard::for_actor(self.clone()))
    }

    pub(crate) fn request_resweep_current(&self) -> Option<AutoCloseRunningGuard> {
        self.lock_world()
            .request_resweep_current()
            .then(|| AutoCloseRunningGuard::for_actor(self.clone()))
    }

    pub(crate) fn snapshot_for_sweep_pass(&self) -> Option<(String, u64, Option<ServerDb>)> {
        self.lock_world().snapshot_for_sweep_pass()
    }

    pub(crate) fn try_finish_or_next_sweep_pass(
        &self,
        handled_seq: u64,
    ) -> Option<(String, u64, Option<ServerDb>)> {
        self.lock_world().try_finish_or_next_sweep_pass(handled_seq)
    }

    pub(crate) fn clear_sweep_running(&self) {
        self.lock_world().clear_sweep_running();
    }

    #[must_use]
    pub(crate) fn is_protected(&self, session_id: &str) -> bool {
        self.lock_world().is_protected(session_id)
    }

    #[must_use]
    pub(crate) fn try_authorize_hibernation(
        &self,
        session_id: &str,
        has_connected_clients: bool,
        clear_keep: bool,
    ) -> bool {
        self.lock_world().try_authorize_hibernation_at(
            session_id,
            has_connected_clients,
            clear_keep,
            Instant::now(),
        )
    }

    // --- Interactive membership, background tools & pending prompts ---

    pub(crate) fn set_agent_id(&self, agent_id: String) {
        self.attention.set_agent_id(agent_id);
    }

    pub(crate) fn set_phone_action_tx(&self, tx: broadcast::Sender<String>) {
        self.attention.set_phone_action_tx(tx);
    }

    pub(crate) fn set_push_dispatcher(&self, push: crate::push_dispatch::PushDispatcher) {
        self.attention.set_push_dispatcher(push);
    }

    pub(crate) fn emit_session_agent(&self, slot: &crate::indexer_queue::IndexerSlot, sid: &str) {
        if let Some(agent_id) = self.attention.agent_id() {
            crate::indexer_queue::emit_index(
                slot,
                crate::indexer_queue::IndexEvent::SessionAgent {
                    session_id: sid.to_owned(),
                    agent_id,
                },
            );
        }
    }

    pub(crate) fn unregister_pending_prompt(&self, session_id: &str, id: &Value) {
        self.lock_world().unregister_pending_prompt(session_id, id);
    }

    pub(crate) fn unregister_pending_load(&self, session_id: &str, id: &Value) {
        self.lock_world().unregister_pending_load(session_id, id);
    }

    #[must_use]
    pub(crate) fn open_background_turns(&self) -> Vec<ActiveTurnInfo> {
        self.lock_world().open_background_turns_at(Instant::now())
    }

    pub(crate) fn extend_background_session_ids(&self, out: &mut Vec<String>) {
        for turn in self.open_background_turns() {
            if !out.contains(&turn.session_id) {
                out.push(turn.session_id);
            }
        }
    }

    #[must_use]
    pub(crate) fn has_open_background_tool(&self, session_id: &str) -> bool {
        self.lock_world()
            .has_open_background_tool_at(session_id, Instant::now())
    }

    #[must_use]
    pub(crate) fn loaded_sessions_except(&self, keep_sid: &str) -> Vec<String> {
        self.lock_world().loaded_sessions_except(keep_sid)
    }

    #[must_use]
    pub(crate) fn is_session_loaded(&self, session_id: &str) -> bool {
        self.snapshot().loaded_sessions.contains(session_id)
    }

    #[must_use]
    pub(crate) fn is_native_session(&self, session_id: &str) -> bool {
        self.lock_world().is_native_session(session_id)
    }

    #[must_use]
    pub(crate) fn is_idle_closeable(&self, session_id: &str) -> bool {
        self.lock_world()
            .is_idle_closeable_at(session_id, Instant::now())
    }

    #[must_use]
    pub(crate) fn resolve_by_client_response(&self, line: &str) -> Option<ResolvedInteractive> {
        if (!frame_has_json_escapes(line) && !line.contains("\"id\""))
            || self.lock_world().pending().is_empty()
        {
            return None;
        }
        let resp_id_json = extract_client_response_id_json(line)?;
        let resolved = self
            .lock_world()
            .pending_mut()
            .resolve_by_request_id_json(&resp_id_json)?;
        self.attention
            .notify_attention_changed(Some(&resolved.session_id));
        Some(resolved)
    }

    #[must_use]
    pub(crate) fn peek_pending(
        &self,
        kind: InteractiveKind,
        session_id: &str,
        request_id_json: &str,
    ) -> Option<PendingInteractiveSnapshot> {
        self.lock_world()
            .pending()
            .peek(kind, session_id, request_id_json)
    }

    #[must_use]
    pub(crate) fn resolve_by_key(
        &self,
        kind: InteractiveKind,
        session_id: &str,
        request_id_json: &str,
    ) -> Option<ResolvedInteractive> {
        let resolved =
            self.lock_world()
                .pending_mut()
                .resolve_by_key(kind, session_id, request_id_json)?;
        self.attention
            .notify_attention_changed(Some(&resolved.session_id));
        Some(resolved)
    }

    #[must_use]
    pub(crate) fn all_pending(&self) -> Vec<PendingInteractiveSnapshot> {
        self.lock_world().pending().all_pending()
    }

    pub(crate) fn clear_session_pending(&self, session_id: &str) {
        if self.lock_world().pending_mut().clear_session(session_id) {
            self.attention.notify_attention_changed(Some(session_id));
        }
    }

    #[must_use]
    pub(crate) fn pending_for_session(&self, session_id: &str) -> (Vec<Value>, Vec<Value>) {
        self.lock_world().pending().pending_for_session(session_id)
    }

    #[must_use]
    pub(crate) fn has_pending_interactive(&self, session_id: &str) -> bool {
        self.lock_world().pending().has_for_session(session_id)
    }
}
