//! Host-side aggregator for the Agent Hub (live sessions, forks, sub-agents, and background tasks).
//!
//! Unifies SQLite `session_meta`, `session_lineage`, `omp` disk session headers, active turns,
//! `turn_telemetry` rollups, durable `agent_runs`, and `run_dag_children` into a single canonical
//! [`AgentHubSnapshot`] computed by `redstart-protocol`.

use std::collections::{HashMap, HashSet};

use redstart_protocol::agent_hub::{
    AgentHubAvailableActions, AgentHubFilter, AgentHubNodeInput, AgentHubNodeKind,
    AgentHubNodeStatus, AgentHubSnapshot, AgentHubTelemetrySummary, build_agent_hub_snapshot,
    filter_agent_hub_snapshot, sanitize_hub_text,
};

use crate::agent_hub_runs::{
    append_run_and_dag_nodes, collect_live_single_runs_by_session, compact_id, cwd_matches,
    format_session_subtitle, load_hub_runs_and_children,
};
use crate::db::SessionMeta;
use crate::db_attention::now_epoch_millis;
use crate::db_session_lineage::{
    SessionLineageRow, list_session_lineage, list_session_telemetry_rollups,
};
use crate::registry::AgentActiveTurn;
use crate::run_dag_store::DagChildRecord;
use crate::run_types::AgentRunRecord;
use crate::server::RouterState;
use crate::session_omp_disk::{OmpDiskSnapshot, collect_omp_disk_snapshot};

const MAX_HUB_SESSIONS: usize = 120;

/// Collects and lays out the unified Agent Hub snapshot.
pub(crate) async fn collect_agent_hub_snapshot(
    state: &RouterState,
    filter: AgentHubFilter,
    cwd_filter: Option<&str>,
) -> AgentHubSnapshot {
    let now_ms = now_epoch_millis();
    let active_turns = state.app.registry.active_turns();
    let active_by_sid: HashMap<String, &AgentActiveTurn> = active_turns
        .iter()
        .map(|t| (t.session_id.clone(), t))
        .collect();

    let (sessions, lineage, telemetry, runs, dag_children) = load_hub_db_data(state).await;
    let omp_sids: Vec<String> = sessions
        .iter()
        .map(|s| s.session_id.clone())
        .chain(active_turns.iter().map(|t| t.session_id.clone()))
        .collect();
    let omp_disk = tokio::task::spawn_blocking(move || collect_omp_disk_snapshot(&omp_sids))
        .await
        .ok();
    let lineage_by_sid: HashMap<String, &SessionLineageRow> = lineage
        .iter()
        .map(|row| (row.session_id.clone(), row))
        .collect();

    let child_edge_by_id: HashMap<&str, &DagChildRecord> = dag_children
        .iter()
        .map(|c| (c.child_id.as_str(), c))
        .collect();
    let parent_run_ids_with_children: HashSet<&str> = dag_children
        .iter()
        .map(|c| c.parent_run_id.as_str())
        .collect();
    let live_run_by_sid = collect_live_single_runs_by_session(
        &runs,
        &child_edge_by_id,
        &parent_run_ids_with_children,
        cwd_filter,
    );

    let mut inputs: Vec<AgentHubNodeInput> = Vec::new();
    let mut seen_sessions: HashSet<String> = HashSet::new();
    let mut folded_run_ids: HashSet<&str> = HashSet::new();

    for meta in sessions
        .iter()
        .filter(|m| !m.archived)
        .filter(|m| cwd_filter.is_none_or(|want| cwd_matches(m.cwd.as_deref(), want)))
        .take(MAX_HUB_SESSIONS)
    {
        seen_sessions.insert(meta.session_id.clone());
        let live_run = live_run_by_sid.get(meta.session_id.as_str()).copied();
        if let Some(run) = live_run {
            folded_run_ids.insert(run.run_id.as_str());
        }
        inputs.push(build_session_node(
            meta,
            active_by_sid.get(&meta.session_id).copied(),
            live_run,
            lineage_by_sid.get(&meta.session_id).copied(),
            omp_disk.as_ref(),
            telemetry.get(&meta.session_id).cloned(),
        ));
    }

    // Include live active turns whose session hasn't been written to session_meta yet.
    for turn in &active_turns {
        if seen_sessions.contains(&turn.session_id) || cwd_filter.is_some() {
            continue;
        }
        seen_sessions.insert(turn.session_id.clone());
        let live_run = live_run_by_sid.get(turn.session_id.as_str()).copied();
        if let Some(run) = live_run {
            folded_run_ids.insert(run.run_id.as_str());
        }
        inputs.push(build_active_only_session_node(
            turn,
            live_run,
            lineage_by_sid.get(&turn.session_id).copied(),
            omp_disk.as_ref(),
            telemetry.get(&turn.session_id).cloned(),
        ));
    }

    append_run_and_dag_nodes(
        &runs,
        &dag_children,
        &child_edge_by_id,
        &parent_run_ids_with_children,
        &seen_sessions,
        &folded_run_ids,
        cwd_filter,
        &mut inputs,
    );

    let full = build_agent_hub_snapshot(inputs, now_ms);
    filter_agent_hub_snapshot(&full, filter)
}

