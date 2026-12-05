use std::collections::VecDeque;

use crate::host_metrics::{GpuMetricSample, HOST_SAMPLE_INTERVAL_SECS, HostMetricSample};

/// Selectable rolling time windows for server-rendered host telemetry charts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MetricWindow {
    #[default]
    M3,
    M15,
    H1,
    H24,
}

impl MetricWindow {
    /// All supported windows in display order.
    pub const ALL: [Self; 4] = [Self::M3, Self::M15, Self::H1, Self::H24];

    /// Parses a query parameter (`3m`, `15m`, `1h`, `24h`), defaulting to `3m`.
    #[must_use]
    pub fn parse(raw: Option<&str>) -> Self {
        match raw.map_or("", str::trim).to_ascii_lowercase().as_str() {
            "15m" => Self::M15,
            "1h" => Self::H1,
            "24h" => Self::H24,
            _ => Self::M3,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::M3 => "3m",
            Self::M15 => "15m",
            Self::H1 => "1h",
            Self::H24 => "24h",
        }
    }

    /// Bucket duration in seconds for each point plotted in this window.
    #[must_use]
    pub const fn bucket_secs(self) -> u64 {
        match self {
            Self::M3 => HOST_SAMPLE_INTERVAL_SECS,
            Self::M15 => 15,
            Self::H1 => 60,
            Self::H24 => 900,
        }
    }

    /// Recommended client refresh cadence in seconds while viewing this window.
    #[must_use]
    pub const fn poll_interval_secs(self) -> u64 {
        match self {
            Self::M3 => HOST_SAMPLE_INTERVAL_SECS,
            Self::M15 => 10,
            Self::H1 => 15,
            Self::H24 => 30,
        }
    }

    #[must_use]
    pub const fn capacity(self) -> usize {
        match self {
            Self::M3 | Self::M15 | Self::H1 => 60,
            Self::H24 => 96,
        }
    }
}

#[derive(Debug, Clone, Default)]
struct AvgAcc {
    sum: f64,
    count: u32,
}

impl AvgAcc {
    fn push(&mut self, value: Option<f64>) {
        if let Some(v) = value.filter(|v| v.is_finite()) {
            self.sum += v;
            self.count = self.count.saturating_add(1);
        }
    }

    fn mean(&self) -> Option<f64> {
        (self.count > 0).then(|| self.sum / f64::from(self.count))
    }
}

#[derive(Debug, Clone)]
struct GpuBucketAcc {
    name: String,
    util: AvgAcc,
    vram: AvgAcc,
    temp: AvgAcc,
    last_vram_used_mb: Option<u64>,
    last_vram_total_mb: Option<u64>,
}

impl GpuBucketAcc {
    fn from_sample(g: &GpuMetricSample) -> Self {
        let mut acc = Self {
            name: g.name.clone(),
            util: AvgAcc::default(),
            vram: AvgAcc::default(),
            temp: AvgAcc::default(),
            last_vram_used_mb: g.vram_used_mb,
            last_vram_total_mb: g.vram_total_mb,
        };
        acc.merge(g);
        acc
    }

    fn merge(&mut self, g: &GpuMetricSample) {
        if !g.name.is_empty() {
            self.name.clone_from(&g.name);
        }
        self.util.push(g.util_pct);
        self.vram.push(g.vram_pct);
        self.temp.push(g.temp_c);
        if g.vram_used_mb.is_some() {
            self.last_vram_used_mb = g.vram_used_mb;
        }
        if g.vram_total_mb.is_some() {
            self.last_vram_total_mb = g.vram_total_mb;
        }
    }

    fn to_sample(&self) -> GpuMetricSample {
        GpuMetricSample {
            name: self.name.clone(),
            util_pct: self.util.mean().map(|v| v.clamp(0.0, 100.0)),
            vram_pct: self.vram.mean().map(|v| v.clamp(0.0, 100.0)),
            vram_used_mb: self.last_vram_used_mb,
            vram_total_mb: self.last_vram_total_mb,
            temp_c: self.temp.mean(),
        }
    }
}

#[derive(Debug, Clone)]
struct RollupBucket {
    bucket_id: u64,
    last_ts: u64,
    cpu_cores: usize,
    cpu: AvgAcc,
    load_1m: AvgAcc,
    mem: AvgAcc,
    last_mem_used_mb: Option<u64>,
    last_mem_total_mb: Option<u64>,
    gpus: Vec<GpuBucketAcc>,
}

impl RollupBucket {
    fn new(bucket_id: u64, sample: &HostMetricSample) -> Self {
        let mut bucket = Self {
            bucket_id,
            last_ts: sample.timestamp_secs,
            cpu_cores: sample.cpu_cores.max(1),
            cpu: AvgAcc::default(),
            load_1m: AvgAcc::default(),
            mem: AvgAcc::default(),
            last_mem_used_mb: sample.mem_used_mb,
            last_mem_total_mb: sample.mem_total_mb,
            gpus: Vec::new(),
        };
        bucket.merge(sample);
        bucket
    }

