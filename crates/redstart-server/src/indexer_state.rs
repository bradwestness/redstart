use std::collections::{HashMap, VecDeque};

use serde_json::{Value, json};
use tokio::sync::broadcast;

use crate::db::{ServerDb, truncate_utf8_bytes};
use crate::db_events::{MAX_BODY_BYTES, MAX_FTS_BODY_BYTES, MAX_THOUGHT_BYTES};
use crate::user_attachments::{MAX_USER_ATTACHMENTS, UserAttachment, encode_user_raw_json};

const MAX_BUFFERED_SESSIONS: usize = 512;
const MAX_HIDDEN_TOOLS_PER_SESSION: usize = 64;
const MAX_BG_TOOLS_PER_SESSION: usize = 32;
const FLUSH_THRESHOLD_BYTES: usize = 16 * 1024;
const MIN_FTS_TEXT_BYTES: usize = 2;

pub(crate) fn broadcast_active_turns_changed(
    phone_action_tx: &broadcast::Sender<String>,
    session_id: &str,
) {
    if !session_id.trim().is_empty() {
        let frame = json!({
            "jsonrpc": "2.0",
            "method": "redstart/phone_action",
            "params": { "action": "active_turns_changed", "sessionId": session_id }
        });
        let _ = phone_action_tx.send(frame.to_string());
    }
}

pub(crate) fn broadcast_attention_changed(
    phone_action_tx: &broadcast::Sender<String>,
    agent_id: Option<&str>,
    session_id: Option<&str>,
) {
    let mut params = serde_json::Map::new();
    params.insert("action".to_owned(), json!("attention_changed"));
    if let Some(aid) = agent_id.map(str::trim).filter(|s| !s.is_empty()) {
        params.insert("agentId".to_owned(), json!(aid));
    }
    if let Some(sid) = session_id.map(str::trim).filter(|s| !s.is_empty()) {
        params.insert("sessionId".to_owned(), json!(sid));
    }
    let frame = json!({
        "jsonrpc": "2.0",
        "method": "redstart/phone_action",
        "params": Value::Object(params),
    });
    let _ = phone_action_tx.send(frame.to_string());
}

pub(crate) fn broadcast_turn_finished(
    phone_action_tx: &broadcast::Sender<String>,
    session_id: &str,
    stop_reason: &str,
    agent_id: Option<&str>,
) {
    if !session_id.trim().is_empty() {
        let mut params = serde_json::Map::new();
        params.insert("action".to_owned(), json!("turn_finished"));
        params.insert("sessionId".to_owned(), json!(session_id));
        params.insert("stopReason".to_owned(), json!(stop_reason));
        if let Some(aid) = agent_id.map(str::trim).filter(|s| !s.is_empty()) {
            params.insert("agentId".to_owned(), json!(aid));
        }
        let frame = json!({
            "jsonrpc": "2.0",
            "method": "redstart/phone_action",
            "params": Value::Object(params),
        });
        let _ = phone_action_tx.send(frame.to_string());
    }
}

/// Fast pre-filter run on `stdout_task` so high-volume `is_loading` replay bursts and
/// non-indexable RPC replies are never cloned or enqueued into the background indexer.
#[must_use]
pub(crate) fn should_index_outbound(line: &str, has_finished_sid: bool, is_loading: bool) -> bool {
    has_finished_sid
        || crate::agent_frame_security::frame_has_json_escapes(line)
        || (line.contains("\"session/update\"")
            && (!is_loading || line.contains("\"session_info_update\"")))
}

#[derive(Default)]
struct SessionBuffer {
    pending_agent_thought: String,
    pending_agent_body: String,
    pending_fts_agent_body: String,
    pending_user_body: String,
    pending_fts_user_body: String,
    pending_user_attachments: Vec<UserAttachment>,
    hidden_tool_ids: VecDeque<String>,
    user_row_started: bool,
    suppress_user_echo: bool,
    agent_id: Option<String>,
    last_touch: u64,
}

impl SessionBuffer {
    fn has_dirty_deltas(&self) -> bool {
        !self.pending_agent_thought.is_empty()
            || !self.pending_agent_body.is_empty()
            || !self.pending_user_body.is_empty()
            || !self.pending_user_attachments.is_empty()
    }

    fn is_idle(&self) -> bool {
        !self.has_dirty_deltas()
            && self.pending_fts_agent_body.is_empty()
            && self.pending_fts_user_body.is_empty()
            && self.hidden_tool_ids.is_empty()
            && !self.user_row_started
            && !self.suppress_user_echo
    }
}

