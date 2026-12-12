//! v2 Mid-Session Handoff (`POST /api/sessions/{id}/handoff`).
//!
//! Hands off an existing session on Host A's local `cwd` to any other local or remote peer
//! agent — preserving uncommitted working-tree edits in place and seeding the target agent
//! with a bounded transcript + `git status` / `git diff --stat` summary from Host A's SQLite DB.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use axum::Router;
use axum::extract::{Path as AxumPath, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json};
use axum::routing::post;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::process::Command;
use tracing::warn;

use crate::auth::{CapabilitySet, RequestAuth};
use crate::db::{PersistedSessionEvent, truncate_utf8_bytes};
use crate::scheduler_rpc::{SessionLoadPolicy, prepare_agent_session, start_agent_prompt};
use crate::server::RouterState;
use crate::session_create::resolve_session_create_cwd;
use crate::workspace_cmd::run_command_stdout_bounded;

const DEFAULT_HANDOFF_MAX_TURNS: usize = 12;
const MAX_HANDOFF_TURNS: usize = 30;
const MAX_HANDOFF_PROMPT_BYTES: usize = 24 * 1024;
const MAX_HANDOFF_ITEM_CHARS: usize = 1600;
const MAX_HANDOFF_NOTE_BYTES: usize = 4 * 1024;
const HANDOFF_SNAPSHOT_EVENT_LIMIT: i64 = 2000;
const MAX_GIT_SUMMARY_BYTES: usize = 4 * 1024;
const GIT_SUMMARY_TIMEOUT: Duration = Duration::from_secs(3);

static HANDOFF_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Deserialize)]
pub struct SessionHandoffRequest {
    pub target_agent_id: String,
    #[serde(default)]
    pub source_agent_id: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub max_turns: Option<usize>,
    #[serde(default = "default_true")]
    pub auto_send: bool,
}

const fn default_true() -> bool {
    true
}

#[derive(Debug, Serialize, Deserialize)]
pub struct SessionHandoffResponse {
    pub session_id: String,
    pub agent_id: String,
    pub agent_label: String,
    pub cwd: String,
    pub title: String,
    pub handoff_parent_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote_host_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote_host_name: Option<String>,
    pub seeded: bool,
    pub seed_prompt: String,
}

