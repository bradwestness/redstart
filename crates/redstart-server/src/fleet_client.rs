use std::sync::LazyLock;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::attention::AttentionInboxResponse;
use crate::attention_resolve::{ResolveElicitationInput, ResolvePermissionInput};
use crate::db_types::{ScheduledTask, SearchHit};
use crate::fleet_store::FleetPeerRecord;
use crate::fleet_sync::{FleetSyncBundle, FleetSyncExchangeResponse};
use crate::fleet_wol::{WolDispatchRequest, WolDispatchResponse};
use crate::host_bookmarks::normalize_host_bookmark_urls;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(8);
const UPDATE_REQUEST_TIMEOUT: Duration = Duration::from_secs(35);
const MAX_PEER_RESPONSE_BYTES: usize = 512 * 1024;

static PEER_HTTP_CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    let _ = rustls::crypto::ring::default_provider().install_default();
    reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(DEFAULT_REQUEST_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!("redstart-fleet/", env!("CARGO_PKG_VERSION")))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
});

/// Snapshot of a sibling host's `/healthz` response.
#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct PeerHealthPayload {
    #[serde(default)]
    pub service: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub agent_running: bool,
    #[serde(default)]
    pub auth_required: bool,
    #[serde(default)]
    pub connected_clients: usize,
    #[serde(default)]
    pub agents: Vec<String>,
    #[serde(default)]
    pub server_version: Option<String>,
    #[serde(default)]
    pub capabilities: Option<Vec<String>>,
    #[serde(default)]
    pub host_os: Option<String>,
    #[serde(default)]
    pub host_id: Option<String>,
    #[serde(default)]
    pub host_name: Option<String>,
    #[serde(default)]
    pub tailnet_dns_name: Option<String>,
}

/// Minimal subset of a peer's `/host/stats` telemetry.
#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct PeerStatsPayload {
    #[serde(default)]
    pub os: String,
    #[serde(default)]
    pub arch: String,
    #[serde(default)]
    pub cpu_cores: usize,
    #[serde(default)]
    pub cpu_usage_pct: Option<f64>,
    #[serde(default)]
    pub load_avg: Option<[f64; 3]>,
    #[serde(default)]
    pub mem_used_mb: Option<u64>,
    #[serde(default)]
    pub mem_total_mb: Option<u64>,
    #[serde(default)]
    pub gpu: Option<PeerGpuSummary>,
    #[serde(default)]
    pub gpus: Vec<PeerGpuSummary>,
    #[serde(default)]
    pub running_agents: Vec<String>,
}

#[derive(Debug, Clone, Default, serde::Deserialize, Serialize)]
pub struct PeerGpuSummary {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub temp_c: Option<u32>,
    #[serde(default)]
    pub util_pct: Option<u32>,
    #[serde(default)]
    pub mem_used_mb: Option<u64>,
    #[serde(default)]
    pub mem_total_mb: Option<u64>,
}

#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct PeerUpdateCheckPayload {
    #[serde(default)]
    pub current_version: String,
    #[serde(default)]
    pub latest_version: Option<String>,
    #[serde(default)]
    pub update_available: bool,
    #[serde(default)]
    pub asset_available: bool,
    #[serde(default)]
    pub eligible: bool,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(untagged)]
enum PeerActiveTurnsPayload {
    List(Vec<Value>),
    Envelope {
        #[serde(default)]
        active_turns: Vec<Value>,
    },
}

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(untagged)]
enum PeerSchedulesPayload {
    List(Vec<ScheduledTask>),
    Envelope {
        #[serde(default)]
        schedules: Vec<ScheduledTask>,
    },
}

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(untagged)]
enum PeerSearchPayload {
    List(Vec<SearchHit>),
    Envelope {
        #[serde(default)]
        hits: Vec<SearchHit>,
    },
}

