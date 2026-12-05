use super::*;
use crate::workspace::GpuStats;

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
        window: None,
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

#[test]
fn coalesced_updates_do_not_double_weight_rollups_and_update_all_fields() {
    let hist = HostMetricsHistory::new();
    {
        let mut guard = hist.inner.store.lock().expect("lock store");
        guard.record_sample(HostMetricSample {
            cpu_pct: None,
            ..sample_at(100, 0.0, 40.0)
        });
        guard.record_sample(HostMetricSample {
            load_1m: Some(2.5),
            gpus: vec![GpuMetricSample {
                name: "RTX 4090".to_owned(),
                util_pct: Some(20.0),
                vram_pct: Some(50.0),
                vram_used_mb: Some(12_288),
                vram_total_mb: Some(24_576),
                temp_c: Some(50.0),
            }],
            ..sample_at(101, 10.0, 44.0)
        });
        for _ in 0..5 {
            guard.record_sample(sample_at(101, 10.0, 40.0));
        }
        guard.record_sample(sample_at(103, 90.0, 80.0));
    }

    let raw = hist.snapshot();
    assert_eq!(raw.len(), 2);
    assert_eq!(raw[0].cpu_pct, Some(10.0));
    assert_eq!(raw[0].load_1m, Some(1.2));
    assert_eq!(raw[0].gpus.len(), 1);
    assert_eq!(raw[1].timestamp_secs, 103);

    let m15 = hist.snapshot_for_window(MetricWindow::M15);
    assert_eq!(m15.len(), 1);
    assert!((m15[0].cpu_pct.unwrap_or(0.0) - 50.0).abs() < 0.01);
    assert!((m15[0].mem_pct.unwrap_or(0.0) - 60.0).abs() < 0.01);
}

#[test]
fn backward_clock_step_trims_future_raw_samples_instead_of_freezing() {
    let hist = HostMetricsHistory::new();
    {
        let mut guard = hist.inner.store.lock().expect("lock store");
        guard.record_sample(sample_at(2000, 20.0, 50.0));
        guard.record_sample(sample_at(2003, 25.0, 51.0));
        guard.record_sample(sample_at(2006, 30.0, 52.0));
        // NTP steps wall clock backward by 60 seconds.
        guard.record_sample(sample_at(1940, 40.0, 53.0));
        guard.record_sample(sample_at(1943, 45.0, 54.0));
        guard.record_sample(sample_at(1946, 50.0, 55.0));
    }
    let raw = hist.snapshot();
    let timestamps: Vec<u64> = raw.iter().map(|s| s.timestamp_secs).collect();
    assert_eq!(timestamps, vec![1940, 1943, 1946]);
}
