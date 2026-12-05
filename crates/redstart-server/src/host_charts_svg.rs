use serde::Serialize;

use crate::host_chart_plot::{ChartPalette, LegendItem, PlotSeries, render_svg_frame};
use crate::host_metrics::HostMetricSample;
use crate::host_metrics_rollup::MetricWindow;
use crate::render_svg::usize_to_f64;
use crate::workspace::{GpuStats, HostStatsResponse};

/// Server-rendered, theme-aware live time-series SVG chart for a single host metric card.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct HostChartSvg {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub svg: String,
}

/// Builds theme-aware time-series SVG charts for the default 3-minute window.
#[must_use]
pub fn render_host_charts(
    stats: &HostStatsResponse,
    samples: &[HostMetricSample],
    dark: bool,
) -> Vec<HostChartSvg> {
    render_host_charts_for_window(stats, samples, MetricWindow::M3, dark)
}

/// Builds theme-aware time-series SVG charts for CPU, memory, and every detected GPU for `window`.
#[must_use]
pub fn render_host_charts_for_window(
    stats: &HostStatsResponse,
    samples: &[HostMetricSample],
    window: MetricWindow,
    dark: bool,
) -> Vec<HostChartSvg> {
    let palette = ChartPalette::for_theme(dark);
    let bucket_secs = window.bucket_secs();
    let mut charts = Vec::new();

    if let Some(cpu_chart) = render_cpu_chart(stats, samples, bucket_secs, palette) {
        charts.push(cpu_chart);
    }
    if let Some(mem_chart) = render_memory_chart(stats, samples, bucket_secs, palette) {
        charts.push(mem_chart);
    }

    let gpus: Vec<&GpuStats> = if stats.gpus.is_empty() {
        stats.gpu.iter().collect()
    } else {
        stats.gpus.iter().collect()
    };
    for (idx, gpu) in gpus.iter().enumerate() {
        if let Some(gpu_chart) = render_gpu_chart(idx, gpu, samples, bucket_secs, palette) {
            charts.push(gpu_chart);
        }
    }

    charts
}

fn render_cpu_chart(
    stats: &HostStatsResponse,
    samples: &[HostMetricSample],
    bucket_secs: u64,
    palette: ChartPalette,
) -> Option<HostChartSvg> {
    let cpu_values: Vec<Option<f64>> = samples.iter().map(|s| s.cpu_pct).collect();
    let load_values: Vec<Option<f64>> = samples
        .iter()
        .map(|s| {
            let cores = usize_to_f64(s.cpu_cores.max(1));
            s.load_1m.map(|l| ((l / cores) * 100.0).clamp(0.0, 100.0))
        })
        .collect();

    let latest_cpu = stats
        .cpu_usage_pct
        .or_else(|| cpu_values.iter().rev().flatten().next().copied());
    let latest_load = stats
        .load_avg
        .map(|l| l[0])
        .or_else(|| samples.iter().rev().find_map(|s| s.load_1m));

    if latest_cpu.is_none() && latest_load.is_none() {
        return None;
    }

    let mut subtitle_parts = Vec::new();
    if let Some(cpu) = latest_cpu {
        subtitle_parts.push(format!("{cpu:.0}%"));
    }
    if let Some([load_0, ..]) = stats.load_avg {
        subtitle_parts.push(format!("Load {load_0:.2}"));
    } else if let Some(l1) = latest_load {
        subtitle_parts.push(format!("Load {l1:.2}"));
    }

    let mut legend = Vec::new();
    let mut series = Vec::new();
    if let Some(cpu) = latest_cpu {
        legend.push(LegendItem {
            color: palette.cpu,
            label: format!("CPU {cpu:.0}%"),
            dashed: false,
        });
        series.push(PlotSeries {
            color: palette.cpu,
            gradient_id: Some("rs-hg-cpu"),
            stroke_width: 2.0,
            dashed: false,
            values: cpu_values,
        });
    }
    if let Some(l1) = latest_load {
        let cores = stats.cpu_cores.max(1);
        legend.push(LegendItem {
            color: palette.load,
            label: format!("Load {l1:.2}/{cores}"),
            dashed: true,
        });
        series.push(PlotSeries {
            color: palette.load,
            gradient_id: if latest_cpu.is_none() {
                Some("rs-hg-load")
            } else {
                None
            },
            stroke_width: 1.5,
            dashed: latest_cpu.is_some(),
            values: load_values,
        });
    }

    let svg = render_svg_frame(samples, bucket_secs, &legend, &series, palette);
    Some(HostChartSvg {
        id: "cpu".to_owned(),
        title: format!("CPU ({} cores)", stats.cpu_cores.max(1)),
        subtitle: subtitle_parts.join(" · "),
        svg,
    })
}

