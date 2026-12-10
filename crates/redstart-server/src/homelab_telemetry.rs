use std::time::Duration;

use serde::Serialize;
use serde_json::Value;
use tokio::process::Command;

pub use crate::homelab_gpu::{
    GpuDeviceSummary, GpuProcessEntry, GpuProcessesSnapshot, collect_gpu_processes,
    parse_nvidia_gpu_processes, parse_rocm_gpu_processes,
};
use crate::workspace_cmd::run_command_stdout_bounded;

const CLI_TIMEOUT: Duration = Duration::from_secs(6);
const MAX_TAILSCALE_STATUS_BYTES: usize = 1024 * 1024;

/// Summary of a single Tailscale node (self or peer) returned by `tailnet_peers`.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct TailnetPeerEntry {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub stable_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    pub host_name: String,
    pub dns_name: String,
    pub tailscale_ips: Vec<String>,
    pub os: String,
    pub online: bool,
    pub active: bool,
    pub exit_node: bool,
    pub exit_node_option: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_seen: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cur_addr: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relay: Option<String>,
}

/// Live Tailscale tailnet inventory returned by `tailnet_peers`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct TailnetPeersSnapshot {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tailnet_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backend_state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub self_node: Option<TailnetPeerEntry>,
    pub total_peers: usize,
    pub online_peers: usize,
    pub peers: Vec<TailnetPeerEntry>,
}

async fn run_cli_stdout(mut cmd: Command, label: &str, args: &[&str]) -> Result<String, String> {
    cmd.args(args);
    let (stdout, _truncated) =
        run_command_stdout_bounded(cmd, MAX_TAILSCALE_STATUS_BYTES, CLI_TIMEOUT)
            .await
            .map_err(|detail| format!("{label} failed: {detail}"))?;
    Ok(String::from_utf8_lossy(&stdout).into_owned())
}

fn opt_non_empty(obj: &serde_json::Map<String, Value>, key: &str) -> Option<String> {
    obj.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn parse_tailscale_node(obj: &serde_json::Map<String, Value>) -> TailnetPeerEntry {
    let host_name = opt_non_empty(obj, "HostName").unwrap_or_default();
    let dns_name =
        opt_non_empty(obj, "DNSName").map_or_default(|s| s.trim_end_matches('.').to_owned());
    let tailscale_ips = obj
        .get("TailscaleIPs")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect()
        });
    let last_seen = opt_non_empty(obj, "LastSeen").filter(|s| !s.starts_with("0001-01-01"));
    let stable_id = opt_non_empty(obj, "ID").unwrap_or_default();
    let user_id = obj
        .get("UserID")
        .and_then(Value::as_i64)
        .filter(|&id| id > 0);
    let tags = obj
        .get("Tags")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .collect()
        });
    TailnetPeerEntry {
        stable_id,
        user_id,
        tags,
        host_name,
        dns_name,
        tailscale_ips,
        os: opt_non_empty(obj, "OS").unwrap_or_default(),
        online: obj.get("Online").and_then(Value::as_bool).unwrap_or(false),
        active: obj.get("Active").and_then(Value::as_bool).unwrap_or(false),
        exit_node: obj
            .get("ExitNode")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        exit_node_option: obj
            .get("ExitNodeOption")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        last_seen,
        cur_addr: opt_non_empty(obj, "CurAddr"),
        relay: opt_non_empty(obj, "Relay"),
    }
}

fn peer_matches_filter(peer: &TailnetPeerEntry, filter_low: &str) -> bool {
    peer.host_name.to_ascii_lowercase().contains(filter_low)
        || peer.dns_name.to_ascii_lowercase().contains(filter_low)
        || peer.os.to_ascii_lowercase().contains(filter_low)
        || peer
            .tailscale_ips
            .iter()
            .any(|ip| ip.to_ascii_lowercase().contains(filter_low))
}

