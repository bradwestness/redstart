use crate::mesh_registry::generate_peer_id;
pub use crate::mesh_registry::{PeerSource, now_epoch_secs};

use anyhow::{Result, bail};
use redstart_protocol::{PairingUri, is_valid_host_id};
use serde::{Deserialize, Serialize};
use sqlx::{Row, SqlitePool};

use crate::fleet_prefs_store::migrate_fleet_sync_tables;
use crate::fleet_wol::{normalize_mac_address, normalize_wol_broadcast};
use crate::host_bookmarks::normalize_host_bookmark_urls;

pub const MAX_FLEET_PEERS: i64 = 32;

/// Internal trusted peer record including optional bearer token (never serialized to clients).
#[derive(Debug, Clone)]
pub struct FleetPeerRecord {
    pub id: String,
    pub name: String,
    pub web_url: String,
    pub ws_url: String,
    pub host_id: Option<String>,
    pub tailnet_dns_name: Option<String>,
    pub token: Option<String>,
    pub mac_address: Option<String>,
    pub wol_broadcast: Option<String>,
    pub enabled: bool,
    pub created_at: i64,
    pub updated_at: i64,
    pub source: PeerSource,
    pub role: Option<String>,
    pub tailscale_tags: Vec<String>,
}

/// Public client-safe view of a trusted fleet peer (`token` is redacted to `has_token`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FleetPeerPublic {
    pub id: String,
    pub name: String,
    pub web_url: String,
    pub ws_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tailnet_dns_name: Option<String>,
    pub has_token: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mac_address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wol_broadcast: Option<String>,
    pub can_wake: bool,
    pub enabled: bool,
    pub created_at: i64,
    pub updated_at: i64,
    #[serde(default)]
    pub source: PeerSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tailscale_tags: Vec<String>,
}

impl From<&FleetPeerRecord> for FleetPeerPublic {
    fn from(peer: &FleetPeerRecord) -> Self {
        Self {
            id: peer.id.clone(),
            name: peer.name.clone(),
            web_url: peer.web_url.clone(),
            ws_url: peer.ws_url.clone(),
            host_id: peer.host_id.clone(),
            tailnet_dns_name: peer.tailnet_dns_name.clone(),
            has_token: peer.token.as_deref().is_some_and(|t| !t.is_empty()),
            mac_address: peer.mac_address.clone(),
            wol_broadcast: peer.wol_broadcast.clone(),
            can_wake: peer.mac_address.is_some(),
            enabled: peer.enabled,
            created_at: peer.created_at,
            updated_at: peer.updated_at,
            source: peer.source,
            role: peer.role.clone(),
            tailscale_tags: peer.tailscale_tags.clone(),
        }
    }
}

/// Request payload for registering or updating a trusted fleet peer.
#[derive(Debug, Clone, Deserialize)]
pub struct UpsertFleetPeerRequest {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub pairing_uri: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub token: Option<String>,
    #[serde(default)]
    pub clear_token: bool,
    #[serde(default)]
    pub host_id: Option<String>,
    #[serde(default)]
    pub tailnet_dns_name: Option<String>,
    #[serde(default)]
    pub mac_address: Option<String>,
    #[serde(default)]
    pub wol_broadcast: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
}

/// Creates `fleet_peers` and companion fleet sync tables.
pub async fn migrate_fleet_tables(pool: &SqlitePool) -> Result<()> {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS fleet_peers (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            web_url TEXT NOT NULL,
            ws_url TEXT NOT NULL,
            host_id TEXT,
            tailnet_dns_name TEXT,
            token TEXT,
            mac_address TEXT,
            wol_broadcast TEXT,
            enabled INTEGER NOT NULL DEFAULT 1,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        )",
    )
    .execute(pool)
    .await?;
    migrate_fleet_sync_tables(pool).await
}

fn sanitize_peer_name(raw: &str) -> Result<String> {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .to_owned();
    if cleaned.is_empty() || cleaned.chars().count() > 128 {
        bail!("peer name must be 1..=128 printable characters");
    }
    Ok(cleaned)
}

