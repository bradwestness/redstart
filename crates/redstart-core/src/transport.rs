use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, Ipv6Addr};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use redstart_protocol::MAX_JSONRPC_ID_JSON_BYTES;
use serde_json::Value;
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;

use crate::inbound::handle_inbound_frame;
use crate::{EventEnvelope, RedstartError};

pub(crate) const MAX_PERMISSION_ID_MAPPINGS: usize = 256;
pub(crate) const SYNTHETIC_PERMISSION_ID_BASE: u64 = 0x4000_0000_0000_0001;

#[derive(Debug, Clone)]
pub(crate) enum PendingRpcKind {
    None,
    Initialize,
    SessionCreate,
    SessionAttach { session_id: String },
    SetConfigOption { session_id: String },
    Prompt { session_id: String },
}

pub(crate) struct PendingWaiter {
    pub(crate) tx: oneshot::Sender<Result<Value, RedstartError>>,
    pub(crate) kind: PendingRpcKind,
}

pub(crate) struct PendingState {
    closed: bool,
    waiters: HashMap<u64, PendingWaiter>,
}

impl PendingState {
    pub(crate) fn new() -> Self {
        Self {
            closed: false,
            waiters: HashMap::new(),
        }
    }

    pub(crate) fn insert(
        &mut self,
        id: u64,
        tx: oneshot::Sender<Result<Value, RedstartError>>,
        kind: PendingRpcKind,
    ) -> Result<(), RedstartError> {
        if self.closed {
            return Err(RedstartError::NotConnected);
        }
        self.waiters.insert(id, PendingWaiter { tx, kind });
        Ok(())
    }

    pub(crate) fn remove(&mut self, id: u64) -> Option<PendingWaiter> {
        self.waiters.remove(&id)
    }
}

pub(crate) type PendingMap = Arc<StdMutex<PendingState>>;

pub(crate) struct PendingDrainGuard {
    pub(crate) pending: PendingMap,
}

impl Drop for PendingDrainGuard {
    fn drop(&mut self) {
        drain_pending(&self.pending);
    }
}

pub(crate) struct PendingEntryGuard {
    pub(crate) pending: PendingMap,
    pub(crate) id: u64,
    pub(crate) armed: bool,
}

impl Drop for PendingEntryGuard {
    fn drop(&mut self) {
        if self.armed
            && let Ok(mut guard) = self.pending.lock()
        {
            guard.waiters.remove(&self.id);
        }
    }
}

pub(crate) fn drain_pending(pending: &PendingMap) {
    if let Ok(mut guard) = pending.lock() {
        guard.closed = true;
        for (_, waiter) in guard.waiters.drain() {
            let _ = waiter.tx.send(Err(RedstartError::NotConnected));
        }
    }
}

pub(crate) enum ResolvedPermissionId {
    Numeric(u64),
    RawJson(String),
}

pub(crate) struct PermissionIdState {
    next_synthetic: u64,
    mappings: VecDeque<(u64, String)>,
}

impl PermissionIdState {
    pub(crate) fn new() -> Self {
        Self {
            next_synthetic: SYNTHETIC_PERMISSION_ID_BASE,
            mappings: VecDeque::new(),
        }
    }

    pub(crate) fn resolve_inbound(
        &mut self,
        numeric_id: Option<u64>,
        raw_id_json: String,
    ) -> Option<u64> {
        if let Some(id) = numeric_id
            && id < SYNTHETIC_PERMISSION_ID_BASE
        {
            return Some(id);
        }
        if raw_id_json.is_empty() || raw_id_json.len() > MAX_JSONRPC_ID_JSON_BYTES {
            return None;
        }
        if let Some((existing, _)) = self.mappings.iter().find(|(_, raw)| *raw == raw_id_json) {
            return Some(*existing);
        }
        let synthetic = self.next_synthetic;
        self.next_synthetic = self
            .next_synthetic
            .checked_add(1)
            .unwrap_or(SYNTHETIC_PERMISSION_ID_BASE);
        if self.mappings.len() >= MAX_PERMISSION_ID_MAPPINGS {
            self.mappings.pop_front();
        }
        self.mappings.push_back((synthetic, raw_id_json));
        Some(synthetic)
    }

