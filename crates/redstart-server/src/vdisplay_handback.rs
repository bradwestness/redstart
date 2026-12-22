//! Automatic agent wake-up callback dispatch when a user clicks **Hand Back** after an
//! agent-requested Virtual Browser takeover (`desktop_request_human_takeover`).

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::json;
use tokio::sync::{OnceCell, broadcast, mpsc};
use tracing::{info, warn};

use crate::db::ServerDb;
use crate::prompt_queue::PromptQueueHandle;
use crate::prompt_queue_routes::broadcast_queue_state;
use crate::prompt_queue_store::{
    EnqueuePromptInput, MAX_QUEUED_GLOBAL, MAX_QUEUED_PER_SESSION, build_queue_label,
    enqueue_prompt_bounded,
};
use crate::registry::AgentRegistry;
use crate::server_state::get_or_init_db;

/// Session target recorded when an agent calls `desktop_request_human_takeover`,
/// so Redstart can notify that exact session once the user hands control back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TakeoverCallbackContext {
    pub session_id: String,
    pub agent_id: Option<String>,
    pub cwd: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct PendingTakeover {
    pub(crate) target: TakeoverCallbackContext,
    pub(crate) reason: Option<String>,
}

/// Emitted when a user hands control back to the agent after an agent-requested takeover.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TakeoverHandbackEvent {
    pub display_id: String,
    pub url: String,
    pub reason: Option<String>,
    pub target: TakeoverCallbackContext,
}

fn is_bidi_or_invisible_format(ch: char) -> bool {
    matches!(
        ch,
        '\u{00AD}'
            | '\u{034F}'
            | '\u{061C}'
            | '\u{200B}'..='\u{200F}'
            | '\u{2028}'..='\u{202E}'
            | '\u{2060}'..='\u{2069}'
            | '\u{FEFF}'
    )
}

fn sanitize_inline_field(raw: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut prev_ws = false;
    let mut count = 0usize;
    for ch in raw.chars() {
        if count >= max_chars {
            break;
        }
        if is_bidi_or_invisible_format(ch) || matches!(ch, '[' | ']' | '"' | '(' | ')') {
            continue;
        }
        if ch.is_control() || ch.is_whitespace() {
            if !prev_ws && !out.is_empty() {
                out.push(' ');
                prev_ws = true;
                count += 1;
            }
        } else {
            out.push(ch);
            prev_ws = false;
            count += 1;
        }
    }
    out.trim().to_owned()
}

fn strip_url_query_and_fragment(raw_url: &str) -> &str {
    let before_frag = raw_url.split('#').next().unwrap_or(raw_url);
    before_frag.split('?').next().unwrap_or(before_frag)
}

/// Formats the automatic follow-up prompt enqueued for the requesting agent when the user
/// clicks Hand Back after an agent-requested takeover.
#[must_use]
pub fn format_handback_prompt(event: &TakeoverHandbackEvent) -> String {
    let id = sanitize_inline_field(&event.display_id, 64);
    let url = sanitize_inline_field(strip_url_query_and_fragment(&event.url), 240);
    let reason = event
        .reason
        .as_deref()
        .map(|r| sanitize_inline_field(r, 120))
        .filter(|r| !r.is_empty());
    let location = if url.is_empty() {
        id
    } else {
        format!("{id} ({url})")
    };
    match reason {
        Some(r) => format!(
            "[Virtual Browser hand-back: {location}: user finished takeover (\"{r}\") and handed control back to the agent.]"
        ),
        None => format!(
            "[Virtual Browser hand-back: {location}: user finished takeover and handed control back to the agent.]"
        ),
    }
}

