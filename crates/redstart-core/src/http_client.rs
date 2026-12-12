//! Shared `rustls`-backed HTTP client (`reqwest`, zero OpenSSL) for `redstart-core`.
//!
//! Provides candidate endpoint resolution (handling both root-mounted `:8444/acp` and
//! subpath-mounted `/host/acp` Tailscale Serve setups), bounded response reads, strict
//! no-redirect policy, and 401/403 short-circuiting for Android and future iOS clients.

use std::sync::{Arc, LazyLock};
use std::time::Duration;

use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use reqwest::{Client, Method, Url, redirect};

use crate::RedstartError;

pub(crate) const MAX_JSON_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
pub(crate) const MAX_RAW_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
pub(crate) const MAX_ERROR_BODY_BYTES: usize = 4096;
pub(crate) const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_millis(3500);
pub(crate) const DEFAULT_READ_TIMEOUT_MS: u64 = 4500;
pub(crate) const PREVIEW_READ_TIMEOUT_MS: u64 = 8000;

static HTTP_RUNTIME: LazyLock<tokio::runtime::Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("redstart-core HTTP tokio runtime")
});

/// Builds the `rustls` client config using the bundled Mozilla root store (`webpki-roots`).
///
/// `reqwest` 0.13 otherwise verifies certificates through `rustls-platform-verifier`, which on
/// Android panics with "Expect rustls-platform-verifier to be initialized" unless Kotlin first
/// registers the JNI `CertificateVerifier` class. Using bundled roots (the same trust store the
/// WebSocket transport uses) keeps the client self-contained and requires no Android-side setup.
pub(crate) fn bundled_roots_tls_config() -> rustls::ClientConfig {
    let roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("ring provider supports default TLS protocol versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    config
}

static SHARED_HTTP_CLIENT: LazyLock<Client> = LazyLock::new(|| {
    crate::ensure_rustls_provider();
    Client::builder()
        .tls_backend_preconfigured(bundled_roots_tls_config())
        .connect_timeout(DEFAULT_CONNECT_TIMEOUT)
        .redirect(redirect::Policy::none())
        .build()
        .expect("redstart-core reqwest client")
});

/// Percent-encodes a single URI query value or path segment (RFC 3986 unreserved set).
pub(crate) fn percent_encode(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for &b in raw.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "%{b:02X}");
        }
    }
    out
}

fn has_forbidden_url_chars(s: &str) -> bool {
    s.chars().any(|c| c.is_control() || c == '\\')
}

fn has_unsafe_path_traversal(raw_path: &str) -> bool {
    if raw_path.is_empty() {
        return false;
    }
    if raw_path.contains("//") || raw_path.contains('\\') {
        return true;
    }
    let lower = raw_path.to_ascii_lowercase();
    if lower.contains("%2f") || lower.contains("%5c") || lower.contains("%00") {
        return true;
    }
    let trimmed = raw_path.trim_matches('/');
    if trimmed.is_empty() {
        return false;
    }
    for seg in trimmed.split('/') {
        if seg.is_empty() {
            return true;
        }
        let decoded = seg.replace("%2e", ".").replace("%2E", ".");
        if decoded == "." || decoded == ".." {
            return true;
        }
    }
    false
}

fn split_trailing_agent_path(cur_path: &str) -> Option<&str> {
    if cur_path.ends_with("/acp") {
        return None;
    }
    let idx = cur_path.rfind("/acp/")?;
    let after = &cur_path[idx + 5..];
    if after.is_empty() || after.contains('/') {
        return None;
    }
    Some(&cur_path[..idx + 4])
}

/// Derives ordered candidate HTTP(S) URLs for `endpoint_path` from a Redstart `ws(s)://` URL.
///
/// Mirrors `ServerUrlResolver.candidateHttpEndpoints` across root-mounted (`:8444/acp`)
/// and subpath-mounted (`:443/acp`) Tailscale Serve setups.
#[uniffi::export]
#[must_use]
pub fn candidate_http_endpoints(ws_url: &str, endpoint_path: &str) -> Vec<String> {
    let trimmed = ws_url.trim();
    if trimmed.is_empty() || has_forbidden_url_chars(trimmed) {
        return Vec::new();
    }
    let Ok(parsed) = Url::parse(trimmed) else {
        return Vec::new();
    };
    let http_scheme = match parsed.scheme() {
        "wss" => "https",
        "ws" => "http",
        _ => return Vec::new(),
    };
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Vec::new();
    }
    let Some(host) = parsed.host_str() else {
        return Vec::new();
    };
    if host.is_empty() || has_unsafe_path_traversal(parsed.path()) {
        return Vec::new();
    }
    let authority = match parsed.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    };
    let clean_endpoint = if endpoint_path.starts_with('/') {
        endpoint_path.to_owned()
    } else {
        format!("/{endpoint_path}")
    };
    let cur_path = parsed.path().trim_end_matches('/');
    let acp_root = if let Some(prefix) = split_trailing_agent_path(cur_path) {
        prefix
    } else if let Some(stripped) = cur_path.strip_suffix("/ws") {
        stripped
    } else {
        cur_path
    };
    let stripped_root = acp_root.strip_suffix("/acp").unwrap_or(acp_root);
    let primary = format!("{http_scheme}://{authority}{acp_root}{clean_endpoint}");
    let fallback = format!("{http_scheme}://{authority}{stripped_root}{clean_endpoint}");
    if primary == fallback {
        vec![primary]
    } else {
        vec![primary, fallback]
    }
}

