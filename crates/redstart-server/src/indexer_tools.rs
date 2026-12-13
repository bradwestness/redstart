//! Live tool-call and plan-update indexing helpers for the sequential ACP indexer task.

use redstart_protocol::ToolCallUpdate;
use serde_json::Value;

use crate::db::ServerDb;
use crate::indexer::IndexerDeps;
use crate::indexer_state::{IndexerBuffer, broadcast_active_turns_changed};

pub(crate) async fn index_live_tool_call(
    db: &ServerDb,
    deps: IndexerDeps<'_>,
    buf: &mut IndexerBuffer,
    val: &Value,
    tc: &ToolCallUpdate,
    now_ms: i64,
) {
    let aid = buf.session_agent(&tc.session_id).map(str::to_owned);
    buf.telemetry.on_tool_update(
        &tc.session_id,
        aid.as_deref(),
        &tc.tool_call_id,
        &tc.status,
        now_ms,
    );
    buf.clear_user_echo_suppression(&tc.session_id);
    let update = val.get("params").and_then(|p| p.get("update"));
    let raw_obj = update
        .and_then(|u| u.get("rawInput").filter(|v| v.is_object()))
        .or_else(|| update.and_then(|u| u.get("rawOutput").filter(|v| v.is_object())));
    let raw_json = raw_obj.and_then(|v| serde_json::to_string(v).ok());
    let is_plan = raw_obj
        .and_then(Value::as_object)
        .is_some_and(crate::plan_store::is_plan_payload);
    let is_hidden_checklist = buf.is_hidden_checklist_tool(&tc.session_id, &tc.tool_call_id)
        || (is_plan && crate::tool_classify::is_checklist_tool_title(&tc.title));
    if is_hidden_checklist {
        buf.mark_hidden_checklist_tool(db, &tc.session_id, &tc.tool_call_id)
            .await;
    }
    buf.flush_session(db, &tc.session_id, !is_hidden_checklist)
        .await;
    if is_plan && let Some(ref raw_str) = raw_json {
        let _ = db.upsert_plan_event(&tc.session_id, raw_str).await;
    }
    if is_hidden_checklist {
        return;
    }
    let _ = db
        .upsert_tool_event(
            &tc.session_id,
            &tc.tool_call_id,
            Some(tc.title.as_str()),
            tc.kind.as_deref(),
            Some(tc.status.as_str()),
            tc.detail.as_deref(),
            raw_json.as_deref(),
        )
        .await;
    if let Some(runs) = deps.runs
        && !tc.title.trim().is_empty()
    {
        runs.on_step_progress(db, &tc.session_id, "tool_call", &tc.title)
            .await;
    }
    let name = update
        .and_then(|u| u.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if buf.observe_bg_tool(
        &tc.session_id,
        &tc.tool_call_id,
        name,
        &tc.title,
        &tc.status,
    ) {
        broadcast_active_turns_changed(deps.phone_action_tx, &tc.session_id);
        deps.notify_wake();
    }
}

pub(crate) async fn index_live_plan_update(
    db: &ServerDb,
    deps: IndexerDeps<'_>,
    buf: &mut IndexerBuffer,
    val: &Value,
) {
    if val.get("method").and_then(Value::as_str) == Some("session/update")
        && let Some(params) = val.get("params")
        && let Some(sid) = params.get("sessionId").and_then(Value::as_str)
        && let Some(update) = params.get("update")
        && update.get("sessionUpdate").and_then(Value::as_str) == Some("plan")
        && let Ok(raw_plan) = serde_json::to_string(update)
    {
        buf.clear_user_echo_suppression(sid);
        buf.flush_session(db, sid, false).await;
        let _ = db.upsert_plan_event(sid, &raw_plan).await;
        if let Some(runs) = deps.runs
            && let Some(step_label) = crate::tool_classify::extract_active_plan_step_label(update)
        {
            runs.on_step_progress(db, sid, "plan_update", &step_label)
                .await;
        }
    }
}
