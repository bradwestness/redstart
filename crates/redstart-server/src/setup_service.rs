use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{Context, Result};

use crate::env_file::{user_home_dir, write_private_file};
pub use crate::setup_templates::{
    build_merged_unix_path, render_launchd_plist, render_systemd_unit, render_windows_ps_launcher,
    render_windows_task_xml,
};

/// Installs & enables the OS-appropriate persistent background service for the current platform.
pub fn install_background_service(
    env_path: &Path,
    port: u16,
    cwd: &str,
    enable_linger: bool,
) -> Result<()> {
    if cfg!(target_os = "linux") {
        return install_linux_systemd(env_path, port, cwd, enable_linger);
    }
    if cfg!(target_os = "macos") {
        return install_macos_launchd(env_path, port, cwd);
    }
    if cfg!(target_os = "windows") {
        return install_windows_task(env_path, port, cwd);
    }
    println!(
        "   Background service auto-install is not supported on this OS; run `redstart-server --env-file {}` manually.",
        env_path.display()
    );
    Ok(())
}

fn current_bin_path(fallback: String) -> String {
    let resolved = std::env::current_exe().map_or(fallback, |p| p.display().to_string());
    if resolved.contains("/target/debug/")
        || resolved.contains("\\target\\debug\\")
        || resolved.contains("/target/release/")
        || resolved.contains("\\target\\release\\")
    {
        println!(
            "   Warning: registering binary inside a Cargo build directory ({resolved}); consider installing with `cargo install --path crates/redstart-server --locked --force`."
        );
    }
    resolved
}

fn resolve_unix_username() -> Option<String> {
    for key in ["USER", "LOGNAME"] {
        if let Ok(val) = std::env::var(key)
            && !val.trim().is_empty()
        {
            return Some(val.trim().to_owned());
        }
    }
    let out = Command::new("id").arg("-un").output().ok()?;
    if !out.status.success() {
        return None;
    }
    let name = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (!name.is_empty()).then_some(name)
}

pub(crate) fn current_user_linger_enabled() -> bool {
    resolve_unix_username().is_some_and(|u| is_linger_enabled(&u))
}

fn is_linger_enabled(user: &str) -> bool {
    Command::new("loginctl")
        .args(["show-user", user, "-p", "Linger", "--value"])
        .output()
        .is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "yes")
}

fn install_linux_systemd(env_path: &Path, port: u16, cwd: &str, enable_linger: bool) -> Result<()> {
    let home = user_home_dir().context("HOME environment variable not set")?;
    let home_str = home.display().to_string();
    let config_root = std::env::var("XDG_CONFIG_HOME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map_or_else(|| home.join(".config"), PathBuf::from);
    let unit_dir = config_root.join("systemd").join("user");
    fs::create_dir_all(&unit_dir)?;
    let unit_path = unit_dir.join("redstart-server.service");
    let bin_path = current_bin_path(format!("{home_str}/.cargo/bin/redstart-server"));
    let path_env = build_merged_unix_path(std::env::var("PATH").ok().as_deref(), &home_str, false);
    let unit = render_systemd_unit(&bin_path, env_path, port, cwd, &path_env)?;
    fs::write(&unit_path, unit)?;
    println!("   Wrote {}", unit_path.display());

    let reloaded = Command::new("systemctl")
        .args(["--user", "daemon-reload"])
        .status()
        .is_ok_and(|s| s.success());
    let enabled = reloaded
        && Command::new("systemctl")
            .args(["--user", "enable", "redstart-server.service"])
            .status()
            .is_ok_and(|s| s.success());
    let restarted = enabled
        && Command::new("systemctl")
            .args(["--user", "restart", "redstart-server.service"])
            .status()
            .is_ok_and(|s| s.success());

    if restarted {
        println!("   Enabled and restarted `redstart-server.service`.");
    } else {
        println!(
            "   Warning: could not reload/start `redstart-server.service` automatically. Run:\n\
     systemctl --user daemon-reload && systemctl --user enable --now redstart-server.service"
        );
    }

    if enable_linger && let Some(user) = resolve_unix_username() {
        if is_linger_enabled(&user) {
            println!("   Systemd linger is already enabled for `{user}`.");
        } else {
            // Use --no-ask-password so user-level setup never prompts for sudo/polkit elevation.
            let ok = Command::new("loginctl")
                .args(["--no-ask-password", "enable-linger", &user])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
            if ok {
                println!("   Enabled systemd linger for `{user}` (starts on boot before login).");
            } else {
                println!(
                    "   Skipped linger (requires admin/polkit approval on this distro); your user service still runs automatically whenever you're logged in."
                );
                println!(
                    "   Optional (if you want boot-before-login): loginctl enable-linger {user}"
                );
            }
        }
    }
    Ok(())
}

fn install_macos_launchd(env_path: &Path, port: u16, cwd: &str) -> Result<()> {
    let home = user_home_dir().context("HOME environment variable not set")?;
    let home_str = home.display().to_string();
    let agents_dir = home.join("Library/LaunchAgents");
    let log_dir = home.join("Library/Logs/Redstart");
    fs::create_dir_all(&agents_dir)?;
    fs::create_dir_all(&log_dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&log_dir, fs::Permissions::from_mode(0o700))
            .with_context(|| format!("failed setting 0700 on {}", log_dir.display()))?;
    }
    let plist_path = agents_dir.join("cc.westness.redstart.plist");
    let bin_path = current_bin_path(format!("{home_str}/.cargo/bin/redstart-server"));
    let path_env = build_merged_unix_path(std::env::var("PATH").ok().as_deref(), &home_str, true);
    let plist = render_launchd_plist(&bin_path, env_path, port, cwd, &path_env, &log_dir)?;
    write_private_file(&plist_path, plist.as_bytes())?;
    println!("   Wrote {} (mode 0600).", plist_path.display());

    let uid = Command::new("id")
        .arg("-u")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .filter(|s| !s.is_empty());

    if let Some(uid_str) = uid {
        let plist_str = plist_path.display().to_string();
        for domain in [format!("gui/{uid_str}"), format!("user/{uid_str}")] {
            let service_target = format!("{domain}/cc.westness.redstart");
            let _ = Command::new("launchctl")
                .args(["bootout", &domain, &plist_str])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            let _ = Command::new("launchctl")
                .args(["enable", &service_target])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();

            for attempt in 0..3 {
                if attempt > 0 {
                    std::thread::sleep(Duration::from_millis(250));
                }
                let ok = Command::new("launchctl")
                    .args(["bootstrap", &domain, &plist_str])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .is_ok_and(|s| s.success());
                if ok {
                    println!("   Loaded LaunchAgent `cc.westness.redstart` via `{domain}`.");
                    return Ok(());
                }
            }
        }
    }
    println!(
        "   Run `launchctl bootstrap gui/$(id -u) {}` to start the LaunchAgent.",
        plist_path.display()
    );
    Ok(())
}

