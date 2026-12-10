//! Durable Multi-Agent Run DAG orchestration: spawning local & remote fleet child runs,
//! parking parents in `waiting_children`, settling children into atomic `all`/`quorum` joins,
//! aggregating `shared_blackboard` artifacts, and waking parents cleanly.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use crate::db::ServerDb;
use crate::fleet_store::{FleetPeerRecord, list_fleet_peers};
use crate::git_worktree::cleanup_worktree_with_hints;
use crate::host_identity::{current_host_identity, generate_host_id};
use crate::indexer_state::broadcast_attention_changed;
use crate::mcp_fleet::{is_local_host_target, peer_call_mcp_tool};
use crate::run_coord::{DurableRunCoordinator, StartDurableRunRequest};
use crate::run_dag_store::{
    MAX_DAG_CHILDREN_PER_PARENT, NewDagChild, check_dag_depth, park_parent_for_children,
    set_run_parent,
};
pub use crate::run_dag_wake::{build_dag_wake_prompt, on_child_run_settled, wake_parent_dag_early};
pub(crate) use crate::run_dag_wake::{
    reconcile_stranded_remote_children, spawn_dag_yield_safeguard, synthetic_dag_wait,
};
use crate::run_recovery::{begin_managed_wake, spawn_run_execution};
use crate::run_store::finish_agent_run_for_attempt;
use crate::run_types::{AgentRunRecord, DagJoinPolicy, RunIsolationMode, RunStatus};
use crate::run_waits::DurableWaitCoordinator;

const REMOTE_CHILD_TIMEOUT: Duration = Duration::from_secs(300);

const DAG_YIELD_INSTRUCTION: &str = "Your durable run is now parked in `waiting_children` while your child run(s) execute independently. Stop your current turn immediately without invoking additional tools; Redstart will automatically wake and resume this session with child outcomes and shared_blackboard artifacts once the join condition is met.";

/// Specification for one child run launched in a durable DAG fan-out.
#[derive(Debug, Clone)]
pub struct DagChildLaunchSpec {
    pub agent_id: String,
    pub host: Option<String>,
    pub role: Option<String>,
    pub prompt: String,
    pub title: Option<String>,
    pub cwd: Option<String>,
    pub isolate_worktree: bool,
    pub branch: Option<String>,
    pub base_ref: Option<String>,
    pub blackboard_key: Option<String>,
}

/// Request to fan out durable child runs under an active `parent_run`.
#[derive(Debug, Clone)]
pub struct DagFanoutRequest {
    pub join_policy: DagJoinPolicy,
    pub quorum_count: Option<usize>,
    pub blackboard_prefix: Option<String>,
    pub cwd: PathBuf,
    pub fleet_hop: u8,
    pub children: Vec<DagChildLaunchSpec>,
}

enum PreparedDagChild {
    Local {
        run: AgentRunRecord,
        prompt: String,
        edge: NewDagChild,
    },
    Remote {
        peer: crate::fleet_store::FleetPeerRecord,
        spec: DagChildLaunchSpec,
        edge: NewDagChild,
    },
}

