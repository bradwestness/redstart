use std::collections::HashMap;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};

use crate::attention::{
    AttentionResolveError, ResolveElicitationInput, ResolvePermissionInput,
    collect_attention_inbox, resolve_attention_elicitation, resolve_attention_permission,
};
use crate::db::truncate_utf8_bytes;
use crate::db_attention::now_epoch_millis;
use crate::indexer_state::broadcast_attention_changed;
use crate::run_recovery::RunActionError;
use crate::server::{RouterState, is_authorized};
use crate::web_attention_partial::render_attention_partial;
use crate::web_auth::apply_security_headers;

const MAX_ATTENTION_FORM_BODY_BYTES: usize = 16 * 1024;
const MAX_ACTIVE_SESSION_BYTES: usize = 256;

/// Builds the Axum sub-router for HTMX Maud Needs Attention Inbox partials.
pub(crate) fn routes() -> Router<RouterState> {
    Router::new()
        .route("/partials/attention", get(partial_attention_handler))
        .route("/acp/partials/attention", get(partial_attention_handler))
        .route(
            "/partials/attention/permission",
            post(partial_attention_permission_handler),
        )
        .route(
            "/acp/partials/attention/permission",
            post(partial_attention_permission_handler),
        )
        .route(
            "/partials/attention/elicitation",
            post(partial_attention_elicitation_handler),
        )
        .route(
            "/acp/partials/attention/elicitation",
            post(partial_attention_elicitation_handler),
        )
        .route(
            "/partials/attention/mark-all-read",
            post(partial_attention_mark_all_read_handler),
        )
        .route(
            "/acp/partials/attention/mark-all-read",
            post(partial_attention_mark_all_read_handler),
        )
        .route(
            "/partials/attention/{session_id}/read",
            post(partial_attention_read_handler),
        )
        .route(
            "/acp/partials/attention/{session_id}/read",
            post(partial_attention_read_handler),
        )
        .route(
            "/partials/attention/run/{run_id}/{action}",
            post(partial_attention_run_action_handler),
        )
        .route(
            "/acp/partials/attention/run/{run_id}/{action}",
            post(partial_attention_run_action_handler),
        )
        .route(
            "/partials/attention/wait/{wait_id}/{action}",
            post(partial_attention_wait_action_handler),
        )
        .route(
            "/acp/partials/attention/wait/{wait_id}/{action}",
            post(partial_attention_wait_action_handler),
        )
        .layer(DefaultBodyLimit::max(MAX_ATTENTION_FORM_BODY_BYTES))
}

fn prefix_from_uri(uri: &Uri) -> &'static str {
    if uri.path().starts_with("/acp/") {
        "/acp"
    } else {
        ""
    }
}

fn clamp_active_session(raw: &str) -> &str {
    truncate_utf8_bytes(raw.trim(), MAX_ACTIVE_SESSION_BYTES)
}

fn secured(mut resp: Response) -> Response {
    apply_security_headers(resp.headers_mut());
    resp
}

fn parse_form_fields(body: &[u8]) -> Result<HashMap<String, String>, ()> {
    let raw = std::str::from_utf8(body).map_err(|_| ())?;
    let mut map = HashMap::new();
    for pair in raw.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k_raw, v_raw) = pair.split_once('=').unwrap_or((pair, ""));
        let key = percent_decode_form(k_raw)?;
        let val = percent_decode_form(v_raw)?;
        map.insert(key, val);
    }
    Ok(map)
}

fn percent_decode_form(input: &str) -> Result<String, ()> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hi = hex_nibble(bytes[i + 1]).ok_or(())?;
                let lo = hex_nibble(bytes[i + 2]).ok_or(())?;
                out.push((hi << 4) | lo);
                i += 3;
            }
            b'%' => return Err(()),
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).map_err(|_| ())
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

