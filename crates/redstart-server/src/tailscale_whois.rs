//! Local `tailscaled` `WhoIs` and self-node identity resolution with bounded caching.
//!
//! Resolves a caller's Tailscale IP (`100.64.0.0/10` or `fd7a:115c:a1e0::/48`) to its
//! cryptographically verified Tailscale node, user profile, tags, and ACL capability grants
//! (`CapMap["westness.cc/cap/redstart"]`) via `tailscale whois --json`.

use std::collections::HashMap;
use std::net::IpAddr;
use std::pin::Pin;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::sync::{Mutex as AsyncMutex, RwLock, watch};
use tracing::{debug, warn};

use crate::pairing::{cli_stdout_snippet, tailscale_async_command};
use crate::workspace_cmd::run_command_stdout_bounded;

/// Tailscale ACL grant capability key recognized by `redstart-server`.
pub const REDSTART_CAP_KEY: &str = "westness.cc/cap/redstart";

const WHOIS_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_WHOIS_BYTES: usize = 64 * 1024;
const WHOIS_CACHE_TTL: Duration = Duration::from_secs(30);
const WHOIS_CACHE_MAX_ENTRIES: usize = 256;
const SELF_INFO_TTL: Duration = Duration::from_secs(60);
const SELF_INFO_NEG_TTL: Duration = Duration::from_secs(5);

/// Local Tailscale self-node identity used to verify same-tailnet membership and default owner.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TailscaleSelfInfo {
    pub available: bool,
    pub user_id: Option<i64>,
    pub login_name: Option<String>,
    pub dns_name: Option<String>,
    pub tailnet_suffix: Option<String>,
    pub tags: Vec<String>,
}

/// One structured capability grant entry from Tailscale ACL `CapMap["westness.cc/cap/redstart"]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TailscaleAclGrant {
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub capabilities: Vec<String>,
}

/// Verified Tailscale peer metadata returned by `tailscale whois --json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TailscaleWhoIs {
    pub stable_id: String,
    pub node_name: String,
    pub host_name: String,
    pub user_id: Option<i64>,
    pub login_name: Option<String>,
    pub display_name: Option<String>,
    pub tags: Vec<String>,
    pub redstart_grants: Vec<TailscaleAclGrant>,
}

/// Boxed future helper for async trait-object methods without extra crate dependencies.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Abstract provider for local Tailscale self-info and peer `WhoIs` lookups (mockable in tests).
pub trait WhoIsProvider: Send + Sync {
    /// Returns cached or freshly queried local Tailscale self-node identity.
    fn self_info(&self) -> BoxFuture<'_, TailscaleSelfInfo>;

    /// Resolves a Tailscale IP address to its verified peer `WhoIs` record.
    fn whois(&self, ip: IpAddr) -> BoxFuture<'_, Option<TailscaleWhoIs>>;
}

/// Returns `true` if `ip` lies inside the Tailscale IPv4 CGNAT (`100.64.0.0/10`)
/// or Tailscale IPv6 ULA (`fd7a:115c:a1e0::/48`) address space.
#[must_use]
pub fn is_tailscale_ip(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v4) => {
            let [a, b, _, _] = v4.octets();
            a == 100 && (b & 0b1100_0000) == 64
        }
        IpAddr::V6(v6) => {
            let [s0, s1, s2, ..] = v6.segments();
            s0 == 0xfd7a && s1 == 0x115c && s2 == 0xa1e0
        }
    }
}

/// Extracts the rightmost valid Tailscale IP from an `X-Forwarded-For` header value
/// (the immediate peer address appended by `tailscale serve`'s reverse proxy).
#[must_use]
pub fn extract_forwarded_tailscale_ip(raw_xff: &str) -> Option<IpAddr> {
    let last = raw_xff.rsplit(',').next()?.trim();
    if last.is_empty() {
        return None;
    }
    let candidate = if let Some(inner) = last.strip_prefix('[') {
        inner.split(']').next().unwrap_or("")
    } else if last.matches(':').count() == 1 {
        last.split(':').next().unwrap_or("")
    } else {
        last
    };
    let ip: IpAddr = candidate.parse::<IpAddr>().ok()?.to_canonical();
    is_tailscale_ip(ip).then_some(ip)
}

