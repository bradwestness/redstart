use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sysinfo::{CpuRefreshKind, MemoryRefreshKind, RefreshKind, System};

use crate::host_metrics_rollup::{MetricWindow, MultiWindowRollups};
use crate::workspace::{GpuStats, HostStatsResponse, read_gpu_stats};

/// Sampling cadence for the live host telemetry ring buffer.
pub const HOST_SAMPLE_INTERVAL_SECS: u64 = 3;
/// Maximum number of retained samples (~3 minutes at 3-second intervals).
pub const HOST_HISTORY_CAPACITY: usize = 60;

const ACTIVE_VIEWER_LEASE_SECS: u64 = 60;
const IDLE_GPU_POLL_EVERY_TICKS: u32 = 5;
const MIN_PUSH_GAP_SECS: u64 = 2;

/// Single point-in-time GPU telemetry sample.
#[derive(Debug, Clone, PartialEq)]
pub struct GpuMetricSample {
    pub name: String,
    pub util_pct: Option<f64>,
    pub vram_pct: Option<f64>,
    pub vram_used_mb: Option<u64>,
    pub vram_total_mb: Option<u64>,
    pub temp_c: Option<f64>,
}

/// Single point-in-time workstation telemetry sample stored in the rolling ring buffer.
#[derive(Debug, Clone, PartialEq)]
pub struct HostMetricSample {
    pub timestamp_secs: u64,
    pub cpu_pct: Option<f64>,
    pub load_1m: Option<f64>,
    pub cpu_cores: usize,
    pub mem_pct: Option<f64>,
    pub mem_used_mb: Option<u64>,
    pub mem_total_mb: Option<u64>,
    pub gpus: Vec<GpuMetricSample>,
}

struct MetricsStore {
    raw: VecDeque<HostMetricSample>,
    rollups: MultiWindowRollups,
}

impl MetricsStore {
    fn new() -> Self {
        Self {
            raw: VecDeque::with_capacity(HOST_HISTORY_CAPACITY),
            rollups: MultiWindowRollups::new(),
        }
    }

    fn push(&mut self, sample: HostMetricSample) {
        self.rollups.ingest(&sample);
        if self.raw.len() >= HOST_HISTORY_CAPACITY {
            self.raw.pop_front();
        }
        self.raw.push_back(sample);
    }

    /// Records a live sample, coalescing rapid updates within `MIN_PUSH_GAP_SECS` without
    /// double-weighting rollups and trimming future-dated tail samples on backward clock steps.
    fn record_sample(&mut self, sample: HostMetricSample) {
        if let Some(last) = self.raw.back()
            && sample.timestamp_secs.saturating_add(MIN_PUSH_GAP_SECS) <= last.timestamp_secs
        {
            while self
                .raw
                .back()
                .is_some_and(|s| s.timestamp_secs > sample.timestamp_secs)
            {
                self.raw.pop_back();
            }
        }

        if let Some(last) = self.raw.back_mut()
            && sample.timestamp_secs < last.timestamp_secs.saturating_add(MIN_PUSH_GAP_SECS)
        {
            let prev = last.clone();
            if sample.cpu_pct.is_some() {
                last.cpu_pct = sample.cpu_pct;
            }
            if sample.load_1m.is_some() {
                last.load_1m = sample.load_1m;
            }
            if sample.cpu_cores > 0 {
                last.cpu_cores = sample.cpu_cores;
            }
            if sample.mem_pct.is_some() {
                last.mem_pct = sample.mem_pct;
                last.mem_used_mb = sample.mem_used_mb;
                last.mem_total_mb = sample.mem_total_mb;
            }
            if !sample.gpus.is_empty() {
                last.gpus = sample.gpus;
            }
            let updated = last.clone();
            self.rollups.backfill_missing(&prev, &updated);
            return;
        }

        self.push(sample);
    }
}

struct HostMetricsInner {
    store: Mutex<MetricsStore>,
    last_viewer_secs: AtomicU64,
    has_gpu_hint: AtomicBool,
    gpu_probed: AtomicBool,
}

/// Shared rolling time-series store for live host CPU, memory, and GPU metrics.
#[derive(Clone)]
pub struct HostMetricsHistory {
    inner: Arc<HostMetricsInner>,
}

impl Default for HostMetricsHistory {
    fn default() -> Self {
        Self::new()
    }
}

