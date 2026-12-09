use std::collections::VecDeque;
use std::fmt::Write as _;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::extract::Request;
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq as _;
use tracing::warn;

use crate::web_session_epoch::current_session_epoch;
pub use crate::web_session_epoch::{
    default_session_epoch_path, init_session_epoch_store, revoke_all_sessions,
};

pub const SESSION_COOKIE_NAME: &str = "redstart_session";
const SESSION_MAX_AGE_SECS: u64 = 30 * 24 * 60 * 60;
const LOGIN_RATE_WINDOW: Duration = Duration::from_secs(60);
const LOGIN_MAX_FAILURES_PER_WINDOW: usize = 10;

static FAILED_LOGIN_TIMES: LazyLock<Mutex<VecDeque<Instant>>> =
    LazyLock::new(|| Mutex::new(VecDeque::new()));

fn now_unix_u64() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Computes RFC 2104 HMAC-SHA256 using pure safe Rust.
fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
    const BLOCK_SIZE: usize = 64;
    let mut key_block = [0u8; BLOCK_SIZE];
    if key.len() > BLOCK_SIZE {
        let digest = Sha256::digest(key);
        key_block[..32].copy_from_slice(&digest);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }

    let mut ipad = [0x36u8; BLOCK_SIZE];
    let mut opad = [0x5Cu8; BLOCK_SIZE];
    for i in 0..BLOCK_SIZE {
        ipad[i] ^= key_block[i];
        opad[i] ^= key_block[i];
    }

    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(msg);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    outer.finalize().into()
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// Constant-time secret comparison hardened against length-oracle and compiler optimization leaks.
#[must_use]
pub fn hardened_constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut hasher_a = Sha256::new();
    hasher_a.update(b"redstart-ct-eq:v1:");
    hasher_a.update((a.len() as u64).to_le_bytes());
    hasher_a.update(a);
    let digest_a = hasher_a.finalize();

    let mut hasher_b = Sha256::new();
    hasher_b.update(b"redstart-ct-eq:v1:");
    hasher_b.update((b.len() as u64).to_le_bytes());
    hasher_b.update(b);
    let digest_b = hasher_b.finalize();

    bool::from(digest_a.ct_eq(&digest_b))
}

pub(crate) fn mint_session_cookie_value_with_epoch(expected_token: &str, epoch: u64) -> String {
    let exp = now_unix_u64().saturating_add(SESSION_MAX_AGE_SECS);
    let payload = format!("redstart-session:v1:{exp}:{epoch}");
    let sig = hex_encode(&hmac_sha256(expected_token.as_bytes(), payload.as_bytes()));
    format!("v1.{exp}.{epoch}.{sig}")
}

pub(crate) fn verify_session_cookie_value_with_epoch(
    raw: &str,
    expected_token: &str,
    active_epoch: u64,
) -> bool {
    let mut parts = raw.split('.');
    let (Some("v1"), Some(exp_s), Some(epoch_s), Some(sig_hex), None) = (
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
    ) else {
        return false;
    };
    let (Ok(exp), Ok(epoch)) = (exp_s.parse::<u64>(), epoch_s.parse::<u64>()) else {
        return false;
    };
    if exp < now_unix_u64() || epoch != active_epoch {
        return false;
    }
    let payload = format!("redstart-session:v1:{exp}:{epoch}");
    let expected_sig = hex_encode(&hmac_sha256(expected_token.as_bytes(), payload.as_bytes()));
    hardened_constant_time_eq(sig_hex.as_bytes(), expected_sig.as_bytes())
}

/// Mints an HMAC-SHA256 signed session cookie token (`v1.<exp>.<epoch>.<hex_sig>`).
/// Never embeds the raw master `REDSTART_TOKEN` in the browser cookie.
#[must_use]
pub fn mint_session_cookie_value(expected_token: &str) -> String {
    mint_session_cookie_value_with_epoch(expected_token, current_session_epoch())
}

