//! Shared `rustls`-backed HTTP client (`reqwest`, zero OpenSSL) for `redstart-core`.
//!
//! Provides candidate endpoint resolution (handling both root-mounted `:8444/acp` and
//! subpath-mounted `/host/acp` Tailscale Serve setups), bounded response reads, strict
//! no-redirect policy, and 401/403 short-circuiting for Android and future iOS clients.

use std::sync::{Arc, LazyLock};
use std::time::Duration;

use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use reqwest::{Client, Method, redirect};

#[path = "http_url.rs"]
mod http_url;

pub use http_url::candidate_http_endpoints;
pub(crate) use http_url::{encode_path_segment, is_valid_ws_url, percent_encode};

use crate::RedstartError;

pub(crate) const MAX_JSON_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
pub(crate) const MAX_CONTROL_RESPONSE_BYTES: usize = 128 * 1024;
pub(crate) const MAX_QUEUE_RESPONSE_BYTES: usize = 18 * 1024 * 1024;
pub(crate) const MAX_RAW_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
pub(crate) const MAX_ERROR_BODY_BYTES: usize = 4096;
const MAX_ERROR_TEXT_CHARS: usize = 256;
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

pub(crate) fn shared_http_client() -> &'static Client {
    &SHARED_HTTP_CLIENT
}

/// Executes an HTTP future on `HTTP_RUNTIME`, safely bouncing through a scoped OS thread if the
/// caller is already executing inside a Tokio runtime (such as `RedstartEventListener::on_event`
/// or `#[tokio::test]`).
pub(crate) fn block_on_http<F>(fut: F) -> F::Output
where
    F: std::future::Future + Send,
    F::Output: Send,
{
    if tokio::runtime::Handle::try_current().is_ok() {
        std::thread::scope(|s| {
            s.spawn(|| HTTP_RUNTIME.block_on(fut))
                .join()
                .expect("redstart-core HTTP scoped thread panicked")
        })
    } else {
        HTTP_RUNTIME.block_on(fut)
    }
}

pub(crate) async fn read_response_bounded_pub(
    mut resp: reqwest::Response,
    max_bytes: usize,
) -> Option<Vec<u8>> {
    if let Some(len) = resp.content_length()
        && len > u64::try_from(max_bytes).unwrap_or(u64::MAX)
    {
        return None;
    }
    let mut out = Vec::new();
    loop {
        match resp.chunk().await {
            Ok(Some(chunk)) => {
                if out.len().saturating_add(chunk.len()) > max_bytes {
                    return None;
                }
                out.extend_from_slice(&chunk);
            }
            Ok(None) => return Some(out),
            Err(_) => return None,
        }
    }
}

fn sanitize_error_text(raw: &str) -> String {
    raw.chars()
        .filter(|c| !c.is_control())
        .take(MAX_ERROR_TEXT_CHARS)
        .collect::<String>()
        .trim()
        .to_owned()
}

