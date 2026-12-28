use std::fmt::Write as _;
use std::fs;
use std::io::{self, BufRead, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use clap::Args;

use crate::env_file::{
    EnvFileFields, default_env_path, derive_web_url, expand_tilde, read_env_value_from,
    user_home_dir, write_env_file,
};
use crate::pairing::{render_terminal_qr, resolve_pairing_uri_with_port};
use crate::registry::discover_local_agents;
use crate::setup_service::{current_user_linger_enabled, install_background_service};
pub use crate::setup_tailscale::TailscaleMode;
use crate::setup_tailscale::configure_tailscale;

/// Arguments for the interactive `redstart-server setup` wizard.
#[derive(Debug, Clone, Args)]
#[allow(clippy::struct_excessive_bools)]
pub struct SetupArgs {
    /// Run without interactive prompts, accepting recommended defaults.
    #[arg(long, default_value_t = false)]
    pub non_interactive: bool,

    /// Force generating a fresh 256-bit `REDSTART_TOKEN` even if one already exists.
    #[arg(long, default_value_t = false, conflicts_with = "no_auth")]
    pub rotate_token: bool,

    /// Disable bearer token authentication (not recommended on shared tailnets).
    #[arg(long, default_value_t = false)]
    pub no_auth: bool,

    /// Localhost bind port for `redstart-server` (defaults to saved port or `9123`).
    #[arg(long, value_parser = clap::value_parser!(u16).range(1..=65535))]
    pub port: Option<u16>,

    /// Default workspace directory (`--cwd`).
    #[arg(long)]
    pub cwd: Option<PathBuf>,

    /// Tailscale Serve HTTPS port (defaults to saved HTTPS port or `8444`).
    #[arg(long, value_parser = clap::value_parser!(u16).range(1..=65535))]
    pub https_port: Option<u16>,

    /// Tailscale Serve mode (`port`, `subpath`, or `none`).
    #[arg(long, value_enum)]
    pub tailscale_mode: Option<TailscaleMode>,

    /// Skip configuring `tailscale serve`.
    #[arg(long, default_value_t = false)]
    pub no_tailscale: bool,
    /// Zero-token Tailscale identity auth mode (`auto`, `on`, or `off`).
    #[arg(long, value_enum)]
    pub tailscale_auth: Option<crate::auth::TailscaleAuthMode>,

    /// Skip installing/restarting the OS background service (systemd / launchd / Task Scheduler).
    #[arg(long, alias = "no-systemd", default_value_t = false)]
    pub no_service: bool,

    /// Print the raw bearer token even when `--non-interactive` is set.
    #[arg(long, default_value_t = false)]
    pub print_token: bool,
}

/// Generates a cryptographically strong 256-bit (64 hex char) random bearer token using OS CSPRNG.
pub fn generate_strong_token() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|err| anyhow::anyhow!("OS CSPRNG error: {err}"))?;
    let mut hex = String::with_capacity(64);
    for b in bytes {
        let _ = write!(hex, "{b:02x}");
    }
    Ok(hex)
}

fn read_stdin_line() -> Result<(String, bool)> {
    let mut buf = String::new();
    let n = io::stdin().lock().read_line(&mut buf)?;
    if n == 0 {
        println!();
        return Ok((String::new(), true));
    }
    Ok((buf.trim().to_owned(), false))
}

fn prompt_line(label: &str, default: &str, non_interactive: bool) -> Result<String> {
    if non_interactive {
        return Ok(default.to_owned());
    }
    print!("{label} [{default}]: ");
    io::stdout().flush()?;
    let (input, _) = read_stdin_line()?;
    Ok(if input.is_empty() {
        default.to_owned()
    } else {
        input
    })
}

pub(crate) fn prompt_yes_no(label: &str, default_yes: bool, non_interactive: bool) -> Result<bool> {
    if non_interactive {
        return Ok(default_yes);
    }
    let hint = if default_yes { "Y/n" } else { "y/N" };
    loop {
        print!("{label} [{hint}]: ");
        io::stdout().flush()?;
        let (input, eof) = read_stdin_line()?;
        if eof || input.is_empty() {
            return Ok(default_yes);
        }
        match input.to_ascii_lowercase().as_str() {
            "y" | "yes" => return Ok(true),
            "n" | "no" => return Ok(false),
            _ => println!("   Please enter y or n."),
        }
    }
}

