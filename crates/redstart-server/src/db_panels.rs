//! Persistent `SQLite` storage and live push broadcasting for session-scoped Dynamic Agent Panels.

use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow};
use redstart_protocol::dynamic_panel::{
    MAX_PANELS_PER_SESSION, PanelSpec, SessionPanelRecord, format_checklist_toggle_prompt,
    is_valid_panel_id, normalize_panel_spec, toggle_checklist_item_in_spec,
};
use serde_json::json;
use sqlx::{Row, SqlitePool};
use tokio::sync::broadcast;

use crate::prompt_queue_store::{
    EnqueueError, EnqueuePromptInput, MAX_QUEUED_GLOBAL, MAX_QUEUED_PER_SESSION, build_queue_label,
    enqueue_prompt_bounded_in_tx,
};

const MAX_SESSION_ID_BYTES: usize = 256;
const MAX_SPEC_JSON_BYTES: usize = 256 * 1024;

/// Persisted dynamic panel row before optional server-side live binding resolution.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredSessionPanel {
    pub session_id: String,
    pub spec: PanelSpec,
    pub revision: u64,
    pub updated_at: i64,
}

impl StoredSessionPanel {
    /// Converts a stored panel into the wire [`SessionPanelRecord`] with resolved live blocks.
    #[must_use]
    pub fn into_wire_record(
        self,
        live_blocks: Vec<redstart_protocol::dynamic_panel::PanelBlock>,
        live_error: Option<String>,
    ) -> SessionPanelRecord {
        SessionPanelRecord {
            session_id: self.session_id,
            panel_id: self.spec.panel_id,
            title: self.spec.title,
            subtitle: self.spec.subtitle,
            icon: self.spec.icon,
            placement: self.spec.placement,
            sort_order: self.spec.sort_order,
            revision: self.revision,
            updated_at: self.updated_at,
            live_binding: self.spec.live_binding,
            blocks: self.spec.blocks,
            live_blocks,
            live_error,
        }
    }
}

fn now_epoch_secs() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
    )
    .unwrap_or(0)
}

fn normalize_session_id(raw: &str) -> Result<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_SESSION_ID_BYTES || trimmed.contains('\0') {
        return Err(anyhow!("invalid session_id"));
    }
    Ok(trimmed)
}

/// Runs idempotent DDL migration for the `session_panels` table.
///
/// # Errors
/// Returns an error if the SQLite migration fails.
pub async fn migrate_panels_table(pool: &SqlitePool) -> Result<()> {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS session_panels (
            session_id TEXT NOT NULL,
            panel_id TEXT NOT NULL,
            title TEXT NOT NULL,
            spec_json TEXT NOT NULL,
            revision INTEGER NOT NULL DEFAULT 1,
            sort_order INTEGER NOT NULL DEFAULT 0,
            updated_at INTEGER NOT NULL,
            PRIMARY KEY (session_id, panel_id)
        )",
    )
    .execute(pool)
    .await?;

    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_session_panels_order
         ON session_panels(session_id, sort_order ASC, updated_at DESC)",
    )
    .execute(pool)
    .await?;
    Ok(())
}

fn row_to_stored_panel(row: &sqlx::sqlite::SqliteRow) -> Option<StoredSessionPanel> {
    let session_id: String = row.get("session_id");
    let spec_json: String = row.get("spec_json");
    let revision_i64: i64 = row.get("revision");
    let updated_at: i64 = row.get("updated_at");
    let spec: PanelSpec = serde_json::from_str(&spec_json).ok()?;
    Some(StoredSessionPanel {
        session_id,
        spec,
        revision: u64::try_from(revision_i64.max(1)).unwrap_or(1),
        updated_at,
    })
}

