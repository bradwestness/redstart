use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, RwLock};

use anyhow::Result;
use sqlx::{Row, SqlitePool};

use crate::mcp_hub_store::list_mcp_hub_servers;
use crate::mcp_hub_types::HubInjectableServer;

#[derive(Default)]
struct HubAttachSnapshot {
    servers: Vec<HubInjectableServer>,
    remote_servers: Vec<HubInjectableServer>,
    session_attachments: HashMap<String, HashSet<String>>,
    schedule_attachments: HashMap<String, HashSet<String>>,
}

static HUB_ATTACH_CACHE: LazyLock<RwLock<HubAttachSnapshot>> =
    LazyLock::new(|| RwLock::new(HubAttachSnapshot::default()));

static CACHE_REFRESH_LOCK: LazyLock<tokio::sync::Mutex<()>> =
    LazyLock::new(|| tokio::sync::Mutex::new(()));

/// Returns the hub MCP servers eligible for injection into a session (never exposes credentials).
#[must_use]
pub fn snapshot_injectable_hub_servers(session_id: Option<&str>) -> Vec<HubInjectableServer> {
    let guard = HUB_ATTACH_CACHE
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let scoped = session_id.and_then(|sid| guard.session_attachments.get(sid));
    merge_injectable_snapshot(&guard.servers, &guard.remote_servers, scoped)
}

/// Returns the hub MCP servers explicitly attached to a scheduled task ID (plus default-attached).
#[must_use]
pub fn snapshot_schedule_hub_servers(schedule_id: &str) -> Vec<HubInjectableServer> {
    let guard = HUB_ATTACH_CACHE
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let scoped = guard.schedule_attachments.get(schedule_id);
    merge_injectable_snapshot(&guard.servers, &guard.remote_servers, scoped)
}

fn merge_injectable_snapshot(
    local: &[HubInjectableServer],
    remote: &[HubInjectableServer],
    scoped: Option<&HashSet<String>>,
) -> Vec<HubInjectableServer> {
    let mut seen: HashSet<&str> = HashSet::with_capacity(local.len() + remote.len());
    let mut out = Vec::with_capacity(local.len() + remote.len());
    for s in local {
        seen.insert(s.id.as_str());
        if s.attach_default || scoped.is_some_and(|set| set.contains(&s.id)) {
            out.push(s.clone());
        }
    }
    for r in remote {
        if seen.contains(r.id.as_str()) {
            continue;
        }
        if r.attach_default || scoped.is_some_and(|set| set.contains(&r.id)) {
            out.push(r.clone());
        }
    }
    out
}

/// Replaces only the mesh-discovered remote shared MCP servers in `HUB_ATTACH_CACHE`.
pub fn replace_remote_hub_servers(remote_servers: Vec<HubInjectableServer>) {
    let mut guard = HUB_ATTACH_CACHE
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.remote_servers = remote_servers;
}

/// Clears the global injection cache (useful in isolated tests).
pub fn clear_hub_attach_cache() {
    replace_hub_attach_snapshot(HubAttachSnapshot::default());
}

fn replace_hub_attach_snapshot(snapshot: HubAttachSnapshot) {
    let mut guard = HUB_ATTACH_CACHE
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *guard = snapshot;
}

/// Refreshes the in-memory injection cache from SQLite in strict serial order.
pub async fn refresh_hub_attach_cache(pool: &SqlitePool) -> Result<()> {
    let _guard = CACHE_REFRESH_LOCK.lock().await;
    let records = list_mcp_hub_servers(pool).await?;
    let servers: Vec<HubInjectableServer> = records
        .into_iter()
        .filter(|r| {
            r.enabled
                && match r.auth_mode.as_str() {
                    "oauth2" => r.access_token.as_deref().is_some_and(|t| !t.is_empty()),
                    "bearer" => r.bearer_token.as_deref().is_some_and(|t| !t.is_empty()),
                    _ => true,
                }
        })
        .map(|r| HubInjectableServer {
            id: r.id,
            name: r.name,
            transport: r.transport,
            stdio_command: r.stdio_command,
            stdio_args: r.stdio_args,
            attach_default: r.attach_default,
        })
        .collect();

    let rows = sqlx::query("SELECT scope_kind, scope_id, server_id FROM mcp_hub_attachments")
        .fetch_all(pool)
        .await?;
    let mut session_attachments: HashMap<String, HashSet<String>> = HashMap::new();
    let mut schedule_attachments: HashMap<String, HashSet<String>> = HashMap::new();
    for row in rows {
        let kind: String = row.get("scope_kind");
        let scope_id: String = row.get("scope_id");
        let server_id: String = row.get("server_id");
        if kind == "schedule" {
            schedule_attachments
                .entry(scope_id)
                .or_default()
                .insert(server_id);
        } else {
            session_attachments
                .entry(scope_id)
                .or_default()
                .insert(server_id);
        }
    }
    let mut guard = HUB_ATTACH_CACHE
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.servers = servers;
    guard.session_attachments = session_attachments;
    guard.schedule_attachments = schedule_attachments;
    Ok(())
}
