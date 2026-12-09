//! Fleet-wide parked wait action resolution (local or relayed over tailnet to a trusted peer).

use axum::http::StatusCode;
use axum::response::Json;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::fleet_aggregate::effective_self_identity;
use crate::fleet_client::{encode_uri_segment, peer_post_json};
use crate::fleet_inbox_routes::map_run_error;
use crate::fleet_routes::{is_self_target, resolve_target_peer};
use crate::run_waits_types::{DurableHumanResponse, validate_wait_id};
use crate::server::RouterState;

#[derive(Debug, Deserialize)]
pub(crate) struct FleetWaitActionRequest {
    pub host_id: String,
    pub wait_id: String,
    pub action: String,
    #[serde(default)]
    pub approved: Option<bool>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub selected_option: Option<String>,
}

pub(crate) async fn resolve_fleet_wait(
    state: &RouterState,
    req: &FleetWaitActionRequest,
) -> Result<String, (StatusCode, Json<Value>)> {
    let clean_id = validate_wait_id(&req.wait_id).map_err(|e| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": e.to_string()})),
        )
    })?;
    let clean_action = req.action.trim().to_ascii_lowercase();
    if !matches!(clean_action.as_str(), "respond" | "wake" | "cancel") {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "action must be respond, wake, or cancel"})),
        ));
    }
    let verb = match clean_action.as_str() {
        "respond" => "Response sent; waking parked run",
        "wake" => "Waking parked run",
        _ => "Cancelled parked run",
    };

    if is_self_target(state, &req.host_id) {
        let res = match clean_action.as_str() {
            "respond" => {
                state
                    .waits
                    .respond_human_wait(
                        &clean_id,
                        DurableHumanResponse {
                            approved: req.approved,
                            text: req.text.clone(),
                            selected_option: req.selected_option.clone(),
                        },
                    )
                    .await
            }
            "wake" => state.waits.wake_wait_early(&clean_id).await,
            _ => {
                state
                    .waits
                    .cancel_wait(&clean_id, "Cancelled by user")
                    .await
            }
        };
        return res.map(|_| format!("{verb}.")).map_err(map_run_error);
    }

    let peer = resolve_target_peer(state, &req.host_id).await?;
    let self_id = effective_self_identity(state).host_id;
    let path = format!(
        "/api/runs/waits/{}/{clean_action}",
        encode_uri_segment(&clean_id)
    );
    let body = if clean_action == "respond" {
        let mut obj = serde_json::Map::new();
        if let Some(approved) = req.approved {
            obj.insert("approved".to_owned(), Value::Bool(approved));
        }
        if let Some(ref text) = req.text
            && !text.trim().is_empty()
        {
            obj.insert("text".to_owned(), Value::String(text.clone()));
        }
        if let Some(ref opt) = req.selected_option
            && !opt.trim().is_empty()
        {
            obj.insert("selected_option".to_owned(), Value::String(opt.clone()));
        }
        Value::Object(obj)
    } else {
        json!({})
    };

    peer_post_json::<Value, Value>(&peer, &path, &body, Some(&self_id), None)
        .await
        .map(|_| format!("{verb} on {}.", peer.name))
        .map_err(|err| {
            (
                StatusCode::BAD_GATEWAY,
                Json(json!({"error": err.to_string()})),
            )
        })
}
