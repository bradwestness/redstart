use std::collections::HashMap;
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;
use tokio::process::Command;

const CLI_TIMEOUT: Duration = Duration::from_secs(6);

/// Summary of a single Tailscale node (self or peer) returned by `tailnet_peers`.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct TailnetPeerEntry {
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

/// Summary of a GPU device returned by `gpu_processes`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct GpuDeviceSummary {
    pub index: u32,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vram_used_mb: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vram_total_mb: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub utilization_pct: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature_c: Option<i32>,
}

/// A single active GPU compute or graphics process returned by `gpu_processes`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct GpuProcessEntry {
    pub pid: u32,
    pub process_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu_index: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub used_vram_mb: Option<u64>,
    pub kind: String,
}

/// Live GPU VRAM & process breakdown returned by `gpu_processes`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct GpuProcessesSnapshot {
    pub vendor: String,
    pub gpus: Vec<GpuDeviceSummary>,
    pub processes: Vec<GpuProcessEntry>,
}

async fn run_cli_stdout(program: &str, args: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new(program);
    cmd.args(args).kill_on_drop(true);
    let output = tokio::time::timeout(CLI_TIMEOUT, cmd.output())
        .await
        .map_err(|_| format!("{program} timed out"))?
        .map_err(|err| format!("{program} unavailable: {err}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        let detail = if stderr.is_empty() {
            format!("exit status {}", output.status)
        } else {
            stderr
        };
        return Err(format!("{program} failed: {detail}"));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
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
    TailnetPeerEntry {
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
    let stdout = run_cli_stdout("tailscale", &["status", "--json"]).await?;
    parse_tailscale_status_json(&stdout, online_only, filter)
}

fn parse_u64_field(raw: &str) -> Option<u64> {
    let clean = raw
        .trim()
        .trim_end_matches("MiB")
        .trim_end_matches("MB")
        .trim();
    clean
        .parse::<u64>()
        .ok()
        .or_else(|| clean.split('.').next()?.parse::<u64>().ok())
}

fn parse_i32_field(raw: &str) -> Option<i32> {
    let clean = raw.trim();
    clean
        .parse::<i32>()
        .ok()
        .or_else(|| clean.split('.').next()?.parse::<i32>().ok())
}

fn sort_gpu_processes(processes: &mut [GpuProcessEntry]) {
    processes.sort_by(|a, b| {
        b.used_vram_mb
            .unwrap_or(0)
            .cmp(&a.used_vram_mb.unwrap_or(0))
            .then_with(|| a.pid.cmp(&b.pid))
    });
}

fn merge_nvidia_pmon(
    pmon: &str,
    idx_map: &HashMap<u32, String>,
    seen_pids: &mut HashMap<(u32, Option<u32>), usize>,
    processes: &mut Vec<GpuProcessEntry>,
) {
    for line in pmon
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 10 {
            continue;
        }
        let (Ok(gpu_idx), Ok(pid)) = (cols[0].parse::<u32>(), cols[1].parse::<u32>()) else {
            continue;
        };
        let kind = match cols[2] {
            "C" => "compute",
            "G" => "graphics",
            "C+G" => "compute+graphics",
            other => other,
        };
        let fb_mb = parse_u64_field(cols[8]);
        if let Some(&pos) = seen_pids.get(&(pid, Some(gpu_idx))) {
            if processes[pos].used_vram_mb.is_none() {
                processes[pos].used_vram_mb = fb_mb;
            }
            if kind != "compute" {
                kind.clone_into(&mut processes[pos].kind);
            }
        } else {
            seen_pids.insert((pid, Some(gpu_idx)), processes.len());
            processes.push(GpuProcessEntry {
                pid,
                process_name: cols[9..].join(" "),
                gpu_index: Some(gpu_idx),
                gpu_name: idx_map.get(&gpu_idx).cloned(),
                used_vram_mb: fb_mb,
                kind: kind.to_owned(),
            });
        }
    }
}

/// Parses `nvidia-smi` GPU summary CSV + compute-apps CSV into a `GpuProcessesSnapshot`.
#[must_use]
pub fn parse_nvidia_gpu_processes(
    gpu_csv: &str,
    compute_csv: &str,
    pmon_out: Option<&str>,
) -> GpuProcessesSnapshot {
    let (mut gpus, mut uuid_map, mut idx_map) = (Vec::new(), HashMap::new(), HashMap::new());
    for line in gpu_csv.lines() {
        let cols: Vec<&str> = line.split(',').map(str::trim).collect();
        if cols.len() < 7 {
            continue;
        }
        let Ok(index) = cols[0].parse::<u32>() else {
            continue;
        };
        let name = cols[2].to_owned();
        uuid_map.insert(cols[1].to_owned(), (index, name.clone()));
        idx_map.insert(index, name.clone());
        gpus.push(GpuDeviceSummary {
            index,
            name,
            vram_used_mb: parse_u64_field(cols[3]),
            vram_total_mb: parse_u64_field(cols[4]),
            utilization_pct: parse_u64_field(cols[5]).and_then(|v| u32::try_from(v).ok()),
            temperature_c: parse_i32_field(cols[6]),
        });
    }
    let (mut processes, mut seen_pids) = (Vec::new(), HashMap::new());
    for line in compute_csv.lines() {
        let cols: Vec<&str> = line.split(',').map(str::trim).collect();
        if cols.len() < 4 {
            continue;
        }
        let Ok(pid) = cols[0].parse::<u32>() else {
            continue;
        };
        let (gpu_index, gpu_name) = uuid_map
            .get(cols[3])
            .map_or((None, None), |(i, n)| (Some(*i), Some(n.clone())));
        seen_pids.insert((pid, gpu_index), processes.len());
        processes.push(GpuProcessEntry {
            pid,
            process_name: cols[1].to_owned(),
            gpu_index,
            gpu_name,
            used_vram_mb: parse_u64_field(cols[2]),
            kind: "compute".to_owned(),
        });
    }
    if let Some(pmon) = pmon_out {
        merge_nvidia_pmon(pmon, &idx_map, &mut seen_pids, &mut processes);
    }
    sort_gpu_processes(&mut processes);
    GpuProcessesSnapshot {
        vendor: "nvidia".to_owned(),
        gpus,
        processes,
    }
}

/// Parses `rocm-smi --showpids --json` stdout into a `GpuProcessesSnapshot`.
#[must_use]
pub fn parse_rocm_gpu_processes(pids_json: &str) -> GpuProcessesSnapshot {
    let mut processes = Vec::new();
    if let Ok(Value::Object(root)) = serde_json::from_str::<Value>(pids_json)
        && let Some(system) = root.get("system").and_then(Value::as_object)
    {
        for (key, val) in system {
            let Some(pid_str) = key.strip_prefix("PID") else {
                continue;
            };
            let Ok(pid) = pid_str.trim().parse::<u32>() else {
                continue;
            };
            let raw = val.as_str().unwrap_or("");
            let parts: Vec<&str> = raw.split(',').map(str::trim).collect();
            let process_name = (*parts.first().unwrap_or(&"unknown")).to_owned();
            let used_vram_mb = parts
                .get(2)
                .and_then(|b| b.parse::<u64>().ok())
                .map(|bytes| bytes / (1024 * 1024));
            processes.push(GpuProcessEntry {
                pid,
                process_name,
                gpu_index: None,
                gpu_name: None,
                used_vram_mb,
                kind: "compute".to_owned(),
            });
        }
    }
    sort_gpu_processes(&mut processes);
    GpuProcessesSnapshot {
        vendor: "amd-rocm".to_owned(),
        gpus: Vec::new(),
        processes,
    }
}

/// Collects live GPU VRAM & process breakdown via `nvidia-smi` (falling back to `rocm-smi`).
pub async fn collect_gpu_processes() -> Result<GpuProcessesSnapshot, String> {
    if let Ok(gpu_csv) = run_cli_stdout(
        "nvidia-smi",
        &[
            "--query-gpu=index,uuid,name,memory.used,memory.total,utilization.gpu,temperature.gpu",
            "--format=csv,noheader,nounits",
        ],
    )
    .await
    {
        let compute_csv = run_cli_stdout(
            "nvidia-smi",
            &[
                "--query-compute-apps=pid,process_name,used_gpu_memory,gpu_uuid",
                "--format=csv,noheader,nounits",
            ],
        )
        .await
        .unwrap_or_default();
        let pmon = run_cli_stdout("nvidia-smi", &["pmon", "-c", "1", "-s", "m"])
            .await
            .ok();
        return Ok(parse_nvidia_gpu_processes(
            &gpu_csv,
            &compute_csv,
            pmon.as_deref(),
        ));
    }

    if let Ok(rocm_json) = run_cli_stdout("rocm-smi", &["--showpids", "--json"]).await {
        return Ok(parse_rocm_gpu_processes(&rocm_json));
    }

    Err("No supported GPU CLI found (`nvidia-smi` and `rocm-smi` are unavailable)".to_owned())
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

    #[test]
    fn parses_nvidia_and_rocm_gpu_processes() {
        let gpus = "0, GPU-abc, NVIDIA RTX 5090, 14200, 32768, 42, 61.5\n";
        let compute = "4210, /usr/bin/ollama, 12000, GPU-abc\n";
        let pmon = "# gpu pid type sm mem enc dec jpg ofa fb command\n0 4210 C 30 20 - - - - 12000 ollama\n0 900 G 2 1 - - - - 340 kwin_wayland\n";
        let snap = parse_nvidia_gpu_processes(gpus, compute, Some(pmon));
        assert_eq!((snap.gpus.len(), snap.gpus[0].temperature_c), (1, Some(61)));
        assert_eq!(
            (
                snap.processes.len(),
                snap.processes[0].pid,
                snap.processes[0].used_vram_mb
            ),
            (2, 4210, Some(12000))
        );
        assert_eq!(
            (snap.processes[1].pid, snap.processes[1].kind.as_str()),
            (900, "graphics")
        );

        let rsnap =
            parse_rocm_gpu_processes(r#"{"system":{"PID 777":"llama-server, 1, 4294967296"}}"#);
        assert_eq!(
            (
                rsnap.vendor.as_str(),
                rsnap.processes[0].pid,
                rsnap.processes[0].used_vram_mb
            ),
            ("amd-rocm", 777, Some(4096))
        );
    }
}