    pub(crate) fn lookup_raw_id(&self, request_id: u64) -> Option<String> {
        self.mappings
            .iter()
            .rev()
            .find(|(mapped, _)| *mapped == request_id)
            .map(|(_, raw)| raw.clone())
    }

    pub(crate) fn resolve_outbound(&self, request_id: u64) -> Option<ResolvedPermissionId> {
        if request_id < SYNTHETIC_PERMISSION_ID_BASE {
            return Some(ResolvedPermissionId::Numeric(request_id));
        }
        self.lookup_raw_id(request_id)
            .map(ResolvedPermissionId::RawJson)
    }

    pub(crate) fn remove_by_handle(&mut self, request_id: u64) {
        if request_id >= SYNTHETIC_PERMISSION_ID_BASE {
            self.mappings.retain(|(mapped, _)| *mapped != request_id);
        }
    }

    pub(crate) fn resolve_and_remove_by_raw_id(
        &mut self,
        numeric_id: Option<u64>,
        raw_id_json: &str,
    ) -> Option<u64> {
        if let Some(id) = numeric_id
            && id < SYNTHETIC_PERMISSION_ID_BASE
        {
            return Some(id);
        }
        if raw_id_json.is_empty() {
            return None;
        }
        let pos = self
            .mappings
            .iter()
            .rposition(|(_, raw)| raw == raw_id_json)?;
        let (synthetic, _) = self.mappings.remove(pos)?;
        self.mappings.retain(|(_, raw)| raw != raw_id_json);
        Some(synthetic)
    }

    pub(crate) fn clear(&mut self) {
        self.mappings.clear();
    }
}

pub(crate) type PermissionIdMap = Arc<StdMutex<PermissionIdState>>;

pub(crate) fn clear_permission_ids(permission_ids: &PermissionIdMap) {
    if let Ok(mut guard) = permission_ids.lock() {
        guard.clear();
    }
}

pub(crate) fn remove_permission_raw_id(permission_ids: &PermissionIdMap, raw_id_json: &str) {
    if let Ok(mut guard) = permission_ids.lock() {
        let _ = guard.resolve_and_remove_by_raw_id(None, raw_id_json);
    }
}

fn is_valid_port(port: &str) -> bool {
    !port.is_empty()
        && port.bytes().all(|b| b.is_ascii_digit())
        && port.parse::<u16>().is_ok_and(|n| n != 0)
}

pub(crate) fn is_loopback_ws_url(url: &str) -> bool {
    if url.len() < 5 || !url.as_bytes()[..5].eq_ignore_ascii_case(b"ws://") {
        return false;
    }
    let rest = &url[5..];
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    if let Some(bracketed) = authority.strip_prefix('[') {
        let Some((host, suffix)) = bracketed.split_once(']') else {
            return false;
        };
        if !suffix.is_empty() && !suffix.strip_prefix(':').is_some_and(is_valid_port) {
            return false;
        }
        return host.parse::<Ipv6Addr>().is_ok_and(|ip| ip.is_loopback());
    }
    if authority.contains('[') || authority.contains(']') {
        return false;
    }
    let (host, port) = match authority.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    if let Some(p) = port
        && !is_valid_port(p)
    {
        return false;
    }
    host.eq_ignore_ascii_case("localhost")
        || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

async fn send_ws_frame<S, E>(ws_tx: &mut S, msg: Message, timeout: Duration) -> Result<(), String>
where
    S: futures_util::Sink<Message, Error = E> + Unpin,
    E: std::fmt::Display,
{
    match tokio::time::timeout(timeout, ws_tx.send(msg)).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(err)) => Err(err.to_string()),
        Err(_) => Err(format!(
            "WebSocket write timed out after {} seconds",
            timeout.as_secs()
        )),
    }
}

pub(crate) struct WsLoopContext {
    pub(crate) my_epoch: u64,
    pub(crate) ws_ping_interval: Duration,
    pub(crate) ws_write_timeout: Duration,
    pub(crate) pending: PendingMap,
    pub(crate) permission_ids: PermissionIdMap,
    pub(crate) event_tx: mpsc::Sender<EventEnvelope>,
}