/// Parses `tailscale status --self --peers=false --json` stdout into `TailscaleSelfInfo`.
#[must_use]
pub fn parse_self_status_json(stdout: &str) -> Option<TailscaleSelfInfo> {
    let val: Value = serde_json::from_str(stdout).ok()?;
    let root = val.as_object()?;
    let backend_state = root
        .get("BackendState")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !backend_state.eq_ignore_ascii_case("Running") {
        return Some(TailscaleSelfInfo {
            available: false,
            ..TailscaleSelfInfo::default()
        });
    }

    let self_obj = root.get("Self").and_then(Value::as_object)?;
    let dns_name = opt_non_empty(self_obj, "DNSName")
        .map(|s| s.trim_end_matches('.').to_ascii_lowercase())
        .filter(|s| !s.is_empty());

    let tailnet_suffix = root
        .get("CurrentTailnet")
        .and_then(Value::as_object)
        .and_then(|t| opt_non_empty(t, "MagicDNSSuffix").or_else(|| opt_non_empty(t, "Name")))
        .or_else(|| opt_non_empty(root, "MagicDNSSuffix"))
        .map(|s| s.trim_end_matches('.').to_ascii_lowercase())
        .filter(|s| s.ends_with(".ts.net"))
        .or_else(|| {
            dns_name
                .as_deref()
                .and_then(|d| d.split_once('.').map(|(_, rest)| rest.to_owned()))
                .filter(|s| s.ends_with(".ts.net"))
        });

    let raw_user_id = self_obj
        .get("UserID")
        .and_then(Value::as_i64)
        .filter(|&id| id > 0);
    let tags = extract_normalized_tags(self_obj.get("Tags"));

    let raw_login = raw_user_id.and_then(|uid| {
        root.get("User")
            .and_then(Value::as_object)
            .and_then(|users| users.get(&uid.to_string()))
            .and_then(Value::as_object)
            .and_then(|u| opt_non_empty(u, "LoginName"))
    });
    let is_tagged_self =
        !tags.is_empty() || raw_login.as_deref().is_some_and(is_tagged_devices_sentinel);
    let user_id = if is_tagged_self { None } else { raw_user_id };
    let login_name = if is_tagged_self { None } else { raw_login };

    Some(TailscaleSelfInfo {
        available: true,
        user_id,
        login_name,
        dns_name,
        tailnet_suffix,
        tags,
    })
}

/// Parses `tailscale whois --json <ip>` stdout into a verified `TailscaleWhoIs`.
#[must_use]
pub fn parse_whois_json(stdout: &str) -> Option<TailscaleWhoIs> {
    let val: Value = serde_json::from_str(stdout).ok()?;
    let root = val.as_object()?;
    let node = root.get("Node").and_then(Value::as_object)?;

    let stable_id = opt_non_empty(node, "StableID")
        .or_else(|| {
            node.get("ID")
                .and_then(Value::as_i64)
                .map(|id| id.to_string())
        })
        .unwrap_or_default();
    let node_name = opt_non_empty(node, "Name")
        .map_or_default(|s| s.trim_end_matches('.').to_ascii_lowercase());
    if stable_id.is_empty() && node_name.is_empty() {
        return None;
    }

    let host_name = node
        .get("Hostinfo")
        .and_then(Value::as_object)
        .and_then(|h| opt_non_empty(h, "Hostname"))
        .or_else(|| opt_non_empty(node, "ComputedName"))
        .or_else(|| node_name.split('.').next().map(ToOwned::to_owned))
        .unwrap_or_default();

    let tags = extract_normalized_tags(node.get("Tags"));
    let profile = root.get("UserProfile").and_then(Value::as_object);
    let user_id = profile
        .and_then(|p| p.get("ID").and_then(Value::as_i64))
        .filter(|&id| id > 0)
        .or_else(|| {
            node.get("User")
                .and_then(Value::as_i64)
                .filter(|&id| id > 0)
        });
    let login_name = profile
        .and_then(|p| opt_non_empty(p, "LoginName"))
        .filter(|login| !is_tagged_devices_sentinel(login));
    let display_name = profile.and_then(|p| opt_non_empty(p, "DisplayName"));

    let redstart_grants = parse_redstart_cap_grants(root.get("CapMap"));

    Some(TailscaleWhoIs {
        stable_id,
        node_name,
        host_name,
        user_id,
        login_name,
        display_name,
        tags,
        redstart_grants,
    })
}

