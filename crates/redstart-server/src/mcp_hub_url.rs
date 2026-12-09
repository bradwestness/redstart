use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use anyhow::{Result, bail};

use crate::host_identity::current_host_identity;

pub(crate) fn parse_ip_host(host: &str) -> Option<IpAddr> {
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    bare.parse::<IpAddr>().ok()
}

fn is_loopback_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_loopback(),
        IpAddr::V6(v6) => {
            v6.is_loopback() || v6.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
        }
    }
}

pub(crate) fn is_loopback_host_str(host: &str) -> bool {
    let lower = host.trim_end_matches('.').to_ascii_lowercase();
    if lower == "localhost" || lower.ends_with(".localhost") {
        return true;
    }
    parse_ip_host(host).is_some_and(is_loopback_ip)
}

fn is_ipv6_link_local(v6: Ipv6Addr) -> bool {
    (v6.segments()[0] & 0xffc0) == 0xfe80
}

fn is_ipv6_ula(v6: Ipv6Addr) -> bool {
    (v6.segments()[0] & 0xfe00) == 0xfc00
}

fn nat64_embedded_v4(v6: Ipv6Addr) -> Option<Ipv4Addr> {
    let segs = v6.segments();
    // Well-known NAT64 prefix 64:ff9b::/96 (RFC 6052).
    if segs[0] == 0x0064 && segs[1] == 0xff9b && segs[2..6] == [0, 0, 0, 0] {
        let [a, b] = segs[6].to_be_bytes();
        let [c, d] = segs[7].to_be_bytes();
        return Some(Ipv4Addr::new(a, b, c, d));
    }
    None
}

fn is_cgnat_v4(v4: Ipv4Addr) -> bool {
    let [a, b, ..] = v4.octets();
    a == 100 && (b & 0b1100_0000) == 64
}

fn is_always_blocked_v4(v4: Ipv4Addr) -> bool {
    v4.is_unspecified()
        || v4.octets()[0] == 0
        || v4.is_link_local()
        || v4.is_broadcast()
        || v4.is_multicast()
}

pub(crate) fn is_always_blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_always_blocked_v4(v4),
        IpAddr::V6(v6) => {
            if v6.is_loopback() {
                return false;
            }
            if let Some(v4) = v6
                .to_ipv4_mapped()
                .or_else(|| v6.to_ipv4())
                .or_else(|| nat64_embedded_v4(v6))
            {
                return is_always_blocked_v4(v4);
            }
            v6.is_unspecified() || v6.is_multicast() || is_ipv6_link_local(v6)
        }
    }
}

pub(crate) fn is_private_or_internal_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            is_always_blocked_v4(v4) || v4.is_loopback() || v4.is_private() || is_cgnat_v4(v4)
        }
        IpAddr::V6(v6) => {
            if v6.is_loopback() {
                return true;
            }
            if let Some(v4) = v6
                .to_ipv4_mapped()
                .or_else(|| v6.to_ipv4())
                .or_else(|| nat64_embedded_v4(v6))
            {
                return is_private_or_internal_ip(IpAddr::V4(v4));
            }
            is_always_blocked_ip(IpAddr::V6(v6)) || is_ipv6_ula(v6)
        }
    }
}

pub(crate) fn is_metadata_domain(host: &str) -> bool {
    let d = host.trim_end_matches('.').to_ascii_lowercase();
    d == "metadata.google.internal" || d == "metadata.goog"
}

/// Resolved-IP SSRF policy enforced during DNS resolution for MCP Hub and OAuth HTTP calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DnsIpPolicy {
    /// User-configured MCP endpoint: blocks metadata, link-local, unspecified/`0.0.0.0/8`,
    /// multicast, broadcast, and mapped/NAT64 equivalents while allowing user-chosen
    /// loopback, LAN, and Tailscale hosts.
    McpEndpoint,
    /// Untrusted discovered OAuth endpoint for a remote resource (`allow_loopback = false`):
    /// requires globally routable public IPs.
    OAuthRemoteOnly,
    /// Discovered OAuth endpoint for a loopback resource (`allow_loopback = true`):
    /// allows loopback or globally routable public IPs, still blocking private non-loopback,
    /// CGNAT/Tailscale, ULA, link-local, metadata, unspecified, and multicast addresses.
    OAuthAllowLoopback,
}

