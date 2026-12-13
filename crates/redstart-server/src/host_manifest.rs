//! Host Manifest API (`GET /api/host/manifest`) advertising host identity, OS/arch,
//! installed agents, active git repos, shared MCP Hub metadata (zero secrets), and
//! resolved caller authentication & capabilities.

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::auth::{CallerAuthSummary, CapabilitySet, RequestAuth, TailscaleAuthMode};
use crate::fleet_aggregate::effective_self_identity;
use crate::mcp_hub_store::list_mcp_hub_servers;
use crate::server::RouterState;
use crate::server_state::get_or_init_db;
use crate::workspace_cmd::run_command_stdout_bounded;
use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json};
use axum::routing::get;
use futures_util::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};
use tokio::process::Command;
use tokio::sync::{Mutex, RwLock};

const REPO_CACHE_TTL: Duration = Duration::from_secs(60);
const MAX_MANIFEST_REPOS: usize = 16;
const GIT_META_TIMEOUT: Duration = Duration::from_millis(1200);
const REPO_SCAN_BUDGET: Duration = Duration::from_millis(1500);
const MAX_GIT_OUT_BYTES: usize = 4096;

/// Summary of one configured/discovered ACP agent on this host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestAgentSummary {
    pub id: String,
    pub name: String,
    pub running: bool,
    pub is_default: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_host_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_host_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_agent_id: Option<String>,
}

/// Summary of a known local Git repository on this host (credentials stripped from remote URL).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestRepoSummary {
    pub name: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_remote_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
}

/// Metadata-only view of a fleet-shared MCP Hub server (zero credentials).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestSharedMcpSummary {
    pub id: String,
    pub name: String,
    pub proxy_url: String,
    #[serde(default)]
    pub status: String,
    #[serde(default = "default_true")]
    pub attach_default: bool,
    #[serde(default)]
    pub require_approval_count: usize,
}

const fn default_true() -> bool {
    true
}

/// Full host capability & identity manifest returned by `GET /api/host/manifest`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostManifestResponse {
    pub host_id: String,
    pub host_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tailnet_dns_name: Option<String>,
    pub web_url: String,
    pub ws_url: String,
    pub os: String,
    pub arch: String,
    pub server_version: String,
    pub api_version: u32,
    pub capabilities: Vec<String>,
    pub tailscale_auth_mode: TailscaleAuthMode,
    pub tailscale_auth_active: bool,
    #[serde(default)]
    pub tailscale_tags: Vec<String>,
    pub role: String,
    #[serde(default)]
    pub agents: Vec<ManifestAgentSummary>,
    #[serde(default)]
    pub repos: Vec<ManifestRepoSummary>,
    #[serde(default)]
    pub shared_mcp_servers: Vec<ManifestSharedMcpSummary>,
    pub caller: CallerAuthSummary,
}

#[derive(Debug, Clone)]
struct CachedRepos {
    fetched_at: Instant,
    candidate_dirs: Vec<String>,
    repos: Vec<ManifestRepoSummary>,
}

/// Per-router repo metadata cache with single-flight coalescing (isolated across routers/tests).
#[derive(Clone, Default)]
pub(crate) struct ManifestRepoCache {
    entry: Arc<RwLock<Option<CachedRepos>>>,
    refresh_lock: Arc<Mutex<()>>,
}
/// Returns Axum routes for `GET /api/host/manifest` (root and `/acp`).
pub(crate) fn routes() -> Router<RouterState> {
    Router::new()
        .route("/api/host/manifest", get(host_manifest_handler))
        .route("/acp/api/host/manifest", get(host_manifest_handler))
}

async fn host_manifest_handler(
    State(state): State<RouterState>,
    RequestAuth(principal): RequestAuth,
) -> impl IntoResponse {
    if let Err(err) = principal.require_json(CapabilitySet::FLEET_READ) {
        return err.into_response();
    }
    let manifest = build_host_manifest(&state, &principal).await;
    (StatusCode::OK, Json(manifest)).into_response()
}

