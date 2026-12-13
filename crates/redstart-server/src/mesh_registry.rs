//! Auto-discovered Tailscale Host Mesh registry.
//!
//! Periodically probes eligible same-tailnet Redstart hosts over HTTPS without static bearer
//! tokens, verifies their `/api/host/manifest`, and merges them with manual `fleet_peers`
//! overrides (where manual rows win on display name, `WoL` config, tokens, and `enabled: false`
//! mutes).

use std::sync::{Arc, LazyLock, Mutex as StdMutex};
use std::time::{Duration, Instant};

use futures_util::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex as AsyncMutex, watch};
use tokio::task::JoinHandle;
use tracing::debug;

use crate::auth::{TailscaleAuthConfig, TailscaleAuthMode};
use crate::fleet_store::FleetPeerRecord;
use crate::homelab_telemetry::{TailnetPeerEntry, collect_tailnet_peers};
use crate::host_identity::current_host_identity;
use crate::host_manifest::HostManifestResponse;
use crate::host_peers::{
    is_probeable_tailnet_peer, parse_probe_healthz_json, resolve_own_tailnet_suffix,
};
pub use crate::mesh_registry_world::MeshSnapshot;
use crate::mesh_registry_world::{MeshRegistryWorld, disambiguate_and_sort_mesh_peers};

const MESH_REFRESH_INTERVAL: Duration = Duration::from_secs(60);
const MESH_CACHE_TTL: Duration = Duration::from_secs(30);
const MESH_PROBE_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_MESH_PROBED_PEERS: usize = 24;
const MAX_MESH_CONCURRENCY: usize = 6;
const MAX_MANIFEST_BYTES: usize = 128 * 1024;
const MAX_HEALTHZ_BYTES: usize = 8 * 1024;

static MESH_HTTP_CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    crate::install_rustls_provider();
    reqwest::Client::builder()
        .connect_timeout(Duration::from_millis(1500))
        .timeout(MESH_PROBE_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
});

/// Origin of an effective fleet peer entry.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PeerSource {
    #[default]
    Manual,
    TailscaleMesh,
}

/// Verified sibling Redstart host discovered over the Tailscale mesh.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerifiedMeshPeer {
    pub host_id: String,
    pub host_name: String,
    pub dns_name: String,
    pub web_url: String,
    pub ws_url: String,
    pub os: String,
    pub arch: String,
    pub role: String,
    pub tags: Vec<String>,
    pub tailscale_auth: bool,
    pub discovered_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub manifest: Option<HostManifestResponse>,
}

impl VerifiedMeshPeer {
    /// Converts this verified mesh peer into a zero-token `FleetPeerRecord` usable by
    /// `fleet_client`, `fleet_aggregate`, and `fleet_health`.
    #[must_use]
    pub fn to_fleet_peer_record(&self) -> FleetPeerRecord {
        FleetPeerRecord {
            id: format!("mesh-{}", self.host_id),
            name: self.host_name.clone(),
            web_url: self.web_url.clone(),
            ws_url: self.ws_url.clone(),
            host_id: Some(self.host_id.clone()),
            tailnet_dns_name: Some(self.dns_name.clone()),
            token: None,
            mac_address: None,
            wol_broadcast: None,
            enabled: true,
            created_at: self.discovered_at,
            updated_at: self.discovered_at,
            source: PeerSource::TailscaleMesh,
            role: Some(self.role.clone()),
            tailscale_tags: self.tags.clone(),
        }
    }
}

/// Shared handle to the live Tailscale mesh registry stored on `RouterState`.
#[derive(Clone)]
pub struct MeshRegistry {
    auth_cfg: TailscaleAuthConfig,
    world: Arc<StdMutex<MeshRegistryWorld>>,
    snapshot_tx: Arc<watch::Sender<Arc<MeshSnapshot>>>,
    snapshot_rx: watch::Receiver<Arc<MeshSnapshot>>,
    refresh_gate: Arc<AsyncMutex<()>>,
}

