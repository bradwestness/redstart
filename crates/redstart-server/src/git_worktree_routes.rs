//! Authenticated HTTP routes for Git worktree creation, discovery, and safe cleanup.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use axum::Router;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json};
use axum::routing::{get, post};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::git_worktree::{
    CreateWorktreeResponse, WorktreeError, WorktreeInfo, cleanup_worktree_with_hints,
    create_worktree, list_repo_worktrees,
};
use crate::git_worktree_parse::{
    infer_candidate_repos_for_missing_worktree, resolve_path_best_effort,
};
use crate::server::{RouterState, is_authorized, resolve_query_cwd};

const MAX_DISCOVERY_CWDS: usize = 32;
const MAX_DISCOVERY_REPOS: usize = 16;

static IN_FLIGHT_CLEANUPS: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();

struct CleanupInFlightGuard {
    key: PathBuf,
}

impl CleanupInFlightGuard {
    fn try_acquire(target: &Path) -> Option<Self> {
        let key = resolve_path_best_effort(target);
        let set = IN_FLIGHT_CLEANUPS.get_or_init(|| Mutex::new(HashSet::new()));
        let mut guard = set
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.insert(key.clone()) {
            Some(Self { key })
        } else {
            None
        }
    }
}

impl Drop for CleanupInFlightGuard {
    fn drop(&mut self) {
        if let Some(set) = IN_FLIGHT_CLEANUPS.get() {
            let mut guard = set
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.remove(&self.key);
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct CreateWorktreeBody {
    pub cwd: Option<String>,
    pub branch: Option<String>,
    pub base_ref: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct CleanupWorktreeBody {
    pub path: String,
    #[serde(default)]
    pub main_repo_path: Option<String>,
    #[serde(default = "default_true")]
    pub delete_branch: bool,
    #[serde(default)]
    pub force: bool,
    pub archive_session_id: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct AllWorktreesResponse {
    pub worktrees: Vec<WorktreeInfo>,
}

const fn default_true() -> bool {
    true
}

/// Registers Git worktree endpoints under both root and `/acp` prefixes.
pub(crate) fn routes() -> Router<RouterState> {
    Router::new()
        .route(
            "/workspace/worktrees",
            get(list_worktrees_handler).post(create_worktree_handler),
        )
        .route(
            "/acp/workspace/worktrees",
            get(list_worktrees_handler).post(create_worktree_handler),
        )
        .route(
            "/workspace/worktrees/cleanup",
            post(cleanup_worktree_handler),
        )
        .route(
            "/acp/workspace/worktrees/cleanup",
            post(cleanup_worktree_handler),
        )
        .route("/api/worktrees", get(all_worktrees_handler))
        .route("/acp/api/worktrees", get(all_worktrees_handler))
}

fn worktree_err_response(err: &WorktreeError) -> axum::response::Response {
    let status = match err {
        WorktreeError::BadRequest(_) | WorktreeError::NotRepo(_) => StatusCode::BAD_REQUEST,
        WorktreeError::NotFound(_) => StatusCode::NOT_FOUND,
        WorktreeError::Conflict(_) => StatusCode::CONFLICT,
        WorktreeError::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    (status, Json(json!({ "error": err.to_string() }))).into_response()
}

async fn list_worktrees_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let cwd = resolve_query_cwd(&query);
    let resp = list_repo_worktrees(&cwd).await;
    Json(resp).into_response()
}

async fn all_worktrees_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let mut cwds = Vec::new();
    let mut seen = HashSet::new();
    let mut push_cwd = |p: PathBuf| {
        if cwds.len() < MAX_DISCOVERY_CWDS {
            let key = p.to_string_lossy().into_owned();
            if !key.is_empty() && seen.insert(key) {
                cwds.push(p);
            }
        }
    };

    if let Some(q_cwd) = query.get("cwd").map(|s| s.trim()).filter(|s| !s.is_empty()) {
        push_cwd(PathBuf::from(q_cwd));
    }
    push_cwd(resolve_query_cwd(&query));
    for turn in state.app.registry.active_turns() {
        if let Some(handle) = state.app.registry.get_running(&turn.agent_id)
            && let Some(c) = handle.session_cwd(&turn.session_id)
        {
            push_cwd(PathBuf::from(c));
        }
    }
    for (_, _, handle) in state.app.registry.running_handles_with_labels() {
        for c in handle.all_session_cwds(MAX_DISCOVERY_CWDS) {
            push_cwd(PathBuf::from(c));
        }
    }
    for spec in state.app.registry.list_specs() {
        if let Some(c) = spec.cwd {
            push_cwd(c);
        }
    }
    if let Some(db) = state.db().await {
        if let Ok(cs) = db.get_client_state().await
            && let Some(c) = cs
                .active_cwd
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            push_cwd(PathBuf::from(c));
        }
        if let Ok(metas) = db.list_meta().await {
            for m in metas {
                if let Some(c) = m.cwd.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    push_cwd(PathBuf::from(c));
                }
            }
        }
    }

    let worktrees = discover_worktrees_across_cwds(&cwds).await;
    Json(AllWorktreesResponse { worktrees }).into_response()
}

async fn discover_worktrees_across_cwds(cwds: &[PathBuf]) -> Vec<WorktreeInfo> {
    let mut seen_repos: HashSet<String> = HashSet::new();
    let mut seen_probed: HashSet<PathBuf> = HashSet::new();
    let mut seen_wts: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    'outer: for cwd in cwds {
        if seen_repos.len() >= MAX_DISCOVERY_REPOS || seen_probed.len() >= MAX_DISCOVERY_CWDS {
            break;
        }
        let mut candidates = Vec::new();
        if cwd.is_dir() {
            candidates.push(cwd.clone());
        } else {
            let resolved = resolve_path_best_effort(cwd);
            for inferred in infer_candidate_repos_for_missing_worktree(&resolved)
                .into_iter()
                .chain(infer_candidate_repos_for_missing_worktree(cwd))
            {
                if inferred.is_dir() && !candidates.contains(&inferred) {
                    candidates.push(inferred);
                }
            }
        }
        for cand in candidates {
            if seen_repos.len() >= MAX_DISCOVERY_REPOS || seen_probed.len() >= MAX_DISCOVERY_CWDS {
                break 'outer;
            }
            if !seen_probed.insert(resolve_path_best_effort(&cand)) {
                continue;
            }
            let resp = list_repo_worktrees(&cand).await;
            let Some(main_repo) = resp.main_repo_path else {
                continue;
            };
            if !seen_repos.insert(main_repo) {
                continue;
            }
            for wt in resp.worktrees {
                if !wt.is_main && seen_wts.insert(wt.path.clone()) {
                    out.push(wt);
                }
            }
        }
    }
    out
}

async fn create_worktree_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Json(body): Json<CreateWorktreeBody>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let cwd = body
        .cwd
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(|| resolve_query_cwd(&query), PathBuf::from);
    match create_worktree(&cwd, body.branch.as_deref(), body.base_ref.as_deref()).await {
        Ok(worktree) => (
            StatusCode::CREATED,
            Json(CreateWorktreeResponse { worktree }),
        )
            .into_response(),
        Err(err) => worktree_err_response(&err),
    }
}