async fn load_hub_db_data(
    state: &RouterState,
) -> (
    Vec<SessionMeta>,
    Vec<SessionLineageRow>,
    HashMap<String, AgentHubTelemetrySummary>,
    Vec<AgentRunRecord>,
    Vec<DagChildRecord>,
) {
    let Some(db) = state.db().await else {
        return (
            Vec::new(),
            Vec::new(),
            HashMap::new(),
            Vec::new(),
            Vec::new(),
        );
    };
    let sessions = db.list_meta().await.unwrap_or_default();
    let lineage = list_session_lineage(db.pool(), 300)
        .await
        .unwrap_or_default();
    let telemetry = list_session_telemetry_rollups(db.pool(), 300)
        .await
        .unwrap_or_default();
    let (runs, dag_children) = load_hub_runs_and_children(db.pool()).await;
    (sessions, lineage, telemetry, runs, dag_children)
}

fn build_session_node(
    meta: &SessionMeta,
    active: Option<&AgentActiveTurn>,
    live_run: Option<&AgentRunRecord>,
    lineage: Option<&SessionLineageRow>,
    omp_disk: Option<&OmpDiskSnapshot>,
    telemetry: Option<AgentHubTelemetrySummary>,
) -> AgentHubNodeInput {
    let (parent_id, kind) = resolve_session_lineage(&meta.session_id, lineage, omp_disk);
    let is_omp_live = omp_disk.is_some_and(|d| d.live_locked_ids.contains(&meta.session_id));
    let is_active = active.is_some() || live_run.is_some();
    let status = if is_active {
        AgentHubNodeStatus::ActiveTurn
    } else if is_omp_live {
        AgentHubNodeStatus::LiveExternal
    } else {
        AgentHubNodeStatus::Idle
    };
    let title = meta
        .title
        .as_deref()
        .and_then(|t| sanitize_hub_text(t, 160))
        .unwrap_or_else(|| compact_id(&meta.session_id));
    let agent_id = active
        .map(|a| a.agent_id.clone())
        .or_else(|| live_run.map(|r| r.agent_id.clone()))
        .or_else(|| meta.agent_id.clone());
    let cwd = meta
        .cwd
        .clone()
        .or_else(|| live_run.map(|r| r.cwd.clone()).filter(|s| !s.is_empty()));
    let mut updated_at = normalize_epoch_ms(meta.updated_at);
    if let Some(a) = active {
        updated_at = updated_at.max(normalize_epoch_ms(
            i64::try_from(a.started_at).unwrap_or(i64::MAX),
        ));
    }
    if let Some(r) = live_run {
        updated_at = updated_at.max(normalize_epoch_ms(r.updated_at));
    }

    AgentHubNodeInput {
        node_id: format!("session:{}", meta.session_id),
        parent_ids: parent_id
            .map(|p| format!("session:{p}"))
            .into_iter()
            .collect(),
        kind,
        status,
        title,
        subtitle: format_session_subtitle(cwd.as_deref(), live_run),
        agent_id,
        session_id: Some(meta.session_id.clone()),
        run_id: live_run.map(|r| r.run_id.clone()),
        host_id: None,
        cwd,
        role: None,
        updated_at,
        telemetry,
        actions: AgentHubAvailableActions {
            can_jump: true,
            can_steer: is_active,
            can_fork: true,
            can_wake_dag: false,
            can_rewind_retry: false,
            can_cancel: is_active,
        },
    }
}

