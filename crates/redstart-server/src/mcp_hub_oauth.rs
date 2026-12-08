use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use sqlx::SqlitePool;

use crate::fleet_store::now_epoch_secs;
pub use crate::mcp_hub_oauth_http::pkce_s256_challenge;
use crate::mcp_hub_oauth_http::{
    build_authorize_url, discover_authorization_server, exchange_token_form,
    fetch_auth_server_metadata, random_b64url, register_dynamic_client,
};
use crate::mcp_hub_store::{
    McpHubServerRecord, OAuthWriteGuard, get_mcp_hub_server, save_oauth_discovery,
    save_oauth_tokens, update_server_status_if_unchanged, validate_mcp_endpoint_url,
};
pub use crate::mcp_hub_types::{default_oauth_callback_url, resolve_oauth_callback_url};
use crate::mcp_hub_types::{is_loopback_url, validate_oauth_discovered_url};

const OAUTH_FLOW_TTL: Duration = Duration::from_secs(600);
const MAX_PENDING_OAUTH_FLOWS: usize = 32;
const TOKEN_REFRESH_SKEW_SECS: i64 = 60;

static REFRESH_LOCKS: LazyLock<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn refresh_lock_for(server_id: &str) -> Arc<tokio::sync::Mutex<()>> {
    let mut guard = REFRESH_LOCKS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    Arc::clone(
        guard
            .entry(server_id.to_owned())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))),
    )
}

/// In-flight OAuth 2.1 PKCE authorization flow tracked by single-use state nonce.
#[derive(Debug, Clone)]
pub struct PendingOAuthFlow {
    pub server_id: String,
    pub server_name: String,
    pub resource_url: String,
    pub auth_epoch: i64,
    pub token_endpoint: String,
    pub client_id: String,
    pub client_secret: Option<String>,
    pub redirect_uri: String,
    pub code_verifier: String,
    pub expires_at: Instant,
}

/// Bounded, single-use in-memory store for active OAuth 2.1 PKCE state nonces.
#[derive(Clone, Default)]
pub struct PendingOAuthStore {
    inner: Arc<Mutex<HashMap<String, PendingOAuthFlow>>>,
}

impl PendingOAuthStore {
    pub fn insert(&self, state: String, flow: PendingOAuthFlow) -> Result<()> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| anyhow::anyhow!("oauth state lock poisoned"))?;
        let now = Instant::now();
        guard.retain(|_, f| f.expires_at > now);
        if guard.len() >= MAX_PENDING_OAUTH_FLOWS {
            bail!("too many pending OAuth flows (limit {MAX_PENDING_OAUTH_FLOWS})");
        }
        guard.insert(state, flow);
        Ok(())
    }

    pub fn take(&self, state: &str) -> Result<PendingOAuthFlow> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| anyhow::anyhow!("oauth state lock poisoned"))?;
        let now = Instant::now();
        guard.retain(|_, f| f.expires_at > now);
        guard
            .remove(state)
            .ok_or_else(|| anyhow::anyhow!("invalid or expired OAuth state parameter"))
    }

    /// Removes all pending OAuth flows targeting `server_id` (e.g. after server deletion).
    pub fn invalidate_server(&self, server_id: &str) {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.retain(|_, f| f.server_id != server_id);
    }

    /// Removes pending OAuth flows for `server_id` whose `auth_epoch` no longer matches.
    pub fn invalidate_stale_for_server(&self, server_id: &str, auth_epoch: i64) {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.retain(|_, f| f.server_id != server_id || f.auth_epoch == auth_epoch);
    }
}

/// Result returned when starting an OAuth 2.1 PKCE authorization flow.
#[derive(Debug, Clone, serde::Serialize)]
pub struct StartedOAuthFlow {
    pub server_id: String,
    pub authorize_url: String,
    pub redirect_uri: String,
    pub expires_in_secs: u64,
}

