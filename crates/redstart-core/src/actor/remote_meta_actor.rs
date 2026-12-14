//! Focused `UniFFI` handle for per-key FIFO remote session metadata mutations, backed by the
//! single shared [`ClientCoreInner`] state machine.

use std::sync::Arc;

use super::core_inner::ClientCoreInner;
use super::types::{
    CoreActorEvent, CoreRemoteMetaDispatchResult, CoreRemoteMetaOutcome, CoreRemoteMetaOverride,
    CoreRemoteMetaQueuedOp, CoreRemoteMetaRequest,
};
use crate::api::update_remote_session_meta_async;
use crate::http_client::{CoreCancelToken, http_runtime_handle};

/// Single-writer per-key FIFO remote session metadata controller exported via `UniFFI`.
#[derive(uniffi::Object)]
pub struct CoreRemoteMetaActor {
    inner: Arc<ClientCoreInner>,
}

impl CoreRemoteMetaActor {
    pub(crate) fn from_inner(inner: Arc<ClientCoreInner>) -> Arc<Self> {
        Arc::new(Self { inner })
    }

    fn spawn_fifo_runner(&self, op: CoreRemoteMetaQueuedOp, epoch_cancel: Arc<CoreCancelToken>) {
        let inner = Arc::clone(&self.inner);
        http_runtime_handle().spawn(async move {
            let mut current = Some(op);
            while let Some(step) = current {
                let stale = inner.with_state(|s| s.closed || s.remote_meta.epoch() != step.epoch);
                if stale || epoch_cancel.is_cancelled() {
                    break;
                }
                let req_fut = update_remote_session_meta_async(
                    step.ws_url,
                    step.token,
                    step.host_id.clone(),
                    step.session_id.clone(),
                    step.pinned,
                    step.archived,
                );
                let res_opt = tokio::select! {
                    biased;
                    () = epoch_cancel.cancelled() => None,
                    out = req_fut => Some(out),
                };
                let Some(res) = res_opt else {
                    break;
                };
                let (next_op, should_wake) = inner.with_state(|s| {
                    if s.closed {
                        return (None, false);
                    }
                    let (outcome, err_msg) = match res {
                        Ok(meta) => (
                            s.remote_meta.complete_success(
                                step.epoch,
                                &step.host_id,
                                &step.session_id,
                                step.seq,
                                step.pinned,
                                step.archived,
                                meta.pinned,
                                meta.archived,
                            ),
                            None,
                        ),
                        Err(err) => (
                            s.remote_meta.complete_failure(
                                step.epoch,
                                &step.host_id,
                                &step.session_id,
                                step.seq,
                                step.pinned,
                                step.archived,
                            ),
                            Some(err.to_string()),
                        ),
                    };
                    if !outcome.active {
                        return (None, false);
                    }
                    let mut pushed = false;
                    if outcome.is_latest {
                        pushed |= s.push_event(CoreActorEvent::RemoteMetaInvalidatePendingRefresh);
                    }
                    if outcome.patch_pinned.is_some() || outcome.patch_archived.is_some() {
                        pushed |= s.push_event(CoreActorEvent::RemoteMetaPatched {
                            host_id: outcome.host_id,
                            session_id: outcome.session_id,
                            pinned: outcome.patch_pinned,
                            archived: outcome.patch_archived,
                        });
                    }
                    if let Some(message) = err_msg {
                        pushed |= s.push_event(CoreActorEvent::RemoteMetaFailed {
                            host_id: step.host_id,
                            session_id: step.session_id,
                            message,
                        });
                    }
                    if outcome.is_latest && outcome.all_idle {
                        pushed |= s.push_event(CoreActorEvent::RemoteMetaRefreshRequested);
                    }
                    (outcome.next_request, pushed)
                });
                if should_wake {
                    inner.wake_notifier();
                }
                current = next_op;
            }
        });
    }
}

#[uniffi::export]
impl CoreRemoteMetaActor {
    /// Creates a standalone [`CoreRemoteMetaActor`] (primarily for isolated tests).
    #[uniffi::constructor]
    #[must_use]
    pub fn new() -> Arc<Self> {
        Self::from_inner(ClientCoreInner::new())
    }

