//! Pure single-writer state for Needs Attention Inbox pending-read filtering and bounded
//! session turn-telemetry LRU caching + catch-up tracking.

use std::collections::{HashMap, HashSet, VecDeque};

use super::types::{CoreAttentionBeginRefresh, CoreAttentionFilterResult};
use crate::api::{CoreAttentionInbox, CoreTurnTelemetry, recompute_counts};
use crate::domain::{core_merge_turn_telemetry_lists, core_upsert_live_turn_telemetry};

const MAX_CACHED_TELEMETRY_SESSIONS: usize = 32;
const MAX_FETCH_SEQ_ENTRIES: usize = MAX_CACHED_TELEMETRY_SESSIONS * 4;

/// Pure state for Needs Attention Inbox refresh sequencing and pending `markRead` suppression.
#[derive(Debug, Default)]
pub(crate) struct AttentionCoordinatorState {
    host_gen: i64,
    refresh_seq: i64,
    pending_read_counts: HashMap<String, u32>,
}

impl AttentionCoordinatorState {
    pub(crate) fn host_gen(&self) -> i64 {
        self.host_gen
    }

    pub(crate) fn clear(&mut self) -> i64 {
        self.host_gen = self.host_gen.wrapping_add(1);
        self.refresh_seq = self.refresh_seq.wrapping_add(1);
        self.pending_read_counts.clear();
        self.host_gen
    }

    pub(crate) fn begin_refresh(
        &mut self,
        expected_host_gen: Option<i64>,
    ) -> Option<CoreAttentionBeginRefresh> {
        if let Some(expected) = expected_host_gen
            && expected != self.host_gen
        {
            return None;
        }
        self.refresh_seq = self.refresh_seq.wrapping_add(1);
        Some(CoreAttentionBeginRefresh {
            host_gen: self.host_gen,
            refresh_seq: self.refresh_seq,
        })
    }

    pub(crate) fn is_refresh_current(&self, host_gen: i64, refresh_seq: i64) -> bool {
        self.host_gen == host_gen && self.refresh_seq == refresh_seq
    }

    pub(crate) fn add_pending_reads(&mut self, host_gen: i64, session_ids: &[String]) -> bool {
        if self.host_gen != host_gen {
            return false;
        }
        let mut added = false;
        for sid in session_ids {
            if !sid.is_empty() {
                let entry = self.pending_read_counts.entry(sid.clone()).or_insert(0);
                *entry = entry.saturating_add(1);
                added = true;
            }
        }
        if added {
            // Invalidate any already-filtered pre-markRead snapshot so it cannot overwrite the
            // optimistic dismissal while markRead is in flight.
            self.refresh_seq = self.refresh_seq.wrapping_add(1);
        }
        true
    }

    pub(crate) fn release_pending_reads(&mut self, host_gen: i64, session_ids: &[String]) {
        if self.host_gen != host_gen {
            return;
        }
        for sid in session_ids {
            if let Some(count) = self.pending_read_counts.get_mut(sid) {
                if *count <= 1 {
                    self.pending_read_counts.remove(sid);
                } else {
                    *count -= 1;
                }
            }
        }
    }

    pub(crate) fn accept_refresh_result(
        &self,
        host_gen: i64,
        refresh_seq: i64,
        fetched: CoreAttentionInbox,
    ) -> CoreAttentionFilterResult {
        if !self.is_refresh_current(host_gen, refresh_seq) {
            return CoreAttentionFilterResult {
                accepted: false,
                inbox: None,
            };
        }
        let filtered_items = if self.pending_read_counts.is_empty() {
            fetched.items
        } else {
            fetched
                .items
                .into_iter()
                .filter(|item| {
                    !(item.kind == "unread_turn"
                        && self.pending_read_counts.contains_key(&item.session_id))
                })
                .collect()
        };
        let counts = recompute_counts(&filtered_items);
        CoreAttentionFilterResult {
            accepted: true,
            inbox: Some(CoreAttentionInbox {
                counts,
                items: filtered_items,
            }),
        }
    }
}

/// Pure single-writer bounded LRU cache, fetch sequence map, and pending catch-up set for
/// per-session turn telemetry.
#[derive(Debug, Default)]
pub(crate) struct TelemetryCacheState {
    next_fetch_seq: i64,
    fetch_seq: HashMap<String, i64>,
    fetch_seq_lru: VecDeque<String>,
    pending_catch_up: HashSet<String>,
    pending_catch_up_order: VecDeque<String>,
    cache: HashMap<String, Vec<CoreTurnTelemetry>>,
    lru_order: VecDeque<String>,
}

fn telemetry_key(host_id: &str, session_id: &str) -> String {
    format!("{host_id}\0{session_id}")
}

