use anyhow::{Result, bail};
use sqlx::{Row, SqliteConnection, SqlitePool};

use crate::fleet_store::now_epoch_secs;
pub use crate::mcp_hub_cache::{
    clear_hub_attach_cache, refresh_hub_attach_cache, snapshot_injectable_hub_servers,
    snapshot_schedule_hub_servers,
};
pub use crate::mcp_hub_types::{
    HubInjectableServer, MAX_HUB_SERVERS, McpHubServerPublic, McpHubServerRecord,
    UpsertMcpHubServerRequest, normalize_hub_server_id, validate_mcp_endpoint_url,
};
use crate::mcp_hub_types::{
    MergedUpsert, PreparedUpsert, merge_existing_credentials, prepare_upsert,
};

/// Optimistic concurrency guard for conditional OAuth metadata, token, and status writes.
#[derive(Debug, Clone, Copy)]
pub struct OAuthWriteGuard<'a> {
    pub endpoint_url: &'a str,
    pub auth_epoch: i64,
    pub token_epoch: Option<i64>,
    pub access_token: Option<&'a str>,
}

/// Creates `mcp_hub_servers` and `mcp_hub_attachments` SQLite tables.
pub async fn migrate_mcp_hub_tables(pool: &SqlitePool) -> Result<()> {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS mcp_hub_servers (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            catalog_id TEXT,
            transport TEXT NOT NULL DEFAULT 'http',
            endpoint_url TEXT,
            stdio_command TEXT,
            stdio_args_json TEXT NOT NULL DEFAULT '[]',
            auth_mode TEXT NOT NULL DEFAULT 'oauth2',
            oauth_issuer TEXT,
            oauth_auth_endpoint TEXT,
            oauth_token_endpoint TEXT,
            oauth_registration_endpoint TEXT,
            oauth_client_id TEXT,
            oauth_client_secret TEXT,
            oauth_scopes TEXT,
            access_token TEXT,
            refresh_token TEXT,
            token_expires_at INTEGER,
            bearer_token TEXT,
            status TEXT NOT NULL DEFAULT 'needs_auth',
            last_error TEXT,
            attach_default INTEGER NOT NULL DEFAULT 1,
            share_with_fleet INTEGER NOT NULL DEFAULT 0,
            tool_allowlist_json TEXT NOT NULL DEFAULT '[]',
            require_approval_json TEXT NOT NULL DEFAULT '[]',
            enabled INTEGER NOT NULL DEFAULT 1,
            auth_epoch INTEGER NOT NULL DEFAULT 1,
            token_epoch INTEGER NOT NULL DEFAULT 0,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        )",
    )
    .execute(pool)
    .await?;

    let cols: Vec<String> = sqlx::query("PRAGMA table_info(mcp_hub_servers)")
        .fetch_all(pool)
        .await?
        .into_iter()
        .filter_map(|r| r.try_get::<String, _>("name").ok())
        .collect();
    for (name, ddl) in [
        (
            "auth_epoch",
            "ALTER TABLE mcp_hub_servers ADD COLUMN auth_epoch INTEGER NOT NULL DEFAULT 1",
        ),
        (
            "token_epoch",
            "ALTER TABLE mcp_hub_servers ADD COLUMN token_epoch INTEGER NOT NULL DEFAULT 0",
        ),
    ] {
        if !cols.iter().any(|c| c == name) {
            sqlx::query(ddl).execute(pool).await?;
        }
    }

    sqlx::query(
        "CREATE TABLE IF NOT EXISTS mcp_hub_attachments (
            scope_kind TEXT NOT NULL,
            scope_id TEXT NOT NULL,
            server_id TEXT NOT NULL,
            PRIMARY KEY (scope_kind, scope_id, server_id)
        )",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS mcp_hub_remote_overrides (
            server_id TEXT PRIMARY KEY,
            enabled INTEGER NOT NULL DEFAULT 1,
            preferred_host_id TEXT,
            updated_at INTEGER NOT NULL
        )",
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Lists all managed MCP hub servers ordered by name.
pub async fn list_mcp_hub_servers(pool: &SqlitePool) -> Result<Vec<McpHubServerRecord>> {
    let rows = sqlx::query("SELECT * FROM mcp_hub_servers ORDER BY lower(name) ASC, id ASC")
        .fetch_all(pool)
        .await?;
    Ok(rows.iter().map(row_to_record).collect())
}

/// Fetches a single managed MCP hub server by ID.
pub async fn get_mcp_hub_server(pool: &SqlitePool, id: &str) -> Result<Option<McpHubServerRecord>> {
    let row = sqlx::query("SELECT * FROM mcp_hub_servers WHERE id = ?1")
        .bind(id)
        .fetch_optional(pool)
        .await?;
    Ok(row.as_ref().map(row_to_record))
}