/// Parses `tailscale status --json` stdout into a sorted, filtered `TailnetPeersSnapshot`.
pub fn parse_tailscale_status_json(
    stdout: &str,
    online_only: bool,
    filter: Option<&str>,
) -> Result<TailnetPeersSnapshot, String> {
    let val: Value =
        serde_json::from_str(stdout).map_err(|e| format!("invalid tailscale status JSON: {e}"))?;
    let root = val
        .as_object()
        .ok_or_else(|| "tailscale status JSON root is not an object".to_owned())?;

    let tailnet_name = root
        .get("CurrentTailnet")
        .and_then(Value::as_object)
        .and_then(|t| opt_non_empty(t, "MagicDNSSuffix").or_else(|| opt_non_empty(t, "Name")))
        .or_else(|| opt_non_empty(root, "MagicDNSSuffix"));
    let backend_state = opt_non_empty(root, "BackendState");
    let self_node = root
        .get("Self")
        .and_then(Value::as_object)
        .map(parse_tailscale_node);

    let filter_low = filter
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);

    let mut all_peers: Vec<TailnetPeerEntry> = root
        .get("Peer")
        .and_then(Value::as_object)
        .map_or_default(|map| {
            map.values()
                .filter_map(Value::as_object)
                .map(parse_tailscale_node)
                .collect()
        });

    let total_peers = all_peers.len();
    let online_peers = all_peers.iter().filter(|p| p.online).count();

    if online_only {
        all_peers.retain(|p| p.online);
    }
    if let Some(ref fl) = filter_low {
        all_peers.retain(|p| peer_matches_filter(p, fl));
    }

    all_peers.sort_by(|a, b| {
        b.online
            .cmp(&a.online)
            .then_with(|| b.active.cmp(&a.active))
            .then_with(|| {
                a.host_name
                    .to_ascii_lowercase()
                    .cmp(&b.host_name.to_ascii_lowercase())
            })
    });

    Ok(TailnetPeersSnapshot {
        tailnet_name,
        backend_state,
        self_node,
        total_peers,
        online_peers,
        peers: all_peers,
    })
}

/// Collects live Tailscale peer inventory via `tailscale status --json`.
pub async fn collect_tailnet_peers(
    online_only: bool,
    filter: Option<&str>,
) -> Result<TailnetPeersSnapshot, String> {
    let stdout = run_cli_stdout(
        crate::pairing::tailscale_async_command(),
        "tailscale",
        &["status", "--json"],
    )
    .await?;
    parse_tailscale_status_json(&stdout, online_only, filter)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_filters_tailscale_status_json() {
        let sample = r#"{"BackendState":"Running","CurrentTailnet":{"Name":"home.ts.net","MagicDNSSuffix":"tail123.ts.net"},"Self":{"HostName":"bazzite","DNSName":"bazzite.tail123.ts.net.","TailscaleIPs":["100.64.0.1"],"OS":"linux","Online":true,"Active":true},"Peer":{"n1":{"HostName":"pixel-11","DNSName":"pixel-11.tail123.ts.net.","TailscaleIPs":["100.64.0.2"],"OS":"android","Online":true,"Active":true,"Relay":"dfw"},"n2":{"HostName":"old-laptop","DNSName":"old-laptop.tail123.ts.net.","TailscaleIPs":["100.64.0.3"],"OS":"macOS","Online":false,"LastSeen":"2026-11-01T10:00:00Z"}}}"#;
        let all = parse_tailscale_status_json(sample, false, None).expect("parse");
        assert_eq!(all.tailnet_name.as_deref(), Some("tail123.ts.net"));
        assert_eq!((all.total_peers, all.online_peers), (2, 1));
        assert_eq!(all.peers[0].dns_name, "pixel-11.tail123.ts.net");
        let online = parse_tailscale_status_json(sample, true, Some("android")).expect("ok");
        assert_eq!(online.peers.len(), 1);
        assert_eq!(online.peers[0].host_name, "pixel-11");
    }
}