fn current_windows_user_id() -> String {
    if let Ok(out) = Command::new("whoami").output()
        && out.status.success()
    {
        let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        if !text.is_empty() {
            return text;
        }
    }
    std::env::var("USERNAME").unwrap_or_default()
}

fn install_windows_task(env_path: &Path, port: u16, cwd: &str) -> Result<()> {
    let base = env_path
        .parent()
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
    fs::create_dir_all(&base)?;
    let launcher_path = base.join("start-redstart-server.ps1");
    let log_path = base.join("redstart-server.log");
    let xml_path = base.join("redstart-task.xml");
    let bin_path = current_bin_path("redstart-server.exe".to_owned());

    let script = render_windows_ps_launcher(&bin_path, env_path, port, cwd, &log_path)?;
    write_private_file(&launcher_path, script.as_bytes())?;
    println!("   Wrote {}", launcher_path.display());

    let user_id = current_windows_user_id();
    let task_xml = render_windows_task_xml(&user_id, &launcher_path)?;
    let mut utf16_bytes = Vec::with_capacity(2 + task_xml.len() * 2);
    utf16_bytes.extend_from_slice(&[0xFF, 0xFE]);
    for unit in task_xml.encode_utf16() {
        utf16_bytes.extend_from_slice(&unit.to_le_bytes());
    }
    write_private_file(&xml_path, &utf16_bytes)?;

    let _ = Command::new("schtasks")
        .args(["/End", "/TN", "RedstartServer"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    std::thread::sleep(Duration::from_millis(300));

    let created = Command::new("schtasks")
        .args([
            "/Create",
            "/TN",
            "RedstartServer",
            "/XML",
            &xml_path.display().to_string(),
            "/F",
        ])
        .status()
        .is_ok_and(|s| s.success());
    let _ = fs::remove_file(&xml_path);

    if created {
        let ran = Command::new("schtasks")
            .args(["/Run", "/TN", "RedstartServer"])
            .status()
            .is_ok_and(|s| s.success());
        if ran {
            println!("   Registered and started Scheduled Task `RedstartServer` (runs at logon).");
        } else {
            println!(
                "   Registered `RedstartServer`; run `schtasks /Run /TN RedstartServer` to start now."
            );
        }
    } else if install_windows_startup_fallback(&launcher_path) {
        println!(
            "   Task Scheduler restricted; installed user-level Startup folder launcher (no elevation required)."
        );
    } else {
        println!(
            "   Could not register logon startup automatically. Run:\n\
     powershell.exe -NoProfile -ExecutionPolicy Bypass -File \"{}\"",
            launcher_path.display()
        );
    }
    Ok(())
}

fn install_windows_startup_fallback(launcher_path: &Path) -> bool {
    let Ok(appdata) = std::env::var("APPDATA") else {
        return false;
    };
    let launcher_str = launcher_path.display().to_string();
    if launcher_str.contains('"') || launcher_str.contains('\r') || launcher_str.contains('\n') {
        return false;
    }
    let startup_dir = PathBuf::from(appdata)
        .join("Microsoft")
        .join("Windows")
        .join("Start Menu")
        .join("Programs")
        .join("Startup");
    if fs::create_dir_all(&startup_dir).is_err() {
        return false;
    }
    let cmd_path = startup_dir.join("RedstartServer.cmd");
    let escaped = launcher_str.replace('%', "%%");
    let body = format!(
        "@echo off\r\nstart \"\" /min powershell.exe -NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -File \"{escaped}\"\r\n"
    );
    if write_private_file(&cmd_path, body.as_bytes()).is_err() {
        return false;
    }
    let _ = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            &format!(
                "Start-Process -WindowStyle Hidden -FilePath 'powershell.exe' -ArgumentList @('-NoProfile','-NonInteractive','-WindowStyle','Hidden','-ExecutionPolicy','Bypass','-File','{}')",
                launcher_str.replace('\'', "''")
            ),
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    true
}
