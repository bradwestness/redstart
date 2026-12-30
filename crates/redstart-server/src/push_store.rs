use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Result, bail};
use sqlx::{Row, SqlitePool};

use crate::host_identity::generate_host_id;
pub use crate::push_types::{
    ALL_PUSH_EVENTS, MAX_PUSH_DEVICE_ID_BYTES, MAX_PUSH_ENDPOINTS, MAX_PUSH_LABEL_BYTES,
    MAX_PUSH_TOKEN_BYTES, MAX_PUSH_URL_BYTES, PushEndpointKind, PushEndpointPublic,
    PushEndpointRecord, UpsertPushEndpointRequest, validate_push_url,
};
use crate::push_types::{
    normalize_events, validate_label, validate_optional_device_id, validate_optional_id,
    validate_optional_token,
};

const MAX_LAST_ERROR_BYTES: usize = 512;

/// Creates the `push_endpoints` table if it does not yet exist.
pub async fn migrate_push_tables(pool: &SqlitePool) -> Result<()> {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS push_endpoints (
            id TEXT PRIMARY KEY,
            label TEXT NOT NULL,
            kind TEXT NOT NULL,
            url TEXT NOT NULL,
            auth_token TEXT,
            events_json TEXT NOT NULL,
            enabled INTEGER NOT NULL DEFAULT 1,
            device_id TEXT,
            last_sent_at INTEGER,
            last_status TEXT,
            last_error TEXT,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        )",
    )
    .execute(pool)
    .await?;

    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_push_endpoints_device_kind
         ON push_endpoints(device_id, kind)",
    )
    .execute(pool)
    .await?;

    Ok(())
}