impl HostMetricsHistory {
    /// Creates an empty history buffer without spawning a background sampler (ideal for tests).
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: Arc::new(HostMetricsInner {
                store: Mutex::new(MetricsStore::new()),
                last_viewer_secs: AtomicU64::new(0),
                has_gpu_hint: AtomicBool::new(false),
                gpu_probed: AtomicBool::new(false),
            }),
        }
    }

    /// Creates a history buffer and spawns a lightweight background Tokio sampler.
    ///
    /// The background task holds a [`Weak`] reference so it exits automatically when the server
    /// router state is dropped.
    #[must_use]
    pub fn spawn() -> Self {
        let history = Self::new();
        let weak = Arc::downgrade(&history.inner);
        tokio::spawn(async move {
            run_sampler_loop(weak).await;
        });
        history
    }

    /// Records that a client is actively viewing host telemetry, enabling high-frequency GPU polls.
    pub fn mark_viewed(&self) {
        self.inner
            .last_viewer_secs
            .store(now_unix_secs(), Ordering::Relaxed);
    }

    /// Pushes a sample into the bounded ring buffer and updates all coarser rollup tiers.
    pub fn push_sample(&self, sample: HostMetricSample) {
        if let Ok(mut guard) = self.inner.store.lock() {
            if !sample.gpus.is_empty() {
                self.inner.has_gpu_hint.store(true, Ordering::Relaxed);
            }
            guard.push(sample);
        }
    }

    /// Synchronizes an on-demand [`HostStatsResponse`] into the ring buffer so charts have an
    /// immediate initial sample before the first background tick completes, while letting the
    /// background sampler remain the authoritative 3-second cadence driver once running.
    pub fn record_from_stats(&self, stats: &HostStatsResponse) {
        self.mark_viewed();
        let now = now_unix_secs();
        let gpus = gpus_from_stats(stats);
        if !gpus.is_empty() {
            self.inner.has_gpu_hint.store(true, Ordering::Relaxed);
        }
        let mem_pct = compute_ratio_pct(stats.mem_used_mb, stats.mem_total_mb);
        let load_1m = stats.load_avg.map(|l| l[0]);

        if let Ok(mut guard) = self.inner.store.lock() {
            let stale_gap = HOST_SAMPLE_INTERVAL_SECS.saturating_mul(2);
            if let Some(last) = guard.raw.back_mut()
                && now < last.timestamp_secs.saturating_add(stale_gap)
            {
                let prev = last.clone();
                if last.cpu_pct.is_none() && stats.cpu_usage_pct.is_some() {
                    last.cpu_pct = stats.cpu_usage_pct;
                }
                if last.load_1m.is_none() && load_1m.is_some() {
                    last.load_1m = load_1m;
                }
                if last.mem_pct.is_none() && mem_pct.is_some() {
                    last.mem_pct = mem_pct;
                    last.mem_used_mb = stats.mem_used_mb;
                    last.mem_total_mb = stats.mem_total_mb;
                }
                if last.gpus.is_empty() && !gpus.is_empty() {
                    last.gpus = gpus;
                }
                let updated = last.clone();
                guard.rollups.backfill_missing(&prev, &updated);
                return;
            }
            let prev_cpu = guard.raw.back().and_then(|s| s.cpu_pct);
            let cpu_pct = stats.cpu_usage_pct.or(prev_cpu);
            guard.record_sample(HostMetricSample {
                timestamp_secs: now,
                cpu_pct,
                load_1m,
                cpu_cores: stats.cpu_cores.max(1),
                mem_pct,
                mem_used_mb: stats.mem_used_mb,
                mem_total_mb: stats.mem_total_mb,
                gpus,
            });
        }
    }

    /// Returns the most recently sampled global CPU utilization percentage (`0.0..=100.0`).
    #[must_use]
    pub fn latest_cpu_pct(&self) -> Option<f64> {
        self.inner
            .store
            .lock()
            .ok()
            .and_then(|g| g.raw.back().and_then(|s| s.cpu_pct))
    }

    /// Returns a cloned snapshot of retained samples for the default 3-minute window.
    #[must_use]
    pub fn snapshot(&self) -> Vec<HostMetricSample> {
        self.snapshot_for_window(MetricWindow::M3)
    }

    /// Returns a cloned snapshot of retained samples ordered oldest-to-newest for `window`.
    #[must_use]
    pub fn snapshot_for_window(&self, window: MetricWindow) -> Vec<HostMetricSample> {
        self.inner.store.lock().map_or_default(|g| {
            g.rollups
                .snapshot(window)
                .unwrap_or_else(|| g.raw.iter().cloned().collect())
        })
    }
}

