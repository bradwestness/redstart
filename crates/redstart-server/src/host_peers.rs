use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{RwLock, Semaphore};

use crate::homelab_telemetry::{TailnetPeerEntry, collect_tailnet_peers};
pub use crate::host_bookmarks::{
    SavedHostBookmark, UpsertSavedHostRequest, delete_saved_host, list_saved_hosts,
    migrate_saved_hosts_table, normalize_host_bookmark_urls, upsert_saved_host,
};
use crate::host_identity::HostIdentity;

const MAX_PROBED_PEERS: usize = 24;
const MAX_CONCURRENT_PROBES: usize = 6;
const PROBE_TIMEOUT: Duration = Duration::from_millis(1500);
const MAX_HEALTHZ_BODY_BYTES: usize = 8 * 1024;
const DISCOVERY_CACHE_TTL: Duration = Duration::from_secs(20);

/// A live sibling `redstart-server` host discovered over the local Tailscale tailnet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredTailnetHost {
    pub host_name: String,
    pub dns_name: String,
    pub os: String,
    pub web_url: String,
    pub ws_url: String,
    pub auth_required: bool,
    pub agent_running: bool,
    pub online: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay: Option<String>,
}

/// Full multi-host overview returned by `GET /api/hosts`.
#[derive(Debug, Clone, Serialize)]
pub struct HostsOverviewResponse {
    pub self_host: SelfHostOverview,
    pub discovered_peers: Vec<DiscoveredTailnetHost>,
    pub saved_hosts: Vec<SavedHostBookmark>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tailnet_name: Option<String>,
    pub tailscale_available: bool,
}

/// Summary of the currently connected `redstart-server` host.
#[derive(Debug, Clone, Serialize)]
pub struct SelfHostOverview {
    pub host_id: String,
    pub host_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tailnet_dns_name: Option<String>,
    pub public_url: String,
    pub web_url: String,
    pub host_os: String,
    pub host_arch: String,
    pub server_version: &'static str,
    pub agent_count: usize,
}

impl SelfHostOverview {
    #[must_use]
    pub fn from_identity(identity: HostIdentity, agent_count: usize) -> Self {
        Self {
            host_id: identity.host_id,
            host_name: identity.host_name,
            tailnet_dns_name: identity.tailnet_dns_name,
            public_url: identity.public_url,
            web_url: identity.web_url,
            host_os: identity.host_os,
            host_arch: identity.host_arch,
            server_version: crate::SERVER_VERSION,
            agent_count,
        }
    }
}

#[derive(Debug, Clone)]
struct CachedPeerDiscovery {
    fetched_at: Instant,
    tailnet_name: Option<String>,
    tailscale_available: bool,
    peers: Vec<DiscoveredTailnetHost>,
}

static PEER_DISCOVERY_CACHE: LazyLock<RwLock<Option<CachedPeerDiscovery>>> =
    LazyLock::new(|| RwLock::new(None));

static PROBE_HTTP_CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    let _ = rustls::crypto::ring::default_provider().install_default();
    reqwest::Client::builder()
        .timeout(PROBE_TIMEOUT)
        .connect_timeout(PROBE_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(format!("redstart-server/{}", crate::SERVER_VERSION))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
});

