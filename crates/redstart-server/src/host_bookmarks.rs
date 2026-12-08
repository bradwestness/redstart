use std::net::{IpAddr, Ipv6Addr};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Result, bail};
use redstart_protocol::{has_embedded_token_query, has_url_userinfo, is_valid_host_id};
use serde::{Deserialize, Serialize};
use sqlx::{Row, SqliteConnection, SqlitePool};

const MAX_SAVED_HOSTS: i64 = 64;
const MAX_HOST_NAME_LEN: usize = 128;
const MAX_URL_LEN: usize = 1024;

/// A manually saved Redstart host bookmark persisted in `ServerDb` (never stores bearer tokens).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedHostBookmark {
    pub id: String,
    pub name: String,
    pub web_url: String,
    pub ws_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Request payload for saving a host bookmark via `POST /api/hosts`.
#[derive(Debug, Clone, Deserialize)]
pub struct UpsertSavedHostRequest {
    pub id: Option<String>,
    pub name: String,
    pub url: String,
    pub host_id: Option<String>,
}

/// Creates the `saved_hosts` `SQLite` table if it does not yet exist.
pub async fn migrate_saved_hosts_table(pool: &SqlitePool) -> Result<()> {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS saved_hosts (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            web_url TEXT NOT NULL,
            ws_url TEXT NOT NULL,
            host_id TEXT,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        )",
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Lists all saved host bookmarks ordered by most recently updated.
pub async fn list_saved_hosts(pool: &SqlitePool) -> Result<Vec<SavedHostBookmark>> {
    let mut conn = pool.acquire().await?;
    list_saved_hosts_on(&mut conn).await
}

pub(crate) async fn list_saved_hosts_on(
    conn: &mut SqliteConnection,
) -> Result<Vec<SavedHostBookmark>> {
    let rows = sqlx::query(
        "SELECT id, name, web_url, ws_url, host_id, created_at, updated_at
         FROM saved_hosts
         ORDER BY updated_at DESC, name COLLATE NOCASE ASC
         LIMIT ?",
    )
    .bind(MAX_SAVED_HOSTS)
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| SavedHostBookmark {
            id: row.get("id"),
            name: row.get("name"),
            web_url: row.get("web_url"),
            ws_url: row.get("ws_url"),
            host_id: row.get("host_id"),
            created_at: row.get("created_at"),
            updated_at: row.get("updated_at"),
        })
        .collect())
}

/// Inserts or updates a validated saved host bookmark (stripping any secrets/queries).
pub async fn upsert_saved_host(
    pool: &SqlitePool,
    req: &UpsertSavedHostRequest,
) -> Result<SavedHostBookmark> {
    let name = sanitize_bookmark_name(&req.name)?;
    let (web_url, ws_url) = normalize_host_bookmark_urls(&req.url)?;
    let host_id = req
        .host_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            if is_valid_host_id(s) {
                Ok(s.to_owned())
            } else {
                bail!("invalid host_id format")
            }
        })
        .transpose()?;

    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let existing_by_url: Option<(String, i64, i64)> = sqlx::query_as(
        "SELECT id, created_at, updated_at FROM saved_hosts WHERE LOWER(ws_url) = LOWER(?)",
    )
    .bind(&ws_url)
    .fetch_optional(&mut *tx)
    .await?;

    let now = now_epoch_secs();
    let (id, created_at, existing_updated) =
        if let Some(raw_id) = req.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            if !is_valid_host_id(raw_id) {
                bail!("invalid saved host id");
            }
            let existing_by_id: Option<(i64, i64)> =
                sqlx::query_as("SELECT created_at, updated_at FROM saved_hosts WHERE id = ?")
                    .bind(raw_id)
                    .fetch_optional(&mut *tx)
                    .await?;
            (
                raw_id.to_owned(),
                existing_by_id.map_or(now, |(c, _)| c),
                existing_by_id.map(|(_, u)| u),
            )
        } else if let Some((existing_id, existing_created, existing_upd)) = existing_by_url {
            (existing_id, existing_created, Some(existing_upd))
        } else {
            let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM saved_hosts")
                .fetch_one(&mut *tx)
                .await?;
            if count >= MAX_SAVED_HOSTS {
                bail!("saved host limit ({MAX_SAVED_HOSTS}) reached");
            }
            (crate::host_identity::generate_host_id(), now, None)
        };

    let base_now = existing_updated.map_or(now, |u| now.max(u.saturating_add(1)));
    let effective_now = crate::fleet_prefs_store::bump_and_clear_tombstone_on(
        &mut tx,
        "bookmark",
        &id,
        Some(&ws_url),
        base_now,
    )
    .await?;

    sqlx::query(
        "INSERT INTO saved_hosts (id, name, web_url, ws_url, host_id, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(id) DO UPDATE SET
            name = excluded.name,
            web_url = excluded.web_url,
            ws_url = excluded.ws_url,
            host_id = COALESCE(excluded.host_id, saved_hosts.host_id),
            updated_at = excluded.updated_at",
    )
    .bind(&id)
    .bind(&name)
    .bind(&web_url)
    .bind(&ws_url)
    .bind(&host_id)
    .bind(created_at)
    .bind(effective_now)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    Ok(SavedHostBookmark {
        id,
        name,
        web_url,
        ws_url,
        host_id,
        created_at,
        updated_at: effective_now,
    })
}