/// Runs RFC 9728 + RFC 8414 discovery, optional RFC 7591 DCR, and PKCE S256 flow registration.
pub async fn start_oauth_flow(
    pool: &SqlitePool,
    server: &McpHubServerRecord,
    callback_override: Option<&str>,
    oauth_store: &PendingOAuthStore,
) -> Result<StartedOAuthFlow> {
    if server.transport != "http" || server.auth_mode != "oauth2" {
        bail!(
            "server `{}` is not configured for OAuth 2.1 HTTP transport",
            server.name
        );
    }
    let endpoint_url = server
        .endpoint_url
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("server `{}` has no endpoint_url", server.name))?;
    let resource_url = validate_mcp_endpoint_url(endpoint_url)?;
    let allow_loopback = is_loopback_url(&resource_url);
    let redirect_uri = resolve_oauth_callback_url(callback_override)?;

    let (issuer, discovered_scopes) =
        discover_authorization_server(&resource_url, allow_loopback).await?;
    let meta = fetch_auth_server_metadata(&issuer, allow_loopback).await?;
    let auth_ep = validate_oauth_discovered_url(&meta.authorization_endpoint, allow_loopback)?;
    let token_ep = validate_oauth_discovered_url(&meta.token_endpoint, allow_loopback)?;
    let reg_ep = match meta.registration_endpoint.as_deref() {
        Some(raw) => Some(validate_oauth_discovered_url(raw, allow_loopback)?),
        None => None,
    };

    let (client_id, client_secret) = resolve_oauth_client(
        server,
        &issuer,
        reg_ep.as_deref(),
        &redirect_uri,
        allow_loopback,
    )
    .await?;

    let guard = OAuthWriteGuard {
        endpoint_url: &resource_url,
        auth_epoch: server.auth_epoch,
        token_epoch: None,
        access_token: None,
    };
    let saved = save_oauth_discovery(
        pool,
        &server.id,
        guard,
        meta.issuer.as_deref().unwrap_or(&issuer),
        &auth_ep,
        &token_ep,
        reg_ep.as_deref(),
        &client_id,
        client_secret.as_deref(),
    )
    .await?;
    if !saved {
        bail!(
            "MCP hub server `{}` was modified or deleted during OAuth discovery",
            server.name
        );
    }

    let state = random_b64url(24)?;
    let code_verifier = random_b64url(32)?;
    let code_challenge = pkce_s256_challenge(&code_verifier);
    let scopes = server
        .oauth_scopes
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .or(discovered_scopes);
    let authorize_url = build_authorize_url(
        &auth_ep,
        &client_id,
        &redirect_uri,
        &state,
        &code_challenge,
        &resource_url,
        scopes.as_deref(),
    )?;

    oauth_store.insert(
        state,
        PendingOAuthFlow {
            server_id: server.id.clone(),
            server_name: server.name.clone(),
            resource_url,
            auth_epoch: server.auth_epoch,
            token_endpoint: token_ep,
            client_id,
            client_secret,
            redirect_uri: redirect_uri.clone(),
            code_verifier,
            expires_at: Instant::now() + OAUTH_FLOW_TTL,
        },
    )?;

    Ok(StartedOAuthFlow {
        server_id: server.id.clone(),
        authorize_url,
        redirect_uri,
        expires_in_secs: OAUTH_FLOW_TTL.as_secs(),
    })
}

async fn resolve_oauth_client(
    server: &McpHubServerRecord,
    issuer: &str,
    registration_endpoint: Option<&str>,
    redirect_uri: &str,
    allow_loopback: bool,
) -> Result<(String, Option<String>)> {
    if let Some(cid) = server
        .oauth_client_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Ok((cid.to_owned(), server.oauth_client_secret.clone()));
    }
    if let Some(reg_url) = registration_endpoint {
        return register_dynamic_client(reg_url, redirect_uri, allow_loopback).await;
    }
    bail!(
        "OAuth server `{issuer}` does not advertise Dynamic Client Registration; supply a static oauth_client_id"
    )
}