async fn read_response_bounded(mut resp: reqwest::Response, max_bytes: usize) -> Option<Vec<u8>> {
    if let Some(len) = resp.content_length()
        && usize::try_from(len).is_ok_and(|n| n > max_bytes)
    {
        return None;
    }
    let mut out = Vec::new();
    while let Ok(Some(chunk)) = resp.chunk().await {
        if out.len().saturating_add(chunk.len()) > max_bytes {
            return None;
        }
        out.extend_from_slice(&chunk);
    }
    Some(out)
}

enum AttemptOutcome {
    Ok(Vec<u8>),
    Stop(String),
    RetryNext(String),
}

async fn execute_single_request(
    full_url: &str,
    token: Option<&str>,
    method: Method,
    body: Option<&str>,
    read_timeout_ms: u64,
    max_bytes: usize,
    stop_on_400: bool,
) -> AttemptOutcome {
    let mut req = SHARED_HTTP_CLIENT
        .request(method, full_url)
        .timeout(Duration::from_millis(read_timeout_ms.max(500)))
        .header(ACCEPT, "application/json");
    if let Some(tok) = token.map(str::trim).filter(|s| !s.is_empty()) {
        req = req.header(AUTHORIZATION, format!("Bearer {tok}"));
    }
    if let Some(payload) = body {
        req = req
            .header(CONTENT_TYPE, "application/json")
            .body(payload.to_owned());
    }
    let resp = match req.send().await {
        Ok(r) => r,
        Err(err) => return AttemptOutcome::RetryNext(err.to_string()),
    };
    let status = resp.status().as_u16();
    if status == 401 || status == 403 {
        return AttemptOutcome::Stop(format!("Unauthorized ({status})"));
    }
    if !(200..=299).contains(&status) {
        let err_text = read_response_bounded(resp, MAX_ERROR_BODY_BYTES)
            .await
            .map(|b| String::from_utf8_lossy(&b).trim().to_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("HTTP {status}"));
        if stop_on_400 && status == 400 {
            return AttemptOutcome::Stop(err_text);
        }
        return AttemptOutcome::RetryNext(err_text);
    }
    match read_response_bounded(resp, max_bytes).await {
        Some(bytes) => AttemptOutcome::Ok(bytes),
        None => AttemptOutcome::RetryNext("response exceeded size limit".to_owned()),
    }
}

pub(crate) struct HttpRequestSpec<'a> {
    pub(crate) ws_url: &'a str,
    pub(crate) token: Option<&'a str>,
    pub(crate) method: Method,
    pub(crate) endpoint: &'a str,
    pub(crate) query_string: &'a str,
    pub(crate) body: Option<&'a str>,
    pub(crate) read_timeout_ms: u64,
    pub(crate) max_bytes: usize,
    pub(crate) stop_on_400: bool,
}

pub(crate) fn request_bytes(spec: &HttpRequestSpec<'_>) -> Result<Vec<u8>, String> {
    let candidates = candidate_http_endpoints(spec.ws_url, spec.endpoint);
    if candidates.is_empty() {
        return Err("invalid server URL".to_owned());
    }
    HTTP_RUNTIME.block_on(async {
        let mut last_err = "Request failed".to_owned();
        for base in candidates {
            let full_url = if spec.query_string.is_empty() {
                base
            } else {
                format!("{base}?{}", spec.query_string)
            };
            match execute_single_request(
                &full_url,
                spec.token,
                spec.method.clone(),
                spec.body,
                spec.read_timeout_ms,
                spec.max_bytes,
                spec.stop_on_400,
            )
            .await
            {
                AttemptOutcome::Ok(bytes) => return Ok(bytes),
                AttemptOutcome::Stop(err) => return Err(err),
                AttemptOutcome::RetryNext(err) => last_err = err,
            }
        }
        Err(last_err)
    })
}

/// Performs an authenticated bounded `GET` request returning the UTF-8 JSON body or `None`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_http_get_json(
    ws_url: &str,
    token: Option<String>,
    endpoint: &str,
    query_string: &str,
    read_timeout_ms: u64,
) -> Option<String> {
    let bytes = request_bytes(&HttpRequestSpec {
        ws_url,
        token: token.as_deref(),
        method: Method::GET,
        endpoint,
        query_string,
        body: None,
        read_timeout_ms,
        max_bytes: MAX_JSON_RESPONSE_BYTES,
        stop_on_400: false,
    })
    .ok()?;
    String::from_utf8(bytes).ok()
}

