//! Wire framing, tool schemas, and agent-ID helpers for multiplexed cross-host
//! Remote-Agent Sessions (`Host A -> Host B` single outbound WebSocket tunnel).

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// Current protocol version negotiated in `Hello` / `HelloAck`.
pub const REMOTE_TUNNEL_PROTOCOL_VERSION: u32 = 1;

/// Maximum serialized byte size of a single tunnel WebSocket text frame (16 MiB).
pub const MAX_TUNNEL_FRAME_BYTES: usize = 16 * 1024 * 1024;

/// Maximum length of an `AgentRegistry` agent ID (`registry::is_valid_agent_id`).
const MAX_REMOTE_AGENT_ID_LEN: usize = 64;

/// MCP server name injected on Host B for reverse workspace tools.
pub const REMOTE_WS_MCP_NAME: &str = "redstart-remote-ws";

/// System-prompt guidance appended on Host B so the remote ACP agent uses `ws_*`
/// tools against Host A's repository rather than its own empty local scratch dir.
pub const REMOTE_WS_SYSTEM_PROMPT: &str = "REMOTE WORKSPACE ATTACHED (`redstart-remote-ws` MCP): Your local working directory on this host is an empty scratch folder. The user's actual repository lives on a remote machine and is exposed exclusively through the `redstart-remote-ws` MCP tools (`ws_read`, `ws_edit`, `ws_write`, `ws_grep`, `ws_glob`, `ws_exec`, `ws_git_status`, `ws_git_diff`). ALWAYS use those `ws_*` tools for reading, searching, editing, git, and running build/test commands — NEVER inspect or modify files in your local scratch directory.";

/// Tagged JSON envelope multiplexed over a single Tailscale WebSocket between
/// Host A (workspace + session owner) and Host B (ACP compute host).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TunnelFrame {
    /// Initial handshake sent by Host A immediately after WebSocket connect/reconnect.
    Hello {
        tunnel_id: String,
        host_id: String,
        host_name: String,
        agent_id: String,
        #[serde(default)]
        workspace_cwd_label: String,
        #[serde(default)]
        after_seq: u64,
        #[serde(default = "default_protocol_version")]
        protocol_version: u32,
    },
    /// Handshake acknowledgement returned by Host B.
    HelloAck {
        tunnel_id: String,
        resumed: bool,
        agent_id: String,
        latest_seq: u64,
        #[serde(default = "default_protocol_version")]
        protocol_version: u32,
    },
    /// Forward client -> agent ACP JSON-RPC line (Host A -> Host B).
    AcpIn { line: String },
    /// Forward agent -> client sequenced ACP JSON-RPC line (Host B -> Host A).
    AcpOut { seq: u64, line: String },
    /// Periodic or explicit watermark acknowledging received `AcpOut` sequence numbers.
    AcpAck { seq: u64 },
    /// Reverse workspace MCP tool call (Host B -> Host A).
    WsRpcReq {
        rpc_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        tool: String,
        #[serde(default)]
        args: Value,
        #[serde(default)]
        idempotent: bool,
        /// `true` when Host B is re-probing a call that was already sent prior to a reconnect.
        #[serde(default)]
        replay: bool,
    },
    /// Reverse workspace MCP tool response (Host A -> Host B).
    WsRpcRes {
        rpc_id: String,
        ok: bool,
        #[serde(default)]
        content: Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Cancels an in-flight reverse workspace tool call on Host A (Host B -> Host A).
    WsRpcCancel { rpc_id: String },
    /// Bidirectional application keepalive (prevents `tailscale serve` idle timeouts).
    Ping { ts_ms: u64 },
    /// Keepalive response echoing `ts_ms`.
    Pong { ts_ms: u64 },
    /// Fatal or informational tunnel-level error.
    Error { code: String, message: String },
}

const fn default_protocol_version() -> u32 {
    REMOTE_TUNNEL_PROTOCOL_VERSION
}

/// Encodes a [`TunnelFrame`] into a compact JSON string, enforcing [`MAX_TUNNEL_FRAME_BYTES`].
///
/// # Errors
/// Returns an error if serialization fails or exceeds [`MAX_TUNNEL_FRAME_BYTES`].
pub fn encode_tunnel_frame(frame: &TunnelFrame) -> anyhow::Result<String> {
    let raw = serde_json::to_string(frame)?;
    if raw.len() > MAX_TUNNEL_FRAME_BYTES {
        anyhow::bail!(
            "tunnel frame exceeds maximum size ({} > {MAX_TUNNEL_FRAME_BYTES} bytes)",
            raw.len()
        );
    }
    Ok(raw)
}

