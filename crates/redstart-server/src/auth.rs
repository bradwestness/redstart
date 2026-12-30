//! Request authentication middleware and Tailscale `WhoIs` principal resolution.

use std::net::{IpAddr, SocketAddr};

use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderMap, header};
use axum::middleware::Next;
use axum::response::IntoResponse as _;
use axum::response::Response;
use tracing::warn;

pub use crate::auth_types::{
    AuthKind, AuthPrincipal, CallerAuthSummary, CapabilitySet, DEFAULT_TAILSCALE_PEER_TAGS,
    RequestAuth, TailscaleAuthConfig, TailscaleAuthMode, required_capability_for_mcp_payload,
};
use crate::server::{RouterState, constant_time_eq, has_proxy_headers};
use crate::tailscale_whois::{
    TailscaleAclGrant, TailscaleSelfInfo, TailscaleWhoIs, extract_forwarded_tailscale_ip,
    is_tailscale_ip, node_matches_tailnet_suffix,
};
use crate::web_session::has_valid_session_cookie;
/// Axum middleware resolving `AuthPrincipal` once per request, attaching it to extensions,
/// and enforcing route capability policies for authenticated restricted principals.
pub(crate) async fn auth_middleware(
    State(state): State<RouterState>,
    mut req: Request,
    next: Next,
) -> Response {
    let peer_addr = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ci| ci.0);
    let query_token = req.uri().query().and_then(extract_query_token);
    let mut principal = resolve_request_principal(
        state.app.token.as_deref().map(String::as_str),
        &state.tailscale_auth,
        peer_addr,
        req.headers(),
        query_token.as_deref(),
    )
    .await;
    principal.peer_is_loopback = peer_addr.is_none_or(|a| a.ip().to_canonical().is_loopback());
    if principal.is_authenticated()
        && !principal.has(CapabilitySet::ALL)
        && let Some(required) = required_capability_for_route(req.method(), req.uri().path())
        && !principal.has(required)
    {
        return (
            axum::http::StatusCode::FORBIDDEN,
            axum::Json(serde_json::json!({
                "error": "Insufficient Tailscale capability for this operation",
                "required": required.to_names(),
            })),
        )
            .into_response();
    }
    req.extensions_mut().insert(principal);
    next.run(req).await
}