fn prompt_port(label: &str, default: u16, non_interactive: bool) -> Result<u16> {
    if non_interactive {
        return Ok(default);
    }
    loop {
        let raw = prompt_line(label, &default.to_string(), false)?;
        match raw.parse::<u16>() {
            Ok(p) if p >= 1 => return Ok(p),
            _ => println!("   Please enter a valid port number between 1 and 65535."),
        }
    }
}

pub(crate) fn prompt_menu_choice(default: &str, non_interactive: bool) -> Result<String> {
    if non_interactive {
        return Ok(default.to_owned());
    }
    loop {
        print!("   Select option [1/2/3] [{default}]: ");
        io::stdout().flush()?;
        let (input, eof) = read_stdin_line()?;
        if eof || input.is_empty() {
            return Ok(default.to_owned());
        }
        if matches!(input.as_str(), "1" | "2" | "3") {
            return Ok(input);
        }
        println!("   Please enter 1, 2, or 3.");
    }
}

fn resolve_and_validate_cwd(raw: &str, non_interactive: bool) -> Result<String> {
    let mut current = raw.to_owned();
    loop {
        let expanded = expand_tilde(&current);
        let abs = if expanded.is_absolute() {
            expanded
        } else {
            std::env::current_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join(expanded)
        };
        if abs.is_dir() {
            let final_path = fs::canonicalize(&abs).unwrap_or(abs);
            return Ok(final_path.display().to_string());
        }
        if non_interactive {
            bail!(
                "workspace directory does not exist: {} (create it first or pass --cwd)",
                abs.display()
            );
        }
        println!("   Directory does not exist: {}", abs.display());
        if prompt_yes_no("   Create this directory now?", true, false)? {
            fs::create_dir_all(&abs)
                .with_context(|| format!("failed creating {}", abs.display()))?;
            let final_path = fs::canonicalize(&abs).unwrap_or(abs);
            return Ok(final_path.display().to_string());
        }
        current = prompt_line("1. Default workspace directory", &current, false)?;
    }
}

fn detect_default_cwd(arg_cwd: Option<&PathBuf>, env_path: &Path) -> String {
    if let Some(p) = arg_cwd {
        return p.display().to_string();
    }
    if let Some(saved) = read_env_value_from(env_path, "REDSTART_CWD") {
        return saved;
    }
    if let Some(home) = user_home_dir() {
        let repos = home.join("source").join("repos");
        if repos.is_dir() {
            return repos.display().to_string();
        }
        return home.display().to_string();
    }
    std::env::current_dir().map_or_else(|_| ".".to_owned(), |p| p.display().to_string())
}

fn detect_saved_port(env_path: &Path) -> Option<u16> {
    read_env_value_from(env_path, "REDSTART_BIND")
        .and_then(|raw| raw.parse::<SocketAddr>().ok())
        .map(|addr| addr.port())
        .filter(|&p| p > 0)
}

fn configure_token(args: &SetupArgs, env_path: &Path) -> Result<Option<String>> {
    if args.no_auth {
        println!("3. Auth token disabled via --no-auth.\n");
        return Ok(None);
    }
    let existing = read_env_value_from(env_path, "REDSTART_TOKEN");
    let chosen = if let Some(prev) = existing
        && !args.rotate_token
    {
        if prompt_yes_no(
            "3. Keep existing REDSTART_TOKEN (keeps paired phones signed in)?",
            true,
            args.non_interactive,
        )? {
            Some(prev)
        } else {
            println!("   Generated fresh 256-bit random token.");
            Some(generate_strong_token()?)
        }
    } else if prompt_yes_no(
        "3. Generate a strong random 256-bit access token (recommended)?",
        true,
        args.non_interactive,
    )? {
        println!("   Generated strong 256-bit random token.");
        Some(generate_strong_token()?)
    } else {
        None
    };
    println!();
    Ok(chosen)
}

