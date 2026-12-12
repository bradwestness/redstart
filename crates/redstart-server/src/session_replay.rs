use std::collections::{HashMap, VecDeque};
use std::time::Duration;

use crate::db::truncate_utf8_bytes;
use crate::db_events::{MAX_BODY_BYTES, MAX_THOUGHT_BYTES, MAX_TOOL_FIELD_BYTES};
use crate::plan_store::{CanonicalPlanStep, extract_plan_steps};
#[cfg(test)]
pub(crate) use crate::session_load_coord::MAX_IN_FLIGHT_LOADS;
pub(crate) use crate::session_load_coord::{AgentLoadOutcome, SessionLoadCoordinator};
use crate::session_reconcile::{SnapshotItem, agent_item, user_item};
use crate::tool_classify::{ToolUiCard, classify_tool_card, is_checklist_tool_title};
use crate::user_attachments::{
    MAX_USER_ATTACHMENTS, UserChunkContent, extract_user_chunk_contents, infer_legacy_attachments,
};
use redstart_protocol::{
    ContextUsage, parse_context_usage, parse_session_text_delta, parse_session_thought_delta,
    parse_tool_call_update,
};
use serde_json::Value;
use tokio::sync::{broadcast, oneshot, watch};
use tracing::warn;

pub(crate) const MAX_REPLAY_ITEMS: usize = 2000;
const MAX_TITLE_BYTES: usize = 512;
const MAX_HIDDEN_REPLAY_TOOLS: usize = 256;

fn push_capped(dst: &mut String, delta: &str, max_bytes: usize) {
    if delta.is_empty() || dst.len() >= max_bytes {
        return;
    }
    let remaining = max_bytes - dst.len();
    dst.push_str(truncate_utf8_bytes(delta, remaining));
}

fn cap_string(s: String, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        s
    } else {
        truncate_utf8_bytes(&s, max_bytes).to_owned()
    }
}

/// Bounded accumulator for ACP `session/load` replay updates with O(1) tool call lookup.
#[derive(Default)]
pub(crate) struct ReplayAccumulator {
    items: VecDeque<SnapshotItem>,
    dropped_front: usize,
    tool_indices: HashMap<String, usize>,
    hidden_tool_ids: VecDeque<String>,
    pub(crate) plan: Vec<CanonicalPlanStep>,
    pub(crate) config_options: Vec<Value>,
    usage_state: Option<ContextUsage>,
    pub(crate) usage: Option<Value>,
    next_id: usize,
}

impl ReplayAccumulator {
    pub(crate) fn discard_partial_replay(&mut self) {
        self.items.clear();
        self.dropped_front = 0;
        self.tool_indices.clear();
        self.hidden_tool_ids.clear();
        self.plan.clear();
    }

    fn mark_hidden_tool(&mut self, tcid: &str) {
        if !tcid.is_empty() && !self.hidden_tool_ids.iter().any(|id| id == tcid) {
            if self.hidden_tool_ids.len() >= MAX_HIDDEN_REPLAY_TOOLS {
                self.hidden_tool_ids.pop_front();
            }
            self.hidden_tool_ids.push_back(tcid.to_owned());
        }
    }

    pub(crate) fn into_items(self) -> Vec<SnapshotItem> {
        self.items
            .into_iter()
            .map(|mut item| {
                if item.kind == "user" && item.attachments.is_empty() {
                    item.attachments = infer_legacy_attachments(&item.body);
                }
                item
            })
            .collect()
    }

    fn push_item(&mut self, item: SnapshotItem) -> usize {
        if self.items.len() >= MAX_REPLAY_ITEMS
            && let Some(evicted) = self.items.pop_front()
        {
            let evicted_abs = self.dropped_front;
            self.dropped_front += 1;
            if evicted.kind == "tool"
                && let Some(tcid) = evicted.tool_call_id
                && self.tool_indices.get(&tcid).copied() == Some(evicted_abs)
            {
                self.tool_indices.remove(&tcid);
            }
        }
        let abs_idx = self.dropped_front + self.items.len();
        self.items.push_back(item);
        abs_idx
    }