/// Maps an HTTP method + path to the minimum `CapabilitySet` required for authenticated
/// restricted principals (such as `tag:redstart` or `tag:redstart-sandbox` peers).
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn required_capability_for_route(
    method: &axum::http::Method,
    raw_path: &str,
) -> Option<CapabilitySet> {
    let path = raw_path.strip_prefix("/acp").unwrap_or(raw_path);
    let path = if path.is_empty() { "/" } else { path };
    let is_read = matches!(*method, axum::http::Method::GET | axum::http::Method::HEAD);

    if matches!(
        path,
        "/healthz"
            | "/favicon.ico"
            | "/manifest.webmanifest"
            | "/sw.js"
            | "/api/mcp-oauth/callback"
    ) || path.starts_with("/assets/")
        || path.starts_with("/pwa/")
    {
        return None;
    }
    if matches!(path, "/pair" | "/pair.svg" | "/ws/pty") || path.starts_with("/api/pty/") {
        return Some(CapabilitySet::ALL);
    }
    if path == "/ws/vdisplay" || path.starts_with("/api/vdisplay/") {
        return Some(CapabilitySet::DESKTOP);
    }
    if path == "/api/host/manifest" || path == "/host/stats" {
        return Some(CapabilitySet::FLEET_READ);
    }
    if path.starts_with("/mcp-proxy/") {
        return Some(CapabilitySet::MCP_PROXY);
    }
    if path == "/mcp" || path.starts_with("/mcp/ctx/") {
        return None;
    }
    if path.starts_with("/api/fleet/peers")
        || path == "/api/fleet/prefs"
        || path.starts_with("/partials/fleet/peers")
        || path.starts_with("/api/hosts")
        || path.starts_with("/partials/hosts")
    {
        return Some(if is_read {
            CapabilitySet::FLEET_READ
        } else {
            CapabilitySet::PEER_ADMIN
        });
    }
    if path.starts_with("/api/fleet/ops/") {
        return Some(CapabilitySet::ALL);
    }
    let fw = CapabilitySet::FLEET_EXEC.union(CapabilitySet::WORKSPACE);
    if path.starts_with("/api/fleet/worktree/") {
        return Some(fw);
    }
    if path == "/api/fleet/teleport" {
        return Some(fw.union(CapabilitySet::SESSIONS));
    }
    if path.starts_with("/api/fleet/matrix") {
        let caps = if is_read {
            CapabilitySet::FLEET_READ.union(CapabilitySet::WORKSPACE)
        } else {
            fw.union(CapabilitySet::HOST_OPS)
        };
        return Some(caps);
    }
    if path == "/api/fleet/dirs" {
        return Some(CapabilitySet::FLEET_READ.union(CapabilitySet::WORKSPACE));
    }
    if path.starts_with("/api/fleet/search")
        || path.starts_with("/api/fleet/inbox")
        || path.starts_with("/api/fleet/schedules")
        || path.starts_with("/api/fleet/sessions")
        || path.starts_with("/api/fleet/launch-targets")
        || path.starts_with("/api/fleet/launch")
        || path.starts_with("/partials/fleet/search")
        || path.starts_with("/partials/fleet/inbox")
        || path.starts_with("/partials/fleet/schedules")
    {
        return Some(if is_read {
            CapabilitySet::FLEET_READ.union(CapabilitySet::SESSIONS)
        } else {
            CapabilitySet::FLEET_EXEC.union(CapabilitySet::SESSIONS)
        });
    }
    if path.starts_with("/api/server/update")
        || path == "/api/fleet/update"
        || path == "/api/fleet/wol"
        || path == "/partials/fleet/update"
        || path.starts_with("/api/push")
        || path.starts_with("/api/speakers")
        || path.starts_with("/api/mcp-hub")
        || path == "/auth/logout"
        || (path.starts_with("/api/agents/") && path.ends_with("/restart"))
    {
        return Some(CapabilitySet::HOST_OPS);
    }
    if path.starts_with("/api/fleet/") || path.starts_with("/partials/fleet/") {
        return Some(if is_read {
            CapabilitySet::FLEET_READ
        } else {
            CapabilitySet::FLEET_EXEC
        });
    }
    if path.starts_with("/workspace/")
        || path.starts_with("/api/uploads")
        || path.starts_with("/api/render")
        || path.starts_with("/api/highlight")
    {
        return Some(CapabilitySet::WORKSPACE);
    }
    Some(CapabilitySet::SESSIONS)
}

/// Resolves the caller's `AuthPrincipal` using token/cookie credentials first, then verified
/// Tailscale `WhoIs` identity when enabled.
pub async fn resolve_request_principal(
    expected_token: Option<&str>,
    ts_cfg: &TailscaleAuthConfig,
    peer_addr: Option<SocketAddr>,
    headers: &HeaderMap,
    query_token: Option<&str>,
) -> AuthPrincipal {
    let expected = expected_token.map(str::trim).filter(|s| !s.is_empty());

    // 1. Check explicit token / signed cookie first (fast path; avoids WhoIs subprocess calls).
    if let Some(tok) = expected
        && let Some(kind) = match_token_credential(tok, headers, query_token)
    {
        return AuthPrincipal::full_owner(kind);
    }

    // 2. Check Tailscale identity if enabled (`auto` or `on`) and caller arrived over Tailscale.
    if ts_cfg.mode != TailscaleAuthMode::Off
        && let Some((caller_ip, via_serve_proxy)) =
            extract_verified_tailscale_caller_ip(peer_addr, headers)
    {
        return resolve_tailscale_principal(ts_cfg, caller_ip, via_serve_proxy, headers).await;
    }

    // 3. When no static token is configured, allow direct unproxied local loopback access (and
    //    unit-test `oneshot` calls without `ConnectInfo` or proxy headers), but fail closed for
    //    non-loopback sockets or proxied requests that did not verify via Tailscale.
    if expected.is_none() {
        let remote_socket = peer_addr.is_some_and(|a| !a.ip().to_canonical().is_loopback());
        if ts_cfg.mode != TailscaleAuthMode::Off && (has_proxy_headers(headers) || remote_socket) {
            return AuthPrincipal::unauthenticated();
        }
        return AuthPrincipal::full_owner(AuthKind::NoAuthConfigured);
    }

    AuthPrincipal::unauthenticated()
}

