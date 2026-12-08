use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderValue};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::fleet_client::read_bounded_bytes;
use crate::mcp_hub_types::{oauth_issuers_match, validate_oauth_discovered_url};
use crate::mcp_hub_url::{DnsIpPolicy, is_metadata_domain, parse_ip_host};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const OAUTH_HTTP_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_OAUTH_META_BYTES: usize = 64 * 1024;

type LookupFuture = Pin<Box<dyn Future<Output = std::io::Result<Vec<SocketAddr>>> + Send>>;
type LookupFn = Arc<dyn Fn(String) -> LookupFuture + Send + Sync>;

struct DnsPolicyResolver {
    policy: DnsIpPolicy,
    lookup: LookupFn,
}

impl DnsPolicyResolver {
    fn system(policy: DnsIpPolicy) -> Self {
        Self {
            policy,
            lookup: Arc::new(|host| {
                Box::pin(async move {
                    let addrs = tokio::net::lookup_host((host.as_str(), 0)).await?;
                    Ok(addrs.collect())
                })
            }),
        }
    }

    #[cfg(test)]
    fn with_lookup<F>(policy: DnsIpPolicy, lookup: F) -> Self
    where
        F: Fn(String) -> std::io::Result<Vec<SocketAddr>> + Send + Sync + 'static,
    {
        let lookup = Arc::new(lookup);
        Self {
            policy,
            lookup: Arc::new(move |host| {
                let f = Arc::clone(&lookup);
                Box::pin(async move { f(host) })
            }),
        }
    }
}

impl reqwest::dns::Resolve for DnsPolicyResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let policy = self.policy;
        let lookup = Arc::clone(&self.lookup);
        let host = name.as_str().to_owned();
        Box::pin(async move {
            if is_metadata_domain(&host) {
                return Err(Box::new(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    format!("DNS host `{host}` is a blocked metadata domain"),
                ))
                    as Box<dyn std::error::Error + Send + Sync>);
            }
            let resolved = if let Some(ip) = parse_ip_host(&host) {
                vec![SocketAddr::new(ip, 0)]
            } else {
                lookup(host.clone())
                    .await
                    .map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send + Sync>)?
            };
            let validated = policy
                .validate_resolved_addrs(&host, resolved)
                .map_err(|e| {
                    Box::new(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        e.to_string(),
                    )) as Box<dyn std::error::Error + Send + Sync>
                })?;
            let addrs: reqwest::dns::Addrs = Box::new(validated.into_iter());
            Ok(addrs)
        })
    }
}

