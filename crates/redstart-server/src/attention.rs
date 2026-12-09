use std::collections::{HashMap, HashSet};

use redstart_protocol::{parse_elicitation_request, parse_permission_request};
use serde::{Deserialize, Serialize};

use crate::agent_interactive::InteractiveKind;
pub use crate::attention_resolve::{
    AttentionResolveError, ResolveElicitationInput, ResolvePermissionInput,
};
pub(crate) use crate::attention_resolve::{
    resolve_attention_elicitation, resolve_attention_permission,
};
pub use crate::attention_waits::AttentionParkedWaitData;
use crate::db_attention::{SessionAttentionContext, sanitize_attention_preview};
use crate::run_store::list_agent_runs;
use crate::run_types::{AgentRunRecord, RunStatus};
use crate::server::RouterState;

const MAX_ATTENTION_ITEMS: usize = 64;
const MAX_UNREAD_QUERY_LIMIT: i64 = 50;
const MAX_INTERRUPTED_RUN_QUERY_LIMIT: usize = 32;

/// Summary counters for the unified Needs Attention Inbox.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct AttentionCounts {
    pub total: usize,
    pub permissions: usize,
    pub elicitations: usize,
    #[serde(default)]
    pub interrupted_runs: usize,
    #[serde(default)]
    pub parked_waits: usize,
    #[serde(default)]
    pub waiting_human: usize,
    pub unread_turns: usize,
}

/// Option metadata exposed for inline permission approval/denial in the Inbox.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AttentionPermissionOption {
    pub option_id: String,
    pub name: String,
    pub kind: String,
}

/// Permission-specific details attached to an `AttentionItem` with `kind == "permission"`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AttentionPermissionData {
    pub request_id_json: String,
    pub title: String,
    pub options: Vec<AttentionPermissionOption>,
    pub has_questions: bool,
}

/// Elicitation-specific details attached to an `AttentionItem` with `kind == "elicitation"`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AttentionElicitationData {
    pub request_id_json: String,
    pub elicitation_id: Option<String>,
    pub mode: String,
    pub message: String,
    pub url: Option<String>,
    pub fields_count: usize,
    pub required_fields_count: usize,
}

/// Durable-run metadata attached to an `AttentionItem` with `kind == "interrupted_run"`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AttentionInterruptedRunData {
    pub run_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_tool_title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_plan_step: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff_summary: Option<String>,
    pub has_checkpoint: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checkpoint_ref: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interrupt_reason: Option<String>,
    pub recovery_policy: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worktree_path: Option<String>,
    pub attempt_count: u32,
}

/// A single prioritized entry in the unified Needs Attention Inbox.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AttentionItem {
    pub id: String,
    pub kind: String,
    pub priority: u8,
    pub agent_id: String,
    pub agent_label: String,
    pub session_id: String,
    pub session_title: String,
    pub cwd: Option<String>,
    pub schedule_name: Option<String>,
    pub summary: String,
    pub status: Option<String>,
    pub created_at_ms: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permission: Option<AttentionPermissionData>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub elicitation: Option<AttentionElicitationData>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interrupted_run: Option<AttentionInterruptedRunData>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parked_wait: Option<AttentionParkedWaitData>,
}

/// Response payload for `GET /api/attention`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct AttentionInboxResponse {
    pub counts: AttentionCounts,
    pub items: Vec<AttentionItem>,
}

/// Aggregates all live permissions, live elicitations, and unread completed turns across all
/// configured/running agents and scheduled tasks, sorted by priority then recency.
pub(crate) async fn collect_attention_inbox(state: &RouterState) -> AttentionInboxResponse {
    let running_agents = state.app.registry.running_handles_with_labels();
    let mut live_entries = Vec::new();
    let mut live_session_ids = Vec::new();
    let mut seen_sids = HashSet::new();

    for (agent_id, agent_label, handle) in running_agents {
        for snap in handle.interactive().all_pending() {
            if seen_sids.insert(snap.session_id.clone()) {
                live_session_ids.push(snap.session_id.clone());
            }
            live_entries.push((agent_id.clone(), agent_label.clone(), snap));
        }
    }

    let db_opt = state.db().await;
    let context_map: HashMap<String, SessionAttentionContext> = if let Some(db) = db_opt {
        db.lookup_session_attention_context(&live_session_ids)
            .await
            .unwrap_or_default()
    } else {
        HashMap::new()
    };

    let mut items = Vec::with_capacity(live_entries.len());
    let mut live_interactive_sids = HashSet::new();
    for (agent_id, agent_label, snap) in live_entries {
        live_interactive_sids.insert(snap.session_id.clone());
        let ctx = context_map.get(&snap.session_id);
        items.push(build_live_attention_item(agent_id, agent_label, snap, ctx));
    }

    if let Some(db) = db_opt {
        append_interrupted_run_items(state, db, &mut live_interactive_sids, &mut items).await;
        crate::attention_waits::append_parked_wait_items(
            state,
            db,
            &mut live_interactive_sids,
            &mut items,
        )
        .await;
        append_unread_attention_items(state, db, &live_interactive_sids, &mut items).await;
    }

    items.sort_by(|a, b| {
        a.priority
            .cmp(&b.priority)
            .then_with(|| b.created_at_ms.cmp(&a.created_at_ms))
            .then_with(|| a.id.cmp(&b.id))
    });
    items.truncate(MAX_ATTENTION_ITEMS);

    let mut counts = AttentionCounts::default();
    for item in &items {
        counts.total += 1;
        match item.kind.as_str() {
            "permission" => counts.permissions += 1,
            "elicitation" => counts.elicitations += 1,
            "interrupted_run" => counts.interrupted_runs += 1,
            "parked_wait" => {
                counts.parked_waits += 1;
                if item.priority <= 2 {
                    counts.waiting_human += 1;
                }
            }
            _ => counts.unread_turns += 1,
        }
    }

    AttentionInboxResponse { counts, items }
}

