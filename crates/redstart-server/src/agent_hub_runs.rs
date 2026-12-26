//! Run loading, filtering, live single-turn folding, and delegated task node assembly for `agent_hub.rs`.

use std::collections::{HashMap, HashSet};

use redstart_protocol::agent_hub::{
    AgentHubAvailableActions, AgentHubNodeInput, AgentHubNodeKind, AgentHubNodeStatus,
    sanitize_hub_text,
};
use sqlx::SqlitePool;

use crate::run_dag_store::{DagChildRecord, list_dag_children};
use crate::run_store::{MAX_LIST_RUNS, get_agent_run, list_agent_runs};
use crate::run_types::{AgentRunRecord, RunStatus};

/// Loads all non-terminal runs (`Running`, `WaitingChildren`, `Parked`, `Interrupted`), recent
/// `Failed` runs, recent general runs, and their `run_dag_children` so historical completed
/// interactive turns can never evict live/waiting/parked/interrupted tasks from the Agent Hub.
pub(crate) async fn load_hub_runs_and_children(
    pool: &SqlitePool,
) -> (Vec<AgentRunRecord>, Vec<DagChildRecord>) {
    let mut runs_by_id: HashMap<String, AgentRunRecord> = HashMap::new();
    for status in [
        Some(RunStatus::Running),
        Some(RunStatus::WaitingChildren),
        Some(RunStatus::Parked),
        Some(RunStatus::Interrupted),
        Some(RunStatus::Failed),
        None,
    ] {
        if let Ok(batch) = list_agent_runs(pool, status, None, MAX_LIST_RUNS).await {
            for run in batch {
                runs_by_id.entry(run.run_id.clone()).or_insert(run);
            }
        }
    }

    let loaded_ids: Vec<String> = runs_by_id.keys().cloned().collect();
    let mut dag_children: Vec<DagChildRecord> = Vec::new();
    for run_id in &loaded_ids {
        if let Ok(mut kids) = list_dag_children(pool, run_id).await {
            dag_children.append(&mut kids);
        }
    }

    // Ensure local DAG child rows referenced by loaded parents are present even if they finished
    // more than MAX_LIST_RUNS interactive turns ago.
    for child in &dag_children {
        if !runs_by_id.contains_key(&child.child_id)
            && let Ok(Some(local_child)) = get_agent_run(pool, &child.child_id).await
        {
            runs_by_id.insert(local_child.run_id.clone(), local_child);
        }
    }

    let mut runs: Vec<AgentRunRecord> = runs_by_id.into_values().collect();
    runs.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.run_id.cmp(&b.run_id))
    });
    (runs, dag_children)
}

/// Returns `true` when `sid` is a real ACP session ID (not empty and not a `pending-*` startup placeholder).
pub(crate) fn has_real_session_id(sid: &str) -> bool {
    !sid.is_empty() && !sid.starts_with("pending-")
}

/// Indexes the most recent interactive single-turn `Running` run per session (excluding delegated
/// tasks and non-interactive background/MCP runs) so live step status folds directly onto the
/// parent `Session` card.
pub(crate) fn collect_live_single_runs_by_session<'a>(
    runs: &'a [AgentRunRecord],
    child_edge_by_id: &HashMap<&str, &DagChildRecord>,
    parent_run_ids_with_children: &HashSet<&str>,
    cwd_filter: Option<&str>,
) -> HashMap<&'a str, &'a AgentRunRecord> {
    let mut map: HashMap<&'a str, &'a AgentRunRecord> = HashMap::new();
    for run in runs {
        if run.status != RunStatus::Running
            || run.source != "interactive"
            || !has_real_session_id(&run.session_id)
        {
            continue;
        }
        if let Some(want_cwd) = cwd_filter
            && !cwd_matches(Some(run.cwd.as_str()), want_cwd)
        {
            continue;
        }
        if child_edge_by_id.contains_key(run.run_id.as_str())
            || parent_run_ids_with_children.contains(run.run_id.as_str())
        {
            continue;
        }
        map.entry(run.session_id.as_str())
            .and_modify(|existing| {
                if run.updated_at > existing.updated_at {
                    *existing = run;
                }
            })
            .or_insert(run);
    }
    map
}

fn live_run_step_label(run: &AgentRunRecord) -> Option<String> {
    run.last_plan_step
        .as_deref()
        .or(run.last_tool_title.as_deref())
        .and_then(|s| sanitize_hub_text(s, 110))
}

/// Combines the workspace directory label with any live in-flight step/tool title.
pub(crate) fn format_session_subtitle(
    cwd: Option<&str>,
    live_run: Option<&AgentRunRecord>,
) -> Option<String> {
    let cwd_part = cwd.map(short_cwd_label).filter(|s| !s.is_empty());
    let step_part = live_run.and_then(live_run_step_label);
    match (cwd_part, step_part) {
        (Some(c), Some(s)) => Some(format!("{c} · {s}")),
        (None, Some(s)) => Some(s),
        (Some(c), None) => Some(c),
        (None, None) => None,
    }
}

