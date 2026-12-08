use std::path::{Path, PathBuf};
use std::sync::{LazyLock, RwLock};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::process::Command;

use crate::fleet_store::now_epoch_secs;
use crate::homelab::is_safe_service_name;
use crate::host_identity::current_host_identity;
use crate::mcp::McpContext;
use crate::mcp_ops::{
    PendingHumanOpPublic, PendingOpGuard, broadcast_op_resolved, broadcast_phone_op,
};
use crate::workspace_cmd::run_command_output_bounded;

const OP_EXEC_TIMEOUT: Duration = Duration::from_secs(30);
const OP_MAX_OUTPUT_BYTES: usize = 32 * 1024;
const VALID_HOMELAB_OPS: &[&str] = &[
    "restart_service",
    "restart_container",
    "run_backup",
    "deploy_build",
];

#[derive(Debug, Clone)]
enum PreparedHomelabCommand {
    SystemctlRestart { scope: String, unit: String },
    ContainerRestart { runtime: String, container: String },
    OpsScript { script_path: PathBuf },
}

impl PreparedHomelabCommand {
    fn preview(&self) -> String {
        match self {
            Self::SystemctlRestart { scope, unit } => {
                if scope == "system" {
                    format!("systemctl restart {unit}")
                } else {
                    format!("systemctl --user restart {unit}")
                }
            }
            Self::ContainerRestart { runtime, container } => {
                format!("{runtime} restart {container}")
            }
            Self::OpsScript { script_path } => script_path.display().to_string(),
        }
    }
}

struct ParsedHomelabOp {
    op: String,
    target: String,
    reason: String,
    scope: String,
    timeout_secs: u64,
    prepared: PreparedHomelabCommand,
}

