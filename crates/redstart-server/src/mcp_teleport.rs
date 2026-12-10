//! MCP tool definitions and handlers for Peer-to-Peer Worktree Teleport (`teleport_worktree`)
//! and human-approval-gated Cross-OS Build/Verify Matrix (`run_matrix_verify`).

use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use crate::fleet_matrix::resolve_mcp_matrix_target;
use crate::fleet_matrix_exec::{
    execute_local_matrix_command, pull_and_verify_matrix_artifact, run_remote_matrix_command,
};
use crate::fleet_matrix_types::{
    DEFAULT_MATRIX_TIMEOUT_SECS, MAX_MATRIX_ARTIFACTS_PER_LEG, MAX_MATRIX_LEGS,
    MAX_MATRIX_TIMEOUT_SECS, MatrixExecRequest, MatrixLegSpec,
};
use crate::fleet_store::now_epoch_secs;
use crate::fleet_teleport::teleport_worktree_locally;
use crate::fleet_teleport_client::{
    build_teleport_handoff_prompt, cleanup_remote_worktree, teleport_worktree_to_peer,
};
use crate::host_identity::{current_host_identity, generate_host_id};
use crate::mcp::McpContext;
use crate::mcp_fleet::{is_local_host_target, resolve_enabled_fleet_peer};
use crate::mcp_ops::{
    PendingHumanOpPublic, PendingOpGuard, broadcast_op_resolved, broadcast_phone_op,
};
use crate::run_dag::{DagChildLaunchSpec, DagFanoutRequest, fanout_durable_dag};
use crate::run_store::get_agent_run;
use crate::run_types::DagJoinPolicy;
use crate::worktree_teleport_pack::inspect_source_repo;
use crate::worktree_teleport_receive::cleanup_teleported_worktree;
use crate::worktree_teleport_types::sanitize_teleport_slug;

const MATRIX_APPROVAL_TIMEOUT: Duration = Duration::from_secs(120);