    fn find_tool_mut(&mut self, tcid: &str) -> Option<&mut SnapshotItem> {
        let abs_idx = *self.tool_indices.get(tcid)?;
        let rel_idx = abs_idx.checked_sub(self.dropped_front)?;
        self.items.get_mut(rel_idx)
    }

    pub(crate) fn observe_update(&mut self, target_session_id: &str, val: &Value) {
        if val.get("method").and_then(Value::as_str) != Some("session/update") {
            return;
        }
        let Some(params) = val.get("params") else {
            return;
        };
        if params.get("sessionId").and_then(Value::as_str) != Some(target_session_id) {
            return;
        }
        let Some(update) = params.get("update") else {
            return;
        };
        match update
            .get("sessionUpdate")
            .and_then(Value::as_str)
            .unwrap_or("")
        {
            "user_message_chunk" => {
                let chunks = extract_user_chunk_contents(update);
                if chunks.is_empty() {
                    return;
                }
                if self.items.back().is_none_or(|i| i.kind != "user") {
                    self.plan.clear();
                }
                for chunk in chunks {
                    match chunk {
                        UserChunkContent::Text(text) => {
                            if let Some(last) = self.items.back_mut().filter(|i| i.kind == "user") {
                                push_capped(&mut last.body, &text, MAX_BODY_BYTES);
                            } else {
                                let id = self.alloc_id("rep-u");
                                self.push_item(user_item(id, cap_string(text, MAX_BODY_BYTES)));
                            }
                        }
                        UserChunkContent::Attachment(att) => {
                            if let Some(last) = self.items.back_mut().filter(|i| i.kind == "user") {
                                if last.attachments.len() < MAX_USER_ATTACHMENTS {
                                    last.attachments.push(att);
                                }
                            } else {
                                let id = self.alloc_id("rep-u");
                                let mut item = user_item(id, String::new());
                                item.attachments.push(att);
                                self.push_item(item);
                            }
                        }
                    }
                }
            }
            "agent_thought_chunk" => {
                if let Some((_, thought)) = parse_session_thought_delta(val)
                    && !thought.is_empty()
                {
                    if let Some(last) = self.items.back_mut().filter(|i| i.kind == "agent") {
                        push_capped(&mut last.thought, &thought, MAX_THOUGHT_BYTES);
                    } else {
                        let id = self.alloc_id("rep-a");
                        self.push_item(agent_item(
                            id,
                            cap_string(thought, MAX_THOUGHT_BYTES),
                            String::new(),
                        ));
                    }
                }
            }
            "agent_message_chunk" => self.observe_agent_message_chunk(val, update),
            "plan" => {
                let steps = extract_plan_steps(update);
                if !steps.is_empty() {
                    self.plan = steps;
                }
            }
            "config_option_update" => {
                if let Some(opts) = update.get("configOptions").and_then(Value::as_array) {
                    self.config_options.clone_from(opts);
                }
            }
            "usage_update" => self.merge_usage(val, Some(update), update.get("_meta")),
            "tool_call" | "tool_call_update" => self.observe_tool_update(val, update),
            _ => {}
        }
    }

    fn observe_agent_message_chunk(&mut self, val: &Value, update: &Value) {
        if let Some(meta) = update.get("_meta")
            && (meta.get("usage").is_some() || parse_context_usage(val).is_some())
        {
            self.merge_usage(val, meta.get("usage"), Some(meta));
        }
        if let Some((_, text)) = parse_session_text_delta(val)
            && !text.is_empty()
        {
            if let Some(last) = self.items.back_mut().filter(|i| i.kind == "agent") {
                push_capped(&mut last.body, &text, MAX_BODY_BYTES);
            } else {
                let id = self.alloc_id("rep-a");
                self.push_item(agent_item(
                    id,
                    String::new(),
                    cap_string(text, MAX_BODY_BYTES),
                ));
            }
        }
    }

