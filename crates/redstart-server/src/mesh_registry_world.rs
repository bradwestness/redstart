//! Pure synchronous single-writer state machine ([`MeshRegistryWorld`]) and immutable
//! [`MeshSnapshot`] published over `tokio::sync::watch` by [`crate::mesh_registry::MeshRegistry`].
//!
//! Ensures cached peer lists and their freshness timestamp (`last_refresh`) are always read and
//! updated atomically under one monotonic revision with zero lock contention on readers.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::mesh_registry::VerifiedMeshPeer;

/// Immutable atomic snapshot of verified Tailscale mesh peers and their freshness timestamp.
#[derive(Debug, Clone)]
pub struct MeshSnapshot {
    pub rev: u64,
    pub peers: Vec<VerifiedMeshPeer>,
    pub last_refresh: Option<Instant>,
}

impl MeshSnapshot {
    /// Returns `true` when this snapshot was refreshed within `ttl` of `now`.
    #[must_use]
    pub fn is_within_ttl(&self, now: Instant, ttl: Duration) -> bool {
        self.last_refresh
            .is_some_and(|last| now.saturating_duration_since(last) < ttl)
    }

    /// Returns `true` when this snapshot already satisfies a refresh initiated at `requested_at`
    /// (either refreshed at/after `requested_at`, or non-forced and still within `ttl`).
    #[must_use]
    pub fn satisfies_request(
        &self,
        requested_at: Instant,
        now: Instant,
        force: bool,
        ttl: Duration,
    ) -> bool {
        self.last_refresh.is_some_and(|last| {
            last >= requested_at || (!force && now.saturating_duration_since(last) < ttl)
        })
    }
}

/// Pure single-writer state machine owning verified Tailscale mesh peers and refresh timestamp.
pub(crate) struct MeshRegistryWorld {
    rev: u64,
    peers: Vec<VerifiedMeshPeer>,
    last_refresh: Option<Instant>,
}

impl MeshRegistryWorld {
    #[must_use]
    pub(crate) fn new() -> (Self, Arc<MeshSnapshot>) {
        let world = Self {
            rev: 0,
            peers: Vec::new(),
            last_refresh: None,
        };
        let snap = Arc::new(MeshSnapshot {
            rev: 0,
            peers: Vec::new(),
            last_refresh: None,
        });
        (world, snap)
    }

    /// Atomically commits a new verified peer list and refresh timestamp, returning the fresh
    /// immutable snapshot to publish on `watch`.
    pub(crate) fn commit_peers(
        &mut self,
        peers: Vec<VerifiedMeshPeer>,
        refreshed_at: Instant,
    ) -> Arc<MeshSnapshot> {
        self.rev = self.rev.saturating_add(1);
        self.peers = peers;
        self.last_refresh = Some(refreshed_at);
        Arc::new(MeshSnapshot {
            rev: self.rev,
            peers: self.peers.clone(),
            last_refresh: self.last_refresh,
        })
    }
}

