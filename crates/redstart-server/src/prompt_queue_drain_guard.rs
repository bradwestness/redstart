use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use tokio::sync::Notify;

static SHUTDOWN_DRAIN_PAUSED: AtomicBool = AtomicBool::new(false);
static INFLIGHT_DISPATCHES: AtomicUsize = AtomicUsize::new(0);
static INFLIGHT_NOTIFY: OnceLock<Notify> = OnceLock::new();

fn notify() -> &'static Notify {
    INFLIGHT_NOTIFY.get_or_init(Notify::new)
}

/// Pauses prompt-queue draining when Axum enters graceful shutdown so queued messages stay safely
/// in SQLite and drain automatically once the server starts back up.
pub fn pause_queue_draining_for_shutdown() {
    SHUTDOWN_DRAIN_PAUSED.store(true, Ordering::SeqCst);
}

/// Returns `true` once Axum graceful shutdown has begun.
#[must_use]
pub(crate) fn is_queue_draining_paused() -> bool {
    SHUTDOWN_DRAIN_PAUSED.load(Ordering::SeqCst)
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