/// Decodes a [`TunnelFrame`] from a WebSocket text payload, enforcing [`MAX_TUNNEL_FRAME_BYTES`].
///
/// # Errors
/// Returns an error if the payload exceeds [`MAX_TUNNEL_FRAME_BYTES`] or is invalid JSON.
pub fn parse_tunnel_frame(raw: &str) -> anyhow::Result<TunnelFrame> {
    if raw.len() > MAX_TUNNEL_FRAME_BYTES {
        anyhow::bail!(
            "tunnel frame exceeds maximum size ({} > {MAX_TUNNEL_FRAME_BYTES} bytes)",
            raw.len()
        );
    }
    Ok(serde_json::from_str(raw)?)
}

/// Returns `true` when `tool` is a pure read-only workspace RPC that can safely be
/// re-dispatched after a transient tunnel disconnect.
#[must_use]
pub fn is_idempotent_ws_tool(tool: &str) -> bool {
    matches!(
        tool,
        "ws_read" | "ws_grep" | "ws_glob" | "ws_git_status" | "ws_git_diff"
    )
}

/// Returns `true` when `tool` is one of the supported remote workspace MCP tools.
#[must_use]
pub fn is_known_ws_tool(tool: &str) -> bool {
    matches!(
        tool,
        "ws_read"
            | "ws_edit"
            | "ws_write"
            | "ws_grep"
            | "ws_glob"
            | "ws_exec"
            | "ws_git_status"
            | "ws_git_diff"
    )
}

/// Builds a deterministic, collision-resistant local `AgentRegistry` ID for a peer-backed
/// remote agent that strictly satisfies `[a-z0-9_-]{1,64}` (safe in `/acp/{agent}` paths,
/// SQLite `session_meta.agent_id`, Web `data-agent-id`, and Android `ServerUrlResolver`).
#[must_use]
pub fn build_remote_agent_id(peer_key: &str, peer_name: &str, remote_agent_id: &str) -> String {
    let slug_host = sanitize_id_slug(peer_name, 16);
    let slug_agent = sanitize_id_slug(remote_agent_id, 20);
    let mut hasher = Sha256::new();
    hasher.update(peer_key.trim().as_bytes());
    hasher.update(b"\0");
    hasher.update(remote_agent_id.trim().as_bytes());
    let digest = hasher.finalize();
    let short_hash = format!(
        "{:02x}{:02x}{:02x}{:02x}",
        digest[0], digest[1], digest[2], digest[3]
    );
    let host_part = if slug_host.is_empty() {
        "peer"
    } else {
        slug_host.as_str()
    };
    let agent_part = if slug_agent.is_empty() {
        "agent"
    } else {
        slug_agent.as_str()
    };
    let raw = format!("remote_{host_part}_{agent_part}_{short_hash}");
    if raw.len() <= MAX_REMOTE_AGENT_ID_LEN {
        raw
    } else {
        raw[..MAX_REMOTE_AGENT_ID_LEN].to_owned()
    }
}

