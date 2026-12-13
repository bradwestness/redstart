use std::collections::{BTreeMap, HashMap};

use axum::Router;
use axum::extract::{DefaultBodyLimit, Path as AxumPath, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json};
use axum::routing::{delete, get, post};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::auth::{AuthPrincipal, CapabilitySet, RequestAuth};
use crate::fleet_aggregate::{
    all_effective_peers, effective_self_identity, enabled_peers, run_fleet_sync,
};
use crate::fleet_client::{probe_peer_health, relay_wol_via_peer};
use crate::fleet_health::{
    FleetUpdateHostResult, collect_fleet_health, trigger_peer_rolling_updates,
};
use crate::fleet_inbox_routes::inbox_and_schedule_routes;
use crate::fleet_ops_routes::ops_and_transfer_routes;
use crate::fleet_prefs_store::{has_multiple_hosts, list_synced_prefs, upsert_synced_prefs};
use crate::fleet_store::{
    FleetPeerPublic, FleetPeerRecord, UpsertFleetPeerRequest, delete_fleet_peer, upsert_fleet_peer,
};
use crate::fleet_sync::{
    FleetSyncBundle, FleetSyncExchangeResponse, collect_local_sync_bundle, merge_remote_sync_bundle,
};
use crate::fleet_wol::{WolDispatchRequest, send_wol_magic_packet};
use crate::self_update::UpdateChannel;
use crate::self_update_routes::apply_self_update_for_fleet;
use crate::server::RouterState;

const FLEET_JSON_LIMIT: usize = 512 * 1024;
const FLEET_SYNC_LIMIT: usize = 2 * 1024 * 1024;

#[derive(Debug, Deserialize)]
struct FleetUpdateRequest {
    #[serde(default)]
    host_id: Option<String>,
    #[serde(default)]
    include_self: bool,
    #[serde(default)]
    channel: Option<String>,
}

#[derive(Debug, Deserialize)]
struct FleetWakePeerRequest {
    #[serde(default)]
    relay_peer_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct FleetPrefsUpdateRequest {
    prefs: BTreeMap<String, String>,
}

/// Returns Axum JSON API routes for `/api/fleet/*` (mirrored under `/acp/api/fleet/*`).
pub(crate) fn routes() -> Router<RouterState> {
    let api = Router::new()
        .route("/peers", get(list_peers_handler).post(upsert_peer_handler))
        .route("/peers/{id}", delete(delete_peer_handler))
        .route("/peers/{id}/wake", post(wake_peer_handler))
        .route("/health", get(fleet_health_handler))
        .route("/update", post(fleet_update_handler))
        .route("/wol", post(local_wol_handler))
        .route("/prefs", get(list_prefs_handler).post(upsert_prefs_handler))
        .route("/sync", post(fleet_sync_handler))
        .route(
            "/sessions",
            get(crate::fleet_sessions::fleet_sessions_handler),
        )
        .route(
            "/sessions/meta",
            post(crate::fleet_session_meta::fleet_session_meta_handler),
        )
        .route(
            "/launch-targets",
            get(crate::fleet_launch::launch_targets_handler),
        )
        .route("/launch", post(crate::fleet_launch::fleet_launch_handler))
        .route("/dirs", get(crate::fleet_dirs::fleet_dirs_handler))
        .merge(inbox_and_schedule_routes())
        .layer(DefaultBodyLimit::max(FLEET_JSON_LIMIT));

    let sync_exchange = Router::new()
        .route("/sync/exchange", post(fleet_sync_exchange_handler))
        .layer(DefaultBodyLimit::max(FLEET_SYNC_LIMIT));
    let ops_transfer = ops_and_transfer_routes();

    Router::new()
        .nest(
            "/api/fleet",
            api.clone()
                .merge(sync_exchange.clone())
                .merge(ops_transfer.clone()),
        )
        .nest(
            "/acp/api/fleet",
            api.merge(sync_exchange).merge(ops_transfer),
        )
        .merge(crate::web_fleet_routes::routes())
        .merge(crate::mcp_hub_routes::routes())
}

fn err_resp(status: StatusCode, msg: impl Into<String>) -> axum::response::Response {
    (status, Json(json!({"error": msg.into()}))).into_response()
}

async fn require_db(state: &RouterState) -> Result<&crate::db::ServerDb, axum::response::Response> {
    state
        .db()
        .await
        .ok_or_else(|| err_resp(StatusCode::SERVICE_UNAVAILABLE, "database unavailable"))
}

pub(crate) fn require_auth(principal: &AuthPrincipal) -> Result<(), (StatusCode, Json<Value>)> {
    principal.require_json(CapabilitySet::EMPTY)
}

pub(crate) fn is_self_target(state: &RouterState, target_host_id: &str) -> bool {
    let id = effective_self_identity(state);
    let t = target_host_id.trim();
    t.is_empty()
        || t.eq_ignore_ascii_case("self")
        || t.eq_ignore_ascii_case("local")
        || t == id.host_id
        || t.eq_ignore_ascii_case(&id.host_name)
}

pub(crate) async fn resolve_target_peer(
    state: &RouterState,
    host_id: &str,
) -> Result<FleetPeerRecord, (StatusCode, Json<Value>)> {
    let peers = all_effective_peers(state).await;
    if let Some(peer) = crate::mesh_registry::find_effective_peer(peers, host_id) {
        if peer.enabled {
            return Ok(peer);
        }
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "target peer is disabled"})),
        ));
    }
    Err((
        StatusCode::NOT_FOUND,
        Json(json!({"error": format!("unknown fleet peer '{host_id}'")})),
    ))
}