/// MCP handler for `teleport_worktree`.
pub async fn handle_teleport_worktree(
    args: &Value,
    cwd: &Path,
    ctx: &McpContext<'_>,
) -> Result<String, String> {
    if ctx.fleet_hop >= 1 {
        return Err("teleport_worktree cannot be forwarded across multiple hops".to_owned());
    }
    let host = args
        .get("host")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing required `host` parameter".to_owned())?;
    let include_wip = args
        .get("include_wip")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let include_checkpoints = args
        .get("include_checkpoints")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let dest_repo_path = args
        .get("dest_repo_path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let branch_hint = args
        .get("branch_hint")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if is_local_host_target(host) {
        return Err("target host is the local host; pass a remote sibling host name".to_owned());
    }
    let peer = resolve_enabled_fleet_peer(host, ctx).await?;
    let repo = inspect_source_repo(cwd).await.map_err(|e| e.to_string())?;
    let self_id = current_host_identity();
    let (received, bundle_bytes) = teleport_worktree_to_peer(
        &peer,
        &self_id.host_id,
        &repo,
        dest_repo_path,
        include_wip,
        include_checkpoints,
        branch_hint,
        ctx.fleet_hop + 1,
    )
    .await
    .map_err(|e| e.to_string())?;

    let handoff = build_teleport_handoff_prompt(
        ctx.db,
        &self_id.host_name,
        &repo,
        ctx.correlation.as_ref().map(|c| c.session_id.as_str()),
        &received,
    )
    .await;

    serde_json::to_string_pretty(&json!({
        "ok": true,
        "host_name": peer.name,
        "host_id": peer.host_id.unwrap_or(peer.id),
        "worktree_path": received.worktree_path,
        "dest_repo_path": received.dest_repo_path,
        "branch": received.branch,
        "head_sha": received.head_sha,
        "wip_applied": received.wip_applied,
        "imported_checkpoints": received.imported_checkpoints,
        "bundle_bytes": bundle_bytes,
        "files_changed_summary": received.files_changed_summary,
        "handoff_summary": handoff,
    }))
    .map_err(|e| e.to_string())
}

/// MCP handler for `run_matrix_verify` (human-approval gated for shell commands; supports DAG prompt legs).
#[allow(clippy::too_many_lines)]
pub async fn handle_run_matrix_verify(
    args: &Value,
    cwd: &Path,
    ctx: &McpContext<'_>,
) -> Result<String, String> {
    if ctx.fleet_hop >= 1 {
        return Err("run_matrix_verify cannot be forwarded across multiple hops".to_owned());
    }
    let legs_val = args
        .get("legs")
        .and_then(Value::as_array)
        .ok_or_else(|| "missing required `legs` array".to_owned())?;
    if legs_val.is_empty() || legs_val.len() > MAX_MATRIX_LEGS {
        return Err(format!("`legs` must contain 1..={MAX_MATRIX_LEGS} entries"));
    }

    let include_wip = args
        .get("include_wip")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let keep_worktree = args
        .get("keep_worktree")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let timeout_secs = args
        .get("timeout_secs")
        .and_then(Value::as_u64)
        .unwrap_or(DEFAULT_MATRIX_TIMEOUT_SECS)
        .clamp(5, MAX_MATRIX_TIMEOUT_SECS);
    let reason = args
        .get("reason")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Cross-OS build/test verification across teleported worktrees");

    let mut legs: Vec<MatrixLegSpec> = Vec::with_capacity(legs_val.len());
    for (idx, item) in legs_val.iter().enumerate() {
        let spec = MatrixLegSpec {
            host: item.get("host").and_then(Value::as_str).map(str::to_owned),
            os: item.get("os").and_then(Value::as_str).map(str::to_owned),
            arch: item.get("arch").and_then(Value::as_str).map(str::to_owned),
            command: item
                .get("command")
                .and_then(Value::as_str)
                .map(str::to_owned),
            prompt: item
                .get("prompt")
                .and_then(Value::as_str)
                .map(str::to_owned),
            agent_id: item.get("agent").and_then(Value::as_str).map(str::to_owned),
            artifact_paths: item
                .get("artifact_paths")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .take(MAX_MATRIX_ARTIFACTS_PER_LEG)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default(),
            label: item.get("label").and_then(Value::as_str).map(str::to_owned),
        };
        let has_cmd = spec
            .command
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        let has_prompt = spec.prompt.as_deref().is_some_and(|s| !s.trim().is_empty());
        if has_cmd == has_prompt {
            return Err(format!(
                "leg {} must specify exactly one of `command` or `prompt`",
                idx + 1
            ));
        }
        legs.push(spec);
    }

    let repo = inspect_source_repo(cwd).await.map_err(|e| e.to_string())?;
    let self_id = current_host_identity();
    let mesh_peers = match ctx.mesh {
        Some(m) => m.cached_peers().await,
        None => Vec::new(),
    };

    // Resolve each leg's target host (self or enabled peer) before requesting approval.
    let mut resolved_targets = Vec::with_capacity(legs.len());
    for spec in &legs {
        let resolved = resolve_mcp_matrix_target(spec, ctx, &mesh_peers).await?;
        resolved_targets.push(resolved);
    }

    // Security invariant: any shell command leg invoked by an agent via MCP requires explicit
    // human Approve/Deny confirmation listing every (host, command) before executing.
    let cmd_preview_lines: Vec<String> = legs
        .iter()
        .zip(resolved_targets.iter())
        .filter_map(|(spec, (host_name, _))| {
            spec.command
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|cmd| format!("[{host_name}] {cmd}"))
        })
        .collect();

    if !cmd_preview_lines.is_empty() {
        let store = ctx.pending_ops.ok_or_else(|| {
            "human approval store unavailable for matrix command execution".to_owned()
        })?;
        let now = now_epoch_secs();
        let expires_at =
            now.saturating_add(i64::try_from(MATRIX_APPROVAL_TIMEOUT.as_secs()).unwrap_or(120));
        let preview = cmd_preview_lines.join("\n");
        let draft = PendingHumanOpPublic {
            id: String::new(),
            kind: "homelab_op".to_owned(),
            input_kind: None,
            title: format!(
                "Approve Matrix Verify ({} host{})",
                cmd_preview_lines.len(),
                if cmd_preview_lines.len() == 1 {
                    ""
                } else {
                    "s"
                }
            ),
            prompt: reason.to_owned(),
            options: Vec::new(),
            op: Some("matrix_verify".to_owned()),
            target: Some(repo.repo_name.clone()),
            scope: Some("fleet".to_owned()),
            reason: Some(reason.to_owned()),
            command_preview: Some(preview.clone()),
            host_name: self_id.host_name.clone(),
            created_at: now,
            expires_at,
        };
        let (public, rx) = store.register_with_timeout(draft, MATRIX_APPROVAL_TIMEOUT)?;
        let mut guard = PendingOpGuard::new(store, ctx.phone_action_tx, public.id.clone());
        broadcast_phone_op(ctx, "homelab_op_approval", &public);

        let approved = if let Ok(Ok(resp)) = tokio::time::timeout(MATRIX_APPROVAL_TIMEOUT, rx).await
        {
            guard.disarm();
            broadcast_op_resolved(ctx, &public.id);
            Some(resp.approved)
        } else {
            drop(guard);
            None
        };
        match approved {
            None => {
                return serde_json::to_string_pretty(&json!({
                    "status": "timed_out",
                    "executed": false,
                    "command_preview": preview,
                }))
                .map_err(|e| e.to_string());
            }
            Some(false) => {
                return serde_json::to_string_pretty(&json!({
                    "status": "denied",
                    "executed": false,
                    "command_preview": preview,
                }))
                .map_err(|e| e.to_string());
            }
            Some(true) => {}
        }
    }

    let has_prompt_legs = legs.iter().any(|l| {
        l.command.as_deref().map_or("", str::trim).is_empty()
            && !l.prompt.as_deref().map_or("", str::trim).is_empty()
    });
    let dag_parent = if has_prompt_legs {
        let waits = ctx
            .waits
            .ok_or_else(|| "durable DAG coordinator unavailable for prompt legs".to_owned())?;
        let db = ctx
            .db
            .ok_or_else(|| "database unavailable for prompt legs".to_owned())?;
        let corr = ctx
            .correlation
            .as_ref()
            .ok_or_else(|| "active run context required for prompt legs".to_owned())?;
        let parent = get_agent_run(db.pool(), &corr.run_id)
            .await
            .map_err(|e| format!("failed loading parent run: {e}"))?
            .ok_or_else(|| "parent run not found for prompt legs".to_owned())?;
        Some((waits, db, parent))
    } else {
        None
    };

    let matrix_id = format!("mtx-{}", sanitize_teleport_slug(&generate_host_id()[..12]));
    let default_agent = ctx
        .registry
        .map_or_else(|| "default".to_owned(), |r| r.default_id().to_owned());
    let repo_arc = std::sync::Arc::new(repo);
    let origin_cwd = cwd.to_path_buf();
    let self_host_id = self_id.host_id.clone();
    let next_hop = ctx.fleet_hop + 1;
    let mut set = tokio::task::JoinSet::new();

    for (idx, (spec, (host_name, peer_opt))) in legs.into_iter().zip(resolved_targets).enumerate() {
        let (repo_c, origin_c, mid, origin_hid, def_agent) = (
            std::sync::Arc::clone(&repo_arc),
            origin_cwd.clone(),
            matrix_id.clone(),
            self_host_id.clone(),
            default_agent.clone(),
        );
        set.spawn(async move {
            let leg_id = format!("leg-{}", idx + 1);
            let branch_hint = format!("mtx-{}", sanitize_teleport_slug(&repo_c.branch));
            let tp = if let Some(peer) = &peer_opt {
                teleport_worktree_to_peer(peer, &origin_hid, &repo_c, None, include_wip, false, Some(&branch_hint), next_hop).await
            } else {
                teleport_worktree_locally(&[], &repo_c, repo_c.repo_root.to_str(), include_wip, false, &branch_hint).await
            };
            let received = match tp {
                Ok((r, _)) => r,
                Err(err) => return (idx, Some(json!({"leg": idx + 1, "host": host_name, "passed": false, "error": format!("teleport failed: {err}")})), None),
            };
            if let Some(cmd) = spec.command.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                let exec_req = MatrixExecRequest {
                    worktree_path: received.worktree_path.clone(),
                    command: cmd.to_owned(),
                    timeout_secs,
                    artifact_paths: spec.artifact_paths,
                };
                let exec = match if let Some(peer) = &peer_opt {
                    run_remote_matrix_command(peer, &origin_hid, &exec_req, next_hop).await
                } else {
                    execute_local_matrix_command(&exec_req).await
                } {
                    Ok(e) => e,
                    Err(err) => return (idx, Some(json!({"leg": idx + 1, "host": host_name, "command": cmd, "passed": false, "error": err.to_string(), "worktree_path": received.worktree_path, "worktree_cleaned": false})), None),
                };
                let mut artifacts = Vec::new();
                for d in &exec.artifacts {
                    artifacts.push(pull_and_verify_matrix_artifact(&origin_c, &mid, &leg_id, &host_name, peer_opt.as_ref(), &origin_hid, &received.worktree_path, d, next_hop).await);
                }
                let passed = !exec.timed_out && exec.exit_code == Some(0) && artifacts.iter().all(|a| a.verified);
                let cleaned = if passed && !keep_worktree {
                    if let Some(peer) = &peer_opt {
                        cleanup_remote_worktree(peer, &origin_hid, &received.worktree_path, true, next_hop).await.is_ok()
                    } else {
                        cleanup_teleported_worktree(Path::new(&received.worktree_path), true).await.is_ok()
                    }
                } else {
                    false
                };
                return (idx, Some(json!({
                    "leg": idx + 1, "host": host_name, "command": cmd, "passed": passed,
                    "exit_code": exec.exit_code, "timed_out": exec.timed_out, "duration_ms": exec.duration_ms,
                    "stdout_tail": exec.stdout_tail, "stderr_tail": exec.stderr_tail,
                    "worktree_path": received.worktree_path, "worktree_cleaned": cleaned, "artifacts": artifacts,
                })), None);
            }
            if let Some(prompt) = spec.prompt.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                let wt_note = format!("Work inside teleported worktree `{}` (branch `{}`).\n\n{}", received.worktree_path, received.branch, prompt);
                return (idx, None, Some(DagChildLaunchSpec {
                    agent_id: spec.agent_id.clone().unwrap_or(def_agent),
                    host: peer_opt.map(|p| p.name),
                    role: Some(format!("matrix-{host_name}")),
                    prompt: wt_note,
                    title: Some(spec.label.unwrap_or_else(|| format!("Matrix verify ({host_name})"))),
                    cwd: Some(received.worktree_path),
                    isolate_worktree: false, branch: None, base_ref: None,
                    blackboard_key: Some(format!("matrix/{mid}/leg-{}", idx + 1)),
                }));
            }
            (idx, None, None)
        });
    }

    let mut ordered = Vec::new();
    while let Some(Ok(item)) = set.join_next().await {
        ordered.push(item);
    }
    ordered.sort_by_key(|(idx, _, _)| *idx);
    let (mut command_results, mut dag_children) = (Vec::new(), Vec::new());
    for (_, cmd_res, dag_child) in ordered {
        if let Some(v) = cmd_res {
            command_results.push(v);
        }
        if let Some(c) = dag_child {
            dag_children.push(c);
        }
    }
    let dag_summary = if !dag_children.is_empty()
        && let Some((waits, db, parent)) = dag_parent
    {
        Some(
            fanout_durable_dag(
                waits,
                db,
                ctx.mesh,
                &parent,
                DagFanoutRequest {
                    join_policy: DagJoinPolicy::All,
                    quorum_count: None,
                    blackboard_prefix: Some(format!("matrix/{matrix_id}")),
                    cwd: cwd.to_path_buf(),
                    fleet_hop: ctx.fleet_hop,
                    children: dag_children,
                },
            )
            .await?,
        )
    } else {
        None
    };
    serde_json::to_string_pretty(&json!({
        "matrix_id": matrix_id, "repo": repo_arc.repo_name, "branch": repo_arc.branch,
        "head_sha": repo_arc.head_sha, "command_results": command_results, "dag_fanout": dag_summary,
    })).map_err(|e| e.to_string())
}
