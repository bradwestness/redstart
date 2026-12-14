//! Focused `UniFFI` handles for Needs Attention Inbox coordination and bounded per-session
//! turn-telemetry LRU caching, backed by the single shared [`ClientCoreInner`] state machine.

use std::sync::Arc;

use super::core_inner::ClientCoreInner;
use super::types::{CoreActorEvent, CoreAttentionBeginRefresh, CoreAttentionFilterResult};
use crate::api::{CoreAttentionInbox, CoreTurnTelemetry, fetch_attention_inbox_async};

const ATTENTION_REFRESH_SLOT: &str = "attention_refresh";

/// Single-writer Needs Attention Inbox coordinator exported via `UniFFI`.
#[derive(uniffi::Object)]
pub struct CoreAttentionActor {
    inner: Arc<ClientCoreInner>,
}

impl CoreAttentionActor {
    pub(crate) fn from_inner(inner: Arc<ClientCoreInner>) -> Arc<Self> {
        Arc::new(Self { inner })
    }
}

#[uniffi::export]
impl CoreAttentionActor {
    /// Creates a standalone [`CoreAttentionActor`] (primarily for isolated tests).
    #[uniffi::constructor]
    #[must_use]
    pub fn new() -> Arc<Self> {
        Self::from_inner(ClientCoreInner::new())
    }

    #[must_use]
    pub fn host_gen(&self) -> i64 {
        self.inner.with_state(|s| s.attention.host_gen())
    }

    #[must_use]
    pub fn clear(&self) -> i64 {
        self.inner
            .effects
            .cancel_slot_and(ATTENTION_REFRESH_SLOT, || {
                self.inner.with_state(|s| s.attention.clear())
            })
    }

    #[must_use]
    pub fn begin_refresh(
        &self,
        expected_host_gen: Option<i64>,
    ) -> Option<CoreAttentionBeginRefresh> {
        self.inner.with_state(|s| {
            if s.closed {
                None
            } else {
                s.attention.begin_refresh(expected_host_gen)
            }
        })
    }

    #[must_use]
    pub fn is_refresh_current(&self, host_gen: i64, refresh_seq: i64) -> bool {
        self.inner
            .with_state(|s| s.attention.is_refresh_current(host_gen, refresh_seq))
    }

    #[allow(clippy::needless_pass_by_value)]
    #[must_use]
    pub fn add_pending_reads(&self, host_gen: i64, session_ids: Vec<String>) -> bool {
        self.inner
            .with_state(|s| s.attention.add_pending_reads(host_gen, &session_ids))
    }

    #[allow(clippy::needless_pass_by_value)]
    pub fn release_pending_reads(&self, host_gen: i64, session_ids: Vec<String>) {
        self.inner
            .with_state(|s| s.attention.release_pending_reads(host_gen, &session_ids));
    }

    #[must_use]
    pub fn accept_refresh(
        &self,
        host_gen: i64,
        refresh_seq: i64,
        fetched: CoreAttentionInbox,
    ) -> CoreAttentionFilterResult {
        self.inner.with_state(|s| {
            s.attention
                .accept_refresh_result(host_gen, refresh_seq, fetched)
        })
    }

    /// Launches a latest-wins async `GET /api/attention` refresh inside `EffectSlotManager`,
    /// atomically acquiring `(host_gen, refresh_seq)` with slot installation (`effects -> state`)
    /// so concurrent refreshes or `clear()` can never invert slot ownership.
    pub fn trigger_refresh(&self, ws_url: String, token: Option<String>, host_id: String) {
        if ws_url.trim().is_empty() {
            return;
        }
        let inner_acquire = Arc::clone(&self.inner);
        let inner_task = Arc::clone(&self.inner);
        let _ = self.inner.effects.launch_latest_with(
            ATTENTION_REFRESH_SLOT,
            move || {
                inner_acquire.with_state(|s| {
                    if s.closed {
                        None
                    } else {
                        s.attention.begin_refresh(None)
                    }
                })
            },
            move |ticket, _seq, _cancel| async move {
                let Some(fetched) = fetch_attention_inbox_async(ws_url, token).await else {
                    return;
                };
                let should_wake = inner_task.with_state(|s| {
                    if s.closed {
                        return false;
                    }
                    let filtered = s.attention.accept_refresh_result(
                        ticket.host_gen,
                        ticket.refresh_seq,
                        fetched,
                    );
                    if filtered.accepted
                        && let Some(inbox) = filtered.inbox
                    {
                        s.push_event(CoreActorEvent::AttentionInboxUpdated { host_id, inbox })
                    } else {
                        false
                    }
                });
                if should_wake {
                    inner_task.wake_notifier();
                }
            },
        );
    }
}

/// Single-writer bounded turn-telemetry LRU cache and catch-up tracker exported via `UniFFI`.
#[derive(uniffi::Object)]
pub struct CoreTelemetryCache {
    inner: Arc<ClientCoreInner>,
}

impl CoreTelemetryCache {
    pub(crate) fn from_inner(inner: Arc<ClientCoreInner>) -> Arc<Self> {
        Arc::new(Self { inner })
    }
}

#[uniffi::export]
impl CoreTelemetryCache {
    /// Creates a standalone [`CoreTelemetryCache`] (primarily for isolated tests).
    #[uniffi::constructor]
    #[must_use]
    pub fn new() -> Arc<Self> {
        Self::from_inner(ClientCoreInner::new())
    }

    #[must_use]
    pub fn begin_fetch(&self, host_id: &str, session_id: &str) -> i64 {
        self.inner
            .with_state(|s| s.telemetry.begin_fetch(host_id, session_id))
    }

    #[must_use]
    pub fn is_fetch_current(&self, host_id: &str, session_id: &str, seq: i64) -> bool {
        self.inner
            .with_state(|s| s.telemetry.is_fetch_current(host_id, session_id, seq))
    }

    #[must_use]
    pub fn get_cached(&self, host_id: &str, session_id: &str) -> Vec<CoreTurnTelemetry> {
        self.inner
            .with_state(|s| s.telemetry.get_cached(host_id, session_id))
    }

    #[must_use]
    pub fn merge_fetched(
        &self,
        host_id: &str,
        session_id: &str,
        expected_seq: i64,
        fetched: Vec<CoreTurnTelemetry>,
    ) -> Option<Vec<CoreTurnTelemetry>> {
        self.inner.with_state(|s| {
            s.telemetry
                .merge_fetched(host_id, session_id, expected_seq, fetched)
        })
    }

    #[must_use]
    pub fn upsert_live(
        &self,
        host_id: &str,
        session_id: &str,
        record: CoreTurnTelemetry,
    ) -> Vec<CoreTurnTelemetry> {
        self.inner
            .with_state(|s| s.telemetry.upsert_live(host_id, session_id, record))
    }

    pub fn mark_pending_catch_up(&self, host_id: &str, session_id: &str) {
        self.inner
            .with_state(|s| s.telemetry.mark_pending_catch_up(host_id, session_id));
    }

    #[must_use]
    pub fn take_pending_catch_up(&self, host_id: &str, session_id: &str) -> bool {
        self.inner
            .with_state(|s| s.telemetry.take_pending_catch_up(host_id, session_id))
    }

    pub fn clear(&self) {
        self.inner.with_state(|s| s.telemetry.clear());
    }
}
