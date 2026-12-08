use anyhow::Result;
use serde::{Deserialize, Serialize};
use sqlx::{Row, SqlitePool};

use crate::workspace::HostStatsResponse;

pub const MAX_WATCHES: i64 = 32;
pub const DEFAULT_COOLDOWN_SECS: i64 = 300;
pub const MIN_COOLDOWN_SECS: i64 = 30;
pub const MAX_COOLDOWN_SECS: i64 = 86_400;

pub const VALID_METRICS: &[&str] = &[
    "cpu_pct",
    "mem_pct",
    "disk_pct",
    "gpu_temp_c",
    "gpu_vram_pct",
    "load_1m",
];
pub const VALID_COMPARATORS: &[&str] = &[">", ">=", "<", "<="];

/// A persisted metric threshold watcher row.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThresholdWatch {
    pub id: String,
    pub name: String,
    pub metric: String,
    pub comparator: String,
    pub threshold: f64,
    pub cooldown_secs: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action_prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    pub notify_phone: bool,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_triggered_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_value: Option<f64>,
    pub created_at: i64,
}

/// Creates the `threshold_watches` SQLite table.
pub async fn migrate_threshold_watches_table(pool: &SqlitePool) -> Result<()> {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS threshold_watches (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            metric TEXT NOT NULL,
            comparator TEXT NOT NULL,
            threshold REAL NOT NULL,
            cooldown_secs INTEGER NOT NULL DEFAULT 300,
            action_prompt TEXT,
            agent_id TEXT,
            cwd TEXT,
            notify_phone INTEGER NOT NULL DEFAULT 1,
            enabled INTEGER NOT NULL DEFAULT 1,
            last_triggered_at INTEGER,
            last_value REAL,
            created_at INTEGER NOT NULL
        )",
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Evaluates `value <comparator> threshold`.
#[must_use]
pub fn matches_threshold(value: f64, comparator: &str, threshold: f64) -> bool {
    if !value.is_finite() || !threshold.is_finite() {
        return false;
    }
    match comparator {
        ">" => value > threshold,
        ">=" => value >= threshold,
        "<" => value < threshold,
        "<=" => value <= threshold,
        _ => false,
    }
}

/// Extracts a named metric value from a live `HostStatsResponse`.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn extract_metric_value(stats: &HostStatsResponse, metric: &str) -> Option<f64> {
    match metric {
        "cpu_pct" => stats.cpu_usage_pct,
        "load_1m" => stats.load_avg.map(|l| l[0]),
        "mem_pct" => match (stats.mem_used_mb, stats.mem_total_mb) {
            (Some(used), Some(total)) if total > 0 => Some((used as f64 / total as f64) * 100.0),
            _ => None,
        },
        "disk_pct" => match (stats.disk_used_gb, stats.disk_total_gb) {
            (Some(used), Some(total)) if total > 0.0 => Some((used / total) * 100.0),
            _ => None,
        },
        "gpu_temp_c" => stats
            .gpus
            .iter()
            .chain(stats.gpu.iter())
            .filter_map(|g| g.temp_c.map(f64::from))
            .reduce(f64::max),
        "gpu_vram_pct" => stats
            .gpus
            .iter()
            .chain(stats.gpu.iter())
            .filter_map(|g| match (g.mem_used_mb, g.mem_total_mb) {
                (Some(used), Some(total)) if total > 0 => {
                    Some((used as f64 / total as f64) * 100.0)
                }
                _ => None,
            })
            .reduce(f64::max),
        _ => None,
    }
}

pub(crate) async fn insert_watch(pool: &SqlitePool, watch: &ThresholdWatch) -> Result<()> {
    sqlx::query(
        "INSERT INTO threshold_watches (
            id, name, metric, comparator, threshold, cooldown_secs,
            action_prompt, agent_id, cwd, notify_phone, enabled, created_at
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
    )
    .bind(&watch.id)
    .bind(&watch.name)
    .bind(&watch.metric)
    .bind(&watch.comparator)
    .bind(watch.threshold)
    .bind(watch.cooldown_secs)
    .bind(&watch.action_prompt)
    .bind(&watch.agent_id)
    .bind(&watch.cwd)
    .bind(i64::from(watch.notify_phone))
    .bind(i64::from(watch.enabled))
    .bind(watch.created_at)
    .execute(pool)
    .await?;
    Ok(())
}

pub(crate) async fn record_watch_sample(pool: &SqlitePool, id: &str, value: f64) -> Result<()> {
    sqlx::query("UPDATE threshold_watches SET last_value = ?1 WHERE id = ?2")
        .bind(value)
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

pub(crate) async fn record_watch_triggered(
    pool: &SqlitePool,
    id: &str,
    now: i64,
    value: f64,
) -> Result<()> {
    sqlx::query(
        "UPDATE threshold_watches SET last_triggered_at = ?1, last_value = ?2 WHERE id = ?3",
    )
    .bind(now)
    .bind(value)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

pub(crate) async fn list_watches(pool: &SqlitePool) -> Result<Vec<ThresholdWatch>> {
    let rows = sqlx::query(
        "SELECT id, name, metric, comparator, threshold, cooldown_secs,
                action_prompt, agent_id, cwd, notify_phone, enabled,
                last_triggered_at, last_value, created_at
         FROM threshold_watches
         ORDER BY created_at DESC",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| ThresholdWatch {
            id: row.get("id"),
            name: row.get("name"),
            metric: row.get("metric"),
            comparator: row.get("comparator"),
            threshold: row.get("threshold"),
            cooldown_secs: row.get("cooldown_secs"),
            action_prompt: row.get("action_prompt"),
            agent_id: row.get("agent_id"),
            cwd: row.get("cwd"),
            notify_phone: row.get::<i64, _>("notify_phone") != 0,
            enabled: row.get::<i64, _>("enabled") != 0,
            last_triggered_at: row.get("last_triggered_at"),
            last_value: row.get("last_value"),
            created_at: row.get("created_at"),
        })
        .collect())
}

pub(crate) fn generate_watch_id() -> String {
    let mut bytes = [0u8; 6];
    let _ = getrandom::fill(&mut bytes);
    let mut out = String::with_capacity(18);
    out.push_str("watch-");
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}