    fn observe_tool_update(&mut self, val: &Value, update: &Value) {
        let Some(tc) = parse_tool_call_update(val) else {
            return;
        };
        let raw_obj = update
            .get("rawInput")
            .filter(|v| v.is_object())
            .or_else(|| update.get("rawOutput").filter(|v| v.is_object()));
        let raw_json = raw_obj
            .and_then(|v| serde_json::to_string(v).ok())
            .map(|s| cap_string(s, MAX_TOOL_FIELD_BYTES));
        let detail = tc.detail.map(|d| cap_string(d, MAX_TOOL_FIELD_BYTES));
        let title = cap_string(tc.title, MAX_TITLE_BYTES);
        let ui_card = update
            .get("_meta")
            .and_then(|m| m.get("redstart"))
            .and_then(|r| r.get("toolCard"))
            .and_then(|c| serde_json::from_value::<ToolUiCard>(c.clone()).ok())
            .or_else(|| classify_tool_card(&title, raw_obj, detail.as_deref()));
        if let Some(ref card) = ui_card
            && card.card_type == "checklist"
            && !card.steps.is_empty()
        {
            self.plan.clone_from(&card.steps);
            if card.hide_from_timeline {
                self.mark_hidden_tool(&tc.tool_call_id);
                return;
            }
        } else if let Some(raw) = raw_obj {
            let steps = extract_plan_steps(raw);
            if !steps.is_empty() {
                self.plan = steps;
                if is_checklist_tool_title(&title) {
                    self.mark_hidden_tool(&tc.tool_call_id);
                    return;
                }
            }
        }
        if self.hidden_tool_ids.iter().any(|id| id == &tc.tool_call_id) {
            return;
        }
        if let Some(existing) = self.find_tool_mut(&tc.tool_call_id) {
            if !title.is_empty() && title != "Tool call" {
                existing.title = Some(title);
            }
            if tc.kind.is_some() {
                existing.tool_kind = tc.kind;
            }
            if !tc.status.is_empty() {
                existing.status = Some(tc.status);
            }
            if detail.as_deref().is_some_and(|d| !d.is_empty()) {
                existing.detail = detail;
            }
            if raw_json.is_some() {
                existing.raw_json = raw_json;
            }
            if ui_card.is_some() {
                existing.ui_card = ui_card;
            }
        } else {
            let tcid = tc.tool_call_id;
            let abs_idx = self.push_item(SnapshotItem {
                id: format!("t-{tcid}"),
                kind: "tool".to_owned(),
                thought: String::new(),
                body: String::new(),
                tool_call_id: Some(tcid.clone()),
                title: Some(title),
                tool_kind: tc.kind,
                status: Some(tc.status),
                detail,
                raw_json,
                ui_card,
                attachments: Vec::new(),
            });
            self.tool_indices.insert(tcid, abs_idx);
        }
    }

    fn merge_usage(&mut self, frame: &Value, raw_usage: Option<&Value>, meta: Option<&Value>) {
        crate::session_load_coord::merge_replay_usage(
            &mut self.usage_state,
            &mut self.usage,
            frame,
            raw_usage,
            meta,
        );
    }

    fn alloc_id(&mut self, prefix: &str) -> String {
        self.next_id += 1;
        format!("{prefix}-{}", self.next_id)
    }
}

