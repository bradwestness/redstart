//! Optional SQLite WAL tool-call journal & idempotency ledger for `mcp_hub_proxy.rs`.
//!
//! Audits external MCP `tools/call` side effects and prevents duplicate mutations on retry by
//! keying on explicit `idempotency_key` (`X-Idempotency-Key`, `_meta.idempotencyKey`, or
//! `arguments.idempotency_key`) or run/step correlation (`X-Redstart-Run-Id` + step + server +
//! tool + SHA-256 of canonicalized arguments). Strictly token-blind: never stores credentials.

use anyhow::Result;
use serde::{Deserialize, Serialize};
use sqlx::{Row, SqlitePool};

use crate::db_attention::now_epoch_millis;
pub use crate::mcp_hub_ledger_key::{
    MAX_LEDGER_KEY_BYTES, ToolCallLedgerKey, canonical_json_sha256, extract_tool_call_ledger_key,
    is_successful_mcp_tool_response, ledger_conflict_jsonrpc_body, rewrite_replayed_jsonrpc_id,
};

pub const MAX_LEDGER_RESPONSE_BYTES: usize = 128 * 1024;
pub const IN_FLIGHT_STALE_MS: i64 = 150_000;
const MAX_LEDGER_LIST_LIMIT: usize = 100;

/// Audit record persisted in `mcp_tool_ledger`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpToolLedgerEntry {
    pub idempotency_key: String,
    pub server_id: String,
    pub tool_name: String,
    pub args_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_index: Option<i64>,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_status: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    pub response_truncated: bool,
    pub replay_count: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Outcome of atomically checking/claiming a ledger entry prior to upstream dispatch.
#[derive(Debug)]
pub enum LedgerClaimOutcome {
    /// Proceed with upstream call; finalize with `finalize_tool_ledger_entry` using `claim_token`.
    Proceed { claim_token: String },
    /// Identical prior call already succeeded; replay the cached response without calling upstream.
    Replay {
        http_status: u16,
        content_type: String,
        body: Vec<u8>,
    },
    /// Same idempotency key is currently in flight (prevent concurrent double-mutation).
    InFlight,
    /// Caller reused an explicit idempotency key with different server/tool/arguments.
    ArgsMismatch,
    /// Prior call already succeeded, but its response exceeded `MAX_LEDGER_RESPONSE_BYTES` and
    /// could not be cached; reject retry to prevent duplicate upstream mutation.
    SucceededResponseTooLarge,
}

/// RAII guard for an active `in_flight` ledger claim. If dropped without completing `finalize`
/// (e.g., client disconnect or task cancellation), spawns a fenced cleanup marking the claim failed.
pub struct InFlightLedgerGuard {
    pool: SqlitePool,
    idempotency_key: String,
    claim_token: String,
    active: bool,
}

impl InFlightLedgerGuard {
    #[must_use]
    pub fn new(pool: SqlitePool, idempotency_key: String, claim_token: String) -> Self {
        Self {
            pool,
            idempotency_key,
            claim_token,
            active: true,
        }
    }

    pub async fn finalize(
        mut self,
        succeeded: bool,
        http_status: Option<u16>,
        content_type: Option<&str>,
        response_body: Option<&[u8]>,
    ) -> Result<bool> {
        let updated = finalize_tool_ledger_entry(
            &self.pool,
            &self.idempotency_key,
            &self.claim_token,
            succeeded,
            http_status,
            content_type,
            response_body,
        )
        .await?;
        self.active = false;
        Ok(updated)
    }
}

impl Drop for InFlightLedgerGuard {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let pool = self.pool.clone();
            let key = self.idempotency_key.clone();
            let token = self.claim_token.clone();
            handle.spawn(async move {
                let _ =
                    finalize_tool_ledger_entry(&pool, &key, &token, false, None, None, None).await;
            });
        }
    }
}

