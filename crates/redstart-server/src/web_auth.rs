use std::collections::HashMap;

use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use maud::{DOCTYPE, Markup, html};

use crate::server::{RouterState, constant_time_eq, is_authorized};
use crate::web::render_web_ui;
use crate::web_assets;

pub const SESSION_COOKIE_NAME: &str = "redstart_session";
const SESSION_MAX_AGE_SECS: u64 = 30 * 24 * 60 * 60;

/// Extracts the `redstart_session` cookie value from HTTP request headers.
#[must_use]
pub fn extract_session_cookie(headers: &HeaderMap) -> Option<&str> {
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
                return Some(val);
            }
        }
    }
    None
}

fn should_set_secure_cookie(headers: &HeaderMap) -> bool {
    if headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|proto| proto.eq_ignore_ascii_case("https"))
    {
        return true;
    }
    headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|host| {
            let host_only = host.split(':').next().unwrap_or(host);
            host_only.ends_with(".ts.net")
        })
}

/// Builds a `Set-Cookie` header value storing the validated bearer token in an `HttpOnly` cookie.
#[must_use]
pub fn build_session_cookie(token: &str, headers: &HeaderMap) -> String {
    let secure = if should_set_secure_cookie(headers) {
        "; Secure"
    } else {
        ""
    };
    format!(
        "{SESSION_COOKIE_NAME}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={SESSION_MAX_AGE_SECS}{secure}"
    )
}

/// Builds a `Set-Cookie` header value clearing the session cookie.
#[must_use]
pub fn build_clear_cookie(headers: &HeaderMap) -> String {
    let secure = if should_set_secure_cookie(headers) {
        "; Secure"
    } else {
        ""
    };
    format!("{SESSION_COOKIE_NAME}=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0{secure}")
}

/// Renders the branded Redstart Unlock screen when token auth is enabled and the browser is not yet
/// authenticated.
#[must_use]
pub fn render_unlock_page(host_name: &str, base_prefix: &str, error: Option<&str>) -> Markup {
    let assets = web_assets::urls(base_prefix);
    let favicon_href = format!("{base_prefix}/favicon.ico");
    let login_action = format!("{base_prefix}/auth/login");

    html! {
        (DOCTYPE)
        html lang="en" data-theme="dark" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                title { "Unlock Redstart — " (host_name) }
                link rel="icon" type="image/png" href=(favicon_href);
                link rel="stylesheet" href=(assets.pico_css);
                link rel="stylesheet" href=(assets.web_css);
            }
            body style="min-height:100vh;display:flex;align-items:center;justify-content:center;padding:1.25rem;background:var(--rs-bg);" {
                article style="max-width:410px;width:100%;margin:0;border:1px solid var(--rs-border);border-radius:1rem;background:var(--rs-surface);padding:1.5rem;" {
                    div style="display:flex;flex-direction:column;align-items:center;text-align:center;gap:0.4rem;margin-bottom:1.1rem;" {
                        img src=(favicon_href) alt="Redstart" style="width:56px;height:56px;border-radius:14px;";
                        h2 style="margin:0.25rem 0 0;font-size:1.25rem;" { "Unlock Redstart" }
                        div class="rs-muted rs-mono" style="font-size:0.8rem;" { (host_name) }
                        p class="rs-muted" style="margin:0.25rem 0 0;font-size:0.82rem;" {
                            "Enter your server access token to sign in. Your session is stored in an HttpOnly cookie."
                        }
                    }
                    @if let Some(msg) = error {
                        div role="alert" style="margin-bottom:0.85rem;padding:0.55rem 0.75rem;border-radius:0.5rem;border:1px solid rgba(248,113,113,0.45);background:rgba(248,113,113,0.12);color:#fca5a5;font-size:0.8rem;" {
                            (msg)
                        }
                    }
                    form method="post" action=(login_action) style="margin:0;display:flex;flex-direction:column;gap:0.7rem;" {
                        label style="margin:0;font-size:0.78rem;color:var(--rs-muted);" {
                            "Access token"
                            input type="password"
                                name="token"
                                placeholder="Paste REDSTART_TOKEN…"
                                autocomplete="current-password"
                                autofocus
                                required
                                class="rs-mono"
                                style="margin:0.3rem 0 0;";
                        }
                        button type="submit" class="rs-sched-save-btn" style="width:100%;margin:0;border-radius:0.55rem;padding:0.55rem 1rem;" {
                            "Unlock"
                        }
                    }
                    p class="rs-muted" style="margin:0.95rem 0 0;font-size:0.75rem;text-align:center;" {
                        "Need your token or phone QR? Run "
                        code { "redstart-server pair" }
                        " on the host."
                    }
                }
            }
        }
    }
}

/// Serves either the Web UI shell, a clean `303` cookie-exchange redirect (stripping `?token=`),
/// or the branded Unlock page when token auth is configured.
pub(crate) fn serve_web_ui_with_auth(
    state: &RouterState,
    headers: &HeaderMap,
    query: &HashMap<String, String>,
    base_prefix: &str,
    clean_redirect_path: &str,
) -> Response {
    let host_name = state
        .app
        .pairing
        .as_ref()
        .and_then(|p| p.name.as_deref())
        .unwrap_or("Redstart");
    let default_cwd = state
        .app
        .pairing
        .as_ref()
        .and_then(|p| p.cwd.as_deref())
        .unwrap_or(".");

    if let Some(expected) = state.app.token.as_deref() {
        // Exchange `?token=<valid>` into an HttpOnly cookie and strip it from the browser URL bar.
        if let Some(provided) = query.get("token")
            && constant_time_eq(provided.as_bytes(), expected.as_bytes())
        {
            let cookie = build_session_cookie(expected, headers);
            let mut resp = StatusCode::SEE_OTHER.into_response();
            if let Ok(loc) = HeaderValue::from_str(clean_redirect_path) {
                resp.headers_mut().insert(header::LOCATION, loc);
            }
            if let Ok(ck) = HeaderValue::from_str(&cookie) {
                resp.headers_mut().insert(header::SET_COOKIE, ck);
            }
            resp.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            return resp;
        }

        if !is_authorized(Some(expected), headers, query) {
            return (
                [
                    (header::CACHE_CONTROL, "no-store"),
                    (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                    (header::X_FRAME_OPTIONS, "DENY"),
                    (header::REFERRER_POLICY, "no-referrer"),
                ],
                render_unlock_page(host_name, base_prefix, None),
            )
                .into_response();
        }
    }

    (
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::X_FRAME_OPTIONS, "DENY"),
            (header::REFERRER_POLICY, "no-referrer"),
        ],
        render_web_ui(host_name, default_cwd, base_prefix),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_session_cookie_from_cookie_header() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::COOKIE,
            HeaderValue::from_static("theme=dark; redstart_session=abc123; foo=bar"),
        );
        assert_eq!(extract_session_cookie(&headers), Some("abc123"));
    }

    #[test]
    fn adds_secure_flag_for_https_and_tailscale_hosts() {
        let mut ts_headers = HeaderMap::new();
        ts_headers.insert(
            header::HOST,
            HeaderValue::from_static("box.tailnet.ts.net:8444"),
        );
        let cookie = build_session_cookie("tok", &ts_headers);
        assert!(cookie.contains("HttpOnly"));
        assert!(cookie.contains("SameSite=Strict"));
        assert!(cookie.contains("; Secure"));

        let mut local_headers = HeaderMap::new();
        local_headers.insert(header::HOST, HeaderValue::from_static("127.0.0.1:9123"));
        let local_cookie = build_session_cookie("tok", &local_headers);
        assert!(!local_cookie.contains("; Secure"));
    }
}
