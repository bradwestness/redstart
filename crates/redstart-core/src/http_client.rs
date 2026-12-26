//! Shared `rustls`-backed HTTP client (`reqwest`, zero OpenSSL) for `redstart-core`.
//!
//! Provides candidate endpoint resolution (handling both root-mounted `:8444/acp` and
//! subpath-mounted `/host/acp` Tailscale Serve setups), bounded response reads, strict
//! no-redirect policy, and 401/403 short-circuiting for Android and future iOS clients.

use std::time::Duration;

use reqwest::Method;
use reqwest::header::{ACCEPT, CONTENT_TYPE};

#[path = "http_runtime.rs"]
mod http_runtime;
#[path = "http_url.rs"]
mod http_url;

pub use http_runtime::CoreCancelToken;
#[cfg(test)]
pub(crate) use http_runtime::bundled_roots_tls_config;
pub(crate) use http_runtime::{
    block_on_http, block_on_http_cancellable, http_runtime_handle, shared_http_client,
};
pub use http_url::candidate_http_endpoints;
pub(crate) use http_url::{
    derive_ws_endpoint_url, encode_path_segment, has_forbidden_url_chars, is_valid_ws_url,
    percent_encode, raw_authority_has_at,
};

use crate::RedstartError;

pub(crate) const MAX_JSON_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
pub(crate) const MAX_CONTROL_RESPONSE_BYTES: usize = 128 * 1024;
pub(crate) const MAX_QUEUE_RESPONSE_BYTES: usize = 18 * 1024 * 1024;
pub(crate) const MAX_RAW_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
pub(crate) const MAX_ERROR_BODY_BYTES: usize = 4096;
const MAX_ERROR_TEXT_CHARS: usize = 256;
pub(crate) const DEFAULT_READ_TIMEOUT_MS: u64 = 4500;
pub(crate) const PREVIEW_READ_TIMEOUT_MS: u64 = 8000;

enum ReadOutcome {
    Ok(Vec<u8>),
    TooLarge,
    IoError(String),
}

async fn read_response_outcome(mut resp: reqwest::Response, max_bytes: usize) -> ReadOutcome {
    if let Some(len) = resp.content_length()
        && len > u64::try_from(max_bytes).unwrap_or(u64::MAX)
    {
        return ReadOutcome::TooLarge;
    }
    let mut out = Vec::new();
    loop {
        match resp.chunk().await {
            Ok(Some(chunk)) => {
                if out.len().saturating_add(chunk.len()) > max_bytes {
                    return ReadOutcome::TooLarge;
                }
                out.extend_from_slice(&chunk);
            }
            Ok(None) => return ReadOutcome::Ok(out),
            Err(err) => return ReadOutcome::IoError(err.to_string()),
        }
    }
}

pub(crate) async fn read_response_bounded_pub(
    resp: reqwest::Response,
    max_bytes: usize,
) -> Option<Vec<u8>> {
    match read_response_outcome(resp, max_bytes).await {
        ReadOutcome::Ok(bytes) => Some(bytes),
        ReadOutcome::TooLarge | ReadOutcome::IoError(_) => None,
    }
}

