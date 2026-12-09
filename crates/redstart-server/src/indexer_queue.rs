use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;
use tokio::sync::{Notify, oneshot};

use crate::db::truncate_utf8_bytes;
use crate::db_events::MAX_BODY_BYTES;
use crate::indexer_state::extract_prompt_display_body;

pub(crate) const INDEXER_QUEUE_CAPACITY: usize = 4096;
const MAX_INDEXER_QUEUED_BYTES: usize = 16 * 1024 * 1024;
const MAX_INDEXER_CRITICAL_EVENTS: usize = 4096;
const MAX_INDEXER_CRITICAL_BYTES: usize = 32 * 1024 * 1024;
const MAX_BARRIER_WAITERS: usize = 1024;
const INDEXER_BARRIER_TIMEOUT: Duration = Duration::from_secs(5);

/// Ordered indexing event emitted directly by `AgentHandle` independent of WebSocket clients.
#[derive(Debug)]
pub enum IndexEvent {
    Inbound(String),
    InboundPrompt {
        session_id: String,
        body: String,
    },
    InboundCancel {
        session_id: String,
    },
    SessionAgent {
        session_id: String,
        agent_id: String,
    },
    Outbound {
        line: String,
        finished_session_id: Option<String>,
        is_loading: bool,
    },
    TurnFinished {
        session_id: String,
        stop_reason: String,
        is_error: bool,
        suppress_push: bool,
    },
    ChildExited(Vec<String>),
    Barrier(Vec<oneshot::Sender<()>>),
}

impl IndexEvent {
    /// Pre-filters an inbound JSON-RPC line and extracts a compact, body-capped indexing event so
    /// non-indexable RPCs and multi-megabyte base64 attachments never enter the indexer queue.
    #[must_use]
    pub fn from_inbound_line(raw: &str) -> Option<Self> {
        if !raw.contains("\"session/prompt\"")
            && !raw.contains("\"_session/steering\"")
            && !raw.contains("\"session/cancel\"")
        {
            return None;
        }
        let val = serde_json::from_str::<Value>(raw).ok()?;
        let method = val.get("method").and_then(Value::as_str)?;
        let params = val.get("params")?;
        let sid = params
            .get("sessionId")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())?;
        match method {
            "session/prompt" | "_session/steering" => {
                if crate::agent_prompt_retry::is_internal_prompt_retry_id(val.get("id")) {
                    return None;
                }
                let raw_body = extract_prompt_display_body(params);
                let body = if raw_body.len() > MAX_BODY_BYTES {
                    truncate_utf8_bytes(&raw_body, MAX_BODY_BYTES).to_owned()
                } else {
                    raw_body
                };
                Some(Self::InboundPrompt {
                    session_id: sid.to_owned(),
                    body,
                })
            }
            "session/cancel" => Some(Self::InboundCancel {
                session_id: sid.to_owned(),
            }),
            _ => None,
        }
    }

    fn compact_for_queue(self) -> Option<Self> {
        match self {
            Self::Inbound(raw) => Self::from_inbound_line(&raw),
            Self::Outbound {
                line,
                finished_session_id: Some(session_id),
                ..
            } => {
                let val = serde_json::from_str::<Value>(&line).ok()?;
                let (stop_reason, is_error) =
                    crate::agent_rpc_waiter::extract_turn_finish_info(&val)?;
                let suppress_push = crate::agent_turn_state::is_scheduled_prompt_id(val.get("id"));
                Some(Self::TurnFinished {
                    session_id,
                    stop_reason,
                    is_error,
                    suppress_push,
                })
            }
            other => Some(other),
        }
    }

    pub(crate) fn is_critical(&self) -> bool {
        match self {
            Self::Inbound(_)
            | Self::InboundPrompt { .. }
            | Self::InboundCancel { .. }
            | Self::SessionAgent { .. }
            | Self::TurnFinished { .. }
            | Self::ChildExited(_)
            | Self::Barrier(_) => true,
            Self::Outbound {
                finished_session_id,
                ..
            } => finished_session_id.is_some(),
        }
    }

    fn counts_against_inbound_cap(&self) -> bool {
        matches!(
            self,
            Self::Inbound(_) | Self::InboundPrompt { .. } | Self::InboundCancel { .. }
        )
    }

    fn estimated_bytes(&self) -> usize {
        match self {
            Self::Inbound(s) => s.len(),
            Self::InboundPrompt { session_id, body } => session_id.len() + body.len(),
            Self::InboundCancel { session_id } => session_id.len(),
            Self::SessionAgent {
                session_id,
                agent_id,
            } => session_id.len() + agent_id.len(),
            Self::Outbound { line, .. } => line.len(),
            Self::TurnFinished {
                session_id,
                stop_reason,
                ..
            } => session_id.len() + stop_reason.len(),
            Self::ChildExited(sids) => sids.iter().map(String::len).sum(),
            Self::Barrier(_) => 0,
        }
    }
}