impl TelemetryCacheState {
    fn touch_lru(&mut self, key: &str) {
        if let Some(pos) = self.lru_order.iter().position(|k| k == key) {
            self.lru_order.remove(pos);
        }
        self.lru_order.push_back(key.to_owned());
        while self.lru_order.len() > MAX_CACHED_TELEMETRY_SESSIONS {
            if let Some(evicted) = self.lru_order.pop_front() {
                self.cache.remove(&evicted);
            }
        }
    }

    fn touch_fetch_seq_lru(&mut self, key: &str) {
        if let Some(pos) = self.fetch_seq_lru.iter().position(|k| k == key) {
            self.fetch_seq_lru.remove(pos);
        }
        self.fetch_seq_lru.push_back(key.to_owned());
        while self.fetch_seq_lru.len() > MAX_FETCH_SEQ_ENTRIES {
            if let Some(evicted) = self.fetch_seq_lru.pop_front() {
                self.fetch_seq.remove(&evicted);
            }
        }
    }

    pub(crate) fn clear(&mut self) {
        // Keep `next_fetch_seq` monotonic across clears so pre-clear fetches can never collide
        // with post-clear fetch sequence numbers.
        self.fetch_seq.clear();
        self.fetch_seq_lru.clear();
        self.pending_catch_up.clear();
        self.pending_catch_up_order.clear();
        self.cache.clear();
        self.lru_order.clear();
    }

    pub(crate) fn begin_fetch(&mut self, host_id: &str, session_id: &str) -> i64 {
        let key = telemetry_key(host_id, session_id);
        self.next_fetch_seq = self.next_fetch_seq.wrapping_add(1);
        if self.next_fetch_seq <= 0 {
            self.next_fetch_seq = 1;
        }
        let seq = self.next_fetch_seq;
        self.fetch_seq.insert(key.clone(), seq);
        self.touch_fetch_seq_lru(&key);
        seq
    }

    pub(crate) fn is_fetch_current(&self, host_id: &str, session_id: &str, seq: i64) -> bool {
        let key = telemetry_key(host_id, session_id);
        self.fetch_seq.get(&key).copied() == Some(seq)
    }

    pub(crate) fn get_cached(&mut self, host_id: &str, session_id: &str) -> Vec<CoreTurnTelemetry> {
        let key = telemetry_key(host_id, session_id);
        if let Some(list) = self.cache.get(&key).cloned() {
            self.touch_lru(&key);
            list
        } else {
            Vec::new()
        }
    }

    pub(crate) fn merge_fetched(
        &mut self,
        host_id: &str,
        session_id: &str,
        expected_seq: i64,
        fetched: Vec<CoreTurnTelemetry>,
    ) -> Option<Vec<CoreTurnTelemetry>> {
        let key = telemetry_key(host_id, session_id);
        if self.fetch_seq.get(&key).copied() != Some(expected_seq) {
            return None;
        }
        let existing = self.cache.get(&key).cloned().unwrap_or_default();
        let merged = core_merge_turn_telemetry_lists(fetched, existing);
        self.cache.insert(key.clone(), merged.clone());
        self.touch_lru(&key);
        Some(merged)
    }

    pub(crate) fn upsert_live(
        &mut self,
        host_id: &str,
        session_id: &str,
        record: CoreTurnTelemetry,
    ) -> Vec<CoreTurnTelemetry> {
        let key = telemetry_key(host_id, session_id);
        let existing = self.cache.get(&key).cloned().unwrap_or_default();
        let updated = core_upsert_live_turn_telemetry(existing, record);
        self.cache.insert(key.clone(), updated.clone());
        self.touch_lru(&key);
        updated
    }

    pub(crate) fn mark_pending_catch_up(&mut self, host_id: &str, session_id: &str) {
        let key = telemetry_key(host_id, session_id);
        if self.pending_catch_up.contains(&key) {
            return;
        }
        while self.pending_catch_up.len() >= MAX_CACHED_TELEMETRY_SESSIONS {
            if let Some(oldest) = self.pending_catch_up_order.pop_front() {
                self.pending_catch_up.remove(&oldest);
            } else {
                self.pending_catch_up.clear();
                break;
            }
        }
        self.pending_catch_up.insert(key.clone());
        self.pending_catch_up_order.push_back(key);
    }

    pub(crate) fn take_pending_catch_up(&mut self, host_id: &str, session_id: &str) -> bool {
        let key = telemetry_key(host_id, session_id);
        if self.pending_catch_up.remove(&key) {
            if let Some(pos) = self.pending_catch_up_order.iter().position(|k| k == &key) {
                self.pending_catch_up_order.remove(pos);
            }
            true
        } else {
            false
        }
    }
}