impl DnsIpPolicy {
    #[must_use]
    pub(crate) const fn for_oauth(allow_loopback: bool) -> Self {
        if allow_loopback {
            Self::OAuthAllowLoopback
        } else {
            Self::OAuthRemoteOnly
        }
    }

    #[must_use]
    pub(crate) fn allows_ip(self, ip: IpAddr) -> bool {
        match self {
            Self::McpEndpoint => !is_always_blocked_ip(ip),
            Self::OAuthRemoteOnly => !is_private_or_internal_ip(ip),
            Self::OAuthAllowLoopback => is_loopback_ip(ip) || !is_private_or_internal_ip(ip),
        }
    }

    /// Validates every resolved address for `host` under this policy (rejecting empty
    /// resolutions, metadata domains, or any resolution containing a blocked IP).
    pub(crate) fn validate_resolved_addrs(
        self,
        host: &str,
        addrs: Vec<SocketAddr>,
    ) -> Result<Vec<SocketAddr>> {
        if is_metadata_domain(host) {
            bail!("DNS host `{host}` is a blocked metadata domain");
        }
        if addrs.is_empty() {
            bail!("DNS resolution for `{host}` returned no addresses");
        }
        for addr in &addrs {
            if !self.allows_ip(addr.ip()) {
                bail!(
                    "resolved IP `{}` for `{host}` is blocked by SSRF policy",
                    addr.ip()
                );
            }
        }
        Ok(addrs)
    }
}

fn parse_checked_url(raw: &str, label: &str) -> Result<(reqwest::Url, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 512 {
        bail!("{label} must be 1..=512 characters");
    }
    if trimmed.chars().any(char::is_control) {
        bail!("{label} contains invalid control characters");
    }
    let parsed =
        reqwest::Url::parse(trimmed).map_err(|e| anyhow::anyhow!("invalid {label}: {e}"))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        bail!("{label} must not include embedded credentials");
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| anyhow::anyhow!("{label} must include a hostname"))?
        .to_owned();
    Ok((parsed, host))
}

/// Returns `true` when `raw` parses as a URL whose host is loopback (`localhost`, `127.0.0.0/8`, `::1`).
#[must_use]
pub fn is_loopback_url(raw: &str) -> bool {
    reqwest::Url::parse(raw.trim())
        .ok()
        .and_then(|u| u.host_str().map(is_loopback_host_str))
        .unwrap_or(false)
}

/// Validates a user-configured external MCP HTTP endpoint URL.
///
/// Requires `https://` for non-loopback hosts, forbids embedded userinfo, and always blocks
/// cloud metadata, link-local, unspecified, multicast, and IPv4-mapped metadata addresses.
pub fn validate_mcp_endpoint_url(raw: &str) -> Result<String> {
    let (parsed, host) = parse_checked_url(raw, "endpoint_url")?;
    let is_loopback = is_loopback_host_str(&host);
    match parsed.scheme() {
        "https" => {}
        "http" if is_loopback => {}
        "http" => {
            bail!(
                "remote MCP endpoint_url must use https:// (http:// is allowed only for loopback)"
            )
        }
        other => bail!("unsupported endpoint_url scheme `{other}`"),
    }
    if is_metadata_domain(&host) || parse_ip_host(&host).is_some_and(is_always_blocked_ip) {
        bail!("endpoint_url host `{host}` is blocked");
    }
    Ok(parsed.to_string())
}