pub(crate) fn routes() -> Router<RouterState> {
    Router::new()
        .route("/api/sessions/{id}/handoff", post(session_handoff_handler))
        .route(
            "/acp/api/sessions/{id}/handoff",
            post(session_handoff_handler),
        )
}
#[allow(clippy::too_many_lines)]
async fn session_handoff_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    AxumPath(source_session_id): AxumPath<String>,
    Json(req): Json<SessionHandoffRequest>,
) -> axum::response::Response {
    if let Err(err) = auth.require_json(CapabilitySet::SESSIONS) {
        return err.into_response();
    }
    let source_sid = source_session_id.trim();
    if source_sid.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "missing source session id" })),
        )
            .into_response();
    }
    let target_agent_id = req.target_agent_id.trim();
    if target_agent_id.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "missing required `target_agent_id`" })),
        )
            .into_response();
    }
    if state.app.registry.is_session_live(source_sid)
        || state
            .app
            .registry
            .active_turns()
            .iter()
            .any(|t| t.session_id == source_sid)
    {
        return (
            StatusCode::CONFLICT,
            Json(json!({
                "error": format!("source session `{source_sid}` has an active turn or background tool in progress")
            })),
        )
            .into_response();
    }

    let Some(target_handle) = state.app.registry.get_or_spawn(target_agent_id) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": format!("Unknown ACP agent `{target_agent_id}`") })),
        )
            .into_response();
    };
    let catalog = state.app.registry.list_agents();
    let target_desc = catalog.agents.iter().find(|a| a.id == target_agent_id);
    let target_label = target_desc.map_or_else(|| target_agent_id.to_owned(), |a| a.label.clone());
    let remote_host_id = target_desc.and_then(|a| a.remote_host_id.clone());
    let remote_host_name = target_desc.and_then(|a| a.remote_host_name.clone());
    let remote_agent_id = target_desc.and_then(|a| a.remote_agent_id.clone());

    state.indexer.flush().await;
    let Some(db) = state.db().await else {
        warn!(
            source_sid,
            target_agent_id, "Cannot run session handoff: database unavailable"
        );
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "database unavailable" })),
        )
            .into_response();
    };
    let stored_meta = match db.get_session_meta(source_sid).await {
        Ok(meta) => meta,
        Err(err) => {
            warn!(source_sid, error = %err, "Failed reading source session metadata for handoff");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("failed reading source session metadata: {err}") })),
            )
                .into_response();
        }
    };

    let fallback_cwd = stored_meta
        .as_ref()
        .and_then(|m| m.cwd.clone())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            std::env::current_dir()
                .ok()
                .map(|p| p.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| "/".to_owned());
    let cwd = match resolve_session_create_cwd(req.cwd.as_deref(), &fallback_cwd) {
        Ok(c) => c,
        Err(msg) => {
            return (StatusCode::BAD_REQUEST, Json(json!({ "error": msg }))).into_response();
        }
    };

    let events = match db
        .read_session_snapshot(source_sid, HANDOFF_SNAPSHOT_EVENT_LIMIT)
        .await
    {
        Ok((evs, _)) => evs,
        Err(err) => {
            warn!(source_sid, error = %err, "Failed reading source session transcript for handoff");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(
                    json!({ "error": format!("failed reading source session transcript: {err}") }),
                ),
            )
                .into_response();
        }
    };
    let source_title = stored_meta
        .as_ref()
        .and_then(|m| m.title.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Session");
    let source_agent = req
        .source_agent_id
        .as_deref()
        .or_else(|| stored_meta.as_ref().and_then(|m| m.agent_id.as_deref()))
        .unwrap_or("previous agent");
    let max_turns = req
        .max_turns
        .unwrap_or(DEFAULT_HANDOFF_MAX_TURNS)
        .clamp(1, MAX_HANDOFF_TURNS);

    let git_summary = collect_git_summary(Path::new(&cwd)).await;
    let seed_prompt = build_handoff_seed_prompt(
        source_sid,
        source_agent,
        source_title,
        &cwd,
        &events,
        max_turns,
        &git_summary,
        req.note.as_deref(),
    );

    let seq = HANDOFF_SEQ.fetch_add(1, Ordering::Relaxed);
    let prefix = format!("rs-handoff-{seq}");
    let prepared = match prepare_agent_session(
        &target_handle,
        None,
        &cwd,
        &prefix,
        SessionLoadPolicy::FallbackToNew,
    )
    .await
    {
        Ok(p) => p,
        Err(err) => {
            return (
                StatusCode::BAD_GATEWAY,
                Json(json!({ "error": format!("Failed creating handoff session: {err}") })),
            )
                .into_response();
        }
    };
    let new_session_id = prepared.session_id.clone();
    // Protect the newly created user handoff session from auto-close before `prepared` drops.
    target_handle.note_user_session_created(&new_session_id);
    let new_title = format!("{source_title} -> {target_label}");
    persist_handoff_meta(
        db,
        &new_session_id,
        &new_title,
        &cwd,
        target_agent_id,
        remote_host_id.as_deref(),
        remote_agent_id.as_deref(),
        source_sid,
    )
    .await;
    let seeded = if req.auto_send {
        start_handoff_seed(
            &target_handle,
            prepared,
            &seed_prompt,
            &prefix,
            &new_session_id,
            target_agent_id,
        )
        .await
    } else {
        false
    };
    (
        StatusCode::OK,
        Json(SessionHandoffResponse {
            session_id: new_session_id,
            agent_id: target_agent_id.to_owned(),
            agent_label: target_label,
            cwd,
            title: new_title,
            handoff_parent_id: source_sid.to_owned(),
            remote_host_id,
            remote_host_name,
            seeded,
            seed_prompt,
        }),
    )
        .into_response()
}

#[allow(clippy::too_many_arguments)]
async fn persist_handoff_meta(
    db: &crate::db::ServerDb,
    new_session_id: &str,
    new_title: &str,
    cwd: &str,
    target_agent_id: &str,
    remote_host_id: Option<&str>,
    remote_agent_id: Option<&str>,
    source_sid: &str,
) {
    if let Err(err) = db
        .upsert_meta(new_session_id, None, None, Some(new_title), Some(cwd))
        .await
    {
        warn!(session_id = %new_session_id, error = %err, "Failed saving handoff session metadata");
    }
    if let Err(err) = db
        .record_session_agent(new_session_id, target_agent_id)
        .await
    {
        warn!(session_id = %new_session_id, target_agent_id, error = %err, "Failed recording handoff session agent");
    }
    if let Err(err) = crate::remote_agent_catalog::record_session_remote_binding(
        db.pool(),
        new_session_id,
        remote_host_id,
        remote_agent_id,
        Some(source_sid),
    )
    .await
    {
        warn!(session_id = %new_session_id, source_sid, error = %err, "Failed recording handoff lineage metadata");
    }
}

