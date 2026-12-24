use std::collections::HashMap;

use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use maud::{DOCTYPE, Markup, html};
use tracing::warn;

use crate::auth::AuthPrincipal;
use crate::server::{RouterState, constant_time_eq};
use crate::web::render_web_ui;
use crate::web_assets;
pub use crate::web_session::{
    SESSION_COOKIE_NAME, build_clear_cookie, build_session_cookie, extract_session_cookies,
    hardened_constant_time_eq, has_valid_session_cookie, mint_session_cookie_value,
    revoke_all_sessions, verify_session_cookie_value,
};
pub(crate) use crate::web_session::{
    csrf_origin_guard, is_login_rate_limited, record_failed_login,
};

/// Applies consistent anti-clickjacking, referrer, MIME-sniffing, and cache headers to auth/UI responses.
pub(crate) fn apply_security_headers(headers: &mut HeaderMap) {
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("frame-ancestors 'none'; form-action 'self'"),
    );
}

/// Renders the branded Redstart Unlock screen when token auth is enabled and the browser is not yet
/// authenticated.
#[must_use]
pub fn render_unlock_page(host_name: &str, base_prefix: &str, error: Option<&str>) -> Markup {
    let assets = web_assets::urls(base_prefix);
    let favicon_href = format!("{base_prefix}/favicon.ico");
    let manifest_href = format!("{base_prefix}/manifest.webmanifest");
    let apple_icon_href = format!("{base_prefix}/pwa/icon-192.png");
    let login_action = format!("{base_prefix}/auth/login");

    html! {
        (DOCTYPE)
        html lang="en" data-theme="dark" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                meta name="theme-color" content="#14171d";
                meta name="apple-mobile-web-app-capable" content="yes";
                meta name="apple-mobile-web-app-title" content="Redstart";
                title { "Unlock Redstart — " (host_name) }
                link rel="icon" type="image/png" href=(favicon_href);
                link rel="apple-touch-icon" href=(apple_icon_href);
                link rel="manifest" href=(manifest_href);
                link rel="stylesheet" href=(assets.pico_css);
                link rel="stylesheet" href=(assets.fonts_css);
                link rel="stylesheet" href=(assets.web_css);
            }
            body style="min-height:100vh;display:flex;align-items:center;justify-content:center;padding:1.25rem;background:var(--rs-bg);" {
                article style="max-width:410px;width:100%;margin:0;border:1px solid var(--rs-border);border-radius:1rem;background:var(--rs-surface);padding:1.5rem;" {
                    div style="display:flex;flex-direction:column;align-items:center;text-align:center;gap:0.4rem;margin-bottom:1.1rem;" {
                        img src=(favicon_href) alt="Redstart" style="width:56px;height:56px;border-radius:14px;";
                        h2 style="margin:0.25rem 0 0;font-size:1.25rem;" { "Unlock Redstart" }
                        div class="rs-muted rs-mono" style="font-size:0.8rem;" { (host_name) }
                        p class="rs-muted" style="margin:0.25rem 0 0;font-size:0.82rem;" {
                            "Enter your server access token to sign in. Your session is stored in an HttpOnly signed cookie."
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
    principal: &AuthPrincipal,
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
    let public_url = state.app.pairing.as_ref().map(|p| p.url.as_str());

    if let Some(expected) = state.app.token.as_deref()
        && !expected.trim().is_empty()
    {
        let expected_trimmed = expected.trim();
        let header_authorized = principal.is_authenticated()
            && !matches!(principal.kind, crate::auth::AuthKind::QueryToken);
        if let Some(provided) = query.get("token") {
            if is_login_rate_limited() {
                if !header_authorized {
                    warn!("Rate-limited ?token= unlock attempt");
                    let mut resp = (
                        StatusCode::TOO_MANY_REQUESTS,
                        [(header::RETRY_AFTER, "60")],
                        render_unlock_page(
                            host_name,
                            base_prefix,
                            Some("Too many failed unlock attempts. Please wait a minute and try again."),
                        ),
                    )
                        .into_response();
                    apply_security_headers(resp.headers_mut());
                    return resp;
                }
            } else if constant_time_eq(provided.as_bytes(), expected_trimmed.as_bytes()) {
                let cookie =
                    build_session_cookie(expected_trimmed, headers, base_prefix, public_url);
                let mut resp = StatusCode::SEE_OTHER.into_response();
                let redirect_target = build_clean_redirect_location(clean_redirect_path, query);
                if let Ok(loc) = HeaderValue::from_str(&redirect_target) {
                    resp.headers_mut().insert(header::LOCATION, loc);
                }
                if let Ok(ck) = HeaderValue::from_str(&cookie) {
                    resp.headers_mut().insert(header::SET_COOKIE, ck);
                }
                apply_security_headers(resp.headers_mut());
                return resp;
            } else if !header_authorized {
                record_failed_login();
                warn!("Rejected invalid ?token= unlock attempt");
                let mut resp = (
                    StatusCode::UNAUTHORIZED,
                    render_unlock_page(
                        host_name,
                        base_prefix,
                        Some("Invalid access token. Run `redstart-server pair` on your host to view or scan your token."),
                    ),
                )
                    .into_response();
                apply_security_headers(resp.headers_mut());
                return resp;
            }
        }

        if !header_authorized {
            let mut resp = render_unlock_page(host_name, base_prefix, None).into_response();
            apply_security_headers(resp.headers_mut());
            return resp;
        }
    } else if !principal.is_authenticated() {
        let mut resp = (StatusCode::UNAUTHORIZED, "Unauthorized").into_response();
        apply_security_headers(resp.headers_mut());
        return resp;
    }
    let mut resp = render_web_ui(host_name, default_cwd, base_prefix).into_response();
    apply_security_headers(resp.headers_mut());
    resp
}

/// Builds the post-`?token=` 303 redirect target preserving safe non-token deep-link query params
/// (`session`, `agent`, `tab`, `draft_id`, etc.) while stripping `token`.
pub(crate) fn build_clean_redirect_location(
    clean_redirect_path: &str,
    query: &HashMap<String, String>,
) -> String {
    let mut pairs: Vec<(&str, &str)> = query
        .iter()
        .filter(|(k, _)| !k.eq_ignore_ascii_case("token"))
        .filter(|(k, v)| {
            !k.is_empty() && !k.chars().any(char::is_control) && !v.chars().any(char::is_control)
        })
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    if pairs.is_empty() {
        return clean_redirect_path.to_owned();
    }
    pairs.sort_unstable_by(|a, b| a.0.cmp(b.0));
    let encoded: Vec<String> = pairs
        .into_iter()
        .map(|(k, v)| {
            format!(
                "{}={}",
                crate::fleet_client::encode_uri_segment(k),
                crate::fleet_client::encode_uri_segment(v)
            )
        })
        .collect();
    let sep = if clean_redirect_path.contains('?') {
        "&"
    } else {
        "?"
    };
    format!("{clean_redirect_path}{sep}{}", encoded.join("&"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_redirect_preserves_deep_link_params_and_strips_token() {
        let mut q = HashMap::new();
        q.insert("token".to_owned(), "super-secret".to_owned());
        q.insert("TOKEN".to_owned(), "also-secret".to_owned());
        q.insert("session".to_owned(), "sess/1 2".to_owned());
        q.insert("agent".to_owned(), "claude".to_owned());
        q.insert("draft_id".to_owned(), "d-42".to_owned());
        q.insert("bad".to_owned(), "line1\r\nInjected: 1".to_owned());

        let loc = build_clean_redirect_location("/acp/ui", &q);
        assert_eq!(
            loc,
            "/acp/ui?agent=claude&draft_id=d-42&session=sess%2F1%202"
        );
        assert!(!loc.contains("secret"));

        let only_tok = HashMap::from([("token".to_owned(), "abc".to_owned())]);
        assert_eq!(build_clean_redirect_location("/", &only_tok), "/");
    }
}
