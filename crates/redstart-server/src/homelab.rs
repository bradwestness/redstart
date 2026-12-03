use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use serde_json::Value;
use tokio::process::Command;
use tracing::{info, warn};

const MAX_LOG_BYTES: usize = 16 * 1024;
const PREVIEW_PORT_MIN: u16 = 8445;
const PREVIEW_PORT_MAX: u16 = 8999;

static PREVIEW_GEN: AtomicU64 = AtomicU64::new(1);
static ACTIVE_PREVIEWS: LazyLock<Mutex<HashMap<u16, ActivePreview>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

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

/// An active ephemeral Tailscale Serve preview managed by `expose_preview`.
#[derive(Debug, Clone, Serialize)]
pub struct ActivePreview {
    pub https_port: u16,
    pub local_port: u16,
    pub url: String,
    pub label: String,
    pub started_at: u64,
    pub expires_at: u64,
    #[serde(skip_serializing)]
    generation: u64,
}

fn unix_now_u64() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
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

/// Validates local and preview HTTPS ports for `expose_preview`.
pub fn validate_preview_ports(local_port: u16, https_port: Option<u16>) -> Result<(), String> {
    if local_port < 1024 {
        return Err("local_port must be an unprivileged port (1024..=65535)".to_owned());
    }
    if let Some(hp) = https_port
        && !(PREVIEW_PORT_MIN..=PREVIEW_PORT_MAX).contains(&hp)
    {
        return Err(format!(
            "https_port must be in {PREVIEW_PORT_MIN}..={PREVIEW_PORT_MAX} (reserving 443 and 8444)"
        ));
    }
    Ok(())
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

/// Lists all currently tracked ephemeral Tailscale Serve previews.
#[must_use]
pub fn list_active_previews() -> Vec<ActivePreview> {
    let now = unix_now_u64();
    let mut guard = ACTIVE_PREVIEWS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.retain(|_, p| p.expires_at > now);
    let mut items: Vec<ActivePreview> = guard.values().cloned().collect();
    items.sort_by_key(|p| p.https_port);
    items
}

/// Exposes a local loopback port (`127.0.0.1:<local_port>`) over private Tailscale Serve HTTPS
/// with automatic TTL cleanup.
pub async fn start_tailscale_preview(
    local_port: u16,
    requested_https_port: Option<u16>,
    ttl_minutes: u64,
    label: Option<&str>,
) -> Result<ActivePreview, String> {
    validate_preview_ports(local_port, requested_https_port)?;
    let ttl_mins = ttl_minutes.clamp(1, 240);
    let dns_name = detect_tailscale_dns_name().await?;

    let https_port = if let Some(p) = requested_https_port {
        p
    } else {
        let guard = ACTIVE_PREVIEWS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        (PREVIEW_PORT_MIN..=PREVIEW_PORT_MAX)
            .find(|p| !guard.contains_key(p))
            .ok_or_else(|| "no free preview HTTPS ports available".to_owned())?
    };

    let https_arg = format!("--https={https_port}");
    let target_url = format!("http://127.0.0.1:{local_port}");
    run_cmd_timeout(
        "tailscale",
        &["serve", "--bg", &https_arg, &target_url],
        Duration::from_secs(10),
    )
    .await
    .map_err(|err| format!("tailscale serve failed: {err}"))?;

    let now = unix_now_u64();
    let expires_at = now.saturating_add(ttl_mins.saturating_mul(60));
    let url = format!("https://{dns_name}:{https_port}/");
    let generation = PREVIEW_GEN.fetch_add(1, Ordering::Relaxed);
    let preview = ActivePreview {
        https_port,
        local_port,
        url,
        label: label
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map_or_else(|| format!("Preview :{local_port}"), ToOwned::to_owned),
        started_at: now,
        expires_at,
        generation,
    };

    {
        let mut guard = ACTIVE_PREVIEWS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.insert(https_port, preview.clone());
    }

    info!(
        https_port,
        local_port,
        ttl_mins,
        url = %preview.url,
        "Started ephemeral Tailscale Serve preview"
    );

    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(ttl_mins.saturating_mul(60))).await;
        let should_stop = {
            let mut guard = ACTIVE_PREVIEWS
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            match guard.get(&https_port) {
                Some(cur) if cur.generation == generation => {
                    guard.remove(&https_port);
                    true
                }
                _ => false,
            }
        };
        if should_stop {
            let flag = format!("--https={https_port}");
            if let Err(err) = run_cmd_timeout(
                "tailscale",
                &["serve", &flag, "off"],
                Duration::from_secs(10),
            )
            .await
            {
                warn!(https_port, error = %err, "Failed cleaning up expired Tailscale preview");
            } else {
                info!(https_port, "Cleaned up expired Tailscale Serve preview");
            }
        }
    });

    Ok(preview)
}

/// Stops an active ephemeral Tailscale Serve preview on `https_port`.
pub async fn stop_tailscale_preview(https_port: u16) -> Result<bool, String> {
    if !(PREVIEW_PORT_MIN..=PREVIEW_PORT_MAX).contains(&https_port) {
        return Err(format!(
            "refusing to stop non-preview port {https_port} (allowed range {PREVIEW_PORT_MIN}..={PREVIEW_PORT_MAX})"
        ));
    }
    let removed = {
        let mut guard = ACTIVE_PREVIEWS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.remove(&https_port).is_some()
    };
    let flag = format!("--https={https_port}");
    run_cmd_timeout(
        "tailscale",
        &["serve", &flag, "off"],
        Duration::from_secs(10),
    )
    .await
    .map_err(|err| format!("tailscale serve off failed: {err}"))?;
    info!(https_port, "Stopped Tailscale Serve preview");
    Ok(removed)
}

async fn detect_tailscale_dns_name() -> Result<String, String> {
    let stdout = run_cmd_timeout(
        "tailscale",
        &["status", "--self", "--json"],
        Duration::from_secs(5),
    )
    .await
    .map_err(|err| format!("failed querying tailscale status: {err}"))?;
    let val: Value =
        serde_json::from_str(&stdout).map_err(|err| format!("invalid tailscale json: {err}"))?;
    val.get("Self")
        .and_then(|s| s.get("DNSName"))
        .and_then(Value::as_str)
        .map(|s| s.trim().trim_end_matches('.').to_owned())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "tailscale status missing Self.DNSName (is MagicDNS enabled?)".to_owned())
}

async fn run_cmd_timeout(bin: &str, args: &[&str], timeout: Duration) -> Result<String, String> {
    let mut cmd = Command::new(bin);
    cmd.args(args);
    let output = tokio::time::timeout(timeout, cmd.output())
        .await
        .map_err(|_| format!("`{bin}` timed out"))?
        .map_err(|err| format!("failed spawning `{bin}`: {err}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(stderr.trim().to_owned());
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    if stdout.trim().is_empty() && !output.stderr.is_empty() {
        Ok(String::from_utf8_lossy(&output.stderr).into_owned())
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
}
