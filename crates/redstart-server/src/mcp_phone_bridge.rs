use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::Semaphore;
use tracing::info;

use crate::agent_quota::collect_agent_quotas;
use crate::homelab::is_safe_service_name;
use crate::homelab_telemetry::{collect_gpu_processes, collect_tailnet_peers};
use crate::mcp::McpContext;
use crate::workspace_cmd::run_command_stdout_bounded;
use crate::workspace_download::{
    MAX_DOWNLOAD_BYTES, open_regular_file_hardened, path_strip_prefix_compat,
    resolve_contained_download_path, sanitize_download_filename, strip_windows_verbatim_prefix,
};

const TAILDROP_TIMEOUT: Duration = Duration::from_secs(60);
const TAILDROP_MAX_OUTPUT_BYTES: usize = 32 * 1024;
const MAX_CONCURRENT_TAILDROPS: usize = 4;
const MAX_SPEAK_CHARS: usize = 1000;
const MAX_CLIPBOARD_CHARS: usize = 16 * 1024;

static TAILDROP_SEMAPHORE: Semaphore = Semaphore::const_new(MAX_CONCURRENT_TAILDROPS);

/// Additional Homelab & Phone-Bridge MCP tool definitions merged into `tools/list`.
#[must_use]
pub fn extra_tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "tailnet_peers",
            "description": "Returns live Tailscale peer inventory (online status, MagicDNS names, Tailscale IPs, OS, relay) via `tailscale status --json`.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "online_only": { "type": "boolean", "description": "If true, return only currently online peers." },
                    "filter": { "type": "string", "description": "Optional case-insensitive substring filter matching hostname, DNS name, OS, or IP." }
                }
            }
        }),
        json!({
            "name": "gpu_processes",
            "description": "Returns live GPU VRAM and compute/graphics process breakdown (`nvidia-smi` / `rocm-smi`) sorted by VRAM usage.",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "send_file_to_phone",
            "description": "Shares a workspace file with the user's connected Redstart phone/browser: previewable images, SVGs, audio, and video render inline in chat history with tap-to-zoom and optional download; other files (APK, PDF, archives) show an authenticated download prompt, or optionally transfer directly via Taildrop (`tailscale file cp`).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Path to the file inside `cwd` (relative or contained absolute path)." },
                    "cwd": { "type": "string", "description": "Optional workspace directory containing the file (defaults to server default_cwd)." },
                    "label": { "type": "string", "description": "Optional human-friendly description shown in the download prompt." },
                    "taildrop_target": { "type": "string", "description": "Optional Tailscale peer hostname/IP (from `tailnet_peers`) to also transfer directly via Taildrop." }
                },
                "required": ["path"]
            }
        }),
        json!({
            "name": "speak_on_phone",
            "description": "Speaks a short hands-free status announcement aloud on the user's connected Redstart Android phone or browser TTS.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "text": { "type": "string", "description": "Plain-text message to speak aloud (max 1000 chars)." },
                    "interrupt": { "type": "boolean", "description": "If true, stop any currently playing speech before speaking (default false)." }
                },
                "required": ["text"]
            }
        }),
        json!({
            "name": "copy_to_phone_clipboard",
            "description": "Pushes a one-tap copyable snippet (command, token, OTP, URL, output) to the user's connected Redstart Android phone or browser.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "text": { "type": "string", "description": "Text snippet to copy (max 16 KB)." },
                    "label": { "type": "string", "description": "Short description shown on the copy prompt (e.g. 'SSH command')." },
                    "sensitive": { "type": "boolean", "description": "If true, mask the preview and mark the Android clipboard entry as sensitive (hidden from OS clipboard previews)." }
                },
                "required": ["text"]
            }
        }),
        json!({
            "name": "agent_quota",
            "description": "Queries account quota and rolling rate-limit windows across configured ACP agents (`agy usage --json`, local Codex rollout rate limits, etc.) that ACP does not expose directly. Results are cached for 60 seconds unless `refresh=true`.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "agent_id": { "type": "string", "description": "Optional agent ID (e.g. 'agy', 'codex') to query a single agent; omit to query all configured agents." },
                    "refresh": { "type": "boolean", "description": "If true, bypass the 60-second cache and probe live." }
                }
            }
        }),
        crate::mcp_pty_suggest::tool_definition(),
    ]
}