fn match_token_credential(
    expected: &str,
    headers: &HeaderMap,
    query_token: Option<&str>,
) -> Option<AuthKind> {
    if let Some(auth_value) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        && let Some(bearer) = auth_value.strip_prefix("Bearer ")
        && constant_time_eq(bearer.as_bytes(), expected.as_bytes())
    {
        return Some(AuthKind::BearerToken);
    }
    if has_valid_session_cookie(headers, expected) {
        return Some(AuthKind::SessionCookie);
    }
    if let Some(provided) = query_token
        && constant_time_eq(provided.as_bytes(), expected.as_bytes())
    {
        return Some(AuthKind::QueryToken);
    }
    None
}

/// Extracts the caller's Tailscale IP strictly from a trusted transport boundary:
/// - Direct Tailscale CGNAT/ULA TCP peer address (`via_serve_proxy = false`), OR
/// - Loopback TCP peer address with a valid Tailscale IP in `X-Forwarded-For` (`via_serve_proxy = true`).
///
/// Never trusts forwarded headers from non-loopback sockets or absent `ConnectInfo`.
fn extract_verified_tailscale_caller_ip(
    peer_addr: Option<SocketAddr>,
    headers: &HeaderMap,
) -> Option<(IpAddr, bool)> {
    let addr = peer_addr?;
    let peer_ip = addr.ip().to_canonical();
    if is_tailscale_ip(peer_ip) {
        return Some((peer_ip, false));
    }
    if peer_ip.is_loopback()
        && let Some(xff) = headers
            .get_all("x-forwarded-for")
            .iter()
            .next_back()
            .and_then(|v| v.to_str().ok())
        && let Some(ts_ip) = extract_forwarded_tailscale_ip(xff)
    {
        return Some((ts_ip, true));
    }
    None
}

async fn resolve_tailscale_principal(
    cfg: &TailscaleAuthConfig,
    caller_ip: IpAddr,
    via_serve_proxy: bool,
    headers: &HeaderMap,
) -> AuthPrincipal {
    let self_info = cfg.provider.self_info().await;
    if !self_info.available {
        return AuthPrincipal::unauthenticated();
    }
    let Some(self_suffix) = self_info.tailnet_suffix.as_deref() else {
        return AuthPrincipal::unauthenticated();
    };

    let Some(whois) = cfg.provider.whois(caller_ip).await else {
        return AuthPrincipal::unauthenticated();
    };

    // Enforce same-tailnet membership (external shared-in nodes belong to Stage 6).
    if !node_matches_tailnet_suffix(&whois.node_name, self_suffix) {
        warn!(
            node = %whois.node_name,
            expected_suffix = %self_suffix,
            "Rejected Tailscale caller from foreign tailnet"
        );
        return AuthPrincipal::unauthenticated();
    }

    // Cross-check `Tailscale-User-Login` header when proxied via `tailscale serve`.
    // User-owned nodes (`whois.login_name.is_some()`) MUST carry matching `Tailscale-User-Login`;
    // tagged nodes (`whois.login_name == None`) MUST NOT carry `Tailscale-User-Login`.
    if via_serve_proxy {
        let hdr_login = headers
            .get("tailscale-user-login")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        match (whois.login_name.as_deref(), hdr_login) {
            (Some(w_login), Some(h_login)) if w_login.eq_ignore_ascii_case(h_login) => {}
            (None, None) => {}
            (w_login, h_login) => {
                warn!(
                    header_login = ?h_login,
                    whois_login = ?w_login,
                    ip = %caller_ip,
                    "Rejected missing or mismatched Tailscale-User-Login header vs tailscaled WhoIs"
                );
                return AuthPrincipal::unauthenticated();
            }
        }
    }

    classify_whois_principal(cfg, &self_info, whois)
}

fn classify_whois_principal(
    cfg: &TailscaleAuthConfig,
    self_info: &TailscaleSelfInfo,
    whois: TailscaleWhoIs,
) -> AuthPrincipal {
    let grant_caps = caps_from_acl_grants(&whois.redstart_grants);
    let grant_role = role_from_acl_grants(&whois.redstart_grants);

    if !whois.tags.is_empty() {
        return classify_tagged_node(cfg, whois, grant_caps, grant_role);
    }

    if is_owner_whois(cfg, self_info, &whois) || grant_role == Some("owner") {
        return AuthPrincipal {
            kind: AuthKind::TailscaleOwner,
            capabilities: CapabilitySet::ALL,
            login: whois.login_name,
            node_name: Some(whois.node_name),
            stable_id: Some(whois.stable_id),
            tags: Vec::new(),
            role: Some("owner"),
            peer_is_loopback: false,
        };
    }

    if grant_caps != CapabilitySet::EMPTY || grant_role.is_some() {
        let (role, base_caps) = match grant_role {
            Some("sandbox") => ("sandbox", CapabilitySet::SANDBOX_PEER_DEFAULT),
            Some("host") => ("host", CapabilitySet::HOST_PEER_DEFAULT),
            _ => ("peer", CapabilitySet::EMPTY),
        };
        return AuthPrincipal {
            kind: AuthKind::TailscalePeer,
            capabilities: base_caps.union(grant_caps),
            login: whois.login_name,
            node_name: Some(whois.node_name),
            stable_id: Some(whois.stable_id),
            tags: Vec::new(),
            role: Some(role),
            peer_is_loopback: false,
        };
    }
    AuthPrincipal::unauthenticated()
}

