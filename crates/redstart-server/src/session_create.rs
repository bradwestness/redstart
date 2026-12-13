//! Single-host authenticated session creation (`POST /api/sessions/create`).

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json};
use serde_json::json;
use tracing::warn;

use crate::auth::{CapabilitySet, RequestAuth};
use crate::fleet_sessions_types::{CreateSessionRequest, CreateSessionResponse};
use crate::scheduler_rpc::{SessionLoadPolicy, prepare_agent_session};
use crate::server::RouterState;

static CREATE_SESSION_SEQ: AtomicU64 = AtomicU64::new(1);

pub(crate) fn resolve_session_create_cwd(
    raw: Option<&str>,
    fallback: &str,
) -> Result<String, String> {
    let candidate = raw
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback);
    if candidate.is_empty() || candidate.len() > 4096 || candidate.chars().any(char::is_control) {
        return Err("invalid working directory path".to_owned());
    }
    let home_dir = || {
        std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)
    };
    let expanded = if candidate == "~" {
        home_dir().unwrap_or_else(|| PathBuf::from(fallback))
    } else if let Some(rest) = candidate.strip_prefix("~/") {
        home_dir().map_or_else(|| PathBuf::from(candidate), |h| h.join(rest))
    } else {
        PathBuf::from(candidate)
    };
    if !expanded.is_absolute() {
        return Err("working directory must be an absolute path".to_owned());
    }
    if !expanded.is_dir() {
        return Err(format!(
            "working directory does not exist: {}",
            expanded.display()
        ));
    }
    Ok(expanded.to_string_lossy().into_owned())
}

/// `POST /api/sessions/create` — creates a new ACP session for the requested agent & directory.
pub(crate) async fn create_session_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    Json(req): Json<CreateSessionRequest>,
) -> impl IntoResponse {
    if let Err(err) = auth.require_json(CapabilitySet::SESSIONS) {
        return err.into_response();
    }
    let fallback_cwd = std::env::current_dir()
        .ok()
        .map_or_else(|| "/".to_owned(), |p| p.to_string_lossy().into_owned());
    let cwd = match resolve_session_create_cwd(req.cwd.as_deref(), &fallback_cwd) {
        Ok(c) => c,
        Err(msg) => {
            return (StatusCode::BAD_REQUEST, Json(json!({ "error": msg }))).into_response();
        }
    };

    let catalog = state.app.registry.list_agents();
    let requested = req
        .agent_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let (agent_id, agent_handle) = if let Some(id) = requested {
        let Some(handle) = state.app.registry.get_or_spawn(id) else {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": format!("Unknown ACP agent `{id}`") })),
            )
                .into_response();
        };
        (id.to_owned(), handle)
    } else {
        (catalog.default.clone(), state.app.registry.default_agent())
    };
    let agent_label = catalog
        .agents
        .iter()
        .find(|a| a.id == agent_id)
        .map_or_else(|| agent_id.clone(), |a| a.label.clone());

    let seq = CREATE_SESSION_SEQ.fetch_add(1, Ordering::Relaxed);
    let prefix = format!("rs-launch-{seq}");
    let prepared = match prepare_agent_session(
        &agent_handle,
        None,
        &cwd,
        &prefix,
        SessionLoadPolicy::RequireExisting,
    )
    .await
    {
        Ok(p) => p,
        Err(err) => {
            return (
                StatusCode::BAD_GATEWAY,
                Json(json!({ "error": format!("failed creating session: {err}") })),
            )
                .into_response();
        }
    };
    // Protect the newly created user session from auto-close before `prepared` drops.
    agent_handle.note_user_session_created(&prepared.session_id);

    if let Some(db) = state.db().await {
        if let Err(err) = db
            .upsert_meta(
                &prepared.session_id,
                None,
                None,
                req.title.as_deref(),
                Some(&cwd),
            )
            .await
        {
            warn!(session_id = %prepared.session_id, error = %err, "Failed saving newly created session metadata");
        }
        if let Err(err) = db
            .record_session_agent(&prepared.session_id, &agent_id)
            .await
        {
            warn!(session_id = %prepared.session_id, agent_id = %agent_id, error = %err, "Failed recording agent for newly created session");
        }
    } else {
        warn!(session_id = %prepared.session_id, agent_id = %agent_id, "Database unavailable while persisting newly created session metadata");
    }
    crate::catalog_rev::bump_and_broadcast_session_created(
        state.app.registry.catalog_rev(),
        &state.phone_action_tx,
        &agent_id,
        &prepared.session_id,
        Some(&cwd),
        req.title.as_deref(),
    );
    Json(CreateSessionResponse {
        session_id: prepared.session_id,
        agent_id,
        agent_label,
        cwd,
    })
    .into_response()
}