/// Deletes a saved host bookmark by ID, returning `true` if a row was removed.
pub async fn delete_saved_host(pool: &SqlitePool, id: &str) -> Result<bool> {
    let trimmed = id.trim();
    if !is_valid_host_id(trimmed) {
        bail!("invalid saved host id");
    }
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let existing: Option<(String, i64)> =
        sqlx::query_as("SELECT ws_url, updated_at FROM saved_hosts WHERE id = ?")
            .bind(trimmed)
            .fetch_optional(&mut *tx)
            .await?;
    let res = sqlx::query("DELETE FROM saved_hosts WHERE id = ?")
        .bind(trimmed)
        .execute(&mut *tx)
        .await?;
    if res.rows_affected() > 0 {
        let host_id = crate::host_identity::current_host_identity().host_id;
        let ts = existing
            .as_ref()
            .map_or_else(now_epoch_secs, |(_, u)| now_epoch_secs().max(*u));
        crate::fleet_prefs_store::record_sync_tombstone_on(
            &mut tx, "bookmark", trimmed, ts, &host_id,
        )
        .await?;
        if let Some((ws, _)) = existing {
            crate::fleet_prefs_store::record_sync_tombstone_on(
                &mut tx, "bookmark", &ws, ts, &host_id,
            )
            .await?;
        }
    }
    tx.commit().await?;
    Ok(res.rows_affected() > 0)
}

fn sanitize_bookmark_name(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_HOST_NAME_LEN {
        bail!("host name must be between 1 and {MAX_HOST_NAME_LEN} characters");
    }
    if trimmed.chars().any(char::is_control) {
        bail!("host name contains invalid control characters");
    }
    Ok(trimmed.to_owned())
}

/// Validates a user-supplied host URL (accepting `https://`, `wss://`, or loopback `http://`/`ws://`)
/// and returns canonical `(web_url, ws_url)` with query/fragments stripped so secrets are never stored.
pub fn normalize_host_bookmark_urls(raw: &str) -> Result<(String, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_URL_LEN {
        bail!("host URL must be between 1 and {MAX_URL_LEN} characters");
    }
    if trimmed
        .chars()
        .any(|c| u32::from(c) <= 0x20 || c.is_control() || c == '\\')
    {
        bail!("host URL contains invalid characters");
    }
    if has_url_userinfo(trimmed) || has_embedded_token_query(trimmed) {
        bail!("host URL must not contain credentials or embedded tokens");
    }

    let without_query = trimmed.split(['?', '#']).next().unwrap_or(trimmed);
    let (scheme_lower, rest) = without_query
        .split_once("://")
        .ok_or_else(|| anyhow::anyhow!("host URL must include https:// or wss:// scheme"))?;
    let scheme = scheme_lower.to_ascii_lowercase();
    let is_tls = match scheme.as_str() {
        "https" | "wss" => true,
        "http" | "ws" => false,
        _ => bail!("host URL must use https://, wss://, or loopback http:// / ws://"),
    };

    let (authority, raw_path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };
    if authority.is_empty() {
        bail!("host URL is missing a hostname");
    }
    let (host, port) = parse_host_port(authority)?;
    if !is_tls && !is_loopback_host(host) {
        bail!(
            "plaintext http:// / ws:// is only allowed for loopback hosts (127.0.0.1 / localhost)"
        );
    }

    let clean_authority = match port {
        Some(p) => format!("{host}:{p}"),
        None => host.to_owned(),
    };
    let clean_path = raw_path.trim_end_matches('/');

    let web_scheme = if is_tls { "https" } else { "http" };
    let ws_scheme = if is_tls { "wss" } else { "ws" };

    let (web_path, ws_path) = if clean_path.is_empty() || clean_path == "/ui" {
        ("/".to_owned(), "/acp".to_owned())
    } else if clean_path == "/acp" || clean_path == "/acp/ui" {
        if port.is_some() && clean_path == "/acp" {
            ("/".to_owned(), "/acp".to_owned())
        } else {
            ("/acp/ui".to_owned(), "/acp".to_owned())
        }
    } else if let Some(prefix) = clean_path.strip_suffix("/ui") {
        (format!("{prefix}/ui"), prefix.to_owned())
    } else if clean_path.ends_with("/acp") {
        (format!("{clean_path}/ui"), clean_path.to_owned())
    } else {
        (format!("{clean_path}/"), format!("{clean_path}/acp"))
    };

    Ok((
        format!("{web_scheme}://{clean_authority}{web_path}"),
        format!("{ws_scheme}://{clean_authority}{ws_path}"),
    ))
}

