//! Shared typed REST API client for `/workspace/git*` actions and `ETag` polling.

use std::time::Duration;

use reqwest::header::{ACCEPT, ETAG, HeaderValue, IF_NONE_MATCH};
use serde_json::{Map, Value, json};

use super::git_actions_models::{CoreGitActionResult, CoreGitRepoMeta, CoreGitStatusPollResult};
use super::git_actions_parse::{
    core_parse_git_action_result, core_parse_git_repo_meta, core_parse_git_status,
};
use crate::RedstartError;
use crate::http_client::{
    block_on_http, candidate_http_endpoints, get_json_checked_with_cap, percent_encode,
    post_json_checked_with_cap, read_response_bounded_pub, shared_http_client,
};

const MAX_GIT_RESPONSE_BYTES: usize = 256 * 1024;
const LOCAL_TIMEOUT_MS: u64 = 18_000;
const NETWORK_TIMEOUT_MS: u64 = 48_000;
const POLL_TIMEOUT_MS: u64 = 8_000;

/// Polls `GET /workspace/git` using conditional `If-None-Match` `ETag` validation.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_poll_git_status(
    ws_url: &str,
    token: Option<String>,
    cwd: &str,
    last_etag: Option<String>,
) -> CoreGitStatusPollResult {
    let candidates = candidate_http_endpoints(ws_url, "/workspace/git");
    if candidates.is_empty() {
        return CoreGitStatusPollResult::Error;
    }
    let qs = format!("cwd={}", percent_encode(cwd.trim()));
    let clean_etag = last_etag
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && HeaderValue::from_str(s).is_ok())
        .map(ToOwned::to_owned);
    block_on_http(async move {
        for base in candidates {
            let full_url = format!("{base}?{qs}");
            let mut req = shared_http_client()
                .get(&full_url)
                .timeout(Duration::from_millis(POLL_TIMEOUT_MS))
                .header(ACCEPT, "application/json");
            if let Some(tok) = token.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                req = req.bearer_auth(tok);
            }
            if let Some(tag) = clean_etag.as_deref() {
                req = req.header(IF_NONE_MATCH, tag);
            }
            let resp = match req.send().await {
                Ok(r) => r,
                Err(err) if err.is_connect() => continue,
                Err(_) => return CoreGitStatusPollResult::Error,
            };
            match resp.status().as_u16() {
                304 => return CoreGitStatusPollResult::NotModified,
                200..=299 => {
                    let etag = resp
                        .headers()
                        .get(ETAG)
                        .and_then(|v| v.to_str().ok())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(ToOwned::to_owned);
                    let Some(bytes) = read_response_bounded_pub(resp, MAX_GIT_RESPONSE_BYTES).await
                    else {
                        return CoreGitStatusPollResult::Error;
                    };
                    let Ok(text) = String::from_utf8(bytes) else {
                        return CoreGitStatusPollResult::Error;
                    };
                    return core_parse_git_status(&text)
                        .map_or(CoreGitStatusPollResult::Error, |status| {
                            CoreGitStatusPollResult::Updated { status, etag }
                        });
                }
                404 => {}
                _ => return CoreGitStatusPollResult::Error,
            }
        }
        CoreGitStatusPollResult::Error
    })
}

/// Fetches repository metadata via `GET /workspace/git/meta`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
pub fn core_fetch_git_repo_meta(
    ws_url: &str,
    token: Option<String>,
    cwd: &str,
) -> Result<CoreGitRepoMeta, RedstartError> {
    let qs = format!("cwd={}", percent_encode(cwd.trim()));
    let raw = get_json_checked_with_cap(
        ws_url,
        token.as_deref(),
        "/workspace/git/meta",
        &qs,
        LOCAL_TIMEOUT_MS,
        MAX_GIT_RESPONSE_BYTES,
    )?;
    core_parse_git_repo_meta(&raw).ok_or_else(|| RedstartError::RequestFailed {
        reason: "Could not load repository metadata.".to_owned(),
    })
}

/// Executes a typed mutating `POST` against a `/workspace/git/*` endpoint.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
pub fn core_git_post_action(
    ws_url: &str,
    token: Option<String>,
    endpoint: &str,
    body_json: &str,
    read_timeout_ms: u64,
) -> Result<CoreGitActionResult, RedstartError> {
    let raw = post_json_checked_with_cap(
        ws_url,
        token.as_deref(),
        endpoint,
        body_json,
        read_timeout_ms,
        MAX_GIT_RESPONSE_BYTES,
    )?;
    core_parse_git_action_result(&raw).ok_or_else(|| RedstartError::RequestFailed {
        reason: "Malformed git action response.".to_owned(),
    })
}