/// Fans out local and/or remote fleet child runs under `parent_run`, parks the parent in
/// `waiting_children` BEFORE spawning child execution (eliminating fast-child settlement races),
/// arms the yield `session/cancel` safeguard, and returns a structured JSON summary.
pub async fn fanout_durable_dag(
    waits: &DurableWaitCoordinator,
    db: &ServerDb,
    mesh: Option<&crate::mesh_registry::MeshRegistry>,
    parent_run: &AgentRunRecord,
    req: DagFanoutRequest,
) -> Result<String, String> {
    if req.children.is_empty() || req.children.len() > MAX_DAG_CHILDREN_PER_PARENT {
        return Err(format!(
            "durable DAG fan-out requires 1..={MAX_DAG_CHILDREN_PER_PARENT} child runs"
        ));
    }
    check_dag_depth(db.pool(), &parent_run.run_id)
        .await
        .map_err(|e| e.to_string())?;

    let coord = waits.runs();
    coord.ensure_boot_reconciled().await;
    let local_host = current_host_identity().host_name;
    let prepared = prepare_dag_children(coord, db, mesh, parent_run, &req, &local_host).await?;
    let edges: Vec<NewDagChild> = prepared
        .iter()
        .map(|p| match p {
            PreparedDagChild::Local { edge, .. } | PreparedDagChild::Remote { edge, .. } => {
                edge.clone()
            }
        })
        .collect();

    let parked = match park_parent_for_children(
        db.pool(),
        &parent_run.run_id,
        Some(parent_run.attempt_count),
        req.join_policy,
        req.quorum_count,
        req.blackboard_prefix.as_deref(),
        &edges,
    )
    .await
    {
        Ok(p) => p,
        Err(err) => {
            cancel_unspawned_local_children(db, &prepared, &req.cwd).await;
            return Err(err.to_string());
        }
    };

    broadcast_attention_changed(
        &coord.phone_action_tx,
        Some(&parked.agent_id),
        Some(&parked.session_id),
    );
    waits.arm_dag_yield_safeguard(db.clone(), parked.clone());

    let mut children_json = Vec::with_capacity(prepared.len());
    for item in prepared {
        match item {
            PreparedDagChild::Local { run, prompt, edge } => {
                children_json.push(json!({
                    "child_id": run.run_id,
                    "agent_id": run.agent_id,
                    "host": edge.host_id,
                    "role": edge.role,
                    "worktree_path": run.worktree_path,
                    "blackboard_key": edge.blackboard_key,
                    "status": "running"
                }));
                let wake_guard = begin_managed_wake(coord, &run.run_id);
                spawn_run_execution(coord.clone(), db.clone(), run, prompt, wake_guard);
            }
            PreparedDagChild::Remote { peer, spec, edge } => {
                children_json.push(json!({
                    "child_id": edge.child_id,
                    "agent_id": spec.agent_id,
                    "host": peer.name,
                    "role": edge.role,
                    "blackboard_key": edge.blackboard_key,
                    "status": "running"
                }));
                spawn_remote_dag_child(
                    coord.clone(),
                    db.clone(),
                    peer,
                    edge.child_id,
                    spec,
                    req.fleet_hop.saturating_add(1),
                );
            }
        }
    }

    let effective_quorum = match req.join_policy {
        DagJoinPolicy::All => children_json.len(),
        DagJoinPolicy::Quorum => req.quorum_count.unwrap_or(1).clamp(1, children_json.len()),
    };
    serde_json::to_string_pretty(&json!({
        "status": "waiting_children",
        "parent_run_id": parked.run_id,
        "join_policy": req.join_policy.as_str(),
        "quorum": effective_quorum,
        "blackboard_prefix": req.blackboard_prefix,
        "children": children_json,
        "instruction": DAG_YIELD_INSTRUCTION
    }))
    .map_err(|e| e.to_string())
}

async fn prepare_dag_children(
    coord: &DurableRunCoordinator,
    db: &ServerDb,
    mesh: Option<&crate::mesh_registry::MeshRegistry>,
    parent_run: &AgentRunRecord,
    req: &DagFanoutRequest,
    local_host: &str,
) -> Result<Vec<PreparedDagChild>, String> {
    let mut prepared = Vec::with_capacity(req.children.len());
    for spec in &req.children {
        let is_remote = spec
            .host
            .as_deref()
            .is_some_and(|h| !is_local_host_target(h));
        if is_remote {
            let host_name = spec.host.as_deref().unwrap_or_default();
            let peer = match resolve_peer_by_name_or_id(db, mesh, host_name).await {
                Ok(p) => p,
                Err(err) => {
                    cancel_unspawned_local_children(db, &prepared, &req.cwd).await;
                    return Err(err);
                }
            };
            let child_id = format!("run-rem-{}", generate_host_id());
            let edge = NewDagChild {
                child_id,
                host_id: Some(peer.name.clone()),
                agent_id: spec.agent_id.clone(),
                role: spec.role.clone(),
                worktree_path: None,
                blackboard_key: spec.blackboard_key.clone(),
            };
            prepared.push(PreparedDagChild::Remote {
                peer,
                spec: spec.clone(),
                edge,
            });
            continue;
        }

        let effective_cwd = spec
            .cwd
            .clone()
            .unwrap_or_else(|| req.cwd.to_string_lossy().into_owned());
        let start_req = StartDurableRunRequest {
            prompt: spec.prompt.clone(),
            agent_id: Some(spec.agent_id.clone()),
            cwd: Some(effective_cwd),
            title: spec.title.clone(),
            recovery_policy: Some(parent_run.recovery_policy.as_str().to_owned()),
            isolate_worktree: spec.isolate_worktree,
            branch: spec.branch.clone(),
            base_ref: spec.base_ref.clone(),
        };
        let (_, child_run) = match coord
            .create_background_run_record(&start_req, &req.cwd, "dag_child")
            .await
        {
            Ok(pair) => pair,
            Err(err) => {
                cancel_unspawned_local_children(db, &prepared, &req.cwd).await;
                return Err(format!("failed preparing child run: {err:?}"));
            }
        };
        if let Err(err) = set_run_parent(db.pool(), &child_run.run_id, &parent_run.run_id).await {
            cancel_unspawned_local_run(db, &child_run, &req.cwd).await;
            cancel_unspawned_local_children(db, &prepared, &req.cwd).await;
            return Err(err.to_string());
        }
        let edge = NewDagChild {
            child_id: child_run.run_id.clone(),
            host_id: Some(local_host.to_owned()),
            agent_id: child_run.agent_id.clone(),
            role: spec.role.clone(),
            worktree_path: child_run.worktree_path.clone(),
            blackboard_key: spec.blackboard_key.clone(),
        };
        prepared.push(PreparedDagChild::Local {
            run: child_run,
            prompt: spec.prompt.clone(),
            edge,
        });
    }
    Ok(prepared)
}

