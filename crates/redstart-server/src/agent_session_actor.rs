//! Single-owner session & turn lifecycle actor handle (`AgentSessionActor`).
//!
//! Owns [`AgentSessionWorld`] behind a single leaf mutex (never held across `.await` and never
//! nested with any other subsystem lock), publishes strictly monotonic immutable
//! [`AgentSessionSnapshot`] values on `tokio::sync::watch`, and executes all emitted
//! [`SessionWorldEffect`] side effects strictly outside the lock.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde_json::Value;
use tokio::sync::{Notify, broadcast, watch};

use crate::agent_auto_close::AutoCloseView;
use crate::agent_interactive::{
    HostAttentionSink, InteractiveKind, PendingInteractiveSnapshot, ResolvedInteractive,
    extract_client_response_id_json,
};
use crate::agent_prompt_wait::ActiveTurnInfo;
use crate::agent_session_snapshot::StdoutDispatchResult;
use crate::agent_session_world::{
    AgentSessionSnapshot, AgentSessionWorld, SessionWorldEffect, StdoutWorldOutcome,
};
use crate::agent_turn_coord::ActiveTurnTracker;
use crate::indexer::IndexEvent;
use crate::indexer_queue::{IndexerSlot, emit_index};

/// Single-writer coordinator for per-agent session lifecycle, active turns, `session/load`
/// replays, live-empty cache, auto-close pins, pending interactive prompts, child generation,
/// and running state.
#[derive(Clone)]
pub(crate) struct AgentSessionActor {
    world: Arc<Mutex<AgentSessionWorld>>,
    snapshot_tx: watch::Sender<Arc<AgentSessionSnapshot>>,
    child_gen_tx: watch::Sender<u64>,
    idle_notify: Arc<Notify>,
    indexer_tx: IndexerSlot,
    attention: HostAttentionSink,
}

impl Default for AgentSessionActor {
    fn default() -> Self {
        Self::with_indexer(Arc::new(Mutex::new(None)))
    }
}

impl AgentSessionActor {
    #[must_use]
    pub(crate) fn with_indexer(indexer_tx: IndexerSlot) -> Self {
        let world = AgentSessionWorld::default();
        let initial = world.snapshot();
        let (snapshot_tx, _) = watch::channel(initial);
        let (child_gen_tx, _) = watch::channel(0u64);
        Self {
            world: Arc::new(Mutex::new(world)),
            snapshot_tx,
            child_gen_tx,
            idle_notify: Arc::new(Notify::new()),
            indexer_tx,
            attention: HostAttentionSink::default(),
        }
    }

    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_indexer_slot(mut self, indexer_tx: IndexerSlot) -> Self {
        self.indexer_tx = indexer_tx;
        self
    }

    #[cfg(test)]
    #[must_use]
    pub(crate) fn is_world_locked(&self) -> bool {
        self.world.try_lock().is_err()
    }

    pub(crate) fn lock_world(&self) -> std::sync::MutexGuard<'_, AgentSessionWorld> {
        self.world
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Runs a mutation against [`AgentSessionWorld`], publishing an atomic `watch` snapshot
    /// whenever `changed` is `true` while holding the single leaf lock so published `rev`s are
    /// strictly monotonic.
    pub(crate) fn mutate<R>(&self, f: impl FnOnce(&mut AgentSessionWorld) -> (R, bool)) -> R {
        let mut world = self.lock_world();
        let (res, changed) = f(&mut world);
        if changed {
            self.snapshot_tx.send_replace(world.snapshot());
        }
        res
    }

    #[must_use]
    pub(crate) fn idle_notify(&self) -> &Arc<Notify> {
        &self.idle_notify
    }