fn row_to_record(row: &sqlx::sqlite::SqliteRow) -> Result<PushEndpointRecord> {
    let kind_str: String = row.try_get("kind")?;
    let kind = PushEndpointKind::parse(&kind_str)?;
    let events_json: String = row.try_get("events_json")?;
    let events: Vec<String> = serde_json::from_str(&events_json)
        .unwrap_or_else(|_| ALL_PUSH_EVENTS.iter().map(|s| (*s).to_owned()).collect());
    let enabled_int: i64 = row.try_get("enabled")?;
    Ok(PushEndpointRecord {
        id: row.try_get("id")?,
        label: row.try_get("label")?,
        kind,
        url: row.try_get("url")?,
        auth_token: row.try_get("auth_token")?,
        events,
        enabled: enabled_int != 0,
        device_id: row.try_get("device_id")?,
        last_sent_at: row.try_get("last_sent_at")?,
        last_status: row.try_get("last_status")?,
        last_error: row.try_get("last_error")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// Lists all configured push endpoints ordered by creation time.
pub async fn list_push_endpoints(pool: &SqlitePool) -> Result<Vec<PushEndpointRecord>> {
    let rows = sqlx::query(
        "SELECT id, label, kind, url, auth_token, events_json, enabled, device_id,
                last_sent_at, last_status, last_error, created_at, updated_at
         FROM push_endpoints
         ORDER BY created_at ASC, id ASC",
    )
    .fetch_all(pool)
    .await?;
    rows.iter().map(row_to_record).collect()
}

/// Fetches a single push endpoint by ID.
pub async fn get_push_endpoint(pool: &SqlitePool, id: &str) -> Result<Option<PushEndpointRecord>> {
    let row = sqlx::query(
        "SELECT id, label, kind, url, auth_token, events_json, enabled, device_id,
                last_sent_at, last_status, last_error, created_at, updated_at
         FROM push_endpoints
         WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(row_to_record).transpose()
}

/// Returns `true` if at least one push endpoint is enabled.
pub async fn has_enabled_push_endpoints(pool: &SqlitePool) -> Result<bool> {
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM push_endpoints WHERE enabled != 0")
        .fetch_one(pool)
        .await?;
    Ok(count > 0)
}

async fn find_existing_endpoint_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    req_id: Option<&str>,
    device_id: Option<&str>,
    kind: PushEndpointKind,
) -> Result<Option<PushEndpointRecord>> {
    if let Some(id) = req_id {
        return sqlx::query(
            "SELECT id, label, kind, url, auth_token, events_json, enabled, device_id,
                    last_sent_at, last_status, last_error, created_at, updated_at
             FROM push_endpoints WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(&mut **tx)
        .await?
        .as_ref()
        .map(row_to_record)
        .transpose();
    }
    if let Some(dev) = device_id {
        return sqlx::query(
            "SELECT id, label, kind, url, auth_token, events_json, enabled, device_id,
                    last_sent_at, last_status, last_error, created_at, updated_at
             FROM push_endpoints WHERE device_id = ? AND kind = ? LIMIT 1",
        )
        .bind(dev)
        .bind(kind.as_str())
        .fetch_optional(&mut **tx)
        .await?
        .as_ref()
        .map(row_to_record)
        .transpose();
    }
    Ok(None)
}

/// Inserts or updates a push endpoint.
///
/// When `req.id` is absent and `req.device_id` matches an existing row with the same `kind`,
/// that row is updated in place (supporting seamless Android `UnifiedPush` endpoint rotations).
pub async fn upsert_push_endpoint(
    pool: &SqlitePool,
    req: &UpsertPushEndpointRequest,
) -> Result<PushEndpointRecord> {
    let req_id = validate_optional_id(req.id.as_deref())?;
    let label = validate_label(&req.label)?;
    let kind = PushEndpointKind::parse(&req.kind)?;
    let url = validate_push_url(&req.url)?;
    let is_cast_url = url.starts_with("cast://");
    if kind == PushEndpointKind::Cast && !is_cast_url {
        bail!("Google Cast speaker endpoints must use a cast://ip[:port] URL");
    }
    if kind != PushEndpointKind::Cast && is_cast_url {
        bail!("cast:// URLs require endpoint kind `cast`");
    }
    let new_token = validate_optional_token(req.auth_token.as_deref())?;
    let device_id = validate_optional_device_id(req.device_id.as_deref())?;

    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let existing =
        find_existing_endpoint_tx(&mut tx, req_id.as_deref(), device_id.as_deref(), kind).await?;

    if existing.is_none() {
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM push_endpoints")
            .fetch_one(&mut *tx)
            .await?;
        if usize::try_from(count).unwrap_or(usize::MAX) >= MAX_PUSH_ENDPOINTS {
            bail!("maximum of {MAX_PUSH_ENDPOINTS} push endpoints reached");
        }
    }

    let now = unix_now();
    let id = existing
        .as_ref()
        .map(|e| e.id.clone())
        .or(req_id)
        .unwrap_or_else(|| format!("push-{}", &generate_host_id()[..12]));
    let events = normalize_events(
        req.events.as_deref(),
        existing.as_ref().map(|e| e.events.as_slice()),
    )?;
    let events_json = serde_json::to_string(&events)?;
    let enabled = req
        .enabled
        .unwrap_or_else(|| existing.as_ref().is_none_or(|e| e.enabled));
    let auth_token = if req.clear_auth_token {
        None
    } else if new_token.is_some() {
        new_token
    } else {
        existing.as_ref().and_then(|e| e.auth_token.clone())
    };
    let merged_device_id =
        device_id.or_else(|| existing.as_ref().and_then(|e| e.device_id.clone()));
    let created_at = existing.as_ref().map_or(now, |e| e.created_at);
    let last_sent_at = existing.as_ref().and_then(|e| e.last_sent_at);
    let last_status = existing.as_ref().and_then(|e| e.last_status.clone());
    let last_error = existing.as_ref().and_then(|e| e.last_error.clone());

    sqlx::query(
        "INSERT INTO push_endpoints (
            id, label, kind, url, auth_token, events_json, enabled, device_id,
            last_sent_at, last_status, last_error, created_at, updated_at
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
        ON CONFLICT(id) DO UPDATE SET
            label = excluded.label,
            kind = excluded.kind,
            url = excluded.url,
            auth_token = excluded.auth_token,
            events_json = excluded.events_json,
            enabled = excluded.enabled,
            device_id = excluded.device_id,
            updated_at = excluded.updated_at",
    )
    .bind(&id)
    .bind(&label)
    .bind(kind.as_str())
    .bind(&url)
    .bind(&auth_token)
    .bind(&events_json)
    .bind(i64::from(enabled))
    .bind(&merged_device_id)
    .bind(last_sent_at)
    .bind(&last_status)
    .bind(&last_error)
    .bind(created_at)
    .bind(now)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;

    Ok(PushEndpointRecord {
        id,
        label,
        kind,
        url,
        auth_token,
        events,
        enabled,
        device_id: merged_device_id,
        last_sent_at,
        last_status,
        last_error,
        created_at,
        updated_at: now,
    })
}

/// Deletes a push endpoint by ID. Returns `true` if a row was removed.
pub async fn delete_push_endpoint(pool: &SqlitePool, id: &str) -> Result<bool> {
    let res = sqlx::query("DELETE FROM push_endpoints WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(res.rows_affected() > 0)
}

/// Records the outcome of the latest delivery attempt on `id`.
pub async fn record_push_delivery_result(
    pool: &SqlitePool,
    id: &str,
    status: &str,
    error: Option<&str>,
) -> Result<()> {
    let now = unix_now();
    let bounded_err = error.map(|e| crate::db::truncate_utf8_bytes(e.trim(), MAX_LAST_ERROR_BYTES));
    sqlx::query(
        "UPDATE push_endpoints
         SET last_sent_at = ?, last_status = ?, last_error = ?
         WHERE id = ?",
    )
    .bind(now)
    .bind(status)
    .bind(bounded_err)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

fn unix_now() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
    )
    .unwrap_or(0)
}