fn build_live_attention_item(
    agent_id: String,
    agent_label: String,
    snap: crate::agent_interactive::PendingInteractiveSnapshot,
    ctx: Option<&SessionAttentionContext>,
) -> AttentionItem {
    let session_title = resolve_session_title(
        ctx.and_then(|c| c.title.as_deref()),
        ctx.and_then(|c| c.schedule_name.as_deref()),
        &snap.session_id,
    );
    let cwd = ctx.and_then(|c| c.cwd.clone());
    let schedule_name = ctx.and_then(|c| c.schedule_name.clone());

    match snap.kind {
        InteractiveKind::Permission => {
            let parsed = parse_permission_request(&snap.frame);
            let title = parsed
                .as_ref()
                .map(|p| p.title.clone())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "Permission requested".to_owned());
            let options = parsed.as_ref().map_or_else(Vec::new, |p| {
                p.options
                    .iter()
                    .map(|o| AttentionPermissionOption {
                        option_id: o.option_id.clone(),
                        name: o.name.clone(),
                        kind: o.kind.clone().unwrap_or_default(),
                    })
                    .collect()
            });
            let has_questions = parsed.as_ref().is_some_and(|p| !p.questions.is_empty());
            AttentionItem {
                id: format!("perm:{agent_id}:{}", snap.request_id_json),
                kind: "permission".to_owned(),
                priority: 1,
                agent_id,
                agent_label,
                session_id: snap.session_id,
                session_title,
                cwd,
                schedule_name,
                summary: sanitize_attention_preview(&title),
                status: Some("pending".to_owned()),
                created_at_ms: snap.created_at_ms,
                permission: Some(AttentionPermissionData {
                    request_id_json: snap.request_id_json,
                    title,
                    options,
                    has_questions,
                }),
                elicitation: None,
                interrupted_run: None,
                parked_wait: None,
            }
        }
        InteractiveKind::Elicitation => {
            let parsed = parse_elicitation_request(&snap.frame);
            let message = parsed
                .as_ref()
                .map(|e| e.message.clone())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "Agent needs your input".to_owned());
            let mode = parsed
                .as_ref()
                .map_or_else(|| "form".to_owned(), |e| e.mode.clone());
            let url = parsed.as_ref().and_then(|e| e.url.clone());
            let fields_count = parsed.as_ref().map_or(0, |e| e.fields.len());
            let required_fields_count = parsed
                .as_ref()
                .map_or(0, |e| e.fields.iter().filter(|f| f.required).count());
            AttentionItem {
                id: format!("elic:{agent_id}:{}", snap.request_id_json),
                kind: "elicitation".to_owned(),
                priority: 2,
                agent_id,
                agent_label,
                session_id: snap.session_id,
                session_title,
                cwd,
                schedule_name,
                summary: sanitize_attention_preview(&message),
                status: Some("pending".to_owned()),
                created_at_ms: snap.created_at_ms,
                permission: None,
                elicitation: Some(AttentionElicitationData {
                    request_id_json: snap.request_id_json,
                    elicitation_id: snap.elicitation_id,
                    mode,
                    message,
                    url,
                    fields_count,
                    required_fields_count,
                }),
                interrupted_run: None,
                parked_wait: None,
            }
        }
    }
}