/// Discovers sibling `redstart-server` hosts on the local Tailscale tailnet using a short TTL cache.
pub async fn discover_tailnet_redstart_hosts(
    force_refresh: bool,
) -> (Option<String>, bool, Vec<DiscoveredTailnetHost>) {
    if !force_refresh {
        let guard = PEER_DISCOVERY_CACHE.read().await;
        if let Some(cached) = guard.as_ref()
            && cached.fetched_at.elapsed() < DISCOVERY_CACHE_TTL
        {
            return (
                cached.tailnet_name.clone(),
                cached.tailscale_available,
                cached.peers.clone(),
            );
        }
    }

    let Ok(snapshot) = collect_tailnet_peers(true, None).await else {
        let mut guard = PEER_DISCOVERY_CACHE.write().await;
        *guard = Some(CachedPeerDiscovery {
            fetched_at: Instant::now(),
            tailnet_name: None,
            tailscale_available: false,
            peers: Vec::new(),
        });
        return (None, false, Vec::new());
    };

    let tailnet_name = snapshot.tailnet_name.clone();
    let self_dns = snapshot
        .self_node
        .as_ref()
        .map(|s| s.dns_name.trim().trim_end_matches('.').to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    let allowed_suffix = resolve_own_tailnet_suffix(tailnet_name.as_deref(), self_dns.as_deref());

    let candidates: Vec<TailnetPeerEntry> = snapshot
        .peers
        .into_iter()
        .filter(|peer| {
            is_probeable_tailnet_peer(peer, self_dns.as_deref(), allowed_suffix.as_deref())
        })
        .take(MAX_PROBED_PEERS)
        .collect();

    let sem = Arc::new(Semaphore::new(MAX_CONCURRENT_PROBES));
    let mut handles = Vec::with_capacity(candidates.len());
    for peer in candidates {
        let permit_sem = Arc::clone(&sem);
        handles.push(tokio::spawn(async move {
            let Ok(_permit) = permit_sem.acquire_owned().await else {
                return None;
            };
            probe_peer_for_redstart(&peer).await
        }));
    }

    let mut discovered = Vec::new();
    for handle in handles {
        if let Ok(Some(found)) = handle.await {
            discovered.push(found);
        }
    }
    discovered.sort_by(|a, b| {
        a.host_name
            .to_ascii_lowercase()
            .cmp(&b.host_name.to_ascii_lowercase())
    });

    let mut guard = PEER_DISCOVERY_CACHE.write().await;
    *guard = Some(CachedPeerDiscovery {
        fetched_at: Instant::now(),
        tailnet_name: tailnet_name.clone(),
        tailscale_available: true,
        peers: discovered.clone(),
    });
    (tailnet_name, true, discovered)
}

fn resolve_own_tailnet_suffix(
    tailnet_name: Option<&str>,
    self_dns: Option<&str>,
) -> Option<String> {
    if let Some(raw) = tailnet_name {
        let cleaned = raw.trim().trim_end_matches('.').to_ascii_lowercase();
        if is_valid_ts_net_suffix(&cleaned) {
            return Some(cleaned);
        }
    }
    let self_clean = self_dns?.trim().trim_end_matches('.').to_ascii_lowercase();
    let (host_label, suffix) = self_clean.split_once('.')?;
    if is_valid_dns_label(host_label) && is_valid_ts_net_suffix(suffix) {
        Some(suffix.to_owned())
    } else {
        None
    }
}

fn is_valid_ts_net_suffix(suffix: &str) -> bool {
    let Some(tailnet_label) = suffix.strip_suffix(".ts.net") else {
        return false;
    };
    !tailnet_label.contains('.') && is_valid_dns_label(tailnet_label)
}

fn is_valid_dns_label(label: &str) -> bool {
    let bytes = label.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 63
        && bytes[0].is_ascii_alphanumeric()
        && bytes[bytes.len() - 1].is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'-')
}

fn is_probeable_tailnet_peer(
    peer: &TailnetPeerEntry,
    self_dns: Option<&str>,
    allowed_suffix: Option<&str>,
) -> bool {
    if !peer.online {
        return false;
    }
    let os_lower = peer.os.to_ascii_lowercase();
    if matches!(os_lower.as_str(), "android" | "ios" | "tvos") {
        return false;
    }
    let dns = peer.dns_name.trim().trim_end_matches('.');
    if !is_safe_tailnet_dns_name(dns) {
        return false;
    }
    let dns_lower = dns.to_ascii_lowercase();
    if self_dns.is_some_and(|s| {
        s.trim()
            .trim_end_matches('.')
            .eq_ignore_ascii_case(&dns_lower)
    }) {
        return false;
    }
    let Some(suffix) = allowed_suffix
        .map(|s| s.trim().trim_end_matches('.').to_ascii_lowercase())
        .filter(|s| is_valid_ts_net_suffix(s))
    else {
        // Fail closed when our own tailnet suffix cannot be determined so we never probe
        // shared-in nodes from external third-party tailnets.
        return false;
    };
    let dot_suffix = format!(".{suffix}");
    let Some(host_label) = dns_lower.strip_suffix(&dot_suffix) else {
        return false;
    };
    !host_label.contains('.') && is_valid_dns_label(host_label)
}

