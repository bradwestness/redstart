use std::collections::HashMap;

use axum::Router;
use axum::extract::{DefaultBodyLimit, Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json};
use axum::routing::{delete, get, post};
use serde_json::json;

use crate::fleet_routes::require_auth;
use crate::host_identity::current_host_identity;
use crate::push_dispatch::PushDispatcher;
use crate::push_store::{
    ALL_PUSH_EVENTS, PushEndpointPublic, UpsertPushEndpointRequest, delete_push_endpoint,
    has_enabled_push_endpoints, list_push_endpoints, upsert_push_endpoint,
};
use crate::server::RouterState;

const PUSH_JSON_LIMIT: usize = 64 * 1024;

/// Returns Axum JSON API routes for `/api/push/*` (mirrored under `/acp/api/push/*`).
pub(crate) fn routes() -> Router<RouterState> {
    let api = Router::new()
        .route(
            "/endpoints",
            get(list_endpoints_handler).post(upsert_endpoint_handler),
        )
        .route("/endpoints/{id}", delete(delete_endpoint_handler))
        .route("/endpoints/{id}/test", post(test_endpoint_handler))
        .layer(DefaultBodyLimit::max(PUSH_JSON_LIMIT));

    Router::new()
        .nest("/api/push", api.clone())
        .nest("/acp/api/push", api)
}

fn err_resp(status: StatusCode, msg: impl Into<String>) -> axum::response::Response {
    (status, Json(json!({ "error": msg.into() }))).into_response()
}

async fn list_endpoints_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if let Err(resp) = require_auth(&state, &headers, &query) {
        return resp.into_response();
    }
    let Some(db) = state.db().await else {
        return err_resp(StatusCode::SERVICE_UNAVAILABLE, "database unavailable");
    };
    match list_push_endpoints(db.pool()).await {
        Ok(records) => {
            let has_enabled = records.iter().any(|r| r.enabled);
            let endpoints: Vec<PushEndpointPublic> =
                records.iter().map(PushEndpointPublic::from).collect();
            let identity = current_host_identity();
            Json(json!({
                "host_id": identity.host_id,
                "host_name": identity.host_name,
                "has_enabled_endpoints": has_enabled,
                "supported_events": ALL_PUSH_EVENTS,
                "endpoints": endpoints,
            }))
            .into_response()
        }
        Err(err) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()),
    }
}

async fn upsert_endpoint_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Json(req): Json<UpsertPushEndpointRequest>,
) -> impl IntoResponse {
    if let Err(resp) = require_auth(&state, &headers, &query) {
        return resp.into_response();
    }
    let Some(db) = state.db().await else {
        return err_resp(StatusCode::SERVICE_UNAVAILABLE, "database unavailable");
    };
    match upsert_push_endpoint(db.pool(), &req).await {
        Ok(record) => {
            let has_enabled = has_enabled_push_endpoints(db.pool())
                .await
                .unwrap_or(record.enabled);
            Json(json!({
                "ok": true,
                "has_enabled_endpoints": has_enabled,
                "endpoint": PushEndpointPublic::from(&record),
            }))
            .into_response()
        }
        Err(err) => err_resp(StatusCode::BAD_REQUEST, err.to_string()),
    }
}

async fn delete_endpoint_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    AxumPath(id): AxumPath<String>,
) -> impl IntoResponse {
    if let Err(resp) = require_auth(&state, &headers, &query) {
        return resp.into_response();
    }
    let Some(db) = state.db().await else {
        return err_resp(StatusCode::SERVICE_UNAVAILABLE, "database unavailable");
    };
    match delete_push_endpoint(db.pool(), &id).await {
        Ok(deleted) => {
            let has_enabled = has_enabled_push_endpoints(db.pool()).await.unwrap_or(false);
            Json(json!({
                "ok": deleted,
                "has_enabled_endpoints": has_enabled,
            }))
            .into_response()
        }
        Err(err) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()),
    }
}

async fn test_endpoint_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    AxumPath(id): AxumPath<String>,
) -> impl IntoResponse {
    if let Err(resp) = require_auth(&state, &headers, &query) {
        return resp.into_response();
    }
    let Some(db) = state.db().await else {
        return err_resp(StatusCode::SERVICE_UNAVAILABLE, "database unavailable");
    };
    match PushDispatcher::send_test_endpoint(db, &id).await {
        Ok(outcome) => Json(outcome).into_response(),
        Err(err) => err_resp(StatusCode::NOT_FOUND, err.to_string()),
    }
}
