use std::fmt::Write as _;
use std::fs;
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};
use clap::Args;

use crate::pairing::{render_terminal_qr, resolve_pairing_uri_with_port};
use crate::registry::discover_local_agents;

/// Arguments for the interactive `redstart-server setup` wizard.
#[derive(Debug, Clone, Args)]
#[allow(clippy::struct_excessive_bools)]
pub struct SetupArgs {
    /// Run without interactive prompts, accepting recommended defaults.
    #[arg(long, default_value_t = false)]
    pub non_interactive: bool,

    /// Force generating a fresh 256-bit `REDSTART_TOKEN` even if one already exists.
    #[arg(long, default_value_t = false)]
    pub rotate_token: bool,

    /// Disable bearer token authentication (not recommended on shared tailnets).
    #[arg(long, default_value_t = false)]
    pub no_auth: bool,

    /// Localhost bind port for `redstart-server`.
    #[arg(long, default_value_t = 9123)]
    pub port: u16,

    /// Default workspace directory (`--cwd`).
    #[arg(long)]
    pub cwd: Option<PathBuf>,

    /// Tailscale Serve HTTPS port (default `8444`).
    #[arg(long, default_value_t = 8444)]
    pub https_port: u16,

    /// Skip configuring `tailscale serve`.
    #[arg(long, default_value_t = false)]
    pub no_tailscale: bool,

    /// Skip installing/restarting the `systemd --user` service.
    #[arg(long, default_value_t = false)]
    pub no_systemd: bool,
}

/// Returns the default `0600` server environment file path (`~/.config/redstart/server.env`).
#[must_use]
pub fn default_env_path() -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME")
        && !xdg.trim().is_empty()
    {
        return PathBuf::from(xdg).join("redstart").join("server.env");
    }
    if let Ok(home) = std::env::var("HOME")
        && !home.trim().is_empty()
    {
        return PathBuf::from(home)
            .join(".config")
            .join("redstart")
            .join("server.env");
    }
    PathBuf::from("redstart-server.env")
}

/// Reads a single `KEY=VALUE` entry from `~/.config/redstart/server.env` (if present).
#[must_use]
pub fn read_saved_env_value(key: &str) -> Option<String> {
    read_env_value_from(&default_env_path(), key)
}

/// Reads a `KEY=VALUE` entry from a specific env file path.
#[must_use]
pub fn read_env_value_from(path: &Path, key: &str) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=')
            && k.trim() == key
        {
            let val = v.trim().trim_matches('"').trim_matches('\'');
            if !val.is_empty() {
                return Some(val.to_owned());
            }
        }
    }
    None
}

/// Generates a cryptographically strong 256-bit (64 hex char) random bearer token.
pub fn generate_strong_token() -> Result<String> {
    let mut bytes = [0u8; 32];
    #[cfg(unix)]
    {
        let mut urandom = fs::File::open("/dev/urandom").context("failed to open /dev/urandom")?;
        urandom
            .read_exact(&mut bytes)
            .context("failed to read random bytes from /dev/urandom")?;
    }
    #[cfg(not(unix))]
    {
        let out = Command::new("openssl")
            .args(["rand", "-hex", "32"])
            .output()
            .context("failed to invoke openssl rand")?;
        let hex = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        anyhow::ensure!(
            out.status.success() && hex.len() == 64,
            "failed to generate random token"
        );
        return Ok(hex);
    }
    let mut hex = String::with_capacity(64);
    for b in bytes {
        let _ = write!(hex, "{b:02x}");
    }
    Ok(hex)
}

/// Writes `server.env` with owner-only `0600` permissions on Unix.
pub fn write_env_file(
    path: &Path,
    token: Option<&str>,
    cwd: &str,
    public_url: Option<&str>,
) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed creating {}", parent.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }
    }
    let mut content = String::from("# Redstart server environment (owner-readable only)\n");
    if let Some(tok) = token {
        let _ = writeln!(content, "REDSTART_TOKEN={tok}");
    }
    let _ = writeln!(content, "REDSTART_CWD={cwd}");
    if let Some(url) = public_url {
        let _ = writeln!(content, "REDSTART_PUBLIC_URL={url}");
    }
    write_private_file(path, content.as_bytes())
}

fn write_private_file(path: &Path, bytes: &[u8]) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(path)
            .with_context(|| format!("failed writing {}", path.display()))?;
        f.write_all(bytes)
            .with_context(|| format!("failed writing {}", path.display()))?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        fs::write(path, bytes).with_context(|| format!("failed writing {}", path.display()))
    }
}

