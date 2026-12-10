//! Asynchronous per-leg executor for Cross-OS Build/Verify Matrix runs.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json};

use crate::auth::{AuthPrincipal, RequestAuth};
use crate::fleet_aggregate::effective_self_identity;
use crate::fleet_matrix::{ResolvedMatrixHost, collect_matrix_hosts, select_host_for_leg};
use crate::fleet_matrix_exec::{
    execute_local_matrix_command, pull_and_verify_matrix_artifact, run_remote_matrix_command,
};
use crate::fleet_matrix_types::{
    DEFAULT_MATRIX_TIMEOUT_SECS, MAX_MATRIX_ARTIFACTS_PER_LEG, MAX_MATRIX_LEGS,
    MAX_MATRIX_TIMEOUT_SECS, MatrixExecRequest, MatrixLegResult, MatrixLegSpec, MatrixLegStatus,
    MatrixRunRequest, MatrixRunSnapshot,
};
use crate::fleet_sessions_types::{CreateSessionRequest, CreateSessionResponse};
use crate::fleet_store::{FleetPeerRecord, now_epoch_secs};
use crate::fleet_teleport::teleport_worktree_locally;
use crate::fleet_teleport_client::{
    cleanup_remote_worktree, create_remote_session_and_draft, extract_json_error,
    teleport_worktree_to_peer,
};
use crate::host_identity::generate_host_id;
use crate::host_manifest::build_host_manifest;
use crate::server::RouterState;
use crate::session_create::create_session_handler;
use crate::worktree_teleport_pack::{SourceRepoInfo, inspect_source_repo};
use crate::worktree_teleport_receive::cleanup_teleported_worktree;
use crate::worktree_teleport_types::sanitize_teleport_slug;
static ACTIVE_MATRIX_SLOTS: std::sync::LazyLock<Arc<tokio::sync::Semaphore>> =
    std::sync::LazyLock::new(|| Arc::new(tokio::sync::Semaphore::new(4)));

