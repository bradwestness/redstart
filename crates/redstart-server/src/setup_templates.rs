use std::path::Path;

use anyhow::{Result, bail};

use crate::env_file::validate_env_value;

fn systemd_escape_value(raw: &str) -> Result<String> {
    validate_env_value("systemd unit value", raw)?;
    Ok(raw.replace('%', "%%"))
}

fn systemd_escape_quoted(raw: &str) -> Result<String> {
    validate_env_value("systemd quoted value", raw)?;
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '%' => out.push_str("%%"),
            other => out.push(other),
        }
    }
    Ok(out)
}

fn systemd_escape_exec_arg(raw: &str) -> Result<String> {
    validate_env_value("systemd ExecStart argument", raw)?;
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '$' => out.push_str("$$"),
            '%' => out.push_str("%%"),
            other => out.push(other),
        }
    }
    Ok(out)
}

/// Renders a Linux `systemd --user` unit that loads secrets via `EnvironmentFile` / `--env-file`.
pub fn render_systemd_unit(
    bin_path: &str,
    env_path: &Path,
    port: u16,
    cwd: &str,
    path_env: &str,
) -> Result<String> {
    let env_str = env_path.display().to_string();
    let cwd_val = systemd_escape_value(cwd)?;
    let env_val = systemd_escape_value(&env_str)?;
    let path_quoted = systemd_escape_quoted(path_env)?;
    let bin_arg = systemd_escape_exec_arg(bin_path)?;
    let env_arg = systemd_escape_exec_arg(&env_str)?;

    Ok(format!(
        "[Unit]\n\
Description=Redstart ACP host server and Web UI\n\n\
[Service]\n\
Type=simple\n\
WorkingDirectory={cwd_val}\n\
Environment=\"PATH={path_quoted}\"\n\
Environment=RUST_LOG=info\n\
EnvironmentFile=-{env_val}\n\
ExecStart=\"{bin_arg}\" --bind 127.0.0.1:{port} --env-file \"{env_arg}\"\n\
Restart=always\n\
RestartSec=3\n\n\
[Install]\n\
WantedBy=default.target\n"
    ))
}

pub(crate) fn xml_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        let code = ch as u32;
        if (code < 0x20 && !matches!(ch, '\t' | '\n' | '\r')) || code == 0x7F {
            continue;
        }
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}

/// Renders a macOS `launchd` `LaunchAgent` plist (`~/Library/LaunchAgents/cc.westness.redstart.plist`).
///
/// Secrets are NOT embedded in the plist; `redstart-server` reads them from `server.env` via `--env-file`.
pub fn render_launchd_plist(
    bin_path: &str,
    env_path: &Path,
    port: u16,
    cwd: &str,
    path_env: &str,
    log_dir: &Path,
) -> Result<String> {
    let env_str = env_path.display().to_string();
    validate_env_value("launchd binary path", bin_path)?;
    validate_env_value("launchd env path", &env_str)?;
    validate_env_value("launchd cwd", cwd)?;
    validate_env_value("launchd PATH", path_env)?;

    let stdout_log = xml_escape(&log_dir.join("redstart-server.log").display().to_string());
    let stderr_log = xml_escape(
        &log_dir
            .join("redstart-server.err.log")
            .display()
            .to_string(),
    );
    let bin = xml_escape(bin_path);
    let env_esc = xml_escape(&env_str);
    let cwd_esc = xml_escape(cwd);
    let path_esc = xml_escape(path_env);

    Ok(format!(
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
    <string>--env-file</string>\n\
    <string>{env_esc}</string>\n\
  </array>\n\
  <key>WorkingDirectory</key>\n\
  <string>{cwd_esc}</string>\n\
  <key>EnvironmentVariables</key>\n\
  <dict>\n\
    <key>PATH</key>\n\
    <string>{path_esc}</string>\n\
    <key>RUST_LOG</key>\n\
    <string>info</string>\n\
  </dict>\n\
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
    ))
}