fn prompt_line(label: &str, default: &str, non_interactive: bool) -> Result<String> {
    if non_interactive {
        return Ok(default.to_owned());
    }
    print!("{label} [{default}]: ");
    io::stdout().flush()?;
    let mut buf = String::new();
    io::stdin().lock().read_line(&mut buf)?;
    let trimmed = buf.trim();
    if trimmed.is_empty() {
        Ok(default.to_owned())
    } else {
        Ok(trimmed.to_owned())
    }
}

fn prompt_yes_no(label: &str, default_yes: bool, non_interactive: bool) -> Result<bool> {
    if non_interactive {
        return Ok(default_yes);
    }
    let hint = if default_yes { "Y/n" } else { "y/N" };
    print!("{label} [{hint}]: ");
    io::stdout().flush()?;
    let mut buf = String::new();
    io::stdin().lock().read_line(&mut buf)?;
    let low = buf.trim().to_ascii_lowercase();
    Ok(match low.as_str() {
        "" => default_yes,
        "y" | "yes" => true,
        _ => false,
    })
}

fn detect_default_cwd(arg_cwd: Option<&PathBuf>) -> String {
    if let Some(p) = arg_cwd {
        return p.display().to_string();
    }
    if let Some(saved) = read_saved_env_value("REDSTART_CWD") {
        return saved;
    }
    if let Ok(home) = std::env::var("HOME") {
        let repos = PathBuf::from(&home).join("source").join("repos");
        if repos.is_dir() {
            return repos.display().to_string();
        }
        return home;
    }
    std::env::current_dir().map_or_else(|_| ".".to_owned(), |p| p.display().to_string())
}

