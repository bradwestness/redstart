//! SQLite WAL persistence for per-turn generation telemetry (`turn_telemetry` table).

use anyhow::Result;
use redstart_protocol::{ContextUsage, parse_context_usage};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{Row, SqlitePool};

pub const MAX_TELEMETRY_TURNS_LIST: usize = 200;
const MAX_SPARKLINE_JSON_BYTES: usize = 512;

/// Compact usage & model metadata extracted from a `session/prompt` response before queue compaction.
#[derive(Debug, Clone)]
pub struct TurnFinishMeta {
    pub usage: Option<ContextUsage>,
    pub model_id: Option<String>,
}

impl TurnFinishMeta {
    #[must_use]
    pub fn from_rpc_frame(val: &Value) -> Option<Self> {
        let usage = parse_context_usage(val);
        let model_id = extract_model_id(val);
        if usage.is_none() && model_id.is_none() {
            None
        } else {
            Some(Self { usage, model_id })
        }
    }
}

pub(crate) fn extract_model_id(val: &Value) -> Option<String> {
    let candidates = [
        val.get("result").and_then(|r| r.get("model")),
        val.get("result").and_then(|r| r.get("modelId")),
        val.get("result")
            .and_then(|r| r.get("_meta"))
            .and_then(|m| m.get("model").or_else(|| m.get("modelId"))),
        val.get("params")
            .and_then(|p| p.get("update"))
            .and_then(|u| u.get("_meta"))
            .and_then(|m| m.get("model").or_else(|| m.get("modelId"))),
    ];
    for c in candidates.into_iter().flatten() {
        if let Some(raw) = c.as_str() {
            let clean = crate::run_types::sanitize_run_summary(raw, 96);
            if !clean.is_empty() {
                return Some(clean);
            }
        }
    }
    None
}

/// Persisted & broadcast per-turn performance and token telemetry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TurnTelemetryRecord {
    pub id: i64,
    pub session_id: String,
    pub turn_index: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<String>,
    pub started_at_ms: i64,
    pub completed_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttft_ms: Option<i64>,
    pub duration_ms: i64,
    pub thinking_ms: i64,
    pub streaming_ms: i64,
    pub tool_ms: i64,
    pub tool_count: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<i64>,
    pub output_tokens: i64,
    pub thought_tokens: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_read_tokens: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_write_tokens: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_amount: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_currency: Option<String>,
    pub is_estimated: bool,
    /// Tenths of tokens/sec during active generation (thinking + decode, excluding tool waits).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_tps_x10: Option<i64>,
    /// Tenths of tokens/sec across total wall-clock turn duration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub e2e_tps_x10: Option<i64>,
    /// Downsampled throughput sparkline (up to 24 buckets, tenths of tok/s).
    #[serde(default)]
    pub sparkline_tps_x10: Vec<i64>,
}

/// Creates the `turn_telemetry` SQLite table and index.
pub async fn migrate_turn_telemetry_table(pool: &SqlitePool) -> Result<()> {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS turn_telemetry (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            session_id TEXT NOT NULL,
            turn_index INTEGER NOT NULL,
            agent_id TEXT,
            model_id TEXT,
            stop_reason TEXT,
            started_at_ms INTEGER NOT NULL,
            completed_at_ms INTEGER NOT NULL,
            ttft_ms INTEGER,
            duration_ms INTEGER NOT NULL,
            thinking_ms INTEGER NOT NULL DEFAULT 0,
            streaming_ms INTEGER NOT NULL DEFAULT 0,
            tool_ms INTEGER NOT NULL DEFAULT 0,
            tool_count INTEGER NOT NULL DEFAULT 0,
            input_tokens INTEGER,
            output_tokens INTEGER NOT NULL,
            thought_tokens INTEGER NOT NULL DEFAULT 0,
            cached_read_tokens INTEGER,
            cached_write_tokens INTEGER,
            cost_amount REAL,
            cost_currency TEXT,
            is_estimated INTEGER NOT NULL DEFAULT 1,
            active_tps_x10 INTEGER,
            e2e_tps_x10 INTEGER,
            sparkline_json TEXT NOT NULL DEFAULT '[]'
        )",
    )
    .execute(pool)
    .await?;

    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_turn_telemetry_sid_id
         ON turn_telemetry(session_id, id)",
    )
    .execute(pool)
    .await?;

    Ok(())
}

