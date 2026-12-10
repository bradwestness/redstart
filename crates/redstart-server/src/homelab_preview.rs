use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use serde_json::Value;
use tokio::sync::Mutex as AsyncMutex;
use tokio::task::AbortHandle;
use tracing::{info, warn};

use crate::homelab::run_command_timeout;

pub(crate) const PREVIEW_PORT_MIN: u16 = 8445;
pub(crate) const PREVIEW_PORT_MAX: u16 = 8999;
const MAX_CONCURRENT_PREVIEWS: usize = 16;
const TTL_CLEANUP_MAX_RETRIES: u32 = 4;
const TTL_CLEANUP_RETRY_BASE: Duration = Duration::from_secs(5);
const TAILSCALE_SERVE_TIMEOUT: Duration = Duration::from_secs(10);
const TAILSCALE_STATUS_TIMEOUT: Duration = Duration::from_secs(5);
const TAILSCALE_STATUS_MAX_BYTES: usize = 512 * 1024;
const TAILSCALE_SERVE_MAX_BYTES: usize = 32 * 1024;

static PREVIEW_REGISTRY: LazyLock<PreviewRegistry> = LazyLock::new(PreviewRegistry::new);

/// An active ephemeral Tailscale Serve preview managed by `expose_preview`.
#[derive(Debug, Clone, Serialize)]
pub struct ActivePreview {
    pub https_port: u16,
    pub local_port: u16,
    pub url: String,
    pub label: String,
    pub started_at: u64,
    pub expires_at: u64,
    #[serde(skip_serializing)]
    generation: u64,
}

struct TrackedPreview {
    preview: ActivePreview,
    cleanup_abort: AbortHandle,
}

struct PreviewRegistry {
    op_lock: Arc<AsyncMutex<()>>,
    active: Arc<Mutex<HashMap<u16, TrackedPreview>>>,
    gen_seq: AtomicU64,
    retry_base_delay: Duration,
}

struct StartRollbackGuard<F>
where
    F: FnOnce(u16) + Send + 'static,
{
    https_port: u16,
    rollback: Option<F>,
}

impl<F> StartRollbackGuard<F>
where
    F: FnOnce(u16) + Send + 'static,
{
    fn new(https_port: u16, rollback: F) -> Self {
        Self {
            https_port,
            rollback: Some(rollback),
        }
    }

    fn disarm(&mut self) {
        self.rollback = None;
    }
}

impl<F> Drop for StartRollbackGuard<F>
where
    F: FnOnce(u16) + Send + 'static,
{
    fn drop(&mut self) {
        if let Some(rollback) = self.rollback.take() {
            rollback(self.https_port);
        }
    }
}

impl PreviewRegistry {
    fn new() -> Self {
        Self::with_retry_base_delay(TTL_CLEANUP_RETRY_BASE)
    }

    fn with_retry_base_delay(retry_base_delay: Duration) -> Self {
        Self {
            op_lock: Arc::new(AsyncMutex::new(())),
            active: Arc::new(Mutex::new(HashMap::new())),
            gen_seq: AtomicU64::new(1),
            retry_base_delay,
        }
    }

    fn list_active(&self) -> Vec<ActivePreview> {
        let now = unix_now_u64();
        let guard = self
            .active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut items: Vec<ActivePreview> = guard
            .values()
            .filter(|entry| entry.preview.expires_at > now)
            .map(|entry| entry.preview.clone())
            .collect();
        items.sort_by_key(|p| p.https_port);
        items
    }