/// Lists all persisted dynamic panels for `session_id` ordered by `(sort_order, updated_at DESC)`.
///
/// # Errors
/// Returns an error if `session_id` is invalid or the database query fails.
pub async fn list_session_panels(
    pool: &SqlitePool,
    session_id: &str,
) -> Result<Vec<StoredSessionPanel>> {
    let sid = normalize_session_id(session_id)?;
    let rows = sqlx::query(
        "SELECT session_id, spec_json, revision, updated_at
         FROM session_panels
         WHERE session_id = ?
         ORDER BY sort_order ASC, updated_at DESC, panel_id ASC
         LIMIT ?",
    )
    .bind(sid)
    .bind(i64::try_from(MAX_PANELS_PER_SESSION).unwrap_or(8))
    .fetch_all(pool)
    .await?;

    Ok(rows.iter().filter_map(row_to_stored_panel).collect())
}

/// Fetches a single persisted dynamic panel by `(session_id, panel_id)`.
///
/// # Errors
/// Returns an error if the database query fails.
pub async fn get_session_panel(
    pool: &SqlitePool,
    session_id: &str,
    panel_id: &str,
) -> Result<Option<StoredSessionPanel>> {
    let sid = normalize_session_id(session_id)?;
    let pid = panel_id.trim();
    if !is_valid_panel_id(pid) {
        return Ok(None);
    }
    let row = sqlx::query(
        "SELECT session_id, spec_json, revision, updated_at
         FROM session_panels
         WHERE session_id = ? AND panel_id = ?",
    )
    .bind(sid)
    .bind(pid)
    .fetch_optional(pool)
    .await?;

    Ok(row.as_ref().and_then(row_to_stored_panel))
}

/// Validates, normalizes, and atomically upserts a dynamic panel for `session_id`, enforcing
/// `MAX_PANELS_PER_SESSION` and bumping `revision` monotonically.
///
/// # Errors
/// Returns an error on invalid spec, per-session panel cap exceeded, or SQLite failure.
pub async fn upsert_session_panel(
    pool: &SqlitePool,
    session_id: &str,
    raw_spec: PanelSpec,
) -> Result<StoredSessionPanel> {
    let sid = normalize_session_id(session_id)?;
    let spec = normalize_panel_spec(raw_spec).map_err(|e| anyhow!("{e}"))?;
    let spec_json = serde_json::to_string(&spec).context("serialize panel spec")?;
    if spec_json.len() > MAX_SPEC_JSON_BYTES {
        return Err(anyhow!(
            "panel payload exceeds maximum size ({MAX_SPEC_JSON_BYTES} bytes)"
        ));
    }
    let now = now_epoch_secs();
    let max_panels = i64::try_from(MAX_PANELS_PER_SESSION).unwrap_or(8);

    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let existing_rev: Option<i64> = sqlx::query_scalar(
        "SELECT revision FROM session_panels WHERE session_id = ? AND panel_id = ?",
    )
    .bind(sid)
    .bind(&spec.panel_id)
    .fetch_optional(&mut *tx)
    .await?;

    let next_rev = if let Some(rev) = existing_rev {
        rev.saturating_add(1)
    } else {
        let count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM session_panels WHERE session_id = ?")
                .bind(sid)
                .fetch_one(&mut *tx)
                .await?;
        if count >= max_panels {
            return Err(anyhow!(
                "maximum of {MAX_PANELS_PER_SESSION} panels reached for session `{sid}`; remove an existing panel first"
            ));
        }
        1
    };

    sqlx::query(
        "INSERT INTO session_panels (session_id, panel_id, title, spec_json, revision, sort_order, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(session_id, panel_id) DO UPDATE SET
             title = excluded.title,
             spec_json = excluded.spec_json,
             revision = excluded.revision,
             sort_order = excluded.sort_order,
             updated_at = excluded.updated_at",
    )
    .bind(sid)
    .bind(&spec.panel_id)
    .bind(&spec.title)
    .bind(&spec_json)
    .bind(next_rev)
    .bind(i64::from(spec.sort_order))
    .bind(now)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;

    Ok(StoredSessionPanel {
        session_id: sid.to_owned(),
        spec,
        revision: u64::try_from(next_rev.max(1)).unwrap_or(1),
        updated_at: now,
    })
}

