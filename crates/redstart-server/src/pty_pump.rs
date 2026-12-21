//! Async stdout pump moving scrubbed PTY output and OSC 7501 status updates into
//! [`crate::pty_buffer::ManagedPtySession`] with attached backpressure, owner-scoped tab
//! event broadcasting, and zeroizing cleanup when detached sessions exit.

use std::sync::{Arc, Weak};
use std::time::Duration;

use serde_json::json;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{broadcast, mpsc};
use tracing::warn;
use zeroize::Zeroize;

use crate::pty_buffer::{ATTACHED_BACKPRESSURE_BYTES, ManagedPtySession, now_epoch_ms};
use crate::pty_registry::PtySessionRegistryInner;
use crate::pty_session::PtyOutputEvent;

/// Owner-scoped `pty_tabs_changed` JSON-RPC frame delivered strictly to matching owners over
/// secure full-capability WebSocket connections (never to restricted peers or global `phone_action_tx`).
#[derive(Debug, Clone)]
pub(crate) struct PtyTabEvent {
    pub(crate) owner_key: String,
    pub(crate) frame: String,
}

/// Multiplexes global host `phone_action_tx` events with optional owner-scoped Private Shell
/// tab notifications for an ACP WebSocket connection.
pub(crate) struct WsPhoneEventStream {
    phone_rx: broadcast::Receiver<String>,
    phone_open: bool,
    pty_rx: Option<(String, broadcast::Receiver<PtyTabEvent>)>,
}

impl WsPhoneEventStream {
    pub(crate) fn new(
        phone_rx: broadcast::Receiver<String>,
        pty_rx: Option<(String, broadcast::Receiver<PtyTabEvent>)>,
    ) -> Self {
        Self {
            phone_rx,
            phone_open: true,
            pty_rx,
        }
    }

    pub(crate) async fn next_frame(&mut self) -> Option<String> {
        loop {
            let pty_open = self.pty_rx.is_some();
            if !self.phone_open && !pty_open {
                return None;
            }
            tokio::select! {
                biased;
                res = self.phone_rx.recv(), if self.phone_open => match res {
                    Ok(frame) => return Some(frame),
                    Err(RecvError::Lagged(skipped)) => {
                        warn!(skipped, "WebSocket client lagged behind phone action stream");
                    }
                    Err(RecvError::Closed) => {
                        self.phone_open = false;
                    }
                },
                res = recv_pty_tab_event(&mut self.pty_rx), if pty_open => match res {
                    PtyEventRecv::Matched(frame) => return Some(frame),
                    PtyEventRecv::Skipped => {}
                    PtyEventRecv::Lagged(skipped) => {
                        warn!(skipped, "WebSocket client lagged behind Private Shell tab event stream");
                    }
                    PtyEventRecv::Closed => {
                        self.pty_rx = None;
                    }
                },
            }
        }
    }
}

enum PtyEventRecv {
    Matched(String),
    Skipped,
    Lagged(u64),
    Closed,
}

async fn recv_pty_tab_event(
    slot: &mut Option<(String, broadcast::Receiver<PtyTabEvent>)>,
) -> PtyEventRecv {
    let Some((owner_key, rx)) = slot.as_mut() else {
        return PtyEventRecv::Closed;
    };
    match rx.recv().await {
        Ok(ev) if ev.owner_key == *owner_key => PtyEventRecv::Matched(ev.frame),
        Ok(_) => PtyEventRecv::Skipped,
        Err(RecvError::Lagged(skipped)) => PtyEventRecv::Lagged(skipped),
        Err(RecvError::Closed) => PtyEventRecv::Closed,
    }
}

pub(crate) fn broadcast_pty_tabs_changed(
    tx: &broadcast::Sender<PtyTabEvent>,
    owner_key: &str,
    session_id: &str,
    reason: &str,
) {
    let frame = json!({
        "jsonrpc": "2.0",
        "method": "redstart/phone_action",
        "params": {
            "action": "pty_tabs_changed",
            "session_id": session_id,
            "reason": reason,
        }
    })
    .to_string();
    let _ = tx.send(PtyTabEvent {
        owner_key: owner_key.to_owned(),
        frame,
    });
}