fn parse_redstart_cap_grants(cap_map: Option<&Value>) -> Vec<TailscaleAclGrant> {
    let Some(entries) = cap_map
        .and_then(Value::as_object)
        .and_then(|m| m.get(REDSTART_CAP_KEY))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };

    let mut grants = Vec::new();
    for entry in entries {
        if let Ok(mut parsed) = serde_json::from_value::<TailscaleAclGrant>(entry.clone()) {
            parsed.role = parsed
                .role
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_ascii_lowercase);
            parsed.capabilities = parsed
                .capabilities
                .into_iter()
                .map(|c| c.trim().to_ascii_lowercase())
                .filter(|c| !c.is_empty())
                .collect();
            grants.push(parsed);
        }
    }
    grants
}

fn extract_normalized_tags(val: Option<&Value>) -> Vec<String> {
    val.and_then(Value::as_array).map_or_default(|arr| {
        arr.iter()
            .filter_map(Value::as_str)
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect()
    })
}

fn opt_non_empty(obj: &serde_json::Map<String, Value>, key: &str) -> Option<String> {
    obj.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

fn is_tagged_devices_sentinel(login: &str) -> bool {
    login.eq_ignore_ascii_case("tagged-devices")
}

/// Checks whether a Tailscale node name belongs to the same tailnet as `self_suffix`.
#[must_use]
pub fn node_matches_tailnet_suffix(node_name: &str, self_suffix: &str) -> bool {
    let node = node_name.trim().trim_end_matches('.').to_ascii_lowercase();
    let suffix = self_suffix
        .trim()
        .trim_end_matches('.')
        .to_ascii_lowercase();
    !node.is_empty()
        && !suffix.is_empty()
        && node
            .strip_suffix(&suffix)
            .is_some_and(|p| p.ends_with('.') && p.len() > 1)
}

#[derive(Debug, Clone)]
struct CachedEntry<T> {
    fetched_at: Instant,
    value: T,
}
#[derive(Clone)]
enum WhoIsWaitState {
    Pending,
    Ready(Option<TailscaleWhoIs>),
}
type InflightMap = std::sync::Mutex<HashMap<IpAddr, (u64, watch::Receiver<WhoIsWaitState>)>>;

struct WhoIsInflightGuard<'a> {
    map: &'a InflightMap,
    ip: IpAddr,
    gen_id: u64,
    tx: Option<watch::Sender<WhoIsWaitState>>,
}

impl Drop for WhoIsInflightGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.map.lock()
            && guard.get(&self.ip).is_some_and(|(g, _)| *g == self.gen_id)
        {
            guard.remove(&self.ip);
        }
        let _ = self.tx.take();
    }
}

/// Production `WhoIsProvider` backed by the local `tailscale` CLI with bounded TTL caching
/// and cancellation-safe per-IP single-flight coalescing.
#[derive(Default)]
pub struct CliWhoIsProvider {
    self_cache: RwLock<Option<CachedEntry<TailscaleSelfInfo>>>,
    self_refresh_lock: AsyncMutex<()>,
    whois_cache: RwLock<HashMap<IpAddr, CachedEntry<Option<TailscaleWhoIs>>>>,
    inflight: InflightMap,
    next_gen: AtomicU64,
}

impl CliWhoIsProvider {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    async fn fetch_self_info_live(&self) -> TailscaleSelfInfo {
        let mut cmd = tailscale_async_command();
        cmd.args(["status", "--self", "--peers=false", "--json"]);
        match run_command_stdout_bounded(cmd, MAX_WHOIS_BYTES, WHOIS_TIMEOUT).await {
            Ok((stdout, _)) => {
                let text = String::from_utf8_lossy(&stdout);
                parse_self_status_json(&text).unwrap_or_else(|| {
                    warn!(snippet = %cli_stdout_snippet(&text), "tailscale self status returned unparseable output");
                    TailscaleSelfInfo::default()
                })
            }
            Err(err) => {
                debug!(error = %err, "tailscale self status unavailable");
                TailscaleSelfInfo::default()
            }
        }
    }

    async fn fetch_whois_live(&self, ip: IpAddr) -> Option<TailscaleWhoIs> {
        let ip_str = ip.to_string();
        let mut cmd = tailscale_async_command();
        cmd.args(["whois", "--json", &ip_str]);
        match run_command_stdout_bounded(cmd, MAX_WHOIS_BYTES, WHOIS_TIMEOUT).await {
            Ok((stdout, _)) => {
                let text = String::from_utf8_lossy(&stdout);
                parse_whois_json(&text).or_else(|| {
                    warn!(ip = %ip, snippet = %cli_stdout_snippet(&text), "tailscale whois returned unparseable output");
                    None
                })
            }
            Err(err) => {
                debug!(ip = %ip, error = %err, "tailscale whois lookup failed");
                None
            }
        }
    }

