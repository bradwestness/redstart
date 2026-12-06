//! Process respawn and user-service restart helpers for `redstart-server` self-update.

#[cfg(windows)]
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[cfg(target_os = "linux")]
use tracing::warn;

#[cfg(windows)]
const WINDOWS_CREATE_NO_WINDOW: u32 = 0x0800_0000;
#[cfg(windows)]
const WINDOWS_CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

static RESPAWN_ONCE: AtomicBool = AtomicBool::new(false);

/// Triggers an in-process server restart after `POST /api/server/update` swaps the binary.
/// On Unix, Axum graceful shutdown exits cleanly so `systemd` (`Restart=always`) / `launchd`
/// (`KeepAlive`) respawns the new binary. On Windows, spawns a detached relaunch helper
/// that waits for this PID to exit before restarting Task Scheduler or the Startup launcher.
pub fn schedule_in_process_respawn() {
    if RESPAWN_ONCE
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }
    tokio::spawn(async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        #[cfg(windows)]
        spawn_windows_relaunch_helper();
        crate::prompt_queue_drain_guard::trigger_graceful_shutdown();
    });
}

#[cfg(any(windows, test))]
pub(crate) fn build_windows_relaunch_script(parent_pid: u32) -> String {
    format!(
        "$sr = if ($env:SystemRoot) {{ $env:SystemRoot }} else {{ 'C:\\Windows' }}; \
         $st = Join-Path $sr 'System32\\schtasks.exe'; \
         $ps = Join-Path $sr 'System32\\WindowsPowerShell\\v1.0\\powershell.exe'; \
         try {{ Wait-Process -Id {parent_pid} -Timeout 20 -ErrorAction SilentlyContinue }} catch {{}}; \
         Start-Sleep -Milliseconds 300; \
         & $st /Run /TN RedstartServer *> $null; \
         if ($LASTEXITCODE -ne 0 -and $env:APPDATA) {{ \
           $ln = Join-Path $env:APPDATA 'redstart\\start-redstart-server.ps1'; \
           if ((Test-Path -LiteralPath $ln -PathType Leaf) -and ($ln -notmatch '[\"\\r\\n]')) {{ \
             Start-Process -WindowStyle Hidden -FilePath $ps -ArgumentList @('-NoProfile','-NonInteractive','-WindowStyle','Hidden','-ExecutionPolicy','Bypass','-File',('\"' + $ln + '\"')) \
           }} \
         }}"
    )
}

#[cfg(any(windows, test))]
pub(crate) fn build_windows_stop_other_servers_script(current_pid: u32) -> String {
    format!(
        "$procs = @(Get-Process -ErrorAction SilentlyContinue | \
         Where-Object {{ ($_.ProcessName -eq 'redstart-server' -or $_.ProcessName -eq 'redstart-server.exe') -and $_.Id -ne {current_pid} }}); \
         if ($procs.Count -gt 0) {{ \
           $procs | Stop-Process -Force -ErrorAction SilentlyContinue; \
           foreach ($p in $procs) {{ try {{ Wait-Process -Id $p.Id -Timeout 5 -ErrorAction SilentlyContinue }} catch {{}} }}; \
           Start-Sleep -Milliseconds 300 \
         }}"
    )
}

#[cfg(windows)]
fn windows_system32_dir() -> PathBuf {
    std::env::var_os("SystemRoot")
        .filter(|v| !v.is_empty())
        .map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from)
        .join("System32")
}

#[cfg(windows)]
fn windows_powershell_exe(sys32: &Path) -> PathBuf {
    sys32.join(r"WindowsPowerShell\v1.0\powershell.exe")
}

