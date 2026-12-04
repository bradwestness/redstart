use std::net::SocketAddr;
use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

use crate::setup::SetupArgs;

/// Redstart ACP host server, Web UI, workspace inspector, and MCP server.
#[derive(Debug, Clone, Parser)]
#[command(name = "redstart-server", version, about)]
pub struct ServerConfig {
    /// Optional subcommand (`pair` prints a terminal QR code; omit to run the server).
    #[command(subcommand)]
    pub subcommand: Option<ServerCommand>,

    /// Address to bind the HTTP/WebSocket server to.
    #[arg(long, env = "REDSTART_BIND", default_value = "127.0.0.1:9123")]
    pub bind: SocketAddr,

    /// Optional command to spawn for the primary ACP stdio server (auto-discovers installed CLIs when omitted).
    #[arg(long, env = "REDSTART_CMD")]
    pub command: Option<String>,

    /// Working directory for the spawned ACP process.
    #[arg(long, env = "REDSTART_CWD")]
    pub cwd: Option<PathBuf>,

    /// Optional shared bearer token (checked via `Authorization: Bearer <token>` or `?token=<token>`).
    #[arg(long, env = "REDSTART_TOKEN")]
    pub token: Option<String>,

    /// Public Tailscale serve path for pairing QR generation (defaults to `/acp`).
    #[arg(long, env = "REDSTART_PUBLIC_PATH", default_value = "/acp")]
    pub public_path: String,

    /// Disable live auto-discovery of additional ACP-capable CLIs on `$PATH`.
    #[arg(long, env = "REDSTART_NO_AUTO_DISCOVER", default_value_t = false)]
    pub no_auto_discover: bool,

    /// Disable LAN mDNS (`_redstart._tcp.local.`) advertisement.
    #[arg(long, env = "REDSTART_NO_MDNS", default_value_t = false)]
    pub no_mdns: bool,

    /// Additional named ACP agents (`id=cmd arg1 ...` or `id:Label=cmd arg1 ...`). May be repeated.
    #[arg(long = "agent")]
    pub agents: Vec<String>,

    /// Arguments passed to the ACP command (defaults to `acp` when command is `agy` and omitted).
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    pub args: Vec<String>,
}

/// Subcommands supported by `redstart-server`.
#[derive(Debug, Clone, Subcommand)]
pub enum ServerCommand {
    /// Interactive setup wizard (token generation, Tailscale HTTPS, systemd service, and QR pairing).
    Setup(SetupArgs),
    /// Print a cross-platform terminal QR code and pairing URI for the Redstart Android app.
    Pair(PairArgs),
    /// Scan the local machine for installed ACP-capable CLIs and print their launch specs.
    Discover,
    /// Probe installed ACP agents end-to-end to verify protocol & response parsing compatibility.
    Probe(ProbeArgs),
}

/// Arguments for `redstart-server probe`.
#[derive(Debug, Clone, Args)]
pub struct ProbeArgs {
    /// Only probe a specific discovered agent ID (e.g. `agy`, `qwen`, `claude`).
    #[arg(long)]
    pub agent: Option<String>,

    /// Also send a tiny live test prompt (`Reply with the single word OK.`) to verify streaming.
    #[arg(long, default_value_t = false)]
    pub prompt: bool,

    /// Per-RPC timeout in seconds.
    #[arg(long, default_value_t = 15)]
    pub timeout_secs: u64,
}

/// Arguments for `redstart-server pair`.
#[derive(Debug, Clone, Args)]
pub struct PairArgs {
    /// Explicit WebSocket URL (auto-detected from `tailscale status --self --json` when omitted).
    #[arg(long, env = "REDSTART_PUBLIC_URL")]
    pub url: Option<String>,

    /// Display name for this host (defaults to the Tailscale hostname).
    #[arg(long)]
    pub name: Option<String>,

    /// Default workspace directory included in the pairing QR code.
    #[arg(long, env = "REDSTART_CWD")]
    pub cwd: Option<String>,

    /// Optional bearer token included in the pairing QR code.
    #[arg(long, env = "REDSTART_TOKEN")]
    pub token: Option<String>,

    /// Tailscale serve path appended to the auto-detected `MagicDNS` name.
    #[arg(long, env = "REDSTART_PUBLIC_PATH", default_value = "/acp")]
    pub path: String,

    /// Output a branded SVG QR code (with embedded Redstart logo) to this file path.
    #[arg(long)]
    pub svg: Option<PathBuf>,
}

impl ServerConfig {
    /// Returns the effective argument list for an explicit `--command` ACP process.
    #[must_use]
    pub fn effective_args(&self) -> Vec<String> {
        if self.args.is_empty() && self.command.as_deref() == Some("agy") {
            vec!["acp".to_owned()]
        } else {
            self.args.clone()
        }
    }

    /// Returns the normalized bearer token, treating empty/whitespace-only values as unset.
    #[must_use]
    pub fn effective_token(&self) -> Option<String> {
        self.token
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(ToOwned::to_owned)
    }
}
