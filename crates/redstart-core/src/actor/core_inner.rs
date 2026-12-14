//! Shared single-writer state container and lazy, panic-safe FIFO event dispatcher owned by
//! [`crate::actor::ClientCoreActor`] and its domain sub-actors.
//!
//! Lock ordering is strictly `effects -> state` (never `state -> effects`), and no lock is ever
//! held across `.await`, network I/O, or foreign `UniFFI` listener callbacks.

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex as StdMutex};

use tokio::sync::Notify;
use tokio::task::JoinHandle;

use super::attention_and_telemetry_state::{AttentionCoordinatorState, TelemetryCacheState};
use super::catalog_state::{CatalogRevState, PendingConnectGateState, SilentSnapshotGateState};
use super::domain_slots::DomainSlotsState;
use super::effect_slots::EffectSlotManager;
use super::remote_meta_state::RemoteMetaQueueState;
use super::types::{CoreActorEvent, CoreActorListener};
use crate::http_client::{CoreCancelToken, http_runtime_handle};

const MAX_NOTIFY_QUEUE: usize = 256;

#[derive(Debug, Default)]
pub(crate) struct ClientCoreState {
    pub(crate) closed: bool,
    pub(crate) connection_epoch: i64,
    pub(crate) select_session_gen: i64,
    pub(crate) turn_generation: i64,
    pub(crate) catalog_rev: CatalogRevState,
    pub(crate) silent_snapshot: SilentSnapshotGateState,
    pub(crate) connect_gate: PendingConnectGateState,
    pub(crate) remote_meta: RemoteMetaQueueState,
    pub(crate) attention: AttentionCoordinatorState,
    pub(crate) telemetry: TelemetryCacheState,
    pub(crate) domain_slots: DomainSlotsState,
    pub(crate) notify_queue: VecDeque<CoreActorEvent>,
}

impl ClientCoreState {
    /// Enqueues an ordered notification inside the state lock so notification order strictly
    /// matches state-transition order, coalescing superseded snapshots and idempotent markers.
    pub(crate) fn push_event(&mut self, event: CoreActorEvent) -> bool {
        if self.closed {
            return false;
        }
        match &event {
            CoreActorEvent::AttentionInboxUpdated { host_id, .. } => {
                if let Some(existing) = self.notify_queue.iter_mut().find(|e| {
                    matches!(
                        e,
                        CoreActorEvent::AttentionInboxUpdated { host_id: h, .. } if h == host_id
                    )
                }) {
                    *existing = event;
                    return true;
                }
            }
            CoreActorEvent::RemoteMetaInvalidatePendingRefresh => {
                if self
                    .notify_queue
                    .iter()
                    .any(|e| matches!(e, CoreActorEvent::RemoteMetaInvalidatePendingRefresh))
                {
                    return true;
                }
            }
            CoreActorEvent::RemoteMetaRefreshRequested => {
                if self
                    .notify_queue
                    .iter()
                    .any(|e| matches!(e, CoreActorEvent::RemoteMetaRefreshRequested))
                {
                    return true;
                }
            }
            CoreActorEvent::RemoteMetaPatched { .. } | CoreActorEvent::RemoteMetaFailed { .. } => {}
        }
        if self.notify_queue.len() >= MAX_NOTIFY_QUEUE {
            let _ = self.notify_queue.pop_front();
        }
        self.notify_queue.push_back(event);
        true
    }
}

pub(crate) struct ClientCoreInner {
    pub(crate) state: Arc<StdMutex<ClientCoreState>>,
    pub(crate) effects: Arc<EffectSlotManager>,
    listener: Arc<StdMutex<Option<Arc<dyn CoreActorListener>>>>,
    notify_wake: Arc<Notify>,
    shutdown_cancel: Arc<CoreCancelToken>,
    notify_task: StdMutex<Option<JoinHandle<()>>>,
}

impl Drop for ClientCoreInner {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl ClientCoreInner {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Arc::new(StdMutex::new(ClientCoreState::default())),
            effects: EffectSlotManager::new(),
            listener: Arc::new(StdMutex::new(None)),
            notify_wake: Arc::new(Notify::new()),
            shutdown_cancel: CoreCancelToken::new(),
            notify_task: StdMutex::new(None),
        })
    }

    pub(crate) fn with_state<R>(&self, f: impl FnOnce(&mut ClientCoreState) -> R) -> R {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        f(&mut guard)
    }

    pub(crate) fn wake_notifier(&self) {
        self.notify_wake.notify_one();
    }

    fn ensure_notify_task_started(self: &Arc<Self>) {
        let mut task_guard = self
            .notify_task
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if task_guard
            .as_ref()
            .is_some_and(|handle| !handle.is_finished())
        {
            return;
        }
        let state = Arc::clone(&self.state);
        let listener = Arc::clone(&self.listener);
        let wake = Arc::clone(&self.notify_wake);
        let cancel = Arc::clone(&self.shutdown_cancel);
        let handle = http_runtime_handle().spawn(async move {
            loop {
                let notified = wake.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                let next = {
                    let mut guard = state
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if guard.closed {
                        break;
                    }
                    guard.notify_queue.pop_front()
                };
                if let Some(event) = next {
                    let cb = listener
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .clone();
                    if let Some(cb) = cb {
                        let _ = tokio::task::spawn_blocking(move || {
                            let _ = catch_unwind(AssertUnwindSafe(|| cb.on_actor_event(event)));
                        })
                        .await;
                    }
                    continue;
                }
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => break,
                    () = notified => {}
                }
            }
        });
        *task_guard = Some(handle);
    }

    pub(crate) fn set_listener(self: &Arc<Self>, listener: Option<Box<dyn CoreActorListener>>) {
        let is_closed = self.with_state(|s| s.closed);
        if is_closed {
            *self
                .listener
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
            return;
        }
        let has_listener = listener.is_some();
        let next: Option<Arc<dyn CoreActorListener>> = listener.map(Arc::from);
        *self
            .listener
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = next;
        if has_listener {
            self.ensure_notify_task_started();
            self.wake_notifier();
        } else if let Some(handle) = self
            .notify_task
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        {
            handle.abort();
        }
    }

    pub(crate) fn shutdown(&self) {
        self.effects.close();
        let prev_remote_cancel = self.with_state(|s| {
            s.closed = true;
            s.notify_queue.clear();
            s.domain_slots.clear_all();
            s.remote_meta.reset()
        });
        prev_remote_cancel.cancel();
        self.shutdown_cancel.cancel();
        *self
            .listener
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        if let Some(handle) = self
            .notify_task
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        {
            handle.abort();
        }
    }
}
