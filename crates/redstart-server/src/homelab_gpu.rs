use std::collections::HashMap;
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;
use tokio::process::Command;

use crate::workspace_cmd::run_command_stdout_bounded;

const CLI_TIMEOUT: Duration = Duration::from_secs(6);
const MAX_GPU_CLI_BYTES: usize = 512 * 1024;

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

async fn run_gpu_cli_stdout(program: &str, args: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new(program);
    cmd.args(args);
    let (stdout, _truncated) = run_command_stdout_bounded(cmd, MAX_GPU_CLI_BYTES, CLI_TIMEOUT)
        .await
        .map_err(|detail| format!("{program} failed: {detail}"))?;
    Ok(String::from_utf8_lossy(&stdout).into_owned())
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

#[derive(Debug, Clone, Copy)]
struct PmonColumns {
    gpu: usize,
    pid: usize,
    kind: usize,
    fb: Option<usize>,
    command: usize,
}

fn parse_pmon_header(header_line: &str) -> Option<PmonColumns> {
    let names: Vec<String> = header_line
        .trim_start_matches('#')
        .split_whitespace()
        .map(str::to_ascii_lowercase)
        .collect();
    let gpu = names.iter().position(|n| n == "gpu")?;
    let pid = names.iter().position(|n| n == "pid")?;
    let kind = names.iter().position(|n| n == "type")?;
    let command = names.iter().position(|n| n == "command")?;
    let fb = names.iter().position(|n| n == "fb");
    Some(PmonColumns {
        gpu,
        pid,
        kind,
        fb,
        command,
    })
}

fn fallback_pmon_columns(col_count: usize) -> Option<PmonColumns> {
    if col_count < 5 {
        return None;
    }
    // `nvidia-smi pmon -c 1 -s m` emits either 5 cols (`gpu pid type fb command`)
    // or 6 cols (`gpu pid type fb ccpm command`).
    let (fb, command) = match col_count {
        5 => (Some(3), 4),
        6 => (Some(3), 5),
        n => (Some(n.saturating_sub(2)), n.saturating_sub(1)),
    };
    Some(PmonColumns {
        gpu: 0,
        pid: 1,
        kind: 2,
        fb,
        command,
    })
}

fn merge_nvidia_pmon(
    pmon: &str,
    idx_map: &HashMap<u32, String>,
    seen_pids: &mut HashMap<(u32, Option<u32>), usize>,
    processes: &mut Vec<GpuProcessEntry>,
) {
    let mut header_cols: Option<PmonColumns> = None;
    for line in pmon.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if line.starts_with('#') {
            if header_cols.is_none() {
                header_cols = parse_pmon_header(line);
            }
            continue;
        }
        let cols: Vec<&str> = line.split_whitespace().collect();
        let Some(layout) = header_cols.or_else(|| fallback_pmon_columns(cols.len())) else {
            continue;
        };
        let min_needed = layout
            .gpu
            .max(layout.pid)
            .max(layout.kind)
            .max(layout.command)
            .max(layout.fb.unwrap_or(0))
            + 1;
        if cols.len() < min_needed {
            continue;
        }
        let (Ok(gpu_idx), Ok(pid)) = (
            cols[layout.gpu].parse::<u32>(),
            cols[layout.pid].parse::<u32>(),
        ) else {
            continue;
        };
        let kind = match cols[layout.kind] {
            "C" => "compute",
            "G" => "graphics",
            "C+G" => "compute+graphics",
            other => other,
        };
        let fb_mb = layout.fb.and_then(|idx| parse_u64_field(cols[idx]));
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
                process_name: cols[layout.command..].join(" "),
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
    if let Ok(gpu_csv) = run_gpu_cli_stdout(
        "nvidia-smi",
        &[
            "--query-gpu=index,uuid,name,memory.used,memory.total,utilization.gpu,temperature.gpu",
            "--format=csv,noheader,nounits",
        ],
    )
    .await
    {
        let compute_csv = run_gpu_cli_stdout(
            "nvidia-smi",
            &[
                "--query-compute-apps=pid,process_name,used_gpu_memory,gpu_uuid",
                "--format=csv,noheader,nounits",
            ],
        )
        .await
        .unwrap_or_default();
        let pmon = run_gpu_cli_stdout("nvidia-smi", &["pmon", "-c", "1", "-s", "m"])
            .await
            .ok();
        return Ok(parse_nvidia_gpu_processes(
            &gpu_csv,
            &compute_csv,
            pmon.as_deref(),
        ));
    }

    if let Ok(rocm_json) = run_gpu_cli_stdout("rocm-smi", &["--showpids", "--json"]).await {
        return Ok(parse_rocm_gpu_processes(&rocm_json));
    }

    Err("No supported GPU CLI found (`nvidia-smi` and `rocm-smi` are unavailable)".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_6col_and_5col_nvidia_pmon_minus_s_m() {
        let gpus = "0, GPU-abc, NVIDIA RTX 5090, 14200, 32768, 42, 61.5\n";
        let compute = "4210, /usr/bin/ollama, [N/A], GPU-abc\n";
        // Real `nvidia-smi pmon -c 1 -s m` 6-column format with `ccpm`
        let pmon_6col = "\
# gpu         pid   type     fb   ccpm  command
# Idx           #    C/G     MB     MB  name
    0        4210      C  12000      0  ollama
    0         900      G    340      0  kwin_wayland
    0        1200    C+G    512      0  blender
    1           -      -      -      -  -
";
        let snap = parse_nvidia_gpu_processes(gpus, compute, Some(pmon_6col));
        assert_eq!((snap.gpus.len(), snap.gpus[0].temperature_c), (1, Some(61)));
        assert_eq!(snap.processes.len(), 3);
        assert_eq!(snap.processes[0].pid, 4210);
        assert_eq!(snap.processes[0].used_vram_mb, Some(12000));
        assert_eq!(snap.processes[0].kind, "compute");

        assert_eq!(snap.processes[1].pid, 1200);
        assert_eq!(snap.processes[1].process_name, "blender");
        assert_eq!(snap.processes[1].used_vram_mb, Some(512));
        assert_eq!(snap.processes[1].kind, "compute+graphics");

        assert_eq!(snap.processes[2].pid, 900);
        assert_eq!(snap.processes[2].process_name, "kwin_wayland");
        assert_eq!(snap.processes[2].used_vram_mb, Some(340));
        assert_eq!(snap.processes[2].kind, "graphics");

        // 5-column `-s m` format (older drivers without `ccpm`)
        let pmon_5col = "\
# gpu pid type fb command
# Idx   # C/G  MB name
0 901 G 256 Xwayland
";
        let snap5 = parse_nvidia_gpu_processes(gpus, "", Some(pmon_5col));
        assert_eq!(snap5.processes.len(), 1);
        assert_eq!(snap5.processes[0].pid, 901);
        assert_eq!(snap5.processes[0].used_vram_mb, Some(256));
        assert_eq!(snap5.processes[0].process_name, "Xwayland");
    }

    #[test]
    fn parses_11col_and_12col_nvidia_pmon_and_rocm() {
        let gpus = "0, GPU-abc, NVIDIA RTX 5090, 14200, 32768, 42, 61.5\n";
        let compute = "4210, /usr/bin/ollama, 12000, GPU-abc\n";
        let pmon_12col = "\
# gpu pid type sm mem enc dec jpg ofa fb ccpm command
# Idx   # C/G  %   %   %   %   %   %  MB   MB name
0 4210 C 30 20 - - - - 12000 0 ollama
0 900 G 2 1 - - - - 340 0 kwin_wayland
";
        let snap = parse_nvidia_gpu_processes(gpus, compute, Some(pmon_12col));
        assert_eq!(snap.processes.len(), 2);
        assert_eq!(snap.processes[0].pid, 4210);
        assert_eq!(snap.processes[0].used_vram_mb, Some(12000));
        assert_eq!(snap.processes[1].pid, 900);
        assert_eq!(snap.processes[1].used_vram_mb, Some(340));
        assert_eq!(snap.processes[1].process_name, "kwin_wayland");
        assert_eq!(snap.processes[1].kind, "graphics");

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