/// Creates the SQLite WAL `mcp_tool_ledger` table and indexes.
pub async fn migrate_mcp_ledger_table(pool: &SqlitePool) -> Result<()> {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS mcp_tool_ledger (
            idempotency_key TEXT PRIMARY KEY,
            server_id TEXT NOT NULL,
            tool_name TEXT NOT NULL,
            args_sha256 TEXT NOT NULL,
            run_id TEXT,
            step_index INTEGER,
            status TEXT NOT NULL,
            claim_token TEXT,
            http_status INTEGER,
            content_type TEXT,
            response_body BLOB,
            response_truncated INTEGER NOT NULL DEFAULT 0,
            replay_count INTEGER NOT NULL DEFAULT 0,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        )",
    )
    .execute(pool)
    .await?;

    let _ = sqlx::query("ALTER TABLE mcp_tool_ledger ADD COLUMN claim_token TEXT")
        .execute(pool)
        .await;

    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_mcp_tool_ledger_server_created
         ON mcp_tool_ledger(server_id, created_at DESC)",
    )
    .execute(pool)
    .await?;

    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_mcp_tool_ledger_run_created
         ON mcp_tool_ledger(run_id, created_at DESC)",
    )
    .execute(pool)
    .await?;

    Ok(())
}

async fn handle_existing_ledger_row(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    row: &sqlx::sqlite::SqliteRow,
    key: &ToolCallLedgerKey,
    now: i64,
) -> Result<LedgerClaimOutcome> {
    if row.try_get::<String, _>("server_id")? != key.server_id
        || row.try_get::<String, _>("tool_name")? != key.tool_name
        || row.try_get::<String, _>("args_sha256")? != key.args_sha256
    {
        return Ok(LedgerClaimOutcome::ArgsMismatch);
    }
    let status: String = row.try_get("status")?;
    let truncated: i64 = row.try_get("response_truncated")?;
    let updated_at: i64 = row.try_get("updated_at")?;
    if status == "succeeded" {
        if truncated != 0 {
            return Ok(LedgerClaimOutcome::SucceededResponseTooLarge);
        }
        let http_status =
            u16::try_from(row.try_get::<Option<i64>, _>("http_status")?.unwrap_or(200))
                .unwrap_or(200);
        let content_type = row
            .try_get::<Option<String>, _>("content_type")?
            .unwrap_or_else(|| "application/json".to_owned());
        let body = row
            .try_get::<Option<Vec<u8>>, _>("response_body")?
            .unwrap_or_default();
        sqlx::query(
            "UPDATE mcp_tool_ledger SET replay_count = replay_count + 1, updated_at = ?
             WHERE idempotency_key = ?",
        )
        .bind(now)
        .bind(&key.idempotency_key)
        .execute(&mut **tx)
        .await?;
        return Ok(LedgerClaimOutcome::Replay {
            http_status,
            content_type,
            body,
        });
    }
    if status == "in_flight" && now.saturating_sub(updated_at) < IN_FLIGHT_STALE_MS {
        return Ok(LedgerClaimOutcome::InFlight);
    }
    let claim_token = crate::host_identity::generate_host_id();
    sqlx::query(
        "UPDATE mcp_tool_ledger
         SET status = 'in_flight', claim_token = ?, updated_at = ?
         WHERE idempotency_key = ?",
    )
    .bind(&claim_token)
    .bind(now)
    .bind(&key.idempotency_key)
    .execute(&mut **tx)
    .await?;
    Ok(LedgerClaimOutcome::Proceed { claim_token })
}

/// Atomically claims a ledger slot or returns a cached replay / conflict outcome.
pub async fn claim_or_replay_tool_call(
    pool: &SqlitePool,
    key: &ToolCallLedgerKey,
) -> Result<LedgerClaimOutcome> {
    let now = now_epoch_millis();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    if key.replay_enabled
        && let Some(row) = sqlx::query(
            "SELECT server_id, tool_name, args_sha256, status, http_status, content_type,
                    response_body, response_truncated, updated_at
             FROM mcp_tool_ledger WHERE idempotency_key = ?",
        )
        .bind(&key.idempotency_key)
        .fetch_optional(&mut *tx)
        .await?
    {
        let outcome = handle_existing_ledger_row(&mut tx, &row, key, now).await?;
        tx.commit().await?;
        return Ok(outcome);
    }
    let claim_token = crate::host_identity::generate_host_id();
    sqlx::query(
        "INSERT INTO mcp_tool_ledger (
            idempotency_key, server_id, tool_name, args_sha256, run_id, step_index,
            status, claim_token, http_status, content_type, response_body, response_truncated,
            replay_count, created_at, updated_at
         ) VALUES (?, ?, ?, ?, ?, ?, 'in_flight', ?, NULL, NULL, NULL, 0, 0, ?, ?)",
    )
    .bind(&key.idempotency_key)
    .bind(&key.server_id)
    .bind(&key.tool_name)
    .bind(&key.args_sha256)
    .bind(&key.run_id)
    .bind(key.step_index)
    .bind(&claim_token)
    .bind(now)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(LedgerClaimOutcome::Proceed { claim_token })
}