/// Validates and starts an asynchronous cross-OS matrix verification run, returning its initial snapshot.
#[allow(clippy::too_many_lines)]
pub(crate) async fn launch_matrix_run(
    state: RouterState,
    auth: AuthPrincipal,
    req: MatrixRunRequest,
    hop: u8,
) -> Result<MatrixRunSnapshot, (StatusCode, String)> {
    if req.legs.is_empty() || req.legs.len() > MAX_MATRIX_LEGS {
        return Err((
            StatusCode::BAD_REQUEST,
            format!("legs must contain 1..={MAX_MATRIX_LEGS} targets"),
        ));
    }
    let source_cwd = PathBuf::from(req.cwd.trim());
    if !source_cwd.is_absolute() || !source_cwd.is_dir() {
        return Err((
            StatusCode::BAD_REQUEST,
            "cwd must be an existing absolute directory".to_owned(),
        ));
    }
    let repo = inspect_source_repo(&source_cwd)
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    let hosts = collect_matrix_hosts(&state, &auth, Some(&repo.repo_key)).await;

    let mut plan: Vec<(MatrixLegResult, MatrixLegSpec, ResolvedMatrixHost)> = Vec::new();
    for (idx, leg_spec) in req.legs.into_iter().enumerate() {
        let has_cmd = leg_spec
            .command
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        let has_prompt = leg_spec
            .prompt
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        if has_cmd == has_prompt {
            return Err((
                StatusCode::BAD_REQUEST,
                format!(
                    "leg {} must specify exactly one of `command` or `prompt`",
                    idx + 1
                ),
            ));
        }
        let resolved = select_host_for_leg(&leg_spec, &hosts)
            .map_err(|e| (StatusCode::BAD_REQUEST, e))?
            .clone();
        let leg_id = format!("leg-{}", idx + 1);
        let label = leg_spec
            .label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map_or_else(
                || {
                    format!(
                        "{} ({}/{})",
                        resolved.target.host_name, resolved.target.os, resolved.target.arch
                    )
                },
                str::to_owned,
            );
        let leg_result = MatrixLegResult {
            leg_id,
            label,
            host_id: resolved.target.host_id.clone(),
            host_name: resolved.target.host_name.clone(),
            host_web_url: resolved.target.host_web_url.clone(),
            is_self: resolved.target.is_self,
            os: resolved.target.os.clone(),
            arch: resolved.target.arch.clone(),
            mode: if has_cmd { "command" } else { "prompt" }.to_owned(),
            command: leg_spec.command.clone(),
            prompt: leg_spec.prompt.clone(),
            status: MatrixLegStatus::Queued,
            exit_code: None,
            timed_out: false,
            duration_ms: 0,
            stdout_tail: String::new(),
            stderr_tail: String::new(),
            error: None,
            worktree_path: None,
            worktree_cleaned: false,
            branch: None,
            bundle_bytes: 0,
            artifacts: Vec::new(),
            session_id: None,
            agent_id: leg_spec.agent_id.clone(),
        };
        plan.push((leg_result, leg_spec, resolved));
    }

    let Ok(run_permit) = Arc::clone(&ACTIVE_MATRIX_SLOTS).try_acquire_owned() else {
        return Err((
            StatusCode::TOO_MANY_REQUESTS,
            "too many concurrent matrix runs in progress (max 4)".to_owned(),
        ));
    };
    let run_permit = Arc::new(run_permit);

    let matrix_id = format!("mtx-{}", sanitize_teleport_slug(&generate_host_id()[..12]));
    let snapshot = MatrixRunSnapshot {
        matrix_id: matrix_id.clone(),
        repo_name: repo.repo_name.clone(),
        branch: repo.branch.clone(),
        head_sha: repo.head_sha.clone(),
        cwd: source_cwd.to_string_lossy().into_owned(),
        status: "running".to_owned(),
        created_at: now_epoch_secs(),
        finished_at: None,
        legs: plan.iter().map(|(r, _, _)| r.clone()).collect(),
    };
    state.matrix_runs.insert(snapshot.clone());
    let timeout_secs = req
        .timeout_secs
        .unwrap_or(DEFAULT_MATRIX_TIMEOUT_SECS)
        .clamp(5, MAX_MATRIX_TIMEOUT_SECS);
    let include_wip = req.include_wip;
    let keep_worktree = req.keep_worktree;
    let self_host_id = effective_self_identity(&state).host_id;
    let repo = Arc::new(repo);
    let origin_cwd = Arc::new(source_cwd);

    for (leg_res, leg_spec, resolved) in plan {
        let state_c = state.clone();
        let auth_c = auth.clone();
        let repo_c = Arc::clone(&repo);
        let origin_c = Arc::clone(&origin_cwd);
        let permit_c = Arc::clone(&run_permit);
        let mid = matrix_id.clone();
        let lid = leg_res.leg_id.clone();
        let self_hid = self_host_id.clone();
        tokio::spawn(async move {
            let _held_permit = permit_c;
            execute_single_matrix_leg(
                state_c,
                auth_c,
                mid,
                lid,
                leg_spec,
                resolved,
                &repo_c,
                &origin_c,
                &self_hid,
                include_wip,
                keep_worktree,
                timeout_secs,
                hop + 1,
            )
            .await;
        });
    }
    Ok(snapshot)
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
async fn execute_single_matrix_leg(
    state: RouterState,
    auth: AuthPrincipal,
    matrix_id: String,
    leg_id: String,
    spec: MatrixLegSpec,
    resolved: ResolvedMatrixHost,
    repo: &SourceRepoInfo,
    origin_cwd: &Path,
    self_host_id: &str,
    include_wip: bool,
    keep_worktree: bool,
    timeout_secs: u64,
    next_hop: u8,
) {
    state.matrix_runs.update_leg(&matrix_id, &leg_id, |l| {
        l.status = MatrixLegStatus::Teleporting;
    });

    let branch_hint = format!("mtx-{}", sanitize_teleport_slug(&repo.branch));
    let teleport_res = if let Some(peer) = &resolved.peer {
        teleport_worktree_to_peer(
            peer,
            self_host_id,
            repo,
            None,
            include_wip,
            false,
            Some(&branch_hint),
            next_hop,
        )
        .await
    } else {
        let manifest = build_host_manifest(&state, &auth).await;
        teleport_worktree_locally(
            &manifest.repos,
            repo,
            repo.repo_root.to_str(),
            include_wip,
            false,
            &branch_hint,
        )
        .await
    };

    let (received, bundle_bytes) = match teleport_res {
        Ok(pair) => pair,
        Err(err) => {
            state.matrix_runs.update_leg(&matrix_id, &leg_id, |l| {
                l.status = MatrixLegStatus::Failed;
                l.error = Some(format!("worktree teleport failed: {err}"));
            });
            return;
        }
    };

    state.matrix_runs.update_leg(&matrix_id, &leg_id, |l| {
        l.status = MatrixLegStatus::Running;
        l.worktree_path = Some(received.worktree_path.clone());
        l.branch = Some(received.branch.clone());
        l.bundle_bytes = bundle_bytes;
    });

    if let Some(cmd) = spec
        .command
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let exec_req = MatrixExecRequest {
            worktree_path: received.worktree_path.clone(),
            command: cmd.to_owned(),
            timeout_secs,
            artifact_paths: spec
                .artifact_paths
                .into_iter()
                .take(MAX_MATRIX_ARTIFACTS_PER_LEG)
                .collect(),
        };
        let exec_outcome = if let Some(peer) = &resolved.peer {
            run_remote_matrix_command(peer, self_host_id, &exec_req, next_hop).await
        } else {
            execute_local_matrix_command(&exec_req).await
        };

        match exec_outcome {
            Ok(exec) => {
                let mut pulled = Vec::new();
                for digest in &exec.artifacts {
                    pulled.push(
                        pull_and_verify_matrix_artifact(
                            origin_cwd,
                            &matrix_id,
                            &leg_id,
                            &resolved.target.host_name,
                            resolved.peer.as_ref(),
                            self_host_id,
                            &received.worktree_path,
                            digest,
                            next_hop,
                        )
                        .await,
                    );
                }
                let all_artifacts_ok = pulled.iter().all(|a| a.verified);
                let passed = !exec.timed_out && exec.exit_code == Some(0) && all_artifacts_ok;
                let mut cleaned = false;
                if passed && !keep_worktree {
                    let clean_res = if let Some(peer) = &resolved.peer {
                        cleanup_remote_worktree(
                            peer,
                            self_host_id,
                            &received.worktree_path,
                            true,
                            next_hop,
                        )
                        .await
                    } else {
                        cleanup_teleported_worktree(Path::new(&received.worktree_path), true)
                            .await
                            .map_err(|e| anyhow::anyhow!("{e}"))
                    };
                    cleaned = clean_res.is_ok();
                }
                state.matrix_runs.update_leg(&matrix_id, &leg_id, |l| {
                    l.status = if passed {
                        MatrixLegStatus::Passed
                    } else {
                        MatrixLegStatus::Failed
                    };
                    l.exit_code = exec.exit_code;
                    l.timed_out = exec.timed_out;
                    l.duration_ms = exec.duration_ms;
                    l.stdout_tail = exec.stdout_tail;
                    l.stderr_tail = exec.stderr_tail;
                    l.artifacts = pulled;
                    l.worktree_cleaned = cleaned;
                    if !passed && l.error.is_none() {
                        l.error = Some(if exec.timed_out {
                            format!("timed out after {timeout_secs}s")
                        } else if !all_artifacts_ok {
                            "one or more requested build artifacts failed verification".to_owned()
                        } else {
                            format!("exited with code {:?}", exec.exit_code)
                        });
                    }
                });
            }
            Err(err) => {
                state.matrix_runs.update_leg(&matrix_id, &leg_id, |l| {
                    l.status = MatrixLegStatus::Failed;
                    l.error = Some(err.to_string());
                });
            }
        }
        return;
    }

    if let Some(prompt) = spec
        .prompt
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let session_res = create_prompt_leg_session(
            &state,
            &auth,
            resolved.peer.as_ref(),
            self_host_id,
            &received.worktree_path,
            spec.agent_id.as_deref(),
            prompt,
        )
        .await;
        match session_res {
            Ok((sid, aid)) => {
                state.matrix_runs.update_leg(&matrix_id, &leg_id, |l| {
                    l.status = MatrixLegStatus::Passed;
                    l.session_id = Some(sid);
                    l.agent_id = Some(aid);
                    l.stdout_tail = format!("Prepared agent session in {}", received.worktree_path);
                });
            }
            Err(err) => {
                state.matrix_runs.update_leg(&matrix_id, &leg_id, |l| {
                    l.status = MatrixLegStatus::Failed;
                    l.error = Some(err);
                });
            }
        }
    }
}