/// Validates an untrusted URL discovered from remote OAuth metadata (RFC 9728 / RFC 8414).
///
/// When `allow_loopback` is `false` (remote `https://` MCP servers), requires `https://` and
/// rejects loopback, private RFC 1918, CGNAT, link-local, ULA, unspecified, metadata, and
/// IPv4-mapped IPv6 equivalents to prevent server-side SSRF.
pub fn validate_oauth_discovered_url(raw: &str, allow_loopback: bool) -> Result<String> {
    let (parsed, host) = parse_checked_url(raw, "OAuth endpoint URL")?;
    let is_loopback = is_loopback_host_str(&host);
    if is_metadata_domain(&host) {
        bail!("discovered OAuth host `{host}` is blocked");
    }
    if allow_loopback && is_loopback {
        match parsed.scheme() {
            "https" | "http" => return Ok(parsed.to_string()),
            other => bail!("unsupported OAuth URL scheme `{other}`"),
        }
    }
    if parsed.scheme() != "https" {
        bail!("discovered OAuth endpoint must use https://");
    }
    if is_loopback || parse_ip_host(&host).is_some_and(is_private_or_internal_ip) {
        bail!("discovered OAuth host `{host}` targets a blocked local or private address");
    }
    Ok(parsed.to_string())
}

/// Compares an expected OAuth issuer against a metadata-reported issuer (RFC 8414 §3.3),
/// normalizing default ports and trailing slashes.
#[must_use]
pub fn oauth_issuers_match(expected: &str, reported: &str) -> bool {
    match (
        reqwest::Url::parse(expected.trim()),
        reqwest::Url::parse(reported.trim()),
    ) {
        (Ok(a), Ok(b)) => {
            a.scheme() == b.scheme()
                && a.host() == b.host()
                && a.port_or_known_default() == b.port_or_known_default()
                && a.path().trim_end_matches('/') == b.path().trim_end_matches('/')
        }
        _ => expected.trim().trim_end_matches('/') == reported.trim().trim_end_matches('/'),
    }
}

/// Computes the host's default public OAuth callback URL (`<web_url>/api/mcp-oauth/callback`).
#[must_use]
pub fn default_oauth_callback_url(override_base: Option<&str>) -> String {
    resolve_oauth_callback_url(override_base).unwrap_or_else(|_| {
        let raw = current_host_identity().web_url;
        let trimmed = raw.trim().trim_end_matches('/');
        let base = trimmed.strip_suffix("/ui").unwrap_or(trimmed);
        format!("{base}/api/mcp-oauth/callback")
    })
}

