//! Workspace-overlap guard preventing auto-recovery from resuming a run when another
//! active ACP turn is already operating in the same Git repository or directory tree.

use std::path::Path;

use crate::db::ServerDb;
use crate::git_worktree_parse::resolve_path_best_effort;
use crate::registry::AgentRegistry;
use crate::run_checkpoints::resolve_git_repo_root;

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