/// Inserts a completed turn's telemetry row atomically with a monotonic per-session `turn_index`.
pub async fn insert_turn_telemetry(
    pool: &SqlitePool,
    mut rec: TurnTelemetryRecord,
) -> Result<TurnTelemetryRecord> {
    let raw_spark =
        serde_json::to_string(&rec.sparkline_tps_x10).unwrap_or_else(|_| "[]".to_owned());
    let sparkline_json = if raw_spark.len() <= MAX_SPARKLINE_JSON_BYTES {
        raw_spark
    } else {
        "[]".to_owned()
    };

    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let next_index: i64 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(turn_index), 0) + 1 FROM turn_telemetry WHERE session_id = ?",
    )
    .bind(&rec.session_id)
    .fetch_one(&mut *tx)
    .await?;

    let res = sqlx::query(
        "INSERT INTO turn_telemetry (
            session_id, turn_index, agent_id, model_id, stop_reason,
            started_at_ms, completed_at_ms, ttft_ms, duration_ms,
            thinking_ms, streaming_ms, tool_ms, tool_count,
            input_tokens, output_tokens, thought_tokens,
            cached_read_tokens, cached_write_tokens, cost_amount, cost_currency,
            is_estimated, active_tps_x10, e2e_tps_x10, sparkline_json
         ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&rec.session_id)
    .bind(next_index)
    .bind(&rec.agent_id)
    .bind(&rec.model_id)
    .bind(&rec.stop_reason)
    .bind(rec.started_at_ms)
    .bind(rec.completed_at_ms)
    .bind(rec.ttft_ms)
    .bind(rec.duration_ms)
    .bind(rec.thinking_ms)
    .bind(rec.streaming_ms)
    .bind(rec.tool_ms)
    .bind(rec.tool_count)
    .bind(rec.input_tokens)
    .bind(rec.output_tokens)
    .bind(rec.thought_tokens)
    .bind(rec.cached_read_tokens)
    .bind(rec.cached_write_tokens)
    .bind(rec.cost_amount)
    .bind(&rec.cost_currency)
    .bind(i64::from(rec.is_estimated))
    .bind(rec.active_tps_x10)
    .bind(rec.e2e_tps_x10)
    .bind(&sparkline_json)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    rec.id = res.last_insert_rowid();
    rec.turn_index = next_index;
    Ok(rec)
}

/// Lists persisted turn telemetry records for `session_id` in chronological order (latest `limit`).
pub async fn list_session_turn_telemetry(
    pool: &SqlitePool,
    session_id: &str,
    limit: usize,
) -> Result<Vec<TurnTelemetryRecord>> {
    let lim = i64::try_from(limit.clamp(1, MAX_TELEMETRY_TURNS_LIST)).unwrap_or(100);
    let rows = sqlx::query(
        "SELECT id, session_id, turn_index, agent_id, model_id, stop_reason,
                started_at_ms, completed_at_ms, ttft_ms, duration_ms,
                thinking_ms, streaming_ms, tool_ms, tool_count,
                input_tokens, output_tokens, thought_tokens,
                cached_read_tokens, cached_write_tokens, cost_amount, cost_currency,
                is_estimated, active_tps_x10, e2e_tps_x10, sparkline_json
         FROM (
             SELECT * FROM turn_telemetry
             WHERE session_id = ?
             ORDER BY id DESC
             LIMIT ?
         )
         ORDER BY id ASC",
    )
    .bind(session_id)
    .bind(lim)
    .fetch_all(pool)
    .await?;

    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let spark_raw: String = row.try_get("sparkline_json")?;
        let sparkline_tps_x10: Vec<i64> = serde_json::from_str(&spark_raw).unwrap_or_default();
        let is_est: i64 = row.try_get("is_estimated")?;
        out.push(TurnTelemetryRecord {
            id: row.try_get("id")?,
            session_id: row.try_get("session_id")?,
            turn_index: row.try_get("turn_index")?,
            agent_id: row.try_get("agent_id")?,
            model_id: row.try_get("model_id")?,
            stop_reason: row.try_get("stop_reason")?,
            started_at_ms: row.try_get("started_at_ms")?,
            completed_at_ms: row.try_get("completed_at_ms")?,
            ttft_ms: row.try_get("ttft_ms")?,
            duration_ms: row.try_get("duration_ms")?,
            thinking_ms: row.try_get("thinking_ms")?,
            streaming_ms: row.try_get("streaming_ms")?,
            tool_ms: row.try_get("tool_ms")?,
            tool_count: row.try_get("tool_count")?,
            input_tokens: row.try_get("input_tokens")?,
            output_tokens: row.try_get("output_tokens")?,
            thought_tokens: row.try_get("thought_tokens")?,
            cached_read_tokens: row.try_get("cached_read_tokens")?,
            cached_write_tokens: row.try_get("cached_write_tokens")?,
            cost_amount: row.try_get("cost_amount")?,
            cost_currency: row.try_get("cost_currency")?,
            is_estimated: is_est != 0,
            active_tps_x10: row.try_get("active_tps_x10")?,
            e2e_tps_x10: row.try_get("e2e_tps_x10")?,
            sparkline_tps_x10,
        });
    }
    Ok(out)
}

/// Cascade-deletes turn telemetry rows when a session is pruned during SQLite maintenance.
pub(crate) async fn delete_turn_telemetry_for_session(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    session_id: &str,
) -> Result<()> {
    sqlx::query("DELETE FROM turn_telemetry WHERE session_id = ?")
        .bind(session_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}
