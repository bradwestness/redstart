//! Pure, lock-free bounded tracker for in-flight `session/load` replays with TTL expiry.

use std::collections::HashMap;
use std::time::Duration;

use serde_json::Value;
use tokio::time::Instant;

use crate::agent_frame_security::{canonicalize_id_value, rpc_ids_equal};
use crate::agent_load_tracker::{MAX_RPC_SESSION_ID_BYTES, is_valid_rpc_id};

const MAX_LOADING_SESSIONS: usize = 256;
const MAX_IDS_PER_SESSION: usize = 64;
const LOADING_SESSION_TTL: Duration = Duration::from_secs(120);

struct LoadEntry {
    id: Value,
    inserted_at: Instant,
    last_activity: Option<Instant>,
}

type LoadingSessionMap = HashMap<String, Vec<LoadEntry>>;

/// Pure, lock-free bounded tracker for in-flight `session/load` replays with TTL expiry.
#[derive(Default)]
pub(crate) struct SessionLoadState {
    loading_sessions: LoadingSessionMap,
}

impl SessionLoadState {
    fn prune_expired(&mut self, now: Instant) {
        self.loading_sessions.retain(|_, entries| {
            entries.retain(|e| now.saturating_duration_since(e.inserted_at) < LOADING_SESSION_TTL);
            !entries.is_empty()
        });
    }

    pub(crate) fn record_load_at(&mut self, session_id: &str, id: Value, now: Instant) {
        if session_id.len() > MAX_RPC_SESSION_ID_BYTES || id.is_null() || !is_valid_rpc_id(&id) {
            return;
        }
        let id = canonicalize_id_value(&id).unwrap_or(id);
        self.prune_expired(now);
        if self.loading_sessions.len() >= MAX_LOADING_SESSIONS
            && !self.loading_sessions.contains_key(session_id)
            && let Some(oldest) = self
                .loading_sessions
                .iter()
                .min_by_key(|(_, v)| v.first().map_or(now, |e| e.inserted_at))
                .map(|(k, _)| k.clone())
        {
            self.loading_sessions.remove(&oldest);
        }
        let ids = self
            .loading_sessions
            .entry(session_id.to_owned())
            .or_default();
        if !ids.iter().any(|e| rpc_ids_equal(&e.id, &id)) {
            if ids.len() >= MAX_IDS_PER_SESSION {
                ids.remove(0);
            }
            ids.push(LoadEntry {
                id,
                inserted_at: now,
                last_activity: None,
            });
        }
    }

    pub(crate) fn unregister(&mut self, session_id: &str, id: &Value) {
        if let Some(ids) = self.loading_sessions.get_mut(session_id) {
            ids.retain(|e| !rpc_ids_equal(&e.id, id));
            if ids.is_empty() {
                self.loading_sessions.remove(session_id);
            }
        }
    }

    pub(crate) fn complete_by_response_id_at(&mut self, resp_id: &Value, now: Instant) {
        if resp_id.is_null() {
            return;
        }
        self.prune_expired(now);
        self.loading_sessions.retain(|_, ids| {
            ids.retain(|e| !rpc_ids_equal(&e.id, resp_id));
            !ids.is_empty()
        });
    }

    #[must_use]
    pub(crate) fn has_any(&self) -> bool {
        !self.loading_sessions.is_empty()
    }

    pub(crate) fn is_loading_at(&mut self, session_id: &str, now: Instant) -> bool {
        self.prune_expired(now);
        self.loading_sessions.contains_key(session_id)
    }

    pub(crate) fn note_replay_update_at(&mut self, session_id: &str, now: Instant) -> bool {
        self.prune_expired(now);
        if let Some(entries) = self.loading_sessions.get_mut(session_id) {
            for entry in entries.iter_mut() {
                entry.last_activity = Some(now);
            }
            true
        } else {
            false
        }
    }

    pub(crate) fn has_active_load_at(
        &mut self,
        session_id: &str,
        idle_threshold: Duration,
        now: Instant,
    ) -> bool {
        self.prune_expired(now);
        self.loading_sessions
            .get(session_id)
            .is_some_and(|entries| {
                entries.iter().any(|e| {
                    now.saturating_duration_since(e.last_activity.unwrap_or(e.inserted_at))
                        < idle_threshold
                })
            })
    }

    pub(crate) fn clear_stale_session_at(
        &mut self,
        session_id: &str,
        idle_threshold: Duration,
        now: Instant,
    ) {
        self.prune_expired(now);
        if let Some(entries) = self.loading_sessions.get_mut(session_id) {
            entries.retain(|e| {
                now.saturating_duration_since(e.last_activity.unwrap_or(e.inserted_at))
                    < idle_threshold
            });
            if entries.is_empty() {
                self.loading_sessions.remove(session_id);
            }
        }
    }

    pub(crate) fn remove_session(&mut self, session_id: &str) {
        self.loading_sessions.remove(session_id);
    }

    pub(crate) fn clear(&mut self) {
        self.loading_sessions.clear();
    }
}
