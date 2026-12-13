use std::collections::HashMap;

use serde_json::Value;
use tokio::time::Instant;

use crate::agent_frame_security::{canonicalize_id_value, rpc_ids_equal};
use crate::agent_prompt_wait::now_unix_secs;
use crate::agent_session_actor::AgentSessionActor;

const MAX_TRACKED_SESSIONS: usize = 512;
const MAX_IDS_PER_SESSION: usize = 64;

/// Returns `true` when an ACP JSON-RPC request/response ID belongs to a host-scheduled prompt
/// (`sched-*`), whose completion emits a dedicated `PushEventKind::Schedule` alert rather than a
/// generic `TurnCompleted` push.
#[must_use]
pub(crate) fn is_scheduled_prompt_id(id: Option<&Value>) -> bool {
    id.and_then(Value::as_str)
        .is_some_and(|s| s.starts_with("sched-"))
}

#[derive(Debug, Clone)]
pub(crate) struct SuppressedTurnFinish {
    pub(crate) stop_reason: String,
    pub(crate) is_error: bool,
    pub(crate) suppress_push: bool,
    pub(crate) finish_meta: Option<crate::turn_telemetry::TurnFinishMeta>,
}

impl SuppressedTurnFinish {
    pub(crate) fn new(stop_reason: String, is_error: bool, suppress_push: bool) -> Self {
        Self {
            stop_reason,
            is_error,
            suppress_push,
            finish_meta: None,
        }
    }

    pub(crate) fn with_finish_meta(
        mut self,
        finish_meta: Option<crate::turn_telemetry::TurnFinishMeta>,
    ) -> Self {
        self.finish_meta = finish_meta;
        self
    }

    pub(crate) fn emit_index_events(
        self,
        indexer_tx: &crate::indexer_queue::IndexerSlot,
        session_id: String,
    ) {
        if let Some(meta) = self.finish_meta {
            crate::indexer_queue::emit_index(
                indexer_tx,
                crate::indexer::IndexEvent::TurnUsage {
                    session_id: session_id.clone(),
                    meta: Box::new(meta),
                },
            );
        }
        crate::indexer_queue::emit_index(
            indexer_tx,
            crate::indexer::IndexEvent::TurnFinished {
                session_id,
                stop_reason: self.stop_reason,
                is_error: self.is_error,
                suppress_push: self.suppress_push,
            },
        );
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ActiveTurnEntry {
    pub(crate) prompt_ids: Vec<Value>,
    pub(crate) steer_pending: u32,
    pub(crate) suppressed_finish: Option<SuppressedTurnFinish>,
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
        let id = canonicalize_id_value(&id).unwrap_or(id);
        if !self.prompt_ids.iter().any(|p| rpc_ids_equal(p, &id)) {
            if self.prompt_ids.len() >= MAX_IDS_PER_SESSION {
                self.prompt_ids.remove(0);
            }
            self.prompt_ids.push(id);
        }
    }

    pub(crate) fn touch(&mut self, label: &str) -> bool {
        let changed = self.label != label;
        if changed {
            label.clone_into(&mut self.label);
        }
        self.last_activity = Instant::now();
        changed
    }
}

#[derive(Debug, Default)]
pub(crate) struct CompletePromptOutcome {
    pub(crate) finished_sid: Option<String>,
    pub(crate) clear_sids: Vec<String>,
    pub(crate) notify_idle: bool,
}

#[derive(Default)]
pub(crate) struct ActiveTurnState {
    pub(crate) entries: HashMap<String, ActiveTurnEntry>,
    pub(crate) reset_gen: u64,
}

impl ActiveTurnState {
    pub(crate) fn complete_prompt(
        &mut self,
        resp_id: &Value,
        finish_info: Option<&SuppressedTurnFinish>,
    ) -> CompletePromptOutcome {
        let mut outcome = CompletePromptOutcome::default();
        self.entries.retain(|sid, entry| {
            if let Some(pos) = entry
                .prompt_ids
                .iter()
                .position(|p| rpc_ids_equal(p, resp_id))
            {
                entry.prompt_ids.remove(pos);
                if entry.prompt_ids.is_empty() {
                    outcome.notify_idle = true;
                    if finish_info.is_some() || entry.steer_pending == 0 {
                        outcome.clear_sids.push(sid.clone());
                    }
                    if entry.steer_pending == 0 {
                        outcome.finished_sid = Some(sid.clone());
                        return false;
                    }
                    if let Some(info) = finish_info {
                        entry.suppressed_finish = Some(info.clone());
                    }
                }
            }
            true
        });
        outcome
    }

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

    /// Inserts or updates `sid`; returns `(entry, inserted, snapshot_changed)`.
    pub(crate) fn upsert_entry(
        &mut self,
        sid: &str,
        label: &str,
    ) -> (&mut ActiveTurnEntry, bool, bool) {
        self.prune_if_full(sid);
        let inserted = !self.entries.contains_key(sid);
        let entry = self
            .entries
            .entry(sid.to_owned())
            .or_insert_with(|| ActiveTurnEntry::new(label));
        let label_changed = entry.touch(label);
        (entry, inserted, inserted || label_changed)
    }

    /// Removes `id` from `session_id`'s in-flight prompt list, evicting the entry when idle;
    /// returns `(became_empty, entry_removed)`.
    pub(crate) fn remove_prompt(&mut self, session_id: &str, id: &Value) -> (bool, bool) {
        let (empty, remove) = self
            .entries
            .get_mut(session_id)
            .map_or((false, false), |e| {
                e.prompt_ids.retain(|p| !rpc_ids_equal(p, id));
                let empty = e.prompt_ids.is_empty();
                (empty, empty && e.steer_pending == 0)
            });
        if remove {
            self.entries.remove(session_id);
        }
        (empty, remove)
    }

