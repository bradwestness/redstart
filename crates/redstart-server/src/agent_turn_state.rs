use std::collections::HashMap;

use serde_json::Value;
use tokio::time::Instant;

use crate::agent_prompt_wait::now_unix_secs;

const MAX_TRACKED_SESSIONS: usize = 512;
const MAX_IDS_PER_SESSION: usize = 64;

#[derive(Debug, Clone)]
pub(crate) struct ActiveTurnEntry {
    pub(crate) prompt_ids: Vec<Value>,
    pub(crate) steer_pending: u32,
    pub(crate) suppressed_finish: Option<(String, bool)>,
    pub(crate) label: String,
    pub(crate) started_at: u64,
    pub(crate) last_activity: Instant,
}

impl ActiveTurnEntry {
    pub(crate) fn new(label: &str) -> Self {
        Self {
            prompt_ids: Vec::new(),
            steer_pending: 0,
            suppressed_finish: None,
            label: label.to_owned(),
            started_at: now_unix_secs(),
            last_activity: Instant::now(),
        }
    }

    pub(crate) fn push_id(&mut self, id: Value) {
        if !self.prompt_ids.contains(&id) {
            if self.prompt_ids.len() >= MAX_IDS_PER_SESSION {
                self.prompt_ids.remove(0);
            }
            self.prompt_ids.push(id);
        }
    }

    pub(crate) fn touch(&mut self, label: &str) {
        label.clone_into(&mut self.label);
        self.last_activity = Instant::now();
    }
}

#[derive(Default)]
pub(crate) struct ActiveTurnState {
    pub(crate) entries: HashMap<String, ActiveTurnEntry>,
    pub(crate) reset_gen: u64,
}

impl ActiveTurnState {
    fn prune_if_full(&mut self, keep_sid: &str) {
        if self.entries.len() < MAX_TRACKED_SESSIONS || self.entries.contains_key(keep_sid) {
            return;
        }
        if let Some(oldest) = self
            .entries
            .iter()
            .filter(|(sid, e)| sid.as_str() != keep_sid && e.steer_pending == 0)
            .min_by_key(|(_, e)| e.started_at)
            .map(|(sid, _)| sid.clone())
        {
            self.entries.remove(&oldest);
        }
    }

    pub(crate) fn upsert_entry(&mut self, sid: &str, label: &str) -> &mut ActiveTurnEntry {
        self.prune_if_full(sid);
        let entry = self
            .entries
            .entry(sid.to_owned())
            .or_insert_with(|| ActiveTurnEntry::new(label));
        entry.touch(label);
        entry
    }
}