/// Drop guard aborting the background mesh refresh task on router shutdown.
pub(crate) struct MeshRefreshHandle {
    task: Option<JoinHandle<()>>,
}
impl MeshRefreshHandle {
    pub(crate) const fn inert() -> Self {
        Self { task: None }
    }
}

#[must_use]
pub fn now_epoch_secs() -> i64 {
    i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
    )
    .unwrap_or(0)
}

pub(crate) fn generate_peer_id() -> anyhow::Result<String> {
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("random peer id failed: {e}"))?;
    let mut out = String::from("peer-");
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

impl Drop for MeshRefreshHandle {
    fn drop(&mut self) {
        if let Some(handle) = self.task.take() {
            handle.abort();
        }
    }
}

impl MeshRegistry {
    #[must_use]
    pub fn new(auth_cfg: TailscaleAuthConfig) -> Self {
        let (world, initial_snap) = MeshRegistryWorld::new();
        let (snapshot_tx, snapshot_rx) = watch::channel(initial_snap);
        Self {
            auth_cfg,
            world: Arc::new(StdMutex::new(world)),
            snapshot_tx: Arc::new(snapshot_tx),
            snapshot_rx,
            refresh_gate: Arc::new(AsyncMutex::new(())),
        }
    }

    /// Returns the latest immutable atomic mesh snapshot without acquiring any lock.
    #[must_use]
    pub fn snapshot(&self) -> Arc<MeshSnapshot> {
        self.snapshot_rx.borrow().clone()
    }

    /// Subscribes to atomic mesh peer snapshot updates published on every refresh.
    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<Arc<MeshSnapshot>> {
        self.snapshot_rx.clone()
    }

    fn commit_snapshot(&self, peers: Vec<VerifiedMeshPeer>, now: Instant) -> Vec<VerifiedMeshPeer> {
        let mut world = self
            .world
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let snap = world.commit_peers(peers, now);
        self.snapshot_tx.send_replace(Arc::clone(&snap));
        snap.peers.clone()
    }

    /// Spawns a periodic background refresh loop when Tailscale auth is not disabled.
    #[must_use]
    pub(crate) fn start_background_refresh(
        &self,
        db: Arc<tokio::sync::OnceCell<crate::db::ServerDb>>,
    ) -> MeshRefreshHandle {
        if self.auth_cfg.mode == TailscaleAuthMode::Off {
            return MeshRefreshHandle { task: None };
        }
        let registry = self.clone();
        let handle = tokio::spawn(async move {
            let mut interval = tokio::time::interval(MESH_REFRESH_INTERVAL);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            // Delay the first live tick slightly so startup is instantaneous.
            interval.tick().await;
            loop {
                let discovered = registry.refresh_now(false).await;
                if let Some(server_db) = crate::server_state::get_or_init_db(&db).await {
                    crate::mcp_hub_mesh::sync_remote_mcp_attach_cache_from_db(
                        server_db.pool(),
                        &discovered,
                    )
                    .await;
                }
                interval.tick().await;
            }
        });
        MeshRefreshHandle { task: Some(handle) }
    }

    /// Returns the currently cached verified mesh peers without blocking on network I/O.
    #[must_use]
    pub fn cached_peers(&self) -> Vec<VerifiedMeshPeer> {
        self.snapshot().peers.clone()
    }

    /// Directly populates verified mesh peers for deterministic unit/integration tests.
    pub fn set_peers_for_test(&self, peers: Vec<VerifiedMeshPeer>) {
        let _ = self.commit_snapshot(peers, Instant::now());
    }

    /// Refreshes verified mesh peers from `tailscale status --json` and sibling `/api/host/manifest`.
    pub async fn refresh_now(&self, force: bool) -> Vec<VerifiedMeshPeer> {
        if self.auth_cfg.mode == TailscaleAuthMode::Off {
            return Vec::new();
        }
        let requested_at = Instant::now();
        if !force {
            let snap = self.snapshot();
            if snap.is_within_ttl(requested_at, MESH_CACHE_TTL) {
                return snap.peers.clone();
            }
        }

        let _guard = self.refresh_gate.lock().await;
        let snap = self.snapshot();
        if snap.satisfies_request(requested_at, Instant::now(), force, MESH_CACHE_TTL) {
            return snap.peers.clone();
        }

        let discovered = self.discover_mesh_peers_live().await;
        self.commit_snapshot(discovered, Instant::now())
    }