/// Builds the current host's manifest for an authenticated caller.
pub(crate) async fn build_host_manifest(
    state: &RouterState,
    principal: &crate::auth::AuthPrincipal,
) -> HostManifestResponse {
    let identity = effective_self_identity(state);
    let catalog = state.app.registry.list_agents();
    let default_id = catalog.default;
    let agents: Vec<ManifestAgentSummary> = catalog
        .agents
        .into_iter()
        .map(|a| ManifestAgentSummary {
            is_default: a.id == default_id,
            id: a.id,
            name: a.label,
            running: a.running,
            remote_host_id: a.remote_host_id,
            remote_host_name: a.remote_host_name,
            remote_agent_id: a.remote_agent_id,
        })
        .collect();

    let self_ts = if state.tailscale_auth.mode == TailscaleAuthMode::Off {
        crate::tailscale_whois::TailscaleSelfInfo::default()
    } else {
        state.tailscale_auth.provider.self_info().await
    };
    let tailscale_auth_active =
        state.tailscale_auth.mode != TailscaleAuthMode::Off && self_ts.available;
    let role = if self_ts.tags.iter().any(|t| t == "tag:redstart-sandbox") {
        "sandbox".to_owned()
    } else {
        "host".to_owned()
    };

    let repos = collect_manifest_repos(state).await;
    let shared_mcp_servers = collect_shared_mcp_summaries(state, &identity.web_url).await;

    HostManifestResponse {
        host_id: identity.host_id,
        host_name: identity.host_name,
        tailnet_dns_name: identity.tailnet_dns_name,
        web_url: identity.web_url,
        ws_url: identity.public_url,
        os: std::env::consts::OS.to_owned(),
        arch: std::env::consts::ARCH.to_owned(),
        server_version: crate::SERVER_VERSION.to_owned(),
        api_version: redstart_protocol::CURRENT_SERVER_API_VERSION,
        capabilities: crate::self_update_guard::advertised_server_capabilities()
            .into_iter()
            .map(ToOwned::to_owned)
            .collect(),
        tailscale_auth_mode: state.tailscale_auth.mode,
        tailscale_auth_active,
        tailscale_tags: self_ts.tags,
        role,
        agents,
        repos,
        shared_mcp_servers,
        caller: principal.summary(),
    }
}

async fn collect_shared_mcp_summaries(
    state: &RouterState,
    web_url: &str,
) -> Vec<ManifestSharedMcpSummary> {
    let Some(db) = get_or_init_db(&state.db).await else {
        return Vec::new();
    };
    let Ok(servers) = list_mcp_hub_servers(db.pool()).await else {
        return Vec::new();
    };
    let base = web_url
        .trim_end_matches('/')
        .strip_suffix("/ui")
        .unwrap_or_else(|| web_url.trim_end_matches('/'));
    servers
        .into_iter()
        .filter(|s| s.enabled && s.share_with_fleet && s.transport == "http")
        .map(|s| ManifestSharedMcpSummary {
            proxy_url: format!("{base}/mcp-proxy/{}", s.id),
            id: s.id,
            name: s.name,
            status: s.status,
            attach_default: s.attach_default,
            require_approval_count: s.require_approval.len(),
        })
        .collect()
}

