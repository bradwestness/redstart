use std::collections::HashMap;

use axum::extract::{Form, Path as AxumPath, Query, State};
use axum::http::HeaderMap;
use axum::response::{Html, IntoResponse};
use maud::html;
use serde::Deserialize;

use crate::fleet_aggregate::{effective_self_identity, run_fleet_sync};
use crate::fleet_health::{collect_fleet_health, trigger_peer_rolling_updates};
use crate::fleet_routes::{is_self_target, resolve_target_peer};
use crate::fleet_store::{
    FleetPeerPublic, UpsertFleetPeerRequest, delete_fleet_peer, list_fleet_peers, upsert_fleet_peer,
};
use crate::host_peers::discover_tailnet_redstart_hosts;
use crate::self_update::UpdateChannel;
use crate::self_update_routes::apply_self_update_for_fleet;
use crate::server::RouterState;
use crate::web_fleet_partial::render_fleet_health_partial;
use crate::web_fleet_routes::check_auth;

#[derive(Debug, Deserialize)]
pub(crate) struct PeerForm {
    #[serde(default)]
    name: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    token: String,
    #[serde(default)]
    tailnet_dns_name: String,
    #[serde(default)]
    mac_address: String,
    #[serde(default)]
    wol_broadcast: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct UpdateForm {
    #[serde(default)]
    host_id: Option<String>,
    #[serde(default)]
    include_self: Option<String>,
}

async fn render_health_response(
    state: &RouterState,
    check_updates: bool,
    prefix: &str,
    feedback: Option<&str>,
) -> axum::response::Response {
    let health = collect_fleet_health(state, check_updates).await;
    let peers: Vec<FleetPeerPublic> = match state.db.get() {
        Some(db) => list_fleet_peers(db.pool())
            .await
            .unwrap_or_default()
            .iter()
            .map(FleetPeerPublic::from)
            .collect(),
        None => Vec::new(),
    };
    let (_, _, discovered) = discover_tailnet_redstart_hosts(false).await;
    let unsaved: Vec<_> = discovered
        .into_iter()
        .filter(|d| {
            !peers
                .iter()
                .any(|p| p.web_url.eq_ignore_ascii_case(&d.web_url))
        })
        .collect();
    Html(render_fleet_health_partial(&health, &peers, &unsaved, prefix, feedback).into_string())
        .into_response()
}

pub(crate) async fn fleet_health_html(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    prefix: &'static str,
) -> axum::response::Response {
    if let Err(r) = check_auth(&state, &headers, &query) {
        return r;
    }
    let check_updates = query
        .get("check_updates")
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    render_health_response(&state, check_updates, prefix, None).await
}

pub(crate) async fn fleet_save_peer_html(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Form(form): Form<PeerForm>,
    prefix: &'static str,
) -> axum::response::Response {
    if let Err(r) = check_auth(&state, &headers, &query) {
        return r;
    }
    let raw_url = form.url.trim();
    let is_pairing = raw_url.to_ascii_lowercase().starts_with("redstart://");
    let req = UpsertFleetPeerRequest {
        id: None,
        pairing_uri: is_pairing.then(|| raw_url.to_owned()),
        name: (!form.name.trim().is_empty()).then(|| form.name.clone()),
        url: (!is_pairing && !raw_url.is_empty()).then(|| raw_url.to_owned()),
        token: (!form.token.trim().is_empty()).then(|| form.token.clone()),
        clear_token: false,
        host_id: None,
        tailnet_dns_name: (!form.tailnet_dns_name.trim().is_empty())
            .then_some(form.tailnet_dns_name),
        mac_address: (!form.mac_address.trim().is_empty()).then_some(form.mac_address),
        wol_broadcast: (!form.wol_broadcast.trim().is_empty()).then_some(form.wol_broadcast),
        enabled: Some(true),
    };
    let fb = match state.db.get() {
        Some(db) => match upsert_fleet_peer(db.pool(), &req).await {
            Ok(p) => format!("Saved trusted peer '{}'.", p.name),
            Err(e) => format!("Could not save peer: {e}"),
        },
        None => "Database unavailable.".to_owned(),
    };
    render_health_response(&state, false, prefix, Some(&fb)).await
}

pub(crate) async fn fleet_del_peer_html(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    AxumPath(id): AxumPath<String>,
    prefix: &'static str,
) -> axum::response::Response {
    if let Err(r) = check_auth(&state, &headers, &query) {
        return r;
    }
    if let Some(db) = state.db.get() {
        let _ = delete_fleet_peer(db.pool(), &id).await;
    }
    render_health_response(&state, false, prefix, Some("Removed trusted peer.")).await
}

pub(crate) async fn fleet_update_html(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Form(form): Form<UpdateForm>,
    prefix: &'static str,
) -> axum::response::Response {
    if let Err(r) = check_auth(&state, &headers, &query) {
        return r;
    }
    let identity = effective_self_identity(&state);
    let mut notes = Vec::new();
    let mut update_self = form
        .include_self
        .as_deref()
        .is_some_and(|v| v == "true" || v == "1");

    if let Some(target) = form
        .host_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if is_self_target(&state, target) {
            update_self = true;
        } else if let Ok(peer) = resolve_target_peer(&state, target).await {
            for r in trigger_peer_rolling_updates(vec![peer], None, &identity.host_id).await {
                notes.push(format!("{}: {}", r.host_name, r.status));
            }
        }
    } else if let Some(db) = state.db.get() {
        let peers: Vec<_> = list_fleet_peers(db.pool())
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|p| p.enabled && p.host_id.as_deref() != Some(&identity.host_id))
            .collect();
        for r in trigger_peer_rolling_updates(peers, None, &identity.host_id).await {
            notes.push(format!("{}: {}", r.host_name, r.status));
        }
    }
    if update_self {
        match apply_self_update_for_fleet(Some(UpdateChannel::Stable)).await {
            Ok((_updated, msg)) => notes.push(format!("{}: {msg}", identity.host_name)),
            Err(e) => notes.push(format!("{}: {e}", identity.host_name)),
        }
    }
    let fb = if notes.is_empty() {
        "No hosts needed updates.".to_owned()
    } else {
        format!("Rolling update: {}", notes.join(" · "))
    };
    render_health_response(&state, false, prefix, Some(&fb)).await
}

pub(crate) async fn fleet_sync_html(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> axum::response::Response {
    if let Err(r) = check_auth(&state, &headers, &query) {
        return r;
    }
    let msg = match run_fleet_sync(&state).await {
        Ok(r) if r.peers_synced == 0 && r.peers_failed == 0 => {
            "No trusted peers configured to sync yet.".to_owned()
        }
        Ok(r) => format!(
            "Synced {} peer(s){} (memories, bookmarks & prefs).",
            r.peers_synced,
            if r.peers_failed > 0 {
                format!(", {} failed", r.peers_failed)
            } else {
                String::new()
            }
        ),
        Err(e) => format!("Sync failed: {e}"),
    };
    Html(html! { div class="rs-fleet-notice" role="status" { (msg) } }.into_string())
        .into_response()
}