    fn make_rollback_guard<O, OFut>(
        &self,
        https_port: u16,
        serve_stop: &Arc<O>,
    ) -> StartRollbackGuard<impl FnOnce(u16) + Send + 'static>
    where
        O: Fn(u16) -> OFut + Send + Sync + 'static,
        OFut: Future<Output = Result<(), String>> + Send + 'static,
    {
        let op_lock = Arc::clone(&self.op_lock);
        let active = Arc::clone(&self.active);
        let stop_fn = Arc::clone(serve_stop);
        StartRollbackGuard::new(https_port, move |port| {
            if let Ok(rt) = tokio::runtime::Handle::try_current() {
                rt.spawn(async move {
                    let _guard = op_lock.lock().await;
                    let is_tracked = active
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .contains_key(&port);
                    if !is_tracked {
                        let _ = stop_fn(port).await;
                    }
                });
            }
        })
    }

    fn spawn_ttl_cleanup<O, OFut>(
        &self,
        https_port: u16,
        generation: u64,
        ttl: Duration,
        serve_stop: Arc<O>,
    ) -> AbortHandle
    where
        O: Fn(u16) -> OFut + Send + Sync + 'static,
        OFut: Future<Output = Result<(), String>> + Send + 'static,
    {
        let op_lock = Arc::clone(&self.op_lock);
        let active = Arc::clone(&self.active);
        let retry_base = self.retry_base_delay;
        tokio::spawn(async move {
            tokio::time::sleep(ttl).await;
            for attempt in 0..=TTL_CLEANUP_MAX_RETRIES {
                let op_guard = op_lock.lock().await;
                let matches = {
                    let guard = active
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    guard
                        .get(&https_port)
                        .is_some_and(|cur| cur.preview.generation == generation)
                };
                if !matches {
                    return;
                }
                match serve_stop(https_port).await {
                    Ok(()) => {
                        info!(https_port, "Cleaned up expired Tailscale Serve preview");
                        let mut guard = active
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        if guard
                            .get(&https_port)
                            .is_some_and(|cur| cur.preview.generation == generation)
                        {
                            guard.remove(&https_port);
                        }
                        return;
                    }
                    Err(err) => {
                        let retries_left = TTL_CLEANUP_MAX_RETRIES.saturating_sub(attempt);
                        warn!(
                            https_port,
                            attempt = attempt + 1,
                            retries_left,
                            error = %err,
                            "Failed cleaning up expired Tailscale preview; keeping tracked"
                        );
                        drop(op_guard);
                        if retries_left == 0 {
                            return;
                        }
                        let backoff = retry_base.saturating_mul(1u32 << attempt);
                        tokio::time::sleep(backoff).await;
                    }
                }
            }
        })
        .abort_handle()
    }

    #[allow(clippy::too_many_arguments)]
    async fn start_with<S, SFut, O, OFut>(
        &self,
        local_port: u16,
        requested_https_port: Option<u16>,
        ttl: Duration,
        label: Option<&str>,
        dns_name: &str,
        serve_start: S,
        serve_stop: Arc<O>,
    ) -> Result<ActivePreview, String>
    where
        S: FnOnce(u16, u16) -> SFut,
        SFut: Future<Output = Result<(), String>>,
        O: Fn(u16) -> OFut + Send + Sync + 'static,
        OFut: Future<Output = Result<(), String>> + Send + 'static,
    {
        validate_preview_ports(local_port, requested_https_port)?;
        let _op_guard = self.op_lock.lock().await;

        let (https_port, was_tracked) = {
            let guard = self
                .active
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let tracked = requested_https_port.is_some_and(|p| guard.contains_key(&p));
            if !tracked && guard.len() >= MAX_CONCURRENT_PREVIEWS {
                return Err(format!(
                    "too many active previews (limit {MAX_CONCURRENT_PREVIEWS}); stop an existing preview first"
                ));
            }
            if let Some(p) = requested_https_port {
                (p, tracked)
            } else {
                let free = (PREVIEW_PORT_MIN..=PREVIEW_PORT_MAX)
                    .find(|p| !guard.contains_key(p))
                    .ok_or_else(|| "no free preview HTTPS ports available".to_owned())?;
                (free, false)
            }
        };

        let mut rollback_guard =
            (!was_tracked).then(|| self.make_rollback_guard(https_port, &serve_stop));

        if let Err(err) = serve_start(https_port, local_port).await {
            if let Some(mut g) = rollback_guard.take() {
                g.disarm();
                if let Err(stop_err) = serve_stop(https_port).await {
                    warn!(
                        https_port,
                        error = %stop_err,
                        "Best-effort rollback after failed tailscale serve start"
                    );
                }
            }
            return Err(format!("tailscale serve failed: {err}"));
        }
        if let Some(mut g) = rollback_guard.take() {
            g.disarm();
        }

        let now = unix_now_u64();
        let ttl_secs = ttl.as_secs().max(1);
        let generation = self.gen_seq.fetch_add(1, Ordering::Relaxed);
        let preview = ActivePreview {
            https_port,
            local_port,
            url: format!("https://{dns_name}:{https_port}/"),
            label: label
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map_or_else(|| format!("Preview :{local_port}"), ToOwned::to_owned),
            started_at: now,
            expires_at: now.saturating_add(ttl_secs),
            generation,
        };
        let cleanup_abort = self.spawn_ttl_cleanup(https_port, generation, ttl, serve_stop);

        {
            let mut guard = self
                .active
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(prev) = guard.insert(
                https_port,
                TrackedPreview {
                    preview: preview.clone(),
                    cleanup_abort,
                },
            ) {
                prev.cleanup_abort.abort();
            }
        }

        info!(
            https_port,
            local_port,
            ttl_secs,
            url = %preview.url,
            "Started ephemeral Tailscale Serve preview"
        );
        Ok(preview)
    }