/// Creates or updates a managed MCP hub server and refreshes the ACP injection cache.
pub async fn upsert_mcp_hub_server(
    pool: &SqlitePool,
    req: &UpsertMcpHubServerRequest,
) -> Result<McpHubServerRecord> {
    let p = prepare_upsert(req)?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let existing = sqlx::query("SELECT * FROM mcp_hub_servers WHERE id = ?1")
        .bind(&p.id)
        .fetch_optional(&mut *tx)
        .await?
        .as_ref()
        .map(row_to_record);
    if existing.is_none() {
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM mcp_hub_servers")
            .fetch_one(&mut *tx)
            .await?;
        if count >= MAX_HUB_SERVERS {
            bail!("maximum of {MAX_HUB_SERVERS} MCP hub servers reached");
        }
    }

    let merged = merge_existing_credentials(req, &p, existing.as_ref());
    execute_upsert_query(&mut tx, &p, &merged).await?;

    let saved = sqlx::query("SELECT * FROM mcp_hub_servers WHERE id = ?1")
        .bind(&p.id)
        .fetch_optional(&mut *tx)
        .await?
        .as_ref()
        .map(row_to_record)
        .ok_or_else(|| anyhow::anyhow!("failed loading saved MCP hub server"))?;
    tx.commit().await?;
    let _ = refresh_hub_attach_cache(pool).await;
    Ok(saved)
}

async fn execute_upsert_query(
    conn: &mut SqliteConnection,
    p: &PreparedUpsert,
    m: &MergedUpsert,
) -> Result<()> {
    sqlx::query(
        "INSERT OR REPLACE INTO mcp_hub_servers (
            id, name, catalog_id, transport, endpoint_url, stdio_command, stdio_args_json,
            auth_mode, oauth_issuer, oauth_auth_endpoint, oauth_token_endpoint,
            oauth_registration_endpoint, oauth_client_id, oauth_client_secret, oauth_scopes,
            access_token, refresh_token, token_expires_at, bearer_token, status, last_error,
            attach_default, share_with_fleet, tool_allowlist_json, require_approval_json,
            enabled, auth_epoch, token_epoch, created_at, updated_at
        ) VALUES (
            ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15,
            ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30
        )",
    )
    .bind(&p.id)
    .bind(&p.name)
    .bind(&m.catalog_id)
    .bind(&p.transport)
    .bind(&p.endpoint_url)
    .bind(&p.stdio_command)
    .bind(serde_json::to_string(&p.stdio_args)?)
    .bind(&p.auth_mode)
    .bind(&m.oauth_issuer)
    .bind(&m.oauth_auth_endpoint)
    .bind(&m.oauth_token_endpoint)
    .bind(&m.oauth_registration_endpoint)
    .bind(&m.oauth_client_id)
    .bind(&m.oauth_client_secret)
    .bind(&m.oauth_scopes)
    .bind(&m.access_token)
    .bind(&m.refresh_token)
    .bind(m.token_expires_at)
    .bind(&m.bearer_token)
    .bind(&m.status)
    .bind(None::<String>)
    .bind(i64::from(m.attach_default))
    .bind(i64::from(m.share_with_fleet))
    .bind(serde_json::to_string(&m.allowlist)?)
    .bind(serde_json::to_string(&m.approval)?)
    .bind(i64::from(m.enabled))
    .bind(m.auth_epoch)
    .bind(m.token_epoch)
    .bind(m.created_at)
    .bind(m.now)
    .execute(conn)
    .await?;
    Ok(())
}

/// Persists discovered OAuth metadata and optional DCR client credentials if the row still matches `guard`.
#[allow(clippy::too_many_arguments)]
pub async fn save_oauth_discovery(
    pool: &SqlitePool,
    id: &str,
    guard: OAuthWriteGuard<'_>,
    issuer: &str,
    auth_endpoint: &str,
    token_endpoint: &str,
    registration_endpoint: Option<&str>,
    client_id: &str,
    client_secret: Option<&str>,
) -> Result<bool> {
    let res = sqlx::query(
        "UPDATE mcp_hub_servers SET
            oauth_issuer = ?2, oauth_auth_endpoint = ?3, oauth_token_endpoint = ?4,
            oauth_registration_endpoint = ?5, oauth_client_id = ?6,
            oauth_client_secret = COALESCE(?7, oauth_client_secret), updated_at = ?8
         WHERE id = ?1 AND transport = 'http' AND auth_mode = 'oauth2'
           AND endpoint_url = ?9 AND auth_epoch = ?10",
    )
    .bind(id)
    .bind(issuer)
    .bind(auth_endpoint)
    .bind(token_endpoint)
    .bind(registration_endpoint)
    .bind(client_id)
    .bind(client_secret)
    .bind(now_epoch_secs())
    .bind(guard.endpoint_url)
    .bind(guard.auth_epoch)
    .execute(pool)
    .await?;
    Ok(res.rows_affected() == 1)
}

