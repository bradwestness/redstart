//! Authenticated HTTP routes for Quick Remote-Agnostic Git Actions under `/workspace/git/*`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use axum::Router;
use axum::extract::{DefaultBodyLimit, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json};
use axum::routing::{get, post};
use serde::Deserialize;
use serde_json::json;

use crate::git_actions::{
    GitActionError, git_branch, git_commit, git_discard, git_repo_meta, git_stage, git_stash,
    git_sync, git_unstage, resolve_repo_root,
};
use crate::git_worktree_routes::has_active_turn_in_worktree;
use crate::server::{RouterState, is_authorized, resolve_query_cwd};

const GIT_ACTION_BODY_LIMIT: usize = 64 * 1024;

static IN_FLIGHT_REPO_OPS: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();

pub(crate) struct RepoActionGuard {
    key: PathBuf,
}

impl RepoActionGuard {
    pub(crate) fn try_acquire(repo_root: PathBuf) -> Option<Self> {
        let set = IN_FLIGHT_REPO_OPS.get_or_init(|| Mutex::new(HashSet::new()));
        let mut guard = set
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.insert(repo_root.clone()) {
            Some(Self { key: repo_root })
        } else {
            None
        }
    }
}

impl Drop for RepoActionGuard {
    fn drop(&mut self) {
        if let Some(set) = IN_FLIGHT_REPO_OPS.get() {
            let mut guard = set
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.remove(&self.key);
        }
    }
}

#[derive(Debug, Deserialize)]
struct StageBody {
    cwd: Option<String>,
    #[serde(default)]
    paths: Vec<String>,
    #[serde(default)]
    all: bool,
}

#[derive(Debug, Deserialize)]
struct DiscardBody {
    cwd: Option<String>,
    #[serde(default)]
    paths: Vec<String>,
    #[serde(default)]
    confirmed: bool,
}

#[derive(Debug, Deserialize)]
struct CommitBody {
    cwd: Option<String>,
    message: String,
    #[serde(default)]
    stage_all: bool,
}

#[derive(Debug, Deserialize)]
struct StashBody {
    cwd: Option<String>,
    action: String,
    message: Option<String>,
    #[serde(default)]
    include_untracked: bool,
    stash_ref: Option<String>,
    #[serde(default)]
    confirmed: bool,
}

#[derive(Debug, Deserialize)]
struct BranchBody {
    cwd: Option<String>,
    action: String,
    name: String,
    start_point: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SyncBody {
    cwd: Option<String>,
    action: String,
    #[serde(default)]
    set_upstream: bool,
    remote: Option<String>,
    #[serde(default)]
    confirmed: bool,
}

/// Registers Quick Git Action endpoints under both `/workspace/git/*` and `/acp/workspace/git/*`.
pub(crate) fn routes() -> Router<RouterState> {
    Router::new()
        .nest("/workspace/git", sub_routes())
        .nest("/acp/workspace/git", sub_routes())
        .layer(DefaultBodyLimit::max(GIT_ACTION_BODY_LIMIT))
}

fn sub_routes() -> Router<RouterState> {
    Router::new()
        .route("/meta", get(meta_handler))
        .route("/stage", post(stage_handler))
        .route("/unstage", post(unstage_handler))
        .route("/discard", post(discard_handler))
        .route("/commit", post(commit_handler))
        .route("/stash", post(stash_handler))
        .route("/branch", post(branch_handler))
        .route("/sync", post(sync_handler))
}

fn resolve_body_cwd(body_cwd: Option<&str>, query: &HashMap<String, String>) -> PathBuf {
    body_cwd
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(|| resolve_query_cwd(query), PathBuf::from)
}

fn git_err_response(err: &GitActionError) -> axum::response::Response {
    let status = match err {
        GitActionError::BadRequest(_) | GitActionError::NotRepo(_) => StatusCode::BAD_REQUEST,
        GitActionError::Conflict(_) => StatusCode::CONFLICT,
        GitActionError::GitFailed(_) => StatusCode::UNPROCESSABLE_ENTITY,
    };
    (status, Json(json!({ "error": err.to_string() }))).into_response()
}

async fn acquire_repo_mutation_guard(
    state: &RouterState,
    cwd: &Path,
    block_during_active_turn: bool,
) -> Result<RepoActionGuard, axum::response::Response> {
    let repo_root = resolve_repo_root(cwd)
        .await
        .map_err(|e| git_err_response(&e))?;
    if block_during_active_turn && has_active_turn_in_worktree(state, &repo_root).await {
        return Err(git_err_response(&GitActionError::Conflict(
            "An agent turn is currently active in this repository — wait for it to finish first."
                .to_owned(),
        )));
    }
    RepoActionGuard::try_acquire(repo_root).ok_or_else(|| {
        git_err_response(&GitActionError::Conflict(
            "Another Git action is already in progress in this repository.".to_owned(),
        ))
    })
}

async fn meta_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let cwd = resolve_query_cwd(&query);
    Json(git_repo_meta(&cwd).await).into_response()
}