    async fn discover_mesh_peers_live(&self) -> Vec<VerifiedMeshPeer> {
        let Ok(snapshot) = collect_tailnet_peers(true, None).await else {
            return Vec::new();
        };
        let self_node = snapshot.self_node.as_ref();
        let self_dns = self_node
            .map(|s| s.dns_name.trim().trim_end_matches('.').to_ascii_lowercase())
            .filter(|s| !s.is_empty());
        let self_user_id = self_node.and_then(|s| s.user_id);
        let allowed_suffix =
            resolve_own_tailnet_suffix(snapshot.tailnet_name.as_deref(), self_dns.as_deref());

        let candidates: Vec<TailnetPeerEntry> = snapshot
            .peers
            .into_iter()
            .filter(|peer| {
                is_mesh_eligible_peer(
                    peer,
                    self_dns.as_deref(),
                    self_user_id,
                    allowed_suffix.as_deref(),
                    &self.auth_cfg,
                )
            })
            .take(MAX_MESH_PROBED_PEERS)
            .collect();

        let self_host_id = Arc::new(current_host_identity().host_id);
        let verified: Vec<VerifiedMeshPeer> = stream::iter(candidates)
            .map(|peer| {
                let sid = Arc::clone(&self_host_id);
                async move { probe_and_verify_mesh_peer(&peer, &sid).await }
            })
            .buffer_unordered(MAX_MESH_CONCURRENCY)
            .filter_map(std::future::ready)
            .collect()
            .await;
        disambiguate_and_sort_mesh_peers(verified)
    }
}

/// Returns `true` if a Tailnet peer is eligible for automatic mesh probing & verification.
#[must_use]
pub fn is_mesh_eligible_peer(
    peer: &TailnetPeerEntry,
    self_dns: Option<&str>,
    self_user_id: Option<i64>,
    allowed_suffix: Option<&str>,
    auth_cfg: &TailscaleAuthConfig,
) -> bool {
    if !is_probeable_tailnet_peer(peer, self_dns, allowed_suffix) {
        return false;
    }
    if !peer.tags.is_empty() {
        return peer.tags.iter().any(|t| {
            auth_cfg
                .trusted_peer_tags
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(t))
        });
    }
    auth_cfg.allow_untagged_same_user_peers
        && self_user_id.is_some()
        && peer.user_id == self_user_id
}

async fn probe_and_verify_mesh_peer(
    peer: &TailnetPeerEntry,
    self_host_id: &str,
) -> Option<VerifiedMeshPeer> {
    let dns = peer.dns_name.trim().trim_end_matches('.');
    let endpoints = [
        (
            format!("https://{dns}:8444/healthz"),
            format!("https://{dns}:8444/api/host/manifest"),
            format!("https://{dns}:8444/"),
            format!("wss://{dns}:8444/acp"),
        ),
        (
            format!("https://{dns}/acp/healthz"),
            format!("https://{dns}/acp/api/host/manifest"),
            format!("https://{dns}/acp/ui"),
            format!("wss://{dns}/acp"),
        ),
        (
            format!("https://{dns}/healthz"),
            format!("https://{dns}/api/host/manifest"),
            format!("https://{dns}/"),
            format!("wss://{dns}/acp"),
        ),
    ];

    for (health_url, manifest_url, fallback_web, fallback_ws) in endpoints {
        let Some(health) = fetch_bounded_bytes(&health_url, MAX_HEALTHZ_BYTES, None).await else {
            continue;
        };
        let Some((_, _, tailscale_auth)) = parse_probe_healthz_json(&health) else {
            continue;
        };
        if !tailscale_auth {
            continue;
        }
        let Some(manifest_bytes) =
            fetch_bounded_bytes(&manifest_url, MAX_MANIFEST_BYTES, Some(self_host_id)).await
        else {
            debug!(dns = %dns, "Redstart peer healthz ok but zero-token manifest rejected");
            continue;
        };
        let Ok(manifest) = serde_json::from_slice::<HostManifestResponse>(&manifest_bytes) else {
            continue;
        };
        if let Some(verified) =
            build_verified_mesh_peer(peer, dns, fallback_web, fallback_ws, self_host_id, manifest)
        {
            return Some(verified);
        }
    }
    None
}