async fn list_peers_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if let Err(resp) = require_auth(&auth) {
        return resp.into_response();
    }
    if query
        .get("refresh")
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
    {
        let _ = state.mesh.refresh_now(true).await;
    }
    let peers = all_effective_peers(&state).await;
    let public: Vec<FleetPeerPublic> = peers.iter().map(FleetPeerPublic::from).collect();
    Json(json!({ "peers": public })).into_response()
}

async fn upsert_peer_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    Json(req): Json<UpsertFleetPeerRequest>,
) -> impl IntoResponse {
    if let Err(resp) = require_auth(&auth) {
        return resp.into_response();
    }
    let db = match require_db(&state).await {
        Ok(d) => d,
        Err(r) => return r,
    };
    match upsert_fleet_peer(db.pool(), &req).await {
        Ok(peer) => {
            let local = crate::mcp_hub_store::list_mcp_hub_servers(db.pool())
                .await
                .unwrap_or_default();
            let _ = crate::mcp_hub_mesh::resolve_and_sync_mesh_mcp(&state, db.pool(), &local).await;
            Json(json!({ "ok": true, "peer": FleetPeerPublic::from(&peer) })).into_response()
        }
        Err(err) => err_resp(StatusCode::BAD_REQUEST, err.to_string()),
    }
}

async fn delete_peer_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    AxumPath(id): AxumPath<String>,
) -> impl IntoResponse {
    if let Err(resp) = require_auth(&auth) {
        return resp.into_response();
    }
    let db = match require_db(&state).await {
        Ok(d) => d,
        Err(r) => return r,
    };
    match delete_fleet_peer(db.pool(), &id).await {
        Ok(deleted) => {
            if deleted {
                let local = crate::mcp_hub_store::list_mcp_hub_servers(db.pool())
                    .await
                    .unwrap_or_default();
                let _ =
                    crate::mcp_hub_mesh::resolve_and_sync_mesh_mcp(&state, db.pool(), &local).await;
            }
            Json(json!({ "ok": deleted })).into_response()
        }
        Err(err) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()),
    }
}

async fn fleet_health_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if let Err(resp) = require_auth(&auth) {
        return resp.into_response();
    }
    let check_updates = query
        .get("check_updates")
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    Json(collect_fleet_health(&state, check_updates).await).into_response()
}