/// Validates an allowlisted homelab ops script name (no path separators or leading dot/dash).
#[must_use]
pub fn is_safe_script_name(name: &str) -> bool {
    let trimmed = name.trim();
    !trimmed.is_empty()
        && trimmed.len() <= 64
        && !trimmed.starts_with('.')
        && !trimmed.starts_with('-')
        && trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

fn parse_homelab_op_args(args: &Value) -> Result<ParsedHomelabOp, String> {
    let op = args
        .get("op")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing required `op` argument".to_owned())?;
    if !VALID_HOMELAB_OPS.contains(&op) {
        return Err(format!(
            "unsupported homelab_op `{op}` (expected one of: {})",
            VALID_HOMELAB_OPS.join(", ")
        ));
    }
    let target = args
        .get("target")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing required `target` argument".to_owned())?;
    let reason: String = args
        .get("reason")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing required `reason` argument".to_owned())?
        .chars()
        .take(400)
        .collect();
    let scope = args
        .get("scope")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("user");
    let runtime_arg = args
        .get("runtime")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let timeout_secs = args
        .get("timeout_secs")
        .and_then(Value::as_u64)
        .unwrap_or(120)
        .clamp(1, 300);
    let prepared = prepare_homelab_command(op, target, scope, runtime_arg)?;
    Ok(ParsedHomelabOp {
        op: op.to_owned(),
        target: target.to_owned(),
        reason,
        scope: scope.to_owned(),
        timeout_secs,
        prepared,
    })
}

/// MCP handler for approval-gated `homelab_op`.
pub async fn handle_homelab_op(args: &Value, ctx: &McpContext<'_>) -> Result<String, String> {
    let store = ctx
        .pending_ops
        .ok_or_else(|| "pending human ops store unavailable".to_owned())?;
    let parsed = parse_homelab_op_args(args)?;
    let preview = parsed.prepared.preview();
    let timeout = Duration::from_secs(parsed.timeout_secs);
    let now = now_epoch_secs();
    let expires_at = now.saturating_add(i64::try_from(parsed.timeout_secs).unwrap_or(120));
    let host_name = current_host_identity().host_name;

    let draft = PendingHumanOpPublic {
        id: String::new(),
        kind: "homelab_op".to_owned(),
        input_kind: None,
        title: format!("Approve {}: {}", parsed.op, parsed.target),
        prompt: parsed.reason.clone(),
        options: Vec::new(),
        op: Some(parsed.op.clone()),
        target: Some(parsed.target.clone()),
        scope: Some(parsed.scope.clone()),
        reason: Some(parsed.reason),
        command_preview: Some(preview.clone()),
        host_name: host_name.clone(),
        created_at: now,
        expires_at,
    };
    let (public, rx) = store.register_with_timeout(draft, timeout)?;
    let mut guard = PendingOpGuard::new(store, ctx.phone_action_tx, public.id.clone());
    broadcast_phone_op(ctx, "homelab_op_approval", &public);

    let approved = if let Ok(Ok(resp)) = tokio::time::timeout(timeout, rx).await {
        guard.disarm();
        broadcast_op_resolved(ctx, &public.id);
        Some(resp.approved)
    } else {
        drop(guard);
        None
    };

    match approved {
        None => serde_json::to_string_pretty(&json!({
            "id": public.id,
            "op": parsed.op,
            "target": parsed.target,
            "host_name": host_name,
            "command_preview": preview,
            "status": "timed_out",
            "executed": false
        }))
        .map_err(|e| e.to_string()),
        Some(false) => serde_json::to_string_pretty(&json!({
            "id": public.id,
            "op": parsed.op,
            "target": parsed.target,
            "host_name": host_name,
            "command_preview": preview,
            "status": "denied",
            "executed": false
        }))
        .map_err(|e| e.to_string()),
        Some(true) => {
            let exec = execute_homelab_command(&parsed.prepared).await?;
            serde_json::to_string_pretty(&json!({
                "id": public.id,
                "op": parsed.op,
                "target": parsed.target,
                "host_name": host_name,
                "command_preview": preview,
                "status": if exec.success { "succeeded" } else { "failed" },
                "executed": true,
                "success": exec.success,
                "truncated": exec.truncated,
                "stdout": exec.stdout,
                "stderr": exec.stderr
            }))
            .map_err(|e| e.to_string())
        }
    }
}

fn prepare_homelab_command(
    op: &str,
    target: &str,
    scope: &str,
    runtime_arg: Option<&str>,
) -> Result<PreparedHomelabCommand, String> {
    match op {
        "restart_service" => {
            if !is_safe_service_name(target) {
                return Err(format!("invalid systemd service name `{target}`"));
            }
            if scope != "user" && scope != "system" {
                return Err("`scope` must be 'user' or 'system'".to_owned());
            }
            Ok(PreparedHomelabCommand::SystemctlRestart {
                scope: scope.to_owned(),
                unit: target.to_owned(),
            })
        }
        "restart_container" => {
            if !is_safe_service_name(target) {
                return Err(format!("invalid container name `{target}`"));
            }
            let runtime = match runtime_arg {
                Some("podman") => "podman".to_owned(),
                Some("docker") => "docker".to_owned(),
                Some(other) => {
                    return Err(format!(
                        "invalid container runtime `{other}` (expected 'podman' or 'docker')"
                    ));
                }
                None => detect_container_runtime(),
            };
            Ok(PreparedHomelabCommand::ContainerRestart {
                runtime,
                container: target.to_owned(),
            })
        }
        "run_backup" => {
            let path = resolve_allowlisted_ops_script("backup", target)?;
            Ok(PreparedHomelabCommand::OpsScript { script_path: path })
        }
        "deploy_build" => {
            let path = resolve_allowlisted_ops_script("deploy", target)?;
            Ok(PreparedHomelabCommand::OpsScript { script_path: path })
        }
        _ => Err(format!("unsupported homelab_op `{op}`")),
    }
}

fn detect_container_runtime() -> String {
    for bin in ["podman", "docker"] {
        if std::env::var_os("PATH")
            .is_some_and(|paths| std::env::split_paths(&paths).any(|dir| dir.join(bin).is_file()))
        {
            return bin.to_owned();
        }
    }
    "podman".to_owned()
}

static OPS_DIR_OVERRIDE: LazyLock<RwLock<Option<PathBuf>>> = LazyLock::new(|| RwLock::new(None));

/// Overrides the allowlisted homelab ops scripts root directory (useful in tests or custom installs).
pub fn set_ops_dir_override(dir: Option<PathBuf>) {
    let mut guard = OPS_DIR_OVERRIDE
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *guard = dir;
}

fn ops_root_dir() -> PathBuf {
    if let Some(dir) = OPS_DIR_OVERRIDE
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
    {
        return dir;
    }
    if let Ok(custom) = std::env::var("REDSTART_OPS_DIR") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME")
        && !xdg.trim().is_empty()
    {
        return PathBuf::from(xdg).join("redstart").join("ops");
    }
    if let Ok(home) = std::env::var("HOME")
        && !home.trim().is_empty()
    {
        return PathBuf::from(home)
            .join(".config")
            .join("redstart")
            .join("ops");
    }
    PathBuf::from(".config/redstart/ops")
}

/// Validates and resolves an allowlisted non-symlink, non-group/world-writable executable script.
pub fn resolve_allowlisted_ops_script(subdir: &str, target: &str) -> Result<PathBuf, String> {
    if !is_safe_script_name(target) {
        return Err(format!(
            "invalid script name `{target}` (allowed: A-Z, a-z, 0-9, . _ -, no leading . or -)"
        ));
    }
    let root = ops_root_dir();
    let dir = root.join(subdir);
    let dir_meta = std::fs::symlink_metadata(&dir).map_err(|_| {
        format!(
            "allowlisted ops directory `{}` does not exist",
            dir.display()
        )
    })?;
    if dir_meta.file_type().is_symlink() || !dir_meta.is_dir() {
        return Err(format!(
            "allowlisted ops directory `{}` must be a real directory (not a symlink)",
            dir.display()
        ));
    }
    let script_path = dir.join(target);
    verify_script_metadata(&script_path)?;
    Ok(script_path)
}

fn verify_script_metadata(script_path: &Path) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(script_path).map_err(|_| {
        format!(
            "allowlisted ops script `{}` not found",
            script_path.display()
        )
    })?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(format!(
            "ops script `{}` must be a regular non-symlink file",
            script_path.display()
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = meta.permissions().mode();
        if mode & 0o111 == 0 {
            return Err(format!(
                "ops script `{}` is not executable (chmod +x required)",
                script_path.display()
            ));
        }
        if mode & 0o022 != 0 {
            return Err(format!(
                "ops script `{}` must not be group- or world-writable (chmod go-w required)",
                script_path.display()
            ));
        }
    }
    Ok(())
}

struct ExecOutput {
    success: bool,
    truncated: bool,
    stdout: String,
    stderr: String,
}

async fn execute_homelab_command(cmd: &PreparedHomelabCommand) -> Result<ExecOutput, String> {
    let process = match cmd {
        PreparedHomelabCommand::SystemctlRestart { scope, unit } => {
            let mut c = Command::new("systemctl");
            if scope != "system" {
                c.arg("--user");
            }
            c.arg("restart").arg(unit);
            c
        }
        PreparedHomelabCommand::ContainerRestart { runtime, container } => {
            let mut c = Command::new(runtime);
            c.arg("restart").arg(container);
            c
        }
        PreparedHomelabCommand::OpsScript { script_path } => {
            // Re-verify metadata immediately before execution to defend against TOCTOU swaps.
            verify_script_metadata(script_path)?;
            Command::new(script_path)
        }
    };
    match run_command_output_bounded(
        process,
        OP_MAX_OUTPUT_BYTES,
        OP_MAX_OUTPUT_BYTES,
        OP_EXEC_TIMEOUT,
    )
    .await
    {
        Ok((stdout, stderr, truncated)) => Ok(ExecOutput {
            success: true,
            truncated,
            stdout: String::from_utf8_lossy(&stdout).trim().to_owned(),
            stderr: String::from_utf8_lossy(&stderr).trim().to_owned(),
        }),
        Err(err) => Ok(ExecOutput {
            success: false,
            truncated: false,
            stdout: String::new(),
            stderr: err,
        }),
    }
}