fn build_policy_http_client(resolver: DnsPolicyResolver) -> Result<reqwest::Client, String> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(OAUTH_HTTP_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .dns_resolver(Arc::new(resolver))
        .user_agent(concat!("redstart-mcp-hub/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| format!("failed building MCP hub HTTP client: {e}"))
}

static MCP_ENDPOINT_CLIENT: LazyLock<Result<reqwest::Client, String>> =
    LazyLock::new(|| build_policy_http_client(DnsPolicyResolver::system(DnsIpPolicy::McpEndpoint)));
static OAUTH_REMOTE_CLIENT: LazyLock<Result<reqwest::Client, String>> = LazyLock::new(|| {
    build_policy_http_client(DnsPolicyResolver::system(DnsIpPolicy::OAuthRemoteOnly))
});
static OAUTH_LOOPBACK_CLIENT: LazyLock<Result<reqwest::Client, String>> = LazyLock::new(|| {
    build_policy_http_client(DnsPolicyResolver::system(DnsIpPolicy::OAuthAllowLoopback))
});

/// Returns a pooled `reqwest::Client` enforcing `policy` on every DNS resolution and disabling redirects.
pub(crate) fn mcp_hub_http_client(policy: DnsIpPolicy) -> Result<&'static reqwest::Client> {
    let slot = match policy {
        DnsIpPolicy::McpEndpoint => &*MCP_ENDPOINT_CLIENT,
        DnsIpPolicy::OAuthRemoteOnly => &*OAUTH_REMOTE_CLIENT,
        DnsIpPolicy::OAuthAllowLoopback => &*OAUTH_LOOPBACK_CLIENT,
    };
    slot.as_ref().map_err(|e| anyhow::anyhow!("{e}"))
}

/// Computes an RFC 7636 PKCE S256 `code_challenge` from `code_verifier`.
#[must_use]
pub fn pkce_s256_challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// Generates a cryptographically random base64url token of `num_bytes` bytes.
pub(crate) fn random_b64url(num_bytes: usize) -> Result<String> {
    let mut buf = vec![0u8; num_bytes];
    getrandom::fill(&mut buf).map_err(|e| anyhow::anyhow!("CSPRNG failed: {e}"))?;
    Ok(URL_SAFE_NO_PAD.encode(buf))
}

pub(crate) fn build_authorize_url(
    auth_ep: &str,
    client_id: &str,
    redirect_uri: &str,
    state: &str,
    code_challenge: &str,
    resource_url: &str,
    scopes: Option<&str>,
) -> Result<String> {
    let mut auth_url = reqwest::Url::parse(auth_ep)?;
    {
        let mut pairs = auth_url.query_pairs_mut();
        pairs.append_pair("response_type", "code");
        pairs.append_pair("client_id", client_id);
        pairs.append_pair("redirect_uri", redirect_uri);
        pairs.append_pair("state", state);
        pairs.append_pair("code_challenge", code_challenge);
        pairs.append_pair("code_challenge_method", "S256");
        pairs.append_pair("resource", resource_url);
        if let Some(sc) = scopes {
            pairs.append_pair("scope", sc);
        }
    }
    Ok(auth_url.to_string())
}

#[derive(Debug, Deserialize)]
struct ProtectedResourceMeta {
    #[serde(default)]
    authorization_servers: Vec<String>,
    #[serde(default)]
    scopes_supported: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct AuthServerMeta {
    #[serde(default)]
    pub(crate) issuer: Option<String>,
    pub(crate) authorization_endpoint: String,
    pub(crate) token_endpoint: String,
    #[serde(default)]
    pub(crate) registration_endpoint: Option<String>,
}

#[derive(Debug, Deserialize)]
struct DcrResponse {
    client_id: String,
    #[serde(default)]
    client_secret: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct TokenEndpointResponse {
    pub(crate) access_token: String,
    #[serde(default)]
    pub(crate) refresh_token: Option<String>,
    #[serde(default)]
    pub(crate) expires_in: Option<i64>,
}

pub(crate) async fn discover_authorization_server(
    resource_url: &str,
    allow_loopback: bool,
) -> Result<(String, Option<String>)> {
    let parsed = reqwest::Url::parse(resource_url)?;
    let origin = parsed.origin().ascii_serialization();
    let path = parsed.path().trim_end_matches('/');

    let mut candidates = Vec::new();
    if !path.is_empty() && path != "/" {
        candidates.push(format!(
            "{origin}/.well-known/oauth-protected-resource{path}"
        ));
    }
    candidates.push(format!("{origin}/.well-known/oauth-protected-resource"));

    for url in candidates {
        if let Ok(meta) =
            fetch_json_bounded::<ProtectedResourceMeta>(&url, DnsIpPolicy::McpEndpoint).await
            && let Some(auth_srv) = meta.authorization_servers.into_iter().next()
        {
            let issuer = validate_oauth_discovered_url(&auth_srv, allow_loopback)?;
            let scopes =
                (!meta.scopes_supported.is_empty()).then(|| meta.scopes_supported.join(" "));
            return Ok((issuer, scopes));
        }
    }
    Ok((
        validate_oauth_discovered_url(&origin, allow_loopback)?,
        None,
    ))
}

pub(crate) async fn fetch_auth_server_metadata(
    issuer: &str,
    allow_loopback: bool,
) -> Result<AuthServerMeta> {
    let policy = DnsIpPolicy::for_oauth(allow_loopback);
    let trimmed = issuer.trim_end_matches('/');
    let candidates = [
        format!("{trimmed}/.well-known/oauth-authorization-server"),
        format!("{trimmed}/.well-known/openid-configuration"),
    ];
    let mut last_err = None;
    for url in candidates {
        match fetch_json_bounded::<AuthServerMeta>(&url, policy).await {
            Ok(meta) => {
                if let Some(reported) = meta
                    .issuer
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    && !oauth_issuers_match(issuer, reported)
                {
                    bail!(
                        "OAuth authorization server metadata issuer `{reported}` does not match `{issuer}`"
                    );
                }
                return Ok(meta);
            }
            Err(err) => last_err = Some(err),
        }
    }
    Err(last_err
        .unwrap_or_else(|| anyhow::anyhow!("failed discovering OAuth metadata for {issuer}")))
}

pub(crate) async fn register_dynamic_client(
    registration_endpoint: &str,
    redirect_uri: &str,
    allow_loopback: bool,
) -> Result<(String, Option<String>)> {
    let body = json!({
        "client_name": "Redstart MCP Hub",
        "redirect_uris": [redirect_uri],
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "token_endpoint_auth_method": "none"
    });
    let resp = mcp_hub_http_client(DnsIpPolicy::for_oauth(allow_loopback))?
        .post(registration_endpoint)
        .timeout(OAUTH_HTTP_TIMEOUT)
        .header(ACCEPT, HeaderValue::from_static("application/json"))
        .header(CONTENT_TYPE, HeaderValue::from_static("application/json"))
        .json(&body)
        .send()
        .await
        .with_context(|| format!("DCR POST {registration_endpoint} failed"))?;
    let status = resp.status();
    let bytes = read_bounded_bytes(resp, MAX_OAUTH_META_BYTES).await?;
    if !status.is_success() {
        bail!(
            "Dynamic Client Registration returned HTTP {}: {}",
            status.as_u16(),
            String::from_utf8_lossy(&bytes)
                .chars()
                .take(180)
                .collect::<String>()
        );
    }
    let parsed: DcrResponse = serde_json::from_slice(&bytes).context("decoding DCR response")?;
    if parsed.client_id.trim().is_empty() {
        bail!("DCR response returned empty client_id");
    }
    Ok((parsed.client_id, parsed.client_secret))
}

pub(crate) async fn exchange_token_form(
    token_endpoint: &str,
    form: &[(&str, String)],
    allow_loopback: bool,
) -> Result<TokenEndpointResponse> {
    let resp = mcp_hub_http_client(DnsIpPolicy::for_oauth(allow_loopback))?
        .post(token_endpoint)
        .timeout(OAUTH_HTTP_TIMEOUT)
        .header(ACCEPT, HeaderValue::from_static("application/json"))
        .form(form)
        .send()
        .await
        .with_context(|| format!("OAuth token POST {token_endpoint} failed"))?;
    let status = resp.status();
    let bytes = read_bounded_bytes(resp, MAX_OAUTH_META_BYTES).await?;
    if !status.is_success() {
        let preview = serde_json::from_slice::<Value>(&bytes)
            .ok()
            .and_then(|v| {
                v.get("error_description")
                    .or_else(|| v.get("error"))
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned)
            })
            .unwrap_or_else(|| String::from_utf8_lossy(&bytes).chars().take(160).collect());
        bail!(
            "OAuth token endpoint returned HTTP {}: {preview}",
            status.as_u16()
        );
    }
    let parsed: TokenEndpointResponse =
        serde_json::from_slice(&bytes).context("decoding OAuth token response")?;
    if parsed.access_token.trim().is_empty() {
        bail!("OAuth token response returned empty access_token");
    }
    Ok(parsed)
}

async fn fetch_json_bounded<T: serde::de::DeserializeOwned>(
    url: &str,
    policy: DnsIpPolicy,
) -> Result<T> {
    let resp = mcp_hub_http_client(policy)?
        .get(url)
        .timeout(OAUTH_HTTP_TIMEOUT)
        .header(ACCEPT, HeaderValue::from_static("application/json"))
        .send()
        .await
        .with_context(|| format!("GET {url} failed"))?;
    let status = resp.status();
    let bytes = read_bounded_bytes(resp, MAX_OAUTH_META_BYTES).await?;
    if !status.is_success() {
        bail!("GET {url} returned HTTP {}", status.as_u16());
    }
    serde_json::from_slice(&bytes).with_context(|| format!("decoding JSON from {url}"))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use axum::Router;
    use axum::routing::get;

    use super::*;

    async fn spawn_counting_server() -> (SocketAddr, Arc<AtomicUsize>) {
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = Arc::clone(&hits);
        let app = Router::new().route(
            "/probe",
            get(move || {
                let c = Arc::clone(&hits_clone);
                async move {
                    c.fetch_add(1, Ordering::SeqCst);
                    "ok"
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (addr, hits)
    }

    #[tokio::test]
    async fn oauth_remote_client_blocks_dns_resolution_to_loopback_before_connect() {
        let (addr, hits) = spawn_counting_server().await;
        let url = format!("http://localhost:{}/probe", addr.port());

        // Remote-only OAuth client must reject DNS resolving `localhost` -> 127.0.0.1 / ::1.
        let err = mcp_hub_http_client(DnsIpPolicy::OAuthRemoteOnly)
            .expect("client")
            .get(&url)
            .send()
            .await
            .expect_err("localhost must be blocked for OAuthRemoteOnly");
        assert!(
            format!("{err:?}").contains("blocked by SSRF policy"),
            "unexpected error: {err:?}"
        );
        assert_eq!(hits.load(Ordering::SeqCst), 0, "TCP connect must not occur");

        // Loopback-allowed OAuth client resolves `localhost` and connects cleanly.
        let ok = mcp_hub_http_client(DnsIpPolicy::OAuthAllowLoopback)
            .expect("client")
            .get(&url)
            .send()
            .await
            .expect("loopback client should connect");
        assert_eq!(ok.status(), 200);
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn custom_dns_resolver_blocks_rebinding_domain_to_loopback_tailnet_and_imds() {
        let (addr, hits) = spawn_counting_server().await;
        let port = addr.port();
        for target_ip in ["127.0.0.1", "10.0.0.1", "100.64.0.5", "169.254.169.254"] {
            let resolved_addr = SocketAddr::new(target_ip.parse().expect("ip"), 0);
            let resolver =
                DnsPolicyResolver::with_lookup(DnsIpPolicy::OAuthRemoteOnly, move |_| {
                    Ok(vec![resolved_addr])
                });
            let client = build_policy_http_client(resolver).expect("client");
            let err = client
                .get(format!("http://rebind.evil-mcp.example:{port}/probe"))
                .send()
                .await
                .expect_err("DNS rebinding target must be blocked");
            assert!(
                format!("{err:?}").contains("blocked by SSRF policy"),
                "expected SSRF rejection for {target_ip}, got: {err:?}"
            );
        }
        assert_eq!(
            hits.load(Ordering::SeqCst),
            0,
            "rebinding domain must never reach local listener"
        );
    }
}