pub(crate) async fn run_session_output_pump(
    managed: Arc<ManagedPtySession>,
    mut raw_out_rx: mpsc::Receiver<PtyOutputEvent>,
    tab_events_tx: broadcast::Sender<PtyTabEvent>,
    weak_registry: Weak<PtySessionRegistryInner>,
) {
    while let Some(mut event) = raw_out_rx.recv().await {
        match &mut event {
            PtyOutputEvent::Data(bytes) => {
                if !push_bytes_with_backpressure(&managed, bytes).await {
                    bytes.zeroize();
                    break;
                }
                bytes.zeroize();
            }
            PtyOutputEvent::Status(update) => {
                let update = update.clone();
                let meta = managed.state.lock().ok().and_then(|mut state| {
                    if state.terminated {
                        return None;
                    }
                    state.program_status = Some(update.clone());
                    state.status_seq = state.status_seq.saturating_add(1);
                    state.last_activity_ms = now_epoch_ms();
                    Some((state.label.clone(), state.attached))
                });
                if let Some((tab_label, attached)) = meta {
                    managed.output_notify.notify_one();
                    let frame = json!({
                        "jsonrpc": "2.0",
                        "method": "redstart/phone_action",
                        "params": {
                            "action": "pty_tabs_changed",
                            "session_id": managed.session_id,
                            "reason": "status",
                            "status": update.status.as_str(),
                            "detail": update.detail,
                            "label": tab_label,
                            "needs_attention": !attached && update.status.needs_attention(),
                        }
                    })
                    .to_string();
                    let _ = tab_events_tx.send(PtyTabEvent {
                        owner_key: managed.owner_key.clone(),
                        frame,
                    });
                }
            }
            PtyOutputEvent::Exited(code) => {
                finalize_pump_exit(&managed, *code, &tab_events_tx, &weak_registry);
                return;
            }
        }
    }
    finalize_pump_exit(&managed, -1, &tab_events_tx, &weak_registry);
}

fn finalize_pump_exit(
    managed: &ManagedPtySession,
    code: i32,
    tab_events_tx: &broadcast::Sender<PtyTabEvent>,
    weak_registry: &Weak<PtySessionRegistryInner>,
) {
    let marked = managed.state.lock().is_ok_and(|mut state| {
        if state.terminated || state.exited_code.is_some() {
            return false;
        }
        state.exited_code = Some(code);
        true
    });
    if !marked {
        return;
    }
    managed.output_notify.notify_one();
    reap_if_detached_and_exited(weak_registry, &managed.session_id);
    broadcast_pty_tabs_changed(
        tab_events_tx,
        &managed.owner_key,
        &managed.session_id,
        "exited",
    );
}

async fn push_bytes_with_backpressure(managed: &ManagedPtySession, bytes: &[u8]) -> bool {
    loop {
        let notified = managed.space_notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        let wait_needed = {
            let Ok(mut state) = managed.state.lock() else {
                return false;
            };
            if state.terminated {
                return false;
            }
            if state.attached && state.pending_buf.len() >= ATTACHED_BACKPRESSURE_BYTES {
                true
            } else {
                state.pending_buf.push(bytes);
                state.last_activity_ms = now_epoch_ms();
                false
            }
        };
        if !wait_needed {
            managed.output_notify.notify_one();
            return true;
        }
        notified.await;
    }
}

pub(crate) fn spawn_grace_timer(
    weak_inner: Weak<PtySessionRegistryInner>,
    session_id: &str,
    attach_gen: u64,
    grace: Duration,
) -> tokio::task::AbortHandle {
    let sid = session_id.to_owned();
    tokio::spawn(async move {
        tokio::time::sleep(grace).await;
        expire_detached_session(&weak_inner, &sid, attach_gen);
    })
    .abort_handle()
}

pub(crate) fn reap_if_detached_and_exited(
    weak_inner: &Weak<PtySessionRegistryInner>,
    session_id: &str,
) -> bool {
    let Some(inner) = weak_inner.upgrade() else {
        return false;
    };
    let removed = inner.sessions.lock().ok().and_then(|mut map| {
        let should_reap = map.get(session_id).is_some_and(|session| {
            session
                .state
                .lock()
                .is_ok_and(|s| !s.attached && s.exited_code.is_some())
        });
        if should_reap {
            map.remove(session_id)
        } else {
            None
        }
    });
    if let Some(session) = removed {
        session.terminate_now();
        true
    } else {
        false
    }
}

fn expire_detached_session(
    weak_inner: &Weak<PtySessionRegistryInner>,
    session_id: &str,
    expected_gen: u64,
) {
    let Some(inner) = weak_inner.upgrade() else {
        return;
    };
    let candidate = {
        let Ok(mut map) = inner.sessions.lock() else {
            return;
        };
        let should_remove = map.get(session_id).is_some_and(|session| {
            session
                .state
                .lock()
                .is_ok_and(|s| !s.attached && s.attach_gen == expected_gen)
        });
        if should_remove {
            map.remove(session_id)
        } else {
            None
        }
    };
    if let Some(session) = candidate {
        warn!(
            shell = %session.shell_label,
            "Private Shell detach grace window expired; terminating PTY"
        );
        session.terminate_now();
        broadcast_pty_tabs_changed(
            &inner.tab_events_tx,
            &session.owner_key,
            session_id,
            "closed",
        );
    }
}
