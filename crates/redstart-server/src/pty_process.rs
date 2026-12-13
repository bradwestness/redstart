//! Platform-specific foreground process inspection and graceful process-group teardown
//! for Private Shell PTY sessions.

/// Resolves the short executable name (never command arguments or secrets) of an active
/// foreground process group on Unix, returning `None` when the shell itself is foreground.
#[cfg(unix)]
pub(super) fn detect_foreground_process(
    fg_pgrp: Option<i32>,
    shell_pid: Option<u32>,
) -> Option<String> {
    let fg = fg_pgrp.filter(|&p| p > 0)?;
    let fg_u32 = u32::try_from(fg).ok()?;
    if shell_pid == Some(fg_u32) {
        return None;
    }
    let raw_name = if let Ok(mut sys) = sysinfo::System::new() {
        let target = sysinfo::Pid::from_u32(fg_u32);
        sys.refresh_processes_specifics(
            sysinfo::ProcessesToUpdate::Some(&[target]),
            false,
            sysinfo::ProcessRefreshKind::nothing(),
        );
        sys.process(target)
            .map(|p| p.name().to_string_lossy().into_owned())
            .unwrap_or_default()
    } else {
        String::new()
    };
    let clean: String = raw_name
        .trim()
        .chars()
        .filter(|ch| !ch.is_control())
        .take(64)
        .collect();
    if clean.is_empty() {
        Some("running process".to_owned())
    } else {
        Some(clean)
    }
}

#[cfg(not(unix))]
pub(super) fn detect_foreground_process(
    _fg_pgrp: Option<i32>,
    _shell_pid: Option<u32>,
) -> Option<String> {
    None
}

/// Sends `SIGHUP` to both the foreground and shell process groups, waits up to 250ms on a
/// detached OS thread so interactive TUI apps (`vim`, `ssh`, `omp`) can clean up gracefully,
/// and escalates to `SIGKILL` only for process groups still alive.
#[cfg(unix)]
pub(super) fn terminate_unix_process_groups(fg_pgrp: Option<i32>, child_pid: Option<u32>) {
    let mut pgrps = Vec::with_capacity(2);
    if let Some(fg) = fg_pgrp
        && fg > 0
    {
        pgrps.push(fg);
    }
    if let Some(pid) = child_pid.and_then(|p| i32::try_from(p).ok())
        && pid > 0
        && !pgrps.contains(&pid)
    {
        pgrps.push(pid);
    }
    if pgrps.is_empty() {
        return;
    }
    for raw in &pgrps {
        if let Some(pgid) = rustix::process::Pid::from_raw(*raw) {
            let _ = rustix::process::kill_process_group(pgid, rustix::process::Signal::HUP);
        }
    }
    let _ = std::thread::Builder::new()
        .name("redstart-pty-reap".to_owned())
        .spawn(move || {
            for _ in 0..5 {
                let any_alive = pgrps.iter().any(|&raw| {
                    rustix::process::Pid::from_raw(raw)
                        .is_some_and(|pgid| rustix::process::test_kill_process_group(pgid).is_ok())
                });
                if !any_alive {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            for raw in &pgrps {
                if let Some(pgid) = rustix::process::Pid::from_raw(*raw) {
                    let _ =
                        rustix::process::kill_process_group(pgid, rustix::process::Signal::KILL);
                }
            }
        });
}
