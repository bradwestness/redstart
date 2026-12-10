//! Surfacing pending durable awakeables (`durable_waits`) inside the Needs Attention Inbox.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::attention::{AttentionItem, resolve_session_title};
use crate::db_attention::{SessionAttentionContext, sanitize_attention_preview};
use crate::run_dag_store::{WaitingDagParentSummary, list_dag_children_for_wave, parse_dag_meta};
use crate::run_store::{SELECT_RUN_COLS, row_to_run};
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

/// Appends pending durable waits (`human`, `timer`, `event`) and `waiting_children` DAG parents
/// to the Needs Attention Inbox.
pub(crate) async fn append_parked_wait_items(
    state: &RouterState,
    db: &crate::db::ServerDb,
    suppressed_unread_sids: &mut HashSet<String>,
    items: &mut Vec<AttentionItem>,
) {
    let waits = list_durable_waits(
        db.pool(),
        Some(WaitStatus::Pending),
        None,
        MAX_PARKED_WAIT_QUERY_LIMIT,
    )
    .await
    .unwrap_or_default();
    let dag_parents = list_waiting_dag_parents(db.pool(), 16)
        .await
        .unwrap_or_default();
    if waits.is_empty() && dag_parents.is_empty() {
        return;
    }
    let mut session_ids: Vec<String> = waits.iter().map(|w| w.session_id.clone()).collect();
    session_ids.extend(dag_parents.iter().map(|p| p.run.session_id.clone()));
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
    for parent in dag_parents {
        suppressed_unread_sids.insert(parent.run.session_id.clone());
        let ctx = context_map.get(&parent.run.session_id);
        let agent_label = state.app.registry.label_for_agent(&parent.run.agent_id);
        items.push(build_waiting_dag_item(parent, agent_label, ctx));
    }
}

async fn list_waiting_dag_parents(
    pool: &sqlx::SqlitePool,
    limit: usize,
) -> anyhow::Result<Vec<WaitingDagParentSummary>> {
    let lim = i64::try_from(limit.clamp(1, 32)).unwrap_or(16);
    let sql = format!(
        "SELECT {SELECT_RUN_COLS}, dag_join_policy, dag_quorum_count, dag_blackboard_prefix, dag_wave_attempt
         FROM agent_runs
         WHERE status = 'waiting_children'
         ORDER BY updated_at DESC LIMIT ?"
    );
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(lim)
        .fetch_all(pool)
        .await?;
    let mut out = Vec::with_capacity(rows.len());
    for row in &rows {
        let run = row_to_run(row)?;
        let (join_policy, quorum_count, blackboard_prefix) = parse_dag_meta(row)?;
        let active_wave = sqlx::Row::try_get::<Option<i64>, _>(row, "dag_wave_attempt")?
            .unwrap_or(run.attempt_count);
        let children = list_dag_children_for_wave(pool, &run.run_id, active_wave)
            .await
            .unwrap_or_default();
        let total_children = children.len();
        let completed_children = children.iter().filter(|c| c.status == "completed").count();
        let failed_children = children
            .iter()
            .filter(|c| matches!(c.status.as_str(), "failed" | "cancelled"))
            .count();
        out.push(WaitingDagParentSummary {
            run,
            join_policy,
            quorum_count,
            blackboard_prefix,
            total_children,
            settled_children: completed_children + failed_children,
            completed_children,
            failed_children,
        });
    }
    Ok(out)
}

fn build_waiting_dag_item(
    parent: WaitingDagParentSummary,
    agent_label: String,
    ctx: Option<&SessionAttentionContext>,
) -> AttentionItem {
    let run = parent.run;
    let session_title = resolve_session_title(
        ctx.and_then(|c| c.title.as_deref())
            .or(run.title.as_deref()),
        ctx.and_then(|c| c.schedule_name.as_deref()),
        &run.session_id,
    );
    let progress = format!(
        "{}/{} sub-agents settled",
        parent.settled_children, parent.total_children
    );
    let prompt = format!(
        "Waiting on {} sub-agent run(s) (policy: {}, quorum: {})",
        parent.total_children,
        parent.join_policy.as_str(),
        parent.quorum_count
    );
    let wait_id = format!("dag-{}", run.run_id);
    AttentionItem {
        id: format!("dag:{}", run.run_id),
        kind: "parked_wait".to_owned(),
        priority: 3,
        agent_id: run.agent_id,
        agent_label,
        session_id: run.session_id,
        session_title: session_title.clone(),
        cwd: ctx.and_then(|c| c.cwd.clone()).or(Some(run.cwd)),
        schedule_name: ctx.and_then(|c| c.schedule_name.clone()),
        summary: sanitize_attention_preview(&prompt),
        status: Some("children".to_owned()),
        created_at_ms: run.updated_at,
        permission: None,
        elicitation: None,
        interrupted_run: None,
        parked_wait: Some(AttentionParkedWaitData {
            wait_id,
            run_id: run.run_id,
            wait_kind: "children".to_owned(),
            title: session_title,
            prompt,
            input_kind: None,
            options: Vec::new(),
            topic: Some(progress),
            wake_at_ms: None,
            hibernated: false,
        }),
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
