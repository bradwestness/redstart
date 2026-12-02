use std::net::SocketAddr;
use std::path::PathBuf;

use clap::Parser;

/// Persistent stdio-to-WebSocket bridge for Agent Client Protocol (ACP) servers.
#[derive(Debug, Clone, Parser)]
#[command(name = "redstart-bridge", version, about)]
pub struct BridgeConfig {
    /// Address to bind the HTTP/WebSocket server to.
    #[arg(long, env = "REDSTART_BIND", default_value = "127.0.0.1:9123")]
    pub bind: SocketAddr,

    /// Command to spawn for the persistent ACP stdio server.
    #[arg(long, env = "REDSTART_CMD", default_value = "agy")]
    pub command: String,

    /// Working directory for the spawned ACP process.
    #[arg(long, env = "REDSTART_CWD")]
    pub cwd: Option<PathBuf>,

    /// Optional shared bearer token (checked via `Authorization: Bearer <token>` or `?token=<token>`).
    #[arg(long, env = "REDSTART_TOKEN")]
    pub token: Option<String>,

    /// Arguments passed to the ACP command (defaults to `acp` when command is `agy` and omitted).
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    pub args: Vec<String>,
}

impl BridgeConfig {
    /// Returns the effective argument list for the spawned ACP process.
    #[must_use]
    pub fn effective_args(&self) -> Vec<String> {
        if self.args.is_empty() && self.command == "agy" {
            vec!["acp".to_owned()]
        } else {
            self.args.clone()
        }
    }
}