/// Decides whether an `agent_runs` record should appear as its own tree node instead of being
/// folded into its parent session row. Hides ordinary single-turn history (`Completed`/`Cancelled`
/// and interactive `Failed` turns, plus the single interactive `Running` turn already folded onto
/// its visible `Session` card).
pub(crate) fn should_show_run_node(
    run: &AgentRunRecord,
    has_children: bool,
    is_child: bool,
    is_folded: bool,
) -> bool {
    if is_child || has_children || run.source == "dag_child" {
        return true;
    }
    if matches!(
        run.status,
        RunStatus::WaitingChildren | RunStatus::Parked | RunStatus::Interrupted
    ) {
        return true;
    }
    if run.status == RunStatus::Running && !is_folded {
        return true;
    }
    run.status == RunStatus::Failed && run.source != "interactive"
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn append_run_and_dag_nodes(
    runs: &[AgentRunRecord],
    dag_children: &[DagChildRecord],
    child_edge_by_id: &HashMap<&str, &DagChildRecord>,
    parent_run_ids_with_children: &HashSet<&str>,
    seen_sessions: &HashSet<String>,
    folded_run_ids: &HashSet<&str>,
    cwd_filter: Option<&str>,
    out: &mut Vec<AgentHubNodeInput>,
) {
    let all_local_run_ids: HashSet<&str> = runs.iter().map(|r| r.run_id.as_str()).collect();
    let cwd_matching_parent_ids: HashSet<&str> = match cwd_filter {
        Some(want_cwd) => runs
            .iter()
            .filter(|r| cwd_matches(Some(r.cwd.as_str()), want_cwd))
            .map(|r| r.run_id.as_str())
            .collect(),
        None => HashSet::new(),
    };
    let mut emitted_local_run_ids: HashSet<&str> = HashSet::new();

    for run in runs {
        let child_meta = child_edge_by_id.get(run.run_id.as_str()).copied();
        if let Some(want_cwd) = cwd_filter {
            let own_matches = cwd_matches(Some(run.cwd.as_str()), want_cwd);
            let parent_matches = child_meta
                .is_some_and(|edge| cwd_matching_parent_ids.contains(edge.parent_run_id.as_str()));
            if !own_matches && !parent_matches {
                continue;
            }
        }
        let has_children = parent_run_ids_with_children.contains(run.run_id.as_str());
        let is_folded = folded_run_ids.contains(run.run_id.as_str());
        if !should_show_run_node(run, has_children, child_meta.is_some(), is_folded) {
            continue;
        }
        emitted_local_run_ids.insert(run.run_id.as_str());

        let has_real_sid = has_real_session_id(&run.session_id);
        let session_visible = has_real_sid && seen_sessions.contains(&run.session_id);
        let parent_ids = if let Some(edge) = child_meta {
            vec![format!("run:{}", edge.parent_run_id)]
        } else if session_visible {
            vec![format!("session:{}", run.session_id)]
        } else {
            Vec::new()
        };
        let status = map_run_status(run.status);
        let kind = if child_meta.is_some() || run.source == "dag_child" {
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
            session_id: has_real_sid.then(|| run.session_id.clone()),
            run_id: Some(run.run_id.clone()),
            host_id: child_meta.and_then(|c| c.host_id.clone()),
            host_name: None,
            host_web_url: None,
            host_ws_url: None,
            cwd: Some(run.cwd.clone()),
            role: child_meta.and_then(|c| c.role.clone()),
            updated_at: run.updated_at,
            telemetry: None,
            actions: AgentHubAvailableActions {
                can_jump: has_real_sid,
                can_steer: has_real_sid && run.status == RunStatus::Running,
                can_fork: has_real_sid,
                can_wake_dag: run.status == RunStatus::WaitingChildren,
                can_rewind_retry,
                can_cancel,
            },
        });
    }

    append_remote_dag_children(
        dag_children,
        &all_local_run_ids,
        &emitted_local_run_ids,
        out,
    );
}

fn append_remote_dag_children(
    dag_children: &[DagChildRecord],
    all_local_run_ids: &HashSet<&str>,
    emitted_local_run_ids: &HashSet<&str>,
    out: &mut Vec<AgentHubNodeInput>,
) {
    for child in dag_children {
        if all_local_run_ids.contains(child.child_id.as_str())
            || !emitted_local_run_ids.contains(child.parent_run_id.as_str())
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
        let can_cancel = child.host_id.is_some()
            && matches!(
                status,
                AgentHubNodeStatus::Running
                    | AgentHubNodeStatus::Parked
                    | AgentHubNodeStatus::WaitingChildren
            );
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
            host_name: None,
            host_web_url: None,
            host_ws_url: None,
            cwd: child.worktree_path.clone(),
            role: child.role.clone(),
            updated_at: child.updated_at,
            telemetry: None,
            actions: AgentHubAvailableActions {
                can_cancel,
                ..AgentHubAvailableActions::default()
            },
        });
    }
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

pub(crate) fn cwd_matches(candidate: Option<&str>, want: &str) -> bool {
    let want_norm = want.trim().trim_end_matches('/');
    if want_norm.is_empty() {
        return true;
    }
    candidate
        .map(|c| c.trim().trim_end_matches('/'))
        .is_some_and(|c| c == want_norm)
}

pub(crate) fn short_cwd_label(cwd: &str) -> String {
    let trimmed = cwd.trim().trim_end_matches(['/', '\\']);
    trimmed
        .rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(trimmed)
        .to_owned()
}

pub(crate) fn compact_id(id: &str) -> String {
    id.chars().take(12).collect()
}
