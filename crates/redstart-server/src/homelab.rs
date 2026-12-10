use std::time::Duration;

use serde::Serialize;
use serde_json::Value;
use tokio::process::Command;

pub use crate::homelab_preview::{
    ActivePreview, cleanup_all_tailscale_previews, list_active_previews, start_tailscale_preview,
    stop_tailscale_preview, validate_preview_ports,
};
use crate::workspace_cmd::run_command_output_bounded;

const MAX_LOG_BYTES: usize = 16 * 1024;
const MAX_LIST_CMD_BYTES: usize = 1024 * 1024;
const MAX_LOG_CMD_BYTES: usize = 64 * 1024;

/// A single `systemd` service row reported by `homelab_services`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SystemdServiceEntry {
    pub scope: String,
    pub unit: String,
    pub load: String,
    pub active: String,
    pub sub: String,
    pub description: String,
}

/// A single Podman or Docker container reported by `homelab_services`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ContainerEntry {
    pub runtime: String,
    pub id: String,
    pub name: String,
    pub image: String,
    pub state: String,
    pub status: String,
    pub ports: String,
}

/// Combined read-only homelab service snapshot.
#[derive(Debug, Clone, Serialize)]
pub struct HomelabServicesSnapshot {
    pub systemd_services: Vec<SystemdServiceEntry>,
    pub containers: Vec<ContainerEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub logs: Option<String>,
}

/// Strictly validates a systemd unit or container name before passing it as a CLI argument.
#[must_use]
pub fn is_safe_service_name(name: &str) -> bool {
    let trimmed = name.trim();
    !trimmed.is_empty()
        && trimmed.len() <= 128
        && !trimmed.starts_with('-')
        && trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '@' | ':' | '-'))
}

/// Parses `systemctl list-units --type=service --all --no-pager --no-legend --plain` stdout.
#[must_use]
pub fn parse_systemd_units(stdout: &str, scope: &str) -> Vec<SystemdServiceEntry> {
    let mut out = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(unit) = parts.next() else { continue };
        let Some(load) = parts.next() else { continue };
        let Some(active) = parts.next() else { continue };
        let Some(sub) = parts.next() else { continue };
        let description = parts.collect::<Vec<_>>().join(" ");
        out.push(SystemdServiceEntry {
            scope: scope.to_owned(),
            unit: unit.to_owned(),
            load: load.to_owned(),
            active: active.to_owned(),
            sub: sub.to_owned(),
            description,
        });
    }
    out
}

