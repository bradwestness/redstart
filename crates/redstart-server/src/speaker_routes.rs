//! Authenticated REST routes for LAN smart speaker discovery, spoken announcements,
//! two-way voice assistant commands (Home Assistant Assist / Siri Shortcuts / Tasker),
//! and optional Alexa Custom Skill webhooks.

use std::time::Duration;

use axum::Router;
use axum::extract::{DefaultBodyLimit, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json};
use axum::routing::{get, post};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::auth::RequestAuth;
use crate::db::ServerDb;
use crate::fleet_routes::require_auth;
use crate::push_store::{
    PushEndpointKind, PushEndpointRecord, list_push_endpoints, record_push_delivery_result,
};
use crate::server::RouterState;
use crate::speaker_cast::{cast_audio_to_url, discover_cast_speakers};
use crate::speaker_tts::{detect_tts_capabilities, synthesize_speech};
use crate::voice_alexa::handle_alexa_request;
use crate::voice_bridge::{VoiceCommandRequest, execute_voice_command};

const SPEAKER_JSON_LIMIT: usize = 64 * 1024;

/// Returns Axum routes for `/api/speakers/*` and `/api/voice/*` (mirrored under `/acp/api/*`).
pub(crate) fn routes() -> Router<RouterState> {
    let speakers = Router::new()
        .route("/discover", get(discover_speakers_handler))
        .route("/announce", post(announce_speakers_handler))
        .layer(DefaultBodyLimit::max(SPEAKER_JSON_LIMIT));

    let voice = Router::new()
        .route("/command", post(voice_command_handler))
        .route("/alexa", post(alexa_webhook_handler))
        .layer(DefaultBodyLimit::max(SPEAKER_JSON_LIMIT));

    Router::new()
        .nest("/api/speakers", speakers.clone())
        .nest("/acp/api/speakers", speakers)
        .nest("/api/voice", voice.clone())
        .nest("/acp/api/voice", voice)
}

#[derive(Debug, Deserialize)]
struct DiscoverQuery {
    #[serde(default)]
    timeout_ms: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct AnnounceRequest {
    text: String,
    #[serde(default)]
    speaker: Option<String>,
}

/// Per-speaker delivery result from a spoken announcement.
#[derive(Debug, Clone, Serialize)]
pub struct SpeakerDeliveryItem {
    pub id: String,
    pub label: String,
    pub ok: bool,
    pub message: String,
}

/// Summary outcome of speaking an announcement across saved Cast speakers.
#[derive(Debug, Clone, Serialize)]
pub struct SpeakerAnnounceOutcome {
    pub ok: bool,
    pub engine: String,
    pub delivered: usize,
    pub failed: usize,
    pub results: Vec<SpeakerDeliveryItem>,
}

fn err_resp(status: StatusCode, msg: impl Into<String>) -> axum::response::Response {
    (status, Json(json!({ "error": msg.into() }))).into_response()
}

/// Synthesizes `text` once and streams it to all matching enabled `cast` speaker endpoints.
pub(crate) async fn announce_to_cast_speakers(
    db: &ServerDb,
    text: &str,
    speaker_filter: Option<&str>,
) -> Result<SpeakerAnnounceOutcome, String> {
    let endpoints = list_push_endpoints(db.pool())
        .await
        .map_err(|e| format!("failed listing push endpoints: {e}"))?;
    let filter = speaker_filter
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);
    let targets: Vec<PushEndpointRecord> = endpoints
        .into_iter()
        .filter(|ep| ep.enabled && ep.kind == PushEndpointKind::Cast)
        .filter(|ep| {
            filter.as_ref().is_none_or(|needle| {
                ep.id.to_ascii_lowercase() == *needle
                    || ep.label.to_ascii_lowercase().contains(needle)
                    || ep.url.to_ascii_lowercase().contains(needle)
            })
        })
        .collect();

