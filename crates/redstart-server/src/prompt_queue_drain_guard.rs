use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::sync::Notify;

const HOST_SHUTDOWN_HOLD_WINDOW_USEC: u64 = 60 * 1_000_000;
const SYSTEMD_SHUTDOWN_FILE: &str = "/run/systemd/shutdown/scheduled";

static SHUTDOWN_DRAIN_PAUSED: AtomicBool = AtomicBool::new(false);
static INFLIGHT_DISPATCHES: AtomicUsize = AtomicUsize::new(0);
static INFLIGHT_NOTIFY: OnceLock<Notify> = OnceLock::new();

fn notify() -> &'static Notify {
    INFLIGHT_NOTIFY.get_or_init(Notify::new)
}

/// Pauses prompt-queue draining during graceful server shutdown/restart so queued messages remain
/// intact in SQLite and are delivered automatically after the new server process starts.
pub fn pause_queue_draining_for_shutdown() {
    SHUTDOWN_DRAIN_PAUSED.store(true, Ordering::SeqCst);
}

/// Returns `true` when `redstart-server` is shutting down/restarting OR the Linux host has a
/// `systemd` shutdown/reboot scheduled within the next 60 seconds.
#[must_use]
pub(crate) fn is_queue_draining_paused() -> bool {
    if SHUTDOWN_DRAIN_PAUSED.load(Ordering::SeqCst) {
        return true;
    }
    is_host_shutdown_imminent()
}

fn now_unix_usec() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_micros()).unwrap_or(u64::MAX))
}

fn is_host_shutdown_imminent() -> bool {
    #[cfg(target_os = "linux")]
    {
        let Ok(contents) = std::fs::read_to_string(SYSTEMD_SHUTDOWN_FILE) else {
            return false;
        };
        parse_systemd_shutdown_imminent(&contents, now_unix_usec())
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// Parses `/run/systemd/shutdown/scheduled` (`USEC=<unix_micros>`) and returns `true` when a
/// scheduled host reboot/poweroff is due within `HOST_SHUTDOWN_HOLD_WINDOW_USEC` (60s).
#[must_use]
pub(crate) fn parse_systemd_shutdown_imminent(contents: &str, now_usec: u64) -> bool {
    let Some(usec) = contents.lines().find_map(|line| {
        line.trim()
            .strip_prefix("USEC=")
            .and_then(|v| v.trim().parse::<u64>().ok())
    }) else {
        return false;
    };
    usec.saturating_sub(now_usec) <= HOST_SHUTDOWN_HOLD_WINDOW_USEC
}

/// RAII guard tracking an in-flight queued-prompt dispatch so graceful shutdown can wait briefly
/// for interrupted prompts to be re-persisted into SQLite before the process exits.
pub(crate) struct InflightQueueGuard;

impl Drop for InflightQueueGuard {
    fn drop(&mut self) {
        if INFLIGHT_DISPATCHES.fetch_sub(1, Ordering::AcqRel) == 1 {
            notify().notify_waiters();
        }
    }
}

#[must_use]
pub(crate) fn track_inflight_dispatch() -> InflightQueueGuard {
    INFLIGHT_DISPATCHES.fetch_add(1, Ordering::AcqRel);
    InflightQueueGuard
}

/// Waits up to `timeout` for any in-flight queued-prompt dispatches to finish requeueing back
/// into SQLite after child agents are stopped during graceful shutdown.
pub async fn wait_for_inflight_requeues(timeout: Duration) {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let notified = notify().notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if INFLIGHT_DISPATCHES.load(Ordering::Acquire) == 0 {
            return;
        }
        let rem = deadline.saturating_duration_since(tokio::time::Instant::now());
        if rem.is_zero() {
            return;
        }
        tokio::select! {
            () = &mut notified => {}
            () = tokio::time::sleep(rem) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_imminent_systemd_shutdown_within_hold_window() {
        let now = 1_700_000_000_000_000u64;
        let soon = format!("USEC={}\nWARN_WALL=1\nMODE=reboot\n", now + 30_000_000);
        let far = format!("USEC={}\nMODE=reboot\n", now + 300_000_000);
        assert!(parse_systemd_shutdown_imminent(&soon, now));
        assert!(!parse_systemd_shutdown_imminent(&far, now));
        assert!(!parse_systemd_shutdown_imminent("MODE=reboot\n", now));
    }

    #[tokio::test]
    async fn wait_for_inflight_requeues_unblocks_when_guard_drops() {
        let guard = track_inflight_dispatch();
        let dropper = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            drop(guard);
        });
        wait_for_inflight_requeues(Duration::from_secs(1)).await;
        dropper.await.unwrap();
        assert_eq!(INFLIGHT_DISPATCHES.load(Ordering::Acquire), 0);
    }
}