/// Validates and resolves an OAuth `callback_base_url` override so it can only target loopback
/// or this Redstart host's own configured `web_url` / `tailnet_dns_name` origin.
pub fn resolve_oauth_callback_url(override_base: Option<&str>) -> Result<String> {
    let Some(raw) = override_base.map(str::trim).filter(|s| !s.is_empty()) else {
        let raw = current_host_identity().web_url;
        let trimmed = raw.trim().trim_end_matches('/');
        let base = trimmed.strip_suffix("/ui").unwrap_or(trimmed);
        return Ok(format!("{base}/api/mcp-oauth/callback"));
    };
    let (parsed, host) = parse_checked_url(raw, "callback_base_url")?;
    if parsed.query().is_some() || parsed.fragment().is_some() {
        bail!("callback_base_url must not include query parameters or fragments");
    }
    let is_loopback = is_loopback_host_str(&host);
    match parsed.scheme() {
        "https" => {}
        "http" if is_loopback => {}
        _ => bail!("callback_base_url must use https:// (or http:// on loopback)"),
    }
    if is_metadata_domain(&host) || parse_ip_host(&host).is_some_and(is_always_blocked_ip) {
        bail!("callback_base_url host `{host}` is blocked");
    }
    let identity = current_host_identity();
    let expected_web_host = reqwest::Url::parse(identity.web_url.trim())
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned));
    let expected_tailnet = identity
        .tailnet_dns_name
        .as_deref()
        .map(|s| s.trim().trim_end_matches('.'));
    let normalized = host.trim_end_matches('.');
    let matches_self = is_loopback
        || expected_web_host
            .as_deref()
            .is_some_and(|h| h.trim_end_matches('.').eq_ignore_ascii_case(normalized))
        || expected_tailnet.is_some_and(|h| h.eq_ignore_ascii_case(normalized));
    if !matches_self {
        bail!("callback_base_url host `{host}` does not match this Redstart host");
    }
    let trimmed = parsed.as_str().trim_end_matches('/');
    let base = trimmed.strip_suffix("/ui").unwrap_or(trimmed);
    Ok(format!("{base}/api/mcp-oauth/callback"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_validator_blocks_metadata_ipv6_mapped_and_userinfo() {
        assert!(validate_mcp_endpoint_url("https://mcp.linear.app/mcp").is_ok());
        assert!(validate_mcp_endpoint_url("http://127.0.0.1:9123/mcp").is_ok());
        assert!(validate_mcp_endpoint_url("http://example.com/mcp").is_err());
        assert!(validate_mcp_endpoint_url("https://user:pass@mcp.linear.app/mcp").is_err());
        assert!(validate_mcp_endpoint_url("https://169.254.169.254/latest").is_err());
        assert!(validate_mcp_endpoint_url("https://[::ffff:169.254.169.254]/latest").is_err());
        assert!(validate_mcp_endpoint_url("https://[fe80::1]/mcp").is_err());
        assert!(validate_mcp_endpoint_url("https://0.0.0.0/mcp").is_err());
        assert!(validate_mcp_endpoint_url("https://[::]/mcp").is_err());
        assert!(validate_mcp_endpoint_url("https://metadata.google.internal/").is_err());
    }

    #[test]
    fn oauth_discovery_blocks_loopback_and_private_for_remote_resources() {
        assert!(validate_oauth_discovered_url("https://auth.linear.app/token", false).is_ok());
        assert!(validate_oauth_discovered_url("http://127.0.0.1:9123/mcp", false).is_err());
        assert!(validate_oauth_discovered_url("https://127.0.0.1:9123/mcp", false).is_err());
        assert!(validate_oauth_discovered_url("https://localhost/token", false).is_err());
        assert!(validate_oauth_discovered_url("https://[::1]/token", false).is_err());
        assert!(validate_oauth_discovered_url("https://[::ffff:127.0.0.1]/token", false).is_err());
        assert!(
            validate_oauth_discovered_url("https://[::ffff:169.254.169.254]/token", false).is_err()
        );
        assert!(validate_oauth_discovered_url("https://10.0.0.1/token", false).is_err());
        assert!(validate_oauth_discovered_url("https://192.168.1.5/token", false).is_err());
        assert!(validate_oauth_discovered_url("https://172.16.0.2/token", false).is_err());
        assert!(validate_oauth_discovered_url("https://100.64.0.5/token", false).is_err());
        assert!(validate_oauth_discovered_url("https://[fc00::1]/token", false).is_err());
        assert!(validate_oauth_discovered_url("http://auth.linear.app/token", false).is_err());

        // Loopback resources (local dev / tests) may use loopback OAuth endpoints.
        assert!(validate_oauth_discovered_url("http://127.0.0.1:4555/oauth/token", true).is_ok());
        assert!(validate_oauth_discovered_url("https://169.254.169.254/token", true).is_err());
    }

    #[test]
    fn callback_base_url_rejects_untrusted_origins_and_allows_loopback() {
        assert_eq!(
            resolve_oauth_callback_url(Some("http://127.0.0.1:9123/ui")).unwrap(),
            "http://127.0.0.1:9123/api/mcp-oauth/callback"
        );
        assert!(resolve_oauth_callback_url(Some("https://attacker.example")).is_err());
        assert!(resolve_oauth_callback_url(Some("javascript:alert(1)")).is_err());
        assert!(resolve_oauth_callback_url(Some("http://127.0.0.1:9123/?foo=bar")).is_err());
    }

    #[test]
    fn issuer_matching_normalizes_trailing_slash_and_rejects_mismatch() {
        assert!(oauth_issuers_match(
            "https://auth.linear.app/",
            "https://auth.linear.app"
        ));
        assert!(oauth_issuers_match(
            "http://127.0.0.1:8080/",
            "http://127.0.0.1:8080"
        ));
        assert!(!oauth_issuers_match(
            "https://auth.linear.app",
            "https://evil.example"
        ));
    }

    #[test]
    fn dns_policy_blocks_internal_tailnet_metadata_nat64_and_mixed_records() {
        let sa = |ip: &str| SocketAddr::new(ip.parse().expect("ip"), 443);

        // OAuthRemoteOnly allows globally routable public IPv4/IPv6.
        assert!(
            DnsIpPolicy::OAuthRemoteOnly
                .validate_resolved_addrs("auth.example", vec![sa("93.184.216.34")])
                .is_ok()
        );
        assert!(
            DnsIpPolicy::OAuthRemoteOnly
                .validate_resolved_addrs(
                    "auth.example",
                    vec![sa("2606:2800:220:1:248:1893:25c8:1946")]
                )
                .is_ok()
        );

        // OAuthRemoteOnly rejects loopback, RFC 1918, CGNAT/Tailscale, ULA, IMDS, 0.0.0.0/8, NAT64, mapped.
        for blocked in [
            "127.0.0.1",
            "::1",
            "::ffff:127.0.0.1",
            "::127.0.0.1",
            "10.0.0.1",
            "172.16.0.2",
            "192.168.1.5",
            "100.64.0.5",
            "fc00::1",
            "fd12:3456::1",
            "169.254.169.254",
            "::ffff:169.254.169.254",
            "::169.254.169.254",
            "fe80::1",
            "0.0.0.0",
            "0.0.0.1",
            "::",
            "64:ff9b::127.0.0.1",
            "64:ff9b::169.254.169.254",
            "64:ff9b::100.64.0.5",
            "224.0.0.1",
            "255.255.255.255",
        ] {
            assert!(
                DnsIpPolicy::OAuthRemoteOnly
                    .validate_resolved_addrs("rebind.evil.example", vec![sa(blocked)])
                    .is_err(),
                "OAuthRemoteOnly must reject {blocked}"
            );
        }

        // Mixed public + internal records and empty results are rejected.
        assert!(
            DnsIpPolicy::OAuthRemoteOnly
                .validate_resolved_addrs(
                    "dual.evil.example",
                    vec![sa("93.184.216.34"), sa("127.0.0.1")]
                )
                .is_err()
        );
        assert!(
            DnsIpPolicy::OAuthRemoteOnly
                .validate_resolved_addrs("empty.example", vec![])
                .is_err()
        );
        assert!(
            DnsIpPolicy::OAuthRemoteOnly
                .validate_resolved_addrs("metadata.google.internal", vec![sa("93.184.216.34")])
                .is_err()
        );

        // OAuthAllowLoopback allows loopback + public, still rejects RFC 1918 / CGNAT / IMDS.
        assert!(
            DnsIpPolicy::OAuthAllowLoopback
                .validate_resolved_addrs("localhost", vec![sa("127.0.0.1"), sa("::1")])
                .is_ok()
        );
        assert!(
            DnsIpPolicy::OAuthAllowLoopback
                .validate_resolved_addrs("rebind.example", vec![sa("100.64.0.5")])
                .is_err()
        );
        assert!(
            DnsIpPolicy::OAuthAllowLoopback
                .validate_resolved_addrs("rebind.example", vec![sa("169.254.169.254")])
                .is_err()
        );

        // McpEndpoint allows user-configured loopback/LAN/Tailscale, still blocks IMDS/link-local/0.0.0.0/8.
        assert!(
            DnsIpPolicy::McpEndpoint
                .validate_resolved_addrs("mybox.tail.ts.net", vec![sa("100.64.0.5")])
                .is_ok()
        );
        assert!(
            DnsIpPolicy::McpEndpoint
                .validate_resolved_addrs("localhost", vec![sa("::1")])
                .is_ok()
        );
        assert!(
            DnsIpPolicy::McpEndpoint
                .validate_resolved_addrs("imds.evil.example", vec![sa("169.254.169.254")])
                .is_err()
        );
        assert!(
            DnsIpPolicy::McpEndpoint
                .validate_resolved_addrs("zero.evil.example", vec![sa("0.0.0.1")])
                .is_err()
        );
    }
}