fn sanitize_optional_token(raw: Option<&str>) -> Result<Option<String>> {
    let Some(val) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if val.len() > 1024 || val.chars().any(char::is_control) {
        bail!("peer token contains invalid characters or exceeds 1024 bytes");
    }
    Ok(Some(val.to_owned()))
}

fn sanitize_optional_dns(raw: Option<&str>) -> Result<Option<String>> {
    let Some(val) = raw
        .map(str::trim)
        .map(|s| s.trim_end_matches('.'))
        .filter(|s| !s.is_empty())
    else {
        return Ok(None);
    };
    if val.len() > 253
        || !val
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
    {
        bail!("invalid tailnet_dns_name");
    }
    Ok(Some(val.to_ascii_lowercase()))
}

const SELECT_PEER_COLS: &str = "id, name, web_url, ws_url, host_id, tailnet_dns_name, token,
    mac_address, wol_broadcast, enabled, created_at, updated_at";

fn row_to_peer(row: &sqlx::sqlite::SqliteRow) -> FleetPeerRecord {
    FleetPeerRecord {
        id: row.get("id"),
        name: row.get("name"),
        web_url: row.get("web_url"),
        ws_url: row.get("ws_url"),
        host_id: row.get("host_id"),
        tailnet_dns_name: row.get("tailnet_dns_name"),
        token: row.get("token"),
        mac_address: row.get("mac_address"),
        wol_broadcast: row.get("wol_broadcast"),
        enabled: row.get::<i64, _>("enabled") != 0,
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
        source: PeerSource::Manual,
        role: None,
        tailscale_tags: Vec::new(),
    }
}

/// Lists all trusted fleet peers ordered by name.
pub async fn list_fleet_peers(pool: &SqlitePool) -> Result<Vec<FleetPeerRecord>> {
    let query = format!(
        "SELECT {SELECT_PEER_COLS} FROM fleet_peers
         ORDER BY name COLLATE NOCASE ASC, updated_at DESC LIMIT ?"
    );
    let rows = sqlx::query(&query)
        .bind(MAX_FLEET_PEERS)
        .fetch_all(pool)
        .await?;
    Ok(rows.iter().map(row_to_peer).collect())
}

/// Fetches a single fleet peer by local `id`, `host_id`, case-insensitive `name`, or DNS name.
pub async fn find_fleet_peer(pool: &SqlitePool, target: &str) -> Result<Option<FleetPeerRecord>> {
    let needle = target.trim();
    if needle.is_empty() {
        return Ok(None);
    }
    let query = format!(
        "SELECT {SELECT_PEER_COLS} FROM fleet_peers
         WHERE id = ? OR host_id = ? OR LOWER(name) = LOWER(?) OR LOWER(tailnet_dns_name) = LOWER(?)
         LIMIT 1"
    );
    let row = sqlx::query(&query)
        .bind(needle)
        .bind(needle)
        .bind(needle)
        .bind(needle)
        .fetch_optional(pool)
        .await?;
    Ok(row.as_ref().map(row_to_peer))
}

struct ParsedPeerFields {
    name: String,
    web_url: String,
    ws_url: String,
    host_id: Option<String>,
    tailnet_dns_name: Option<String>,
    token: Option<String>,
    mac_address: Option<String>,
    wol_broadcast: Option<String>,
}