/// Outcome of an atomic checklist toggle and optional prompt-queue callback insertion.
#[derive(Debug)]
pub(crate) struct ChecklistToggleOutcome {
    pub updated: StoredSessionPanel,
    pub dispatched_prompt: Option<String>,
}

/// Failure modes for atomic checklist toggle + optional callback enqueue.
#[derive(Debug)]
pub(crate) enum ChecklistToggleError {
    NotFound,
    Enqueue(EnqueueError),
    Db(anyhow::Error),
}

/// Parameters for atomically toggling a checklist item and optionally enqueueing its callback.
pub(crate) struct AtomicChecklistToggleParams<'a> {
    pub session_id: &'a str,
    pub panel_id: &'a str,
    pub checklist_id: &'a str,
    pub item_id: &'a str,
    pub checked: bool,
    pub callback_agent_id: &'a str,
    pub callback_cwd: &'a str,
}

/// Atomically toggles a checklist item inside a persisted panel and, when `notify_on_toggle` is
/// enabled on the checklist block, enqueues the callback prompt within the **same**
/// `BEGIN IMMEDIATE` SQLite transaction so a full queue never causes a split-brain partial commit.
pub(crate) async fn toggle_session_panel_checklist_atomic(
    pool: &SqlitePool,
    params: &AtomicChecklistToggleParams<'_>,
) -> std::result::Result<ChecklistToggleOutcome, ChecklistToggleError> {
    let sid = normalize_session_id(params.session_id).map_err(ChecklistToggleError::Db)?;
    let pid = params.panel_id.trim();
    if !is_valid_panel_id(pid) {
        return Err(ChecklistToggleError::NotFound);
    }
    let now = now_epoch_secs();
    let mut tx = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(|e| ChecklistToggleError::Db(e.into()))?;
    let row = sqlx::query(
        "SELECT session_id, spec_json, revision, updated_at
         FROM session_panels
         WHERE session_id = ? AND panel_id = ?",
    )
    .bind(sid)
    .bind(pid)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| ChecklistToggleError::Db(e.into()))?;

    let Some(mut stored) = row.as_ref().and_then(row_to_stored_panel) else {
        return Err(ChecklistToggleError::NotFound);
    };
    let Some((item_label, notify_on_toggle)) = toggle_checklist_item_in_spec(
        &mut stored.spec,
        params.checklist_id,
        params.item_id,
        params.checked,
    ) else {
        return Err(ChecklistToggleError::NotFound);
    };

    let next_rev = stored.revision.saturating_add(1);
    let spec_json = serde_json::to_string(&stored.spec)
        .context("serialize updated panel spec")
        .map_err(ChecklistToggleError::Db)?;
    sqlx::query(
        "UPDATE session_panels
         SET spec_json = ?, revision = ?, updated_at = ?
         WHERE session_id = ? AND panel_id = ?",
    )
    .bind(&spec_json)
    .bind(i64::try_from(next_rev).unwrap_or(i64::MAX))
    .bind(now)
    .bind(sid)
    .bind(pid)
    .execute(&mut *tx)
    .await
    .map_err(|e| ChecklistToggleError::Db(e.into()))?;

    let dispatched_prompt = if notify_on_toggle {
        let prompt = format_checklist_toggle_prompt(
            &stored.spec.title,
            pid,
            params.checklist_id,
            params.item_id,
            &item_label,
            params.checked,
        );
        let blocks_json = json!([{ "type": "text", "text": prompt }]).to_string();
        let display_label = build_queue_label("", &prompt, 0);
        enqueue_prompt_bounded_in_tx(
            &mut tx,
            &EnqueuePromptInput {
                session_id: sid,
                agent_id: params.callback_agent_id,
                cwd: params.callback_cwd,
                text: &prompt,
                blocks_json: &blocks_json,
                display_label: &display_label,
                attachment_count: 0,
            },
            MAX_QUEUED_PER_SESSION,
            MAX_QUEUED_GLOBAL,
        )
        .await
        .map_err(ChecklistToggleError::Enqueue)?;
        Some(prompt)
    } else {
        None
    };

    tx.commit()
        .await
        .map_err(|e| ChecklistToggleError::Db(e.into()))?;
    stored.revision = next_rev;
    stored.updated_at = now;
    Ok(ChecklistToggleOutcome {
        updated: stored,
        dispatched_prompt,
    })
}