async fn stage_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Json(body): Json<StageBody>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let cwd = resolve_body_cwd(body.cwd.as_deref(), &query);
    let _guard = match acquire_repo_mutation_guard(&state, &cwd, false).await {
        Ok(g) => g,
        Err(resp) => return resp,
    };
    match git_stage(&cwd, &body.paths, body.all).await {
        Ok(res) => Json(res).into_response(),
        Err(err) => git_err_response(&err),
    }
}

async fn unstage_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Json(body): Json<StageBody>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let cwd = resolve_body_cwd(body.cwd.as_deref(), &query);
    let _guard = match acquire_repo_mutation_guard(&state, &cwd, false).await {
        Ok(g) => g,
        Err(resp) => return resp,
    };
    match git_unstage(&cwd, &body.paths, body.all).await {
        Ok(res) => Json(res).into_response(),
        Err(err) => git_err_response(&err),
    }
}

async fn discard_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Json(body): Json<DiscardBody>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let cwd = resolve_body_cwd(body.cwd.as_deref(), &query);
    let _guard = match acquire_repo_mutation_guard(&state, &cwd, true).await {
        Ok(g) => g,
        Err(resp) => return resp,
    };
    match git_discard(&cwd, &body.paths, body.confirmed).await {
        Ok(res) => Json(res).into_response(),
        Err(err) => git_err_response(&err),
    }
}

async fn commit_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Json(body): Json<CommitBody>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let cwd = resolve_body_cwd(body.cwd.as_deref(), &query);
    let _guard = match acquire_repo_mutation_guard(&state, &cwd, true).await {
        Ok(g) => g,
        Err(resp) => return resp,
    };
    match git_commit(&cwd, &body.message, body.stage_all).await {
        Ok(res) => Json(res).into_response(),
        Err(err) => git_err_response(&err),
    }
}

async fn stash_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Json(body): Json<StashBody>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let cwd = resolve_body_cwd(body.cwd.as_deref(), &query);
    let block_turn = body.action != "drop";
    let _guard = match acquire_repo_mutation_guard(&state, &cwd, block_turn).await {
        Ok(g) => g,
        Err(resp) => return resp,
    };
    match git_stash(
        &cwd,
        &body.action,
        body.message.as_deref(),
        body.include_untracked,
        body.stash_ref.as_deref(),
        body.confirmed,
    )
    .await
    {
        Ok(res) => Json(res).into_response(),
        Err(err) => git_err_response(&err),
    }
}

async fn branch_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Json(body): Json<BranchBody>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let cwd = resolve_body_cwd(body.cwd.as_deref(), &query);
    let _guard = match acquire_repo_mutation_guard(&state, &cwd, true).await {
        Ok(g) => g,
        Err(resp) => return resp,
    };
    match git_branch(&cwd, &body.action, &body.name, body.start_point.as_deref()).await {
        Ok(res) => Json(res).into_response(),
        Err(err) => git_err_response(&err),
    }
}

async fn sync_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Json(body): Json<SyncBody>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let cwd = resolve_body_cwd(body.cwd.as_deref(), &query);
    let block_turn = body.action == "pull";
    let _guard = match acquire_repo_mutation_guard(&state, &cwd, block_turn).await {
        Ok(g) => g,
        Err(resp) => return resp,
    };
    match git_sync(
        &cwd,
        &body.action,
        body.set_upstream,
        body.remote.as_deref(),
        body.confirmed,
    )
    .await
    {
        Ok(res) => Json(res).into_response(),
        Err(err) => git_err_response(&err),
    }
}