/// Performs an authenticated bounded `POST` request returning the UTF-8 JSON body or `None`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_http_post_json(
    ws_url: &str,
    token: Option<String>,
    endpoint: &str,
    body_json: &str,
    read_timeout_ms: u64,
) -> Option<String> {
    let bytes = request_bytes(&HttpRequestSpec {
        ws_url,
        token: token.as_deref(),
        method: Method::POST,
        endpoint,
        query_string: "",
        body: Some(body_json),
        read_timeout_ms,
        max_bytes: MAX_JSON_RESPONSE_BYTES,
        stop_on_400: false,
    })
    .ok()?;
    String::from_utf8(bytes).ok()
}

/// Performs an authenticated bounded `POST` request returning the UTF-8 JSON body or a typed error.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
pub fn core_http_post_json_checked(
    ws_url: &str,
    token: Option<String>,
    endpoint: &str,
    body_json: &str,
    read_timeout_ms: u64,
) -> Result<String, RedstartError> {
    let bytes = request_bytes(&HttpRequestSpec {
        ws_url,
        token: token.as_deref(),
        method: Method::POST,
        endpoint,
        query_string: "",
        body: Some(body_json),
        read_timeout_ms,
        max_bytes: MAX_JSON_RESPONSE_BYTES,
        stop_on_400: true,
    })
    .map_err(|reason| RedstartError::RequestFailed { reason })?;
    String::from_utf8(bytes).map_err(|err| RedstartError::RequestFailed {
        reason: err.to_string(),
    })
}

/// Performs an authenticated `DELETE` request, returning `true` on any 2xx response.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_http_delete(ws_url: &str, token: Option<String>, endpoint: &str) -> bool {
    request_bytes(&HttpRequestSpec {
        ws_url,
        token: token.as_deref(),
        method: Method::DELETE,
        endpoint,
        query_string: "",
        body: None,
        read_timeout_ms: DEFAULT_READ_TIMEOUT_MS,
        max_bytes: MAX_ERROR_BODY_BYTES,
        stop_on_400: false,
    })
    .is_ok()
}

/// Performs an authenticated bounded `GET` request for raw binary bytes (up to 8 MiB).
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_http_get_bytes(
    ws_url: &str,
    token: Option<String>,
    endpoint: &str,
    query_string: &str,
) -> Option<Vec<u8>> {
    request_bytes(&HttpRequestSpec {
        ws_url,
        token: token.as_deref(),
        method: Method::GET,
        endpoint,
        query_string,
        body: None,
        read_timeout_ms: PREVIEW_READ_TIMEOUT_MS,
        max_bytes: MAX_RAW_RESPONSE_BYTES,
        stop_on_400: false,
    })
    .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derives_root_and_subpath_http_candidates() {
        assert_eq!(
            candidate_http_endpoints("wss://box.ts.net:8444/acp", "/workspace/git"),
            vec![
                "https://box.ts.net:8444/acp/workspace/git",
                "https://box.ts.net:8444/workspace/git",
            ]
        );
        assert_eq!(
            candidate_http_endpoints("wss://box.ts.net/dev/acp/claude", "/api/state"),
            vec![
                "https://box.ts.net/dev/acp/api/state",
                "https://box.ts.net/dev/api/state",
            ]
        );
        assert_eq!(
            candidate_http_endpoints("https://box.ts.net/acp", "/api/state"),
            Vec::<String>::new()
        );
        assert_eq!(
            candidate_http_endpoints("ws://user:pass@localhost/acp", "/api/state"),
            Vec::<String>::new()
        );
    }

    /// Regression: Android has no JNI-registered `rustls-platform-verifier`, so the shared client
    /// must be built with an explicit, self-contained root store (not reqwest's platform default).
    #[test]
    fn shared_client_uses_bundled_webpki_roots_not_the_android_platform_verifier() {
        let config = bundled_roots_tls_config();
        assert_eq!(config.alpn_protocols, vec![b"http/1.1".to_vec()]);
        assert!(
            !config.client_auth_cert_resolver.has_certs(),
            "no client auth identity"
        );
        assert!(
            webpki_roots::TLS_SERVER_ROOTS.len() > 100,
            "bundled Mozilla root store must be populated"
        );
        crate::ensure_rustls_provider();
        Client::builder()
            .tls_backend_preconfigured(config)
            .build()
            .expect("client builds from preconfigured bundled-root TLS config");
        // Touching the shared client must not panic on any platform.
        let _ = &*SHARED_HTTP_CLIENT;
    }
}