    pub(crate) fn drain_for_reset(&mut self) -> Vec<String> {
        self.reset_gen = self.reset_gen.wrapping_add(1);
        self.entries.drain().map(|(sid, _)| sid).collect()
    }
}

/// Lightweight non-owning handle to clear stale `suppressed_finish` outside `canonical.inner`.
pub(crate) struct SteerFinishHandle {
    sessions: AgentSessionActor,
    session_id: String,
    reset_gen: u64,
}

impl SteerFinishHandle {
    pub(crate) fn new(sessions: AgentSessionActor, session_id: String, reset_gen: u64) -> Self {
        Self {
            sessions,
            session_id,
            reset_gen,
        }
    }

    pub(crate) fn clear_suppressed_finish(self) {
        self.sessions
            .turns()
            .set_suppressed_finish(&self.session_id, self.reset_gen, None);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use crate::agent_session_actor::AgentSessionActor;
    use crate::agent_turn_coord::ActiveTurnTracker;
    use crate::indexer::{IndexEvent, IndexerHandle};

    #[test]
    fn scheduled_prompt_sets_suppress_push_across_dispatch_reservation() {
        let (tx, mut rx) = IndexerHandle::test_channel();
        let tracker = ActiveTurnTracker::with_deps(
            Arc::new(Mutex::new(Some(tx))),
            AgentSessionActor::default(),
        );

        let sched_guard = tracker
            .try_begin_dispatch_reservation("s-sched")
            .expect("reserve idle session");
        tracker.observe_stdin_line(
            r#"{"jsonrpc":"2.0","id":"sched-7-prompt","method":"session/prompt","params":{"sessionId":"s-sched","prompt":[]}}"#,
        );
        let (fin, _) = tracker.observe_stdout_line(
            r#"{"jsonrpc":"2.0","id":"sched-7-prompt","result":{"stopReason":"end_turn"}}"#,
        );
        assert!(fin.is_none());
        drop(sched_guard);
        assert!(matches!(
            rx.try_recv().expect("scheduled deferred TurnFinished"),
            IndexEvent::TurnFinished {
                session_id,
                stop_reason,
                is_error: false,
                suppress_push: true,
            } if session_id == "s-sched" && stop_reason == "end_turn"
        ));
    }

    #[test]
    fn prompt_response_emits_turn_usage_before_turn_finished_immediately_and_when_deferred() {
        let (tx, mut rx) = IndexerHandle::test_channel();
        let tracker = ActiveTurnTracker::with_deps(
            Arc::new(Mutex::new(Some(tx))),
            AgentSessionActor::default(),
        );

        // Immediate completion emits TurnUsage before TurnFinished.
        tracker.observe_stdin_line(
            r#"{"jsonrpc":"2.0","id":11,"method":"session/prompt","params":{"sessionId":"s-1","prompt":[]}}"#,
        );
        let (fin, _) = tracker.observe_stdout_line(
            r#"{"jsonrpc":"2.0","id":11,"result":{"stopReason":"end_turn","modelId":"claude-sonnet-4","usage":{"inputTokens":1500,"outputTokens":95,"cachedReadTokens":1200,"cost":{"amount":0.01,"currency":"USD"}}}}"#,
        );
        assert_eq!(fin.as_deref(), Some("s-1"));
        match rx.try_recv().expect("TurnUsage before TurnFinished") {
            IndexEvent::TurnUsage { session_id, meta } => {
                assert_eq!(session_id, "s-1");
                assert_eq!(meta.model_id.as_deref(), Some("claude-sonnet-4"));
                let usage = meta.usage.expect("exact usage");
                assert_eq!(usage.input_tokens, Some(1500));
                assert_eq!(usage.output_tokens, Some(95));
                assert_eq!(usage.cached_read_tokens, Some(1200));
            }
            other => panic!("expected TurnUsage, got {other:?}"),
        }
        assert!(matches!(
            rx.try_recv().expect("TurnFinished after TurnUsage"),
            IndexEvent::TurnFinished { session_id, stop_reason, .. }
                if session_id == "s-1" && stop_reason == "end_turn"
        ));

        // Deferred behind SteerTransitionGuard still emits TurnUsage before TurnFinished.
        let guard = tracker
            .try_begin_dispatch_reservation("s-2")
            .expect("reserve s-2");
        tracker.observe_stdin_line(
            r#"{"jsonrpc":"2.0","id":12,"method":"session/prompt","params":{"sessionId":"s-2","prompt":[]}}"#,
        );
        let (fin2, _) = tracker.observe_stdout_line(
            r#"{"jsonrpc":"2.0","id":12,"result":{"stopReason":"end_turn","modelId":"gpt-5","usage":{"inputTokens":800,"outputTokens":64}}}"#,
        );
        assert!(fin2.is_none());
        drop(guard);
        match rx.try_recv().expect("deferred TurnUsage") {
            IndexEvent::TurnUsage { session_id, meta } => {
                assert_eq!(session_id, "s-2");
                assert_eq!(meta.model_id.as_deref(), Some("gpt-5"));
                assert_eq!(meta.usage.and_then(|u| u.output_tokens), Some(64));
            }
            other => panic!("expected deferred TurnUsage, got {other:?}"),
        }
        assert!(matches!(
            rx.try_recv().expect("deferred TurnFinished"),
            IndexEvent::TurnFinished { session_id, .. } if session_id == "s-2"
        ));
    }
}
