use std::collections::HashMap;
use std::path::Path;

use maud::{Html, html};

use crate::host_charts_svg::render_host_charts_for_window;
use crate::host_metrics_rollup::MetricWindow;
use crate::server::RouterState;
use crate::workspace::{GpuStats, HostStatsResponse, collect_host_stats};

pub(crate) fn query_prefers_dark_theme(query: &HashMap<String, String>) -> bool {
    !query
        .get("theme")
        .is_some_and(|t| t.trim().eq_ignore_ascii_case("light"))
}

pub(crate) fn query_metric_window(query: &HashMap<String, String>) -> MetricWindow {
    MetricWindow::parse(query.get("window").map(String::as_str))
}

pub(crate) async fn collect_host_stats_with_charts(
    state: &RouterState,
    cwd: &Path,
    dark: bool,
    window: MetricWindow,
) -> HostStatsResponse {
    let running_agents = state
        .app
        .registry
        .list_agents()
        .agents
        .into_iter()
        .filter(|a| a.running)
        .map(|a| a.label)
        .collect();
    let mut host_stats = collect_host_stats(cwd, running_agents).await;
    host_stats.cpu_usage_pct = state.host_metrics.latest_cpu_pct();
    state.host_metrics.record_from_stats(&host_stats);
    let samples = state.host_metrics.snapshot_for_window(window);
    host_stats.sample_interval_secs = Some(window.poll_interval_secs());
    host_stats.sample_count = Some(samples.len());
    host_stats.window = Some(window.as_str().to_owned());
    host_stats.charts = render_host_charts_for_window(&host_stats, &samples, window, dark);
    host_stats
}

fn mb_to_gb(mb: u64) -> f64 {
    let tenths = mb.saturating_mul(10) / 1024;
    let whole = tenths / 10;
    let frac = tenths % 10;
    format!("{whole}.{frac}").parse::<f64>().unwrap_or(0.0)
}

/// Renders the Host Stats inspector panel partial, embedding live time-series SVG charts when present.
#[must_use]
pub fn render_host_panel(h: &HostStatsResponse) -> Html {
    let gpus: Vec<&GpuStats> = if h.gpus.is_empty() {
        h.gpu.iter().collect()
    } else {
        h.gpus.iter().collect()
    };
    let active_window = MetricWindow::parse(h.window.as_deref());
    let interval_secs = h
        .sample_interval_secs
        .unwrap_or_else(|| active_window.poll_interval_secs());
    let uptime_label = h.uptime_secs.map(|secs| {
        let total_hours = secs / 3600;
        if total_hours >= 48 {
            let days = total_hours / 24;
            let rem_hours = total_hours % 24;
            format!("{days}d {rem_hours}h")
        } else {
            let mins = (secs % 3600) / 60;
            format!("{total_hours}h {mins}m")
        }
    });

    html! {
        div class="rs-stat-card" {
            div class="rs-host-card-hdr" {
                strong { (h.hostname) }
                span class="rs-host-live-badge rs-mono" title="Auto-updating live host metrics" {
                    span class="rs-host-live-dot" aria-hidden="true" {}
                    "Live · " (interval_secs) "s"
                }
            }
            div class="rs-muted rs-mono" {
                (h.os) "/" (h.arch) " · " (h.cpu_cores) " cores"
                @if let Some(up) = uptime_label {
                    " · up " (up)
                }
            }
            @if let Some(load) = h.load_avg {
                div class="rs-mono rs-host-meta-line" {
                    "Load: " (format!("{:.2}  {:.2}  {:.2}", load[0], load[1], load[2]))
                }
            }
        }
        @if !h.charts.is_empty() {
            div class="rs-host-window-bar" role="group" aria-label="Host telemetry time range" {
                @for w in MetricWindow::ALL {
                    @let is_active = w == active_window;
                    button type="button"
                        class=(if is_active { "rs-chip active" } else { "rs-chip" })
                        data-host-window=(w.as_str())
                        aria-pressed=(if is_active { "true" } else { "false" }) {
                        (w.as_str())
                    }
                }
            }
            @for chart in &h.charts {
                div class="rs-stat-card rs-host-chart-card" data-chart-id=(chart.id) {
                    div class="rs-host-card-hdr" {
                        strong class="rs-host-chart-title" { (chart.title) }
                        span class="rs-mono rs-host-chart-sub" { (chart.subtitle) }
                    }
                    div class="rs-host-chart-svg" {
                        // XSS-SAFETY: `chart.svg` is rendered by `host_charts_svg`.
                        (Html::from_already_escaped(chart.svg.clone()))
                    }
                }
            }
        } @else {
            @if let (Some(used), Some(total)) = (h.mem_used_mb, h.mem_total_mb) {
                @if total > 0 {
                    div class="rs-stat-card" {
                        strong { "Memory" }
                        div class="rs-mono" {
                            (format!("{:.1} / {:.1} GB", mb_to_gb(used), mb_to_gb(total)))
                        }
                        progress value=(used) max=(total) {}
                    }
                }
            }
            @for g in gpus {
                (render_gpu_card(g))
            }
        }
        @if let (Some(used), Some(total)) = (h.disk_used_gb, h.disk_total_gb) {
            @if total > 0.0 {
                div class="rs-stat-card" {
                    div class="rs-host-card-hdr" {
                        strong { "Disk" }
                        span class="rs-mono rs-host-chart-sub" {
                            (format!("{used:.0} / {total:.0} GB"))
                        }
                    }
                    progress value=(format!("{used:.1}")) max=(format!("{total:.1}")) {}
                }
            }
        }
        @if !h.running_agents.is_empty() {
            div class="rs-muted rs-mono rs-host-agents" {
                "Running agents: " (h.running_agents.join(", "))
            }
        }
    }
}