fn truncate_chars(raw: &str, max_chars: usize) -> String {
    raw.trim().chars().take(max_chars).collect()
}

/// Dispatches Homelab & Phone-Bridge MCP tools. Returns `None` if `name` is not handled here.
pub async fn try_call_extra_tool(
    name: &str,
    args: &Value,
    cwd: &Path,
    ctx: &McpContext<'_>,
) -> Option<Result<String, String>> {
    match name {
        "tailnet_peers" => Some(handle_tailnet_peers(args).await),
        "gpu_processes" => Some(handle_gpu_processes().await),
        "send_file_to_phone" => Some(handle_send_file_to_phone(args, cwd, ctx).await),
        "speak_on_phone" => Some(handle_speak_on_phone(args, ctx)),
        "copy_to_phone_clipboard" => Some(handle_copy_to_phone_clipboard(args, ctx)),
        "suggest_terminal_command" => Some(
            crate::mcp_pty_suggest::handle_suggest_terminal_command(args, ctx),
        ),
        "agent_quota" => Some(handle_agent_quota(args, ctx).await),
        _ => None,
    }
}

async fn handle_tailnet_peers(args: &Value) -> Result<String, String> {
    let online_only = args
        .get("online_only")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let filter = args.get("filter").and_then(Value::as_str);
    let snapshot = collect_tailnet_peers(online_only, filter).await?;
    serde_json::to_string_pretty(&snapshot).map_err(|e| e.to_string())
}

async fn handle_gpu_processes() -> Result<String, String> {
    let snapshot = collect_gpu_processes().await?;
    serde_json::to_string_pretty(&snapshot).map_err(|e| e.to_string())
}

async fn handle_agent_quota(args: &Value, ctx: &McpContext<'_>) -> Result<String, String> {
    let Some(registry) = ctx.registry else {
        return Err("agent registry unavailable".to_owned());
    };
    let agent_id = args.get("agent_id").and_then(Value::as_str);
    let refresh = args
        .get("refresh")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let snapshot = collect_agent_quotas(registry, agent_id, refresh).await;
    serde_json::to_string_pretty(&snapshot).map_err(|e| e.to_string())
}

fn format_receive_file_cwd_and_path(
    canonical_cwd: &Path,
    canonical_file: &Path,
) -> (String, String) {
    let rel_path = path_strip_prefix_compat(canonical_file, canonical_cwd).map_or_else(
        || strip_windows_verbatim_prefix(&canonical_file.to_string_lossy()).replace('\\', "/"),
        |p| p.to_string_lossy().replace('\\', "/"),
    );
    let display_cwd = strip_windows_verbatim_prefix(&canonical_cwd.to_string_lossy()).into_owned();
    (display_cwd, rel_path)
}

async fn handle_send_file_to_phone(
    args: &Value,
    cwd: &Path,
    ctx: &McpContext<'_>,
) -> Result<String, String> {
    let raw_path = args
        .get("path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing required `path` argument".to_owned())?;

    let canonical_file = resolve_contained_download_path(cwd, raw_path).await?;
    let canonical_cwd = tokio::fs::canonicalize(cwd)
        .await
        .map_err(|_| "invalid workspace directory".to_owned())?;
    let (_file, meta) = open_regular_file_hardened(&canonical_file)
        .await
        .map_err(|_| "path must refer to a regular file".to_owned())?;
    let size_bytes = meta.len();
    if size_bytes > MAX_DOWNLOAD_BYTES {
        return Err(format!(
            "file exceeds maximum download size ({MAX_DOWNLOAD_BYTES} bytes)"
        ));
    }

    let (display_cwd, rel_path) = format_receive_file_cwd_and_path(&canonical_cwd, &canonical_file);
    let filename = sanitize_download_filename(
        canonical_file
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("download.bin"),
    );
    let label = truncate_chars(
        args.get("label")
            .and_then(Value::as_str)
            .unwrap_or(&filename),
        200,
    );

    let mut taildrop_note = String::new();
    if let Some(target) = args
        .get("taildrop_target")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if !is_safe_service_name(target) {
            return Err("invalid `taildrop_target` hostname or IP".to_owned());
        }
        let _permit = TAILDROP_SEMAPHORE
            .try_acquire()
            .map_err(|_| "too many concurrent Taildrop transfers; retry shortly".to_owned())?;
        let dest = format!("{target}:");
        let mut cmd = crate::pairing::tailscale_async_command();
        cmd.arg("file")
            .arg("cp")
            .arg("--")
            .arg(&canonical_file)
            .arg(&dest);
        run_command_stdout_bounded(cmd, TAILDROP_MAX_OUTPUT_BYTES, TAILDROP_TIMEOUT)
            .await
            .map_err(|err| format!("tailscale file cp failed: {err}"))?;
        taildrop_note = format!(" Sent via Taildrop to `{target}`.");
    }

    let frame = json!({
        "jsonrpc": "2.0",
        "method": "redstart/phone_action",
        "params": {
            "action": "receive_file",
            "cwd": display_cwd,
            "path": rel_path,
            "filename": filename,
            "sizeBytes": size_bytes,
            "label": label,
        }
    })
    .to_string();
    let receivers = ctx.phone_action_tx.send(frame).unwrap_or(0);
    info!(filename = %filename, size_bytes, receivers, "Dispatched MCP send_file_to_phone action");
    Ok(format!(
        "Dispatched download prompt for `{filename}` ({size_bytes} bytes) to {receivers} connected client(s).{taildrop_note}"
    ))
}