/// Anchors a probed peer's manifest to locally verified `tailscaled` metadata and HTTPS endpoint
/// URLs so untrusted sandbox peers (or spoofed manifests) cannot forge `host_id`, `host_name`,
/// `role`, `tags`, or URLs.
pub(crate) fn build_verified_mesh_peer(
    peer: &TailnetPeerEntry,
    dns: &str,
    fallback_web: String,
    fallback_ws: String,
    self_host_id: &str,
    mut manifest: HostManifestResponse,
) -> Option<VerifiedMeshPeer> {
    let is_sandbox = peer
        .tags
        .iter()
        .any(|t| t.eq_ignore_ascii_case("tag:redstart-sandbox"));
    let role = if is_sandbox {
        "sandbox".to_owned()
    } else {
        "host".to_owned()
    };
    let host_id = if is_sandbox {
        let digest = crate::fleet_transfer::sha256_hex(dns.as_bytes());
        format!("sb-{}", &digest[..12])
    } else {
        let raw_id = manifest.host_id.trim();
        if !redstart_protocol::is_valid_host_id(raw_id) || raw_id.eq_ignore_ascii_case(self_host_id)
        {
            return None;
        }
        raw_id.to_owned()
    };
    let host_name = if is_sandbox {
        // Anchor sandbox display name strictly to the Tailscale coordination-server-uniquified
        // MagicDNS label rather than self-reported `HostName` (`tailscale set --hostname`).
        dns.split('.').next().unwrap_or(dns).to_owned()
    } else {
        crate::host_identity::sanitize_host_name(Some(&manifest.host_name))
            .or_else(|| crate::host_identity::sanitize_host_name(Some(&peer.host_name)))
            .unwrap_or_else(|| dns.split('.').next().unwrap_or(dns).to_owned())
    };
    manifest.host_id.clone_from(&host_id);
    manifest.host_name.clone_from(&host_name);
    manifest.role.clone_from(&role);
    manifest.tailnet_dns_name = Some(dns.to_owned());
    manifest.web_url.clone_from(&fallback_web);
    manifest.ws_url.clone_from(&fallback_ws);
    manifest.tailscale_tags.clone_from(&peer.tags);
    Some(VerifiedMeshPeer {
        host_id,
        host_name,
        dns_name: dns.to_owned(),
        web_url: fallback_web,
        ws_url: fallback_ws,
        os: manifest.os.clone(),
        arch: manifest.arch.clone(),
        role,
        tags: peer.tags.clone(),
        tailscale_auth: true,
        discovered_at: now_epoch_secs(),
        manifest: Some(manifest),
    })
}

async fn fetch_bounded_bytes(
    url: &str,
    max_bytes: usize,
    self_host_id: Option<&str>,
) -> Option<Vec<u8>> {
    let mut req = MESH_HTTP_CLIENT.get(url);
    if let Some(hid) = self_host_id.filter(|s| !s.is_empty()) {
        req = req.header("x-redstart-peer-id", hid);
    }
    let mut resp = req.send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    if resp
        .content_length()
        .is_some_and(|len| len > max_bytes as u64)
    {
        return None;
    }
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await.ok()? {
        if body.len().saturating_add(chunk.len()) > max_bytes {
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    Some(body)
}

pub use crate::mesh_merge::merge_effective_peers;
pub(crate) use crate::mesh_merge::{find_effective_peer, normalize_mesh_lookup_id};
