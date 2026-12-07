use mdns_sd::{ServiceDaemon, ServiceInfo};
use redstart_protocol::PairingUri;
use tracing::{info, warn};

const SERVICE_TYPE: &str = "_redstart._tcp.local.";

/// Advertises the Redstart server over LAN mDNS (`_redstart._tcp.local.`)
/// carrying its Tailscale `wss://` endpoint in TXT records for zero-tap Android onboarding.
pub struct MdnsAdvertiser {
    daemon: ServiceDaemon,
    fullname: String,
}

impl MdnsAdvertiser {
    /// Starts advertising `pairing` over mDNS. Returns `None` if mDNS is unavailable on this host
    /// (for example in a container without multicast), logging a warning instead of failing startup.
    #[must_use]
    pub fn start(pairing: &PairingUri, port: u16) -> Option<Self> {
        let daemon = match ServiceDaemon::new() {
            Ok(d) => d,
            Err(err) => {
                warn!(error = %err, "Failed to initialize mDNS daemon; LAN auto-discovery disabled");
                return None;
            }
        };

        let instance_name = pairing
            .name
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("redstart");
        let host_label = sanitize_hostname(instance_name);
        let host_fqdn = format!("{host_label}.local.");

        let mut props = vec![("url", pairing.url.as_str()), ("name", instance_name)];
        if let Some(cwd) = pairing.cwd.as_deref().filter(|s| !s.is_empty()) {
            props.push(("cwd", cwd));
        }
        if let Some(host_id) = pairing.host_id.as_deref().filter(|s| !s.is_empty()) {
            props.push(("host_id", host_id));
        }

        let service_info = match ServiceInfo::new(
            SERVICE_TYPE,
            instance_name,
            &host_fqdn,
            "",
            port,
            props.as_slice(),
        ) {
            Ok(info) => info.enable_addr_auto(),
            Err(err) => {
                warn!(error = %err, "Failed to construct mDNS ServiceInfo");
                let _ = daemon.shutdown();
                return None;
            }
        };

        let fullname = service_info.get_fullname().to_owned();
        if let Err(err) = daemon.register(service_info) {
            warn!(error = %err, "Failed to register _redstart._tcp mDNS service");
            let _ = daemon.shutdown();
            return None;
        }

        info!(
            service = %fullname,
            url = %pairing.url,
            "Advertising Redstart server over LAN mDNS (_redstart._tcp)"
        );
        Some(Self { daemon, fullname })
    }

    /// Unregisters the mDNS service and shuts down the daemon cleanly.
    pub fn shutdown(self) {
        let _ = self.daemon.unregister(&self.fullname);
        let _ = self.daemon.shutdown();
    }
}

fn sanitize_hostname(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('-');
    if trimmed.is_empty() {
        "redstart".to_owned()
    } else {
        trimmed.to_ascii_lowercase()
    }
}