pub(crate) async fn run_ws_io_loop<Tx, Rx, E>(
    mut ws_tx: Tx,
    mut ws_rx: Rx,
    outbound_rx: &mut mpsc::Receiver<String>,
    ctx: &WsLoopContext,
) -> Option<String>
where
    Tx: futures_util::Sink<Message, Error = E> + Unpin,
    Rx: futures_util::Stream<Item = Result<Message, E>> + Unpin,
    E: std::fmt::Display,
{
    let mut ping_interval = tokio::time::interval(ctx.ws_ping_interval);
    ping_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    ping_interval.tick().await;
    let mut awaiting_pong = false;

    loop {
        tokio::select! {
            maybe_out = outbound_rx.recv() => {
                let text = maybe_out?;
                if let Err(err) = send_ws_frame(&mut ws_tx, Message::Text(text.into()), ctx.ws_write_timeout).await {
                    return Some(err);
                }
            }
            maybe_in = ws_rx.next() => {
                match maybe_in {
                    Some(Ok(Message::Text(text))) => {
                        awaiting_pong = false;
                        let frame = handle_inbound_frame(
                            text.as_str(),
                            &ctx.pending,
                            &ctx.permission_ids,
                        );
                        for ev in frame.events {
                            let _ = ctx
                                .event_tx
                                .send(EventEnvelope::Event(Some(ctx.my_epoch), Box::new(ev)))
                                .await;
                        }
                        if let Some((tx, val)) = frame.reply {
                            let _ = tx.send(Ok(val));
                        }
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        awaiting_pong = false;
                        if let Err(err) = send_ws_frame(&mut ws_tx, Message::Pong(payload), ctx.ws_write_timeout).await {
                            return Some(err);
                        }
                    }
                    Some(Ok(Message::Pong(_) | Message::Binary(_) | Message::Frame(_))) => {
                        awaiting_pong = false;
                    }
                    Some(Ok(Message::Close(_))) | None => {
                        return None;
                    }
                    Some(Err(err)) => {
                        return Some(err.to_string());
                    }
                }
            }
            _ = ping_interval.tick() => {
                if awaiting_pong {
                    return Some("WebSocket keepalive timed out (missed Pong)".to_owned());
                }
                if let Err(err) = send_ws_frame(&mut ws_tx, Message::Ping(Vec::new().into()), ctx.ws_write_timeout).await {
                    return Some(err);
                }
                awaiting_pong = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_ws_url_rejects_malformed_brackets_ports_and_userinfo() {
        assert!(is_loopback_ws_url("ws://127.0.0.1:9123/acp"));
        assert!(is_loopback_ws_url("ws://localhost/acp"));
        assert!(is_loopback_ws_url("ws://[::1]/acp"));
        assert!(is_loopback_ws_url("WS://[::1]:9123/acp?token=ok"));

        assert!(!is_loopback_ws_url("ws://[::1/acp"));
        assert!(!is_loopback_ws_url("ws://[::1]evil:80/acp"));
        assert!(!is_loopback_ws_url("ws://[localhost]:9123/acp"));
        assert!(!is_loopback_ws_url("ws://127.0.0.1@10.0.0.5:9123/acp"));
        assert!(!is_loopback_ws_url("ws://127.0.0.1:0/acp"));
        assert!(!is_loopback_ws_url("ws://127.0.0.1:abc/acp"));
        assert!(!is_loopback_ws_url("ws://[::1]:99999/acp"));
        assert!(!is_loopback_ws_url("ws://10.0.0.5:9123/acp"));
        assert!(!is_loopback_ws_url("wss://127.0.0.1:9123/acp"));
    }

    #[test]
    fn permission_id_domains_are_disjoint_in_both_arrival_orders() {
        // Order A: inbound numeric ID equal to SYNTHETIC_PERMISSION_ID_BASE arrives first,
        // followed by a string JSON-RPC ID.
        let mut state_a = PermissionIdState::new();
        let num_handle = state_a
            .resolve_inbound(
                Some(SYNTHETIC_PERMISSION_ID_BASE),
                SYNTHETIC_PERMISSION_ID_BASE.to_string(),
            )
            .expect("numeric handle");
        let str_handle = state_a
            .resolve_inbound(None, "\"exec-shell\"".to_owned())
            .expect("string handle");
        assert_ne!(num_handle, str_handle);
        assert!(matches!(
            state_a.resolve_outbound(num_handle),
            Some(ResolvedPermissionId::RawJson(raw)) if raw == SYNTHETIC_PERMISSION_ID_BASE.to_string()
        ));
        assert!(matches!(
            state_a.resolve_outbound(str_handle),
            Some(ResolvedPermissionId::RawJson(raw)) if raw == "\"exec-shell\""
        ));

        // Order B: string ID arrives first, then numeric ID equal to SYNTHETIC_PERMISSION_ID_BASE.
        let mut state_b = PermissionIdState::new();
        let str_handle_b = state_b
            .resolve_inbound(None, "\"read-readme\"".to_owned())
            .expect("string handle");
        let num_handle_b = state_b
            .resolve_inbound(
                Some(SYNTHETIC_PERMISSION_ID_BASE),
                SYNTHETIC_PERMISSION_ID_BASE.to_string(),
            )
            .expect("numeric handle");
        assert_ne!(str_handle_b, num_handle_b);
        assert!(matches!(
            state_b.resolve_outbound(str_handle_b),
            Some(ResolvedPermissionId::RawJson(raw)) if raw == "\"read-readme\""
        ));
        assert!(matches!(
            state_b.resolve_outbound(num_handle_b),
            Some(ResolvedPermissionId::RawJson(raw)) if raw == SYNTHETIC_PERMISSION_ID_BASE.to_string()
        ));

        // Native numeric IDs below SYNTHETIC_PERMISSION_ID_BASE pass through without map entries.
        let small = state_b
            .resolve_inbound(Some(42), "42".to_owned())
            .expect("small numeric");
        assert_eq!(small, 42);
        assert!(matches!(
            state_b.resolve_outbound(42),
            Some(ResolvedPermissionId::Numeric(42))
        ));
    }

    #[test]
    fn permission_id_state_bounds_size_and_invalidates_handles_on_clear() {
        let mut state = PermissionIdState::new();
        assert!(state.resolve_inbound(None, String::new()).is_none());
        let huge = format!("\"{}\"", "x".repeat(MAX_JSONRPC_ID_JSON_BYTES));
        assert!(state.resolve_inbound(None, huge).is_none());

        let first = state
            .resolve_inbound(None, "\"perm-1\"".to_owned())
            .expect("first handle");
        assert!(state.resolve_outbound(first).is_some());

        state.clear();
        assert!(state.resolve_outbound(first).is_none());

        // Subsequent allocations after clear must not reuse stale handles from prior epochs.
        let second = state
            .resolve_inbound(None, "\"perm-2\"".to_owned())
            .expect("second handle");
        assert_ne!(first, second);
        assert!(state.resolve_outbound(first).is_none());
    }

    #[test]
    fn permission_id_state_removes_mappings_on_reply_and_remote_resolve() {
        let mut state = PermissionIdState::new();
        let str_handle = state
            .resolve_inbound(None, "\"perm-a\"".to_owned())
            .expect("str handle");
        let high_handle = state
            .resolve_inbound(
                Some(SYNTHETIC_PERMISSION_ID_BASE),
                SYNTHETIC_PERMISSION_ID_BASE.to_string(),
            )
            .expect("high handle");

        state.remove_by_handle(str_handle);
        assert!(state.resolve_outbound(str_handle).is_none());

        assert_eq!(
            state.resolve_and_remove_by_raw_id(
                Some(SYNTHETIC_PERMISSION_ID_BASE),
                &SYNTHETIC_PERMISSION_ID_BASE.to_string(),
            ),
            Some(high_handle)
        );
        assert!(state.resolve_outbound(high_handle).is_none());
        assert_eq!(state.resolve_and_remove_by_raw_id(Some(42), "42"), Some(42));
        assert_eq!(
            state.resolve_and_remove_by_raw_id(None, "\"unknown\""),
            None
        );
    }
}
