use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::{Args, Parser, Subcommand};

use crate::env_file::{default_env_path, load_env_file};
use crate::self_update::UpdateArgs;
use crate::setup::SetupArgs;

/// Redstart ACP host server, Web UI, workspace inspector, and MCP server.
#[derive(Debug, Clone, Parser)]
#[command(name = "redstart-server", version = crate::SERVER_VERSION, about)]
pub struct ServerConfig {
    /// Optional subcommand (`setup`, `pair`, `discover`, `probe`; omit to run the server).
    #[command(subcommand)]
    pub subcommand: Option<ServerCommand>,

    /// Path to an environment file (`KEY=VALUE`) loaded as fallback defaults for server settings.
    #[arg(long, env = "REDSTART_ENV_FILE")]
    pub env_file: Option<PathBuf>,

    /// Address to bind the HTTP/WebSocket server to (defaults to `127.0.0.1:9123`).
    #[arg(long, env = "REDSTART_BIND")]
    pub bind: Option<SocketAddr>,

    /// Optional command to spawn for the primary ACP stdio server (auto-discovers installed CLIs when omitted).
    #[arg(long, env = "REDSTART_CMD")]
    pub command: Option<String>,

    /// Working directory for the spawned ACP process.
    #[arg(long, env = "REDSTART_CWD")]
    pub cwd: Option<PathBuf>,

    /// Optional shared bearer token (prefer `REDSTART_TOKEN` env var or `server.env` over CLI flags).
    #[arg(long, env = "REDSTART_TOKEN")]
    pub token: Option<String>,

    /// Optional friendly display name for this host (defaults to Tailscale or OS hostname).
    #[arg(long, env = "REDSTART_HOST_NAME")]
    pub host_name: Option<String>,

    /// Explicit public WebSocket URL used for `/pair` and Web UI QR codes (e.g. `wss://host.ts.net:8444/acp`).
    #[arg(long, env = "REDSTART_PUBLIC_URL")]
    pub public_url: Option<String>,

    /// Public Tailscale serve path for pairing QR generation (defaults to `/acp`).
    #[arg(long, env = "REDSTART_PUBLIC_PATH", default_value = "/acp")]
    pub public_path: String,

    /// Disable live auto-discovery of additional ACP-capable CLIs on `$PATH`.
    #[arg(long, env = "REDSTART_NO_AUTO_DISCOVER", default_value_t = false)]
    pub no_auto_discover: bool,

    /// Disable LAN mDNS (`_redstart._tcp.local.`) advertisement.
    #[arg(long, env = "REDSTART_NO_MDNS", default_value_t = false)]
    pub no_mdns: bool,

    /// Opt-in: enable guarded agent computer-use MCP tools (`desktop_*`) inside the isolated sandboxed virtual browser.
    #[arg(long, env = "REDSTART_ENABLE_COMPUTER_USE", default_value_t = false)]
    pub enable_computer_use: bool,
    /// Zero-token Tailscale identity authentication mode (`auto`, `on`, or `off`).
    #[arg(long, env = "REDSTART_TAILSCALE_AUTH", value_enum)]
    pub tailscale_auth: Option<crate::auth::TailscaleAuthMode>,

    /// Comma-separated Tailscale node tags automatically trusted as Redstart mesh peers.
    #[arg(long, env = "REDSTART_TAILSCALE_PEER_TAGS")]
    pub tailscale_peer_tags: Option<String>,

    /// Optional comma-separated Tailscale user logins granted full owner access.
    #[arg(long, env = "REDSTART_TAILSCALE_OWNERS")]
    pub tailscale_owners: Option<String>,

    /// Additional named ACP agents (`id=cmd arg1 ...` or `id:Label=cmd arg1 ...`). May be repeated.
    #[arg(long = "agent")]
    pub agents: Vec<String>,

    /// Additional trusted directories permitted for read-only file preview, media, and download links.
    /// May be repeated; also reads OS-separated paths (`:` on Unix, `;` on Windows) from `REDSTART_ALLOW_READ_ROOTS`.
    #[arg(long = "allow-read-root", value_name = "DIR")]
    pub allow_read_roots: Vec<PathBuf>,