    pub fn reset(&self) {
        let prev_cancel = self.inner.with_state(|s| s.remote_meta.reset());
        prev_cancel.cancel();
    }

    #[must_use]
    pub fn pending_overrides(&self) -> Vec<CoreRemoteMetaOverride> {
        self.inner.with_state(|s| s.remote_meta.pending_overrides())
    }

    /// Enqueues a per-key FIFO remote metadata update and executes it asynchronously on
    /// `redstart-core`'s Tokio runtime, emitting ordered [`CoreActorEvent`] notifications.
    #[must_use]
    pub fn dispatch(&self, request: CoreRemoteMetaRequest) -> CoreRemoteMetaDispatchResult {
        let (result, immediate, epoch_cancel, should_wake) = self.inner.with_state(|s| {
            if s.closed {
                return (
                    CoreRemoteMetaDispatchResult {
                        accepted: false,
                        should_start_now: false,
                        epoch: s.remote_meta.epoch(),
                        seq: 0,
                        host_id: request.host_id.trim().to_owned(),
                        session_id: request.session_id.trim().to_owned(),
                        optimistic_pinned: None,
                        optimistic_archived: None,
                    },
                    None,
                    s.remote_meta.epoch_cancel(),
                    false,
                );
            }
            let (result, immediate) = s.remote_meta.enqueue(request);
            let mut pushed = false;
            if result.accepted {
                pushed |= s.push_event(CoreActorEvent::RemoteMetaInvalidatePendingRefresh);
                pushed |= s.push_event(CoreActorEvent::RemoteMetaPatched {
                    host_id: result.host_id.clone(),
                    session_id: result.session_id.clone(),
                    pinned: result.optimistic_pinned,
                    archived: result.optimistic_archived,
                });
            }
            (result, immediate, s.remote_meta.epoch_cancel(), pushed)
        });
        if should_wake {
            self.inner.wake_notifier();
        }
        if let Some(op) = immediate {
            self.spawn_fifo_runner(op, epoch_cancel);
        }
        result
    }

    /// Enqueues a per-key FIFO remote metadata mutation without spawning an internal HTTP task,
    /// allowing callers with injected transports (e.g. unit-test fakes) to drive completion directly.
    #[must_use]
    pub fn enqueue_manual(&self, request: CoreRemoteMetaRequest) -> CoreRemoteMetaDispatchResult {
        self.inner.with_state(|s| {
            if s.closed {
                CoreRemoteMetaDispatchResult {
                    accepted: false,
                    should_start_now: false,
                    epoch: s.remote_meta.epoch(),
                    seq: 0,
                    host_id: request.host_id.trim().to_owned(),
                    session_id: request.session_id.trim().to_owned(),
                    optimistic_pinned: None,
                    optimistic_archived: None,
                }
            } else {
                s.remote_meta.enqueue(request).0
            }
        })
    }

    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn complete_success(
        &self,
        epoch: i64,
        host_id: &str,
        session_id: &str,
        seq: i64,
        requested_pinned: Option<bool>,
        requested_archived: Option<bool>,
        response_pinned: Option<bool>,
        response_archived: Option<bool>,
    ) -> CoreRemoteMetaOutcome {
        self.inner.with_state(|s| {
            s.remote_meta.complete_success(
                epoch,
                host_id,
                session_id,
                seq,
                requested_pinned,
                requested_archived,
                response_pinned,
                response_archived,
            )
        })
    }

    #[must_use]
    pub fn complete_failure(
        &self,
        epoch: i64,
        host_id: &str,
        session_id: &str,
        seq: i64,
        requested_pinned: Option<bool>,
        requested_archived: Option<bool>,
    ) -> CoreRemoteMetaOutcome {
        self.inner.with_state(|s| {
            s.remote_meta.complete_failure(
                epoch,
                host_id,
                session_id,
                seq,
                requested_pinned,
                requested_archived,
            )
        })
    }

    /// Aborts a key's in-flight/queued manual runner (e.g. on coroutine cancellation) and returns
    /// every cancelled sequence number so callers can release pending handles cleanly.
    #[must_use]
    pub fn cancel_key(&self, epoch: i64, host_id: &str, session_id: &str) -> Vec<i64> {
        self.inner
            .with_state(|s| s.remote_meta.cancel_key(epoch, host_id, session_id))
    }
}
