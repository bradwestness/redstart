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
use crate::db_attention::{SessionAttentionContext, sanitize_attention_preview};
use crate::server::RouterState;

const MAX_ATTENTION_ITEMS: usize = 64;
const MAX_UNREAD_QUERY_LIMIT: i64 = 50;

/// Summary counters for the unified Needs Attention Inbox.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct AttentionCounts {
    pub total: usize,
    pub permissions: usize,
    pub elicitations: usize,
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
        });
    }
}

fn resolve_session_title(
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