    /// Optional self-hosted OpenAI-compatible TTS endpoint (`POST /v1/audio/speech`) for LAN smart speaker announcements.
    #[arg(long, env = "REDSTART_TTS_URL")]
    pub tts_url: Option<String>,

    /// Optional neural TTS voice name (defaults to `af_heart`).
    #[arg(long, env = "REDSTART_TTS_VOICE")]
    pub tts_voice: Option<String>,

    /// Optional neural TTS model name (defaults to `kokoro`).
    #[arg(long, env = "REDSTART_TTS_MODEL")]
    pub tts_model: Option<String>,

    /// Optional Bearer API key for `REDSTART_TTS_URL`.
    #[arg(long, env = "REDSTART_TTS_API_KEY")]
    pub tts_api_key: Option<String>,

    /// Opt-in Alexa Custom Skill Application ID (`amzn1.ask.skill.*`) enabling `POST /api/voice/alexa`.
    #[arg(long, env = "REDSTART_ALEXA_SKILL_ID")]
    pub alexa_skill_id: Option<String>,

    /// Arguments passed to the ACP command (defaults to the known CLI's ACP flag when omitted, e.g. `acp` or `--acp`).
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    pub args: Vec<String>,
}

/// Subcommands supported by `redstart-server`.
#[derive(Debug, Clone, Subcommand)]
pub enum ServerCommand {
    /// Interactive setup wizard (token generation, Tailscale HTTPS, systemd/launchd/Task Scheduler service, and QR pairing).
    Setup(SetupArgs),
    /// Print a cross-platform terminal QR code and pairing URI for the Redstart mobile app (iOS & Android).
    Pair(PairArgs),
    /// Scan the local machine for installed ACP-capable CLIs and print their launch specs.
    Discover,
    /// Probe installed ACP agents end-to-end to verify protocol & response parsing compatibility.
    Probe(ProbeArgs),
    /// Stdio-to-HTTP MCP bridge forwarding stdin/stdout JSON-RPC to a local `redstart-server /mcp`.
    McpStdio(McpStdioArgs),
    /// Check for and install the latest tagged `redstart-server` GitHub Release in place.
    Update(UpdateArgs),
}

/// Arguments for `redstart-server mcp-stdio`.
#[derive(Debug, Clone, Args)]
pub struct McpStdioArgs {
    /// Loopback Streamable HTTP MCP endpoint URL (e.g. `http://127.0.0.1:9123/mcp`).
    #[arg(long, default_value = "http://127.0.0.1:9123/mcp")]
    pub url: String,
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