    fn merge(&mut self, sample: &HostMetricSample) {
        self.last_ts = self.last_ts.max(sample.timestamp_secs);
        self.cpu_cores = sample.cpu_cores.max(1);
        self.cpu.push(sample.cpu_pct);
        self.load_1m.push(sample.load_1m);
        self.mem.push(sample.mem_pct);
        if sample.mem_used_mb.is_some() {
            self.last_mem_used_mb = sample.mem_used_mb;
        }
        if sample.mem_total_mb.is_some() {
            self.last_mem_total_mb = sample.mem_total_mb;
        }
        for (idx, g) in sample.gpus.iter().enumerate() {
            if let Some(existing) = self.gpus.get_mut(idx) {
                existing.merge(g);
            } else {
                self.gpus.push(GpuBucketAcc::from_sample(g));
            }
        }
    }

    /// Backfills only metrics that were absent in `prev` and became present in `next` when a
    /// raw sample is coalesced in place, avoiding double-weighting already-ingested averages.
    fn backfill_missing(&mut self, prev: &HostMetricSample, next: &HostMetricSample) {
        if prev.cpu_pct.is_none() && next.cpu_pct.is_some() {
            self.cpu.push(next.cpu_pct);
        }
        if prev.load_1m.is_none() && next.load_1m.is_some() {
            self.load_1m.push(next.load_1m);
        }
        if prev.mem_pct.is_none() && next.mem_pct.is_some() {
            self.mem.push(next.mem_pct);
        }
        if prev.mem_used_mb.is_none() && next.mem_used_mb.is_some() {
            self.last_mem_used_mb = next.mem_used_mb;
        }
        if prev.mem_total_mb.is_none() && next.mem_total_mb.is_some() {
            self.last_mem_total_mb = next.mem_total_mb;
        }
        if prev.gpus.is_empty() && !next.gpus.is_empty() {
            for (idx, g) in next.gpus.iter().enumerate() {
                if let Some(existing) = self.gpus.get_mut(idx) {
                    existing.merge(g);
                } else {
                    self.gpus.push(GpuBucketAcc::from_sample(g));
                }
            }
        }
    }

    fn to_sample(&self) -> HostMetricSample {
        HostMetricSample {
            timestamp_secs: self.last_ts,
            cpu_pct: self.cpu.mean().map(|v| v.clamp(0.0, 100.0)),
            load_1m: self.load_1m.mean(),
            cpu_cores: self.cpu_cores,
            mem_pct: self.mem.mean().map(|v| v.clamp(0.0, 100.0)),
            mem_used_mb: self.last_mem_used_mb,
            mem_total_mb: self.last_mem_total_mb,
            gpus: self.gpus.iter().map(GpuBucketAcc::to_sample).collect(),
        }
    }
}

/// Fixed-capacity downsampled rollup tier storing averaged samples per time bucket.
#[derive(Debug)]
pub(crate) struct RollupTier {
    bucket_secs: u64,
    capacity: usize,
    completed: VecDeque<HostMetricSample>,
    current: Option<RollupBucket>,
}

impl RollupTier {
    pub(crate) fn new(window: MetricWindow) -> Self {
        let capacity = window.capacity();
        Self {
            bucket_secs: window.bucket_secs().max(1),
            capacity,
            completed: VecDeque::with_capacity(capacity),
            current: None,
        }
    }

    pub(crate) fn ingest(&mut self, sample: &HostMetricSample) {
        let bucket_id = sample.timestamp_secs / self.bucket_secs;
        match &mut self.current {
            Some(cur) if cur.bucket_id == bucket_id => {
                cur.merge(sample);
            }
            Some(cur) if bucket_id < cur.bucket_id => {
                // Ignore out-of-order / backward clock jump samples to keep timeline monotonic.
            }
            Some(cur) => {
                let finished = cur.to_sample();
                if self.completed.len() >= self.capacity {
                    self.completed.pop_front();
                }
                self.completed.push_back(finished);
                *cur = RollupBucket::new(bucket_id, sample);
            }
            None => {
                self.current = Some(RollupBucket::new(bucket_id, sample));
            }
        }
    }

    pub(crate) fn backfill_missing(&mut self, prev: &HostMetricSample, next: &HostMetricSample) {
        let bucket_id = prev.timestamp_secs / self.bucket_secs;
        if let Some(cur) = &mut self.current
            && cur.bucket_id == bucket_id
        {
            cur.backfill_missing(prev, next);
        }
    }