fn render_gpu_card(g: &GpuStats) -> Html {
    let mut parts = Vec::new();
    if let Some(temp) = g.temp_c {
        parts.push(format!("{temp}°C"));
    }
    if let Some(util) = g.util_pct {
        parts.push(format!("{util}%"));
    }
    if let (Some(used), Some(total)) = (g.mem_used_mb, g.mem_total_mb)
        && total > 0
    {
        parts.push(format!("{:.1} / {:.1} GB", mb_to_gb(used), mb_to_gb(total)));
    }
    let summary = if parts.is_empty() {
        "Active".to_owned()
    } else {
        parts.join(" · ")
    };

    html! {
        div class="rs-stat-card" {
            strong { (g.name) }
            div class="rs-mono" { (summary) }
            @if let (Some(used), Some(total)) = (g.mem_used_mb, g.mem_total_mb) {
                @if total > 0 {
                    progress value=(used) max=(total) {}
                }
            } @else if let Some(util) = g.util_pct {
                progress value=(util) max="100" {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_charts_svg::render_host_charts;
    use crate::host_metrics::HostMetricsHistory;

    #[test]
    fn host_panel_renders_memory_disk_and_gpu_cards() {
        let stats = HostStatsResponse {
            hostname: "homelab".to_owned(),
            os: "linux".to_owned(),
            arch: "x86_64".to_owned(),
            uptime_secs: Some(3600),
            load_avg: Some([0.42, 0.35, 0.28]),
            cpu_cores: 16,
            cpu_usage_pct: None,
            mem_used_mb: Some(8192),
            mem_total_mb: Some(32768),
            disk_used_gb: Some(120.0),
            disk_total_gb: Some(500.0),
            gpu: None,
            gpus: vec![GpuStats {
                name: "RTX 4090".to_owned(),
                temp_c: Some(41),
                util_pct: Some(12),
                mem_used_mb: Some(2048),
                mem_total_mb: Some(24576),
            }],
            running_agents: vec!["agy".to_owned()],
            sample_interval_secs: None,
            sample_count: None,
            window: None,
            charts: vec![],
        };
        let rendered = render_host_panel(&stats).into_string();
        assert!(rendered.contains("homelab"));
        assert!(rendered.contains("16 cores"));
        assert!(rendered.contains("RTX 4090"));
        assert!(rendered.contains("<progress"));
    }

    #[test]
    fn host_panel_renders_live_svg_charts_when_present() {
        let mut stats = HostStatsResponse {
            hostname: "homelab".to_owned(),
            os: "linux".to_owned(),
            arch: "x86_64".to_owned(),
            uptime_secs: Some(7200),
            load_avg: Some([1.25, 0.90, 0.70]),
            cpu_cores: 16,
            cpu_usage_pct: Some(32.0),
            mem_used_mb: Some(16_384),
            mem_total_mb: Some(65_536),
            disk_used_gb: Some(120.0),
            disk_total_gb: Some(500.0),
            gpu: None,
            gpus: vec![],
            running_agents: vec!["Antigravity".to_owned()],
            sample_interval_secs: Some(3),
            sample_count: Some(5),
            window: Some("15m".to_owned()),
            charts: vec![],
        };
        let hist = HostMetricsHistory::new();
        hist.record_from_stats(&stats);
        stats.charts = render_host_charts(&stats, &hist.snapshot(), true);

        let rendered = render_host_panel(&stats).into_string();
        assert!(rendered.contains("rs-host-live-badge"));
        assert!(rendered.contains("rs-host-window-bar"));
        assert!(rendered.contains(r#"data-host-window="15m" aria-pressed="true""#));
        assert!(rendered.contains("rs-host-chart-card"));
        assert!(rendered.contains(r#"data-chart-id="cpu""#));
        assert!(rendered.contains(r#"data-chart-id="memory""#));
        assert!(rendered.contains("<svg "));
        assert!(rendered.contains("Running agents: Antigravity"));
    }
}