#[allow(clippy::cast_precision_loss)]
fn render_memory_chart(
    stats: &HostStatsResponse,
    samples: &[HostMetricSample],
    bucket_secs: u64,
    palette: ChartPalette,
) -> Option<HostChartSvg> {
    let (used, total) = (stats.mem_used_mb?, stats.mem_total_mb?);
    if total == 0 {
        return None;
    }
    let current_pct = ((used as f64 / total as f64) * 100.0).clamp(0.0, 100.0);
    let mem_values: Vec<Option<f64>> = samples.iter().map(|s| s.mem_pct).collect();
    let peak_pct = mem_values
        .iter()
        .flatten()
        .copied()
        .fold(current_pct, f64::max);

    let line_color = if current_pct >= 88.0 {
        palette.mem_high
    } else if current_pct >= 75.0 {
        palette.mem_warn
    } else {
        palette.mem_ok
    };

    let legend = vec![LegendItem {
        color: line_color,
        label: format!("RAM {current_pct:.0}% · Peak {peak_pct:.0}%"),
        dashed: false,
    }];
    let series = vec![PlotSeries {
        color: line_color,
        gradient_id: Some("rs-hg-mem"),
        stroke_width: 2.0,
        dashed: false,
        values: mem_values,
    }];

    let used_gb = mb_to_gb(used);
    let total_gb = mb_to_gb(total);
    let svg = render_svg_frame(samples, bucket_secs, &legend, &series, palette);
    Some(HostChartSvg {
        id: "memory".to_owned(),
        title: "Memory".to_owned(),
        subtitle: format!("{used_gb:.1} / {total_gb:.1} GB ({current_pct:.0}%)"),
        svg,
    })
}

fn render_gpu_chart(
    idx: usize,
    gpu: &GpuStats,
    samples: &[HostMetricSample],
    bucket_secs: u64,
    palette: ChartPalette,
) -> Option<HostChartSvg> {
    let has_vram = gpu.mem_used_mb.is_some() && gpu.mem_total_mb.is_some_and(|t| t > 0);
    if !has_vram && gpu.util_pct.is_none() && gpu.temp_c.is_none() {
        return None;
    }

    let vram_values: Vec<Option<f64>> = samples
        .iter()
        .map(|s| s.gpus.get(idx).and_then(|g| g.vram_pct))
        .collect();
    let util_values: Vec<Option<f64>> = samples
        .iter()
        .map(|s| s.gpus.get(idx).and_then(|g| g.util_pct))
        .collect();
    let temp_values: Vec<Option<f64>> = samples
        .iter()
        .map(|s| {
            s.gpus
                .get(idx)
                .and_then(|g| g.temp_c)
                .map(|c| c.clamp(0.0, 100.0))
        })
        .collect();

    let grad_id = format!("rs-hg-gpu-{idx}");
    let mut legend = Vec::new();
    let mut series = Vec::new();
    let mut fallback_parts = Vec::new();
    let mut vram_header: Option<String> = None;

    if let Some(temp) = gpu.temp_c {
        fallback_parts.push(format!("{temp}°C"));
    }
    if let Some(util) = gpu.util_pct {
        fallback_parts.push(format!("{util}%"));
    }
    if let (Some(used), Some(total)) = (gpu.mem_used_mb, gpu.mem_total_mb)
        && total > 0
    {
        vram_header = Some(format!("{:.1} / {:.1} GB", mb_to_gb(used), mb_to_gb(total)));
        #[allow(clippy::cast_precision_loss)]
        let pct = ((used as f64 / total as f64) * 100.0).clamp(0.0, 100.0);
        legend.push(LegendItem {
            color: palette.gpu_vram,
            label: format!("VRAM {pct:.0}%"),
            dashed: false,
        });
        series.push(PlotSeries {
            color: palette.gpu_vram,
            gradient_id: Some(&grad_id),
            stroke_width: 2.0,
            dashed: false,
            values: vram_values,
        });
    }
    if let Some(util) = gpu.util_pct {
        legend.push(LegendItem {
            color: palette.gpu_util,
            label: format!("Util {util}%"),
            dashed: false,
        });
        series.push(PlotSeries {
            color: palette.gpu_util,
            gradient_id: if has_vram { None } else { Some(&grad_id) },
            stroke_width: 1.8,
            dashed: false,
            values: util_values,
        });
    }
    if let Some(temp) = gpu.temp_c {
        legend.push(LegendItem {
            color: palette.gpu_temp,
            label: format!("{temp}°C"),
            dashed: true,
        });
        series.push(PlotSeries {
            color: palette.gpu_temp,
            gradient_id: None,
            stroke_width: 1.4,
            dashed: true,
            values: temp_values,
        });
    }

    let svg = render_svg_frame(samples, bucket_secs, &legend, &series, palette);
    let subtitle = vram_header.unwrap_or_else(|| {
        if fallback_parts.is_empty() {
            "Active".to_owned()
        } else {
            fallback_parts.join(" · ")
        }
    });
    Some(HostChartSvg {
        id: format!("gpu-{idx}"),
        title: gpu.name.clone(),
        subtitle,
        svg,
    })
}