fn sanitize_id_slug(raw: &str, max_len: usize) -> String {
    let mut out = String::with_capacity(raw.len().min(max_len));
    let mut prev_dash = false;
    for ch in raw.chars() {
        if out.len() >= max_len {
            break;
        }
        let lc = ch.to_ascii_lowercase();
        if lc.is_ascii_lowercase() || lc.is_ascii_digit() {
            out.push(lc);
            prev_dash = false;
        } else if !out.is_empty() && !prev_dash && out.len() + 1 < max_len {
            out.push('-');
            prev_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

/// Returns the MCP `tools/list` schema array for the `redstart-remote-ws` loopback MCP server.
#[must_use]
pub fn remote_ws_tool_definitions() -> Value {
    json!([
        {
            "name": "ws_read",
            "description": "Read a file (with optional 1-based line range) or list a directory inside the remote workspace.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Relative path within the workspace (default: '.')." },
                    "start_line": { "type": "integer", "minimum": 1, "description": "Optional 1-based inclusive start line." },
                    "end_line": { "type": "integer", "minimum": 1, "description": "Optional 1-based inclusive end line." }
                }
            }
        },
        {
            "name": "ws_edit",
            "description": "Apply a single exact-match search-and-replace edit to a file in the remote workspace and return a unified diff.",
            "inputSchema": {
                "type": "object",
                "required": ["path", "old_text", "new_text"],
                "properties": {
                    "path": { "type": "string" },
                    "old_text": { "type": "string", "description": "Exact existing text to replace (must match uniquely)." },
                    "new_text": { "type": "string", "description": "Replacement text." }
                }
            }
        },
        {
            "name": "ws_write",
            "description": "Create or overwrite a text file inside the remote workspace (creating parent directories as needed).",
            "inputSchema": {
                "type": "object",
                "required": ["path", "content"],
                "properties": {
                    "path": { "type": "string" },
                    "content": { "type": "string" }
                }
            }
        },
        {
            "name": "ws_grep",
            "description": "Search file contents in the remote workspace using ripgrep / regex.",
            "inputSchema": {
                "type": "object",
                "required": ["pattern"],
                "properties": {
                    "pattern": { "type": "string" },
                    "path": { "type": "string", "description": "Optional relative subdirectory or file." },
                    "glob": { "type": "string", "description": "Optional file glob filter (e.g. '*.rs')." },
                    "case_sensitive": { "type": "boolean", "default": true }
                }
            }
        },
        {
            "name": "ws_glob",
            "description": "List files in the remote workspace matching a glob pattern or substring.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "pattern": { "type": "string", "description": "Glob pattern such as '**/*.rs' or '*.ts'." },
                    "path": { "type": "string", "description": "Optional relative subdirectory." }
                }
            }
        },
        {
            "name": "ws_exec",
            "description": "Run a shell command inside the remote workspace root (e.g. build, test, lint, git).",
            "inputSchema": {
                "type": "object",
                "required": ["command"],
                "properties": {
                    "command": { "type": "string" },
                    "timeout_secs": { "type": "integer", "minimum": 1, "maximum": 120, "default": 30 }
                }
            }
        },
        {
            "name": "ws_git_status",
            "description": "Return `git status --short --branch` for the remote workspace.",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        },
        {
            "name": "ws_git_diff",
            "description": "Return a bounded `git diff` for the remote workspace.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Optional relative file or directory path." },
                    "staged": { "type": "boolean", "default": false }
                }
            }
        }
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tunnel_frame_round_trips_all_variants() {
        let frames = vec![
            TunnelFrame::Hello {
                tunnel_id: "t1".to_owned(),
                host_id: "host-a".to_owned(),
                host_name: "MacBook".to_owned(),
                agent_id: "claude".to_owned(),
                workspace_cwd_label: "/repos/app".to_owned(),
                after_seq: 42,
                protocol_version: REMOTE_TUNNEL_PROTOCOL_VERSION,
            },
            TunnelFrame::HelloAck {
                tunnel_id: "t1".to_owned(),
                resumed: true,
                agent_id: "claude".to_owned(),
                latest_seq: 44,
                protocol_version: REMOTE_TUNNEL_PROTOCOL_VERSION,
            },
            TunnelFrame::AcpIn {
                line: r#"{"jsonrpc":"2.0","id":1}"#.to_owned(),
            },
            TunnelFrame::AcpOut {
                seq: 43,
                line: r#"{"jsonrpc":"2.0","method":"session/update"}"#.to_owned(),
            },
            TunnelFrame::AcpAck { seq: 43 },
            TunnelFrame::WsRpcReq {
                rpc_id: "rpc-1".to_owned(),
                session_id: Some("s1".to_owned()),
                tool: "ws_edit".to_owned(),
                args: json!({"path": "a.rs", "old_text": "x", "new_text": "y"}),
                idempotent: false,
                replay: true,
            },
            TunnelFrame::WsRpcRes {
                rpc_id: "rpc-1".to_owned(),
                ok: true,
                content: json!({"diff": "+y"}),
                error: None,
            },
            TunnelFrame::WsRpcCancel {
                rpc_id: "rpc-1".to_owned(),
            },
            TunnelFrame::Ping { ts_ms: 1234 },
            TunnelFrame::Pong { ts_ms: 1234 },
            TunnelFrame::Error {
                code: "bad_agent".to_owned(),
                message: "not found".to_owned(),
            },
        ];
        for frame in frames {
            let encoded = encode_tunnel_frame(&frame).expect("encode");
            let decoded = parse_tunnel_frame(&encoded).expect("decode");
            assert_eq!(decoded, frame);
        }
    }

    #[test]
    fn build_remote_agent_id_is_valid_ascii_and_distinguishes_peers() {
        let id1 = build_remote_agent_id("peer-1", "Brad's MacBook Pro!", "claude");
        let id2 = build_remote_agent_id("peer-2", "Brad's MacBook Pro!", "claude");
        assert_ne!(id1, id2);
        for id in [&id1, &id2] {
            assert!(id.len() <= MAX_REMOTE_AGENT_ID_LEN);
            assert!(
                id.bytes().all(|b| b.is_ascii_lowercase()
                    || b.is_ascii_digit()
                    || matches!(b, b'-' | b'_'))
            );
            assert!(id.starts_with("remote_"));
        }
    }
}