fn parse_peer_request(req: &UpsertFleetPeerRequest) -> Result<ParsedPeerFields> {
    let pairing = req
        .pairing_uri
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|u| {
            PairingUri::parse_uri(u)
                .ok_or_else(|| anyhow::anyhow!("invalid redstart:// pairing URI"))
        })
        .transpose()?;

    let raw_url = req
        .url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| pairing.as_ref().map(|p| p.url.as_str()))
        .ok_or_else(|| anyhow::anyhow!("peer url or pairing_uri is required"))?;
    let (web_url, ws_url) = normalize_host_bookmark_urls(raw_url)?;

    let fallback_name = pairing
        .as_ref()
        .and_then(|p| p.name.as_deref())
        .or_else(|| {
            web_url
                .strip_prefix("https://")
                .or_else(|| web_url.strip_prefix("http://"))
                .and_then(|r| r.split('/').next())
                .and_then(|hp| hp.split(':').next())
        })
        .unwrap_or("Peer Host");
    let name = sanitize_peer_name(
        req.name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(fallback_name),
    )?;
    let host_id = req
        .host_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| pairing.as_ref().and_then(|p| p.host_id.as_deref()))
        .map(|s| {
            if is_valid_host_id(s) {
                Ok(s.to_owned())
            } else {
                bail!("invalid host_id format")
            }
        })
        .transpose()?;
    let token = sanitize_optional_token(
        req.token
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| pairing.as_ref().and_then(|p| p.token.as_deref())),
    )?;

    Ok(ParsedPeerFields {
        name,
        web_url,
        ws_url,
        host_id,
        tailnet_dns_name: sanitize_optional_dns(req.tailnet_dns_name.as_deref())?,
        token,
        mac_address: req
            .mac_address
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(normalize_mac_address)
            .transpose()?,
        wol_broadcast: req
            .wol_broadcast
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(normalize_wol_broadcast)
            .transpose()?,
    })
}

/// Inserts or updates a trusted fleet peer (supporting direct fields or `redstart://` pairing URI).
pub async fn upsert_fleet_peer(
    pool: &SqlitePool,
    req: &UpsertFleetPeerRequest,
) -> Result<FleetPeerRecord> {
    let mut f = parse_peer_request(req)?;
    let lookup_id =
        crate::mesh_registry::normalize_mesh_lookup_id(req.id.as_deref(), &mut f.host_id);
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let existing =
        lookup_existing_peer(&mut tx, lookup_id, f.host_id.as_deref(), &f.ws_url).await?;
    let now = now_epoch_secs();

    let rec = if let Some(ex) = existing {
        // Never carry a redacted bearer token over when the peer endpoint URL changes.
        let same_endpoint = f.ws_url.eq_ignore_ascii_case(&ex.ws_url)
            && f.web_url.eq_ignore_ascii_case(&ex.web_url);
        FleetPeerRecord {
            id: ex.id,
            name: f.name,
            web_url: f.web_url,
            ws_url: f.ws_url,
            host_id: f.host_id.or(ex.host_id),
            tailnet_dns_name: f.tailnet_dns_name.or(ex.tailnet_dns_name),
            token: if req.clear_token {
                None
            } else if f.token.is_some() {
                f.token
            } else if same_endpoint {
                ex.token
            } else {
                None
            },
            mac_address: f.mac_address.or(ex.mac_address),
            wol_broadcast: f.wol_broadcast.or(ex.wol_broadcast),
            enabled: req.enabled.unwrap_or(ex.enabled),
            created_at: ex.created_at,
            updated_at: now,
            source: PeerSource::Manual,
            role: ex.role,
            tailscale_tags: ex.tailscale_tags,
        }
    } else {
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM fleet_peers")
            .fetch_one(&mut *tx)
            .await?;
        if count >= MAX_FLEET_PEERS {
            bail!("trusted fleet peer limit reached ({MAX_FLEET_PEERS})");
        }
        let id = match lookup_id {
            Some(raw_id) if is_valid_host_id(raw_id) => raw_id.to_owned(),
            Some(_) => bail!("invalid peer id"),
            None => generate_peer_id()?,
        };
        FleetPeerRecord {
            id,
            name: f.name,
            web_url: f.web_url,
            ws_url: f.ws_url,
            host_id: f.host_id,
            tailnet_dns_name: f.tailnet_dns_name,
            token: f.token,
            mac_address: f.mac_address,
            wol_broadcast: f.wol_broadcast,
            enabled: req.enabled.unwrap_or(true),
            created_at: now,
            updated_at: now,
            source: PeerSource::Manual,
            role: None,
            tailscale_tags: Vec::new(),
        }
    };

    sqlx::query(
        "INSERT INTO fleet_peers (
            id, name, web_url, ws_url, host_id, tailnet_dns_name, token,
            mac_address, wol_broadcast, enabled, created_at, updated_at
         ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(id) DO UPDATE SET
            name = excluded.name, web_url = excluded.web_url, ws_url = excluded.ws_url,
            host_id = excluded.host_id, tailnet_dns_name = excluded.tailnet_dns_name,
            token = excluded.token, mac_address = excluded.mac_address,
            wol_broadcast = excluded.wol_broadcast, enabled = excluded.enabled,
            updated_at = excluded.updated_at",
    )
    .bind(&rec.id)
    .bind(&rec.name)
    .bind(&rec.web_url)
    .bind(&rec.ws_url)
    .bind(&rec.host_id)
    .bind(&rec.tailnet_dns_name)
    .bind(&rec.token)
    .bind(&rec.mac_address)
    .bind(&rec.wol_broadcast)
    .bind(i64::from(rec.enabled))
    .bind(rec.created_at)
    .bind(rec.updated_at)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    Ok(rec)
}