async fn create_prompt_leg_session(
    state: &RouterState,
    auth: &AuthPrincipal,
    peer: Option<&FleetPeerRecord>,
    self_host_id: &str,
    worktree_path: &str,
    agent_id: Option<&str>,
    prompt: &str,
) -> Result<(String, String), String> {
    if let Some(peer) = peer {
        let (created, _) =
            create_remote_session_and_draft(peer, self_host_id, worktree_path, agent_id, prompt)
                .await
                .map_err(|e| e.to_string())?;
        return Ok((created.session_id, created.agent_id));
    }

    let resp = create_session_handler(
        State(state.clone()),
        RequestAuth(auth.clone()),
        Json(CreateSessionRequest {
            agent_id: agent_id.map(str::to_owned),
            cwd: Some(worktree_path.to_owned()),
            title: None,
        }),
    )
    .await
    .into_response();
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 64 * 1024)
        .await
        .unwrap_or_default();
    if !status.is_success() {
        return Err(extract_json_error(&bytes).unwrap_or_else(|| format!("HTTP {status}")));
    }
    let created: CreateSessionResponse =
        serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    let _ = state.handoff_drafts.insert(
        created.session_id.clone(),
        Some(created.agent_id.clone()),
        prompt.to_owned(),
    );
    Ok((created.session_id, created.agent_id))
}
