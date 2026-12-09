//! Surfacing pending durable awakeables (`durable_waits`) inside the Needs Attention Inbox.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::attention::{AttentionItem, resolve_session_title};
use crate::db_attention::{SessionAttentionContext, sanitize_attention_preview};
use crate::run_waits_store::list_durable_waits;
use crate::run_waits_types::{DurableWaitRecord, WaitKind, WaitStatus};
use crate::server::RouterState;

const MAX_PARKED_WAIT_QUERY_LIMIT: usize = 32;

/// Durable-awakeable metadata attached to an `AttentionItem` with `kind == "parked_wait"`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AttentionParkedWaitData {
    pub wait_id: String,
    pub run_id: String,
    pub wait_kind: String,
    pub title: String,
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake_at_ms: Option<i64>,
    pub hibernated: bool,
}

/// Appends pending durable waits (`human`, `timer`, `event`) to the Needs Attention Inbox.
pub(crate) async fn append_parked_wait_items(
    state: &RouterState,
    db: &crate::db::ServerDb,
    suppressed_unread_sids: &mut HashSet<String>,
    items: &mut Vec<AttentionItem>,
) {
    let Ok(waits) = list_durable_waits(
        db.pool(),
        Some(WaitStatus::Pending),
        None,
        MAX_PARKED_WAIT_QUERY_LIMIT,
    )
    .await
    else {
        return;
    };
    if waits.is_empty() {
        return;
    }
    let session_ids: Vec<String> = waits.iter().map(|w| w.session_id.clone()).collect();
    let context_map = db
        .lookup_session_attention_context(&session_ids)
        .await
        .unwrap_or_default();

    for wait in waits {
        suppressed_unread_sids.insert(wait.session_id.clone());
        let ctx = context_map.get(&wait.session_id);
        let agent_label = state.app.registry.label_for_agent(&wait.agent_id);
        items.push(build_parked_wait_item(wait, agent_label, ctx));
    }
}

fn build_parked_wait_item(
    wait: DurableWaitRecord,
    agent_label: String,
    ctx: Option<&SessionAttentionContext>,
) -> AttentionItem {
    let session_title = resolve_session_title(
        ctx.and_then(|c| c.title.as_deref()),
        ctx.and_then(|c| c.schedule_name.as_deref()),
        &wait.session_id,
    );
    let priority = if wait.kind == WaitKind::Human { 2 } else { 3 };
    let summary_src = if wait.prompt.trim().is_empty() {
        wait.title.as_str()
    } else {
        wait.prompt.as_str()
    };
    AttentionItem {
        id: format!("wait:{}", wait.wait_id),
        kind: "parked_wait".to_owned(),
        priority,
        agent_id: wait.agent_id,
        agent_label,
        session_id: wait.session_id,
        session_title,
        cwd: ctx.and_then(|c| c.cwd.clone()),
        schedule_name: ctx.and_then(|c| c.schedule_name.clone()),
        summary: sanitize_attention_preview(summary_src),
        status: Some(wait.kind.as_str().to_owned()),
        created_at_ms: wait.created_at,
        permission: None,
        elicitation: None,
        interrupted_run: None,
        parked_wait: Some(AttentionParkedWaitData {
            wait_id: wait.wait_id,
            run_id: wait.run_id,
            wait_kind: wait.kind.as_str().to_owned(),
            title: wait.title,
            prompt: wait.prompt,
            input_kind: wait.input_kind,
            options: wait.options,
            topic: wait.topic,
            wake_at_ms: wait.wake_at_ms,
            hibernated: wait.hibernated,
        }),
    }
}