    /// Output structured JSON reports instead of human-readable text.
    #[arg(long, default_value_t = false)]
    pub json: bool,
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

/// Normalizes a command path or filename to its lowercase stem without Windows executable suffixes.
#[must_use]
pub fn normalized_command_stem(cmd: &str) -> String {
    let raw = cmd
        .rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("agent")
        .to_ascii_lowercase();
    for suffix in [".exe", ".cmd", ".bat", ".com"] {
        if let Some(stem) = raw.strip_suffix(suffix) {
            return stem.to_owned();
        }
    }
    raw
}

fn apply_speaker_env_fallbacks(
    cfg: &mut ServerConfig,
    values: &std::collections::HashMap<String, String>,
) {
    for (slot, key) in [
        (&mut cfg.tts_url, "REDSTART_TTS_URL"),
        (&mut cfg.tts_voice, "REDSTART_TTS_VOICE"),
        (&mut cfg.tts_model, "REDSTART_TTS_MODEL"),
        (&mut cfg.tts_api_key, "REDSTART_TTS_API_KEY"),
        (&mut cfg.alexa_skill_id, "REDSTART_ALEXA_SKILL_ID"),
    ] {
        if slot.is_none()
            && let Some(v) = values.get(key)
        {
            *slot = Some(v.clone());
        }
    }
}

impl ServerConfig {
    /// Loads fallback values from `--env-file` (or the default `server.env` if present on disk)
    /// for any server options not already provided via CLI flags or process environment variables.
    pub fn apply_env_file_fallbacks(&mut self) -> Result<()> {
        let env_path = if let Some(explicit) = &self.env_file {
            if !explicit.is_file() {
                anyhow::bail!(
                    "specified --env-file does not exist: {}",
                    explicit.display()
                );
            }
            explicit.clone()
        } else if let Ok(default_path) = default_env_path()
            && default_path.is_file()
        {
            default_path
        } else {
            return Ok(());
        };

        let values = load_env_file(&env_path);
        if self.token.is_none()
            && let Some(tok) = values.get("REDSTART_TOKEN")
        {
            self.token = Some(tok.clone());
        }
        if self.cwd.is_none()
            && let Some(cwd) = values.get("REDSTART_CWD")
        {
            self.cwd = Some(PathBuf::from(cwd));
        }
        if self.public_url.is_none()
            && let Some(url) = values.get("REDSTART_PUBLIC_URL")
        {
            self.public_url = Some(url.clone());
        }
        if self.host_name.is_none()
            && let Some(name) = values.get("REDSTART_HOST_NAME")
        {
            self.host_name = Some(name.clone());
        }
        if self.bind.is_none()
            && let Some(bind_str) = values.get("REDSTART_BIND")
        {
            let parsed: SocketAddr = bind_str.parse().with_context(|| {
                format!(
                    "invalid REDSTART_BIND `{bind_str}` in {}",
                    env_path.display()
                )
            })?;
            self.bind = Some(parsed);
        }
        if self.tailscale_auth.is_none()
            && let Some(raw_mode) = values.get("REDSTART_TAILSCALE_AUTH")
        {
            let parsed: crate::auth::TailscaleAuthMode = raw_mode
                .parse()
                .map_err(|err| anyhow::anyhow!("{err} in {}", env_path.display()))?;
            self.tailscale_auth = Some(parsed);
        }
        if self.tailscale_peer_tags.is_none()
            && let Some(tags) = values.get("REDSTART_TAILSCALE_PEER_TAGS")
        {
            self.tailscale_peer_tags = Some(tags.clone());
        }
        if self.tailscale_owners.is_none()
            && let Some(owners) = values.get("REDSTART_TAILSCALE_OWNERS")
        {
            self.tailscale_owners = Some(owners.clone());
        }
        if !self.enable_computer_use
            && let Some(raw_cu) = values.get("REDSTART_ENABLE_COMPUTER_USE")
        {
            let norm = raw_cu.trim().to_ascii_lowercase();
            if matches!(norm.as_str(), "1" | "true" | "on" | "yes" | "enabled") {
                self.enable_computer_use = true;
            }
        }
        if self.allow_read_roots.is_empty()
            && std::env::var_os("REDSTART_ALLOW_READ_ROOTS").is_none()
            && let Some(raw_roots) = values.get("REDSTART_ALLOW_READ_ROOTS")
        {
            let home = crate::workspace_paths::user_home_dir();
            self.allow_read_roots =
                crate::workspace_path_roots::parse_read_roots_env(raw_roots, home.as_deref());
        }
        apply_speaker_env_fallbacks(self, &values);
        Ok(())
    }