fn first_non_empty<'a>(candidates: impl IntoIterator<Item = Option<&'a str>>) -> Option<String> {
    candidates
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

async fn resolve_target_routing(
    db: &ServerDb,
    registry: &AgentRegistry,
    target: &TakeoverCallbackContext,
) -> (String, String) {
    let meta = db.get_session_meta(&target.session_id).await.ok().flatten();
    let client_state = db.get_client_state().await.ok();
    let active_matches = client_state
        .as_ref()
        .and_then(|st| st.active_session_id.as_deref())
        .map(str::trim)
        == Some(target.session_id.trim());
    let agent_id = first_non_empty([
        target.agent_id.as_deref(),
        meta.as_ref().and_then(|m| m.agent_id.as_deref()),
        active_matches
            .then(|| {
                client_state
                    .as_ref()
                    .and_then(|st| st.active_agent_id.as_deref())
            })
            .flatten(),
    ])
    .unwrap_or_else(|| registry.default_id().to_owned());
    let cwd = first_non_empty([
        target.cwd.as_deref(),
        meta.as_ref().and_then(|m| m.cwd.as_deref()),
        active_matches
            .then(|| {
                client_state
                    .as_ref()
                    .and_then(|st| st.active_cwd.as_deref())
            })
            .flatten(),
    ])
    .unwrap_or_else(|| {
        registry
            .default_cwd
            .as_deref()
            .map_or_else(|| PathBuf::from("."), PathBuf::from)
            .to_string_lossy()
            .into_owned()
    });
    (agent_id, cwd)
}

/// Enqueues a single hand-back wake-up callback into `SQLite` and wakes `prompt_queue`.
pub(crate) async fn enqueue_handback_event(
    db: &ServerDb,
    registry: &AgentRegistry,
    phone_action_tx: &broadcast::Sender<String>,
    prompt_queue: &PromptQueueHandle,
    ev: &TakeoverHandbackEvent,
) -> bool {
    let (agent_id, cwd) = resolve_target_routing(db, registry, &ev.target).await;
    let prompt = format_handback_prompt(ev);
    let blocks_json = json!([{ "type": "text", "text": prompt }]).to_string();
    let display_label = build_queue_label("", &prompt, 0);
    match enqueue_prompt_bounded(
        db.pool(),
        &EnqueuePromptInput {
            session_id: &ev.target.session_id,
            agent_id: &agent_id,
            cwd: &cwd,
            text: &prompt,
            blocks_json: &blocks_json,
            display_label: &display_label,
            attachment_count: 0,
        },
        MAX_QUEUED_PER_SESSION,
        MAX_QUEUED_GLOBAL,
    )
    .await
    {
        Ok(_) => {
            broadcast_queue_state(phone_action_tx, db, &ev.target.session_id).await;
            prompt_queue.notify_change();
            info!(
                display_id = %ev.display_id,
                session_id = %ev.target.session_id,
                agent_id = %agent_id,
                "Enqueued Virtual Browser hand-back wake-up callback"
            );
            true
        }
        Err(err) => {
            warn!(
                display_id = %ev.display_id,
                session_id = %ev.target.session_id,
                error = ?err,
                "Failed enqueueing Virtual Browser hand-back callback"
            );
            false
        }
    }
}

/// Spawns the background task that enqueues automatic agent wake-up prompts on takeover hand-back.
pub(crate) fn spawn_handback_dispatcher(
    mut rx: mpsc::Receiver<TakeoverHandbackEvent>,
    db_cell: Arc<OnceCell<ServerDb>>,
    registry: AgentRegistry,
    phone_action_tx: broadcast::Sender<String>,
    prompt_queue: PromptQueueHandle,
) {
    tokio::spawn(async move {
        while let Some(ev) = rx.recv().await {
            let Some(db) = get_or_init_db(&db_cell).await else {
                warn!(
                    display_id = %ev.display_id,
                    session_id = %ev.target.session_id,
                    "SQLite unavailable; could not enqueue Virtual Browser hand-back callback"
                );
                continue;
            };
            let _ =
                enqueue_handback_event(db, &registry, &phone_action_tx, &prompt_queue, &ev).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prompt_queue_store::list_queued_prompts;
    use crate::registry::AgentSpec;

    #[test]
    fn format_handback_prompt_uses_user_wording_and_sanitizes_control_chars() {
        let with_reason = format_handback_prompt(&TakeoverHandbackEvent {
            display_id: "vd-7-abcd".to_owned(),
            url: "https://example.com/login\n\r\t?code=secret-oauth#access_token=xyz".to_owned(),
            reason: Some("Complete\t2FA\u{202E}\nlogin]".to_owned()),
            target: TakeoverCallbackContext {
                session_id: "sess-1".to_owned(),
                agent_id: None,
                cwd: None,
            },
        });
        assert!(with_reason.contains("user finished takeover"));
        assert!(!with_reason.to_ascii_lowercase().contains("human"));
        assert!(with_reason.contains("(\"Complete 2FA login\")"));
        assert!(with_reason.contains("(https://example.com/login)"));
        assert!(!with_reason.contains("secret-oauth"));
        assert!(!with_reason.contains("access_token"));
        assert!(!with_reason.contains('\u{202E}'));
        assert!(!with_reason.contains('\n'));
        assert!(!with_reason.contains('\r'));

        let without_reason = format_handback_prompt(&TakeoverHandbackEvent {
            display_id: "vd-8-ef01".to_owned(),
            url: "https://example.com".to_owned(),
            reason: None,
            target: TakeoverCallbackContext {
                session_id: "sess-2".to_owned(),
                agent_id: None,
                cwd: None,
            },
        });
        assert_eq!(
            without_reason,
            "[Virtual Browser hand-back: vd-8-ef01 (https://example.com): user finished takeover and handed control back to the agent.]"
        );
    }

    #[tokio::test]
    async fn enqueue_handback_event_persists_prompt_with_session_meta_routing() {
        let db = ServerDb::open_in_memory().await.expect("in-memory db");
        db.upsert_meta(
            "sess-origin",
            None,
            None,
            Some("Origin Session"),
            Some("/repo/origin"),
        )
        .await
        .expect("upsert meta");
        db.record_session_agent("sess-origin", "claude")
            .await
            .expect("set agent");
        db.update_client_state(Some("agy"), Some("sess-other"), Some("/repo/other"), None)
            .await
            .expect("set client state");

        let registry = AgentRegistry::from_specs(
            vec![AgentSpec {
                id: "dummy".to_owned(),
                label: "Dummy".to_owned(),
                command: "true".to_owned(),
                args: vec![],
                cwd: None,
            }],
            false,
            None,
        );
        let (phone_tx, mut phone_rx) = broadcast::channel(8);
        let wake = Arc::new(tokio::sync::Notify::new());
        let db_cell = Arc::new(OnceCell::new());
        let prompt_queue =
            PromptQueueHandle::spawn_with_wake(registry.clone(), phone_tx.clone(), db_cell, wake);

        let ev = TakeoverHandbackEvent {
            display_id: "vd-9-1234".to_owned(),
            url: "https://app.example.com".to_owned(),
            reason: Some("Sign in".to_owned()),
            target: TakeoverCallbackContext {
                session_id: "sess-origin".to_owned(),
                agent_id: None,
                cwd: None,
            },
        };
        assert!(enqueue_handback_event(&db, &registry, &phone_tx, &prompt_queue, &ev).await);

        let queued = list_queued_prompts(db.pool(), Some("sess-origin"))
            .await
            .expect("list queued");
        assert_eq!(queued.len(), 1);
        assert_eq!(queued[0].agent_id, "claude");
        assert_eq!(queued[0].cwd, "/repo/origin");
        assert!(queued[0].text.contains("user finished takeover"));
        assert!(queued[0].text.contains("Sign in"));
        let broadcast_frame = phone_rx.try_recv().expect("queue broadcast sent");
        assert!(broadcast_frame.contains("sess-origin"));

        // Session with missing meta fields must NOT inherit another active session's agent/cwd.
        let ev_sparse = TakeoverHandbackEvent {
            display_id: "vd-10-5678".to_owned(),
            url: "https://app.example.com".to_owned(),
            reason: None,
            target: TakeoverCallbackContext {
                session_id: "sess-sparse".to_owned(),
                agent_id: None,
                cwd: None,
            },
        };
        assert!(enqueue_handback_event(&db, &registry, &phone_tx, &prompt_queue, &ev_sparse).await);
        let sparse_queued = list_queued_prompts(db.pool(), Some("sess-sparse"))
            .await
            .expect("list sparse queued");
        assert_eq!(sparse_queued.len(), 1);
        assert_eq!(sparse_queued[0].agent_id, "dummy");
        assert_eq!(sparse_queued[0].cwd, ".");
    }
}