fn classify_tagged_node(
    cfg: &TailscaleAuthConfig,
    whois: TailscaleWhoIs,
    grant_caps: CapabilitySet,
    grant_role: Option<&'static str>,
) -> AuthPrincipal {
    let is_sandbox_tag = whois.tags.iter().any(|t| t == "tag:redstart-sandbox");
    let is_trusted_tag = whois
        .tags
        .iter()
        .any(|t| cfg.trusted_peer_tags.iter().any(|allowed| allowed == t));
    if !is_trusted_tag && grant_caps == CapabilitySet::EMPTY && grant_role.is_none() {
        return AuthPrincipal::unauthenticated();
    }

    let (role, base_caps) = match grant_role {
        Some("owner") => ("owner", CapabilitySet::ALL),
        Some("sandbox") => ("sandbox", CapabilitySet::SANDBOX_PEER_DEFAULT),
        Some("host") => ("host", CapabilitySet::HOST_PEER_DEFAULT),
        _ if is_sandbox_tag => ("sandbox", CapabilitySet::SANDBOX_PEER_DEFAULT),
        _ if is_trusted_tag => ("host", CapabilitySet::HOST_PEER_DEFAULT),
        _ => ("peer", CapabilitySet::EMPTY),
    };
    let capabilities = base_caps.union(grant_caps);
    let kind = if role == "owner" {
        AuthKind::TailscaleOwner
    } else {
        AuthKind::TailscalePeer
    };
    AuthPrincipal {
        kind,
        capabilities,
        login: None,
        node_name: Some(whois.node_name),
        stable_id: Some(whois.stable_id),
        tags: whois.tags,
        role: Some(role),
        peer_is_loopback: false,
    }
}

fn is_owner_whois(
    cfg: &TailscaleAuthConfig,
    self_info: &TailscaleSelfInfo,
    whois: &TailscaleWhoIs,
) -> bool {
    if !cfg.owner_logins.is_empty() {
        return whois.login_name.as_deref().is_some_and(|login| {
            cfg.owner_logins
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(login))
        });
    }
    if let (Some(self_uid), Some(caller_uid)) = (self_info.user_id, whois.user_id)
        && self_uid == caller_uid
    {
        return true;
    }
    if let (Some(self_login), Some(caller_login)) =
        (self_info.login_name.as_deref(), whois.login_name.as_deref())
        && self_login.eq_ignore_ascii_case(caller_login)
    {
        return true;
    }
    false
}

fn caps_from_acl_grants(grants: &[TailscaleAclGrant]) -> CapabilitySet {
    let mut set = CapabilitySet::EMPTY;
    for grant in grants {
        set = set.union(CapabilitySet::from_names(&grant.capabilities));
    }
    set
}

fn role_from_acl_grants(grants: &[TailscaleAclGrant]) -> Option<&'static str> {
    let mut best: Option<&'static str> = None;
    for grant in grants {
        match grant.role.as_deref() {
            Some("owner") => return Some("owner"),
            Some("host") => best = Some("host"),
            Some("sandbox") if best.is_none() => best = Some("sandbox"),
            _ => {}
        }
    }
    best
}

fn extract_query_token(query: &str) -> Option<String> {
    for pair in query.split('&') {
        let Some((k, v)) = pair.split_once('=') else {
            continue;
        };
        if k == "token" {
            return Some(percent_decode_lossy(v));
        }
    }
    None
}

fn percent_decode_lossy(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let (Some(hi), Some(lo)) = (
                    (bytes[i + 1] as char).to_digit(16),
                    (bytes[i + 2] as char).to_digit(16),
                ) {
                    #[allow(clippy::cast_possible_truncation)]
                    out.push(((hi << 4) | lo) as u8);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}