fn extract_http_error_message(body: &[u8], status: u16) -> String {
    let raw = String::from_utf8_lossy(body);
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('<') {
        return format!("HTTP {status}");
    }
    let extracted = serde_json::from_str::<serde_json::Value>(trimmed)
        .ok()
        .and_then(|v| {
            v.get("error")
                .and_then(serde_json::Value::as_str)
                .map(sanitize_error_text)
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| sanitize_error_text(trimmed));
    if extracted.is_empty() {
        format!("HTTP {status}")
    } else {
        extracted
    }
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
    max_bytes: Option<usize>,
    stop_on_non_404: bool,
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
        let err_text = read_response_bounded_pub(resp, MAX_ERROR_BODY_BYTES)
            .await
            .map_or_else(
                || format!("HTTP {status}"),
                |b| extract_http_error_message(&b, status),
            );
        if stop_on_non_404 && status != 404 {
            return AttemptOutcome::Stop(err_text);
        }
        return AttemptOutcome::RetryNext(err_text);
    }
    let Some(limit) = max_bytes else {
        return AttemptOutcome::Ok(Vec::new());
    };
    match read_response_bounded_pub(resp, limit).await {
        Some(bytes) => AttemptOutcome::Ok(bytes),
        // Never retry a second candidate after a 2xx response (mutation already executed).
        None => AttemptOutcome::Stop("response read failed or exceeded size limit".to_owned()),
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
    pub(crate) max_bytes: Option<usize>,
    pub(crate) stop_on_non_404: bool,
}

pub(crate) fn request_bytes(spec: &HttpRequestSpec<'_>) -> Result<Vec<u8>, String> {
    let candidates = candidate_http_endpoints(spec.ws_url, spec.endpoint);
    if candidates.is_empty() {
        return Err("invalid server URL".to_owned());
    }
    let token = spec.token.map(ToOwned::to_owned);
    let method = spec.method.clone();
    let query_string = spec.query_string.to_owned();
    let body = spec.body.map(ToOwned::to_owned);
    let read_timeout_ms = spec.read_timeout_ms;
    let max_bytes = spec.max_bytes;
    let stop_on_non_404 = spec.stop_on_non_404;
    block_on_http(async move {
        let mut last_err = "Request failed".to_owned();
        for base in candidates {
            let full_url = if query_string.is_empty() {
                base
            } else {
                format!("{base}?{query_string}")
            };
            match execute_single_request(
                &full_url,
                token.as_deref(),
                method.clone(),
                body.as_deref(),
                read_timeout_ms,
                max_bytes,
                stop_on_non_404,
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

pub(crate) fn get_json_with_cap(
    ws_url: &str,
    token: Option<&str>,
    endpoint: &str,
    query_string: &str,
    read_timeout_ms: u64,
    max_bytes: usize,
) -> Option<String> {
    let bytes = request_bytes(&HttpRequestSpec {
        ws_url,
        token,
        method: Method::GET,
        endpoint,
        query_string,
        body: None,
        read_timeout_ms,
        max_bytes: Some(max_bytes),
        stop_on_non_404: false,
    })
    .ok()?;
    String::from_utf8(bytes).ok()
}

pub(crate) fn post_json_with_cap(
    ws_url: &str,
    token: Option<&str>,
    endpoint: &str,
    body_json: &str,
    read_timeout_ms: u64,
    max_bytes: usize,
) -> Option<String> {
    let bytes = request_bytes(&HttpRequestSpec {
        ws_url,
        token,
        method: Method::POST,
        endpoint,
        query_string: "",
        body: Some(body_json),
        read_timeout_ms,
        max_bytes: Some(max_bytes),
        stop_on_non_404: true,
    })
    .ok()?;
    String::from_utf8(bytes).ok()
}

pub(crate) fn delete_discard_body(
    ws_url: &str,
    token: Option<&str>,
    endpoint: &str,
    read_timeout_ms: u64,
) -> bool {
    request_bytes(&HttpRequestSpec {
        ws_url,
        token,
        method: Method::DELETE,
        endpoint,
        query_string: "",
        body: None,
        read_timeout_ms,
        max_bytes: None,
        stop_on_non_404: true,
    })
    .is_ok()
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
    get_json_with_cap(
        ws_url,
        token.as_deref(),
        endpoint,
        query_string,
        read_timeout_ms,
        MAX_JSON_RESPONSE_BYTES,
    )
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
    post_json_with_cap(
        ws_url,
        token.as_deref(),
        endpoint,
        body_json,
        read_timeout_ms,
        MAX_JSON_RESPONSE_BYTES,
    )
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
        max_bytes: Some(MAX_JSON_RESPONSE_BYTES),
        stop_on_non_404: true,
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
    delete_discard_body(ws_url, token.as_deref(), endpoint, DEFAULT_READ_TIMEOUT_MS)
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
        max_bytes: Some(MAX_RAW_RESPONSE_BYTES),
        stop_on_non_404: false,
    })
    .ok()
}

#[cfg(test)]
#[path = "http_client_tests.rs"]
mod tests;