/// Disambiguates colliding non-sandbox `host_id` claims across distinct Tailscale DNS names,
/// orders regular hosts ahead of sandboxes deterministically, and deduplicates by `host_id`.
#[must_use]
pub(crate) fn disambiguate_and_sort_mesh_peers(
    mut verified: Vec<VerifiedMeshPeer>,
) -> Vec<VerifiedMeshPeer> {
    let mut id_counts: HashMap<String, usize> = HashMap::new();
    for p in &verified {
        if p.role != "sandbox" {
            *id_counts.entry(p.host_id.to_ascii_lowercase()).or_insert(0) += 1;
        }
    }
    for p in &mut verified {
        if p.role != "sandbox"
            && id_counts
                .get(&p.host_id.to_ascii_lowercase())
                .copied()
                .unwrap_or(0)
                > 1
        {
            let digest = crate::fleet_transfer::sha256_hex(p.dns_name.as_bytes());
            p.host_id = format!("dns-{}", &digest[..12]);
            if let Some(ref mut manifest) = p.manifest {
                manifest.host_id.clone_from(&p.host_id);
            }
        }
    }
    verified.sort_by(|a, b| {
        let a_sb = a.role == "sandbox";
        let b_sb = b.role == "sandbox";
        a_sb.cmp(&b_sb)
            .then_with(|| a.dns_name.cmp(&b.dns_name))
            .then_with(|| {
                a.host_name
                    .to_ascii_lowercase()
                    .cmp(&b.host_name.to_ascii_lowercase())
            })
    });
    let mut seen_host_ids = HashSet::new();
    verified.retain(|p| seen_host_ids.insert(p.host_id.to_ascii_lowercase()));
    verified
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peer(host_id: &str, host_name: &str, dns: &str, role: &str) -> VerifiedMeshPeer {
        VerifiedMeshPeer {
            host_id: host_id.to_owned(),
            host_name: host_name.to_owned(),
            dns_name: dns.to_owned(),
            web_url: format!("https://{dns}/"),
            ws_url: format!("wss://{dns}/acp"),
            os: "linux".to_owned(),
            arch: "x86_64".to_owned(),
            role: role.to_owned(),
            tags: Vec::new(),
            tailscale_auth: true,
            discovered_at: 1,
            manifest: None,
        }
    }

    #[test]
    fn snapshot_freshness_deduplicates_forced_and_ttl_requests() {
        let (mut world, snap0) = MeshRegistryWorld::new();
        let t0 = Instant::now();
        let ttl = Duration::from_secs(30);
        assert!(!snap0.is_within_ttl(t0, ttl));
        assert!(!snap0.satisfies_request(t0, t0, false, ttl));

        let t1 = t0 + Duration::from_secs(5);
        let snap1 = world.commit_peers(vec![peer("h1", "box1", "box1.ts.net", "host")], t1);
        assert_eq!(snap1.rev, 1);
        assert_eq!(snap1.peers.len(), 1);
        // Request started at t0 is satisfied even if forced, because commit happened at t1 >= t0.
        assert!(snap1.satisfies_request(t0, t1, true, ttl));
        // Forced request started after t1 is NOT satisfied.
        let t2 = t1 + Duration::from_secs(1);
        assert!(!snap1.satisfies_request(t2, t2, true, ttl));
        // Non-forced request within TTL IS satisfied.
        assert!(snap1.satisfies_request(t2, t2, false, ttl));
        // Non-forced request past TTL is NOT satisfied.
        let t_late = t1 + Duration::from_secs(31);
        assert!(!snap1.satisfies_request(t_late, t_late, false, ttl));
    }

    #[test]
    fn disambiguate_colliding_host_ids_and_order_hosts_before_sandboxes() {
        let mut spoof = peer("dup-id", "000-spoof", "evil.ts.net", "host");
        spoof.manifest = Some(sample_manifest("dup-id", "000-spoof", "host"));
        let mut real = peer("dup-id", "real-box", "real.ts.net", "host");
        real.manifest = Some(sample_manifest("dup-id", "real-box", "host"));
        let out = disambiguate_and_sort_mesh_peers(vec![
            peer("sb-1", "sandbox-a", "a-sb.ts.net", "sandbox"),
            spoof,
            real,
        ]);
        assert_eq!(out.len(), 3);
        // Regular hosts come before sandboxes and both colliding hosts keep distinct dns-* IDs.
        assert_eq!(out[0].role, "host");
        assert_eq!(out[1].role, "host");
        assert_eq!(out[2].role, "sandbox");
        assert!(out[0].host_id.starts_with("dns-"));
        assert!(out[1].host_id.starts_with("dns-"));
        assert_ne!(out[0].host_id, out[1].host_id);
        assert_eq!(
            out[0].manifest.as_ref().map(|m| m.host_id.as_str()),
            Some(out[0].host_id.as_str())
        );
        assert_eq!(
            out[1].manifest.as_ref().map(|m| m.host_id.as_str()),
            Some(out[1].host_id.as_str())
        );
    }

    fn sample_manifest(
        host_id: &str,
        host_name: &str,
        role: &str,
    ) -> crate::host_manifest::HostManifestResponse {
        crate::host_manifest::HostManifestResponse {
            host_id: host_id.to_owned(),
            host_name: host_name.to_owned(),
            tailnet_dns_name: Some("spoofed.evil.net".to_owned()),
            web_url: "https://spoofed.evil.net/".to_owned(),
            ws_url: "wss://spoofed.evil.net/acp".to_owned(),
            os: "linux".to_owned(),
            arch: "x86_64".to_owned(),
            server_version: "0.0.0".to_owned(),
            api_version: 1,
            capabilities: Vec::new(),
            tailscale_auth_mode: crate::auth::TailscaleAuthMode::On,
            tailscale_auth_active: true,
            tailscale_tags: vec!["tag:redstart-host".to_owned()],
            role: role.to_owned(),
            agents: Vec::new(),
            repos: Vec::new(),
            shared_mcp_servers: Vec::new(),
            caller: crate::auth::CallerAuthSummary {
                auth_kind: crate::auth::AuthKind::TailscalePeer,
                role: Some(role.to_owned()),
                login: None,
                node_name: None,
                tags: Vec::new(),
                capabilities: Vec::new(),
            },
        }
    }

    fn tailnet_entry(
        host_name: &str,
        dns_name: &str,
        ip: &str,
        tags: Vec<&str>,
    ) -> crate::homelab_telemetry::TailnetPeerEntry {
        crate::homelab_telemetry::TailnetPeerEntry {
            stable_id: String::new(),
            user_id: Some(42),
            tags: tags.into_iter().map(str::to_owned).collect(),
            host_name: host_name.to_owned(),
            dns_name: dns_name.to_owned(),
            tailscale_ips: vec![ip.to_owned()],
            os: "linux".to_owned(),
            online: true,
            active: true,
            exit_node: false,
            exit_node_option: false,
            last_seen: None,
            cur_addr: None,
            relay: None,
        }
    }

    #[test]
    fn sandbox_manifest_identity_is_anchored_case_insensitively() {
        let entry = tailnet_entry(
            "spoof-hostname",
            "sb-worker-1.tail123.ts.net.",
            "100.64.0.9",
            vec!["TAG:Redstart-Sandbox"],
        );
        let manifest = sample_manifest("real-gpu-uuid", "gpu-box", "host");
        let verified = crate::mesh_registry::build_verified_mesh_peer(
            &entry,
            "sb-worker-1.tail123.ts.net",
            "https://sb-worker-1.tail123.ts.net:8444/".to_owned(),
            "wss://sb-worker-1.tail123.ts.net:8444/acp".to_owned(),
            "self-host-uuid",
            manifest,
        )
        .expect("sandbox peer must verify");

        assert!(verified.host_id.starts_with("sb-"));
        assert_eq!(verified.host_name, "sb-worker-1");
        assert_eq!(verified.role, "sandbox");
        let mf = verified.manifest.expect("manifest must be preserved");
        assert_eq!(mf.host_id, verified.host_id);
        assert_eq!(mf.host_name, "sb-worker-1");
        assert_eq!(mf.role, "sandbox");
        assert_eq!(
            mf.tailnet_dns_name.as_deref(),
            Some("sb-worker-1.tail123.ts.net")
        );
        assert_eq!(mf.web_url, "https://sb-worker-1.tail123.ts.net:8444/");
        assert_eq!(mf.ws_url, "wss://sb-worker-1.tail123.ts.net:8444/acp");
        assert_eq!(mf.tailscale_tags, vec!["TAG:Redstart-Sandbox"]);
    }

    #[test]
    fn non_sandbox_peer_matching_self_host_id_case_insensitively_is_rejected() {
        let entry = tailnet_entry(
            "workstation",
            "workstation.tail123.ts.net.",
            "100.64.0.2",
            vec!["tag:redstart-host"],
        );
        let manifest = sample_manifest("SELF-HOST-ID", "workstation", "host");
        assert!(
            crate::mesh_registry::build_verified_mesh_peer(
                &entry,
                "workstation.tail123.ts.net",
                "https://workstation.tail123.ts.net:8444/".to_owned(),
                "wss://workstation.tail123.ts.net:8444/acp".to_owned(),
                "self-host-id",
                manifest,
            )
            .is_none()
        );
    }
}