pub(crate) fn sanitize_error_text(raw: &str) -> String {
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

pub(crate) enum HttpRequestError {
    Connection(String),
    Request(String),
}

impl From<HttpRequestError> for RedstartError {
    fn from(err: HttpRequestError) -> Self {
        match err {
            HttpRequestError::Connection(reason) => Self::ConnectionFailed { reason },
            HttpRequestError::Request(reason) => Self::RequestFailed { reason },
        }
    }
}

enum AttemptOutcome {
    Ok(Vec<u8>),
    Stop(HttpRequestError),
    RetryNext(HttpRequestError),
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
    let mut req = shared_http_client()
        .request(method, full_url)
        .timeout(Duration::from_millis(read_timeout_ms.max(100)))
        .header(ACCEPT, "application/json");
    if let Some(tok) = token.map(str::trim).filter(|s| !s.is_empty()) {
        req = req.bearer_auth(tok);
    }
    if let Some(payload) = body {
        req = req
            .header(CONTENT_TYPE, "application/json")
            .body(payload.to_owned());
    }
    let resp = match req.send().await {
        Ok(r) => r,
        Err(err) => {
            let http_err = HttpRequestError::Connection(err.to_string());
            if stop_on_non_404 && !err.is_connect() {
                return AttemptOutcome::Stop(http_err);
            }
            return AttemptOutcome::RetryNext(http_err);
        }
    };
    let status = resp.status().as_u16();
    if status == 401 || status == 403 {
        return AttemptOutcome::Stop(HttpRequestError::Request(format!(
            "Unauthorized ({status})"
        )));
    }
    if !(200..=299).contains(&status) {
        let err_text = read_response_bounded_pub(resp, MAX_ERROR_BODY_BYTES)
            .await
            .map_or_else(
                || format!("HTTP {status}"),
                |b| extract_http_error_message(&b, status),
            );
        if stop_on_non_404 && status != 404 {
            return AttemptOutcome::Stop(HttpRequestError::Request(err_text));
        }
        return AttemptOutcome::RetryNext(HttpRequestError::Request(err_text));
    }
    let Some(limit) = max_bytes else {
        return AttemptOutcome::Ok(Vec::new());
    };
    match read_response_outcome(resp, limit).await {
        ReadOutcome::Ok(bytes) => AttemptOutcome::Ok(bytes),
        // Never retry a second candidate after a 2xx response (mutation already executed).
        ReadOutcome::TooLarge => AttemptOutcome::Stop(HttpRequestError::Request(
            "response exceeded size limit".to_owned(),
        )),
        ReadOutcome::IoError(reason) => AttemptOutcome::Stop(HttpRequestError::Connection(reason)),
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

#[allow(clippy::too_many_arguments)]
pub(crate) async fn request_bytes_async(
    ws_url: String,
    token: Option<String>,
    method: Method,
    endpoint: String,
    query_string: String,
    body: Option<String>,
    read_timeout_ms: u64,
    max_bytes: Option<usize>,
    stop_on_non_404: bool,
) -> Result<Vec<u8>, HttpRequestError> {
    let trimmed_ws = ws_url.trim();
    let has_token = token.as_deref().is_some_and(|t| !t.trim().is_empty());
    let is_plaintext_ws = trimmed_ws
        .as_bytes()
        .get(..5)
        .is_some_and(|p| p.eq_ignore_ascii_case(b"ws://"));
    if has_token && is_plaintext_ws && !crate::transport::is_loopback_ws_url(trimmed_ws) {
        return Err(HttpRequestError::Request(
            "refusing to send bearer token over unencrypted ws:// to a non-loopback host; use wss://"
                .to_owned(),
        ));
    }
    let candidates = candidate_http_endpoints(trimmed_ws, &endpoint);
    if candidates.is_empty() {
        return Err(HttpRequestError::Request("invalid server URL".to_owned()));
    }
    let mut last_err = HttpRequestError::Request("Request failed".to_owned());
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
}

pub(crate) fn request_bytes(spec: &HttpRequestSpec<'_>) -> Result<Vec<u8>, HttpRequestError> {
    block_on_http(request_bytes_async(
        spec.ws_url.to_owned(),
        spec.token.map(ToOwned::to_owned),
        spec.method.clone(),
        spec.endpoint.to_owned(),
        spec.query_string.to_owned(),
        spec.body.map(ToOwned::to_owned),
        spec.read_timeout_ms,
        spec.max_bytes,
        spec.stop_on_non_404,
    ))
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

pub(crate) fn get_json_checked_with_cap(
    ws_url: &str,
    token: Option<&str>,
    endpoint: &str,
    query_string: &str,
    read_timeout_ms: u64,
    max_bytes: usize,
) -> Result<String, RedstartError> {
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
    .map_err(RedstartError::from)?;
    String::from_utf8(bytes).map_err(|err| RedstartError::RequestFailed {
        reason: err.to_string(),
    })
}

pub(crate) fn post_json_checked_with_cap(
    ws_url: &str,
    token: Option<&str>,
    endpoint: &str,
    body_json: &str,
    read_timeout_ms: u64,
    max_bytes: usize,
) -> Result<String, RedstartError> {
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
    .map_err(RedstartError::from)?;
    String::from_utf8(bytes).map_err(|err| RedstartError::RequestFailed {
        reason: err.to_string(),
    })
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
    post_json_checked_with_cap(
        ws_url,
        token.as_deref(),
        endpoint,
        body_json,
        read_timeout_ms,
        MAX_JSON_RESPONSE_BYTES,
    )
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