/// Finalizes a claimed ledger entry after upstream completion or transport failure, fenced by `claim_token`.
pub async fn finalize_tool_ledger_entry(
    pool: &SqlitePool,
    idempotency_key: &str,
    claim_token: &str,
    succeeded: bool,
    http_status: Option<u16>,
    content_type: Option<&str>,
    response_body: Option<&[u8]>,
) -> Result<bool> {
    let now = now_epoch_millis();
    let status = if succeeded { "succeeded" } else { "failed" };
    let (stored_body, truncated) = match response_body {
        Some(bytes) if bytes.len() <= MAX_LEDGER_RESPONSE_BYTES => (Some(bytes), 0i64),
        Some(_) => (None, 1i64),
        None => (None, 0i64),
    };
    let res = sqlx::query(
        "UPDATE mcp_tool_ledger
         SET status = ?, claim_token = NULL, http_status = ?, content_type = ?, response_body = ?,
             response_truncated = ?, updated_at = ?
         WHERE idempotency_key = ? AND status = 'in_flight' AND claim_token = ?",
    )
    .bind(status)
    .bind(http_status.map(i64::from))
    .bind(content_type)
    .bind(stored_body)
    .bind(truncated)
    .bind(now)
    .bind(idempotency_key)
    .bind(claim_token)
    .execute(pool)
    .await?;
    Ok(res.rows_affected() > 0)
}

/// Lists recent MCP Hub tool ledger audit entries (without exposing cached raw response blobs).
pub async fn list_mcp_tool_ledger(
    pool: &SqlitePool,
    server_id: Option<&str>,
    run_id: Option<&str>,
    limit: usize,
) -> Result<Vec<McpToolLedgerEntry>> {
    let lim = i64::try_from(limit.clamp(1, MAX_LEDGER_LIST_LIMIT)).unwrap_or(50);
    let sid = server_id.map(str::trim).filter(|s| !s.is_empty());
    let rid = run_id.map(str::trim).filter(|s| !s.is_empty());
    let rows = sqlx::query(
        "SELECT idempotency_key, server_id, tool_name, args_sha256, run_id, step_index,
                status, http_status, content_type, response_truncated, replay_count,
                created_at, updated_at
         FROM mcp_tool_ledger
         WHERE (?1 IS NULL OR server_id = ?1) AND (?2 IS NULL OR run_id = ?2)
         ORDER BY created_at DESC LIMIT ?3",
    )
    .bind(sid)
    .bind(rid)
    .bind(lim)
    .fetch_all(pool)
    .await?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let http_status = row
            .try_get::<Option<i64>, _>("http_status")?
            .and_then(|v| u16::try_from(v).ok());
        let truncated: i64 = row.try_get("response_truncated")?;
        out.push(McpToolLedgerEntry {
            idempotency_key: row.try_get("idempotency_key")?,
            server_id: row.try_get("server_id")?,
            tool_name: row.try_get("tool_name")?,
            args_sha256: row.try_get("args_sha256")?,
            run_id: row.try_get("run_id")?,
            step_index: row.try_get("step_index")?,
            status: row.try_get("status")?,
            http_status,
            content_type: row.try_get("content_type")?,
            response_truncated: truncated != 0,
            replay_count: row.try_get("replay_count")?,
            created_at: row.try_get("created_at")?,
            updated_at: row.try_get("updated_at")?,
        });
    }
    Ok(out)
}

/// Prunes old `mcp_tool_ledger` rows past retention `cutoff_ms` (bounded by `max_rows`).
pub async fn prune_mcp_tool_ledger(
    pool: &SqlitePool,
    cutoff_ms: i64,
    max_rows: i64,
) -> Result<u64> {
    let lim = max_rows.clamp(1, 500);
    let res = sqlx::query(
        "DELETE FROM mcp_tool_ledger
         WHERE idempotency_key IN (
             SELECT idempotency_key FROM mcp_tool_ledger
             WHERE updated_at < ?
             ORDER BY updated_at ASC LIMIT ?
         )",
    )
    .bind(cutoff_ms)
    .bind(lim)
    .execute(pool)
    .await?;
    Ok(res.rows_affected())
}