fn verify_local_health(port: u16) -> bool {
    let addr: SocketAddr = ([127, 0, 0, 1], port).into();
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(300)) {
            let _ = stream.set_read_timeout(Some(Duration::from_millis(400)));
            let req = format!(
                "GET /healthz HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
            );
            if stream.write_all(req.as_bytes()).is_ok() {
                let mut buf = [0u8; 64];
                if let Ok(n) = stream.read(&mut buf)
                    && String::from_utf8_lossy(&buf[..n]).contains(" 200 ")
                {
                    return true;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    false
}

/// Runs the interactive cross-platform Redstart host setup wizard.
pub fn run_setup(args: &SetupArgs) -> Result<()> {
    println!("\nRedstart Server Interactive Setup\n=================================");
    println!(
        "One `redstart-server` service auto-discovers and supervises all your ACP agents on demand.\n"
    );

    let env_path = default_env_path()?;
    let default_cwd = detect_default_cwd(args.cwd.as_ref(), &env_path);
    let raw_cwd = prompt_line(
        "1. Default workspace directory",
        &default_cwd,
        args.non_interactive,
    )?;
    let cwd = resolve_and_validate_cwd(&raw_cwd, args.non_interactive)?;

    let discovered = discover_local_agents(Some(&PathBuf::from(&cwd)));
    if discovered.is_empty() {
        println!(
            "   No ACP agent CLIs found on PATH yet (install agy, qwen, claude-code-acp, etc. anytime).\n"
        );
    } else {
        println!("   Discovered {} ACP agent(s):", discovered.len());
        for spec in &discovered {
            println!(
                "     • {} ({}) → {}",
                spec.label,
                spec.id,
                spec.command_summary()
            );
        }
        println!();
    }

    let default_port = args
        .port
        .or_else(|| detect_saved_port(&env_path))
        .unwrap_or(9123);
    let port = prompt_port(
        "2. Local bind port (127.0.0.1)",
        default_port,
        args.non_interactive,
    )?;
    println!();

    let token = configure_token(args, &env_path)?;
    let (public_ws_url, public_web_url) = configure_tailscale(args, port, &env_path)?;

    let ts_auth_mode = args.tailscale_auth.unwrap_or_default().to_string();
    let bind_addr = format!("127.0.0.1:{port}");
    write_env_file(
        &env_path,
        &EnvFileFields {
            token: token.as_deref(),
            cwd: &cwd,
            bind: Some(&bind_addr),
            public_url: Some(&public_ws_url),
            web_url: Some(&public_web_url),
            tailscale_auth: Some(&ts_auth_mode),
        },
    )?;
    println!("   Saved configuration to {}.\n", env_path.display());
    sync_setup_agent_env(&env_path, &discovered);

    let started_service = maybe_install_service(args, &env_path, port, &cwd)?;
    if !started_service {
        println!(
            "Start manually anytime:\n  redstart-server --env-file \"{}\"\n",
            env_path.display()
        );
    }

    print_pairing_summary(
        args,
        &env_path,
        port,
        cwd,
        token,
        &public_ws_url,
        &public_web_url,
    );
    crate::setup_tailscale::print_tailscale_acl_hint(&ts_auth_mode);
    Ok(())
}

fn sync_setup_agent_env(env_path: &Path, discovered: &[crate::registry::AgentSpec]) {
    let Some(config_dir) = env_path.parent() else {
        return;
    };
    match crate::agent_env::sync_agent_env_file(config_dir) {
        Ok(added) if !added.is_empty() => {
            println!(
                "   Captured {} provider env var(s) into {} ({}).",
                added.len(),
                crate::agent_env::global_agent_env_path(config_dir).display(),
                added.join(", ")
            );
        }
        Ok(_) => {}
        Err(err) => {
            println!("   Warning: could not sync agent.env ({err}).");
        }
    }
    let discovered_ids: Vec<String> = discovered.iter().map(|s| s.id.clone()).collect();
    let wrappers = crate::agent_env::detect_shell_rc_wrappers(&discovered_ids);
    if !wrappers.is_empty() {
        println!("   Note: detected shell wrapper(s) bypassed by background services:");
        for hint in &wrappers {
            let target = crate::agent_env::per_agent_env_path(config_dir, &hint.agent_id)
                .unwrap_or_else(|| crate::agent_env::global_agent_env_path(config_dir));
            println!(
                "     • `{}` {} in {}:{} — put any provider env vars it sets in {}",
                hint.agent_id,
                hint.kind,
                hint.file_path.display(),
                hint.line_number,
                target.display()
            );
        }
        println!();
    }
}

fn maybe_install_service(args: &SetupArgs, env_path: &Path, port: u16, cwd: &str) -> Result<bool> {
    if args.no_service {
        return Ok(false);
    }
    let svc_label = if cfg!(target_os = "macos") {
        "5. Install & start persistent macOS LaunchAgent (`launchd`)?"
    } else if cfg!(target_os = "windows") {
        "5. Register Windows logon Scheduled Task (`RedstartServer`)?"
    } else {
        "5. Install & start persistent `systemd --user` service (`redstart-server.service`)?"
    };
    let mut started = false;
    if prompt_yes_no(svc_label, true, args.non_interactive)? {
        let linger = cfg!(target_os = "linux")
            && !current_user_linger_enabled()
            && prompt_yes_no(
                "   Try enabling `loginctl enable-linger` (no-sudo if permitted) so it starts at boot before login?",
                true,
                args.non_interactive,
            )?;
        install_background_service(env_path, port, cwd, linger)?;
        started = true;
        if verify_local_health(port) {
            println!("   ✓ Server is live (http://127.0.0.1:{port}/healthz).");
        } else {
            println!("   Warning: http://127.0.0.1:{port}/healthz did not respond yet.");
            if cfg!(target_os = "macos") {
                println!(
                    "   Check logs: tail -n 30 ~/Library/Logs/Redstart/redstart-server.err.log"
                );
            } else if cfg!(target_os = "windows") {
                println!(
                    "   Check logs: Get-Content -Tail 30 \"{}\"",
                    env_path
                        .parent()
                        .unwrap_or_else(|| Path::new("."))
                        .join("redstart-server.log")
                        .display()
                );
            } else {
                println!("   Check logs: journalctl --user -u redstart-server.service -n 30");
            }
        }
    }
    println!();
    Ok(started)
}

fn print_pairing_summary(
    args: &SetupArgs,
    env_path: &Path,
    port: u16,
    cwd: String,
    token: Option<String>,
    public_ws_url: &str,
    public_web_url: &str,
) {
    let redact_secrets = args.non_interactive && !args.print_token;
    let pairing = resolve_pairing_uri_with_port(
        Some(public_ws_url.to_owned()),
        None,
        Some(cwd),
        token.clone(),
        "/acp",
        port,
    );
    let web_base = derive_web_url(public_ws_url, Some(public_web_url));

    if redact_secrets && token.is_some() {
        println!("Endpoint    : {public_ws_url}");
        println!("Web UI URL  : {web_base}");
        println!(
            "Auth token  : saved to {} (hidden in --non-interactive mode; run `redstart-server pair` or pass --print-token).\n",
            env_path.display()
        );
    } else {
        println!("Pairing QR Code (scan in the Redstart iOS or Android app):\n");
        if let Ok(qr) = render_terminal_qr(&pairing.to_uri_string()) {
            println!("{qr}");
        }
        println!("Pairing URI : {}", pairing.to_uri_string());
        if let Some(tok) = token {
            let sep = if web_base.contains('?') { '&' } else { '?' };
            println!("\nWeb UI URL  : {web_base}");
            println!("One-click unlock URL (sets HttpOnly cookie & strips token from URL):");
            println!("  {web_base}{sep}token={tok}\n");
        } else {
            println!("\nWeb UI URL  : {web_base}\n");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_64_char_unique_hex_tokens() {
        let a = generate_strong_token().expect("token a");
        let b = generate_strong_token().expect("token b");
        assert_eq!(a.len(), 64);
        assert_eq!(b.len(), 64);
        assert!(a.bytes().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }
}