/// Completes the OAuth 2.1 callback by exchanging the authorization code + PKCE verifier for tokens.
pub async fn complete_oauth_callback(
    pool: &SqlitePool,
    state_param: &str,
    code: &str,
    oauth_store: &PendingOAuthStore,
) -> Result<(String, String)> {
    let flow = oauth_store.take(state_param.trim())?;
    let current = get_mcp_hub_server(pool, &flow.server_id)
        .await?
        .ok_or_else(|| {
            anyhow::anyhow!(
                "MCP hub server `{}` was deleted before OAuth completed",
                flow.server_name
            )
        })?;
    if current.transport != "http"
        || current.auth_mode != "oauth2"
        || current.endpoint_url.as_deref() != Some(flow.resource_url.as_str())
        || current.auth_epoch != flow.auth_epoch
    {
        bail!(
            "MCP hub server `{}` was reconfigured before OAuth completed; restart connection",
            flow.server_name
        );
    }

    let mut form: Vec<(&str, String)> = vec![
        ("grant_type", "authorization_code".to_owned()),
        ("code", code.trim().to_owned()),
        ("redirect_uri", flow.redirect_uri.clone()),
        ("client_id", flow.client_id.clone()),
        ("code_verifier", flow.code_verifier.clone()),
        ("resource", flow.resource_url.clone()),
    ];
    if let Some(secret) = flow.client_secret.as_deref() {
        form.push(("client_secret", secret.to_owned()));
    }
    let allow_loopback = is_loopback_url(&flow.resource_url);
    let token_ep = validate_oauth_discovered_url(&flow.token_endpoint, allow_loopback)?;
    let token_resp = exchange_token_form(&token_ep, &form, allow_loopback).await?;
    let expires_at = token_resp
        .expires_in
        .filter(|&s| s > 0)
        .map(|s| now_epoch_secs().saturating_add(s));
    let guard = OAuthWriteGuard {
        endpoint_url: &flow.resource_url,
        auth_epoch: flow.auth_epoch,
        token_epoch: None,
        access_token: None,
    };
    let saved = save_oauth_tokens(
        pool,
        &flow.server_id,
        guard,
        &token_resp.access_token,
        token_resp.refresh_token.as_deref(),
        expires_at,
    )
    .await?;
    if !saved {
        bail!(
            "MCP hub server `{}` was modified or deleted before OAuth tokens could be saved; restart connection",
            flow.server_name
        );
    }
    Ok((flow.server_id, current.name))
}

/// Ensures an `OAuth2` server has a fresh access token, performing a single-flight refresh if needed.
///
/// Returns `(access_token, token_epoch)`. When `failed` is `Some((tok, epoch))` (retry after an
/// upstream 401), a waiting caller skips the refresh if another task or manual OAuth reconnect has
/// already rotated `latest` away from `(tok, epoch)`.
pub async fn ensure_fresh_oauth_token(
    pool: &SqlitePool,
    server: &McpHubServerRecord,
    failed: Option<(&str, i64)>,
) -> Result<(String, i64)> {
    let force_refresh = failed.is_some();
    let now = now_epoch_secs();
    let needs_refresh = force_refresh
        || server.access_token.as_deref().is_none_or(str::is_empty)
        || server
            .token_expires_at
            .is_some_and(|exp| exp <= now.saturating_add(TOKEN_REFRESH_SKEW_SECS));
    if !needs_refresh && let Some(tok) = server.access_token.as_deref() {
        return Ok((tok.to_owned(), server.token_epoch));
    }

    let lock = refresh_lock_for(&server.id);
    let _guard = lock.lock().await;
    let latest = get_mcp_hub_server(pool, &server.id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("MCP hub server `{}` no longer exists", server.id))?;
    if latest.transport != "http"
        || latest.auth_mode != "oauth2"
        || latest.endpoint_url != server.endpoint_url
        || latest.auth_epoch != server.auth_epoch
    {
        bail!(
            "MCP hub server `{}` was reconfigured; retry request",
            server.name
        );
    }
    let now = now_epoch_secs();
    let token_already_rotated = failed.is_some_and(|(failed_tok, failed_epoch)| {
        latest.token_epoch != failed_epoch || latest.access_token.as_deref() != Some(failed_tok)
    });
    if (!force_refresh || token_already_rotated)
        && let Some(tok) = latest.access_token.as_deref().filter(|s| !s.is_empty())
        && latest
            .token_expires_at
            .is_none_or(|exp| exp > now.saturating_add(TOKEN_REFRESH_SKEW_SECS))
    {
        return Ok((tok.to_owned(), latest.token_epoch));
    }

    let Some(expected_endpoint) = latest.endpoint_url.as_deref() else {
        bail!("MCP hub server `{}` has no endpoint_url", latest.name);
    };
    let guard = OAuthWriteGuard {
        endpoint_url: expected_endpoint,
        auth_epoch: latest.auth_epoch,
        token_epoch: Some(latest.token_epoch),
        access_token: None,
    };
    perform_token_refresh(pool, &latest, guard).await
}

