//! Background execution, resume prompt synthesis, and workspace-overlap guards for durable runs.

use std::fmt::Write as _;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use crate::db::ServerDb;
use crate::git_worktree_parse::resolve_path_best_effort;
use crate::indexer_state::broadcast_attention_changed;
use crate::registry::AgentRegistry;
use crate::run_checkpoints::resolve_git_repo_root;
use crate::run_coord::DurableRunCoordinator;
use crate::run_store::{AgentRunRecord, RunStatus, finish_agent_run_for_attempt};
use crate::scheduler_rpc::{
    PromptCollectError, SessionLoadPolicy, prepare_agent_session, start_agent_prompt,
};

const RECOVERY_PROMPT_TIMEOUT: Duration = Duration::from_mins(20);
const AGENT_READY_TIMEOUT: Duration = Duration::from_secs(10);
static RECOVERY_SEQ: AtomicU64 = AtomicU64::new(1);

pub(crate) fn next_recovery_seq() -> u64 {
    RECOVERY_SEQ.fetch_add(1, Ordering::Relaxed)
}

/// Builds a host-internal JSON-RPC ID prefix for durable background run execution that is
/// guaranteed to match `RESERVED_HOST_RPC_PREFIXES` (`rs-run-`).
#[must_use]
pub(crate) fn run_exec_rpc_prefix(run_id: &str, seq: u64) -> String {
    format!("rs-run-{run_id}-{seq}")
}

pub(crate) fn spawn_run_execution(
    coord: DurableRunCoordinator,
    db: ServerDb,
    run: AgentRunRecord,
    prompt: String,
) {
    tokio::spawn(async move {
        execute_durable_run(coord, db, run, prompt).await;
    });
}

async fn execute_durable_run(
    coord: DurableRunCoordinator,
    db: ServerDb,
    run: AgentRunRecord,
    prompt: String,
) {
    let Some(agent) = coord.registry.get_or_spawn(&run.agent_id) else {
        let _ = finish_agent_run_for_attempt(
            db.pool(),
            &run.run_id,
            Some(run.attempt_count),
            RunStatus::Failed,
            &format!("Agent `{}` unavailable", run.agent_id),
        )
        .await;
        broadcast_attention_changed(
            &coord.phone_action_tx,
            Some(&run.agent_id),
            Some(&run.session_id),
        );
        return;
    };
    if !agent.wait_until_running(AGENT_READY_TIMEOUT).await {
        coord
            .on_run_interrupted(
                &db,
                &run.run_id,
                Some(run.attempt_count),
                "Agent process did not become ready",
                false,
            )
            .await;
        return;
    }
    let seq = next_recovery_seq();
    let prefix = run_exec_rpc_prefix(&run.run_id, seq);
    let existing_sid = (!run.session_id.starts_with("pending-")).then_some(run.session_id.as_str());
    let prepared = match prepare_agent_session(
        &agent,
        existing_sid,
        &run.cwd,
        &prefix,
        SessionLoadPolicy::FallbackToNew,
    )
    .await
    {
        Ok(p) => p,
        Err(err) => {
            coord
                .on_run_interrupted(
                    &db,
                    &run.run_id,
                    Some(run.attempt_count),
                    &format!("Failed preparing session: {err}"),
                    false,
                )
                .await;
            return;
        }
    };

    let actual_sid = prepared.session_id.clone();
    if actual_sid != run.session_id {
        let _ = sqlx::query(
            "UPDATE agent_runs SET session_id = ? WHERE run_id = ? AND status = 'running' AND attempt_count = ?",
        )
        .bind(&actual_sid)
        .bind(&run.run_id)
        .bind(run.attempt_count)
        .execute(db.pool())
        .await;
    }
    let _ = db
        .upsert_meta(
            &actual_sid,
            None,
            Some(false),
            run.title.as_deref(),
            Some(&run.cwd),
        )
        .await;

    match start_agent_prompt(&agent, prepared, &prompt, &prefix).await {
        Ok(started) => collect_and_finalize_run(&coord, &db, &run, started).await,
        Err(err) => {
            coord
                .on_run_interrupted(
                    &db,
                    &run.run_id,
                    Some(run.attempt_count),
                    &format!("Failed dispatching prompt: {err}"),
                    false,
                )
                .await;
        }
    }
}