fn handle_speak_on_phone(args: &Value, ctx: &McpContext<'_>) -> Result<String, String> {
    let text = truncate_chars(
        args.get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| "missing required `text` argument".to_owned())?,
        MAX_SPEAK_CHARS,
    );
    if text.is_empty() {
        return Err("`text` must not be empty".to_owned());
    }
    let interrupt = args
        .get("interrupt")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let frame = json!({
        "jsonrpc": "2.0",
        "method": "redstart/phone_action",
        "params": {
            "action": "speak",
            "text": text,
            "interrupt": interrupt,
        }
    })
    .to_string();
    let receivers = ctx.phone_action_tx.send(frame).unwrap_or(0);
    info!(
        chars = text.len(),
        interrupt, receivers, "Dispatched MCP speak_on_phone action"
    );
    Ok(format!(
        "Dispatched speech announcement to {receivers} connected client(s)."
    ))
}

fn handle_copy_to_phone_clipboard(args: &Value, ctx: &McpContext<'_>) -> Result<String, String> {
    let raw_text = args
        .get("text")
        .and_then(Value::as_str)
        .ok_or_else(|| "missing required `text` argument".to_owned())?;
    let text: String = raw_text.chars().take(MAX_CLIPBOARD_CHARS).collect();
    if text.is_empty() {
        return Err("`text` must not be empty".to_owned());
    }
    let label = truncate_chars(
        args.get("label")
            .and_then(Value::as_str)
            .unwrap_or("Snippet from workstation"),
        200,
    );
    let sensitive = args
        .get("sensitive")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let frame = json!({
        "jsonrpc": "2.0",
        "method": "redstart/phone_action",
        "params": {
            "action": "copy_clipboard",
            "text": text,
            "label": label,
            "sensitive": sensitive,
        }
    })
    .to_string();
    let receivers = ctx.phone_action_tx.send(frame).unwrap_or(0);
    info!(label = %label, sensitive, receivers, "Dispatched MCP copy_to_phone_clipboard action");
    Ok(format!(
        "Dispatched one-tap copy prompt (`{label}`) to {receivers} connected client(s)."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};
    use tokio::sync::broadcast;

    #[tokio::test]
    async fn dispatches_speak_clipboard_and_send_file_phone_actions() {
        let dir = std::env::temp_dir().join(format!(
            "redstart-mcp-bridge-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("time")
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("mkdir");
        std::fs::write(dir.join("report.txt"), b"hello world").expect("write");

        let (tx, mut rx) = broadcast::channel(8);
        let ctx = McpContext {
            default_cwd: &dir,
            running_agents: vec![],
            phone_action_tx: &tx,
            db: None,
            scheduler: None,
            registry: None,
            host_metrics: None,
            fleet_hop: 0,
            pending_ops: None,
            waits: None,
            correlation: None,
            mesh: None,
            lsp: None,
            vdisplay: None,
        };

        let speak_res = try_call_extra_tool(
            "speak_on_phone",
            &json!({"text": "Build succeeded", "interrupt": true}),
            &dir,
            &ctx,
        )
        .await
        .expect("handled")
        .expect("ok");
        assert!(speak_res.contains("1 connected client"));
        let f1: Value = serde_json::from_str(&rx.recv().await.expect("rx")).expect("json");
        assert_eq!(f1["params"]["action"], "speak");
        assert_eq!(f1["params"]["interrupt"], true);

        let clip_res = try_call_extra_tool(
            "copy_to_phone_clipboard",
            &json!({"text": "gh auth login", "label": "Auth CLI", "sensitive": true}),
            &dir,
            &ctx,
        )
        .await
        .expect("handled")
        .expect("ok");
        assert!(clip_res.contains("Auth CLI"));
        let f2: Value = serde_json::from_str(&rx.recv().await.expect("rx")).expect("json");
        assert_eq!(f2["params"]["action"], "copy_clipboard");
        assert_eq!(f2["params"]["sensitive"], true);

        let file_res = try_call_extra_tool(
            "send_file_to_phone",
            &json!({"path": "report.txt", "label": "Build log"}),
            &dir,
            &ctx,
        )
        .await
        .expect("handled")
        .expect("ok");
        assert!(file_res.contains("report.txt"));
        let f3: Value = serde_json::from_str(&rx.recv().await.expect("rx")).expect("json");
        assert_eq!(f3["params"]["action"], "receive_file");
        assert_eq!(f3["params"]["filename"], "report.txt");
        assert_eq!(f3["params"]["sizeBytes"], 11);

        // Traversal outside workspace must be rejected!
        let err = try_call_extra_tool(
            "send_file_to_phone",
            &json!({"path": "../etc/passwd"}),
            &dir,
            &ctx,
        )
        .await
        .expect("handled")
        .expect_err("must reject traversal");
        assert!(err.contains("workspace"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn send_file_to_phone_accepts_contained_absolute_path_in_symlinked_workspace() {
        let base = std::env::temp_dir().join(format!(
            "redstart-mcp-symlink-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("time")
                .as_nanos()
        ));
        let real_repo = base.join("real/repo");
        let link_repo = base.join("link-repo");
        std::fs::create_dir_all(&real_repo).expect("mkdir");
        std::fs::write(real_repo.join("app-debug.apk"), b"apk-bytes").expect("write");
        std::os::unix::fs::symlink(&real_repo, &link_repo).expect("symlink");

        let (tx, mut rx) = broadcast::channel(8);
        let ctx = McpContext {
            default_cwd: &link_repo,
            running_agents: vec![],
            phone_action_tx: &tx,
            db: None,
            scheduler: None,
            registry: None,
            host_metrics: None,
            fleet_hop: 0,
            pending_ops: None,
            waits: None,
            correlation: None,
            mesh: None,
            lsp: None,
            vdisplay: None,
        };

        let abs_via_symlink = link_repo
            .join("app-debug.apk")
            .to_string_lossy()
            .into_owned();
        let res = try_call_extra_tool(
            "send_file_to_phone",
            &json!({"path": abs_via_symlink}),
            &link_repo,
            &ctx,
        )
        .await
        .expect("handled")
        .expect("contained absolute path through symlinked cwd must succeed");
        assert!(res.contains("app-debug.apk"));

        let frame: Value = serde_json::from_str(&rx.recv().await.expect("rx")).expect("json");
        assert_eq!(frame["params"]["action"], "receive_file");
        assert_eq!(frame["params"]["path"], "app-debug.apk");
        assert_eq!(frame["params"]["filename"], "app-debug.apk");

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn receive_file_strips_windows_verbatim_prefixes_for_cwd_and_external_artifact_paths() {
        let (cwd, path) = format_receive_file_cwd_and_path(
            Path::new(r"\\?\C:\Users\Brad\repo"),
            Path::new(r"\\?\C:\Users\Brad\.gemini\antigravity-cli\brain\conv\plan.md"),
        );
        assert_eq!(cwd, r"C:\Users\Brad\repo");
        assert_eq!(
            path,
            "C:/Users/Brad/.gemini/antigravity-cli/brain/conv/plan.md"
        );
        assert!(!path.starts_with("//?/"));
        assert!(!cwd.starts_with(r"\\?\"));
    }
}