/// Samples a short on-demand global CPU utilization delta (`0.0..=100.0`) when no cached history
/// sample is available yet (for example immediately after startup or in isolated tests).
pub async fn sample_live_cpu_pct() -> Option<f64> {
    let sys = tokio::task::spawn_blocking(|| {
        System::new_with_specifics(
            RefreshKind::nothing().with_cpu(CpuRefreshKind::nothing().with_usage()),
        )
        .ok()
    })
    .await
    .ok()??;
    tokio::time::sleep(Duration::from_millis(200)).await;
    tokio::task::spawn_blocking(move || {
        let mut sys = sys;
        sys.refresh_cpu_usage();
        let raw = f64::from(sys.global_cpu_usage());
        raw.is_finite().then(|| raw.clamp(0.0, 100.0))
    })
    .await
    .ok()
    .flatten()
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[allow(clippy::cast_precision_loss)]
fn compute_ratio_pct(used: Option<u64>, total: Option<u64>) -> Option<f64> {
    let (Some(u), Some(t)) = (used, total) else {
        return None;
    };
    if t == 0 {
        return None;
    }
    Some(((u as f64 / t as f64) * 100.0).clamp(0.0, 100.0))
}

fn gpus_from_stats(stats: &HostStatsResponse) -> Vec<GpuMetricSample> {
    let source: Vec<&GpuStats> = if stats.gpus.is_empty() {
        stats.gpu.iter().collect()
    } else {
        stats.gpus.iter().collect()
    };
    source.into_iter().map(gpu_sample_from_stats).collect()
}

fn gpu_sample_from_stats(g: &GpuStats) -> GpuMetricSample {
    GpuMetricSample {
        name: g.name.clone(),
        util_pct: g.util_pct.map(|v| f64::from(v).clamp(0.0, 100.0)),
        vram_pct: compute_ratio_pct(g.mem_used_mb, g.mem_total_mb),
        vram_used_mb: g.mem_used_mb,
        vram_total_mb: g.mem_total_mb,
        temp_c: g.temp_c.map(f64::from),
    }
}

struct SysSamplerState {
    sys: Option<System>,
    cpu_cores: usize,
}

impl SysSamplerState {
    fn new() -> Self {
        let sys = System::new_with_specifics(
            RefreshKind::nothing()
                .with_cpu(CpuRefreshKind::nothing().with_usage())
                .with_memory(MemoryRefreshKind::everything()),
        )
        .ok();
        let cpu_cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
        Self { sys, cpu_cores }
    }

    fn read_sample(&mut self) -> (Option<f64>, Option<f64>, usize, Option<u64>, Option<u64>) {
        let (cpu_pct, mem_used_mb, mem_total_mb) = if let Some(sys) = self.sys.as_mut() {
            sys.refresh_cpu_usage();
            sys.refresh_memory();
            let raw_cpu = f64::from(sys.global_cpu_usage());
            let cpu_pct = raw_cpu.is_finite().then(|| raw_cpu.clamp(0.0, 100.0));
            let total_mem = sys.total_memory();
            let used_mem = sys.used_memory();
            let mem_total_mb = (total_mem > 0).then_some(total_mem / (1024 * 1024));
            let mem_used_mb = (total_mem > 0).then_some(used_mem / (1024 * 1024));
            (cpu_pct, mem_used_mb, mem_total_mb)
        } else {
            (None, None, None)
        };
        let load_1m = System::load_average().ok().and_then(|la| {
            (la.one > 0.0 || la.five > 0.0 || la.fifteen > 0.0 || cfg!(unix)).then_some(la.one)
        });
        (cpu_pct, load_1m, self.cpu_cores, mem_used_mb, mem_total_mb)
    }
}

async fn run_sampler_loop(weak: Weak<HostMetricsInner>) {
    let sampler = Arc::new(Mutex::new(SysSamplerState::new()));
    // Brief warmup delay so sysinfo has a real CPU delta on its very first reading.
    tokio::time::sleep(Duration::from_millis(250)).await;

    let mut ticker = tokio::time::interval(Duration::from_secs(HOST_SAMPLE_INTERVAL_SECS));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut tick_count: u32 = 0;
    let mut last_gpus: Vec<GpuMetricSample> = Vec::new();

    loop {
        ticker.tick().await;
        let Some(inner) = weak.upgrade() else {
            break;
        };

        let sampler_ref = Arc::clone(&sampler);
        let Ok((cpu_pct, load_1m, cpu_cores, mem_used_mb, mem_total_mb)) =
            tokio::task::spawn_blocking(move || {
                sampler_ref
                    .lock()
                    .map_or((None, None, 1, None, None), |mut s| s.read_sample())
            })
            .await
        else {
            continue;
        };

        let probe_now = now_unix_secs();
        let viewer_active = probe_now
            .saturating_sub(inner.last_viewer_secs.load(Ordering::Relaxed))
            <= ACTIVE_VIEWER_LEASE_SECS;
        let first_probe = !inner.gpu_probed.swap(true, Ordering::Relaxed);
        let should_poll_gpu = first_probe
            || viewer_active
            || (inner.has_gpu_hint.load(Ordering::Relaxed)
                && tick_count.is_multiple_of(IDLE_GPU_POLL_EVERY_TICKS));

        if should_poll_gpu {
            let polled = read_gpu_stats().await;
            if !polled.is_empty() {
                inner.has_gpu_hint.store(true, Ordering::Relaxed);
            }
            last_gpus = polled.iter().map(gpu_sample_from_stats).collect();
        }

        let sample_now = now_unix_secs();
        let mem_pct = compute_ratio_pct(mem_used_mb, mem_total_mb);
        let sample = HostMetricSample {
            timestamp_secs: sample_now,
            cpu_pct,
            load_1m,
            cpu_cores,
            mem_pct,
            mem_used_mb,
            mem_total_mb,
            gpus: last_gpus.clone(),
        };

        if let Ok(mut guard) = inner.store.lock() {
            guard.record_sample(sample);
        }
        tick_count = tick_count.wrapping_add(1);
    }
}

#[cfg(test)]
#[path = "host_metrics_tests.rs"]
mod tests;