async fn collect_and_finalize_run(
    coord: &DurableRunCoordinator,
    db: &ServerDb,
    run: &AgentRunRecord,
    started: crate::scheduler_rpc::StartedAgentPrompt,
) {
    match started
        .collect_detailed(RECOVERY_PROMPT_TIMEOUT, 2000)
        .await
    {
        Ok(collected) => {
            let is_cancelled = collected.stop_reason.as_deref().is_some_and(|r| {
                r.eq_ignore_ascii_case("cancelled") || r.eq_ignore_ascii_case("canceled")
            });
            let (status, summary) = if is_cancelled {
                (RunStatus::Cancelled, "Run cancelled")
            } else {
                (RunStatus::Completed, "Run completed")
            };
            coord
                .finish_run(
                    db,
                    &run.run_id,
                    Some(run.attempt_count),
                    &run.cwd,
                    status,
                    summary,
                )
                .await;
        }
        Err(PromptCollectError::Rpc(err)) => {
            coord
                .finish_run(
                    db,
                    &run.run_id,
                    Some(run.attempt_count),
                    &run.cwd,
                    RunStatus::Failed,
                    &err,
                )
                .await;
        }
        Err(PromptCollectError::ChildRestarted) => {
            coord
                .on_run_interrupted(
                    db,
                    &run.run_id,
                    Some(run.attempt_count),
                    "ACP agent process exited unexpectedly",
                    true,
                )
                .await;
        }
        Err(PromptCollectError::Other(err)) => {
            coord
                .on_run_interrupted(
                    db,
                    &run.run_id,
                    Some(run.attempt_count),
                    &format!("Run interrupted: {err}"),
                    false,
                )
                .await;
        }
    }
}

pub(crate) fn build_resume_prompt(run: &AgentRunRecord) -> String {
    let mut out = String::from(
        "[Redstart Durable Run Recovery] The previous turn was interrupted before completion. Continue from the current workspace state.\n",
    );
    if let Some(ref tool) = run.last_tool_title {
        let _ = writeln!(out, "- Last tool step: {tool}");
    }
    if let Some(ref plan) = run.last_plan_step {
        let _ = writeln!(out, "- Last plan step: {plan}");
    }
    if let Some(ref diff) = run.diff_summary {
        let _ = writeln!(out, "- Working tree diff since turn start: {diff}");
    }
    out.push_str("\nOriginal request:\n");
    out.push_str(&run.prompt_text);
    out
}

async fn paths_share_workspace(turn_cwd: &str, canon_target: &Path, target_root: &Path) -> bool {
    let trimmed = turn_cwd.trim();
    if trimmed.is_empty() {
        return false;
    }
    let turn_canon = resolve_path_best_effort(Path::new(trimmed));
    if turn_canon.starts_with(target_root)
        || target_root.starts_with(&turn_canon)
        || turn_canon.starts_with(canon_target)
        || canon_target.starts_with(&turn_canon)
    {
        return true;
    }
    resolve_git_repo_root(&turn_canon)
        .await
        .is_some_and(|root| resolve_path_best_effort(&root) == target_root)
}