fn path_within_worktree(candidate_cwd: &str, canon_target: &Path) -> bool {
    let trimmed = candidate_cwd.trim();
    if trimmed.is_empty() {
        return false;
    }
    resolve_path_best_effort(Path::new(trimmed)).starts_with(canon_target)
}

pub(crate) async fn has_active_turn_in_worktree(state: &RouterState, target_path: &Path) -> bool {
    let canon_target = resolve_path_best_effort(target_path);
    let active_turns = state.app.registry.active_turns();
    if active_turns.is_empty() {
        return false;
    }
    let running_handles = state.app.registry.running_handles_with_labels();
    for turn in &active_turns {
        if let Some(handle) = state.app.registry.get_running(&turn.agent_id)
            && let Some(cwd_str) = handle.session_cwd(&turn.session_id)
            && path_within_worktree(&cwd_str, &canon_target)
        {
            return true;
        }
        for (_, _, handle) in &running_handles {
            if let Some(cwd_str) = handle.session_cwd(&turn.session_id)
                && path_within_worktree(&cwd_str, &canon_target)
            {
                return true;
            }
        }
    }

    let active_ids: HashSet<String> = active_turns.into_iter().map(|t| t.session_id).collect();
    if let Some(db) = state.db().await {
        if let Ok(cs) = db.get_client_state().await
            && let Some(active_sid) = cs.active_session_id.as_deref()
            && active_ids.contains(active_sid)
            && let Some(active_cwd) = cs.active_cwd.as_deref()
            && path_within_worktree(active_cwd, &canon_target)
        {
            return true;
        }
        if let Ok(metas) = db.list_meta().await {
            for m in metas {
                if !active_ids.contains(&m.session_id) {
                    continue;
                }
                if let Some(cwd_str) = m.cwd.as_deref()
                    && path_within_worktree(cwd_str, &canon_target)
                {
                    return true;
                }
            }
        }
    }
    false
}