    /// Executes indexer, attention, push, and idle-waiter effects strictly outside the world lock;
    /// returns any `(session_id, cwd)` pairs needing supervisor-level `SessionCreated` emission.
    pub(crate) fn apply_effects(
        &self,
        effects: Vec<SessionWorldEffect>,
    ) -> Vec<(String, Option<String>)> {
        let mut created_user = Vec::new();
        for eff in effects {
            match eff {
                SessionWorldEffect::EmitUserSessionCreated { session_id, cwd } => {
                    created_user.push((session_id, cwd));
                }
                SessionWorldEffect::EmitSessionAgent { session_id } => {
                    self.emit_session_agent(&self.indexer_tx, &session_id);
                }
                SessionWorldEffect::EmitTurnFinished { session_id, finish } => {
                    self.emit_session_agent(&self.indexer_tx, &session_id);
                    finish.emit_index_events(&self.indexer_tx, session_id);
                }
                SessionWorldEffect::EmitChildExited { session_ids } => {
                    emit_index(&self.indexer_tx, IndexEvent::ChildExited(session_ids));
                }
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
                        .dispatch_interactive_push(kind, session_id, &frame);
                }
                SessionWorldEffect::NotifyIdle => {
                    self.idle_notify.notify_waiters();
                }
            }
        }
        created_user
    }

    // --- Zero-lock atomic snapshot & generation subscriptions ---

    #[must_use]
    pub(crate) fn snapshot(&self) -> Arc<AgentSessionSnapshot> {
        self.snapshot_tx.borrow().clone()
    }

    #[must_use]
    pub(crate) fn subscribe_snapshot(&self) -> watch::Receiver<Arc<AgentSessionSnapshot>> {
        self.snapshot_tx.subscribe()
    }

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

    /// Atomically resets per-child state (`turns`, `loads`, `live_empty`, `interactive`,
    /// `pending`), bumps `child_gen` and `rev`, publishes a fresh snapshot, and dispatches
    /// `ChildExited` / attention / idle notifications strictly outside the lock.
    pub(crate) fn reset_for_new_child(&self) -> u64 {
        let now = Instant::now();
        let (next_gen, effects) = self.mutate(|w| {
            let (g, effs) = w.reset_for_new_child(now);
            self.child_gen_tx.send_replace(g);
            ((g, effs), true)
        });
        let _ = self.apply_effects(effects);
        next_gen
    }

    #[cfg(test)]
    pub(crate) fn reset_turns_only(&self) {
        let now = Instant::now();
        let effects = self.mutate(|w| {
            let mut interrupted = w.turns.reset();
            for turn in w.open_background_turns_at(now) {
                if !interrupted.contains(&turn.session_id) {
                    interrupted.push(turn.session_id);
                }
            }
            let mut effs = Vec::new();
            if !interrupted.is_empty() {
                effs.push(SessionWorldEffect::EmitChildExited {
                    session_ids: interrupted,
                });
            }
            effs.push(SessionWorldEffect::NotifyIdle);
            w.bump_rev();
            (effs, true)
        });
        let _ = self.apply_effects(effects);
    }

    // --- Inbound / outbound ACP frame transitions ---

    #[cfg(test)]
    pub(crate) fn observe_stdin_line(&self, line: &str) {
        let _ = self.observe_stdin_and_commit(line.to_owned(), |_| {});
    }

    fn commit_stdin_if(
        &self,
        line: String,
        commit: impl FnOnce(String),
        f: impl FnOnce(&mut AgentSessionWorld, &str, Instant) -> (bool, bool, Vec<SessionWorldEffect>),
    ) -> Option<u64> {
        let now = Instant::now();
        let (commit_seq, effects) = self.mutate(|w| {
            let (ok, changed, effs) = f(w, &line, now);
            let seq = ok.then(|| {
                let s = w.next_stdin_seq();
                commit(line);
                s
            });
            ((seq, effs), changed)
        });
        if commit_seq.is_some() {
            let _ = self.apply_effects(effects);
        }
        commit_seq
    }

    pub(crate) fn observe_stdin_and_commit(
        &self,
        line: String,
        commit: impl FnOnce(String),
    ) -> u64 {
        self.commit_stdin_if(line, commit, |w, l, now| {
            let (changed, effs) = w.observe_stdin_line(l, now);
            (true, changed, effs)
        })
        .unwrap_or(0)
    }

    /// Atomically verifies `expected_gen` (both `child_gen` and `turns.reset_gen`), observes
    /// `line`, and runs `commit(line)` under the single world lock before applying effects.
    pub(crate) fn observe_stdin_if_gen_and_commit(
        &self,
        expected_gen: u64,
        line: String,
        commit: impl FnOnce(String),
    ) -> bool {
        self.commit_stdin_if(line, commit, |w, l, now| {
            if w.child_gen() != expected_gen || w.turns.reset_gen() != expected_gen {
                return (false, false, Vec::new());
            }
            let (changed, effs) = w.observe_stdin_line(l, now);
            (true, changed, effs)
        })
        .is_some()
    }

    /// Atomically verifies `session_id` has no active turn, records `session/load` across
    /// `loads`, `live_empty`, and `interactive` under the single world lock, and runs
    /// `commit(line)` before releasing the lock so `stdin_tx` FIFO order matches world order.
    pub(crate) fn try_record_load_if_idle(
        &self,
        session_id: &str,
        req_id: Value,
        line: String,
        commit: impl FnOnce(String),
    ) -> Option<u64> {
        self.commit_stdin_if(line, commit, |w, l, now| {
            w.try_record_load_if_idle(session_id, req_id, l, now)
        })
    }

    /// Atomically observes one outbound ACP stdout frame across turns, loads, live-empty,
    /// interactive membership, pending prompts, and auto-close, then executes side effects
    /// outside the lock.
    pub(crate) fn observe_stdout_line(
        &self,
        line: &str,
        is_loading_hint: bool,
    ) -> StdoutDispatchResult {
        let now = Instant::now();
        let out: StdoutWorldOutcome = self.mutate(|w| {
            let out = w.observe_stdout_line(line, is_loading_hint, now);
            let changed = out.snapshot_changed;
            (out, changed)
        });
        let created_user_sessions = self.apply_effects(out.effects);
        StdoutDispatchResult {
            finished_session_id: out.finished_session_id,
            loading_session_id: out.loading_session_id,
            created_user_sessions,
        }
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

    /// Atomically verifies turn generation, zero active turns/loads/pending prompts/bg tools,
    /// auto-close/hibernation authorization, records `session/close` under the single lock, and
    /// runs `commit(close_req)` before releasing the lock so `stdin_tx` FIFO order matches world
    /// observation order.
    pub(crate) fn try_authorize_and_record_idle_close(
        &self,
        expected_turn_gen: Option<u64>,
        session_id: &str,
        close_req: String,
        hibernation_clients: Option<bool>,
        commit: impl FnOnce(String),
    ) -> Option<u64> {
        self.commit_stdin_if(close_req, commit, |w, req, now| {
            w.try_authorize_and_record_idle_close(
                expected_turn_gen,
                session_id,
                req,
                hibernation_clients,
                now,
            )
        })
    }

    #[must_use]
    pub(crate) fn turns(&self) -> ActiveTurnTracker {
        ActiveTurnTracker::from_actor(self.clone())
    }

    #[must_use]
    pub(crate) fn auto_close(&self) -> AutoCloseView<'_> {
        AutoCloseView::new(self)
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

    pub(crate) fn emit_session_agent(&self, slot: &IndexerSlot, sid: &str) {
        if let Some(agent_id) = self.attention.agent_id() {
            emit_index(
                slot,
                IndexEvent::SessionAgent {
                    session_id: sid.to_owned(),
                    agent_id,
                },
            );
        }
    }

    #[must_use]
    pub(crate) fn active_turns_live(&self) -> Vec<ActiveTurnInfo> {
        let now = Instant::now();
        let mut world = self.lock_world();
        crate::agent_prompt_wait::merge_active_and_bg_turns(
            world.turns.active_turns_snapshot(),
            world.open_background_turns_at(now),
        )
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

    #[cfg(test)]
    #[must_use]
    pub(crate) fn is_idle_closeable(&self, session_id: &str) -> bool {
        let now = Instant::now();
        let mut world = self.lock_world();
        !world.turns.has_active_turn(session_id)
            && !world
                .turns
                .is_loading_at(session_id, tokio::time::Instant::from_std(now))
            && world.is_idle_closeable_at(session_id, now)
    }

    #[must_use]
    pub(crate) fn resolve_by_client_response(&self, line: &str) -> Option<ResolvedInteractive> {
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

    #[must_use]
    pub(crate) fn pending_for_session(&self, session_id: &str) -> (Vec<Value>, Vec<Value>) {
        self.lock_world().pending().pending_for_session(session_id)
    }

    #[must_use]
    pub(crate) fn has_pending_interactive(&self, session_id: &str) -> bool {
        self.lock_world().pending().has_for_session(session_id)
    }
}