async fn start_handoff_seed(
    target_handle: &crate::agent::AgentHandle,
    prepared: crate::scheduler_rpc::PreparedAgentSession,
    seed_prompt: &str,
    prefix: &str,
    new_session_id: &str,
    target_agent_id: &str,
) -> bool {
    let prompt_id = format!("{prefix}-seed");
    match start_agent_prompt(target_handle, prepared, seed_prompt, &prompt_id).await {
        Ok(started) => {
            let seed_agent = target_handle.clone();
            let seed_sid = new_session_id.to_owned();
            let seed_target = target_agent_id.to_owned();
            tokio::spawn(async move {
                if let Err(err) = started.await_with_liveness(&seed_agent).await {
                    warn!(
                        session_id = %seed_sid,
                        target_agent_id = %seed_target,
                        error = %err,
                        "Handoff seed prompt failed or exited before completion"
                    );
                }
            });
            true
        }
        Err(err) => {
            warn!(
                session_id = %new_session_id,
                target_agent_id,
                error = %err,
                "Failed starting handoff seed prompt"
            );
            false
        }
    }
}

async fn collect_git_summary(cwd: &Path) -> String {
    let mut status_cmd = Command::new("git");
    status_cmd
        .current_dir(cwd)
        .args(["status", "--short", "--branch"]);
    let status = run_command_stdout_bounded(status_cmd, MAX_GIT_SUMMARY_BYTES, GIT_SUMMARY_TIMEOUT)
        .await
        .ok()
        .map_or_default(|(b, _)| String::from_utf8_lossy(&b).trim().to_owned());

    let mut diff_cmd = Command::new("git");
    diff_cmd.current_dir(cwd).args(["diff", "--stat"]);
    let diff = run_command_stdout_bounded(diff_cmd, MAX_GIT_SUMMARY_BYTES, GIT_SUMMARY_TIMEOUT)
        .await
        .ok()
        .map_or_default(|(b, _)| String::from_utf8_lossy(&b).trim().to_owned());

    let mut out = String::new();
    if !status.is_empty() {
        out.push_str("Git status:\n");
        out.push_str(&status);
        out.push('\n');
    }
    if !diff.is_empty() {
        out.push_str("Uncommitted diffstat:\n");
        out.push_str(&diff);
        out.push('\n');
    }
    out
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_handoff_seed_prompt(
    source_sid: &str,
    source_agent: &str,
    source_title: &str,
    cwd: &str,
    events: &[PersistedSessionEvent],
    max_turns: usize,
    git_summary: &str,
    user_note: Option<&str>,
) -> String {
    use std::fmt::Write as _;

    let mut out = String::new();
    let _ = writeln!(
        out,
        "You are taking over an active coding session handed off from `{source_agent}` (session `{source_sid}`, title: \"{source_title}\") in `{cwd}`."
    );
    let _ = writeln!(
        out,
        "The working tree on disk is preserved in place with all uncommitted edits."
    );
    if !git_summary.trim().is_empty() {
        let _ = writeln!(
            out,
            "\n### Current Workspace State\n```\n{}\n```",
            git_summary.trim()
        );
    }

    let footer = if let Some(note) = user_note.map(str::trim).filter(|s| !s.is_empty()) {
        let bounded_note = truncate_utf8_bytes(note, MAX_HANDOFF_NOTE_BYTES);
        format!("\n### Handoff Instruction\n{bounded_note}\n")
    } else {
        "\n### Handoff Instruction\nReview the prior context and current workspace state, briefly confirm you're up to speed, and continue from where the previous agent left off.\n".to_owned()
    };

    let recent_msgs: Vec<&PersistedSessionEvent> = events
        .iter()
        .filter(|e| matches!(e.kind.as_str(), "user" | "agent") && !e.body.trim().is_empty())
        .collect();
    let keep = max_turns.saturating_mul(2);
    let start = recent_msgs.len().saturating_sub(keep);
    if !recent_msgs[start..].is_empty() {
        const SECTION_HDR: &str = "\n### Prior Conversation Context\n";
        let budget = MAX_HANDOFF_PROMPT_BYTES
            .saturating_sub(out.len())
            .saturating_sub(footer.len())
            .saturating_sub(SECTION_HDR.len());
        let mut selected = Vec::new();
        let mut used = 0usize;
        for ev in recent_msgs[start..].iter().rev() {
            let role = if ev.kind == "user" {
                "User"
            } else {
                "Previous Agent"
            };
            let snippet = truncate_chars(ev.body.trim(), MAX_HANDOFF_ITEM_CHARS);
            let block = format!("\n**{role}:**\n{snippet}\n");
            if used + block.len() > budget {
                break;
            }
            used += block.len();
            selected.push(block);
        }
        if !selected.is_empty() {
            out.push_str(SECTION_HDR);
            for block in selected.into_iter().rev() {
                out.push_str(&block);
            }
        }
    }

    out.push_str(&footer);
    out
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_owned();
    }
    let mut out: String = s.chars().take(max_chars).collect();
    out.push('…');
    out
}

#[cfg(test)]
#[path = "session_handoff_tests.rs"]
mod tests;