#[derive(Debug)]
struct IndexerQueueState {
    queue: VecDeque<(IndexEvent, usize)>,
    queued_bytes: usize,
    critical_count: usize,
    critical_bytes: usize,
    sender_count: usize,
}

#[derive(Debug)]
struct IndexerQueue {
    state: Mutex<IndexerQueueState>,
    notify: Notify,
}

impl IndexerQueue {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(IndexerQueueState {
                queue: VecDeque::new(),
                queued_bytes: 0,
                critical_count: 0,
                critical_bytes: 0,
                sender_count: 1,
            }),
            notify: Notify::new(),
        })
    }

    fn lock_state(&self) -> std::sync::MutexGuard<'_, IndexerQueueState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

fn pop_queue_front(st: &mut IndexerQueueState) -> Option<IndexEvent> {
    let (ev, bytes) = st.queue.pop_front()?;
    if ev.counts_against_inbound_cap() {
        st.critical_count = st.critical_count.saturating_sub(1);
        st.critical_bytes = st.critical_bytes.saturating_sub(bytes);
    } else if !ev.is_critical() {
        st.queued_bytes = st.queued_bytes.saturating_sub(bytes);
    }
    Some(ev)
}

pub(crate) struct IndexerReceiver {
    inner: Arc<IndexerQueue>,
}

impl IndexerReceiver {
    pub(crate) fn try_recv(&mut self) -> Option<IndexEvent> {
        let mut st = self.inner.lock_state();
        pop_queue_front(&mut st)
    }

    pub(crate) async fn recv(&mut self) -> Option<IndexEvent> {
        loop {
            let notified = self.inner.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let mut st = self.inner.lock_state();
                if let Some(ev) = pop_queue_front(&mut st) {
                    return Some(ev);
                }
                if st.sender_count == 0 {
                    return None;
                }
            }
            notified.await;
        }
    }
}

/// Shared optional handle slot used by `AgentHandle` and `ActiveTurnTracker` to emit events.
pub(crate) type IndexerSlot = Arc<Mutex<Option<IndexerHandle>>>;

pub(crate) fn emit_index(slot: &IndexerSlot, ev: IndexEvent) {
    if let Some(tx) = slot
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
    {
        tx.send(ev);
    }
}

/// Bounded handle to the background SQLite/FTS5 indexer task backed by a single strict-FIFO queue.
///
/// Non-critical streaming frames are shed when the queue exceeds `INDEXER_QUEUE_CAPACITY` or
/// `MAX_INDEXER_QUEUED_BYTES`, while critical lifecycle/control events (`InboundPrompt`,
/// `InboundCancel`, `TurnFinished`, `ChildExited`, `Barrier`, and turn-completing `Outbound`
/// replies) are appended to the back of the same `VecDeque` so global FIFO ordering and
/// `flush()` barrier semantics hold unconditionally.
#[derive(Debug)]
pub struct IndexerHandle {
    inner: Arc<IndexerQueue>,
}