async fn partial_attention_handler(
    State(state): State<RouterState>,
    uri: Uri,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return secured(StatusCode::UNAUTHORIZED.into_response());
    }
    let inbox = collect_attention_inbox(&state).await;
    let active_sid = clamp_active_session(query.get("active_session").map_or("", String::as_str));
    secured(
        render_attention_partial(&inbox, prefix_from_uri(&uri), active_sid, None).into_response(),
    )
}

async fn partial_attention_permission_handler(
    State(state): State<RouterState>,
    uri: Uri,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return secured(StatusCode::UNAUTHORIZED.into_response());
    }
    let Ok(form) = parse_form_fields(&body) else {
        return secured((StatusCode::BAD_REQUEST, "invalid form body").into_response());
    };
    let cancelled = form
        .get("cancelled")
        .is_some_and(|v| v == "true" || v == "1");
    let option_id = form
        .get("option_id")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let input = ResolvePermissionInput {
        agent_id: form.get("agent_id").cloned().unwrap_or_default(),
        session_id: form.get("session_id").cloned().unwrap_or_default(),
        request_id_json: form.get("request_id_json").cloned().unwrap_or_default(),
        option_id,
        cancelled,
    };
    let feedback = match resolve_attention_permission(&state, &input).await {
        Ok(()) => None,
        Err(AttentionResolveError::AlreadyResolved) => Some("Already resolved on another device."),
        Err(_) => Some("Could not send permission response."),
    };
    let inbox = collect_attention_inbox(&state).await;
    let active_sid = clamp_active_session(form.get("active_session").map_or("", String::as_str));
    secured(
        render_attention_partial(&inbox, prefix_from_uri(&uri), active_sid, feedback)
            .into_response(),
    )
}

async fn partial_attention_elicitation_handler(
    State(state): State<RouterState>,
    uri: Uri,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return secured(StatusCode::UNAUTHORIZED.into_response());
    }
    let Ok(form) = parse_form_fields(&body) else {
        return secured((StatusCode::BAD_REQUEST, "invalid form body").into_response());
    };
    let input = ResolveElicitationInput {
        agent_id: form.get("agent_id").cloned().unwrap_or_default(),
        session_id: form.get("session_id").cloned().unwrap_or_default(),
        request_id_json: form.get("request_id_json").cloned().unwrap_or_default(),
        action: form.get("action").cloned().unwrap_or_default(),
        content: None,
    };
    let feedback = match resolve_attention_elicitation(&state, &input).await {
        Ok(()) => None,
        Err(AttentionResolveError::AlreadyResolved) => Some("Already resolved on another device."),
        Err(_) => Some("Could not send response."),
    };
    let inbox = collect_attention_inbox(&state).await;
    let active_sid = clamp_active_session(form.get("active_session").map_or("", String::as_str));
    secured(
        render_attention_partial(&inbox, prefix_from_uri(&uri), active_sid, feedback)
            .into_response(),
    )
}

async fn partial_attention_read_handler(
    State(state): State<RouterState>,
    AxumPath(session_id): AxumPath<String>,
    uri: Uri,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return secured(StatusCode::UNAUTHORIZED.into_response());
    }
    let form = parse_form_fields(&body).unwrap_or_default();
    if let Some(db) = state.db().await
        && db
            .mark_session_read(session_id.trim(), now_epoch_millis())
            .await
            .unwrap_or(false)
    {
        broadcast_attention_changed(&state.phone_action_tx, None, Some(session_id.trim()));
    }
    let inbox = collect_attention_inbox(&state).await;
    let active_sid = clamp_active_session(form.get("active_session").map_or("", String::as_str));
    secured(
        render_attention_partial(&inbox, prefix_from_uri(&uri), active_sid, None).into_response(),
    )
}

async fn partial_attention_mark_all_read_handler(
    State(state): State<RouterState>,
    uri: Uri,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return secured(StatusCode::UNAUTHORIZED.into_response());
    }
    let form = parse_form_fields(&body).unwrap_or_default();
    if let Some(db) = state.db().await
        && db
            .mark_all_sessions_read(now_epoch_millis())
            .await
            .unwrap_or(0)
            > 0
    {
        broadcast_attention_changed(&state.phone_action_tx, None, None);
    }
    let inbox = collect_attention_inbox(&state).await;
    let active_sid = clamp_active_session(form.get("active_session").map_or("", String::as_str));
    secured(
        render_attention_partial(&inbox, prefix_from_uri(&uri), active_sid, None).into_response(),
    )
}