fn push_capped(dst: &mut String, delta: &str, max_bytes: usize) {
    if delta.is_empty() || dst.len() >= max_bytes {
        return;
    }
    let remaining = max_bytes - dst.len();
    dst.push_str(truncate_utf8_bytes(delta, remaining));
}

/// Coalesces high-frequency streaming deltas in memory per session so SQLite writes happen on
/// debounce ticks or structural boundaries rather than per token, and indexes each completed
/// message once into `session_turns_fts`.
#[derive(Default)]
pub(crate) struct IndexerBuffer {
    sessions: HashMap<String, SessionBuffer>,
    open_bg_tools: HashMap<String, VecDeque<String>>,
    pub(crate) telemetry: crate::turn_telemetry::TurnTelemetryTracker,
    touch_seq: u64,
}

impl IndexerBuffer {
    pub(crate) fn has_dirty_deltas(&self) -> bool {
        self.sessions.values().any(SessionBuffer::has_dirty_deltas)
    }

    async fn touch_or_evict(&mut self, db: &ServerDb, sid: &str) -> &mut SessionBuffer {
        self.touch_seq = self.touch_seq.wrapping_add(1);
        let seq = self.touch_seq;
        if !self.sessions.contains_key(sid)
            && self.sessions.len() >= MAX_BUFFERED_SESSIONS
            && let Some(oldest_sid) = self
                .sessions
                .iter()
                .min_by_key(|(_, b)| b.last_touch)
                .map(|(k, _)| k.clone())
        {
            self.flush_session(db, &oldest_sid, true).await;
            self.sessions.remove(&oldest_sid);
        }
        let entry = self.sessions.entry(sid.to_owned()).or_default();
        entry.last_touch = seq;
        entry
    }

    pub(crate) async fn mark_inbound_user_prompt(&mut self, db: &ServerDb, sid: &str) {
        let prev_agent = self.sessions.get(sid).and_then(|e| e.agent_id.clone());
        self.flush_session(db, sid, true).await;
        let entry = self.touch_or_evict(db, sid).await;
        if entry.agent_id.is_none() {
            entry.agent_id = prev_agent;
        }
        entry.hidden_tool_ids.clear();
        entry.suppress_user_echo = true;
        let aid = entry.agent_id.clone();
        self.telemetry.on_prompt_started(
            sid,
            aid.as_deref(),
            crate::db_attention::now_epoch_millis(),
        );
    }

    pub(crate) fn is_hidden_checklist_tool(&self, sid: &str, tool_call_id: &str) -> bool {
        !tool_call_id.is_empty()
            && self
                .sessions
                .get(sid)
                .is_some_and(|e| e.hidden_tool_ids.iter().any(|id| id == tool_call_id))
    }

    pub(crate) async fn mark_hidden_checklist_tool(
        &mut self,
        db: &ServerDb,
        sid: &str,
        tool_call_id: &str,
    ) {
        if tool_call_id.is_empty() {
            return;
        }
        let entry = self.touch_or_evict(db, sid).await;
        if !entry.hidden_tool_ids.iter().any(|id| id == tool_call_id) {
            if entry.hidden_tool_ids.len() >= MAX_HIDDEN_TOOLS_PER_SESSION {
                entry.hidden_tool_ids.pop_front();
            }
            entry.hidden_tool_ids.push_back(tool_call_id.to_owned());
        }
    }

    pub(crate) fn clear_user_echo_suppression(&mut self, sid: &str) {
        if let Some(entry) = self.sessions.get_mut(sid) {
            entry.suppress_user_echo = false;
        }
    }

    pub(crate) async fn set_session_agent(&mut self, db: &ServerDb, sid: &str, agent_id: &str) {
        if agent_id.trim().is_empty() {
            return;
        }
        let entry = self.touch_or_evict(db, sid).await;
        entry.agent_id = Some(agent_id.to_owned());
    }

    #[must_use]
    pub(crate) fn session_agent(&self, sid: &str) -> Option<&str> {
        self.sessions.get(sid).and_then(|e| e.agent_id.as_deref())
    }

    pub(crate) async fn push_user_chunk(&mut self, db: &ServerDb, sid: &str, text: &str) {
        if text.is_empty()
            || self
                .sessions
                .get(sid)
                .is_some_and(|entry| entry.suppress_user_echo)
        {
            return;
        }
        self.flush_agent_segment(db, sid, true).await;
        let should_clear_plan = self.sessions.get(sid).is_none_or(|entry| {
            !entry.user_row_started
                && entry.pending_user_body.is_empty()
                && entry.pending_user_attachments.is_empty()
        });
        if should_clear_plan {
            let _ = db.clear_plan_event(sid).await;
        }
        let need_flush = {
            let entry = self.touch_or_evict(db, sid).await;
            push_capped(&mut entry.pending_user_body, text, MAX_BODY_BYTES);
            push_capped(&mut entry.pending_fts_user_body, text, MAX_FTS_BODY_BYTES);
            entry.pending_user_body.len() >= FLUSH_THRESHOLD_BYTES
        };
        if need_flush {
            self.flush_user_segment(db, sid, false).await;
        }
    }