    async fn stop_with<O, OFut>(&self, https_port: u16, serve_stop: O) -> Result<bool, String>
    where
        O: FnOnce(u16) -> OFut,
        OFut: Future<Output = Result<(), String>>,
    {
        if !(PREVIEW_PORT_MIN..=PREVIEW_PORT_MAX).contains(&https_port) {
            return Err(format!(
                "refusing to stop non-preview port {https_port} (allowed range {PREVIEW_PORT_MIN}..={PREVIEW_PORT_MAX})"
            ));
        }
        let _op_guard = self.op_lock.lock().await;
        serve_stop(https_port)
            .await
            .map_err(|err| format!("tailscale serve off failed: {err}"))?;
        let removed = {
            let mut guard = self
                .active
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.remove(&https_port).map(|entry| {
                entry.cleanup_abort.abort();
            })
        };
        info!(https_port, "Stopped Tailscale Serve preview");
        Ok(removed.is_some())
    }

    async fn cleanup_all_with<O, OFut>(&self, serve_stop: O)
    where
        O: Fn(u16) -> OFut,
        OFut: Future<Output = Result<(), String>>,
    {
        let _op_guard = self.op_lock.lock().await;
        let ports: Vec<u16> = {
            let mut guard = self
                .active
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let drained: Vec<(u16, TrackedPreview)> = guard.drain().collect();
            for (_, entry) in &drained {
                entry.cleanup_abort.abort();
            }
            drained.into_iter().map(|(port, _)| port).collect()
        };
        let stops = ports.into_iter().map(|port| {
            let fut = serve_stop(port);
            async move {
                if let Err(err) = fut.await {
                    warn!(https_port = port, error = %err, "Failed stopping Tailscale preview on shutdown");
                } else {
                    info!(
                        https_port = port,
                        "Stopped Tailscale Serve preview on shutdown"
                    );
                }
            }
        });
        futures_util::future::join_all(stops).await;
    }
}

fn unix_now_u64() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Validates local and preview HTTPS ports for `expose_preview`.
pub fn validate_preview_ports(local_port: u16, https_port: Option<u16>) -> Result<(), String> {
    if local_port < 1024 {
        return Err("local_port must be an unprivileged port (1024..=65535)".to_owned());
    }
    if let Some(hp) = https_port
        && !(PREVIEW_PORT_MIN..=PREVIEW_PORT_MAX).contains(&hp)
    {
        return Err(format!(
            "https_port must be in {PREVIEW_PORT_MIN}..={PREVIEW_PORT_MAX} (reserving 443 and 8444)"
        ));
    }
    Ok(())
}