/// Stages selected paths (or all changes) via `POST /workspace/git/stage`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
pub fn core_git_stage(
    ws_url: &str,
    token: Option<String>,
    cwd: &str,
    paths: Vec<String>,
    all: bool,
) -> Result<CoreGitActionResult, RedstartError> {
    let mut map = Map::new();
    map.insert("cwd".to_owned(), json!(cwd.trim()));
    map.insert("all".to_owned(), json!(all));
    if !paths.is_empty() {
        map.insert("paths".to_owned(), json!(paths));
    }
    core_git_post_action(
        ws_url,
        token,
        "/workspace/git/stage",
        &Value::Object(map).to_string(),
        LOCAL_TIMEOUT_MS,
    )
}

/// Unstages selected paths (or all changes) via `POST /workspace/git/unstage`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
pub fn core_git_unstage(
    ws_url: &str,
    token: Option<String>,
    cwd: &str,
    paths: Vec<String>,
    all: bool,
) -> Result<CoreGitActionResult, RedstartError> {
    let mut map = Map::new();
    map.insert("cwd".to_owned(), json!(cwd.trim()));
    map.insert("all".to_owned(), json!(all));
    if !paths.is_empty() {
        map.insert("paths".to_owned(), json!(paths));
    }
    core_git_post_action(
        ws_url,
        token,
        "/workspace/git/unstage",
        &Value::Object(map).to_string(),
        LOCAL_TIMEOUT_MS,
    )
}

/// Discards working tree changes for `paths` via `POST /workspace/git/discard`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
pub fn core_git_discard(
    ws_url: &str,
    token: Option<String>,
    cwd: &str,
    paths: Vec<String>,
) -> Result<CoreGitActionResult, RedstartError> {
    let payload = json!({
        "cwd": cwd.trim(),
        "paths": paths,
        "confirmed": true,
    });
    core_git_post_action(
        ws_url,
        token,
        "/workspace/git/discard",
        &payload.to_string(),
        LOCAL_TIMEOUT_MS,
    )
}

/// Creates a commit via `POST /workspace/git/commit`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
pub fn core_git_commit(
    ws_url: &str,
    token: Option<String>,
    cwd: &str,
    message: &str,
    stage_all: bool,
) -> Result<CoreGitActionResult, RedstartError> {
    let payload = json!({
        "cwd": cwd.trim(),
        "message": message,
        "stage_all": stage_all,
    });
    core_git_post_action(
        ws_url,
        token,
        "/workspace/git/commit",
        &payload.to_string(),
        LOCAL_TIMEOUT_MS,
    )
}

/// Executes a stash operation (`push`/`pop`/`apply`/`drop`) via `POST /workspace/git/stash`.
#[allow(clippy::needless_pass_by_value, clippy::too_many_arguments)]
#[uniffi::export]
pub fn core_git_stash(
    ws_url: &str,
    token: Option<String>,
    cwd: &str,
    action: &str,
    message: Option<String>,
    include_untracked: bool,
    stash_ref: Option<String>,
    confirmed: bool,
) -> Result<CoreGitActionResult, RedstartError> {
    let mut map = Map::new();
    map.insert("cwd".to_owned(), json!(cwd.trim()));
    map.insert("action".to_owned(), json!(action));
    if let Some(m) = message.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        map.insert("message".to_owned(), json!(m));
    }
    map.insert("include_untracked".to_owned(), json!(include_untracked));
    if let Some(r) = stash_ref
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        map.insert("stash_ref".to_owned(), json!(r));
    }
    map.insert("confirmed".to_owned(), json!(confirmed));
    core_git_post_action(
        ws_url,
        token,
        "/workspace/git/stash",
        &Value::Object(map).to_string(),
        LOCAL_TIMEOUT_MS,
    )
}

/// Switches or creates a branch via `POST /workspace/git/branch`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
pub fn core_git_branch(
    ws_url: &str,
    token: Option<String>,
    cwd: &str,
    action: &str,
    name: &str,
) -> Result<CoreGitActionResult, RedstartError> {
    let payload = json!({
        "cwd": cwd.trim(),
        "action": action,
        "name": name.trim(),
    });
    core_git_post_action(
        ws_url,
        token,
        "/workspace/git/branch",
        &payload.to_string(),
        LOCAL_TIMEOUT_MS,
    )
}

/// Executes a remote sync (`fetch`/`pull`/`push`) via `POST /workspace/git/sync`.
#[allow(clippy::needless_pass_by_value, clippy::too_many_arguments)]
#[uniffi::export]
pub fn core_git_sync(
    ws_url: &str,
    token: Option<String>,
    cwd: &str,
    action: &str,
    remote: Option<String>,
    set_upstream: bool,
    confirmed: bool,
) -> Result<CoreGitActionResult, RedstartError> {
    let mut map = Map::new();
    map.insert("cwd".to_owned(), json!(cwd.trim()));
    map.insert("action".to_owned(), json!(action));
    if let Some(r) = remote.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        map.insert("remote".to_owned(), json!(r));
    }
    map.insert("set_upstream".to_owned(), json!(set_upstream));
    map.insert("confirmed".to_owned(), json!(confirmed));
    core_git_post_action(
        ws_url,
        token,
        "/workspace/git/sync",
        &Value::Object(map).to_string(),
        NETWORK_TIMEOUT_MS,
    )
}