fn is_safe_tailnet_dns_name(dns: &str) -> bool {
    !dns.is_empty() && dns.len() <= 253 && dns.split('.').all(is_valid_dns_label)
}

async fn probe_peer_for_redstart(peer: &TailnetPeerEntry) -> Option<DiscoveredTailnetHost> {
    let dns = peer.dns_name.trim().trim_end_matches('.');
    let endpoints = [
        (
            format!("https://{dns}:8444/healthz"),
            format!("https://{dns}:8444/"),
            format!("wss://{dns}:8444/acp"),
        ),
        (
            format!("https://{dns}/acp/healthz"),
            format!("https://{dns}/acp/ui"),
            format!("wss://{dns}/acp"),
        ),
    ];

    for (health_url, web_url, ws_url) in endpoints {
        if let Some((auth_required, agent_running)) = probe_healthz_endpoint(&health_url).await {
            let name = if peer.host_name.trim().is_empty() {
                dns.split('.').next().unwrap_or(dns).to_owned()
            } else {
                peer.host_name.trim().to_owned()
            };
            return Some(DiscoveredTailnetHost {
                host_name: name,
                dns_name: dns.to_owned(),
                os: peer.os.clone(),
                web_url,
                ws_url,
                auth_required,
                agent_running,
                online: peer.online,
                relay: peer.relay.clone(),
            });
        }
    }
    None
}

