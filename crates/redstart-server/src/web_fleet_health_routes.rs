use std::collections::HashMap;

use axum::extract::{Form, Path as AxumPath, Query, State};
use axum::response::{Html, IntoResponse};
use maud::html;
use serde::Deserialize;

use crate::auth::RequestAuth;
use crate::fleet_aggregate::{
    all_effective_peers, effective_self_identity, enabled_peers, run_fleet_sync,
};
use crate::fleet_health::{collect_fleet_health, trigger_peer_rolling_updates};
use crate::fleet_routes::{is_self_target, resolve_target_peer};
use crate::fleet_store::{
    FleetPeerPublic, UpsertFleetPeerRequest, delete_fleet_peer, upsert_fleet_peer,
};
use crate::host_peers::{delete_saved_host, discover_tailnet_redstart_hosts, list_saved_hosts};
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
    host_id: String,
    #[serde(default)]
    enabled: Option<String>,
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
    let peers: Vec<FleetPeerPublic> = all_effective_peers(state)
        .await
        .iter()
        .map(FleetPeerPublic::from)
        .collect();
    let (_, _, discovered) = discover_tailnet_redstart_hosts(false).await;
    let unsaved: Vec<_> = discovered
        .into_iter()
        .filter(|d| {
            !peers
                .iter()
                .any(|p| p.web_url.eq_ignore_ascii_case(&d.web_url))
        })
        .collect();
    let saved_bookmarks = match state.db().await {
        Some(db) => list_saved_hosts(db.pool()).await.unwrap_or_default(),
        None => Vec::new(),
    };
    Html(
        render_fleet_health_partial(
            &health,
            &peers,
            &unsaved,
            &saved_bookmarks,
            prefix,
            feedback,
        )
        .into_string(),
    )
    .into_response()
}

pub(crate) async fn fleet_health_html(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    Query(query): Query<HashMap<String, String>>,
    prefix: &'static str,
) -> axum::response::Response {
    if let Err(r) = check_auth(&auth) {
        return r;
    }
    let check_updates = query
        .get("check_updates")
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    render_health_response(&state, check_updates, prefix, None).await
}

pub(crate) async fn fleet_save_peer_html(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    Form(form): Form<PeerForm>,
    prefix: &'static str,
) -> axum::response::Response {
    if let Err(r) = check_auth(&auth) {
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
        host_id: (!form.host_id.trim().is_empty()).then_some(form.host_id),
        tailnet_dns_name: (!form.tailnet_dns_name.trim().is_empty())
            .then_some(form.tailnet_dns_name),
        mac_address: (!form.mac_address.trim().is_empty()).then_some(form.mac_address),
        wol_broadcast: (!form.wol_broadcast.trim().is_empty()).then_some(form.wol_broadcast),
        enabled: Some(
            !form
                .enabled
                .as_deref()
                .is_some_and(|v| v.eq_ignore_ascii_case("false") || v == "0"),
        ),
    };
    let explicit_toggle = form
        .enabled
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let fb = match state.db().await {
        Some(db) => match upsert_fleet_peer(db.pool(), &req).await {
            Ok(p) => {
                let _ = crate::remote_agent_catalog::prune_disabled_remote_agents(&state).await;
                if !p.enabled {
                    format!("Muted host '{}'.", p.name)
                } else if explicit_toggle.is_some() {
                    format!("Unmuted host '{}'.", p.name)
                } else {
                    format!("Saved trusted host '{}'.", p.name)
                }
            }
            Err(e) => format!("Could not save host: {e}"),
        },
        None => "Database unavailable.".to_owned(),
    };
    render_health_response(&state, false, prefix, Some(&fb)).await
}

pub(crate) async fn fleet_del_peer_html(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    AxumPath(id): AxumPath<String>,
    prefix: &'static str,
) -> axum::response::Response {
    if let Err(r) = check_auth(&auth) {
        return r;
    }
    if let Some(db) = state.db().await
        && delete_fleet_peer(db.pool(), &id).await.unwrap_or(false)
    {
        let _ = crate::remote_agent_catalog::prune_disabled_remote_agents(&state).await;
    }
    render_health_response(&state, false, prefix, Some("Removed trusted host.")).await
}

pub(crate) async fn fleet_del_bookmark_html(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    AxumPath(id): AxumPath<String>,
    prefix: &'static str,
) -> axum::response::Response {
    if let Err(r) = check_auth(&auth) {
        return r;
    }
    if let Some(db) = state.db().await {
        let _ = delete_saved_host(db.pool(), &id).await;
    }
    render_health_response(&state, false, prefix, Some("Removed bookmark.")).await
}

pub(crate) async fn fleet_update_html(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    Form(form): Form<UpdateForm>,
    prefix: &'static str,
) -> axum::response::Response {
    if let Err(r) = check_auth(&auth) {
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
    } else {
        let peers: Vec<_> = enabled_peers(&state)
            .await
            .into_iter()
            .filter(|p| p.role.as_deref() != Some("sandbox"))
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
    RequestAuth(auth): RequestAuth,
) -> axum::response::Response {
    if let Err(r) = check_auth(&auth) {
        return r;
    }
    let msg = match run_fleet_sync(&state).await {
        Ok(r) if r.peers_synced == 0 && r.peers_failed == 0 => {
            "No trusted hosts configured to sync yet.".to_owned()
        }
        Ok(r) => format!(
            "Synced {} host(s){} (memories, bookmarks & prefs).",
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
