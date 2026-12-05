use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sysinfo::{CpuRefreshKind, MemoryRefreshKind, RefreshKind, System};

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

struct HostMetricsInner {
    samples: Mutex<VecDeque<HostMetricSample>>,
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
                samples: Mutex::new(VecDeque::with_capacity(HOST_HISTORY_CAPACITY)),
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

    /// Pushes a sample into the bounded ring buffer.
    pub fn push_sample(&self, sample: HostMetricSample) {
        if let Ok(mut guard) = self.inner.samples.lock() {
            if !sample.gpus.is_empty() {
                self.inner.has_gpu_hint.store(true, Ordering::Relaxed);
            }
            if guard.len() >= HOST_HISTORY_CAPACITY {
                guard.pop_front();
            }
            guard.push_back(sample);
        }
    }

    /// Synchronizes an on-demand [`HostStatsResponse`] into the ring buffer so charts always match
    /// the latest headline numbers even before the first background tick completes.
    pub fn record_from_stats(&self, stats: &HostStatsResponse) {
        self.mark_viewed();
        let now = now_unix_secs();
        let gpus = gpus_from_stats(stats);
        if !gpus.is_empty() {
            self.inner.has_gpu_hint.store(true, Ordering::Relaxed);
        }
        let mem_pct = compute_ratio_pct(stats.mem_used_mb, stats.mem_total_mb);
        let load_1m = stats.load_avg.map(|l| l[0]);

        if let Ok(mut guard) = self.inner.samples.lock() {
            let prev_cpu = guard.back().and_then(|s| s.cpu_pct);
            let cpu_pct = stats.cpu_usage_pct.or(prev_cpu);
            if let Some(last) = guard.back_mut()
                && now.saturating_sub(last.timestamp_secs) < MIN_PUSH_GAP_SECS
            {
                if cpu_pct.is_some() {
                    last.cpu_pct = cpu_pct;
                }
                if load_1m.is_some() {
                    last.load_1m = load_1m;
                }
                if mem_pct.is_some() {
                    last.mem_pct = mem_pct;
                    last.mem_used_mb = stats.mem_used_mb;
                    last.mem_total_mb = stats.mem_total_mb;
                }
                if !gpus.is_empty() {
                    last.gpus = gpus;
                }
                return;
            }
            if guard.len() >= HOST_HISTORY_CAPACITY {
                guard.pop_front();
            }
            guard.push_back(HostMetricSample {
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
            .samples
            .lock()
            .ok()
            .and_then(|g| g.back().and_then(|s| s.cpu_pct))
    }

    /// Returns a cloned snapshot of all retained samples ordered oldest-to-newest.
    #[must_use]
    pub fn snapshot(&self) -> Vec<HostMetricSample> {
        self.inner
            .samples
            .lock()
            .map_or_default(|g| g.iter().cloned().collect())
    }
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
    sys: System,
    cpu_cores: usize,
}

impl SysSamplerState {
    fn new() -> Self {
        let sys = System::new_with_specifics(
            RefreshKind::nothing()
                .with_cpu(CpuRefreshKind::nothing().with_cpu_usage())
                .with_memory(MemoryRefreshKind::everything()),
        );
        let cpu_cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
        Self { sys, cpu_cores }
    }

    fn read_sample(&mut self) -> (Option<f64>, Option<f64>, usize, Option<u64>, Option<u64>) {
        self.sys.refresh_cpu_usage();
        self.sys.refresh_memory();
        let raw_cpu = f64::from(self.sys.global_cpu_usage());
        let cpu_pct = raw_cpu.is_finite().then(|| raw_cpu.clamp(0.0, 100.0));
        let la = System::load_average();
        let load_1m = if la.one > 0.0 || la.five > 0.0 || la.fifteen > 0.0 || cfg!(unix) {
            Some(la.one)
        } else {
            None
        };
        let total_mem = self.sys.total_memory();
        let used_mem = self.sys.used_memory();
        let mem_total_mb = (total_mem > 0).then_some(total_mem / (1024 * 1024));
        let mem_used_mb = (total_mem > 0).then_some(used_mem / (1024 * 1024));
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

        let now = now_unix_secs();
        let viewer_active = now.saturating_sub(inner.last_viewer_secs.load(Ordering::Relaxed))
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

        let mem_pct = compute_ratio_pct(mem_used_mb, mem_total_mb);
        let sample = HostMetricSample {
            timestamp_secs: now,
            cpu_pct,
            load_1m,
            cpu_cores,
            mem_pct,
            mem_used_mb,
            mem_total_mb,
            gpus: last_gpus.clone(),
        };

        if let Ok(mut guard) = inner.samples.lock() {
            if let Some(last) = guard.back_mut()
                && now.saturating_sub(last.timestamp_secs) < MIN_PUSH_GAP_SECS
            {
                // Keep freshly merged sample up to date with accurate CPU delta.
                if sample.cpu_pct.is_some() {
                    last.cpu_pct = sample.cpu_pct;
                }
            } else {
                if guard.len() >= HOST_HISTORY_CAPACITY {
                    guard.pop_front();
                }
                guard.push_back(sample);
            }
        }
        tick_count = tick_count.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_at(ts: u64, cpu: f64, mem: f64) -> HostMetricSample {
        HostMetricSample {
            timestamp_secs: ts,
            cpu_pct: Some(cpu),
            load_1m: Some(1.2),
            cpu_cores: 8,
            mem_pct: Some(mem),
            mem_used_mb: Some(8192),
            mem_total_mb: Some(16384),
            gpus: Vec::new(),
        }
    }

    #[test]
    fn ring_buffer_caps_at_capacity_and_preserves_order() {
        let hist = HostMetricsHistory::new();
        for i in 0..80u64 {
            #[allow(clippy::cast_precision_loss)]
            hist.push_sample(sample_at(1000 + i * 3, (i % 100) as f64, 50.0));
        }
        let snap = hist.snapshot();
        assert_eq!(snap.len(), HOST_HISTORY_CAPACITY);
        assert_eq!(snap.first().map(|s| s.timestamp_secs), Some(1000 + 20 * 3));
        assert_eq!(snap.last().map(|s| s.timestamp_secs), Some(1000 + 79 * 3));
    }

    #[test]
    fn record_from_stats_populates_initial_sample_and_latest_cpu() {
        let hist = HostMetricsHistory::new();
        let stats = HostStatsResponse {
            hostname: "lab".to_owned(),
            os: "linux".to_owned(),
            arch: "x86_64".to_owned(),
            uptime_secs: Some(3600),
            load_avg: Some([1.5, 1.2, 0.9]),
            cpu_cores: 16,
            cpu_usage_pct: Some(37.5),
            mem_used_mb: Some(16_384),
            mem_total_mb: Some(65_536),
            disk_used_gb: Some(120.0),
            disk_total_gb: Some(1000.0),
            gpu: None,
            gpus: vec![GpuStats {
                name: "RTX 4090".to_owned(),
                temp_c: Some(54),
                util_pct: Some(42),
                mem_used_mb: Some(12_288),
                mem_total_mb: Some(24_576),
            }],
            running_agents: vec![],
            sample_interval_secs: None,
            sample_count: None,
            charts: vec![],
        };
        hist.record_from_stats(&stats);
        assert_eq!(hist.latest_cpu_pct(), Some(37.5));
        let snap = hist.snapshot();
        assert_eq!(snap.len(), 1);
        assert_eq!(snap[0].mem_pct, Some(25.0));
        assert_eq!(snap[0].gpus.len(), 1);
        assert_eq!(snap[0].gpus[0].vram_pct, Some(50.0));
        assert_eq!(snap[0].gpus[0].util_pct, Some(42.0));
    }
}