async fn fleet_update_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    Json(req): Json<FleetUpdateRequest>,
) -> impl IntoResponse {
    if let Err(resp) = require_auth(&auth) {
        return resp.into_response();
    }
    let identity = effective_self_identity(&state);
    let channel_str = req.channel.as_deref();
    let update_channel = match channel_str {
        Some(c) if c.eq_ignore_ascii_case("beta") => UpdateChannel::Beta,
        _ => UpdateChannel::Stable,
    };

    let mut results: Vec<FleetUpdateHostResult> = Vec::new();
    let mut update_self = req.include_self;

    if let Some(target) = req
        .host_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if is_self_target(&state, target) {
            update_self = true;
        } else {
            let peer = match resolve_target_peer(&state, target).await {
                Ok(p) => p,
                Err(resp) => return resp.into_response(),
            };
            results.extend(
                trigger_peer_rolling_updates(vec![peer], channel_str, &identity.host_id).await,
            );
        }
    } else {
        let peers: Vec<FleetPeerRecord> = enabled_peers(&state)
            .await
            .into_iter()
            .filter(|p| p.role.as_deref() != Some("sandbox"))
            .collect();
        results.extend(trigger_peer_rolling_updates(peers, channel_str, &identity.host_id).await);
    }

    if update_self {
        match apply_self_update_for_fleet(Some(update_channel)).await {
            Ok((updated, msg)) => results.push(FleetUpdateHostResult {
                host_id: identity.host_id,
                host_name: identity.host_name,
                ok: true,
                status: if updated {
                    "updating".to_owned()
                } else {
                    "up_to_date".to_owned()
                },
                detail: msg,
            }),
            Err(err) => results.push(FleetUpdateHostResult {
                host_id: identity.host_id,
                host_name: identity.host_name,
                ok: false,
                status: "failed".to_owned(),
                detail: err,
            }),
        }
    }

    Json(json!({ "ok": true, "results": results })).into_response()
}

async fn local_wol_handler(
    RequestAuth(auth): RequestAuth,
    Json(req): Json<WolDispatchRequest>,
) -> impl IntoResponse {
    if let Err(resp) = require_auth(&auth) {
        return resp.into_response();
    }
    match send_wol_magic_packet(&req.mac_address, req.broadcast.as_deref()).await {
        Ok(resp) => Json(resp).into_response(),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": err.to_string()})),
        )
            .into_response(),
    }
}

async fn wake_peer_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    AxumPath(id): AxumPath<String>,
    body: Option<Json<FleetWakePeerRequest>>,
) -> impl IntoResponse {
    if let Err(resp) = require_auth(&auth) {
        return resp.into_response();
    }
    let peer = match resolve_target_peer(&state, &id).await {
        Ok(p) => p,
        Err(resp) => return resp.into_response(),
    };
    let Some(mac) = peer.mac_address.as_deref() else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": format!("peer '{}' has no MAC address configured for Wake-on-LAN", peer.name)})),
        )
            .into_response();
    };
    let self_id = effective_self_identity(&state).host_id;
    let relay_id = body
        .and_then(|Json(b)| b.relay_peer_id)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());

    if let Some(relay) = relay_id
        && !is_self_target(&state, &relay)
    {
        let relay_peer = match resolve_target_peer(&state, &relay).await {
            Ok(p) => p,
            Err(resp) => return resp.into_response(),
        };
        return match relay_wol_via_peer(
            &relay_peer,
            mac,
            peer.wol_broadcast.as_deref(),
            Some(&self_id),
        )
        .await
        {
            Ok(resp) => Json(resp).into_response(),
            Err(err) => (
                StatusCode::BAD_GATEWAY,
                Json(json!({"error": err.to_string()})),
            )
                .into_response(),
        };
    }

    match send_wol_magic_packet(mac, peer.wol_broadcast.as_deref()).await {
        Ok(resp) => Json(resp).into_response(),
        Err(local_err) => {
            let candidates: Vec<FleetPeerRecord> = enabled_peers(&state)
                .await
                .into_iter()
                .filter(|p| p.id != peer.id)
                .collect();
            if !candidates.is_empty() {
                for cand in candidates {
                    if probe_peer_health(&cand, Some(&self_id)).await.is_ok()
                        && let Ok(resp) = relay_wol_via_peer(
                            &cand,
                            mac,
                            peer.wol_broadcast.as_deref(),
                            Some(&self_id),
                        )
                        .await
                    {
                        return Json(resp).into_response();
                    }
                }
            }
            (
                StatusCode::BAD_GATEWAY,
                Json(json!({"error": local_err.to_string()})),
            )
                .into_response()
        }
    }
}