async fn collect_manifest_repos(state: &RouterState) -> Vec<ManifestRepoSummary> {
    let mut candidate_dirs = Vec::new();
    if let Some(default_cwd) = state
        .app
        .pairing
        .as_ref()
        .and_then(|p| p.cwd.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != ".")
    {
        candidate_dirs.push(default_cwd.to_owned());
    }
    if let Some(default_agent) = state.app.registry.try_default_agent() {
        for cwd in default_agent.all_session_cwds(MAX_MANIFEST_REPOS) {
            if !candidate_dirs.iter().any(|existing| existing == &cwd) {
                candidate_dirs.push(cwd);
            }
        }
    }
    candidate_dirs.truncate(MAX_MANIFEST_REPOS);

    if let Some(cached) = state.manifest_repos.entry.read().await.as_ref()
        && cached.fetched_at.elapsed() < REPO_CACHE_TTL
        && cached.candidate_dirs == candidate_dirs
    {
        return cached.repos.clone();
    }
    let _guard = state.manifest_repos.refresh_lock.lock().await;
    if let Some(cached) = state.manifest_repos.entry.read().await.as_ref()
        && cached.fetched_at.elapsed() < REPO_CACHE_TTL
        && cached.candidate_dirs == candidate_dirs
    {
        return cached.repos.clone();
    }

    let scan = async {
        let results: Vec<Option<ManifestRepoSummary>> = stream::iter(candidate_dirs.clone())
            .map(|dir| async move { inspect_git_repo(Path::new(&dir)).await })
            .buffer_unordered(4)
            .collect()
            .await;
        let mut seen_roots = HashSet::new();
        let mut repos = Vec::new();
        for summary in results.into_iter().flatten() {
            if seen_roots.insert(summary.path.clone()) {
                repos.push(summary);
            }
        }
        repos
    };

    let repos = tokio::time::timeout(REPO_SCAN_BUDGET, scan)
        .await
        .unwrap_or_default();
    *state.manifest_repos.entry.write().await = Some(CachedRepos {
        fetched_at: Instant::now(),
        candidate_dirs,
        repos: repos.clone(),
    });
    repos
}

async fn inspect_git_repo(dir: &Path) -> Option<ManifestRepoSummary> {
    let root = run_git_single_line(dir, &["rev-parse", "--show-toplevel"]).await?;
    let root_path = Path::new(&root);
    let name = root_path
        .file_name()
        .and_then(|n| n.to_str())
        .map_or_else(|| root.clone(), ToOwned::to_owned);
    let raw_remote = run_git_single_line(root_path, &["remote", "get-url", "origin"]).await;
    let git_remote_url = raw_remote.as_deref().map(sanitize_git_remote_url);
    let branch = run_git_single_line(root_path, &["rev-parse", "--abbrev-ref", "HEAD"])
        .await
        .filter(|b| b != "HEAD");
    Some(ManifestRepoSummary {
        name,
        path: root,
        git_remote_url,
        branch,
    })
}

async fn run_git_single_line(dir: &Path, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(dir).args(args);
    let (stdout, _) = run_command_stdout_bounded(cmd, MAX_GIT_OUT_BYTES, GIT_META_TIMEOUT)
        .await
        .ok()?;
    let line = String::from_utf8_lossy(&stdout)
        .lines()
        .next()?
        .trim()
        .to_owned();
    (!line.is_empty()).then_some(line)
}

/// Strips embedded username/password/token userinfo from HTTP(S) git remote URLs
/// before advertising them in `/api/host/manifest`.
#[must_use]
pub fn sanitize_git_remote_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some((scheme, rest)) = trimmed.split_once("://") {
        let without_query = rest.split(['?', '#']).next().unwrap_or("");
        let (authority, path) = without_query.split_once('/').unwrap_or((without_query, ""));
        let host_part = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        return if path.is_empty() {
            format!("{scheme}://{host_part}")
        } else {
            format!("{scheme}://{host_part}/{path}")
        };
    }
    trimmed.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_credentials_from_https_git_remotes_and_preserves_ssh() {
        assert_eq!(
            sanitize_git_remote_url("https://ghp_secret123@github.com/org/repo.git"),
            "https://github.com/org/repo.git"
        );
        assert_eq!(
            sanitize_git_remote_url("https://user:pass@dev.azure.com/org/proj/_git/repo"),
            "https://dev.azure.com/org/proj/_git/repo"
        );
        assert_eq!(
            sanitize_git_remote_url("git@github.com:org/repo.git"),
            "git@github.com:org/repo.git"
        );
    }
}