fn detect_tailscale_dns() -> Option<String> {
    let out = Command::new("tailscale")
        .args(["status", "--self", "--json"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    let dns = parsed.get("Self")?.get("DNSName")?.as_str()?;
    let trimmed = dns.trim_end_matches('.');
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn render_systemd_unit(
    bin_path: &str,
    env_path: &Path,
    port: u16,
    cwd: &str,
    path_env: &str,
) -> String {
    let env = env_path.display();
    format!(
        "[Unit]\nDescription=Redstart ACP host server and Web UI\nAfter=network-online.target\nWants=network-online.target\n\n[Service]\nType=simple\nWorkingDirectory={cwd}\nEnvironment=PATH={path_env}\nEnvironment=RUST_LOG=info\nEnvironmentFile=-{env}\nExecStart={bin_path} --bind 127.0.0.1:{port} --cwd {cwd}\nRestart=always\nRestartSec=3\n\n[Install]\nWantedBy=default.target\n"
    )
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

fn configure_tailscale(args: &SetupArgs, port: u16) -> Result<(Option<String>, Option<String>)> {
    if args.no_tailscale {
        return Ok((None, None));
    }
    let Some(dns) = detect_tailscale_dns() else {
        println!("4. Tailscale CLI not logged in or not found; skipping HTTPS serve setup.\n");
        return Ok((None, None));
    };
    println!("4. Tailscale detected: {dns}");
    let expose = prompt_yes_no(
        &format!(
            "   Expose privately over Tailscale HTTPS (https://{dns}:{})?",
            args.https_port
        ),
        true,
        args.non_interactive,
    )?;
    if !expose {
        println!();
        return Ok((None, None));
    }
    let target = format!("http://127.0.0.1:{port}");
    let https_flag = format!("--https={}", args.https_port);
    let ok = Command::new("tailscale")
        .args(["serve", "--bg", &https_flag, &target])
        .status()
        .is_ok_and(|s| s.success());
    let urls = if ok {
        println!("   Configured `tailscale serve --bg {https_flag} {target}`.\n");
        (
            Some(format!("wss://{dns}:{}/acp", args.https_port)),
            Some(format!("https://{dns}:{}/", args.https_port)),
        )
    } else {
        println!(
            "   Could not configure Tailscale Serve automatically. Run:\n   tailscale serve --bg {https_flag} {target}\n"
        );
        (None, None)
    };
    Ok(urls)
}

/// Runs the interactive Redstart host setup wizard.
pub fn run_setup(args: &SetupArgs) -> Result<()> {
    println!("\nRedstart Server Interactive Setup\n=================================");
    println!(
        "One `redstart-server` service auto-discovers and supervises all your ACP agents on demand.\n"
    );

    let default_cwd = detect_default_cwd(args.cwd.as_ref());
    let cwd = prompt_line(
        "1. Default workspace directory",
        &default_cwd,
        args.non_interactive,
    )?;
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

    let port_str = prompt_line(
        "2. Local bind port (127.0.0.1)",
        &args.port.to_string(),
        args.non_interactive,
    )?;
    let port: u16 = port_str.parse().unwrap_or(args.port);
    println!();

    let env_path = default_env_path();
    let token = configure_token(args, &env_path)?;
    let (public_ws_url, public_web_url) = configure_tailscale(args, port)?;

    write_env_file(&env_path, token.as_deref(), &cwd, public_ws_url.as_deref())?;
    println!(
        "   Saved configuration to {} (mode 0600).\n",
        env_path.display()
    );

    if !args.no_systemd && cfg!(target_os = "linux") {
        if prompt_yes_no(
            "5. Install & start persistent `systemd --user` service (redstart-server.service)?",
            true,
            args.non_interactive,
        )? {
            install_systemd_service(&env_path, port, &cwd)?;
        }
        println!();
    }

    let pairing =
        resolve_pairing_uri_with_port(public_ws_url, None, Some(cwd), token.clone(), "/acp", port);
    println!("Pairing QR Code (scan in the Redstart Android app):\n");
    if let Ok(qr) = render_terminal_qr(&pairing.to_uri_string()) {
        println!("{qr}");
    }
    println!("Pairing URI: {}", pairing.to_uri_string());
    let web_base = public_web_url.unwrap_or_else(|| format!("http://127.0.0.1:{port}/"));
    if let Some(tok) = token {
        println!();
        println!("Web UI one-click unlock URL (sets HttpOnly cookie & strips token from URL):");
        println!("  {web_base}?token={tok}");
    } else {
        println!();
        println!("Web UI URL: {web_base}");
    }
    println!();
    Ok(())
}

fn install_systemd_service(env_path: &Path, port: u16, cwd: &str) -> Result<()> {
    let home = std::env::var("HOME").context("HOME environment variable not set")?;
    let unit_dir = PathBuf::from(&home).join(".config/systemd/user");
    fs::create_dir_all(&unit_dir)?;
    let unit_path = unit_dir.join("redstart-server.service");
    let bin_path = std::env::current_exe().map_or_else(
        |_| format!("{home}/.cargo/bin/redstart-server"),
        |p| p.display().to_string(),
    );
    let path_env = std::env::var("PATH")
        .unwrap_or_else(|_| format!("{home}/.local/bin:{home}/.cargo/bin:/usr/local/bin:/usr/bin"));
    let unit_contents = render_systemd_unit(&bin_path, env_path, port, cwd, &path_env);
    fs::write(&unit_path, unit_contents)?;
    println!("   Wrote {}", unit_path.display());

    let _ = Command::new("systemctl")
        .args(["--user", "daemon-reload"])
        .status();
    let status = Command::new("systemctl")
        .args(["--user", "enable", "--now", "redstart-server.service"])
        .status();
    let _ = Command::new("systemctl")
        .args(["--user", "restart", "redstart-server.service"])
        .status();
    if status.is_ok_and(|s| s.success()) {
        println!("   Enabled and started `redstart-server.service`.");
    } else {
        println!("   Run `systemctl --user enable --now redstart-server.service` to start.");
    }
    Ok(())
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

    #[test]
    fn writes_and_reads_private_env_file() {
        let dir = std::env::temp_dir().join(format!("redstart-setup-test-{}", std::process::id()));
        let env_path = dir.join("server.env");
        write_env_file(
            &env_path,
            Some("deadbeef1234"),
            "/tmp/repos",
            Some("wss://box.ts.net:8444/acp"),
        )
        .expect("write env");
        assert_eq!(
            read_env_value_from(&env_path, "REDSTART_TOKEN").as_deref(),
            Some("deadbeef1234")
        );
        assert_eq!(
            read_env_value_from(&env_path, "REDSTART_CWD").as_deref(),
            Some("/tmp/repos")
        );
        assert_eq!(
            read_env_value_from(&env_path, "REDSTART_PUBLIC_URL").as_deref(),
            Some("wss://box.ts.net:8444/acp")
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn systemd_unit_uses_environment_file_without_cli_token() {
        let unit = render_systemd_unit(
            "/bin/redstart-server",
            Path::new("/etc/redstart/server.env"),
            9123,
            "/repos",
            "/usr/bin",
        );
        assert!(unit.contains("EnvironmentFile=-/etc/redstart/server.env"));
        assert!(!unit.contains("--token") && !unit.contains("--command"));
    }
}