/// Verifies a signed session cookie value against the active `expected_token`, expiry, and epoch.
#[must_use]
pub fn verify_session_cookie_value(raw: &str, expected_token: &str) -> bool {
    verify_session_cookie_value_with_epoch(raw, expected_token, current_session_epoch())
}

/// Extracts all `redstart_session` cookie values from HTTP request headers (cookie-tossing safe).
#[must_use]
pub fn extract_session_cookies(headers: &HeaderMap) -> Vec<&str> {
    let mut values = Vec::new();
    for raw in headers.get_all(header::COOKIE) {
        let Ok(header_str) = raw.to_str() else {
            continue;
        };
        for pair in header_str.split(';') {
            let trimmed = pair.trim();
            if let Some(val) = trimmed.strip_prefix(SESSION_COOKIE_NAME)
                && let Some(val) = val.strip_prefix('=')
                && !val.is_empty()
            {
                values.push(val);
            }
        }
    }
    values
}

/// Returns true if any `redstart_session` cookie on the request is validly signed and unexpired.
#[must_use]
pub fn has_valid_session_cookie(headers: &HeaderMap, expected_token: &str) -> bool {
    extract_session_cookies(headers)
        .into_iter()
        .any(|val| verify_session_cookie_value(val, expected_token))
}

fn is_loopback_host(host: &str) -> bool {
    let host_only = if let Some(rest) = host.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        host.split(':').next().unwrap_or(host)
    };
    host_only.eq_ignore_ascii_case("localhost") || host_only == "127.0.0.1" || host_only == "::1"
}

pub(crate) fn is_https_request(headers: &HeaderMap) -> bool {
    if headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|proto| proto.trim().eq_ignore_ascii_case("https"))
    {
        return true;
    }
    if headers
        .get(header::FORWARDED)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|fwd| {
            fwd.split([',', ';'])
                .any(|part| part.trim().to_ascii_lowercase().starts_with("proto=https"))
        })
    {
        return true;
    }
    if headers.contains_key("tailscale-user-login") {
        return true;
    }
    headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|host| {
            let host_only = host.split(':').next().unwrap_or(host).trim();
            host_only.to_ascii_lowercase().ends_with(".ts.net")
        })
}

fn should_set_secure_cookie(headers: &HeaderMap, public_url: Option<&str>) -> bool {
    if is_https_request(headers) {
        return true;
    }
    let host_is_loopback = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .is_some_and(is_loopback_host);
    !host_is_loopback
        && public_url.is_some_and(|u| u.starts_with("wss://") || u.starts_with("https://"))
}

fn cookie_path_for_prefix(base_prefix: &str) -> &'static str {
    if base_prefix == "/acp" { "/acp" } else { "/" }
}

/// Builds a `Set-Cookie` header value storing an HMAC-signed session token in an `HttpOnly` cookie,
/// scoped strictly to `Path=/acp` in sub-path mode or `Path=/` in root mode.
#[must_use]
pub fn build_session_cookie(
    expected_token: &str,
    headers: &HeaderMap,
    base_prefix: &str,
    public_url: Option<&str>,
) -> String {
    let signed = mint_session_cookie_value(expected_token);
    let path = cookie_path_for_prefix(base_prefix);
    let secure = if should_set_secure_cookie(headers, public_url) {
        "; Secure"
    } else {
        ""
    };
    format!(
        "{SESSION_COOKIE_NAME}={signed}; Path={path}; HttpOnly; SameSite=Lax; Max-Age={SESSION_MAX_AGE_SECS}{secure}"
    )
}

/// Builds a `Set-Cookie` header value clearing the session cookie for the matching path.
#[must_use]
pub fn build_clear_cookie(
    headers: &HeaderMap,
    base_prefix: &str,
    public_url: Option<&str>,
) -> String {
    let path = cookie_path_for_prefix(base_prefix);
    let secure = if should_set_secure_cookie(headers, public_url) {
        "; Secure"
    } else {
        ""
    };
    format!("{SESSION_COOKIE_NAME}=; Path={path}; HttpOnly; SameSite=Lax; Max-Age=0{secure}")
}

