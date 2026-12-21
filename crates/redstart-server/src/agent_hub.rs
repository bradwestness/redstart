//! Host-side aggregator for the Visual Session Tree & Live DAG Agent Hub.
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

use crate::db::SessionMeta;
use crate::db_attention::now_epoch_millis;
use crate::db_session_lineage::{
    SessionLineageRow, list_session_lineage, list_session_telemetry_rollups,
};
use crate::registry::AgentActiveTurn;
use crate::run_dag_store::{DagChildRecord, list_dag_children};
use crate::run_store::{MAX_LIST_RUNS, list_agent_runs};
use crate::run_types::{AgentRunRecord, RunStatus};
use crate::server::RouterState;
use crate::session_omp_disk::{OmpDiskSnapshot, collect_omp_disk_snapshot};

const MAX_HUB_SESSIONS: usize = 120;

/// Collects and lays out the unified Visual Session Tree & Live DAG Agent Hub snapshot.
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

    let mut inputs: Vec<AgentHubNodeInput> = Vec::new();
    let mut seen_sessions: HashSet<String> = HashSet::new();

    for meta in sessions
        .iter()
        .filter(|m| !m.archived)
        .take(MAX_HUB_SESSIONS)
    {
        if let Some(want_cwd) = cwd_filter
            && !cwd_matches(meta.cwd.as_deref(), want_cwd)
        {
            continue;
        }
        seen_sessions.insert(meta.session_id.clone());
        inputs.push(build_session_node(
            meta,
            active_by_sid.get(&meta.session_id).copied(),
            lineage_by_sid.get(&meta.session_id).copied(),
            omp_disk.as_ref(),
            telemetry.get(&meta.session_id).cloned(),
        ));
    }

    // Include live active turns whose session hasn't been written to session_meta yet.
    for turn in &active_turns {
        if seen_sessions.contains(&turn.session_id) {
            continue;
        }
        if cwd_filter.is_some() {
            continue;
        }
        seen_sessions.insert(turn.session_id.clone());
        inputs.push(build_active_only_session_node(
            turn,
            lineage_by_sid.get(&turn.session_id).copied(),
            omp_disk.as_ref(),
            telemetry.get(&turn.session_id).cloned(),
        ));
    }

    append_run_and_dag_nodes(
        &runs,
        &dag_children,
        &seen_sessions,
        &telemetry,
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
    let runs = list_agent_runs(db.pool(), None, None, MAX_LIST_RUNS)
        .await
        .unwrap_or_default();
    let mut dag_children = Vec::new();
    for run in &runs {
        if let Ok(mut kids) = list_dag_children(db.pool(), &run.run_id).await {
            dag_children.append(&mut kids);
        }
    }
    (sessions, lineage, telemetry, runs, dag_children)
}