/// Lists all currently tracked ephemeral Tailscale Serve previews without mutating cleanup state.
#[must_use]
pub fn list_active_previews() -> Vec<ActivePreview> {
    PREVIEW_REGISTRY.list_active()
}

/// Exposes a local loopback port (`127.0.0.1:<local_port>`) over private Tailscale Serve HTTPS
/// with automatic TTL cleanup.
pub async fn start_tailscale_preview(
    local_port: u16,
    requested_https_port: Option<u16>,
    ttl_minutes: u64,
    label: Option<&str>,
) -> Result<ActivePreview, String> {
    validate_preview_ports(local_port, requested_https_port)?;
    let ttl_mins = ttl_minutes.clamp(1, 240);
    let dns_name = detect_tailscale_dns_name().await?;
    let stop_fn = Arc::new(run_tailscale_serve_off);
    PREVIEW_REGISTRY
        .start_with(
            local_port,
            requested_https_port,
            Duration::from_secs(ttl_mins.saturating_mul(60)),
            label,
            &dns_name,
            run_tailscale_serve_bg,
            stop_fn,
        )
        .await
}

/// Stops an active ephemeral Tailscale Serve preview on `https_port`.
pub async fn stop_tailscale_preview(https_port: u16) -> Result<bool, String> {
    PREVIEW_REGISTRY
        .stop_with(https_port, run_tailscale_serve_off)
        .await
}

/// Stops all tracked ephemeral Tailscale Serve previews during graceful server shutdown.
pub async fn cleanup_all_tailscale_previews() {
    PREVIEW_REGISTRY
        .cleanup_all_with(run_tailscale_serve_off)
        .await;
}

async fn run_tailscale_timeout(
    args: &[&str],
    timeout: Duration,
    max_bytes: usize,
) -> Result<String, String> {
    let mut cmd = crate::pairing::tailscale_async_command();
    cmd.args(args);
    run_command_timeout(cmd, "tailscale", timeout, max_bytes).await
}

async fn run_tailscale_serve_bg(https_port: u16, local_port: u16) -> Result<(), String> {
    let https_arg = format!("--https={https_port}");
    let target_url = format!("http://127.0.0.1:{local_port}");
    run_tailscale_timeout(
        &["serve", "--bg", &https_arg, &target_url],
        TAILSCALE_SERVE_TIMEOUT,
        TAILSCALE_SERVE_MAX_BYTES,
    )
    .await
    .map(|_| ())
}

async fn run_tailscale_serve_off(https_port: u16) -> Result<(), String> {
    let flag = format!("--https={https_port}");
    run_tailscale_timeout(
        &["serve", &flag, "off"],
        TAILSCALE_SERVE_TIMEOUT,
        TAILSCALE_SERVE_MAX_BYTES,
    )
    .await
    .map(|_| ())
}

async fn detect_tailscale_dns_name() -> Result<String, String> {
    let stdout = run_tailscale_timeout(
        &["status", "--self", "--json"],
        TAILSCALE_STATUS_TIMEOUT,
        TAILSCALE_STATUS_MAX_BYTES,
    )
    .await
    .map_err(|err| format!("failed querying tailscale status: {err}"))?;
    let val: Value =
        serde_json::from_str(&stdout).map_err(|err| format!("invalid tailscale json: {err}"))?;
    val.get("Self")
        .and_then(|s| s.get("DNSName"))
        .and_then(Value::as_str)
        .map(|s| s.trim().trim_end_matches('.').to_owned())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "tailscale status missing Self.DNSName (is MagicDNS enabled?)".to_owned())
}

#[cfg(test)]
#[path = "homelab_preview_tests.rs"]
mod tests;