    if targets.is_empty() {
        return Err(
            "no matching enabled Google Cast speaker endpoints configured in Preferences -> Alerts"
                .to_owned(),
        );
    }

    let clip = synthesize_speech(text)
        .await
        .map_err(|e| format!("TTS synthesis failed: {e}"))?;
    let engine = clip.engine.to_owned();
    let mut delivered = 0usize;
    let mut failed = 0usize;
    let mut results = Vec::with_capacity(targets.len());

    for ep in targets {
        match cast_audio_to_url(&ep.url, clip.clone()).await {
            Ok(()) => {
                delivered += 1;
                let _ = record_push_delivery_result(db.pool(), &ep.id, "ok", None).await;
                results.push(SpeakerDeliveryItem {
                    id: ep.id,
                    label: ep.label,
                    ok: true,
                    message: format!("Spoken ({engine})"),
                });
            }
            Err(err) => {
                failed += 1;
                let msg = err.to_string();
                let _ = record_push_delivery_result(db.pool(), &ep.id, "error", Some(&msg)).await;
                results.push(SpeakerDeliveryItem {
                    id: ep.id,
                    label: ep.label,
                    ok: false,
                    message: msg,
                });
            }
        }
    }

    Ok(SpeakerAnnounceOutcome {
        ok: delivered > 0,
        engine,
        delivered,
        failed,
        results,
    })
}

async fn discover_speakers_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    Query(query): Query<DiscoverQuery>,
) -> impl IntoResponse {
    if let Err(resp) = require_auth(&auth) {
        return resp.into_response();
    }
    let timeout = Duration::from_millis(query.timeout_ms.unwrap_or(2000).clamp(400, 5000));
    let speakers = discover_cast_speakers(timeout).await;
    let tts = detect_tts_capabilities();
    let saved_cast_count = if let Some(db) = state.db().await {
        list_push_endpoints(db.pool()).await.map_or(0, |eps| {
            eps.into_iter()
                .filter(|e| e.kind == PushEndpointKind::Cast)
                .count()
        })
    } else {
        0
    };
    Json(json!({
        "speakers": speakers,
        "tts": tts,
        "saved_cast_count": saved_cast_count,
    }))
    .into_response()
}

async fn announce_speakers_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    Json(req): Json<AnnounceRequest>,
) -> impl IntoResponse {
    if let Err(resp) = require_auth(&auth) {
        return resp.into_response();
    }
    if req.text.trim().is_empty() {
        return err_resp(StatusCode::BAD_REQUEST, "`text` must not be empty");
    }
    let Some(db) = state.db().await else {
        return err_resp(StatusCode::SERVICE_UNAVAILABLE, "database unavailable");
    };
    match announce_to_cast_speakers(db, &req.text, req.speaker.as_deref()).await {
        Ok(outcome) => Json(outcome).into_response(),
        Err(err) => err_resp(StatusCode::BAD_REQUEST, err),
    }
}

async fn voice_command_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    Json(req): Json<VoiceCommandRequest>,
) -> impl IntoResponse {
    if let Err(resp) = require_auth(&auth) {
        return resp.into_response();
    }
    let reply = execute_voice_command(&state, &req).await;
    if req.announce
        && let Some(db) = state.db().await
    {
        let db_bg = db.clone();
        let spoken = reply.spoken_response.clone();
        let speaker = req.speaker.clone();
        tokio::spawn(async move {
            let _ = announce_to_cast_speakers(&db_bg, &spoken, speaker.as_deref()).await;
        });
    }
    Json(reply).into_response()
}

async fn alexa_webhook_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    Json(payload): Json<Value>,
) -> impl IntoResponse {
    if let Err(resp) = require_auth(&auth) {
        return resp.into_response();
    }
    match handle_alexa_request(&state, &payload).await {
        Ok(resp) => Json(resp).into_response(),
        Err((status, body)) => (status, Json(body)).into_response(),
    }
}
