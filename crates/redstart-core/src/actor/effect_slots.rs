//! Keyed latest-wins Tokio `EffectSlotManager` with cooperative `CoreCancelToken` cancellation
//! and bounded generation-fenced slot sequence tracking.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::sync::{Arc, Mutex};

use tokio::task::JoinHandle;

use crate::http_client::{CoreCancelToken, http_runtime_handle};

const MAX_LOGICAL_SLOTS: usize = 256;

struct ActiveSlot {
    op_seq: i64,
    cancel: Arc<CoreCancelToken>,
    handle: JoinHandle<()>,
}

#[derive(Default)]
struct SlotsInner {
    closed: bool,
    next_seq: i64,
    active: HashMap<String, ActiveSlot>,
    logical_seqs: HashMap<String, i64>,
    logical_order: VecDeque<String>,
}

impl SlotsInner {
    fn bump_seq(&mut self) -> i64 {
        self.next_seq = self.next_seq.wrapping_add(1);
        if self.next_seq <= 0 {
            self.next_seq = 1;
        }
        self.next_seq
    }

    fn record_logical_seq(&mut self, slot: String, seq: i64) {
        if let Some(pos) = self.logical_order.iter().position(|k| k == &slot) {
            self.logical_order.remove(pos);
        }
        self.logical_seqs.insert(slot.clone(), seq);
        self.logical_order.push_back(slot);
        while self.logical_order.len() > MAX_LOGICAL_SLOTS {
            if let Some(evicted) = self.logical_order.pop_front() {
                self.logical_seqs.remove(&evicted);
            }
        }
    }

    fn remove_logical_seq(&mut self, slot: &str) {
        if self.logical_seqs.remove(slot).is_some()
            && let Some(pos) = self.logical_order.iter().position(|k| k == slot)
        {
            self.logical_order.remove(pos);
        }
    }
}

/// Manages named latest-wins async effect slots on `redstart-core`'s shared Tokio runtime.
///
/// Launching a new task in a slot immediately cancels the prior slot's [`CoreCancelToken`] and
/// aborts its [`JoinHandle`], while bumping a monotonic `op_seq` so late results are dropped.
#[derive(Default)]
pub(crate) struct EffectSlotManager {
    inner: Mutex<SlotsInner>,
}

impl EffectSlotManager {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Claims a new monotonic sequence number for a logical slot without spawning a Tokio task.
    pub(crate) fn begin_logical_slot(&self, slot: &str) -> Option<i64> {
        let mut guard = self.inner.lock().ok()?;
        if guard.closed {
            return None;
        }
        let seq = guard.bump_seq();
        guard.record_logical_seq(slot.to_owned(), seq);
        Some(seq)
    }

    pub(crate) fn is_logical_slot_current(&self, slot: &str, op_seq: i64) -> bool {
        self.inner
            .lock()
            .is_ok_and(|g| !g.closed && g.logical_seqs.get(slot).copied() == Some(op_seq))
    }

    /// Atomically runs `acquire_ticket` while holding the slot table lock (`effects -> state`
    /// ordering) and installs a latest-wins async task in `slot`, cancelling any prior task after
    /// releasing locks.
    pub(crate) fn launch_latest_with<T, Acquire, MakeFut, Fut>(
        self: &Arc<Self>,
        slot: &str,
        acquire_ticket: Acquire,
        make_future: MakeFut,
    ) -> Option<i64>
    where
        Acquire: FnOnce() -> Option<T>,
        MakeFut: FnOnce(T, i64, Arc<CoreCancelToken>) -> Fut,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let cancel = CoreCancelToken::new();
        let slot_name = slot.to_owned();
        let (op_seq, prev) = {
            let mut guard = self.inner.lock().ok()?;
            if guard.closed {
                return None;
            }
            let ticket = acquire_ticket()?;
            let seq = guard.bump_seq();
            guard.record_logical_seq(slot_name.clone(), seq);
            let prev = guard.active.remove(&slot_name);
            let fut = make_future(ticket, seq, Arc::clone(&cancel));
            let mgr = Arc::clone(self);
            let cleanup_slot = slot_name.clone();
            let cancel_for_task = Arc::clone(&cancel);
            let handle = http_runtime_handle().spawn(async move {
                tokio::select! {
                    biased;
                    () = cancel_for_task.cancelled() => {}
                    () = fut => {}
                }
                mgr.cleanup_if_matches(&cleanup_slot, seq);
            });
            guard.active.insert(
                slot_name,
                ActiveSlot {
                    op_seq: seq,
                    cancel,
                    handle,
                },
            );
            (seq, prev)
        };
        if let Some(old) = prev {
            old.cancel.cancel();
            old.handle.abort();
        }
        Some(op_seq)
    }

    /// Atomically removes `slot` and invokes `on_cancelled` under the slot lock (`effects -> state`
    /// ordering), then cancels/aborts the evicted task after dropping locks.
    pub(crate) fn cancel_slot_and<R>(&self, slot: &str, on_cancelled: impl FnOnce() -> R) -> R {
        let (res, prev) = {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.remove_logical_seq(slot);
            let prev = guard.active.remove(slot);
            let res = on_cancelled();
            (res, prev)
        };
        if let Some(old) = prev {
            old.cancel.cancel();
            old.handle.abort();
        }
        res
    }

    pub(crate) fn cancel_slot(&self, slot: &str) {
        self.cancel_slot_and(slot, || {});
    }

    pub(crate) fn cancel_all(&self) {
        let drained = {
            let Ok(mut guard) = self.inner.lock() else {
                return;
            };
            let _ = guard.bump_seq();
            guard.logical_seqs.clear();
            guard.logical_order.clear();
            guard.active.drain().map(|(_, v)| v).collect::<Vec<_>>()
        };
        for old in drained {
            old.cancel.cancel();
            old.handle.abort();
        }
    }

    pub(crate) fn close(&self) {
        let drained = {
            let Ok(mut guard) = self.inner.lock() else {
                return;
            };
            guard.closed = true;
            guard.logical_seqs.clear();
            guard.logical_order.clear();
            guard.active.drain().map(|(_, v)| v).collect::<Vec<_>>()
        };
        for old in drained {
            old.cancel.cancel();
            old.handle.abort();
        }
    }

    fn cleanup_if_matches(&self, slot: &str, op_seq: i64) {
        let Ok(mut guard) = self.inner.lock() else {
            return;
        };
        if guard.active.get(slot).is_some_and(|a| a.op_seq == op_seq) {
            guard.active.remove(slot);
        }
    }
}