    /// Returns the effective smart speaker TTS runtime configuration.
    #[must_use]
    pub fn effective_tts_config(&self) -> crate::speaker_tts::TtsRuntimeConfig {
        let mut cfg = crate::speaker_tts::TtsRuntimeConfig::default();
        if let Some(url) = self
            .tts_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            cfg.endpoint_url = Some(url.to_owned());
        }
        if let Some(voice) = self
            .tts_voice
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            voice.clone_into(&mut cfg.voice);
        }
        if let Some(model) = self
            .tts_model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            model.clone_into(&mut cfg.model);
        }
        if let Some(key) = self
            .tts_api_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            cfg.api_key = Some(key.to_owned());
        }
        cfg
    }

    /// Returns the optional Alexa Custom Skill ID enabling `/api/voice/alexa`.
    #[must_use]
    pub fn effective_alexa_skill_id(&self) -> Option<String> {
        self.alexa_skill_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
    }

    /// Returns the effective extra read-only workspace roots from `--allow-read-root`,
    /// `REDSTART_ALLOW_READ_ROOTS`, and `server.env`.
    #[must_use]
    pub fn effective_allow_read_roots(&self) -> Vec<PathBuf> {
        let home = crate::workspace_paths::user_home_dir();
        let mut out = Vec::new();
        for raw in &self.allow_read_roots {
            let expanded = raw
                .to_str()
                .and_then(|s| crate::workspace_path_roots::expand_tilde(s.trim(), home.as_deref()))
                .unwrap_or_else(|| raw.clone());
            if !expanded.as_os_str().is_empty() && !out.contains(&expanded) {
                out.push(expanded);
            }
        }
        if let Ok(env_val) = std::env::var("REDSTART_ALLOW_READ_ROOTS") {
            for p in crate::workspace_path_roots::parse_read_roots_env(&env_val, home.as_deref()) {
                if !out.contains(&p) {
                    out.push(p);
                }
            }
        }
        out
    }

    /// Returns the effective bind address, defaulting to `127.0.0.1:9123`.
    #[must_use]
    pub fn effective_bind(&self) -> SocketAddr {
        self.bind
            .unwrap_or_else(|| SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 9123))
    }

    /// Returns the normalized explicit host display name, if configured.
    #[must_use]
    pub fn effective_host_name(&self) -> Option<String> {
        crate::host_identity::sanitize_host_name(self.host_name.as_deref())
    }

    /// Returns the normalized explicit public WebSocket URL, if configured.
    #[must_use]
    pub fn effective_public_url(&self) -> Option<String> {
        self.public_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
    }

    /// Returns the effective argument list for an explicit `--command` ACP process.
    #[must_use]
    pub fn effective_args(&self) -> Vec<String> {
        if self.args.is_empty()
            && let Some(cmd) = self
                .command
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            && let Some(known) =
                crate::agent_discovery::known_agent_for_stem(&normalized_command_stem(cmd))
        {
            return known.args.iter().map(|a| (*a).to_owned()).collect();
        }
        self.args.clone()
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

    /// Builds the effective `TailscaleAuthConfig` from CLI flags, env vars, and `server.env`.
    #[must_use]
    pub fn effective_tailscale_auth_config(&self) -> crate::auth::TailscaleAuthConfig {
        let mut cfg = crate::auth::TailscaleAuthConfig {
            mode: self.tailscale_auth.unwrap_or_default(),
            ..crate::auth::TailscaleAuthConfig::default()
        };
        if let Some(raw_tags) = self.tailscale_peer_tags.as_deref() {
            let parsed = crate::auth::TailscaleAuthConfig::parse_csv(raw_tags);
            if !parsed.is_empty() {
                cfg.trusted_peer_tags = parsed;
            }
        }
        if let Some(raw_owners) = self.tailscale_owners.as_deref() {
            cfg.owner_logins = crate::auth::TailscaleAuthConfig::parse_csv(raw_owners);
        }
        cfg
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_windows_and_unix_command_stems() {
        assert_eq!(normalized_command_stem("agy"), "agy");
        assert_eq!(normalized_command_stem("/usr/local/bin/agy"), "agy");
        assert_eq!(normalized_command_stem(r"C:\Tools\AGY.EXE"), "agy");
        assert_eq!(normalized_command_stem("qwen.cmd"), "qwen");
        assert_eq!(normalized_command_stem("/home/u/.bun/bin/omp"), "omp");
    }

    #[test]
    fn defaults_known_command_args_and_honors_explicit_overrides() {
        for (cmd, expected) in [
            ("agy", vec!["acp"]),
            ("/usr/local/bin/agy", vec!["acp"]),
            ("omp", vec!["acp"]),
            ("/home/u/.bun/bin/omp", vec!["acp"]),
            ("opencode", vec!["acp"]),
            ("goose", vec!["acp"]),
            ("qwen", vec!["--acp"]),
            ("qwen.cmd", vec!["--acp"]),
            ("gemini", vec!["--acp"]),
            ("claude-agent-acp", Vec::<&str>::new()),
            ("codex-acp", Vec::<&str>::new()),
            ("custom-agent", Vec::<&str>::new()),
        ] {
            let cfg = ServerConfig::try_parse_from(["redstart-server", "--command", cmd])
                .expect("parse command");
            assert_eq!(cfg.effective_args(), expected, "command `{cmd}`");
        }

        let override_cfg = ServerConfig::try_parse_from([
            "redstart-server",
            "--command",
            "qwen",
            "--",
            "--acp",
            "--verbose",
        ])
        .expect("parse command with explicit args");
        assert_eq!(override_cfg.effective_args(), vec!["--acp", "--verbose"]);
    }
}