async fn partial_attention_run_action_handler(
    State(state): State<RouterState>,
    AxumPath((run_id, action)): AxumPath<(String, String)>,
    uri: Uri,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return secured(StatusCode::UNAUTHORIZED.into_response());
    }
    let form = parse_form_fields(&body).unwrap_or_default();
    let feedback: Option<String> = match action.as_str() {
        "resume" => match state.runs.resume_run(&run_id).await {
            Ok(_) => Some("Resuming interrupted run…".to_owned()),
            Err(err) => Some(run_action_feedback(&err)),
        },
        "rewind-retry" => match state.runs.rewind_and_retry_run(&run_id).await {
            Ok(_) => Some("Rewound to checkpoint and retrying…".to_owned()),
            Err(err) => Some(run_action_feedback(&err)),
        },
        "cancel" => match state.runs.cancel_run(&run_id).await {
            Ok(_) => Some("Interrupted run cancelled.".to_owned()),
            Err(err) => Some(run_action_feedback(&err)),
        },
        _ => return secured((StatusCode::BAD_REQUEST, "unknown run action").into_response()),
    };
    let inbox = collect_attention_inbox(&state).await;
    let active_sid = clamp_active_session(form.get("active_session").map_or("", String::as_str));
    secured(
        render_attention_partial(
            &inbox,
            prefix_from_uri(&uri),
            active_sid,
            feedback.as_deref(),
        )
        .into_response(),
    )
}

fn run_action_feedback(err: &RunActionError) -> String {
    match err {
        RunActionError::NotFound(_) | RunActionError::Conflict(_) => {
            "Run was already resumed or dismissed.".to_owned()
        }
        RunActionError::BadRequest(msg)
        | RunActionError::Unavailable(msg)
        | RunActionError::Internal(msg) => {
            format!("Could not update run: {msg}")
        }
    }
}

async fn partial_attention_wait_action_handler(
    State(state): State<RouterState>,
    AxumPath((wait_id, action)): AxumPath<(String, String)>,
    uri: Uri,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return secured(StatusCode::UNAUTHORIZED.into_response());
    }
    let form = parse_form_fields(&body).unwrap_or_default();
    let feedback: Option<String> = match action.as_str() {
        "respond" => {
            let approved = form.get("approved").and_then(|v| match v.as_str() {
                "true" | "1" => Some(true),
                "false" | "0" => Some(false),
                _ => None,
            });
            let resp = crate::run_waits_types::DurableHumanResponse {
                approved,
                text: form.get("text").cloned(),
                selected_option: form.get("selected_option").cloned(),
            };
            match state.waits.respond_human_wait(&wait_id, resp).await {
                Ok(_) => Some("Response sent — waking parked run…".to_owned()),
                Err(err) => Some(run_action_feedback(&err)),
            }
        }
        "wake" => match state.waits.wake_wait_early(&wait_id).await {
            Ok(_) => Some("Waking parked run…".to_owned()),
            Err(err) => Some(run_action_feedback(&err)),
        },
        "cancel" => match state.waits.cancel_wait(&wait_id, "Cancelled by user").await {
            Ok(_) => Some("Parked run cancelled.".to_owned()),
            Err(err) => Some(run_action_feedback(&err)),
        },
        _ => return secured((StatusCode::BAD_REQUEST, "unknown wait action").into_response()),
    };
    let inbox = collect_attention_inbox(&state).await;
    let active_sid = clamp_active_session(form.get("active_session").map_or("", String::as_str));
    secured(
        render_attention_partial(
            &inbox,
            prefix_from_uri(&uri),
            active_sid,
            feedback.as_deref(),
        )
        .into_response(),
    )
}