fn build_active_only_session_node(
    turn: &AgentActiveTurn,
    live_run: Option<&AgentRunRecord>,
    lineage: Option<&SessionLineageRow>,
    omp_disk: Option<&OmpDiskSnapshot>,
    telemetry: Option<AgentHubTelemetrySummary>,
) -> AgentHubNodeInput {
    let (parent_id, kind) = resolve_session_lineage(&turn.session_id, lineage, omp_disk);
    let cwd = live_run.map(|r| r.cwd.clone()).filter(|s| !s.is_empty());
    let mut updated_at = normalize_epoch_ms(i64::try_from(turn.started_at).unwrap_or(i64::MAX));
    if let Some(r) = live_run {
        updated_at = updated_at.max(normalize_epoch_ms(r.updated_at));
    }
    AgentHubNodeInput {
        node_id: format!("session:{}", turn.session_id),
        parent_ids: parent_id
            .map(|p| format!("session:{p}"))
            .into_iter()
            .collect(),
        kind,
        status: AgentHubNodeStatus::ActiveTurn,
        title: sanitize_hub_text(&turn.label, 160).unwrap_or_else(|| compact_id(&turn.session_id)),
        subtitle: format_session_subtitle(cwd.as_deref(), live_run)
            .or_else(|| Some(turn.agent_id.clone())),
        agent_id: Some(turn.agent_id.clone()),
        session_id: Some(turn.session_id.clone()),
        run_id: live_run.map(|r| r.run_id.clone()),
        host_id: None,
        cwd,
        role: None,
        updated_at,
        telemetry,
        actions: AgentHubAvailableActions {
            can_jump: true,
            can_steer: true,
            can_fork: true,
            can_wake_dag: false,
            can_rewind_retry: false,
            can_cancel: true,
        },
    }
}

fn resolve_session_lineage(
    sid: &str,
    db_lineage: Option<&SessionLineageRow>,
    omp_disk: Option<&OmpDiskSnapshot>,
) -> (Option<String>, AgentHubNodeKind) {
    if let Some(row) = db_lineage {
        let kind = match row.role.as_str() {
            "revision" => AgentHubNodeKind::Revision,
            "subagent" => AgentHubNodeKind::Subagent,
            _ => AgentHubNodeKind::Fork,
        };
        return (Some(row.parent_session_id.clone()), kind);
    }
    if let Some(hdr) = omp_disk.and_then(|d| d.headers.get(sid)) {
        if let Some(ref p) = hdr.continuation_of {
            return (Some(p.clone()), AgentHubNodeKind::Revision);
        }
        if let Some(ref p) = hdr.branch_of {
            let kind = match hdr.fork_trigger.as_deref() {
                Some("rewind" | "edit" | "retry" | "transfer") => AgentHubNodeKind::Revision,
                _ => AgentHubNodeKind::Fork,
            };
            return (Some(p.clone()), kind);
        }
        if let Some(ref p) = hdr.parent_session_id {
            let kind = match hdr.fork_trigger.as_deref() {
                Some("fork") => AgentHubNodeKind::Fork,
                Some("rewind" | "edit" | "retry" | "transfer") => AgentHubNodeKind::Revision,
                _ => AgentHubNodeKind::Subagent,
            };
            return (Some(p.clone()), kind);
        }
    }
    (None, AgentHubNodeKind::Session)
}

const fn normalize_epoch_ms(ts: i64) -> i64 {
    if ts > 0 && ts < 1_000_000_000_000 {
        ts.saturating_mul(1000)
    } else {
        ts
    }
}
