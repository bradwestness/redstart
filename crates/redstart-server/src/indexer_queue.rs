use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;
use tokio::sync::{Notify, oneshot};

use crate::db::truncate_utf8_bytes;
use crate::db_events::MAX_BODY_BYTES;
use crate::user_attachments::{encode_user_raw_json, extract_prompt_body_and_attachments};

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
        raw_json: Option<String>,
    },
    InboundCancel {
        session_id: String,
    },
    SessionAgent {
        session_id: String,
        agent_id: String,
    },
    SessionCreated {
        session_id: String,
        agent_id: String,
        cwd: Option<String>,
    },
    Outbound {
        line: String,
        finished_session_id: Option<String>,
        is_loading: bool,
    },
    TurnUsage {
        session_id: String,
        meta: Box<crate::turn_telemetry::TurnFinishMeta>,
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
                let (raw_body, attachments) = extract_prompt_body_and_attachments(params);
                let body = if raw_body.len() > MAX_BODY_BYTES {
                    truncate_utf8_bytes(&raw_body, MAX_BODY_BYTES).to_owned()
                } else {
                    raw_body
                };
                let raw_json = encode_user_raw_json(&attachments);
                Some(Self::InboundPrompt {
                    session_id: sid.to_owned(),
                    body,
                    raw_json,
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
            | Self::SessionCreated { .. }
            | Self::TurnUsage { .. }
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
            Self::InboundPrompt {
                session_id,
                body,
                raw_json,
            } => session_id.len() + body.len() + raw_json.as_ref().map_or(0, String::len),
            Self::InboundCancel { session_id } => session_id.len(),
            Self::SessionAgent {
                session_id,
                agent_id,
            } => session_id.len() + agent_id.len(),
            Self::SessionCreated {
                session_id,
                agent_id,
                cwd,
            } => session_id.len() + agent_id.len() + cwd.as_ref().map_or(0, String::len),
            Self::Outbound { line, .. } => line.len(),
            Self::TurnUsage { session_id, .. } => session_id.len() + 64,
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
        if let IndexEvent::Outbound {
            ref line,
            finished_session_id: Some(ref sid),
            ..
        } = ev
            && let Ok(val) = serde_json::from_str::<Value>(line)
            && let Some(meta) = crate::turn_telemetry::TurnFinishMeta::from_rpc_frame(&val)
        {
            self.enqueue_one(IndexEvent::TurnUsage {
                session_id: sid.clone(),
                meta: Box::new(meta),
            });
        }
        self.enqueue_one(ev);
    }

    fn enqueue_one(&self, ev: IndexEvent) {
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
#[path = "indexer_queue_tests.rs"]
mod tests;