async fn lookup_existing_peer(
    tx: &mut sqlx::SqliteConnection,
    req_id: Option<&str>,
    host_id: Option<&str>,
    ws_url: &str,
) -> Result<Option<FleetPeerRecord>> {
    if let Some(id) = req_id.map(str::trim).filter(|s| !s.is_empty()) {
        if !is_valid_host_id(id) {
            bail!("invalid peer id");
        }
        let q = format!("SELECT {SELECT_PEER_COLS} FROM fleet_peers WHERE id = ? LIMIT 1");
        if let Some(row) = sqlx::query(&q).bind(id).fetch_optional(&mut *tx).await? {
            return Ok(Some(row_to_peer(&row)));
        }
    }
    if let Some(hid) = host_id {
        let q = format!("SELECT {SELECT_PEER_COLS} FROM fleet_peers WHERE host_id = ? LIMIT 1");
        if let Some(row) = sqlx::query(&q).bind(hid).fetch_optional(&mut *tx).await? {
            return Ok(Some(row_to_peer(&row)));
        }
    }
    let q = format!(
        "SELECT {SELECT_PEER_COLS} FROM fleet_peers WHERE LOWER(ws_url) = LOWER(?) LIMIT 1"
    );
    Ok(sqlx::query(&q)
        .bind(ws_url)
        .fetch_optional(&mut *tx)
        .await?
        .as_ref()
        .map(row_to_peer))
}

/// Updates a peer's observed `host_id` / `tailnet_dns_name` after a successful `/healthz` probe.
pub async fn update_peer_observed_identity(
    pool: &SqlitePool,
    peer_id: &str,
    host_id: Option<&str>,
    tailnet_dns_name: Option<&str>,
) -> Result<()> {
    let valid_hid = host_id
        .map(str::trim)
        .filter(|s| !s.is_empty() && is_valid_host_id(s));
    let valid_dns = sanitize_optional_dns(tailnet_dns_name).ok().flatten();
    if valid_hid.is_none() && valid_dns.is_none() {
        return Ok(());
    }
    sqlx::query(
        "UPDATE fleet_peers
         SET host_id = COALESCE(?, host_id), tailnet_dns_name = COALESCE(?, tailnet_dns_name)
         WHERE id = ?",
    )
    .bind(valid_hid)
    .bind(valid_dns)
    .bind(peer_id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Removes a trusted fleet peer by ID.
pub async fn delete_fleet_peer(pool: &SqlitePool, id: &str) -> Result<bool> {
    let res = sqlx::query("DELETE FROM fleet_peers WHERE id = ?")
        .bind(id.trim())
        .execute(pool)
        .await?;
    Ok(res.rows_affected() > 0)
}