/// Builds the full HTTP URL for an endpoint on a trusted peer, validating its base URL first.
///
/// Strips any trailing `/ui` web UI suffix from subpath-mounted peer URLs (such as
/// `https://box.tail.ts.net/acp/ui` -> `https://box.tail.ts.net/acp`) so API paths resolve at the
/// peer's mount root instead of returning 404 under `/ui`.
pub fn peer_endpoint_url(peer: &FleetPeerRecord, path_and_query: &str) -> Result<String> {
    let (web_url, _) = normalize_host_bookmark_urls(&peer.web_url)?;
    let trimmed = web_url.trim_end_matches('/');
    let base = if let Some((scheme, rest)) = trimmed.split_once("://")
        && let Some((authority, path)) = rest.split_once('/')
        && let Some(api_path) = format!("/{path}").strip_suffix("/ui")
    {
        format!("{scheme}://{authority}{api_path}")
    } else {
        trimmed.to_owned()
    };
    let suffix = if path_and_query.starts_with('/') {
        path_and_query.to_owned()
    } else {
        format!("/{path_and_query}")
    };
    Ok(format!("{base}{suffix}"))
}

pub(crate) fn peer_http_client() -> &'static reqwest::Client {
    &PEER_HTTP_CLIENT
}

pub(crate) fn peer_headers(
    peer: &FleetPeerRecord,
    self_host_id: Option<&str>,
) -> Result<HeaderMap> {
    let mut headers = HeaderMap::new();
    if let Some(tok) = peer
        .token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let val = HeaderValue::from_str(&format!("Bearer {tok}"))
            .context("invalid peer bearer token header")?;
        headers.insert(AUTHORIZATION, val);
    }
    if let Some(hid) = self_host_id.map(str::trim).filter(|s| !s.is_empty())
        && let Ok(val) = HeaderValue::from_str(hid)
    {
        headers.insert("x-redstart-peer-id", val);
    }
    Ok(headers)
}