async fn probe_healthz_endpoint(url: &str) -> Option<(bool, bool)> {
    let mut resp = PROBE_HTTP_CLIENT.get(url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    if resp
        .content_length()
        .is_some_and(|len| len > MAX_HEALTHZ_BODY_BYTES as u64)
    {
        return None;
    }
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await.ok()? {
        if body.len().saturating_add(chunk.len()) > MAX_HEALTHZ_BODY_BYTES {
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    parse_probe_healthz_json(&body)
}

/// Parses a `/healthz` response body and confirms it belongs to a `redstart-server` instance.
#[must_use]
pub fn parse_probe_healthz_json(body: &[u8]) -> Option<(bool, bool)> {
    let val: Value = serde_json::from_slice(body).ok()?;
    let obj = val.as_object()?;
    if obj.get("status").and_then(Value::as_str) != Some("ok") {
        return None;
    }
    let is_redstart = obj.get("service").and_then(Value::as_str) == Some("redstart-server")
        || obj.get("agent_running").and_then(Value::as_bool).is_some();
    if !is_redstart {
        return None;
    }
    let agent_running = obj
        .get("agent_running")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let auth_required = obj
        .get("auth_required")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    Some((auth_required, agent_running))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_probe_healthz_and_peer_filtering() {
        assert_eq!(
            parse_probe_healthz_json(
                br#"{"service":"redstart-server","status":"ok","agent_running":true,"auth_required":true}"#
            ),
            Some((true, true))
        );
        assert_eq!(
            parse_probe_healthz_json(br#"{"status":"ok","agent_running":false}"#),
            Some((true, false))
        );
        assert_eq!(parse_probe_healthz_json(br#"{"status":"ok"}"#), None);

        let mobile = TailnetPeerEntry {
            host_name: "pixel".to_owned(),
            dns_name: "pixel.tail123.ts.net".to_owned(),
            tailscale_ips: vec![],
            os: "android".to_owned(),
            online: true,
            active: true,
            exit_node: false,
            exit_node_option: false,
            last_seen: None,
            cur_addr: None,
            relay: None,
        };
        assert!(!is_probeable_tailnet_peer(
            &mobile,
            Some("self.tail123.ts.net"),
            Some("tail123.ts.net")
        ));

        let desktop = TailnetPeerEntry {
            os: "linux".to_owned(),
            host_name: "homelab".to_owned(),
            dns_name: "homelab.tail123.ts.net".to_owned(),
            ..mobile
        };
        assert!(is_probeable_tailnet_peer(
            &desktop,
            Some("self.tail123.ts.net"),
            Some("tail123.ts.net")
        ));
        assert!(!is_probeable_tailnet_peer(
            &desktop,
            Some("homelab.tail123.ts.net"),
            Some("tail123.ts.net")
        ));
        assert!(!is_probeable_tailnet_peer(
            &desktop,
            Some("self.other.ts.net"),
            Some("other.ts.net")
        ));
        // Fail closed when own tailnet suffix is unknown (prevents probing shared-in *.ts.net peers).
        assert!(!is_probeable_tailnet_peer(&desktop, None, None));
        // Reject multi-label subdomains under the tailnet suffix.
        let nested = TailnetPeerEntry {
            dns_name: "a.b.tail123.ts.net".to_owned(),
            ..desktop.clone()
        };
        assert!(!is_probeable_tailnet_peer(
            &nested,
            Some("self.tail123.ts.net"),
            Some("tail123.ts.net")
        ));
    }

    #[test]
    fn derives_own_tailnet_suffix_safely() {
        assert_eq!(
            resolve_own_tailnet_suffix(Some("tail123.ts.net."), None).as_deref(),
            Some("tail123.ts.net")
        );
        // Falls back to self_dns when CurrentTailnet.Name is an email address.
        assert_eq!(
            resolve_own_tailnet_suffix(Some("user@example.com"), Some("box.tail123.ts.net."))
                .as_deref(),
            Some("tail123.ts.net")
        );
        // Fails closed when neither yields a valid .ts.net suffix.
        assert_eq!(
            resolve_own_tailnet_suffix(Some("user@example.com"), None),
            None
        );
        assert_eq!(
            resolve_own_tailnet_suffix(Some("evil.example.com"), Some("box.local")),
            None
        );
    }

    #[tokio::test]
    async fn probe_healthz_enforces_incremental_cap_on_chunked_responses() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server = tokio::spawn(async move {
            // Serve 2 requests: first oversized chunked, second valid chunked.
            for oversized in [true, false] {
                let (mut stream, _) = listener.accept().await.expect("accept");
                let mut req_buf = [0u8; 1024];
                let _ = stream.read(&mut req_buf).await;
                let headers = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
                let _ = stream.write_all(headers.as_bytes()).await;
                if oversized {
                    let chunk = vec![b' '; 4096];
                    for _ in 0..4 {
                        let line = format!("{:x}\r\n", chunk.len());
                        if stream.write_all(line.as_bytes()).await.is_err()
                            || stream.write_all(&chunk).await.is_err()
                            || stream.write_all(b"\r\n").await.is_err()
                        {
                            break;
                        }
                    }
                    let _ = stream.write_all(b"0\r\n\r\n").await;
                } else {
                    let payload = br#"{"service":"redstart-server","status":"ok","agent_running":true,"auth_required":false}"#;
                    let frame = format!("{:x}\r\n", payload.len());
                    let _ = stream.write_all(frame.as_bytes()).await;
                    let _ = stream.write_all(payload).await;
                    let _ = stream.write_all(b"\r\n0\r\n\r\n").await;
                }
                let _ = stream.shutdown().await;
            }
        });

        let url = format!("http://{addr}/healthz");
        assert_eq!(probe_healthz_endpoint(&url).await, None);
        assert_eq!(probe_healthz_endpoint(&url).await, Some((false, true)));
        server.await.expect("server");
    }
}
