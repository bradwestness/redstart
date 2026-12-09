use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use tokio::sync::Notify;

struct DrainGate {
    paused: AtomicBool,
    inflight: AtomicUsize,
    notify: OnceLock<Notify>,
}

impl DrainGate {
    const fn new() -> Self {
        Self {
            paused: AtomicBool::new(false),
            inflight: AtomicUsize::new(0),
            notify: OnceLock::new(),
        }
    }

    fn notify(&self) -> &Notify {
        self.notify.get_or_init(Notify::new)
    }

    fn pause(&self) {
        self.paused.store(true, Ordering::SeqCst);
    }

    fn is_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }

    fn track(&'static self) -> InflightQueueGuard {
        self.inflight.fetch_add(1, Ordering::SeqCst);
        InflightQueueGuard { gate: self }
    }

    /// Dekker-ordered drain acquisition: increments `inflight` with `SeqCst` BEFORE checking
    /// `paused` with `SeqCst`, guaranteeing `wait_for_inflight_requeues()` either observes this
    /// dispatch or this call observes `paused == true` and aborts without popping from SQLite.
    fn try_track_for_drain(&'static self) -> Option<InflightQueueGuard> {
        let guard = self.track();
        if self.is_paused() {
            drop(guard);
            return None;
        }
        Some(guard)
    }

    async fn wait_for_requeues(&self, timeout: Duration) {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let notified = self.notify().notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.inflight.load(Ordering::SeqCst) == 0 {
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
}

static DRAIN_GATE: DrainGate = DrainGate::new();
static PROGRAMMATIC_SHUTDOWN_FLAG: AtomicBool = AtomicBool::new(false);
static PROGRAMMATIC_SHUTDOWN_NOTIFY: OnceLock<Notify> = OnceLock::new();

/// Signals Axum's graceful shutdown future programmatically (used after an in-place
/// `POST /api/server/update` binary swap so the service manager respawns the new binary cleanly).
pub fn trigger_graceful_shutdown() {
    PROGRAMMATIC_SHUTDOWN_FLAG.store(true, Ordering::SeqCst);
    PROGRAMMATIC_SHUTDOWN_NOTIFY
        .get_or_init(Notify::new)
        .notify_waiters();
}

/// Resolves once [`trigger_graceful_shutdown`] has been invoked.
pub async fn wait_for_programmatic_shutdown() {
    let notify = PROGRAMMATIC_SHUTDOWN_NOTIFY.get_or_init(Notify::new);
    loop {
        let notified = notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if PROGRAMMATIC_SHUTDOWN_FLAG.load(Ordering::SeqCst) {
            return;
        }
        notified.await;
    }
}

/// Pauses prompt-queue draining when Axum enters graceful shutdown so queued messages stay safely
/// in SQLite and drain automatically once the server starts back up.
pub fn pause_queue_draining_for_shutdown() {
    DRAIN_GATE.pause();
}

/// Returns `true` once Axum graceful shutdown has begun.
#[must_use]
pub(crate) fn is_queue_draining_paused() -> bool {
    DRAIN_GATE.is_paused()
}

/// RAII guard tracking an in-flight queued-prompt dispatch so graceful shutdown can wait briefly
/// for interrupted prompts to be re-persisted into SQLite before the process exits.
pub(crate) struct InflightQueueGuard {
    gate: &'static DrainGate,
}

impl Drop for InflightQueueGuard {
    fn drop(&mut self) {
        if self.gate.inflight.fetch_sub(1, Ordering::SeqCst) == 1 {
            self.gate.notify().notify_waiters();
        }
    }
}

#[cfg(test)]
#[must_use]
pub(crate) fn track_inflight_dispatch() -> InflightQueueGuard {
    DRAIN_GATE.track()
}

#[must_use]
pub(crate) fn try_track_drain_dispatch() -> Option<InflightQueueGuard> {
    DRAIN_GATE.try_track_for_drain()
}

/// Waits up to `timeout` for any in-flight queued-prompt dispatches to finish requeueing back
/// into SQLite after child agents are stopped during graceful shutdown.
pub async fn wait_for_inflight_requeues(timeout: Duration) {
    DRAIN_GATE.wait_for_requeues(timeout).await;
}

/// Default upper bound for active HTTP connections to finish draining after a shutdown signal
/// arrives before tearing down the HTTP server task. Keeps in-process self-update respawn and
/// process exit bounded even if a long-lived HTTP request (e.g. `POST /mcp` `delegate_prompt`
/// or an open HTTP/2 stream) does not complete promptly.
pub const DEFAULT_HTTP_SHUTDOWN_DRAIN_TIMEOUT: Duration = Duration::from_secs(5);

/// Runs `axum::serve(listener, router)` with graceful shutdown driven by `shutdown`, capping
/// post-signal HTTP connection draining at `drain_timeout`.
///
/// Once `shutdown` resolves, Axum stops accepting new connections (dropping the `TcpListener`)
/// and signals active connections to drain. If any connection remains open past `drain_timeout`,
/// the serve task is aborted and awaited so downstream teardown (stopping ACP children, flushing
/// requeued prompts, and exiting for service-manager respawn) always completes promptly.
pub async fn serve_with_bounded_graceful_shutdown<F>(
    listener: tokio::net::TcpListener,
    router: axum::Router,
    shutdown: F,
    drain_timeout: Duration,
) -> std::io::Result<()>
where
    F: std::future::Future<Output = ()>,
{
    let (signal_tx, signal_rx) = tokio::sync::oneshot::channel::<()>();
    let mut serve_task = tokio::spawn(async move {
        axum::serve(
            listener,
            router.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .with_graceful_shutdown(async move {
            let _ = signal_rx.await;
        })
        .await
    });

    tokio::pin!(shutdown);
    tokio::select! {
        res = &mut serve_task => {
            return match res {
                Ok(io_res) => io_res,
                Err(join_err) => Err(std::io::Error::other(format!(
                    "HTTP server task failed: {join_err}"
                ))),
            };
        }
        () = &mut shutdown => {
            let _ = signal_tx.send(());
        }
    }

    match tokio::time::timeout(drain_timeout, &mut serve_task).await {
        Ok(Ok(io_res)) => io_res,
        Ok(Err(join_err)) => Err(std::io::Error::other(format!(
            "HTTP server task failed during shutdown: {join_err}"
        ))),
        Err(_) => {
            tracing::warn!(
                drain_timeout_secs = drain_timeout.as_secs_f32(),
                "HTTP graceful shutdown drain timed out with active connection(s); forcing server teardown"
            );
            serve_task.abort();
            let _ = serve_task.await;
            Ok(())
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
        assert_eq!(DRAIN_GATE.inflight.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn dekker_drain_gate_rejects_after_pause_and_waits_for_prior_guard() {
        static TEST_GATE: DrainGate = DrainGate::new();
        let guard = TEST_GATE
            .try_track_for_drain()
            .expect("unpaused gate should grant dispatch guard");
        assert_eq!(TEST_GATE.inflight.load(Ordering::SeqCst), 1);

        TEST_GATE.pause();
        assert!(TEST_GATE.try_track_for_drain().is_none());
        assert_eq!(TEST_GATE.inflight.load(Ordering::SeqCst), 1);

        let dropper = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            drop(guard);
        });
        TEST_GATE.wait_for_requeues(Duration::from_secs(1)).await;
        dropper.await.unwrap();
        assert_eq!(TEST_GATE.inflight.load(Ordering::SeqCst), 0);
    }
}