fn build_session_node(
    meta: &SessionMeta,
    active: Option<&AgentActiveTurn>,
    lineage: Option<&SessionLineageRow>,
    omp_disk: Option<&OmpDiskSnapshot>,
    telemetry: Option<AgentHubTelemetrySummary>,
) -> AgentHubNodeInput {
    let (parent_id, kind) = resolve_session_lineage(&meta.session_id, lineage, omp_disk);
    let is_omp_live = omp_disk.is_some_and(|d| d.live_locked_ids.contains(&meta.session_id));
    let status = if active.is_some() {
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
        .or_else(|| meta.agent_id.clone());
    let cwd = meta.cwd.clone();
    let updated_at = active.map_or_else(
        || normalize_epoch_ms(meta.updated_at),
        |a| {
            normalize_epoch_ms(i64::try_from(a.started_at).unwrap_or(i64::MAX))
                .max(normalize_epoch_ms(meta.updated_at))
        },
    );
    let is_active = active.is_some();

    AgentHubNodeInput {
        node_id: format!("session:{}", meta.session_id),
        parent_ids: parent_id
            .map(|p| format!("session:{p}"))
            .into_iter()
            .collect(),
        kind,
        status,
        title,
        subtitle: cwd.as_deref().map(short_cwd_label),
        agent_id,
        session_id: Some(meta.session_id.clone()),
        run_id: None,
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
    lineage: Option<&SessionLineageRow>,
    omp_disk: Option<&OmpDiskSnapshot>,
    telemetry: Option<AgentHubTelemetrySummary>,
) -> AgentHubNodeInput {
    let (parent_id, kind) = resolve_session_lineage(&turn.session_id, lineage, omp_disk);
    AgentHubNodeInput {
        node_id: format!("session:{}", turn.session_id),
        parent_ids: parent_id
            .map(|p| format!("session:{p}"))
            .into_iter()
            .collect(),
        kind,
        status: AgentHubNodeStatus::ActiveTurn,
        title: sanitize_hub_text(&turn.label, 160).unwrap_or_else(|| compact_id(&turn.session_id)),
        subtitle: Some(turn.agent_id.clone()),
        agent_id: Some(turn.agent_id.clone()),
        session_id: Some(turn.session_id.clone()),
        run_id: None,
        host_id: None,
        cwd: None,
        role: None,
        updated_at: normalize_epoch_ms(i64::try_from(turn.started_at).unwrap_or(i64::MAX)),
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

fn append_run_and_dag_nodes(
    runs: &[AgentRunRecord],
    dag_children: &[DagChildRecord],
    seen_sessions: &HashSet<String>,
    telemetry: &HashMap<String, AgentHubTelemetrySummary>,
    cwd_filter: Option<&str>,
    out: &mut Vec<AgentHubNodeInput>,
) {
    let child_edge_by_id: HashMap<&str, &DagChildRecord> = dag_children
        .iter()
        .map(|c| (c.child_id.as_str(), c))
        .collect();
    let mut local_run_ids: HashSet<&str> = HashSet::new();

    for run in runs {
        if let Some(want_cwd) = cwd_filter
            && !cwd_matches(Some(run.cwd.as_str()), want_cwd)
        {
            continue;
        }
        local_run_ids.insert(run.run_id.as_str());
        let child_meta = child_edge_by_id.get(run.run_id.as_str()).copied();
        let parent_ids = if let Some(edge) = child_meta {
            vec![format!("run:{}", edge.parent_run_id)]
        } else if !run.session_id.is_empty() && seen_sessions.contains(&run.session_id) {
            vec![format!("session:{}", run.session_id)]
        } else {
            Vec::new()
        };
        let status = map_run_status(run.status);
        let kind = if child_meta.is_some() {
            AgentHubNodeKind::DagChild
        } else {
            AgentHubNodeKind::DagRun
        };
        let title = run
            .title
            .as_deref()
            .and_then(|t| sanitize_hub_text(t, 160))
            .or_else(|| sanitize_hub_text(&run.prompt_text, 120))
            .unwrap_or_else(|| compact_id(&run.run_id));
        let subtitle = run
            .last_plan_step
            .as_deref()
            .or(run.last_tool_title.as_deref())
            .or(run.interrupt_reason.as_deref())
            .and_then(|s| sanitize_hub_text(s, 140))
            .or_else(|| Some(short_cwd_label(&run.cwd)));

        let can_jump = !run.session_id.is_empty();
        let can_cancel = matches!(
            run.status,
            RunStatus::Running | RunStatus::Parked | RunStatus::WaitingChildren
        );
        let can_rewind_retry =
            run.status == RunStatus::Interrupted && run.pre_turn_checkpoint_ref.is_some();

        out.push(AgentHubNodeInput {
            node_id: format!("run:{}", run.run_id),
            parent_ids,
            kind,
            status,
            title,
            subtitle,
            agent_id: Some(run.agent_id.clone()),
            session_id: can_jump.then(|| run.session_id.clone()),
            run_id: Some(run.run_id.clone()),
            host_id: child_meta.and_then(|c| c.host_id.clone()),
            cwd: Some(run.cwd.clone()),
            role: child_meta.and_then(|c| c.role.clone()),
            updated_at: run.updated_at,
            telemetry: telemetry.get(&run.session_id).cloned(),
            actions: AgentHubAvailableActions {
                can_jump,
                can_steer: can_jump && run.status == RunStatus::Running,
                can_fork: can_jump,
                can_wake_dag: run.status == RunStatus::WaitingChildren,
                can_rewind_retry,
                can_cancel,
            },
        });
    }

    // Remote/fleet DAG children that don't live in the local `agent_runs` table.
    append_remote_dag_children(dag_children, &local_run_ids, out);
}

fn append_remote_dag_children(
    dag_children: &[DagChildRecord],
    local_run_ids: &HashSet<&str>,
    out: &mut Vec<AgentHubNodeInput>,
) {
    for child in dag_children {
        if local_run_ids.contains(child.child_id.as_str())
            || !local_run_ids.contains(child.parent_run_id.as_str())
        {
            continue;
        }
        let status =
            AgentHubNodeStatus::parse_str(&child.status).unwrap_or(AgentHubNodeStatus::Running);
        let title = child
            .summary
            .as_deref()
            .and_then(|s| sanitize_hub_text(s, 140))
            .or_else(|| child.role.as_deref().and_then(|r| sanitize_hub_text(r, 64)))
            .unwrap_or_else(|| compact_id(&child.child_id));
        out.push(AgentHubNodeInput {
            node_id: format!("run:{}", child.child_id),
            parent_ids: vec![format!("run:{}", child.parent_run_id)],
            kind: AgentHubNodeKind::DagChild,
            status,
            title,
            subtitle: child
                .reply_excerpt
                .as_deref()
                .and_then(|s| sanitize_hub_text(s, 120)),
            agent_id: Some(child.agent_id.clone()),
            session_id: None,
            run_id: Some(child.child_id.clone()),
            host_id: child.host_id.clone(),
            cwd: child.worktree_path.clone(),
            role: child.role.clone(),
            updated_at: child.updated_at,
            telemetry: None,
            actions: AgentHubAvailableActions::default(),
        });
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

const fn map_run_status(status: RunStatus) -> AgentHubNodeStatus {
    match status {
        RunStatus::Running => AgentHubNodeStatus::Running,
        RunStatus::Parked => AgentHubNodeStatus::Parked,
        RunStatus::WaitingChildren => AgentHubNodeStatus::WaitingChildren,
        RunStatus::Interrupted => AgentHubNodeStatus::Interrupted,
        RunStatus::Completed => AgentHubNodeStatus::Completed,
        RunStatus::Failed => AgentHubNodeStatus::Failed,
        RunStatus::Cancelled => AgentHubNodeStatus::Cancelled,
    }
}

fn cwd_matches(candidate: Option<&str>, want: &str) -> bool {
    let want_norm = want.trim().trim_end_matches('/');
    if want_norm.is_empty() {
        return true;
    }
    candidate
        .map(|c| c.trim().trim_end_matches('/'))
        .is_some_and(|c| c == want_norm)
}

fn short_cwd_label(cwd: &str) -> String {
    let trimmed = cwd.trim().trim_end_matches(['/', '\\']);
    trimmed
        .rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(trimmed)
        .to_owned()
}

fn compact_id(id: &str) -> String {
    id.chars().take(12).collect()
}

const fn normalize_epoch_ms(ts: i64) -> i64 {
    if ts > 0 && ts < 1_000_000_000_000 {
        ts.saturating_mul(1000)
    } else {
        ts
    }
}