/// Checks failed login attempts against a sliding-window rate limiter.
#[must_use]
pub(crate) fn is_login_rate_limited() -> bool {
    let Ok(mut guard) = FAILED_LOGIN_TIMES.lock() else {
        return false;
    };
    if let Some(cutoff) = Instant::now().checked_sub(LOGIN_RATE_WINDOW) {
        while guard.front().is_some_and(|t| *t < cutoff) {
            guard.pop_front();
        }
    }
    guard.len() >= LOGIN_MAX_FAILURES_PER_WINDOW
}

pub(crate) fn record_failed_login() {
    if let Ok(mut guard) = FAILED_LOGIN_TIMES.lock() {
        let now = Instant::now();
        if let Some(cutoff) = now.checked_sub(LOGIN_RATE_WINDOW) {
            while guard.front().is_some_and(|t| *t < cutoff) {
                guard.pop_front();
            }
        }
        guard.push_back(now);
    }
}

/// Validates that a state-changing request is same-origin, defending against same-site cross-port
/// CSRF (where `SameSite=Strict` cookies are still attached across ports on `127.0.0.1` or `*.ts.net`).
#[must_use]
pub(crate) fn is_same_origin_mutation_allowed(headers: &HeaderMap) -> bool {
    let sec_fetch_site = headers
        .get("sec-fetch-site")
        .and_then(|v| v.to_str().ok())
        .map(str::trim);
    if let Some(site) = sec_fetch_site
        && !site.eq_ignore_ascii_case("same-origin")
        && !site.eq_ignore_ascii_case("none")
    {
        return false;
    }

    let origin = headers
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .map(str::trim);
    let mut origin_matched = false;
    if let Some(origin_val) = origin {
        let Some(host_hdr) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) else {
            return false;
        };
        let (is_https_origin, rest) = if let Some(r) = origin_val.strip_prefix("https://") {
            (true, r)
        } else if let Some(r) = origin_val.strip_prefix("http://") {
            (false, r)
        } else {
            return false;
        };
        let origin_auth = rest.split('/').next().unwrap_or("");
        if origin_auth.is_empty() || !origin_auth.eq_ignore_ascii_case(host_hdr.trim()) {
            return false;
        }
        if is_https_request(headers) && !is_https_origin {
            return false;
        }
        origin_matched = true;
    }

    let has_bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("Bearer "));
    let has_session_cookie = !extract_session_cookies(headers).is_empty();

    if has_session_cookie && !has_bearer {
        let sec_same_origin = sec_fetch_site.is_some_and(|s| s.eq_ignore_ascii_case("same-origin"));
        return origin_matched || sec_same_origin;
    }
    true
}