async fn perform_token_refresh(
    pool: &SqlitePool,
    latest: &McpHubServerRecord,
    guard: OAuthWriteGuard<'_>,
) -> Result<(String, i64)> {
    let Some(refresh_tok) = latest
        .refresh_token
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
    else {
        return expire_or_use_concurrent_token(
            pool,
            latest,
            guard,
            "Access token expired and no refresh token is stored; reconnect required.",
            anyhow::anyhow!(
                "OAuth token expired for `{}`; reconnect required",
                latest.name
            ),
        )
        .await;
    };
    let Some(token_ep) = latest.oauth_token_endpoint.as_deref() else {
        return expire_or_use_concurrent_token(
            pool,
            latest,
            guard,
            "Missing token endpoint metadata; reconnect required.",
            anyhow::anyhow!("missing token endpoint for `{}`", latest.name),
        )
        .await;
    };
    let allow_loopback = is_loopback_url(guard.endpoint_url);
    let token_ep = validate_oauth_discovered_url(token_ep, allow_loopback)?;
    let client_id = latest.oauth_client_id.as_deref().unwrap_or_default();
    let mut form: Vec<(&str, String)> = vec![
        ("grant_type", "refresh_token".to_owned()),
        ("refresh_token", refresh_tok),
        ("client_id", client_id.to_owned()),
    ];
    if let Some(secret) = latest.oauth_client_secret.as_deref() {
        form.push(("client_secret", secret.to_owned()));
    }
    match exchange_token_form(&token_ep, &form, allow_loopback).await {
        Ok(resp) => {
            let expires_at = resp
                .expires_in
                .filter(|&s| s > 0)
                .map(|s| now_epoch_secs().saturating_add(s));
            let saved = save_oauth_tokens(
                pool,
                &latest.id,
                guard,
                &resp.access_token,
                resp.refresh_token.as_deref(),
                expires_at,
            )
            .await?;
            if saved {
                return Ok((resp.access_token, latest.token_epoch.saturating_add(1)));
            }
            if let Some(fresh) = load_concurrent_fresh_token(pool, &latest.id, guard).await {
                return Ok(fresh);
            }
            bail!(
                "MCP hub server `{}` was reconfigured or deleted during token refresh",
                latest.name
            )
        }
        Err(err) => {
            if let Some(fresh) = load_concurrent_fresh_token(pool, &latest.id, guard).await {
                return Ok(fresh);
            }
            let msg = format!("Token refresh failed: {err}");
            expire_or_use_concurrent_token(pool, latest, guard, &msg, err).await
        }
    }
}

async fn expire_or_use_concurrent_token(
    pool: &SqlitePool,
    latest: &McpHubServerRecord,
    guard: OAuthWriteGuard<'_>,
    reason: &str,
    err: anyhow::Error,
) -> Result<(String, i64)> {
    let updated =
        update_server_status_if_unchanged(pool, &latest.id, guard, "auth_expired", Some(reason))
            .await
            .unwrap_or(false);
    if !updated && let Some(fresh) = load_concurrent_fresh_token(pool, &latest.id, guard).await {
        return Ok(fresh);
    }
    Err(err)
}

async fn load_concurrent_fresh_token(
    pool: &SqlitePool,
    server_id: &str,
    guard: OAuthWriteGuard<'_>,
) -> Option<(String, i64)> {
    let cur = get_mcp_hub_server(pool, server_id).await.ok().flatten()?;
    let now = now_epoch_secs();
    if cur.transport == "http"
        && cur.auth_mode == "oauth2"
        && cur.endpoint_url.as_deref() == Some(guard.endpoint_url)
        && cur.auth_epoch == guard.auth_epoch
        && guard.token_epoch.is_none_or(|prev| cur.token_epoch != prev)
        && cur
            .token_expires_at
            .is_none_or(|exp| exp > now.saturating_add(TOKEN_REFRESH_SKEW_SECS))
        && let Some(tok) = cur.access_token.filter(|s| !s.is_empty())
    {
        return Some((tok, cur.token_epoch));
    }
    None
}