/// Collects `session/update` replay frames while awaiting lossless oneshot completion on `rpc_rx`.
/// If the broadcast channel lags, discards partial replay items so the caller falls back to SQLite
/// with `loaded_from_agent = false` rather than returning a gapped transcript or stalling 20s.
#[allow(clippy::too_many_arguments, clippy::cognitive_complexity)]
pub(crate) async fn collect_session_load_replay(
    rx: &mut broadcast::Receiver<crate::agent::OutboundFrame>,
    rpc_rx: &mut oneshot::Receiver<Value>,
    gen_rx: &mut watch::Receiver<u64>,
    acc: &mut ReplayAccumulator,
    session_id: &str,
    req_id: &str,
    start_gen: u64,
    timeout: Duration,
) -> (bool, Vec<Value>) {
    let deadline = tokio::time::Instant::now() + timeout;
    let mut lagged = false;
    let mut rpc_val: Option<Value> = None;

    loop {
        if *gen_rx.borrow() != start_gen {
            warn!(
                session_id,
                req_id, "Agent child restarted during session/load replay"
            );
            break;
        }
        if tokio::time::Instant::now() >= deadline {
            warn!(
                session_id,
                req_id, "Timed out collecting session/load replay"
            );
            break;
        }
        if lagged {
            rpc_val = await_lagged_rpc_reply(rpc_rx, gen_rx, start_gen, deadline).await;
            break;
        }
        tokio::select! {
            res = rx.recv() => match res {
                Ok(frame) => {
                    if let Some(val) = observe_replay_frame(&frame.line, acc, session_id, req_id) {
                        rpc_val = Some(val);
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                    warn!(session_id, req_id, skipped, "Broadcast lagged during session/load replay; discarding partial replay");
                    lagged = true;
                    acc.discard_partial_replay();
                }
                Err(broadcast::error::RecvError::Closed) => {
                    warn!(session_id, req_id, "Agent stdout stream closed during session/load replay");
                    break;
                }
            },
            res = &mut *rpc_rx => {
                if let Ok(val) = res {
                    rpc_val = Some(val);
                    drain_buffered_replay(rx, acc, session_id, req_id, &mut lagged);
                }
                break;
            }
            changed = gen_rx.changed() => {
                if changed.is_err() || *gen_rx.borrow() != start_gen {
                    break;
                }
            }
            () = tokio::time::sleep_until(deadline) => {
                warn!(session_id, req_id, "Timed out awaiting session/load replay response");
                break;
            }
        }
    }

    let (rpc_ok, result_config_opts) = finalize_load_reply(rpc_val.as_ref(), session_id, req_id);
    let loaded_ok = !lagged && rpc_ok;
    if !loaded_ok {
        acc.discard_partial_replay();
    }
    (loaded_ok, result_config_opts)
}

async fn await_lagged_rpc_reply(
    rpc_rx: &mut oneshot::Receiver<Value>,
    gen_rx: &mut watch::Receiver<u64>,
    start_gen: u64,
    deadline: tokio::time::Instant,
) -> Option<Value> {
    loop {
        tokio::select! {
            res = &mut *rpc_rx => return res.ok(),
            changed = gen_rx.changed() => {
                if changed.is_err() || *gen_rx.borrow() != start_gen {
                    return None;
                }
            }
            () = tokio::time::sleep_until(deadline) => return None,
        }
    }
}

fn finalize_load_reply(
    rpc_val: Option<&Value>,
    session_id: &str,
    req_id: &str,
) -> (bool, Vec<Value>) {
    let mut result_config_opts = Vec::new();
    let rpc_ok = rpc_val.is_some_and(|val| {
        let ok = val.get("error").is_none_or(Value::is_null);
        if !ok {
            warn!(session_id, req_id, error = %val["error"], "Agent returned JSON-RPC error for session/load");
        } else if let Some(opts) = val
            .get("result")
            .and_then(|r| r.get("configOptions"))
            .and_then(Value::as_array)
        {
            result_config_opts.clone_from(opts);
        }
        ok
    });
    (rpc_ok, result_config_opts)
}

fn observe_replay_frame(
    line: &str,
    acc: &mut ReplayAccumulator,
    session_id: &str,
    req_id: &str,
) -> Option<Value> {
    let val = serde_json::from_str::<Value>(line).ok()?;
    if val.get("method").and_then(Value::as_str) == Some("session/update") {
        acc.observe_update(session_id, &val);
        None
    } else if val.get("method").is_none() && val.get("id").and_then(Value::as_str) == Some(req_id) {
        Some(val)
    } else {
        None
    }
}

fn drain_buffered_replay(
    rx: &mut broadcast::Receiver<crate::agent::OutboundFrame>,
    acc: &mut ReplayAccumulator,
    session_id: &str,
    req_id: &str,
    lagged: &mut bool,
) {
    loop {
        match rx.try_recv() {
            Ok(frame) => {
                if observe_replay_frame(&frame.line, acc, session_id, req_id).is_some() {
                    break;
                }
            }
            Err(broadcast::error::TryRecvError::Lagged(skipped)) => {
                warn!(
                    session_id,
                    req_id, skipped, "Broadcast lagged while draining session/load replay tail"
                );
                *lagged = true;
                acc.discard_partial_replay();
                break;
            }
            Err(broadcast::error::TryRecvError::Empty | broadcast::error::TryRecvError::Closed) => {
                break;
            }
        }
    }
}

#[cfg(test)]
#[path = "session_replay_tests.rs"]
mod tests;