fn parse_host_port(authority: &str) -> Result<(&str, Option<u16>)> {
    if let Some(bracketed) = authority.strip_prefix('[') {
        let Some((h, rest)) = bracketed.split_once(']') else {
            bail!("malformed IPv6 host");
        };
        if h.parse::<Ipv6Addr>().is_err() {
            bail!("invalid IPv6 host");
        }
        let host_slice = &authority[..h.len() + 2];
        if rest.is_empty() {
            return Ok((host_slice, None));
        }
        let port_str = rest
            .strip_prefix(':')
            .ok_or_else(|| anyhow::anyhow!("malformed port"))?;
        let port = parse_valid_port(port_str)?;
        return Ok((host_slice, Some(port)));
    }
    if authority.contains('[') || authority.contains(']') {
        bail!("malformed host");
    }
    let (host, port) = match authority.split_once(':') {
        Some((h, p)) => (h, Some(parse_valid_port(p)?)),
        None => (authority, None),
    };
    if host.is_empty() {
        bail!("empty host");
    }
    Ok((host, port))
}

fn parse_valid_port(raw: &str) -> Result<u16> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        bail!("invalid port");
    }
    let port: u16 = raw
        .parse()
        .map_err(|_| anyhow::anyhow!("port out of range"))?;
    if port == 0 {
        bail!("port cannot be 0");
    }
    Ok(port)
}

fn is_loopback_host(host: &str) -> bool {
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    bare.eq_ignore_ascii_case("localhost")
        || bare.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::ServerDb;

    #[test]
    fn normalizes_and_validates_host_bookmark_urls() {
        let (web, ws) = normalize_host_bookmark_urls("https://homelab.tail123.ts.net:8444/")
            .expect("valid https");
        assert_eq!(web, "https://homelab.tail123.ts.net:8444/");
        assert_eq!(ws, "wss://homelab.tail123.ts.net:8444/acp");

        let (web2, ws2) = normalize_host_bookmark_urls("wss://homelab.tail123.ts.net/acp")
            .expect("valid subpath");
        assert_eq!(web2, "https://homelab.tail123.ts.net/acp/ui");
        assert_eq!(ws2, "wss://homelab.tail123.ts.net/acp");

        let (web3, ws3) =
            normalize_host_bookmark_urls("http://127.0.0.1:9123").expect("loopback http");
        assert_eq!(web3, "http://127.0.0.1:9123/");
        assert_eq!(ws3, "ws://127.0.0.1:9123/acp");

        assert!(normalize_host_bookmark_urls("http://10.0.0.5:9123").is_err());
        assert!(
            normalize_host_bookmark_urls("https://homelab.tail123.ts.net:8444/?token=secret")
                .is_err()
        );
        assert!(normalize_host_bookmark_urls("https://user@homelab.tail123.ts.net:8444/").is_err());
        assert!(normalize_host_bookmark_urls("javascript:alert(1)").is_err());
    }

    #[tokio::test]
    async fn cruds_saved_hosts_in_sqlite() {
        let db = ServerDb::open_in_memory().await.expect("db");
        let saved = upsert_saved_host(
            db.pool(),
            &UpsertSavedHostRequest {
                id: None,
                name: "Homelab".to_owned(),
                url: "https://homelab.tail123.ts.net:8444/".to_owned(),
                host_id: Some("rs-homelab-1".to_owned()),
            },
        )
        .await
        .expect("insert");
        assert_eq!(saved.name, "Homelab");
        assert_eq!(saved.ws_url, "wss://homelab.tail123.ts.net:8444/acp");

        let updated = upsert_saved_host(
            db.pool(),
            &UpsertSavedHostRequest {
                id: None,
                name: "Homelab Rack".to_owned(),
                url: "wss://homelab.tail123.ts.net:8444/acp".to_owned(),
                host_id: None,
            },
        )
        .await
        .expect("update");
        assert_eq!(updated.id, saved.id);
        assert_eq!(updated.name, "Homelab Rack");

        let all = list_saved_hosts(db.pool()).await.expect("list");
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].host_id.as_deref(), Some("rs-homelab-1"));

        assert!(delete_saved_host(db.pool(), &saved.id).await.expect("del"));
        assert_eq!(
            list_saved_hosts(db.pool()).await.expect("empty"),
            Vec::new()
        );
    }
}