pub(crate) async fn has_active_turn_in_workspace(
    registry: &AgentRegistry,
    db: &ServerDb,
    target: &Path,
) -> bool {
    let active_turns = registry.active_turns();
    if active_turns.is_empty() {
        return false;
    }
    let canon_target = resolve_path_best_effort(target);
    let target_root = match resolve_git_repo_root(target).await {
        Some(root) => resolve_path_best_effort(&root),
        None => canon_target.clone(),
    };
    let running = registry.running_handles_with_labels();
    for turn in &active_turns {
        for (_, _, handle) in &running {
            if let Some(cwd_str) = handle.session_cwd(&turn.session_id)
                && paths_share_workspace(&cwd_str, &canon_target, &target_root).await
            {
                return true;
            }
        }
        if let Ok(Some(cwd_str)) = sqlx::query_scalar::<_, Option<String>>(
            "SELECT cwd FROM session_meta WHERE session_id = ?",
        )
        .bind(&turn.session_id)
        .fetch_optional(db.pool())
        .await
        .map(Option::flatten)
            && paths_share_workspace(&cwd_str, &canon_target, &target_root).await
        {
            return true;
        }
        if let Ok(Some(cwd_str)) = sqlx::query_scalar::<_, String>(
            "SELECT cwd FROM agent_runs WHERE session_id = ? AND status = 'running' ORDER BY updated_at DESC LIMIT 1",
        )
        .bind(&turn.session_id)
        .fetch_optional(db.pool())
        .await
            && paths_share_workspace(&cwd_str, &canon_target, &target_root).await
        {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::OutboundFrame;
    use crate::agent_auto_close::AutoCloseCoordinator;
    use crate::agent_interactive::{AgentInteractiveTracker, CreatedSessionEvent};
    use crate::agent_load_tracker::{
        ClientLoadTracker, is_internal_host_rpc_frame, is_reserved_internal_rpc_id_str,
        reject_reserved_client_rpc_id, validate_client_rpc_metadata,
    };

    #[test]
    fn run_exec_rpc_prefix_is_reserved_filtered_and_isolated_for_bg_auto_close() {
        let prefix = run_exec_rpc_prefix("run-abc", 7);
        assert_eq!(prefix, "rs-run-run-abc-7");

        let mut client_tracker = ClientLoadTracker::default();
        for suffix in ["init", "load", "new", "prompt"] {
            let rpc_id = format!("{prefix}-{suffix}");
            assert!(
                is_reserved_internal_rpc_id_str(&rpc_id),
                "{rpc_id} must be recognized as a reserved host-internal RPC ID"
            );

            let inbound_spoof = format!(
                r#"{{"jsonrpc":"2.0","id":"{rpc_id}","method":"session/list","params":{{}}}}"#
            );
            assert!(reject_reserved_client_rpc_id(&inbound_spoof).is_some());
            assert!(validate_client_rpc_metadata(&inbound_spoof).is_some());

            let outbound_resp = format!(r#"{{"jsonrpc":"2.0","id":"{rpc_id}","result":{{}}}}"#);
            assert!(is_internal_host_rpc_frame(&outbound_resp));
            let frame = OutboundFrame {
                seq: None,
                line: outbound_resp,
                finished_session_id: None,
                is_loading: false,
                loading_session_id: None,
            };
            assert!(
                client_tracker.transform_outbound(&frame).is_none(),
                "internal response for {rpc_id} must not leak to WebSocket clients"
            );
        }

        // Verify session/new under run_exec prefix emits InternalBg and pins via bg_pins without
        // hijacking the interactive user's active session keep.
        let new_id = format!("{prefix}-new");
        let interactive = AgentInteractiveTracker::default();
        let auto_close = AutoCloseCoordinator::default();
        let user_open = auto_close.begin_session_open(None, "s-user-active");
        drop(auto_close.finish_session_open(user_open, true, true, None));
        let mut bg_guard = auto_close.begin_bg_session_create(None, &new_id);

        interactive.observe_stdin_line(&format!(
            r#"{{"jsonrpc":"2.0","id":"{new_id}","method":"session/new","params":{{}}}}"#
        ));
        let created = interactive.observe_stdout_line_with(
            &format!(r#"{{"jsonrpc":"2.0","id":"{new_id}","result":{{"sessionId":"s-bg-run"}}}}"#),
            false,
            |ev| match ev {
                CreatedSessionEvent::InternalBg { req_id, session_id } => {
                    assert!(auto_close.pin_bg_created_if_waiting(req_id, session_id));
                }
                CreatedSessionEvent::User(sid) => {
                    panic!("run_exec session/new must not emit User({sid})");
                }
            },
        );
        assert_eq!(
            created,
            Some(CreatedSessionEvent::InternalBg {
                req_id: new_id,
                session_id: "s-bg-run".to_owned(),
            })
        );
        assert!(auto_close.is_protected("s-user-active"));
        assert!(auto_close.is_protected("s-bg-run"));
        let (keep, _, _) = auto_close.snapshot_for_pass().expect("snapshot");
        assert_eq!(keep, "s-user-active");

        bg_guard.mark_reserved();
        drop(bg_guard);
    }
}