async fn list_prefs_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
) -> impl IntoResponse {
    if let Err(resp) = require_auth(&auth) {
        return resp.into_response();
    }
    let db = match require_db(&state).await {
        Ok(d) => d,
        Err(r) => return r,
    };
    match list_synced_prefs(db.pool()).await {
        Ok(prefs) => {
            let map: BTreeMap<String, String> = prefs
                .iter()
                .map(|p| (p.key.clone(), p.value.clone()))
                .collect();
            let self_id = effective_self_identity(&state);
            let has_mesh = !all_effective_peers(&state).await.is_empty();
            let multi = has_mesh || has_multiple_hosts(db.pool(), &self_id.host_id).await;
            Json(json!({ "prefs": map, "entries": prefs, "has_multiple_hosts": multi }))
                .into_response()
        }
        Err(err) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()),
    }
}

async fn upsert_prefs_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    Json(req): Json<FleetPrefsUpdateRequest>,
) -> impl IntoResponse {
    if let Err(resp) = require_auth(&auth) {
        return resp.into_response();
    }
    let db = match require_db(&state).await {
        Ok(d) => d,
        Err(r) => return r,
    };
    let self_id = effective_self_identity(&state).host_id;
    match upsert_synced_prefs(db.pool(), &req.prefs, &self_id).await {
        Ok(entries) => {
            if req.prefs.keys().any(|k| k.trim() == "busy_send_mode")
                && let Some(entry) = entries.iter().find(|e| e.key == "busy_send_mode")
                && let Some(mode) = crate::db_types::normalize_busy_send_mode(&entry.value)
            {
                let _ = db.update_client_state(None, None, None, Some(mode)).await;
            }
            if req.prefs.keys().any(|k| k.trim() == "auto_archive_days") {
                crate::session_auto_archive::on_auto_archive_pref_updated(db, &state).await;
            }
            let map: BTreeMap<String, String> = entries
                .iter()
                .map(|p| (p.key.clone(), p.value.clone()))
                .collect();
            Json(json!({ "ok": true, "prefs": map, "entries": entries })).into_response()
        }
        Err(err) => err_resp(StatusCode::BAD_REQUEST, err.to_string()),
    }
}

async fn fleet_sync_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
) -> impl IntoResponse {
    if let Err(resp) = require_auth(&auth) {
        return resp.into_response();
    }
    match run_fleet_sync(&state).await {
        Ok(resp) => Json(resp).into_response(),
        Err(err) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()),
    }
}

async fn fleet_sync_exchange_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    Json(remote): Json<FleetSyncBundle>,
) -> impl IntoResponse {
    if let Err(resp) = require_auth(&auth) {
        return resp.into_response();
    }
    let db = match require_db(&state).await {
        Ok(d) => d,
        Err(r) => return r,
    };
    let merged = match merge_remote_sync_bundle(db, &remote).await {
        Ok(m) => m,
        Err(err) => return err_resp(StatusCode::BAD_REQUEST, err.to_string()),
    };
    let self_id = effective_self_identity(&state).host_id;
    match collect_local_sync_bundle(db, &self_id).await {
        Ok(bundle) => Json(FleetSyncExchangeResponse { merged, bundle }).into_response(),
        Err(err) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()),
    }
}
