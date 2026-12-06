use std::collections::HashMap;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use serde::Deserialize;

use crate::highlight::{
    HIGHLIGHT_QUEUE_TIMEOUT, HIGHLIGHT_SEMAPHORE, MAX_HIGHLIGHT_BYTES, get_cached_highlight,
    highlight_cache_key, highlight_cached,
};
use crate::render_svg_export::acquire_and_run_blocking_typed;
use crate::server::{RouterState, is_authorized};

/// Maximum JSON request body accepted by `POST /api/highlight`.
pub const MAX_HIGHLIGHT_BODY_BYTES: usize = MAX_HIGHLIGHT_BYTES + 16 * 1024;
const MAX_HINT_BYTES: usize = 512;

#[derive(Debug, Deserialize)]
pub struct HighlightRequest {
    pub code: String,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub is_diff: bool,
}

/// Authenticated routes for `POST /api/highlight` and `/acp/api/highlight`.
pub(crate) fn routes() -> Router<RouterState> {
    let limit = DefaultBodyLimit::max(MAX_HIGHLIGHT_BODY_BYTES);
    Router::new()
        .route("/api/highlight", post(highlight_handler).layer(limit))
        .route("/acp/api/highlight", post(highlight_handler).layer(limit))
}

async fn highlight_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if body.len() > MAX_HIGHLIGHT_BODY_BYTES {
        return (StatusCode::PAYLOAD_TOO_LARGE, "request body too large").into_response();
    }
    let Ok(req) = serde_json::from_slice::<HighlightRequest>(&body) else {
        return (StatusCode::BAD_REQUEST, "invalid JSON payload").into_response();
    };
    if req.code.len() > MAX_HIGHLIGHT_BYTES {
        return (StatusCode::PAYLOAD_TOO_LARGE, "code payload too large").into_response();
    }
    if req
        .language
        .as_deref()
        .is_some_and(|s| s.len() > MAX_HINT_BYTES)
        || req
            .path
            .as_deref()
            .is_some_and(|s| s.len() > MAX_HINT_BYTES)
    {
        return (StatusCode::BAD_REQUEST, "invalid highlight parameters").into_response();
    }
    let key = highlight_cache_key(
        req.language.as_deref(),
        req.path.as_deref(),
        req.is_diff,
        &req.code,
    );
    let hl = if let Some(hit) = get_cached_highlight(&key) {
        Some(hit)
    } else {
        let lang = req.language;
        let path = req.path;
        let is_diff = req.is_diff;
        let code = req.code;
        match acquire_and_run_blocking_typed(
            &HIGHLIGHT_SEMAPHORE,
            HIGHLIGHT_QUEUE_TIMEOUT,
            || get_cached_highlight(&key),
            move || highlight_cached(lang.as_deref(), path.as_deref(), is_diff, &code),
        )
        .await
        {
            Ok(res) => res,
            Err(status) => return status.into_response(),
        }
    };
    let Some(hl) = hl else {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            "unable to highlight source",
        )
            .into_response();
    };
    let Ok(json) = serde_json::to_vec(hl.as_ref()) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let mut resp = (StatusCode::OK, json).into_response();
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=300"),
    );
    resp
}