    pub(crate) async fn push_user_attachment(
        &mut self,
        db: &ServerDb,
        sid: &str,
        attachment: UserAttachment,
    ) {
        if self
            .sessions
            .get(sid)
            .is_some_and(|entry| entry.suppress_user_echo)
        {
            return;
        }
        self.flush_agent_segment(db, sid, true).await;
        let should_clear_plan = self.sessions.get(sid).is_none_or(|entry| {
            !entry.user_row_started
                && entry.pending_user_body.is_empty()
                && entry.pending_user_attachments.is_empty()
        });
        if should_clear_plan {
            let _ = db.clear_plan_event(sid).await;
        }
        let entry = self.touch_or_evict(db, sid).await;
        if entry.pending_user_attachments.len() < MAX_USER_ATTACHMENTS {
            entry.pending_user_attachments.push(attachment);
        }
    }

    pub(crate) async fn push_agent_thought(&mut self, db: &ServerDb, sid: &str, thought: &str) {
        if thought.is_empty() {
            return;
        }
        let aid = self.session_agent(sid).map(str::to_owned);
        self.telemetry.on_thought_chunk(
            sid,
            aid.as_deref(),
            thought,
            crate::db_attention::now_epoch_millis(),
        );
        self.clear_user_echo_suppression(sid);
        self.flush_user_segment(db, sid, true).await;
        let need_flush = {
            let entry = self.touch_or_evict(db, sid).await;
            push_capped(&mut entry.pending_agent_thought, thought, MAX_THOUGHT_BYTES);
            entry.pending_agent_thought.len() + entry.pending_agent_body.len()
                >= FLUSH_THRESHOLD_BYTES
        };
        if need_flush {
            self.flush_agent_segment(db, sid, false).await;
        }
    }

    pub(crate) async fn push_agent_text(&mut self, db: &ServerDb, sid: &str, text: &str) {
        if text.is_empty() {
            return;
        }
        let aid = self.session_agent(sid).map(str::to_owned);
        self.telemetry.on_text_chunk(
            sid,
            aid.as_deref(),
            text,
            crate::db_attention::now_epoch_millis(),
        );
        self.clear_user_echo_suppression(sid);
        self.flush_user_segment(db, sid, true).await;
        let need_flush = {
            let entry = self.touch_or_evict(db, sid).await;
            push_capped(&mut entry.pending_agent_body, text, MAX_BODY_BYTES);
            push_capped(&mut entry.pending_fts_agent_body, text, MAX_FTS_BODY_BYTES);
            entry.pending_agent_thought.len() + entry.pending_agent_body.len()
                >= FLUSH_THRESHOLD_BYTES
        };
        if need_flush {
            self.flush_agent_segment(db, sid, false).await;
        }
    }

    async fn flush_user_segment(&mut self, db: &ServerDb, sid: &str, commit_fts: bool) {
        let Some(entry) = self.sessions.get_mut(sid) else {
            return;
        };
        let body_delta = std::mem::take(&mut entry.pending_user_body);
        let attachments = std::mem::take(&mut entry.pending_user_attachments);
        let raw_json = encode_user_raw_json(&attachments);
        let started = entry.user_row_started;
        let fts_body = if commit_fts {
            entry.user_row_started = false;
            std::mem::take(&mut entry.pending_fts_user_body)
        } else {
            if !body_delta.is_empty() || raw_json.is_some() {
                entry.user_row_started = true;
            }
            String::new()
        };
        if !body_delta.is_empty() || raw_json.is_some() {
            if started {
                let _ = db
                    .append_session_message_with_raw(
                        sid,
                        "user",
                        "",
                        &body_delta,
                        raw_json.as_deref(),
                        false,
                    )
                    .await;
            } else {
                let _ = db
                    .insert_session_message_with_raw(
                        sid,
                        "user",
                        "",
                        &body_delta,
                        raw_json.as_deref(),
                    )
                    .await;
            }
        }
        if commit_fts && fts_body.trim().len() >= MIN_FTS_TEXT_BYTES {
            let _ = db.index_turn(sid, "You", &fts_body).await;
        }
    }