    /// Returns retained completed buckets plus the live in-progress bucket, capped at `capacity`.
    pub(crate) fn snapshot(&self) -> Vec<HostMetricSample> {
        let has_current = self.current.is_some();
        let skip = usize::from(has_current && self.completed.len() >= self.capacity);
        let mut out: Vec<HostMetricSample> = self.completed.iter().skip(skip).cloned().collect();
        if let Some(cur) = &self.current {
            out.push(cur.to_sample());
        }
        out
    }
}

/// Holds the coarser downsampled tiers (`15m`, `1h`, `24h`) fed from raw 3-second samples.
#[derive(Debug)]
pub(crate) struct MultiWindowRollups {
    m15: RollupTier,
    h1: RollupTier,
    h24: RollupTier,
}

impl Default for MultiWindowRollups {
    fn default() -> Self {
        Self::new()
    }
}

impl MultiWindowRollups {
    pub(crate) fn new() -> Self {
        Self {
            m15: RollupTier::new(MetricWindow::M15),
            h1: RollupTier::new(MetricWindow::H1),
            h24: RollupTier::new(MetricWindow::H24),
        }
    }

    pub(crate) fn ingest(&mut self, sample: &HostMetricSample) {
        self.m15.ingest(sample);
        self.h1.ingest(sample);
        self.h24.ingest(sample);
    }

    pub(crate) fn backfill_missing(&mut self, prev: &HostMetricSample, next: &HostMetricSample) {
        self.m15.backfill_missing(prev, next);
        self.h1.backfill_missing(prev, next);
        self.h24.backfill_missing(prev, next);
    }

    pub(crate) fn snapshot(&self, window: MetricWindow) -> Option<Vec<HostMetricSample>> {
        match window {
            MetricWindow::M3 => None,
            MetricWindow::M15 => Some(self.m15.snapshot()),
            MetricWindow::H1 => Some(self.h1.snapshot()),
            MetricWindow::H24 => Some(self.h24.snapshot()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk(ts: u64, cpu: f64, mem: f64) -> HostMetricSample {
        HostMetricSample {
            timestamp_secs: ts,
            cpu_pct: Some(cpu),
            load_1m: Some(1.0),
            cpu_cores: 8,
            mem_pct: Some(mem),
            mem_used_mb: Some(8192),
            mem_total_mb: Some(16384),
            gpus: vec![GpuMetricSample {
                name: "RTX 4090".to_owned(),
                util_pct: Some(cpu),
                vram_pct: Some(50.0),
                vram_used_mb: Some(12_288),
                vram_total_mb: Some(24_576),
                temp_c: Some(55.0),
            }],
        }
    }

    #[test]
    fn rollup_tier_averages_within_bucket_and_caps_capacity() {
        let mut tier = RollupTier::new(MetricWindow::M15);
        // Three samples inside bucket 0 (ts 0, 3, 6) -> avg cpu = 30.0
        tier.ingest(&mk(0, 10.0, 40.0));
        tier.ingest(&mk(3, 30.0, 50.0));
        tier.ingest(&mk(6, 50.0, 60.0));
        // Next bucket (ts 15) finalizes bucket 0 and starts bucket 1
        tier.ingest(&mk(15, 80.0, 70.0));

        let snap = tier.snapshot();
        assert_eq!(snap.len(), 2);
        assert!((snap[0].cpu_pct.unwrap_or(0.0) - 30.0).abs() < 0.01);
        assert!((snap[0].mem_pct.unwrap_or(0.0) - 50.0).abs() < 0.01);
        assert!((snap[1].cpu_pct.unwrap_or(0.0) - 80.0).abs() < 0.01);

        // Push 100 more buckets to verify strict capacity bound (60)
        for i in 2..102u64 {
            tier.ingest(&mk(i * 15, 25.0, 45.0));
        }
        assert_eq!(tier.snapshot().len(), MetricWindow::M15.capacity());
    }

    #[test]
    fn rollup_ignores_backward_clock_jumps() {
        let mut tier = RollupTier::new(MetricWindow::H1);
        tier.ingest(&mk(120, 40.0, 50.0));
        tier.ingest(&mk(60, 99.0, 99.0));
        let snap = tier.snapshot();
        assert_eq!(snap.len(), 1);
        assert_eq!(snap[0].timestamp_secs, 120);
        assert_eq!(snap[0].cpu_pct, Some(40.0));
    }

    #[test]
    fn metric_window_parses_known_values_and_defaults_safely() {
        assert_eq!(MetricWindow::parse(Some("3m")), MetricWindow::M3);
        assert_eq!(MetricWindow::parse(Some("15M")), MetricWindow::M15);
        assert_eq!(MetricWindow::parse(Some(" 1h ")), MetricWindow::H1);
        assert_eq!(MetricWindow::parse(Some("24h")), MetricWindow::H24);
        assert_eq!(MetricWindow::parse(Some("invalid")), MetricWindow::M3);
        assert_eq!(MetricWindow::parse(None), MetricWindow::M3);
    }
}