/// Persists fresh OAuth tokens and marks the server connected if the row still matches `guard`.
pub async fn save_oauth_tokens(
    pool: &SqlitePool,
    id: &str,
    guard: OAuthWriteGuard<'_>,
    access_token: &str,
    refresh_token: Option<&str>,
    expires_at: Option<i64>,
) -> Result<bool> {
    let res = sqlx::query(
        "UPDATE mcp_hub_servers SET
            access_token = ?2, refresh_token = COALESCE(?3, refresh_token),
            token_expires_at = ?4, status = 'connected', last_error = NULL,
            token_epoch = token_epoch + 1, updated_at = ?5
         WHERE id = ?1 AND transport = 'http' AND auth_mode = 'oauth2'
           AND endpoint_url = ?6 AND auth_epoch = ?7
           AND (?8 IS NULL OR token_epoch = ?8)",
    )
    .bind(id)
    .bind(access_token)
    .bind(refresh_token)
    .bind(expires_at)
    .bind(now_epoch_secs())
    .bind(guard.endpoint_url)
    .bind(guard.auth_epoch)
    .bind(guard.token_epoch)
    .execute(pool)
    .await?;
    let updated = res.rows_affected() == 1;
    if updated {
        let _ = refresh_hub_attach_cache(pool).await;
    }
    Ok(updated)
}

/// Updates an OAuth server's connection status & error note only if the row still matches `guard`.
pub async fn update_server_status_if_unchanged(
    pool: &SqlitePool,
    id: &str,
    guard: OAuthWriteGuard<'_>,
    status: &str,
    last_error: Option<&str>,
) -> Result<bool> {
    let res = sqlx::query(
        "UPDATE mcp_hub_servers SET status = ?2, last_error = ?3, updated_at = ?4
         WHERE id = ?1 AND transport = 'http' AND auth_mode = 'oauth2'
           AND endpoint_url = ?5 AND auth_epoch = ?6
           AND (?7 IS NULL OR token_epoch = ?7)
           AND (?8 IS NULL OR access_token = ?8)",
    )
    .bind(id)
    .bind(status)
    .bind(last_error)
    .bind(now_epoch_secs())
    .bind(guard.endpoint_url)
    .bind(guard.auth_epoch)
    .bind(guard.token_epoch)
    .bind(guard.access_token)
    .execute(pool)
    .await?;
    let updated = res.rows_affected() == 1;
    if updated {
        let _ = refresh_hub_attach_cache(pool).await;
    }
    Ok(updated)
}

/// Deletes a managed MCP hub server and its scoped attachments atomically.
pub async fn delete_mcp_hub_server(pool: &SqlitePool, id: &str) -> Result<bool> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query("DELETE FROM mcp_hub_attachments WHERE server_id = ?1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    let res = sqlx::query("DELETE FROM mcp_hub_servers WHERE id = ?1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    let _ = refresh_hub_attach_cache(pool).await;
    Ok(res.rows_affected() > 0)
}

/// Replaces the set of hub server IDs explicitly attached to a session or schedule.
pub async fn set_scoped_attachments(
    pool: &SqlitePool,
    scope_kind: &str,
    scope_id: &str,
    server_ids: &[String],
) -> Result<Vec<String>> {
    if scope_kind != "session" && scope_kind != "schedule" {
        bail!("scope_kind must be 'session' or 'schedule'");
    }
    let scope_id = scope_id.trim();
    if scope_id.is_empty() || scope_id.len() > 160 {
        bail!("scope_id must be 1..=160 characters");
    }
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM mcp_hub_attachments WHERE scope_kind = ?1 AND scope_id = ?2")
        .bind(scope_kind)
        .bind(scope_id)
        .execute(&mut *tx)
        .await?;
    let mut saved = Vec::new();
    for raw in server_ids.iter().take(32) {
        if let Ok(sid) = normalize_hub_server_id(raw) {
            sqlx::query(
                "INSERT OR IGNORE INTO mcp_hub_attachments (scope_kind, scope_id, server_id)
                 VALUES (?1, ?2, ?3)",
            )
            .bind(scope_kind)
            .bind(scope_id)
            .bind(&sid)
            .execute(&mut *tx)
            .await?;
            saved.push(sid);
        }
    }
    tx.commit().await?;
    let _ = refresh_hub_attach_cache(pool).await;
    Ok(saved)
}