    async fn flush_agent_segment(&mut self, db: &ServerDb, sid: &str, commit_fts: bool) {
        let Some(entry) = self.sessions.get_mut(sid) else {
            return;
        };
        let thought_delta = std::mem::take(&mut entry.pending_agent_thought);
        let body_delta = std::mem::take(&mut entry.pending_agent_body);
        let fts_body = if commit_fts {
            std::mem::take(&mut entry.pending_fts_agent_body)
        } else {
            String::new()
        };
        if !thought_delta.is_empty() || !body_delta.is_empty() {
            let _ = db
                .append_session_message(sid, "agent", &thought_delta, &body_delta, false)
                .await;
        }
        if commit_fts && fts_body.trim().len() >= MIN_FTS_TEXT_BYTES {
            let _ = db.index_turn(sid, "Agent", &fts_body).await;
        }
    }

    pub(crate) async fn flush_session(&mut self, db: &ServerDb, sid: &str, commit_fts: bool) {
        self.flush_user_segment(db, sid, commit_fts).await;
        self.flush_agent_segment(db, sid, commit_fts).await;
        if commit_fts && self.sessions.get(sid).is_some_and(SessionBuffer::is_idle) {
            self.sessions.remove(sid);
        }
    }

    pub(crate) async fn flush_all_deltas(&mut self, db: &ServerDb) {
        let dirty_sids: Vec<String> = self
            .sessions
            .iter()
            .filter(|(_, b)| b.has_dirty_deltas())
            .map(|(sid, _)| sid.clone())
            .collect();
        for sid in dirty_sids {
            self.flush_session(db, &sid, false).await;
        }
    }

    pub(crate) async fn finish_session(&mut self, db: &ServerDb, sid: &str) {
        self.clear_user_echo_suppression(sid);
        self.flush_session(db, sid, true).await;
        self.sessions.remove(sid);
    }

    pub(crate) fn clear_open_bg_tools(&mut self, sid: &str) -> bool {
        self.open_bg_tools.remove(sid).is_some()
    }

    pub(crate) fn clear_bg_tools(&mut self, sid: &str) {
        self.open_bg_tools.remove(sid);
        self.telemetry.clear_session(sid);
    }

    /// Tracks open background-capable tools (`run_workflow`, `invoke_subagent`, `schedule`)
    /// across foreground turn boundaries so partial terminal `tool_call_update` frames that omit
    /// `name`/`title` still trigger `active_turns_changed`.
    pub(crate) fn observe_bg_tool(
        &mut self,
        sid: &str,
        tool_call_id: &str,
        tool_name: &str,
        title: &str,
        status: &str,
    ) -> bool {
        let is_terminal = matches!(
            status.trim().to_ascii_lowercase().as_str(),
            "completed" | "failed" | "error" | "cancelled" | "canceled"
        );
        let is_bg_named = crate::agent_prompt_wait::bg_tool_label(tool_name, title).is_some();
        if is_terminal {
            let mut was_tracked = false;
            if !tool_call_id.is_empty()
                && let Some(ids) = self.open_bg_tools.get_mut(sid)
            {
                if let Some(pos) = ids.iter().position(|id| id == tool_call_id) {
                    ids.remove(pos);
                    was_tracked = true;
                }
                if ids.is_empty() {
                    self.open_bg_tools.remove(sid);
                }
            }
            return was_tracked || is_bg_named;
        }
        if !is_bg_named {
            return false;
        }
        if !tool_call_id.is_empty() {
            if !self.open_bg_tools.contains_key(sid)
                && self.open_bg_tools.len() >= crate::agent_prompt_wait::MAX_BG_TOOL_SESSIONS
                && let Some(evict_sid) = self.open_bg_tools.keys().next().cloned()
            {
                self.open_bg_tools.remove(&evict_sid);
            }
            let ids = self.open_bg_tools.entry(sid.to_owned()).or_default();
            if !ids.iter().any(|id| id == tool_call_id) {
                if ids.len() >= MAX_BG_TOOLS_PER_SESSION {
                    ids.pop_front();
                }
                ids.push_back(tool_call_id.to_owned());
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn observe_bg_tool_broadcasts_partial_terminal_update_after_turn_finish() {
        let mut buf = IndexerBuffer::default();
        assert!(buf.observe_bg_tool("s-1", "tc-wf", "run_workflow", "", "in_progress"));
        // Partial completion omitting name/title must still signal active_turns_changed.
        assert!(buf.observe_bg_tool("s-1", "tc-wf", "", "", "completed"));
        // Duplicate terminal update after removal should not re-trigger.
        assert!(!buf.observe_bg_tool("s-1", "tc-wf", "", "", "completed"));
        // Unrelated non-background tool completion should not trigger.
        assert!(!buf.observe_bg_tool("s-1", "tc-other", "", "", "completed"));
    }
}