fn mb_to_gb(mb: u64) -> f64 {
    let tenths = mb.saturating_mul(10) / 1024;
    let whole = tenths / 10;
    let frac = tenths % 10;
    format!("{whole}.{frac}").parse::<f64>().unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_chart_plot::format_relative_span;
    use crate::host_metrics::GpuMetricSample;

    fn sample_stats() -> HostStatsResponse {
        HostStatsResponse {
            hostname: "workstation".to_owned(),
            os: "linux".to_owned(),
            arch: "x86_64".to_owned(),
            uptime_secs: Some(7200),
            load_avg: Some([2.4, 1.8, 1.2]),
            cpu_cores: 16,
            cpu_usage_pct: Some(28.0),
            mem_used_mb: Some(24_576),
            mem_total_mb: Some(65_536),
            disk_used_gb: Some(200.0),
            disk_total_gb: Some(1000.0),
            gpu: None,
            gpus: vec![GpuStats {
                name: "NVIDIA RTX 4090 <PCIe>".to_owned(),
                temp_c: Some(58),
                util_pct: Some(46),
                mem_used_mb: Some(14_336),
                mem_total_mb: Some(24_576),
            }],
            running_agents: vec!["Antigravity".to_owned()],
            sample_interval_secs: Some(3),
            sample_count: Some(12),
            window: Some("3m".to_owned()),
            charts: vec![],
        }
    }

    fn sample_history(count: usize) -> Vec<HostMetricSample> {
        (0..count)
            .map(|i| {
                #[allow(clippy::cast_precision_loss)]
                let f = i as f64;
                HostMetricSample {
                    timestamp_secs: 1000 + u64::try_from(i).unwrap_or(0) * 3,
                    cpu_pct: Some((15.0 + f * 3.0).min(95.0)),
                    load_1m: Some(1.5 + f * 0.1),
                    cpu_cores: 16,
                    mem_pct: Some((35.0 + f * 0.5).min(90.0)),
                    mem_used_mb: Some(24_576),
                    mem_total_mb: Some(65_536),
                    gpus: vec![GpuMetricSample {
                        name: "NVIDIA RTX 4090 <PCIe>".to_owned(),
                        util_pct: Some((20.0 + f * 4.0).min(98.0)),
                        vram_pct: Some(58.0),
                        vram_used_mb: Some(14_336),
                        vram_total_mb: Some(24_576),
                        temp_c: Some((45.0 + f * 1.2).min(85.0)),
                    }],
                }
            })
            .collect()
    }

    #[test]
    fn renders_safe_dark_and_light_svgs_for_cpu_mem_and_gpu() {
        let stats = sample_stats();
        let history = sample_history(15);

        for dark in [true, false] {
            let charts = render_host_charts(&stats, &history, dark);
            assert_eq!(charts.len(), 3);
            assert_eq!(charts[0].id, "cpu");
            assert_eq!(charts[1].id, "memory");
            assert_eq!(charts[2].id, "gpu-0");

            for chart in &charts {
                assert!(chart.svg.starts_with("<svg "), "missing svg root");
                assert!(chart.svg.ends_with("</svg>"), "missing svg close");
                let lower = chart.svg.to_ascii_lowercase();
                for forbidden in [
                    "<!doctype",
                    "<!entity",
                    "<script",
                    "<foreignobject",
                    "<use",
                    "var(",
                    "nan",
                    "inf",
                ] {
                    assert!(
                        !lower.contains(forbidden),
                        "SVG for {} contained forbidden token {forbidden}: {}",
                        chart.id,
                        chart.svg
                    );
                }
            }
        }
    }

    #[test]
    fn single_sample_renders_warmup_state_cleanly() {
        let stats = sample_stats();
        let history = sample_history(1);
        let charts = render_host_charts(&stats, &history, true);
        assert_eq!(charts.len(), 3);
        assert!(charts[0].svg.contains("Collecting live samples…"));
        assert!(charts[0].svg.contains("<circle "));
    }

    #[test]
    fn formats_relative_spans_cleanly() {
        assert_eq!(format_relative_span(27), "-27s");
        assert_eq!(format_relative_span(60), "-1m");
        assert_eq!(format_relative_span(90), "-1m30s");
        assert_eq!(format_relative_span(180), "-3m");
        assert_eq!(format_relative_span(3600), "-1h");
        assert_eq!(format_relative_span(5400), "-1h30m");
        assert_eq!(format_relative_span(86_400), "-24h");
    }
}