/// Atomically toggles a checklist item inside a persisted panel, bumping its revision and
/// returning `(updated_panel, item_label, notify_on_toggle)` if the panel/item exists.
///
/// # Errors
/// Returns an error if the transaction or serialization fails.
pub async fn toggle_session_panel_checklist(
    pool: &SqlitePool,
    session_id: &str,
    panel_id: &str,
    checklist_id: &str,
    item_id: &str,
    checked: bool,
) -> Result<Option<(StoredSessionPanel, String, bool)>> {
    let sid = normalize_session_id(session_id)?;
    let pid = panel_id.trim();
    if !is_valid_panel_id(pid) {
        return Ok(None);
    }
    let now = now_epoch_secs();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let row = sqlx::query(
        "SELECT session_id, spec_json, revision, updated_at
         FROM session_panels
         WHERE session_id = ? AND panel_id = ?",
    )
    .bind(sid)
    .bind(pid)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(mut stored) = row.as_ref().and_then(row_to_stored_panel) else {
        return Ok(None);
    };
    let Some((item_label, notify_on_toggle)) =
        toggle_checklist_item_in_spec(&mut stored.spec, checklist_id, item_id, checked)
    else {
        return Ok(None);
    };

    let next_rev = stored.revision.saturating_add(1);
    let spec_json = serde_json::to_string(&stored.spec).context("serialize updated panel spec")?;
    sqlx::query(
        "UPDATE session_panels
         SET spec_json = ?, revision = ?, updated_at = ?
         WHERE session_id = ? AND panel_id = ?",
    )
    .bind(&spec_json)
    .bind(i64::try_from(next_rev).unwrap_or(i64::MAX))
    .bind(now)
    .bind(sid)
    .bind(pid)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    stored.revision = next_rev;
    stored.updated_at = now;
    Ok(Some((stored, item_label, notify_on_toggle)))
}

/// Deletes a single panel for `session_id`, returning `true` if a row was removed.
///
/// # Errors
/// Returns an error if the database query fails.
pub async fn delete_session_panel(
    pool: &SqlitePool,
    session_id: &str,
    panel_id: &str,
) -> Result<bool> {
    let sid = normalize_session_id(session_id)?;
    let pid = panel_id.trim();
    if !is_valid_panel_id(pid) {
        return Ok(false);
    }
    let res = sqlx::query("DELETE FROM session_panels WHERE session_id = ? AND panel_id = ?")
        .bind(sid)
        .bind(pid)
        .execute(pool)
        .await?;
    Ok(res.rows_affected() > 0)
}

/// Removes all dynamic panels attached to `session_id`, returning the deleted count.
///
/// # Errors
/// Returns an error if the database query fails.
pub async fn clear_session_panels(pool: &SqlitePool, session_id: &str) -> Result<u64> {
    let sid = normalize_session_id(session_id)?;
    let res = sqlx::query("DELETE FROM session_panels WHERE session_id = ?")
        .bind(sid)
        .execute(pool)
        .await?;
    Ok(res.rows_affected())
}

/// Broadcasts a live `panels_changed` push notification to all connected Web and Android clients.
pub fn broadcast_panels_changed(
    tx: &broadcast::Sender<String>,
    session_id: &str,
    panel_id: Option<&str>,
    reason: &str,
) {
    let frame = json!({
        "jsonrpc": "2.0",
        "method": "redstart/phone_action",
        "params": {
            "action": "panels_changed",
            "session_id": session_id,
            "panel_id": panel_id,
            "reason": reason
        }
    })
    .to_string();
    let _ = tx.send(frame);
}