    async fn lookup_whois_cached(&self, ip: IpAddr) -> Option<Option<TailscaleWhoIs>> {
        let guard = self.whois_cache.read().await;
        guard
            .get(&ip)
            .filter(|entry| entry.fetched_at.elapsed() < WHOIS_CACHE_TTL)
            .map(|entry| entry.value.clone())
    }

    async fn store_whois_cache(&self, ip: IpAddr, value: Option<TailscaleWhoIs>) {
        let mut guard = self.whois_cache.write().await;
        if guard.len() >= WHOIS_CACHE_MAX_ENTRIES && !guard.contains_key(&ip) {
            guard.retain(|_, v| v.fetched_at.elapsed() < WHOIS_CACHE_TTL);
            if guard.len() >= WHOIS_CACHE_MAX_ENTRIES
                && let Some(oldest_key) = guard
                    .iter()
                    .min_by_key(|(_, v)| v.fetched_at)
                    .map(|(k, _)| *k)
            {
                guard.remove(&oldest_key);
            }
        }
        guard.insert(
            ip,
            CachedEntry {
                fetched_at: Instant::now(),
                value,
            },
        );
    }

    fn is_self_cache_fresh(cached: &CachedEntry<TailscaleSelfInfo>) -> bool {
        let ttl = if cached.value.available {
            SELF_INFO_TTL
        } else {
            SELF_INFO_NEG_TTL
        };
        cached.fetched_at.elapsed() < ttl
    }
}

impl WhoIsProvider for CliWhoIsProvider {
    fn self_info(&self) -> BoxFuture<'_, TailscaleSelfInfo> {
        Box::pin(async move {
            if let Some(cached) = self.self_cache.read().await.as_ref()
                && Self::is_self_cache_fresh(cached)
            {
                return cached.value.clone();
            }
            let _refresh_guard = self.self_refresh_lock.lock().await;
            if let Some(cached) = self.self_cache.read().await.as_ref()
                && Self::is_self_cache_fresh(cached)
            {
                return cached.value.clone();
            }
            let fresh = self.fetch_self_info_live().await;
            *self.self_cache.write().await = Some(CachedEntry {
                fetched_at: Instant::now(),
                value: fresh.clone(),
            });
            fresh
        })
    }

    fn whois(&self, ip: IpAddr) -> BoxFuture<'_, Option<TailscaleWhoIs>> {
        Box::pin(async move {
            let ip = ip.to_canonical();
            if !is_tailscale_ip(ip) {
                return None;
            }
            for _attempt in 0..2 {
                if let Some(hit) = self.lookup_whois_cached(ip).await {
                    return hit;
                }
                let leader_or_waiter = {
                    let Ok(mut inflight) = self.inflight.lock() else {
                        return None;
                    };
                    if let Some((_, rx)) = inflight.get(&ip) {
                        Err(rx.clone())
                    } else {
                        let (tx, rx) = watch::channel(WhoIsWaitState::Pending);
                        let gen_id = self.next_gen.fetch_add(1, Ordering::Relaxed);
                        inflight.insert(ip, (gen_id, rx));
                        Ok(WhoIsInflightGuard {
                            map: &self.inflight,
                            ip,
                            gen_id,
                            tx: Some(tx),
                        })
                    }
                };
                match leader_or_waiter {
                    Err(mut rx) => {
                        let wait_res = tokio::time::timeout(
                            WHOIS_TIMEOUT + Duration::from_secs(1),
                            rx.wait_for(|s| matches!(s, WhoIsWaitState::Ready(_))),
                        )
                        .await;
                        if let Ok(Ok(val)) = wait_res
                            && let WhoIsWaitState::Ready(res) = val.clone()
                        {
                            return res;
                        }
                    }
                    Ok(guard) => {
                        let resolved = self.fetch_whois_live(ip).await;
                        self.store_whois_cache(ip, resolved.clone()).await;
                        if let Some(tx) = guard.tx.as_ref() {
                            let _ = tx.send(WhoIsWaitState::Ready(resolved.clone()));
                        }
                        drop(guard);
                        return resolved;
                    }
                }
            }
            None
        })
    }
}