/// Axum middleware enforcing same-origin checks on all state-changing HTTP methods (`POST`/`PUT`/`PATCH`/`DELETE`).
pub(crate) async fn csrf_origin_guard(req: Request, next: Next) -> Response {
    let is_mutation = matches!(
        *req.method(),
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    );
    if is_mutation {
        let headers = req.headers();
        let mut allowed = is_same_origin_mutation_allowed(headers);
        if allowed
            && let Some(principal) = req.extensions().get::<crate::auth::AuthPrincipal>()
            && principal.is_tailscale()
        {
            let has_bearer = headers
                .get(header::AUTHORIZATION)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.starts_with("Bearer "));
            let is_peer_api = headers.contains_key("x-redstart-peer-id");
            let is_simple_form = headers
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|ct| {
                    let low = ct.to_ascii_lowercase();
                    low.starts_with("application/x-www-form-urlencoded")
                        || low.starts_with("multipart/form-data")
                        || low.starts_with("text/plain")
                });
            if !has_bearer && !is_peer_api && is_simple_form {
                let has_origin = headers.contains_key(header::ORIGIN);
                let sec_same = headers
                    .get("sec-fetch-site")
                    .and_then(|v| v.to_str().ok())
                    .is_some_and(|s| s.trim().eq_ignore_ascii_case("same-origin"));
                if !has_origin && !sec_same {
                    allowed = false;
                }
            }
        }
        if !allowed {
            warn!(
                method = %req.method(),
                uri = %req.uri(),
                "Blocked cross-origin/cross-port state-changing request"
            );
            return (
                StatusCode::FORBIDDEN,
                "Cross-origin or cross-port request rejected",
            )
                .into_response();
        }
    }
    next.run(req).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn mints_verifies_and_revokes_signed_cookies_without_leaking_master_token() {
        let master = "super-secret-master-token;injected=1";
        let signed = mint_session_cookie_value(master);
        assert!(!signed.contains("super-secret"));
        assert!(!signed.contains(';'));
        assert!(verify_session_cookie_value(&signed, master));
        assert!(!verify_session_cookie_value(&signed, "wrong-token"));
        assert!(!verify_session_cookie_value(master, master));

        let mut headers = HeaderMap::new();
        headers.insert(
            header::COOKIE,
            HeaderValue::from_str(&format!(
                "redstart_session=bogus; redstart_session={signed}"
            ))
            .expect("hdr"),
        );
        assert!(has_valid_session_cookie(&headers, master));

        revoke_all_sessions();
        assert!(!verify_session_cookie_value(&signed, master));
    }

    #[test]
    fn scopes_cookie_path_and_detects_case_insensitive_https() {
        let mut ts_headers = HeaderMap::new();
        ts_headers.insert(
            header::HOST,
            HeaderValue::from_static("Box.Tailnet.TS.NET:8444"),
        );
        let root_cookie = build_session_cookie("tok", &ts_headers, "", None);
        assert!(root_cookie.contains("Path=/;"));
        assert!(root_cookie.contains("HttpOnly"));
        assert!(root_cookie.contains("SameSite=Lax"));
        assert!(root_cookie.contains("; Secure"));

        let acp_cookie = build_session_cookie("tok", &ts_headers, "/acp", None);
        assert!(acp_cookie.contains("Path=/acp;"));

        let mut local_headers = HeaderMap::new();
        local_headers.insert(header::HOST, HeaderValue::from_static("127.0.0.1:9123"));
        let local_cookie = build_session_cookie("tok", &local_headers, "", None);
        assert!(!local_cookie.contains("; Secure"));
    }

    #[test]
    fn blocks_same_site_cross_port_csrf_mutations() {
        let mut cross_port = HeaderMap::new();
        cross_port.insert(header::HOST, HeaderValue::from_static("127.0.0.1:9123"));
        cross_port.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://127.0.0.1:3000"),
        );
        cross_port.insert("sec-fetch-site", HeaderValue::from_static("same-site"));
        cross_port.insert(
            header::COOKIE,
            HeaderValue::from_static("redstart_session=abc"),
        );
        assert!(!is_same_origin_mutation_allowed(&cross_port));

        let mut same_origin = HeaderMap::new();
        same_origin.insert(header::HOST, HeaderValue::from_static("127.0.0.1:9123"));
        same_origin.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://127.0.0.1:9123"),
        );
        same_origin.insert("sec-fetch-site", HeaderValue::from_static("same-origin"));
        same_origin.insert(
            header::COOKIE,
            HeaderValue::from_static("redstart_session=abc"),
        );
        assert!(is_same_origin_mutation_allowed(&same_origin));

        let mut bearer_req = HeaderMap::new();
        bearer_req.insert(header::HOST, HeaderValue::from_static("127.0.0.1:9123"));
        bearer_req.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Bearer tok"),
        );
        assert!(is_same_origin_mutation_allowed(&bearer_req));
    }
}