pub(crate) async fn read_bounded_bytes(
    mut resp: reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    while let Some(chunk) = resp.chunk().await.context("reading peer response chunk")? {
        if buf.len().saturating_add(chunk.len()) > max_bytes {
            bail!("peer response exceeded {max_bytes} byte limit");
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

/// Sends an authenticated `GET` request to a trusted sibling Redstart peer and parses JSON.
pub async fn peer_get_json<T: DeserializeOwned>(
    peer: &FleetPeerRecord,
    path_and_query: &str,
    self_host_id: Option<&str>,
) -> Result<T> {
    let url = peer_endpoint_url(peer, path_and_query)?;
    let headers = peer_headers(peer, self_host_id)?;
    let resp = PEER_HTTP_CLIENT
        .get(&url)
        .headers(headers)
        .send()
        .await
        .with_context(|| format!("GET {url} failed"))?;
    let status = resp.status();
    let bytes = read_bounded_bytes(resp, MAX_PEER_RESPONSE_BYTES).await?;
    if !status.is_success() {
        let preview = String::from_utf8_lossy(&bytes);
        bail!(
            "peer '{}' returned HTTP {}: {}",
            peer.name,
            status.as_u16(),
            preview.chars().take(180).collect::<String>()
        );
    }
    serde_json::from_slice(&bytes)
        .with_context(|| format!("decoding JSON from peer '{}' ({path_and_query})", peer.name))
}

/// Sends an authenticated `POST` JSON request to a trusted sibling Redstart peer.
pub async fn peer_post_json<B: Serialize, T: DeserializeOwned>(
    peer: &FleetPeerRecord,
    path_and_query: &str,
    body: &B,
    self_host_id: Option<&str>,
    timeout_override: Option<Duration>,
) -> Result<(u16, T)> {
    let url = peer_endpoint_url(peer, path_and_query)?;
    let mut headers = peer_headers(peer, self_host_id)?;
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    let mut req = PEER_HTTP_CLIENT.post(&url).headers(headers).json(body);
    if let Some(timeout) = timeout_override {
        req = req.timeout(timeout);
    }
    let resp = req
        .send()
        .await
        .with_context(|| format!("POST {url} failed"))?;
    let status = resp.status();
    let bytes = read_bounded_bytes(resp, MAX_PEER_RESPONSE_BYTES).await?;
    if !status.is_success() {
        let preview = String::from_utf8_lossy(&bytes);
        bail!(
            "peer '{}' returned HTTP {}: {}",
            peer.name,
            status.as_u16(),
            preview.chars().take(200).collect::<String>()
        );
    }
    let parsed: T = serde_json::from_slice(&bytes)
        .with_context(|| format!("decoding JSON from peer '{}' ({path_and_query})", peer.name))?;
    Ok((status.as_u16(), parsed))
}

/// Probes `/healthz` on a trusted peer and returns `(health, latency_ms)`.
pub async fn probe_peer_health(
    peer: &FleetPeerRecord,
    self_host_id: Option<&str>,
) -> Result<(PeerHealthPayload, u64)> {
    let started = Instant::now();
    let health: PeerHealthPayload = peer_get_json(peer, "/healthz", self_host_id).await?;
    if health.status != "ok" || health.service != "redstart-server" {
        bail!(
            "peer '{}' healthz is not a valid redstart-server",
            peer.name
        );
    }
    let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    Ok((health, latency_ms))
}

/// Fetches `/host/stats` on a trusted peer.
pub async fn fetch_peer_stats(
    peer: &FleetPeerRecord,
    self_host_id: Option<&str>,
) -> Result<PeerStatsPayload> {
    peer_get_json(peer, "/host/stats", self_host_id).await
}

/// Fetches active turn count from `/api/active-turns` on a trusted peer.
pub async fn fetch_peer_active_turn_count(
    peer: &FleetPeerRecord,
    self_host_id: Option<&str>,
) -> Result<usize> {
    let payload: PeerActiveTurnsPayload =
        peer_get_json(peer, "/api/active-turns", self_host_id).await?;
    Ok(match payload {
        PeerActiveTurnsPayload::List(v) | PeerActiveTurnsPayload::Envelope { active_turns: v } => {
            v.len()
        }
    })
}

/// Checks for available server updates on a trusted peer via `/api/server/update/check`.
pub async fn fetch_peer_update_check(
    peer: &FleetPeerRecord,
    self_host_id: Option<&str>,
) -> Result<PeerUpdateCheckPayload> {
    peer_get_json(peer, "/api/server/update/check", self_host_id).await
}

/// Triggers self-update on a trusted peer via `POST /api/server/update`.
pub async fn trigger_peer_update(
    peer: &FleetPeerRecord,
    channel: Option<&str>,
    self_host_id: Option<&str>,
) -> Result<(u16, Value)> {
    let body = serde_json::json!({ "channel": channel });
    peer_post_json(
        peer,
        "/api/server/update",
        &body,
        self_host_id,
        Some(UPDATE_REQUEST_TIMEOUT),
    )
    .await
}

/// Fetches the pending attention inbox from a trusted peer.
pub async fn fetch_peer_attention(
    peer: &FleetPeerRecord,
    self_host_id: Option<&str>,
) -> Result<AttentionInboxResponse> {
    peer_get_json(peer, "/api/attention", self_host_id).await
}

/// Resolves a permission request on a trusted peer.
pub async fn resolve_peer_permission(
    peer: &FleetPeerRecord,
    input: &ResolvePermissionInput,
    self_host_id: Option<&str>,
) -> Result<Value> {
    let (_status, val) =
        peer_post_json(peer, "/api/attention/permission", input, self_host_id, None).await?;
    Ok(val)
}

/// Resolves an elicitation request on a trusted peer.
pub async fn resolve_peer_elicitation(
    peer: &FleetPeerRecord,
    input: &ResolveElicitationInput,
    self_host_id: Option<&str>,
) -> Result<Value> {
    let (_status, val) = peer_post_json(
        peer,
        "/api/attention/elicitation",
        input,
        self_host_id,
        None,
    )
    .await?;
    Ok(val)
}

/// Marks a session (or all sessions when `session_id` is `None`) as read on a trusted peer.
pub async fn mark_peer_read(
    peer: &FleetPeerRecord,
    session_id: Option<&str>,
    self_host_id: Option<&str>,
) -> Result<Value> {
    let path = match session_id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(sid) => format!("/api/attention/{}/read", encode_uri_segment(sid)),
        None => "/api/attention/mark-all-read".to_owned(),
    };
    let (_status, val) =
        peer_post_json(peer, &path, &serde_json::json!({}), self_host_id, None).await?;
    Ok(val)
}

/// Fetches recurring cron schedules from a trusted peer.
pub async fn fetch_peer_schedules(
    peer: &FleetPeerRecord,
    self_host_id: Option<&str>,
) -> Result<Vec<ScheduledTask>> {
    let payload: PeerSchedulesPayload = peer_get_json(peer, "/api/schedules", self_host_id).await?;
    Ok(match payload {
        PeerSchedulesPayload::List(v) | PeerSchedulesPayload::Envelope { schedules: v } => v,
    })
}

/// Triggers an immediate run of a scheduled task on a trusted peer.
pub async fn run_peer_schedule(
    peer: &FleetPeerRecord,
    schedule_id: &str,
    self_host_id: Option<&str>,
) -> Result<Value> {
    let path = format!("/api/schedules/{}/run", encode_uri_segment(schedule_id));
    let (_status, val) =
        peer_post_json(peer, &path, &serde_json::json!({}), self_host_id, None).await?;
    Ok(val)
}

/// Updates/toggles a scheduled task on a trusted peer via `POST /api/schedules`.
pub async fn upsert_peer_schedule(
    peer: &FleetPeerRecord,
    task: &ScheduledTask,
    enabled: bool,
    self_host_id: Option<&str>,
) -> Result<Value> {
    let body = serde_json::json!({
        "id": task.id,
        "name": task.name,
        "prompt": task.prompt,
        "cron_expr": task.cron_expr,
        "agent_id": task.agent_id,
        "cwd": task.cwd,
        "reuse_session": task.reuse_session,
        "enabled": enabled,
    });
    let (_status, val) = peer_post_json(peer, "/api/schedules", &body, self_host_id, None).await?;
    Ok(val)
}

/// Runs FTS5 session transcript search on a trusted peer.
pub async fn search_peer_sessions(
    peer: &FleetPeerRecord,
    query: &str,
    limit: usize,
    self_host_id: Option<&str>,
) -> Result<Vec<SearchHit>> {
    let path = format!(
        "/api/search?q={}&limit={}",
        encode_uri_segment(query),
        limit.clamp(1, 50)
    );
    let payload: PeerSearchPayload = peer_get_json(peer, &path, self_host_id).await?;
    Ok(match payload {
        PeerSearchPayload::List(v) | PeerSearchPayload::Envelope { hits: v } => v,
    })
}

/// Relays a Wake-on-LAN request through an online sibling peer on the target's LAN.
pub async fn relay_wol_via_peer(
    relay_peer: &FleetPeerRecord,
    mac_address: &str,
    broadcast: Option<&str>,
    self_host_id: Option<&str>,
) -> Result<WolDispatchResponse> {
    let req = WolDispatchRequest {
        mac_address: mac_address.to_owned(),
        broadcast: broadcast.map(str::to_owned),
    };
    let (_status, mut resp): (u16, WolDispatchResponse) =
        peer_post_json(relay_peer, "/api/fleet/wol", &req, self_host_id, None).await?;
    resp.relayed_via = Some(relay_peer.name.clone());
    Ok(resp)
}

/// Performs bidirectional LWW state sync exchange with a trusted sibling peer.
pub async fn exchange_peer_sync(
    peer: &FleetPeerRecord,
    local_bundle: &FleetSyncBundle,
    self_host_id: Option<&str>,
) -> Result<FleetSyncExchangeResponse> {
    let (_status, resp) = peer_post_json(
        peer,
        "/api/fleet/sync/exchange",
        local_bundle,
        self_host_id,
        None,
    )
    .await?;
    Ok(resp)
}

/// Minimal RFC 3986 percent-encoder for single path/query segments.
pub(crate) fn encode_uri_segment(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "%{b:02X}");
        }
    }
    out
}