impl Clone for IndexerHandle {
    fn clone(&self) -> Self {
        let mut st = self.inner.lock_state();
        st.sender_count += 1;
        drop(st);
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl Drop for IndexerHandle {
    fn drop(&mut self) {
        let closed = {
            let mut st = self.inner.lock_state();
            st.sender_count = st.sender_count.saturating_sub(1);
            st.sender_count == 0
        };
        if closed {
            self.inner.notify.notify_one();
        }
    }
}

impl IndexerHandle {
    pub(crate) fn channel() -> (Self, IndexerReceiver) {
        let inner = IndexerQueue::new();
        (
            Self {
                inner: Arc::clone(&inner),
            },
            IndexerReceiver { inner },
        )
    }

    /// Enqueues an indexing event without blocking the caller, preserving strict FIFO order.
    pub fn send(&self, ev: IndexEvent) {
        let Some(ev) = ev.compact_for_queue() else {
            return;
        };
        if let IndexEvent::Barrier(mut waiters) = ev {
            waiters.retain(|w| !w.is_closed());
            if waiters.is_empty() {
                return;
            }
            let notify = {
                let mut st = self.inner.lock_state();
                if let Some((IndexEvent::Barrier(existing), _)) = st.queue.back_mut() {
                    existing.retain(|w| !w.is_closed());
                    let room = MAX_BARRIER_WAITERS.saturating_sub(existing.len());
                    existing.extend(waiters.into_iter().take(room));
                    false
                } else {
                    waiters.truncate(MAX_BARRIER_WAITERS);
                    st.queue.push_back((IndexEvent::Barrier(waiters), 0));
                    true
                }
            };
            if notify {
                self.inner.notify.notify_one();
            }
            return;
        }
        let is_critical = ev.is_critical();
        let is_inbound_critical = ev.counts_against_inbound_cap();
        let bytes = ev.estimated_bytes();
        let pushed = {
            let mut st = self.inner.lock_state();
            let allow = if is_inbound_critical {
                st.critical_count < MAX_INDEXER_CRITICAL_EVENTS
                    && st.critical_bytes.saturating_add(bytes) <= MAX_INDEXER_CRITICAL_BYTES
            } else if is_critical {
                true
            } else {
                st.queue.len() < INDEXER_QUEUE_CAPACITY
                    && st.queued_bytes.saturating_add(bytes) <= MAX_INDEXER_QUEUED_BYTES
            };
            if allow {
                if is_inbound_critical {
                    st.critical_count += 1;
                    st.critical_bytes = st.critical_bytes.saturating_add(bytes);
                } else if !is_critical {
                    st.queued_bytes = st.queued_bytes.saturating_add(bytes);
                }
                st.queue.push_back((ev, bytes));
                true
            } else {
                false
            }
        };
        if pushed {
            self.inner.notify.notify_one();
        }
    }

    /// Waits until all events enqueued prior to this call have been processed and all buffered
    /// `session_events` deltas have been flushed to SQLite.
    pub async fn flush(&self) {
        let (tx, rx) = oneshot::channel();
        self.send(IndexEvent::Barrier(vec![tx]));
        let _ = tokio::time::timeout(INDEXER_BARRIER_TIMEOUT, rx).await;
    }

    #[cfg(test)]
    pub(crate) fn test_channel() -> (Self, TestIndexerRx) {
        let (handle, rx) = Self::channel();
        (handle, TestIndexerRx { rx })
    }
}

#[cfg(test)]
pub(crate) struct TestIndexerRx {
    rx: IndexerReceiver,
}

#[cfg(test)]
impl TestIndexerRx {
    pub(crate) fn try_recv(
        &mut self,
    ) -> Result<IndexEvent, tokio::sync::mpsc::error::TryRecvError> {
        self.rx
            .try_recv()
            .ok_or(tokio::sync::mpsc::error::TryRecvError::Empty)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn single_fifo_queue_preserves_order_across_saturation_and_drains_on_drop() {
        let (handle, mut rx) = IndexerHandle::channel();
        // Fill non-critical capacity completely.
        for i in 0..INDEXER_QUEUE_CAPACITY {
            handle.send(IndexEvent::Outbound {
                line: format!("chunk-{i}"),
                finished_session_id: None,
                is_loading: false,
            });
        }
        // Extra non-critical event must be shed at capacity.
        handle.send(IndexEvent::Outbound {
            line: "dropped-chunk".to_owned(),
            finished_session_id: None,
            is_loading: false,
        });
        // Critical Turn 1 completion enters at back of the SAME FIFO queue (slot 4096).
        handle.send(IndexEvent::TurnFinished {
            session_id: "s1".to_owned(),
            stop_reason: "end_turn".to_owned(),
            is_error: false,
            suppress_push: false,
        });
        // Drain 256 items from front, reopening space below capacity.
        for _ in 0..256 {
            assert!(rx.try_recv().is_some());
        }
        // Now push Turn 2 prompt, non-critical tool update, and Barrier.
        handle.send(IndexEvent::Inbound(
            json!({
                "jsonrpc": "2.0", "id": 1, "method": "session/prompt",
                "params": {"sessionId": "s1", "prompt": [{"type": "text", "text": "Turn 2"}]}
            })
            .to_string(),
        ));
        handle.send(IndexEvent::Outbound {
            line: "turn2-tool".to_owned(),
            finished_session_id: None,
            is_loading: false,
        });
        let (ack_tx, _ack_rx) = oneshot::channel();
        handle.send(IndexEvent::Barrier(vec![ack_tx]));
        // Drop sender before draining: ALL queued items must still drain in strict FIFO order.
        drop(handle);

        let mut remaining = Vec::new();
        while let Some(ev) = rx.recv().await {
            remaining.push(ev);
        }
        // 4096 - 256 = 3840 non-critical chunks + TurnFinished + InboundPrompt + turn2-tool + Barrier.
        assert_eq!(remaining.len(), (INDEXER_QUEUE_CAPACITY - 256) + 4);
        let tail = &remaining[remaining.len() - 4..];
        assert!(matches!(tail[0], IndexEvent::TurnFinished { .. }));
        assert!(matches!(tail[1], IndexEvent::InboundPrompt { .. }));
        assert!(matches!(
            tail[2],
            IndexEvent::Outbound { ref line, .. } if line == "turn2-tool"
        ));
        assert!(matches!(tail[3], IndexEvent::Barrier(_)));
    }

    #[tokio::test]
    async fn barrier_coalescing_and_turn_finish_compaction_never_starve_inbound_prompts() {
        let (handle, mut rx) = IndexerHandle::channel();
        let huge_resp = json!({
            "jsonrpc": "2.0", "id": 9,
            "result": { "stopReason": "end_turn", "blob": "x".repeat(2 * 1024 * 1024) }
        })
        .to_string();
        for _ in 0..20 {
            handle.send(IndexEvent::Outbound {
                line: huge_resp.clone(),
                finished_session_id: Some("s-big".to_owned()),
                is_loading: false,
            });
        }
        let mut live_rxs = Vec::new();
        for i in 0..5000 {
            let (tx, r) = oneshot::channel();
            if i % 2 != 0 {
                live_rxs.push(r);
            }
            handle.send(IndexEvent::Barrier(vec![tx]));
        }
        handle.send(IndexEvent::InboundPrompt {
            session_id: "s-big".to_owned(),
            body: "Must not be starved".to_owned(),
        });
        handle.send(IndexEvent::InboundCancel {
            session_id: "s-big".to_owned(),
        });
        drop(handle);

        let mut events = Vec::new();
        while let Some(ev) = rx.recv().await {
            events.push(ev);
        }
        assert_eq!(events.len(), 23);
        assert!(
            events[..20]
                .iter()
                .all(|e| matches!(e, IndexEvent::TurnFinished { .. }))
        );
        assert!(
            matches!(&events[20], IndexEvent::Barrier(w) if !w.is_empty() && w.len() <= MAX_BARRIER_WAITERS)
        );
        assert!(matches!(events[21], IndexEvent::InboundPrompt { .. }));
        assert!(matches!(events[22], IndexEvent::InboundCancel { .. }));
        drop(live_rxs);
    }
}
