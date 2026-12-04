use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};

/// Renders a Linux `systemd --user` unit that loads secrets via `EnvironmentFile` (never CLI args).
#[must_use]
pub fn render_systemd_unit(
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

fn xml_escape(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Renders a macOS `launchd` `LaunchAgent` plist (`~/Library/LaunchAgents/cc.westness.redstart.plist`).
#[must_use]
pub fn render_launchd_plist(
    bin_path: &str,
    port: u16,
    cwd: &str,
    path_env: &str,
    token: Option<&str>,
    public_url: Option<&str>,
    log_dir: &Path,
) -> String {
    let stdout_log = xml_escape(&log_dir.join("redstart-server.log").display().to_string());
    let stderr_log = xml_escape(
        &log_dir
            .join("redstart-server.err.log")
            .display()
            .to_string(),
    );
    let bin = xml_escape(bin_path);
    let cwd_esc = xml_escape(cwd);
    let path_esc = xml_escape(path_env);
    let mut extra_env = String::new();
    if let Some(tok) = token {
        let _ = writeln!(
            extra_env,
            "    <key>REDSTART_TOKEN</key>\n    <string>{}</string>",
            xml_escape(tok)
        );
    }
    if let Some(url) = public_url {
        let _ = writeln!(
            extra_env,
            "    <key>REDSTART_PUBLIC_URL</key>\n    <string>{}</string>",
            xml_escape(url)
        );
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
<plist version=\"1.0\">\n\
<dict>\n\
  <key>Label</key>\n\
  <string>cc.westness.redstart</string>\n\
  <key>ProgramArguments</key>\n\
  <array>\n\
    <string>{bin}</string>\n\
    <string>--bind</string>\n\
    <string>127.0.0.1:{port}</string>\n\
    <string>--cwd</string>\n\
    <string>{cwd_esc}</string>\n\
  </array>\n\
  <key>WorkingDirectory</key>\n\
  <string>{cwd_esc}</string>\n\
  <key>EnvironmentVariables</key>\n\
  <dict>\n\
    <key>PATH</key>\n\
    <string>{path_esc}</string>\n\
    <key>RUST_LOG</key>\n\
    <string>info</string>\n\
    <key>REDSTART_CWD</key>\n\
    <string>{cwd_esc}</string>\n\
{extra_env}  </dict>\n\
  <key>RunAtLoad</key>\n\
  <true/>\n\
  <key>KeepAlive</key>\n\
  <true/>\n\
  <key>StandardOutPath</key>\n\
  <string>{stdout_log}</string>\n\
  <key>StandardErrorPath</key>\n\
  <string>{stderr_log}</string>\n\
</dict>\n\
</plist>\n"
    )
}

/// Renders a Windows launcher `.cmd` script invoked by Task Scheduler at user logon.
#[must_use]
pub fn render_windows_launcher(bin_path: &str, env_path: &Path, port: u16, cwd: &str) -> String {
    let env = env_path.display();
    format!(
        "@echo off\r\n\
setlocal enabledelayedexpansion\r\n\
if exist \"{env}\" (\r\n\
  for /f \"usebackq eol=# tokens=1,* delims==\" %%A in (\"{env}\") do set \"%%A=%%B\"\r\n\
)\r\n\
cd /d \"{cwd}\"\r\n\
\"{bin_path}\" --bind 127.0.0.1:{port} --cwd \"{cwd}\"\r\n"
    )
}

/// Installs & enables the OS-appropriate persistent background service for the current platform.
pub fn install_background_service(
    env_path: &Path,
    port: u16,
    cwd: &str,
    token: Option<&str>,
    public_url: Option<&str>,
    enable_linger: bool,
) -> Result<()> {
    if cfg!(target_os = "linux") {
        return install_linux_systemd(env_path, port, cwd, enable_linger);
    }
    if cfg!(target_os = "macos") {
        return install_macos_launchd(port, cwd, token, public_url);
    }
    if cfg!(target_os = "windows") {
        return install_windows_task(env_path, port, cwd);
    }
    println!(
        "   Background service auto-install is not supported on this OS; run `redstart-server` manually."
    );
    Ok(())
}

fn current_bin_path(fallback: String) -> String {
    std::env::current_exe().map_or(fallback, |p| p.display().to_string())
}

fn install_linux_systemd(env_path: &Path, port: u16, cwd: &str, enable_linger: bool) -> Result<()> {
    let home = std::env::var("HOME").context("HOME environment variable not set")?;
    let unit_dir = PathBuf::from(&home).join(".config/systemd/user");
    fs::create_dir_all(&unit_dir)?;
    let unit_path = unit_dir.join("redstart-server.service");
    let bin_path = current_bin_path(format!("{home}/.cargo/bin/redstart-server"));
    let path_env = std::env::var("PATH")
        .unwrap_or_else(|_| format!("{home}/.local/bin:{home}/.cargo/bin:/usr/local/bin:/usr/bin"));
    fs::write(
        &unit_path,
        render_systemd_unit(&bin_path, env_path, port, cwd, &path_env),
    )?;
    println!("   Wrote {}", unit_path.display());

    let _ = Command::new("systemctl")
        .args(["--user", "daemon-reload"])
        .status();
    let enabled = Command::new("systemctl")
        .args(["--user", "enable", "--now", "redstart-server.service"])
        .status()
        .is_ok_and(|s| s.success());
    let _ = Command::new("systemctl")
        .args(["--user", "restart", "redstart-server.service"])
        .status();
    if enabled {
        println!("   Enabled and started `redstart-server.service`.");
    } else {
        println!("   Run `systemctl --user enable --now redstart-server.service` to start.");
    }
    if enable_linger && let Ok(user) = std::env::var("USER") {
        let ok = Command::new("loginctl")
            .args(["enable-linger", &user])
            .status()
            .is_ok_and(|s| s.success());
        if ok {
            println!("   Enabled systemd linger for `{user}` (starts on boot before login).");
        } else {
            println!("   Tip: run `loginctl enable-linger {user}` to keep running after reboot.");
        }
    }
    Ok(())
}

fn install_macos_launchd(
    port: u16,
    cwd: &str,
    token: Option<&str>,
    public_url: Option<&str>,
) -> Result<()> {
    let home = std::env::var("HOME").context("HOME environment variable not set")?;
    let agents_dir = PathBuf::from(&home).join("Library/LaunchAgents");
    let log_dir = PathBuf::from(&home).join("Library/Logs/Redstart");
    fs::create_dir_all(&agents_dir)?;
    fs::create_dir_all(&log_dir)?;
    let plist_path = agents_dir.join("cc.westness.redstart.plist");
    let bin_path = current_bin_path(format!("{home}/.cargo/bin/redstart-server"));
    let path_env = std::env::var("PATH").unwrap_or_else(|_| {
        format!(
            "{home}/.local/bin:{home}/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin"
        )
    });
    let plist = render_launchd_plist(&bin_path, port, cwd, &path_env, token, public_url, &log_dir);
    crate::setup::write_private_file(&plist_path, plist.as_bytes())?;
    println!("   Wrote {} (mode 0600).", plist_path.display());

    let uid_out = Command::new("id").arg("-u").output().ok();
    let uid = uid_out
        .as_ref()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .filter(|s| !s.is_empty());
    if let Some(uid_str) = uid {
        let domain = format!("gui/{uid_str}");
        let plist_str = plist_path.display().to_string();
        let _ = Command::new("launchctl")
            .args(["bootout", &domain, &plist_str])
            .status();
        let ok = Command::new("launchctl")
            .args(["bootstrap", &domain, &plist_str])
            .status()
            .is_ok_and(|s| s.success());
        if ok {
            println!("   Loaded LaunchAgent `cc.westness.redstart` via launchctl.");
            return Ok(());
        }
    }
    println!(
        "   Run `launchctl load -w {}` to start the LaunchAgent.",
        plist_path.display()
    );
    Ok(())
}

fn install_windows_task(env_path: &Path, port: u16, cwd: &str) -> Result<()> {
    let base = env_path
        .parent()
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
    fs::create_dir_all(&base)?;
    let launcher_path = base.join("start-redstart-server.cmd");
    let bin_path = current_bin_path("redstart-server.exe".to_owned());
    let script = render_windows_launcher(&bin_path, env_path, port, cwd);
    fs::write(&launcher_path, script)?;
    println!("   Wrote {}", launcher_path.display());

    let tr = format!("\"{}\"", launcher_path.display());
    let ok = Command::new("schtasks")
        .args([
            "/Create",
            "/TN",
            "RedstartServer",
            "/SC",
            "ONLOGON",
            "/TR",
            &tr,
            "/F",
        ])
        .status()
        .is_ok_and(|s| s.success());
    if ok {
        let _ = Command::new("schtasks")
            .args(["/Run", "/TN", "RedstartServer"])
            .status();
        println!("   Registered and started Scheduled Task `RedstartServer` (runs at logon).");
    } else {
        println!(
            "   Run `{}` manually or create a Task Scheduler logon task.",
            launcher_path.display()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn launchd_plist_contains_keepalive_and_escapes_xml() {
        let plist = render_launchd_plist(
            "/Users/dev/.cargo/bin/redstart-server",
            9123,
            "/Users/dev/repos & work",
            "/opt/homebrew/bin:/usr/bin",
            Some("tok123"),
            Some("wss://my-host.ts.net:8444/acp"),
            Path::new("/Users/dev/Library/Logs/Redstart"),
        );
        assert!(plist.contains("<string>cc.westness.redstart</string>"));
        assert!(plist.contains("<key>KeepAlive</key>"));
        assert!(plist.contains("repos &amp; work"));
        assert!(plist.contains("<key>REDSTART_TOKEN</key>"));
    }

    #[test]
    fn windows_launcher_loads_env_file_without_cli_token() {
        let cmd = render_windows_launcher(
            r"C:\Users\dev\.cargo\bin\redstart-server.exe",
            Path::new(r"C:\Users\dev\AppData\Roaming\redstart\server.env"),
            9123,
            r"C:\Users\dev\repos",
        );
        assert!(cmd.contains("server.env"));
        assert!(cmd.contains("--bind 127.0.0.1:9123"));
        assert!(!cmd.contains("--token"));
    }
}