async fn append_unread_attention_items(
    state: &RouterState,
    db: &crate::db::ServerDb,
    live_interactive_sids: &HashSet<String>,
    items: &mut Vec<AttentionItem>,
) {
    let Ok(unread_rows) = db
        .list_unread_attention_sessions(MAX_UNREAD_QUERY_LIMIT)
        .await
    else {
        return;
    };
    for row in unread_rows {
        if live_interactive_sids.contains(&row.session_id)
            || state.app.registry.has_active_turn(&row.session_id)
        {
            continue;
        }
        let agent_id = row
            .agent_id
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| state.app.registry.default_id().to_owned());
        let agent_label = state.app.registry.label_for_agent(&agent_id);
        let session_title = resolve_session_title(
            row.title.as_deref(),
            row.schedule_name.as_deref(),
            &row.session_id,
        );
        let is_error = row
            .last_turn_status
            .as_deref()
            .is_some_and(|s| s.eq_ignore_ascii_case("error") || s.eq_ignore_ascii_case("failed"));
        let summary = row
            .last_turn_preview
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| {
                if is_error {
                    "Turn ended with an error".to_owned()
                } else {
                    "Turn completed".to_owned()
                }
            });
        items.push(AttentionItem {
            id: format!("unread:{}", row.session_id),
            kind: "unread_turn".to_owned(),
            priority: 3,
            agent_id,
            agent_label,
            session_id: row.session_id,
            session_title,
            cwd: row.cwd,
            schedule_name: row.schedule_name,
            summary,
            status: row.last_turn_status,
            created_at_ms: row.last_turn_completed_at,
            permission: None,
            elicitation: None,
            interrupted_run: None,
            parked_wait: None,
        });
    }
}

async fn append_interrupted_run_items(
    state: &RouterState,
    db: &crate::db::ServerDb,
    suppressed_unread_sids: &mut HashSet<String>,
    items: &mut Vec<AttentionItem>,
) {
    let Ok(runs) = list_agent_runs(
        db.pool(),
        Some(RunStatus::Interrupted),
        None,
        MAX_INTERRUPTED_RUN_QUERY_LIMIT,
    )
    .await
    else {
        return;
    };
    if runs.is_empty() {
        return;
    }
    let session_ids: Vec<String> = runs.iter().map(|r| r.session_id.clone()).collect();
    let context_map = db
        .lookup_session_attention_context(&session_ids)
        .await
        .unwrap_or_default();

    for run in runs {
        if state.app.registry.has_active_turn(&run.session_id) {
            continue;
        }
        suppressed_unread_sids.insert(run.session_id.clone());
        let ctx = context_map.get(&run.session_id);
        let agent_label = state.app.registry.label_for_agent(&run.agent_id);
        items.push(build_interrupted_run_item(run, agent_label, ctx));
    }
}

fn build_interrupted_run_item(
    run: AgentRunRecord,
    agent_label: String,
    ctx: Option<&SessionAttentionContext>,
) -> AttentionItem {
    let session_title = resolve_session_title(
        ctx.and_then(|c| c.title.as_deref()),
        ctx.and_then(|c| c.schedule_name.as_deref()),
        &run.session_id,
    );
    let summary = format_interrupted_run_summary(&run);
    let checkpoint_ref = run
        .post_turn_checkpoint_ref
        .clone()
        .or_else(|| run.pre_turn_checkpoint_ref.clone());
    let has_checkpoint = checkpoint_ref.is_some();
    let cwd = (!run.cwd.trim().is_empty())
        .then(|| run.cwd.clone())
        .or_else(|| ctx.and_then(|c| c.cwd.clone()));
    AttentionItem {
        id: format!("run:{}", run.run_id),
        kind: "interrupted_run".to_owned(),
        priority: 2,
        agent_id: run.agent_id,
        agent_label,
        session_id: run.session_id,
        session_title,
        cwd,
        schedule_name: ctx.and_then(|c| c.schedule_name.clone()),
        summary,
        status: Some(run.status.as_str().to_owned()),
        created_at_ms: run.updated_at,
        permission: None,
        elicitation: None,
        interrupted_run: Some(AttentionInterruptedRunData {
            run_id: run.run_id,
            last_tool_title: run.last_tool_title,
            last_plan_step: run.last_plan_step,
            diff_summary: run.diff_summary,
            has_checkpoint,
            checkpoint_ref,
            interrupt_reason: run.interrupt_reason,
            recovery_policy: run.recovery_policy.as_str().to_owned(),
            worktree_path: run.worktree_path,
            attempt_count: u32::try_from(run.attempt_count).unwrap_or(0),
        }),
        parked_wait: None,
    }
}

fn format_interrupted_run_summary(run: &AgentRunRecord) -> String {
    if let Some(tool) = run
        .last_tool_title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return sanitize_attention_preview(&format!("Interrupted during: {tool}"));
    }
    if let Some(step) = run
        .last_plan_step
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return sanitize_attention_preview(&format!("Interrupted at plan: {step}"));
    }
    if let Some(reason) = run
        .interrupt_reason
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return sanitize_attention_preview(reason);
    }
    "Interrupted before turn finished".to_owned()
}

pub(crate) fn resolve_session_title(
    title: Option<&str>,
    schedule_name: Option<&str>,
    session_id: &str,
) -> String {
    if let Some(t) = title.map(str::trim).filter(|s| !s.is_empty()) {
        return t.to_owned();
    }
    if let Some(s) = schedule_name.map(str::trim).filter(|s| !s.is_empty()) {
        return s.to_owned();
    }
    let short: String = session_id.chars().take(12).collect();
    format!("Session {short}")
}