fn ps_single_quote(raw: &str) -> Result<String> {
    validate_env_value("PowerShell path", raw)?;
    Ok(format!("'{}'", raw.replace('\'', "''")))
}

/// Renders a Windows PowerShell launcher script invoked invisibly by Task Scheduler at user logon.
pub fn render_windows_ps_launcher(
    bin_path: &str,
    env_path: &Path,
    port: u16,
    cwd: &str,
    log_path: &Path,
) -> Result<String> {
    let bin_q = ps_single_quote(bin_path)?;
    let env_q = ps_single_quote(&env_path.display().to_string())?;
    let cwd_q = ps_single_quote(cwd)?;
    let log_q = ps_single_quote(&log_path.display().to_string())?;
    Ok(format!(
        "$ErrorActionPreference = 'Stop'\r\n\
Set-Location -LiteralPath {cwd_q}\r\n\
& {bin_q} '--bind' '127.0.0.1:{port}' '--env-file' {env_q} *>> {log_q}\r\n"
    ))
}

/// Renders a Windows Task Scheduler XML definition scoped to the current user (no Admin required,
/// no 72-hour timeout, allowed on battery, stops existing instance on re-run, and auto-restarts).
pub fn render_windows_task_xml(user_id: &str, launcher_path: &Path) -> Result<String> {
    let launcher_str = launcher_path.display().to_string();
    validate_env_value("Windows task user_id", user_id)?;
    validate_env_value("Windows launcher path", &launcher_str)?;
    if launcher_str.contains('"') {
        bail!("Windows launcher path must not contain double quotes");
    }
    let user_xml = xml_escape(user_id);
    let args_xml = xml_escape(&format!(
        "-NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -File \"{launcher_str}\""
    ));
    Ok(format!(
        "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\r\n\
<Task version=\"1.2\" xmlns=\"http://schemas.microsoft.com/windows/2004/02/mit/task\">\r\n\
  <Triggers>\r\n\
    <LogonTrigger>\r\n\
      <Enabled>true</Enabled>\r\n\
      <UserId>{user_xml}</UserId>\r\n\
    </LogonTrigger>\r\n\
  </Triggers>\r\n\
  <Principals>\r\n\
    <Principal id=\"Author\">\r\n\
      <UserId>{user_xml}</UserId>\r\n\
      <LogonType>InteractiveToken</LogonType>\r\n\
      <RunLevel>LeastPrivilege</RunLevel>\r\n\
    </Principal>\r\n\
  </Principals>\r\n\
  <Settings>\r\n\
    <MultipleInstancesPolicy>StopExisting</MultipleInstancesPolicy>\r\n\
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>\r\n\
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>\r\n\
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>\r\n\
    <Hidden>true</Hidden>\r\n\
    <RestartOnFailure>\r\n\
      <Interval>PT1M</Interval>\r\n\
      <Count>999</Count>\r\n\
    </RestartOnFailure>\r\n\
    <Enabled>true</Enabled>\r\n\
  </Settings>\r\n\
  <Actions Context=\"Author\">\r\n\
    <Exec>\r\n\
      <Command>powershell.exe</Command>\r\n\
      <Arguments>{args_xml}</Arguments>\r\n\
    </Exec>\r\n\
  </Actions>\r\n\
</Task>\r\n"
    ))
}