/// Lists hub server IDs attached to a given `(scope_kind, scope_id)`.
pub async fn list_scoped_attachments(
    pool: &SqlitePool,
    scope_kind: &str,
    scope_id: &str,
) -> Result<Vec<String>> {
    let rows = sqlx::query(
        "SELECT server_id FROM mcp_hub_attachments WHERE scope_kind = ?1 AND scope_id = ?2 ORDER BY server_id",
    )
    .bind(scope_kind)
    .bind(scope_id.trim())
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|r| r.get("server_id")).collect())
}

/// Updates lightweight server flags (`share_with_fleet`, `attach_default`, `enabled`) in place
/// without disturbing stored OAuth/bearer credentials or epochs.
pub async fn patch_mcp_hub_server_flags(
    pool: &SqlitePool,
    raw_id: &str,
    share_with_fleet: Option<bool>,
    attach_default: Option<bool>,
    enabled: Option<bool>,
) -> Result<Option<McpHubServerRecord>> {
    let id = normalize_hub_server_id(raw_id)?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let Some(existing) = sqlx::query("SELECT * FROM mcp_hub_servers WHERE id = ?1")
        .bind(&id)
        .fetch_optional(&mut *tx)
        .await?
        .as_ref()
        .map(row_to_record)
    else {
        return Ok(None);
    };
    if share_with_fleet == Some(true) && existing.transport != "http" {
        bail!("only Remote HTTP MCP servers can be shared with tailnet hosts");
    }
    let next_share = if existing.transport == "http" {
        share_with_fleet.unwrap_or(existing.share_with_fleet)
    } else {
        false
    };
    let next_attach = attach_default.unwrap_or(existing.attach_default);
    let next_enabled = enabled.unwrap_or(existing.enabled);
    let now = now_epoch_secs();
    sqlx::query(
        "UPDATE mcp_hub_servers
         SET share_with_fleet = ?1, attach_default = ?2, enabled = ?3, updated_at = ?4
         WHERE id = ?5",
    )
    .bind(i64::from(next_share))
    .bind(i64::from(next_attach))
    .bind(i64::from(next_enabled))
    .bind(now)
    .bind(&id)
    .execute(&mut *tx)
    .await?;
    let updated = sqlx::query("SELECT * FROM mcp_hub_servers WHERE id = ?1")
        .bind(&id)
        .fetch_optional(&mut *tx)
        .await?
        .as_ref()
        .map(row_to_record);
    tx.commit().await?;
    let _ = refresh_hub_attach_cache(pool).await;
    Ok(updated)
}

fn row_to_record(row: &sqlx::sqlite::SqliteRow) -> McpHubServerRecord {
    let stdio_args_raw: String = row.get("stdio_args_json");
    let allowlist_raw: String = row.get("tool_allowlist_json");
    let approval_raw: String = row.get("require_approval_json");
    McpHubServerRecord {
        id: row.get("id"),
        name: row.get("name"),
        catalog_id: row.get("catalog_id"),
        transport: row.get("transport"),
        endpoint_url: row.get("endpoint_url"),
        stdio_command: row.get("stdio_command"),
        stdio_args: serde_json::from_str(&stdio_args_raw).unwrap_or_default(),
        auth_mode: row.get("auth_mode"),
        oauth_issuer: row.get("oauth_issuer"),
        oauth_auth_endpoint: row.get("oauth_auth_endpoint"),
        oauth_token_endpoint: row.get("oauth_token_endpoint"),
        oauth_registration_endpoint: row.get("oauth_registration_endpoint"),
        oauth_client_id: row.get("oauth_client_id"),
        oauth_client_secret: row.get("oauth_client_secret"),
        oauth_scopes: row.get("oauth_scopes"),
        access_token: row.get("access_token"),
        refresh_token: row.get("refresh_token"),
        token_expires_at: row.get("token_expires_at"),
        bearer_token: row.get("bearer_token"),
        status: row.get("status"),
        last_error: row.get("last_error"),
        attach_default: row.get::<i64, _>("attach_default") != 0,
        share_with_fleet: row.get::<i64, _>("share_with_fleet") != 0,
        tool_allowlist: serde_json::from_str(&allowlist_raw).unwrap_or_default(),
        require_approval: serde_json::from_str(&approval_raw).unwrap_or_default(),
        enabled: row.get::<i64, _>("enabled") != 0,
        auth_epoch: row.get("auth_epoch"),
        token_epoch: row.get("token_epoch"),
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
    }
}