async fn cancel_unspawned_local_children(
    db: &ServerDb,
    prepared: &[PreparedDagChild],
    base_cwd: &Path,
) {
    for item in prepared {
        if let PreparedDagChild::Local { run, .. } = item {
            cancel_unspawned_local_run(db, run, base_cwd).await;
        }
    }
}

async fn cancel_unspawned_local_run(db: &ServerDb, run: &AgentRunRecord, base_cwd: &Path) {
    let _ = finish_agent_run_for_attempt(
        db.pool(),
        &run.run_id,
        Some(run.attempt_count),
        RunStatus::Cancelled,
        "Aborted before DAG fan-out commit",
    )
    .await;
    if run.isolation_mode == RunIsolationMode::Worktree
        && let Some(wt) = run.worktree_path.as_deref()
    {
        let hints = [base_cwd.to_path_buf()];
        let _ = cleanup_worktree_with_hints(Path::new(wt), &hints, true, true).await;
    }
}

fn spawn_remote_dag_child(
    coord: DurableRunCoordinator,
    db: ServerDb,
    peer: crate::fleet_store::FleetPeerRecord,
    child_id: String,
    spec: DagChildLaunchSpec,
    next_hop: u8,
) {
    tokio::spawn(async move {
        let mut delegate_args = json!({
            "agent_id": spec.agent_id,
            "prompt": spec.prompt,
            "title": spec.title,
            "wait": true,
            "timeout_secs": REMOTE_CHILD_TIMEOUT.as_secs()
        });
        if let Some(cwd) = &spec.cwd
            && let Some(obj) = delegate_args.as_object_mut()
        {
            obj.insert("cwd".to_owned(), json!(cwd));
        }
        match peer_call_mcp_tool(
            &peer,
            "delegate_prompt",
            &delegate_args,
            next_hop,
            REMOTE_CHILD_TIMEOUT,
        )
        .await
        {
            Ok(raw_json) => {
                let parsed = serde_json::from_str::<Value>(&raw_json).ok();
                let reply = parsed
                    .as_ref()
                    .and_then(|v| v.get("reply"))
                    .and_then(Value::as_str)
                    .unwrap_or(&raw_json);
                on_child_run_settled(
                    &coord,
                    &db,
                    &child_id,
                    RunStatus::Completed,
                    Some(&format!("Remote child on `{}` completed", peer.name)),
                    Some(reply),
                    spec.blackboard_key.as_deref(),
                )
                .await;
            }
            Err(err) => {
                on_child_run_settled(
                    &coord,
                    &db,
                    &child_id,
                    RunStatus::Failed,
                    Some(&err),
                    None,
                    spec.blackboard_key.as_deref(),
                )
                .await;
            }
        }
    });
}

async fn resolve_peer_by_name_or_id(
    db: &ServerDb,
    mesh: Option<&crate::mesh_registry::MeshRegistry>,
    host: &str,
) -> Result<FleetPeerRecord, String> {
    let target = host.trim();
    let manual = list_fleet_peers(db.pool())
        .await
        .map_err(|e| format!("failed listing fleet peers: {e}"))?;
    let mesh_peers = match mesh {
        Some(m) => m.cached_peers().await,
        None => Vec::new(),
    };
    let self_id = current_host_identity().host_id;
    let effective = crate::mesh_merge::merge_effective_peers(manual, &mesh_peers, &self_id, true);
    crate::mesh_merge::find_effective_peer(effective, target)
        .filter(|p| p.enabled)
        .ok_or_else(|| format!("unknown or disabled fleet peer `{target}`"))
}
