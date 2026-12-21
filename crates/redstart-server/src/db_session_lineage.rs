//! SQLite WAL persistence for explicit session lineage (`session_lineage` table) and
//! per-session `turn_telemetry` rollups surfaced in the Visual Session Tree & Live DAG Agent Hub.

use std::collections::HashMap;

use anyhow::Result;
use redstart_protocol::agent_hub::{AgentHubTelemetrySummary, sanitize_hub_text};
use sqlx::{Row, SqlitePool};

use crate::db_attention::now_epoch_millis;

/// Persisted parent-child session lineage record (`session_lineage` table).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionLineageRow {
    pub session_id: String,
    pub parent_session_id: String,
    pub role: String,
}

/// Idempotently creates the `session_lineage` SQLite table and parent index.
pub async fn migrate_session_lineage_table(pool: &SqlitePool) -> Result<()> {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS session_lineage (
            session_id TEXT PRIMARY KEY,
            parent_session_id TEXT NOT NULL,
            role TEXT NOT NULL DEFAULT 'fork',
            created_at INTEGER NOT NULL
        )",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_session_lineage_parent
         ON session_lineage(parent_session_id)",
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Records or updates the parent lineage edge for a forked/branched/subagent session.
pub async fn record_session_lineage(
    pool: &SqlitePool,
    session_id: &str,
    parent_session_id: &str,
    role: &str,
) -> Result<()> {
    let sid = session_id.trim();
    let parent = parent_session_id.trim();
    if sid.is_empty() || parent.is_empty() || sid == parent {
        return Ok(());
    }
    let clean_role = match role.trim().to_ascii_lowercase().as_str() {
        "revision" => "revision",
        "subagent" => "subagent",
        _ => "fork",
    };
    sqlx::query(
        "INSERT INTO session_lineage (session_id, parent_session_id, role, created_at)
         VALUES (?, ?, ?, ?)
         ON CONFLICT(session_id) DO UPDATE SET
             parent_session_id = excluded.parent_session_id,
             role = excluded.role",
    )
    .bind(sid)
    .bind(parent)
    .bind(clean_role)
    .bind(now_epoch_millis())
    .execute(pool)
    .await?;
    Ok(())
}

/// Lists up to `limit` persisted session lineage edges (most recent first).
pub async fn list_session_lineage(pool: &SqlitePool, limit: i64) -> Result<Vec<SessionLineageRow>> {
    let rows = sqlx::query(
        "SELECT session_id, parent_session_id, role
         FROM session_lineage
         ORDER BY created_at DESC
         LIMIT ?",
    )
    .bind(limit.clamp(1, 500))
    .fetch_all(pool)
    .await?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        out.push(SessionLineageRow {
            session_id: row.try_get("session_id")?,
            parent_session_id: row.try_get("parent_session_id")?,
            role: row.try_get("role")?,
        });
    }
    Ok(out)
}

/// Aggregates compact `turn_telemetry` summaries grouped by `session_id`.
pub async fn list_session_telemetry_rollups(
    pool: &SqlitePool,
    limit: i64,
) -> Result<HashMap<String, AgentHubTelemetrySummary>> {
    let rows = sqlx::query(
        "SELECT
            t.session_id,
            COUNT(*) AS turns,
            COALESCE(SUM(COALESCE(t.input_tokens, 0)), 0) AS input_tokens,
            COALESCE(SUM(t.output_tokens), 0) AS output_tokens,
            COALESCE(SUM(t.duration_ms), 0) AS duration_ms,
            COALESCE(SUM(t.tool_count), 0) AS tool_calls,
            AVG(CASE WHEN t.active_tps_x10 > 0 THEN t.active_tps_x10 END) AS avg_tps_x10,
            (SELECT m.model_id FROM turn_telemetry m
             WHERE m.session_id = t.session_id AND m.model_id IS NOT NULL AND m.model_id != ''
             ORDER BY m.id DESC LIMIT 1) AS latest_model_id
         FROM turn_telemetry t
         GROUP BY t.session_id
         ORDER BY MAX(t.completed_at_ms) DESC
         LIMIT ?",
    )
    .bind(limit.clamp(1, 500))
    .fetch_all(pool)
    .await?;

    let mut map = HashMap::with_capacity(rows.len());
    for row in rows {
        let sid: String = row.try_get("session_id")?;
        let turns = u32::try_from(row.try_get::<i64, _>("turns")?.max(0)).unwrap_or(u32::MAX);
        let input_tokens =
            u64::try_from(row.try_get::<i64, _>("input_tokens")?.max(0)).unwrap_or(0);
        let output_tokens =
            u64::try_from(row.try_get::<i64, _>("output_tokens")?.max(0)).unwrap_or(0);
        let duration_ms = u64::try_from(row.try_get::<i64, _>("duration_ms")?.max(0)).unwrap_or(0);
        let tool_calls =
            u32::try_from(row.try_get::<i64, _>("tool_calls")?.max(0)).unwrap_or(u32::MAX);
        let avg_tps_x10: Option<f64> = row.try_get("avg_tps_x10")?;
        let tokens_per_sec = avg_tps_x10
            .filter(|v| v.is_finite() && *v > 0.0)
            .map(|v| v / 10.0);
        let model_id = row
            .try_get::<Option<String>, _>("latest_model_id")?
            .as_deref()
            .and_then(|s| sanitize_hub_text(s, 64));
        map.insert(
            sid,
            AgentHubTelemetrySummary {
                turns,
                model_id,
                input_tokens,
                output_tokens,
                duration_ms,
                tokens_per_sec,
                tool_calls,
            },
        );
    }
    Ok(map)
}
