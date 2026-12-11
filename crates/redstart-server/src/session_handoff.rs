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

use crate::auth::{CapabilitySet, RequestAuth};
use crate::db::PersistedSessionEvent;
use crate::scheduler_rpc::{SessionLoadPolicy, prepare_agent_session, start_agent_prompt};
use crate::server::RouterState;
use crate::session_create::resolve_session_create_cwd;
use crate::workspace_cmd::run_command_stdout_bounded;

const DEFAULT_HANDOFF_MAX_TURNS: usize = 12;
const MAX_HANDOFF_TURNS: usize = 30;
const MAX_HANDOFF_PROMPT_BYTES: usize = 24 * 1024;
const MAX_HANDOFF_ITEM_CHARS: usize = 1600;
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
    let db = state.db().await;
    let stored_meta = if let Some(db) = db.as_ref() {
        db.get_session_meta(source_sid).await.ok().flatten()
    } else {
        None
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

    let events = if let Some(db) = db.as_ref() {
        db.read_session_snapshot(source_sid, 200)
            .await
            .map(|(evs, _)| evs)
            .unwrap_or_default()
    } else {
        Vec::new()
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

    let new_title = format!("{source_title} -> {target_label}");
    if let Some(db) = db.as_ref() {
        let _ = db
            .upsert_meta(&new_session_id, None, None, Some(&new_title), Some(&cwd))
            .await;
        let _ = db
            .record_session_agent(&new_session_id, target_agent_id)
            .await;
        let _ = crate::remote_agent_catalog::record_session_remote_binding(
            db.pool(),
            &new_session_id,
            remote_host_id.as_deref(),
            remote_agent_id.as_deref(),
            Some(source_sid),
        )
        .await;
    }

    let mut seeded = false;
    if req.auto_send {
        let prompt_id = format!("{prefix}-seed");
        if let Ok(started) =
            start_agent_prompt(&target_handle, prepared, &seed_prompt, &prompt_id).await
        {
            seeded = true;
            // Keep `StartedAgentPrompt` alive until the seed turn finishes so `PendingPromptGuard`
            // disarms cleanly instead of emitting an immediate `session/cancel`.
            tokio::spawn(async move {
                let _ = started.collect(Duration::from_secs(300), 256).await;
            });
        }
    }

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

async fn collect_git_summary(cwd: &Path) -> String {
    let mut status_cmd = Command::new("git");
    status_cmd
        .current_dir(cwd)
        .args(["status", "--short", "--branch"]);
    let status = run_command_stdout_bounded(status_cmd, MAX_GIT_SUMMARY_BYTES, GIT_SUMMARY_TIMEOUT)
        .await
        .ok()
        .map(|(b, _)| String::from_utf8_lossy(&b).trim().to_owned())
        .unwrap_or_default();

    let mut diff_cmd = Command::new("git");
    diff_cmd.current_dir(cwd).args(["diff", "--stat"]);
    let diff = run_command_stdout_bounded(diff_cmd, MAX_GIT_SUMMARY_BYTES, GIT_SUMMARY_TIMEOUT)
        .await
        .ok()
        .map(|(b, _)| String::from_utf8_lossy(&b).trim().to_owned())
        .unwrap_or_default();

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

    let recent_msgs: Vec<&PersistedSessionEvent> = events
        .iter()
        .filter(|e| matches!(e.kind.as_str(), "user" | "agent") && !e.body.trim().is_empty())
        .collect();
    let keep = max_turns.saturating_mul(2);
    let start = recent_msgs.len().saturating_sub(keep);
    if !recent_msgs[start..].is_empty() {
        out.push_str("\n### Prior Conversation Context\n");
        for ev in &recent_msgs[start..] {
            let role = if ev.kind == "user" {
                "User"
            } else {
                "Previous Agent"
            };
            let snippet = truncate_chars(ev.body.trim(), MAX_HANDOFF_ITEM_CHARS);
            let block = format!("\n**{role}:**\n{snippet}\n");
            if out.len() + block.len() > MAX_HANDOFF_PROMPT_BYTES {
                break;
            }
            out.push_str(&block);
        }
    }

    if let Some(note) = user_note.map(str::trim).filter(|s| !s.is_empty()) {
        let _ = writeln!(out, "\n### Handoff Instruction\n{note}");
    } else {
        out.push_str(
            "\n### Handoff Instruction\nReview the prior context and current workspace state, briefly confirm you're up to speed, and continue from where the previous agent left off.\n",
        );
    }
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
