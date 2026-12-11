use axum::Router;
use axum::http::{HeaderMap, HeaderValue, Uri, header};
use axum::response::IntoResponse;
use axum::routing::get;
use serde_json::json;

use crate::server::RouterState;

/// Embedded 192x192 PNG brand icon for PWA manifest and Apple Touch Icon.
pub const PWA_ICON_192_PNG: &[u8] = include_bytes!("../../../assets/pwa-icon-192.png");
/// Embedded 512x512 full-bleed PNG brand icon for PWA manifest (any & maskable).
pub const PWA_ICON_512_PNG: &[u8] = include_bytes!("../../../assets/play-store/icon-512.png");

const THEME_COLOR_DARK: &str = "#14171d";

/// Builds the Axum sub-router serving PWA manifest, auth-safe service worker, and icons
/// on both root and `/acp` prefixes.
pub(crate) fn routes() -> Router<RouterState> {
    Router::new()
        .route("/manifest.webmanifest", get(manifest_handler))
        .route("/acp/manifest.webmanifest", get(manifest_handler))
        .route("/sw.js", get(service_worker_handler))
        .route("/acp/sw.js", get(service_worker_handler))
        .route("/pwa/icon-192.png", get(icon_192_handler))
        .route("/acp/pwa/icon-192.png", get(icon_192_handler))
        .route("/pwa/icon-512.png", get(icon_512_handler))
        .route("/acp/pwa/icon-512.png", get(icon_512_handler))
}

fn prefix_from_uri(uri: &Uri) -> &'static str {
    if uri.path().starts_with("/acp/") {
        "/acp"
    } else {
        ""
    }
}

/// Renders the Web App Manifest JSON for `base_prefix` (`""` or `"/acp"`).
///
/// Intentionally omits hostnames, tokens, and session metadata because browsers fetch
/// manifests before or alongside session authentication.
#[must_use]
pub fn render_manifest_json(base_prefix: &str) -> String {
    let scope = if base_prefix.is_empty() { "/" } else { "/acp/" };
    let start_url = format!("{base_prefix}/ui");
    let icon_192 = format!("{base_prefix}/pwa/icon-192.png");
    let icon_512 = format!("{base_prefix}/pwa/icon-512.png");

    json!({
        "id": scope,
        "name": "Redstart",
        "short_name": "Redstart",
        "description": "Tailscale-native local coding agent console.",
        "start_url": start_url,
        "scope": scope,
        "display": "standalone",
        "orientation": "any",
        "background_color": THEME_COLOR_DARK,
        "theme_color": THEME_COLOR_DARK,
        "categories": ["developer", "productivity"],
        "icons": [
            {
                "src": icon_192,
                "sizes": "192x192",
                "type": "image/png",
                "purpose": "any"
            },
            {
                "src": icon_512,
                "sizes": "512x512",
                "type": "image/png",
                "purpose": "any"
            },
            {
                "src": icon_512,
                "sizes": "512x512",
                "type": "image/png",
                "purpose": "maskable"
            }
        ]
    })
    .to_string()
}

/// Renders the minimal, auth-safe Service Worker script for `base_prefix` (`""` or `"/acp"`).
///
/// Security invariants:
/// - NEVER caches `/api/*`, `/workspace/*`, `/mcp`, `/pair`, `/healthz`, `/partials/*`, `/auth/*`,
///   WebSocket upgrades, or authenticated HTML shells.
/// - Caches ONLY same-origin immutable fingerprinted static assets under `{base_prefix}/assets/`
///   and `{base_prefix}/pwa/`.
/// - Provides a branded offline HTML fallback for failed navigations (e.g. when Tailscale is off).
#[must_use]
pub fn render_service_worker_js(base_prefix: &str) -> String {
    let assets_prefix = format!("{base_prefix}/assets/");
    let pwa_prefix = format!("{base_prefix}/pwa/");
    let version = crate::SERVER_VERSION;
    format!(
        r#"const CACHE_NAME = 'redstart-static-{version}';
const ASSETS_PREFIX = '{assets_prefix}';
const PWA_PREFIX = '{pwa_prefix}';
const OFFLINE_HTML = '<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>Redstart — Offline</title><style>body{{margin:0;min-height:100vh;display:grid;place-items:center;background:#14171d;color:#d4dae6;font:15px/1.5 -apple-system,BlinkMacSystemFont,Inter,system-ui,sans-serif;padding:24px}}main{{max-width:380px;background:#1d222b;border:1px solid rgba(255,255,255,.07);border-radius:14px;padding:24px;text-align:center}}h1{{margin:0 0 8px;font-size:1.15rem}}p{{margin:0 0 18px;color:#858f9f;font-size:.9rem}}button{{background:#dd633a;color:#fff;border:0;border-radius:8px;padding:9px 18px;font-weight:600;cursor:pointer}}</style></head><body><main><h1>Host Unreachable</h1><p>Check that Tailscale is connected and redstart-server is running on your host.</p><button type="button" onclick="location.reload()">Retry</button></main></body></html>';

self.addEventListener('install', (event) => {{
  event.waitUntil(self.skipWaiting());
}});

self.addEventListener('activate', (event) => {{
  event.waitUntil(
    caches.keys()
      .then((keys) => Promise.all(keys.filter((k) => k.startsWith('redstart-static-') && k !== CACHE_NAME).map((k) => caches.delete(k))))
      .then(() => self.clients.claim())
  );
}});

self.addEventListener('fetch', (event) => {{
  const req = event.request;
  if (req.method !== 'GET') return;
  const url = new URL(req.url);
  if (url.origin !== self.location.origin) return;

  if (url.pathname.startsWith(ASSETS_PREFIX) || url.pathname.startsWith(PWA_PREFIX)) {{
    event.respondWith(
      caches.open(CACHE_NAME).then((cache) =>
        cache.match(req).then((cached) => {{
          if (cached) return cached;
          return fetch(req).then((resp) => {{
            if (resp && resp.ok && resp.type === 'basic') {{
              cache.put(req, resp.clone());
            }}
            return resp;
          }});
        }})
      )
    );
    return;
  }}

  if (req.mode === 'navigate') {{
    event.respondWith(
      fetch(req).catch(() => new Response(OFFLINE_HTML, {{
        status: 503,
        headers: {{ 'Content-Type': 'text/html; charset=utf-8', 'Cache-Control': 'no-store' }},
      }}))
    );
  }}
}});
"#
    )
}

async fn manifest_handler(uri: Uri) -> impl IntoResponse {
    let prefix = prefix_from_uri(&uri);
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/manifest+json; charset=utf-8"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    (headers, render_manifest_json(prefix))
}

async fn service_worker_handler(uri: Uri) -> impl IntoResponse {
    let prefix = prefix_from_uri(&uri);
    let scope = if prefix.is_empty() { "/" } else { "/acp/" };
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/javascript; charset=utf-8"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    if let Ok(val) = HeaderValue::from_str(scope) {
        headers.insert("Service-Worker-Allowed", val);
    }
    (headers, render_service_worker_js(prefix))
}

async fn icon_192_handler() -> impl IntoResponse {
    png_response(PWA_ICON_192_PNG)
}

async fn icon_512_handler() -> impl IntoResponse {
    png_response(PWA_ICON_512_PNG)
}

fn png_response(bytes: &'static [u8]) -> impl IntoResponse {
    let mut headers = HeaderMap::new();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("image/png"));
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=86400"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    (headers, bytes)
}