#[cfg(windows)]
fn spawn_windows_relaunch_helper() {
    use std::os::windows::process::CommandExt;
    use std::process::Stdio;
    let sys32 = windows_system32_dir();
    let ps_exe = windows_powershell_exe(&sys32);
    let script = build_windows_relaunch_script(std::process::id());
    let _ = std::process::Command::new(&ps_exe)
        .current_dir(&sys32)
        .env_remove("REDSTART_TOKEN")
        .creation_flags(WINDOWS_CREATE_NO_WINDOW | WINDOWS_CREATE_NEW_PROCESS_GROUP)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            &script,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

#[cfg(windows)]
fn stop_other_windows_servers(sys32: &Path, current_pid: u32) {
    use std::os::windows::process::CommandExt;
    use std::process::Stdio;
    let ps_exe = windows_powershell_exe(sys32);
    let script = build_windows_stop_other_servers_script(current_pid);
    let _ = std::process::Command::new(&ps_exe)
        .current_dir(sys32)
        .env_remove("REDSTART_TOKEN")
        .creation_flags(WINDOWS_CREATE_NO_WINDOW)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            &script,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Restarts the user-level background service (`systemd --user`, `launchd`, or Windows Task
/// Scheduler / Startup launcher) after a CLI `redstart-server update` replaces the binary on disk.
pub fn restart_user_service_if_running() {
    #[cfg(target_os = "linux")]
    {
        let active = std::process::Command::new("systemctl")
            .env_remove("REDSTART_TOKEN")
            .args(["--user", "is-active", "--quiet", "redstart-server.service"])
            .status()
            .is_ok_and(|s| s.success());
        if active {
            match std::process::Command::new("systemctl")
                .env_remove("REDSTART_TOKEN")
                .args(["--user", "restart", "redstart-server.service"])
                .status()
            {
                Ok(s) if s.success() => {
                    println!("Restarted systemd user service redstart-server.service.");
                }
                Ok(s) => warn!(status = %s, "Failed restarting redstart-server.service"),
                Err(err) => warn!(error = %err, "Failed invoking systemctl --user restart"),
            }
        }
    }
    #[cfg(target_os = "macos")]
    if let Ok(out) = std::process::Command::new("id").arg("-u").output() {
        let uid = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        if !uid.is_empty() {
            let target = format!("gui/{uid}/cc.westness.redstart");
            let _ = std::process::Command::new("launchctl")
                .env_remove("REDSTART_TOKEN")
                .args(["kickstart", "-k", &target])
                .status();
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Stdio;

        let sys32 = windows_system32_dir();
        let schtasks = sys32.join("schtasks.exe");
        let run_st = |args: &[&str]| {
            std::process::Command::new(&schtasks)
                .current_dir(&sys32)
                .env_remove("REDSTART_TOKEN")
                .args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success())
        };

        let current_pid = std::process::id();
        let mut stopped_others = false;
        let mut restarted_task = false;
        if run_st(&["/Query", "/TN", "RedstartServer"]) {
            let _ = run_st(&["/End", "/TN", "RedstartServer"]);
            // `schtasks /End` terminates asynchronously; wait briefly and ensure no previous
            // daemon still holds the listen port before starting the updated binary.
            std::thread::sleep(Duration::from_millis(500));
            stop_other_windows_servers(&sys32, current_pid);
            stopped_others = true;
            restarted_task = run_st(&["/Run", "/TN", "RedstartServer"]);
        }

        if !restarted_task && let Some(appdata) = std::env::var_os("APPDATA") {
            let launcher = PathBuf::from(appdata).join(r"redstart\start-redstart-server.ps1");
            if launcher.is_file() {
                if !stopped_others {
                    stop_other_windows_servers(&sys32, current_pid);
                }
                let ps_exe = windows_powershell_exe(&sys32);
                let _ = std::process::Command::new(&ps_exe)
                    .current_dir(&sys32)
                    .env_remove("REDSTART_TOKEN")
                    .creation_flags(WINDOWS_CREATE_NO_WINDOW | WINDOWS_CREATE_NEW_PROCESS_GROUP)
                    .args([
                        "-NoProfile",
                        "-NonInteractive",
                        "-WindowStyle",
                        "Hidden",
                        "-ExecutionPolicy",
                        "Bypass",
                        "-File",
                    ])
                    .arg(&launcher)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_stop_other_servers_script_excludes_current_pid_and_waits_for_exit() {
        let script = build_windows_stop_other_servers_script(9876);
        assert!(script.contains("$_.ProcessName -eq 'redstart-server'"));
        assert!(script.contains("$_.ProcessName -eq 'redstart-server.exe'"));
        assert!(script.contains("$_.Id -ne 9876"));
        assert!(script.contains("Stop-Process -Force"));
        assert!(script.contains("Wait-Process -Id $p.Id -Timeout 5"));
        assert!(script.contains("Start-Sleep -Milliseconds 300"));
    }
}