/// Merges the current `PATH` with standard user/Homebrew/Cargo binary directories without duplicates.
#[must_use]
pub fn build_merged_unix_path(existing_path: Option<&str>, home: &str, is_macos: bool) -> String {
    let mut entries: Vec<String> = Vec::new();
    let mut push_unique = |dir: String| {
        if !dir.is_empty() && !entries.iter().any(|e| e == &dir) {
            entries.push(dir);
        }
    };
    if let Some(raw) = existing_path {
        for part in raw.split(':') {
            push_unique(part.trim().to_owned());
        }
    }
    push_unique(format!("{home}/.local/bin"));
    push_unique(format!("{home}/.cargo/bin"));
    if is_macos {
        push_unique("/opt/homebrew/bin".to_owned());
    }
    push_unique("/usr/local/bin".to_owned());
    push_unique("/usr/bin".to_owned());
    push_unique("/bin".to_owned());
    entries.join(":")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn systemd_unit_escapes_spaces_dollar_and_percent_and_rejects_newlines() {
        let unit = render_systemd_unit(
            "/home/dev user/.cargo/bin/redstart-server",
            Path::new("/home/dev user/.config/redstart/server.env"),
            9123,
            "/home/dev user/100% $REDSTART_TOKEN",
            "/usr/bin:/mnt/c/Program Files/Tool",
        )
        .expect("render systemd");
        assert!(!unit.contains("network-online.target"));
        assert!(unit.contains("Environment=\"PATH=/usr/bin:/mnt/c/Program Files/Tool\""));
        assert!(unit.contains("WorkingDirectory=/home/dev user/100%% $REDSTART_TOKEN"));
        assert!(unit.contains(
            "ExecStart=\"/home/dev user/.cargo/bin/redstart-server\" --bind 127.0.0.1:9123 --env-file \"/home/dev user/.config/redstart/server.env\""
        ));
        assert!(!unit.contains("--token"));

        assert!(
            render_systemd_unit(
                "/bin/redstart-server",
                Path::new("/etc/server.env"),
                9123,
                "/tmp/bad\nExecStartPre=/bin/evil",
                "/usr/bin"
            )
            .is_err()
        );
    }

    #[test]
    fn launchd_plist_uses_env_file_without_embedding_token() {
        let plist = render_launchd_plist(
            "/Users/dev/.cargo/bin/redstart-server",
            Path::new("/Users/dev/.config/redstart/server.env"),
            9123,
            "/Users/dev/repos & work",
            "/opt/homebrew/bin:/usr/bin",
            Path::new("/Users/dev/Library/Logs/Redstart"),
        )
        .expect("render plist");
        assert!(plist.contains("<string>cc.westness.redstart</string>"));
        assert!(plist.contains("<string>--env-file</string>"));
        assert!(plist.contains("repos &amp; work"));
        assert!(!plist.contains("REDSTART_TOKEN"));
    }

    #[test]
    fn windows_launcher_and_task_xml_are_injection_safe() {
        let ps = render_windows_ps_launcher(
            r"C:\Users\O'Brien\.cargo\bin\redstart-server.exe",
            Path::new(r"C:\Users\O'Brien\AppData\Roaming\redstart\server.env"),
            9123,
            r"C:\Users\O'Brien\repos & !work\",
            Path::new(r"C:\Users\O'Brien\AppData\Roaming\redstart\redstart-server.log"),
        )
        .expect("render ps launcher");
        assert!(ps.contains("O''Brien"));
        assert!(ps.contains("--env-file"));
        assert!(!ps.contains("enabledelayedexpansion"));

        let xml = render_windows_task_xml(
            r"DESKTOP\O'Brien",
            Path::new(r"C:\Users\O'Brien\AppData\Roaming\redstart\start-redstart-server.ps1"),
        )
        .expect("render task xml");
        assert!(xml.contains("<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>"));
        assert!(xml.contains("<MultipleInstancesPolicy>StopExisting</MultipleInstancesPolicy>"));
        assert!(xml.contains("<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>"));
        assert!(xml.contains("O&apos;Brien"));
    }

    #[test]
    fn merged_unix_path_appends_homebrew_and_cargo_bins_without_dups() {
        let p = build_merged_unix_path(Some("/usr/bin:/bin"), "/Users/dev", true);
        assert!(p.contains("/opt/homebrew/bin"));
        assert!(p.contains("/Users/dev/.cargo/bin"));
        assert_eq!(p.matches("/usr/bin").count(), 1);
    }
}
