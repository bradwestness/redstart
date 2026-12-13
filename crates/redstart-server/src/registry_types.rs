//! Static agent configuration specs and HTTP DTOs exposed by [`crate::registry::AgentRegistry`].

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

const RESERVED_AGENT_IDS: &[&str] = &[
    "ui",
    "pair",
    "pair.svg",
    "agents",
    "mcp",
    "healthz",
    "ws",
    "acp",
    "api",
    "assets",
    "workspace",
    "host",
    "favicon.ico",
];

fn is_valid_agent_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
        && !RESERVED_AGENT_IDS.contains(&id)
}

/// Static definition of a configured ACP agent backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentSpec {
    pub id: String,
    pub label: String,
    pub command: String,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
}

impl AgentSpec {
    /// Parses a CLI `--agent` spec of the form `id=cmd arg1 arg2` (or `id:Label=cmd arg1`).
    #[must_use]
    pub fn parse_cli(spec: &str, cwd: Option<PathBuf>) -> Option<Self> {
        let (lhs, rhs) = spec.split_once('=')?;
        let (raw_id, raw_label) = match lhs.split_once(':') {
            Some((id, label)) => (id.trim(), label.trim()),
            None => (lhs.trim(), lhs.trim()),
        };
        let normalized_id = raw_id.to_ascii_lowercase();
        if !is_valid_agent_id(&normalized_id) {
            return None;
        }
        let mut parts = rhs.split_whitespace();
        let command = parts.next()?.to_owned();
        let args: Vec<String> = parts.map(str::to_owned).collect();
        let label = if raw_label.is_empty() {
            raw_id.to_owned()
        } else {
            raw_label.to_owned()
        };
        Some(Self {
            id: normalized_id,
            label,
            command,
            args,
            cwd,
        })
    }

    /// Returns a human-readable command summary (e.g. `qwen --acp`).
    #[must_use]
    pub fn command_summary(&self) -> String {
        if self.args.is_empty() {
            self.command.clone()
        } else {
            format!("{} {}", self.command, self.args.join(" "))
        }
    }
}

/// Public metadata returned by `GET /agents`.
#[derive(Debug, Clone, Serialize)]
pub struct AgentDescriptor {
    pub id: String,
    pub label: String,
    pub command: String,
    pub running: bool,
    pub ws_path: String,
    pub latest_seq: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_host_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_host_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_agent_id: Option<String>,
}

/// Active turn entry returned by `GET /api/active-turns` and embedded in session catalogs.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentActiveTurn {
    pub agent_id: String,
    pub session_id: String,
    pub label: String,
    pub started_at: u64,
}

/// Response payload for `GET /agents`.
#[derive(Debug, Clone, Serialize)]
pub struct AgentsResponse {
    pub default: String,
    pub agents: Vec<AgentDescriptor>,
}