/// Parses `podman ps -a --format json` (JSON array) or `docker ps -a --format json` (NDJSON).
#[must_use]
pub fn parse_container_ps_json(stdout: &str, runtime: &str) -> Vec<ContainerEntry> {
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let values: Vec<Value> = if trimmed.starts_with('[') {
        serde_json::from_str::<Vec<Value>>(trimmed).unwrap_or_default()
    } else {
        trimmed
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line.trim()).ok())
            .collect()
    };
    values
        .into_iter()
        .filter_map(|v| {
            let obj = v.as_object()?;
            let id = obj
                .get("Id")
                .or_else(|| obj.get("ID"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .chars()
                .take(12)
                .collect::<String>();
            let name = match obj.get("Names") {
                Some(Value::Array(arr)) => arr
                    .first()
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim_start_matches('/')
                    .to_owned(),
                Some(Value::String(s)) => s.trim_start_matches('/').to_owned(),
                _ => String::new(),
            };
            if id.is_empty() && name.is_empty() {
                return None;
            }
            let image = obj
                .get("Image")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let state = obj
                .get("State")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let status = obj
                .get("Status")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let ports = match obj.get("Ports") {
                Some(Value::String(s)) => s.clone(),
                Some(Value::Array(arr)) => arr
                    .iter()
                    .filter_map(|p| {
                        let hp = p.get("host_port").and_then(Value::as_u64)?;
                        let cp = p.get("container_port").and_then(Value::as_u64)?;
                        Some(format!("{hp}->{cp}"))
                    })
                    .collect::<Vec<_>>()
                    .join(", "),
                _ => String::new(),
            };
            Some(ContainerEntry {
                runtime: runtime.to_owned(),
                id,
                name,
                image,
                state,
                status,
                ports,
            })
        })
        .collect()
}

/// Collects a bounded read-only snapshot of `systemd` services and Podman/Docker containers.
#[allow(clippy::too_many_lines)]
pub async fn collect_homelab_services(
    filter: Option<&str>,
    include_system: bool,
    logs_lines: Option<u32>,
) -> Result<HomelabServicesSnapshot, String> {
    let filter_trimmed = filter.map(str::trim).filter(|s| !s.is_empty());
    let filter_low = filter_trimmed.map(str::to_lowercase);

    let mut systemd_services = Vec::new();
    if let Ok(out) = run_cmd_timeout(
        "systemctl",
        &[
            "--user",
            "list-units",
            "--type=service",
            "--all",
            "--no-pager",
            "--no-legend",
            "--plain",
        ],
        Duration::from_secs(5),
        MAX_LIST_CMD_BYTES,
    )
    .await
    {
        systemd_services.extend(parse_systemd_units(&out, "user"));
    }
    if include_system
        && let Ok(out) = run_cmd_timeout(
            "systemctl",
            &[
                "--system",
                "list-units",
                "--type=service",
                "--all",
                "--no-pager",
                "--no-legend",
                "--plain",
            ],
            Duration::from_secs(5),
            MAX_LIST_CMD_BYTES,
        )
        .await
    {
        systemd_services.extend(parse_systemd_units(&out, "system"));
    }

    let mut containers = Vec::new();
    for runtime in ["podman", "docker"] {
        if let Ok(out) = run_cmd_timeout(
            runtime,
            &["ps", "-a", "--format", "json"],
            Duration::from_secs(5),
            MAX_LIST_CMD_BYTES,
        )
        .await
        {
            containers.extend(parse_container_ps_json(&out, runtime));
        }
    }

    if let Some(ref flt) = filter_low {
        systemd_services.retain(|s| {
            s.unit.to_lowercase().contains(flt) || s.description.to_lowercase().contains(flt)
        });
        containers.retain(|c| {
            c.name.to_lowercase().contains(flt)
                || c.image.to_lowercase().contains(flt)
                || c.id.to_lowercase().contains(flt)
        });
    }

    systemd_services.truncate(80);
    containers.truncate(80);

    let mut logs = None;
    if let Some(n_raw) = logs_lines
        && n_raw > 0
        && let Some(target) = filter_trimmed
    {
        if !is_safe_service_name(target) {
            return Err("service filter contains invalid characters for log lookup".to_owned());
        }
        let n_str = n_raw.clamp(1, 100).to_string();
        if let Some(c) = containers
            .iter()
            .find(|c| c.name.eq_ignore_ascii_case(target) || c.id.eq_ignore_ascii_case(target))
        {
            let target_name = if c.name.is_empty() { &c.id } else { &c.name };
            if is_safe_service_name(target_name)
                && let Ok(out) = run_cmd_timeout(
                    &c.runtime,
                    &["logs", "--tail", &n_str, target_name],
                    Duration::from_secs(5),
                    MAX_LOG_CMD_BYTES,
                )
                .await
            {
                logs = Some(truncate_bytes(&out, MAX_LOG_BYTES));
            }
        } else if let Some(svc) = systemd_services.iter().find(|s| {
            s.unit.eq_ignore_ascii_case(target)
                || s.unit.to_lowercase().starts_with(&target.to_lowercase())
        }) && is_safe_service_name(&svc.unit)
        {
            let scope_flag = if svc.scope == "system" {
                "--system"
            } else {
                "--user"
            };
            if let Ok(out) = run_cmd_timeout(
                "journalctl",
                &[scope_flag, "-u", &svc.unit, "-n", &n_str, "--no-pager"],
                Duration::from_secs(5),
                MAX_LOG_CMD_BYTES,
            )
            .await
            {
                logs = Some(truncate_bytes(&out, MAX_LOG_BYTES));
            }
        }
    }

    Ok(HomelabServicesSnapshot {
        systemd_services,
        containers,
        logs,
    })
}

pub(crate) async fn run_cmd_timeout(
    bin: &str,
    args: &[&str],
    timeout: Duration,
    max_bytes: usize,
) -> Result<String, String> {
    let mut cmd = Command::new(bin);
    cmd.args(args);
    run_command_timeout(cmd, bin, timeout, max_bytes).await
}

pub(crate) async fn run_command_timeout(
    cmd: Command,
    label: &str,
    timeout: Duration,
    max_bytes: usize,
) -> Result<String, String> {
    let (stdout_bytes, stderr_bytes, _truncated) =
        run_command_output_bounded(cmd, max_bytes, max_bytes, timeout)
            .await
            .map_err(|err| format!("`{label}`: {err}"))?;
    let stdout = String::from_utf8_lossy(&stdout_bytes);
    if stdout.trim().is_empty() && !stderr_bytes.is_empty() {
        Ok(String::from_utf8_lossy(&stderr_bytes).into_owned())
    } else {
        Ok(stdout.into_owned())
    }
}

fn truncate_bytes(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = s[..end].to_owned();
    out.push_str("\n… [truncated]");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_systemd_user_service_lines() {
        let sample = "\
redstart-server.service loaded active running Redstart ACP host server and Web UI
broken.service          loaded failed failed  Broken background worker
";
        let units = parse_systemd_units(sample, "user");
        assert_eq!(units.len(), 2);
        assert_eq!(units[0].unit, "redstart-server.service");
        assert_eq!(units[0].active, "active");
        assert_eq!(units[0].sub, "running");
        assert_eq!(units[0].description, "Redstart ACP host server and Web UI");
        assert_eq!(units[1].active, "failed");
    }

    #[test]
    fn parses_podman_array_and_docker_ndjson_ps() {
        let podman = r#"[{"Id":"abcdef1234567890","Names":["ollama"],"Image":"docker.io/ollama/ollama:latest","State":"running","Status":"Up 3 days","Ports":[{"host_port":11434,"container_port":11434}]}]"#;
        let p_items = parse_container_ps_json(podman, "podman");
        assert_eq!(p_items.len(), 1);
        assert_eq!(p_items[0].name, "ollama");
        assert_eq!(p_items[0].ports, "11434->11434");

        let docker = "{\"ID\":\"1234567890ab\",\"Names\":\"/caddy\",\"Image\":\"caddy:2\",\"State\":\"running\",\"Status\":\"Up 2 hours\",\"Ports\":\"0.0.0.0:80->80/tcp\"}\n";
        let d_items = parse_container_ps_json(docker, "docker");
        assert_eq!(d_items.len(), 1);
        assert_eq!(d_items[0].name, "caddy");
        assert_eq!(d_items[0].runtime, "docker");
    }

    #[test]
    fn validates_service_names_and_preview_ports() {
        assert!(is_safe_service_name("redstart-server.service"));
        assert!(is_safe_service_name("user@1000.service"));
        assert!(!is_safe_service_name("--system"));
        assert!(!is_safe_service_name("foo; rm -rf /"));
        assert!(validate_preview_ports(5173, None).is_ok());
        assert!(validate_preview_ports(5173, Some(8445)).is_ok());
        assert!(validate_preview_ports(80, None).is_err());
        assert!(validate_preview_ports(5173, Some(8444)).is_err());
        assert!(validate_preview_ports(5173, Some(443)).is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn run_cmd_timeout_bounds_output_and_reaps_timed_out_child() {
        let out = run_cmd_timeout(
            "sh",
            &["-c", "printf '%s' \"${REDSTART_TOKEN:-stripped}\""],
            Duration::from_secs(2),
            1024,
        )
        .await
        .expect("env check");
        assert_eq!(out, "stripped");

        let capped = run_cmd_timeout(
            "sh",
            &["-c", "head -c 4096 /dev/zero | tr '\\0' 'x'"],
            Duration::from_secs(2),
            128,
        )
        .await
        .expect("bounded output");
        assert_eq!(capped.len(), 128);

        let err = run_cmd_timeout("sh", &["-c", "sleep 30"], Duration::from_millis(80), 1024)
            .await
            .expect_err("must time out");
        assert!(err.contains("timed out"));
    }
}
