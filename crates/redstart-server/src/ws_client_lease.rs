//! Per-WebSocket client connection guard and active-session lease tracking.
//!
//! Each connected ACP WebSocket holds at most one active session lease inside the agent's
//! [`crate::agent_auto_close_state::AutoCloseState`] so concurrent tabs or devices viewing
//! different sessions on the same agent do not evict each other during idle auto-close sweeps.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use serde_json::Value;
use tracing::info;

use crate::agent::AgentHandle;
use crate::agent_auto_close::AutoCloseRunningGuard;
use crate::agent_frame_security::frame_has_json_escapes;

static WS_CLIENT_CONN_SEQ: AtomicU64 = AtomicU64::new(1);

/// Result of inspecting an inbound WebSocket JSON-RPC frame for client session-lease hints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WsLeaseAction {
    /// Explicit `_redstart/viewing_session` notification handled locally (must NOT be forwarded
    /// to the ACP child process).
    Consumed,
    /// Normal ACP request/notification (continue forwarding to the ACP child).
    PassThrough,
}

/// Extracted session lease hint from an inbound WebSocket JSON-RPC frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WsLeaseHint {
    Explicit(Option<String>),
    Implicit(String),
}

/// Parses an inbound WebSocket JSON-RPC frame for either an explicit `_redstart/viewing_session`
/// notification or an implicit session-scoped ACP request (`session/load`, `session/resume`,
/// `session/prompt`, `session/set_mode`, `session/set_config_option`).
#[must_use]
pub(crate) fn extract_ws_lease_hint(line: &str) -> Option<WsLeaseHint> {
    if !frame_has_json_escapes(line) && !line.contains("\"method\"") {
        return None;
    }
    let val = serde_json::from_str::<Value>(line).ok()?;
    let method = val.get("method").and_then(Value::as_str)?;
    let sid = val
        .get("params")
        .and_then(|p| p.get("sessionId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 256)
        .map(ToOwned::to_owned);
    match method {
        "_redstart/viewing_session" => Some(WsLeaseHint::Explicit(sid)),
        "session/load"
        | "session/resume"
        | "session/prompt"
        | "session/set_mode"
        | "session/set_config_option" => sid.map(WsLeaseHint::Implicit),
        _ => None,
    }
}

/// RAII guard tracking both the global `connected_clients` counter and this WebSocket's
/// per-agent active-session lease.
pub(crate) struct WsClientGuard {
    conn_id: u64,
    tracked: bool,
    explicit_lease_seen: AtomicBool,
    agent: AgentHandle,
    counter: Arc<AtomicUsize>,
}

impl WsClientGuard {
    pub(crate) fn new(agent: AgentHandle, counter: Arc<AtomicUsize>) -> (Self, usize) {
        let active = counter.fetch_add(1, Ordering::Relaxed) + 1;
        let conn_id = WS_CLIENT_CONN_SEQ.fetch_add(1, Ordering::Relaxed);
        let tracked = agent
            .sessions
            .lock_world()
            .auto_close
            .register_ws_client(conn_id);
        (
            Self {
                conn_id,
                tracked,
                explicit_lease_seen: AtomicBool::new(false),
                agent,
                counter,
            },
            active,
        )
    }

    /// Updates this WebSocket's session lease from an inbound JSON-RPC frame and returns
    /// [`WsLeaseAction::Consumed`] for host-local `_redstart/viewing_session` notifications.
    ///
    /// Once a connection advertises an explicit `_redstart/viewing_session` lease, subsequent
    /// implicit session-scoped frames (such as Android background session indexing `session/load`
    /// or notification quick-reply `session/prompt`) are ignored so they never hijack the active
    /// viewing lease or evict the user's active session.
    pub(crate) fn observe_inbound(&self, line: &str) -> WsLeaseAction {
        match extract_ws_lease_hint(line) {
            Some(WsLeaseHint::Explicit(sid)) => {
                self.explicit_lease_seen.store(true, Ordering::Relaxed);
                if self.tracked {
                    self.update_lease(sid.as_deref());
                }
                WsLeaseAction::Consumed
            }
            Some(WsLeaseHint::Implicit(sid)) => {
                if self.tracked && !self.explicit_lease_seen.load(Ordering::Relaxed) {
                    self.update_lease(Some(&sid));
                }
                WsLeaseAction::PassThrough
            }
            None => WsLeaseAction::PassThrough,
        }
    }

    fn update_lease(&self, session_id: Option<&str>) {
        let started = self
            .agent
            .sessions
            .lock_world()
            .auto_close
            .set_ws_lease(self.conn_id, session_id);
        self.finish_lease_sweep(started);
    }

    fn finish_lease_sweep(&self, started: bool) {
        if started
            && self.agent.supports_session_close()
            && self.agent.is_running()
            && tokio::runtime::Handle::try_current().is_ok()
        {
            let guard = AutoCloseRunningGuard::for_actor(self.agent.sessions.clone());
            self.agent.spawn_auto_close_sweep_guard(guard);
        } else if started {
            self.agent.sessions.lock_world().auto_close.clear_running();
        }
    }
}

impl Drop for WsClientGuard {
    fn drop(&mut self) {
        let remaining = self
            .counter
            .fetch_sub(1, Ordering::Relaxed)
            .saturating_sub(1);
        let started = if self.tracked {
            self.agent
                .sessions
                .lock_world()
                .auto_close
                .unregister_ws_client(self.conn_id)
        } else {
            self.agent
                .sessions
                .lock_world()
                .auto_close
                .unregister_untracked_ws_client()
        };
        self.finish_lease_sweep(started);
        info!(
            connected_clients = remaining,
            "ACP WebSocket client disconnected (agent remains running)"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_explicit_and_implicit_lease_hints() {
        let explicit = r#"{"jsonrpc":"2.0","method":"_redstart/viewing_session","params":{"sessionId":"s-42"}}"#;
        assert_eq!(
            extract_ws_lease_hint(explicit),
            Some(WsLeaseHint::Explicit(Some("s-42".to_owned())))
        );

        let clear = r#"{"jsonrpc":"2.0","method":"_redstart/viewing_session","params":{}}"#;
        assert_eq!(
            extract_ws_lease_hint(clear),
            Some(WsLeaseHint::Explicit(None))
        );

        let prompt = r#"{"jsonrpc":"2.0","id":1,"method":"session/prompt","params":{"sessionId":"s-7","prompt":[]}}"#;
        assert_eq!(
            extract_ws_lease_hint(prompt),
            Some(WsLeaseHint::Implicit("s-7".to_owned()))
        );

        let list = r#"{"jsonrpc":"2.0","id":2,"method":"session/list","params":{}}"#;
        assert_eq!(extract_ws_lease_hint(list), None);
    }

    #[test]
    fn unleased_ws_protects_keep_from_hibernation_even_when_other_ws_holds_lease() {
        use std::time::Instant;

        use crate::agent_auto_close_state::AutoCloseState;

        let mut state = AutoCloseState::default();
        let t0 = Instant::now();

        // Tab 1 (lease-aware Web UI) connects and leases s-web.
        assert!(state.register_ws_client(1));
        assert!(!state.set_ws_lease(1, Some("s-web")));

        // Client 2 (legacy/unleased Android) connects and opens parked run s-parked via HTTP.
        assert!(state.register_ws_client(2));
        let open_seq = state.begin_session_open_at("s-parked", t0);
        assert!(state.finish_session_open(Some("s-parked".to_owned()), open_seq, true, true, None));
        state.clear_running();

        // Both s-web (leased) and s-parked (keep for unleased client 2) MUST be protected!
        assert!(!state.try_authorize_hibernation_at("s-parked", true, true, t0));
        assert!(!state.try_authorize_hibernation_at("s-web", true, true, t0));
        // Unrelated parked session can still hibernate.
        assert!(state.try_authorize_hibernation_at("s-other", true, true, t0));

        // If Tab 1 switches from s-web to s-parked (vacating s-web -> sweep starts) and then
        // disconnects while unleased Client 2 stays connected, disconnecting Tab 1 MUST NOT clear keep.
        assert!(state.set_ws_lease(1, Some("s-parked")));
        state.clear_running();
        assert!(!state.unregister_ws_client(1));
        assert!(!state.try_authorize_hibernation_at("s-parked", true, true, t0));
        assert_eq!(
            state.snapshot_for_pass().map(|(k, _, _)| k),
            Some("s-parked".to_owned())
        );

        // Once Tab 3 leases s-web and unleased Client 2 disconnects, keep rotates to s-web and
        // s-parked is released for hibernation.
        assert!(state.register_ws_client(3));
        assert!(!state.set_ws_lease(3, Some("s-web")));
        assert!(state.unregister_ws_client(2));
        state.clear_running();
        assert_eq!(
            state.snapshot_for_pass().map(|(k, _, _)| k),
            Some("s-web".to_owned())
        );
        assert!(state.try_authorize_hibernation_at("s-parked", true, true, t0));
        assert!(!state.try_authorize_hibernation_at("s-web", true, true, t0));
    }

    #[test]
    fn overflow_untracked_ws_clients_still_protect_keep_until_disconnect() {
        use std::time::Instant;

        use crate::agent_auto_close_state::AutoCloseState;

        let mut state = AutoCloseState::default();
        let t0 = Instant::now();

        // Fill all tracked slots with lease-aware connections on s-leased.
        for id in 1..=256 {
            assert!(state.register_ws_client(id));
            assert!(!state.set_ws_lease(id, Some("s-leased")));
        }
        // Connection 257 overflows into untracked_ws_clients.
        assert!(!state.register_ws_client(257));
        assert!(state.request_sweep_at("s-parked", None, t0));
        state.clear_running();

        // Untracked connection keeps s-parked protected from hibernation.
        assert!(!state.try_authorize_hibernation_at("s-parked", true, true, t0));
        // Once the overflow client disconnects, all remaining sockets are leased on s-leased,
        // so keep rotates to s-leased and s-parked can hibernate.
        assert!(state.unregister_untracked_ws_client());
        state.clear_running();
        assert_eq!(
            state.snapshot_for_pass().map(|(k, _, _)| k),
            Some("s-leased".to_owned())
        );
        assert!(state.try_authorize_hibernation_at("s-parked", true, true, t0));
    }

    #[tokio::test]
    async fn explicit_lease_ignores_implicit_background_session_load_and_prompt() {
        let agent = AgentHandle::spawn("true".to_owned(), Vec::new(), None);
        let counter = Arc::new(AtomicUsize::new(0));
        let (android_guard, _) = WsClientGuard::new(agent.clone(), Arc::clone(&counter));

        // Android advertises explicit viewing lease for s-active and sets keep via HTTP open.
        assert_eq!(
            android_guard.observe_inbound(
                r#"{"jsonrpc":"2.0","method":"_redstart/viewing_session","params":{"sessionId":"s-active"}}"#
            ),
            WsLeaseAction::Consumed
        );
        let _ = agent.sessions.lock_world().auto_close.request_sweep_at(
            "s-active",
            None,
            std::time::Instant::now(),
        );
        agent.sessions.lock_world().auto_close.clear_running();

        // 5s later, BackgroundSessionIndexer sends session/load for s-bg and NotificationQuickReply
        // sends session/prompt for s-reply over the same WebSocket. Neither may hijack the lease.
        assert_eq!(
            android_guard.observe_inbound(
                r#"{"jsonrpc":"2.0","id":10,"method":"session/load","params":{"sessionId":"s-bg","cwd":"/tmp"}}"#
            ),
            WsLeaseAction::PassThrough
        );
        assert_eq!(
            android_guard.observe_inbound(
                r#"{"jsonrpc":"2.0","id":11,"method":"session/prompt","params":{"sessionId":"s-reply","prompt":[]}}"#
            ),
            WsLeaseAction::PassThrough
        );
        {
            let mut world = agent.sessions.lock_world();
            assert!(world.auto_close.has_ws_lease("s-active"));
            assert!(!world.auto_close.has_ws_lease("s-bg"));
            assert!(!world.auto_close.has_ws_lease("s-reply"));
            assert_eq!(
                world.auto_close.snapshot_for_pass().map(|(k, _, _)| k),
                Some("s-active".to_owned())
            );
            assert!(!world.auto_close.try_authorize_hibernation_at(
                "s-active",
                true,
                true,
                std::time::Instant::now()
            ));
        }

        // Clearing explicit lease still keeps implicit frames ignored on this lease-aware socket.
        assert_eq!(
            android_guard.observe_inbound(
                r#"{"jsonrpc":"2.0","method":"_redstart/viewing_session","params":{}}"#
            ),
            WsLeaseAction::Consumed
        );
        assert_eq!(
            android_guard.observe_inbound(
                r#"{"jsonrpc":"2.0","id":12,"method":"session/load","params":{"sessionId":"s-bg-2"}}"#
            ),
            WsLeaseAction::PassThrough
        );
        assert!(
            !agent
                .sessions
                .lock_world()
                .auto_close
                .has_ws_lease("s-bg-2")
        );

        // Explicit switch to s-next updates the lease normally.
        assert_eq!(
            android_guard.observe_inbound(
                r#"{"jsonrpc":"2.0","method":"_redstart/viewing_session","params":{"sessionId":"s-next"}}"#
            ),
            WsLeaseAction::Consumed
        );
        assert!(
            agent
                .sessions
                .lock_world()
                .auto_close
                .has_ws_lease("s-next")
        );

        // A legacy client that never sends _redstart/viewing_session still uses implicit leases.
        let (legacy_guard, _) = WsClientGuard::new(agent.clone(), Arc::clone(&counter));
        assert_eq!(
            legacy_guard.observe_inbound(
                r#"{"jsonrpc":"2.0","id":13,"method":"session/load","params":{"sessionId":"s-legacy"}}"#
            ),
            WsLeaseAction::PassThrough
        );
        assert!(
            agent
                .sessions
                .lock_world()
                .auto_close
                .has_ws_lease("s-legacy")
        );
    }

    #[test]
    fn cross_agent_connected_clients_does_not_block_hibernation_on_idle_agent() {
        use std::time::Instant;

        use crate::agent_auto_close_state::AutoCloseState;

        let mut state = AutoCloseState::default();
        let t0 = Instant::now();

        // Agent B has zero connected WebSockets, but s-parked became keep via HTTP /open.
        let open_seq = state.begin_session_open_at("s-parked", t0);
        assert!(state.finish_session_open(Some("s-parked".to_owned()), open_seq, true, true, None));
        state.clear_running();

        // Even when host-wide connected_clients > 0 (e.g., user connected to Agent A),
        // Agent B has zero WebSockets so s-parked MUST be allowed to hibernate and clear keep.
        assert!(state.try_authorize_hibernation_at("s-parked", true, true, t0));
        assert!(state.snapshot_for_pass().is_none());

        // When the last Unleased client on Agent B disconnects, unpinned keep is cleared.
        assert!(state.register_ws_client(1));
        assert!(state.request_sweep_at("s-unleased", None, t0));
        state.clear_running();
        // While connected on Agent B, the unleased client protects s-unleased from hibernation.
        assert!(!state.try_authorize_hibernation_at("s-unleased", true, true, t0));
        // Once it disconnects, keep is cleared and hibernation is authorized even if another
        // agent on the host still has connected clients.
        assert!(!state.unregister_ws_client(1));
        assert!(state.snapshot_for_pass().is_none());
        assert!(state.try_authorize_hibernation_at("s-unleased", true, true, t0));
    }

    #[test]
    fn advertising_or_clearing_lease_on_unleased_ws_releases_orphaned_keep() {
        use std::time::Instant;

        use crate::agent_auto_close_state::AutoCloseState;

        let t0 = Instant::now();

        // Case 1: Unleased client advertises a new lease ("s-2") after leased client 1 leaves.
        let mut state = AutoCloseState::default();
        assert!(state.register_ws_client(1));
        assert!(!state.set_ws_lease(1, Some("s-1")));
        assert!(state.request_sweep_at("s-1", None, t0));
        state.clear_running();
        assert!(state.register_ws_client(2)); // Unleased
        // Client 1 disconnects while Client 2 is Unleased -> keep stays on "s-1".
        assert!(!state.unregister_ws_client(1));
        assert!(state.is_protected("s-1"));
        // Client 2 advertises lease on "s-2" -> orphaned keep rotates to "s-2" and starts sweep.
        assert!(state.set_ws_lease(2, Some("s-2")));
        state.clear_running();
        assert!(!state.is_protected("s-1"));
        assert!(state.is_protected("s-2"));
        assert_eq!(
            state.snapshot_for_pass().map(|(k, _, _)| k),
            Some("s-2".to_owned())
        );
        assert!(state.try_authorize_hibernation_at("s-1", true, true, t0));

        // Case 2: Unleased client clears its lease (None) after leased client 1 leaves.
        let mut state2 = AutoCloseState::default();
        assert!(state2.register_ws_client(1));
        assert!(!state2.set_ws_lease(1, Some("s-1")));
        assert!(state2.request_sweep_at("s-1", None, t0));
        state2.clear_running();
        assert!(state2.register_ws_client(2)); // Unleased
        assert!(!state2.unregister_ws_client(1));
        assert!(state2.is_protected("s-1"));
        // Clearing lease on Client 2 releases orphaned keep (no remaining lease -> no sweep).
        assert!(!state2.set_ws_lease(2, None));
        assert!(!state2.is_protected("s-1"));
        assert!(state2.snapshot_for_pass().is_none());
        assert!(state2.try_authorize_hibernation_at("s-1", true, true, t0));
    }
}