async fn collect_cleanup_repo_hints(
    state: &RouterState,
    query: &HashMap<String, String>,
    main_repo_path: Option<&str>,
) -> Vec<PathBuf> {
    let mut hints = Vec::new();
    let mut push = |p: PathBuf| {
        if hints.len() < MAX_DISCOVERY_CWDS && !hints.contains(&p) {
            hints.push(p);
        }
    };
    if let Some(m) = main_repo_path.map(str::trim).filter(|s| !s.is_empty()) {
        push(PathBuf::from(m));
    }
    if let Some(q) = query.get("cwd").map(|s| s.trim()).filter(|s| !s.is_empty()) {
        push(PathBuf::from(q));
    }
    for (_, _, handle) in state.app.registry.running_handles_with_labels() {
        for c in handle.all_session_cwds(MAX_DISCOVERY_CWDS) {
            push(PathBuf::from(c));
        }
    }
    for spec in state.app.registry.list_specs() {
        if let Some(c) = spec.cwd {
            push(c);
        }
    }
    if let Some(db) = state.db().await {
        if let Ok(cs) = db.get_client_state().await
            && let Some(c) = cs
                .active_cwd
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            push(PathBuf::from(c));
        }
        if let Ok(metas) = db.list_meta().await {
            for m in metas {
                if let Some(c) = m.cwd.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    push(PathBuf::from(c));
                }
            }
        }
    }
    hints
}

async fn cleanup_worktree_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Json(body): Json<CleanupWorktreeBody>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let raw_path = body.path.trim();
    if raw_path.is_empty() {
        return worktree_err_response(&WorktreeError::BadRequest(
            "Worktree path is required.".to_owned(),
        ));
    }
    let target = PathBuf::from(raw_path);
    let Some(_in_flight_guard) = CleanupInFlightGuard::try_acquire(&target) else {
        return worktree_err_response(&WorktreeError::Conflict(
            "Worktree cleanup is already in progress.".to_owned(),
        ));
    };
    if has_active_turn_in_worktree(&state, &target).await {
        return worktree_err_response(&WorktreeError::Conflict(
            "Cannot clean up worktree while an agent turn is active in it.".to_owned(),
        ));
    }
    let repo_hints =
        collect_cleanup_repo_hints(&state, &query, body.main_repo_path.as_deref()).await;

    match cleanup_worktree_with_hints(&target, &repo_hints, body.delete_branch, body.force).await {
        Ok(resp) => {
            if let Some(sid) = body
                .archive_session_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                && let Some(db) = state.db().await
            {
                let _ = db.upsert_meta(sid, None, Some(true), None, None).await;
            }
            Json(resp).into_response()
        }
        Err(err) => worktree_err_response(&err),
    }
}
