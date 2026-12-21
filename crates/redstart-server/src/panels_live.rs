//! Server-side live host binding evaluator for Dynamic Agent Panels.
//!
//! Resolves declarative `live_binding` sources (`git_status`, `host_stats`, `gpu_processes`,
//! `homelab_services`, `run_dag`) into standard [`PanelBlock`] values on the server so Web UI
//! and Android both stay thin, zero-token live renderers.

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use redstart_protocol::dynamic_panel::{
    PanelBlock, PanelKeyValue, PanelLiveBinding, PanelLiveSourceKind, PanelMetric, PanelTone,
};

use crate::auth::{AuthPrincipal, CapabilitySet};
use crate::db::ServerDb;
use crate::homelab::collect_homelab_services;
use crate::homelab_telemetry::collect_gpu_processes;
use crate::host_metrics::HostMetricsHistory;
use crate::lsp_manager::LspManager;
use crate::run_store::list_agent_runs;
use crate::workspace::{collect_host_stats, git_status_summary};

const MAX_LIVE_TABLE_ROWS: usize = 20;
const BINDING_CWD_ERR: &str = "live_binding.cwd escapes workspace directory or is unavailable";

/// Minimum [`CapabilitySet`] required to evaluate a [`PanelLiveSourceKind`].
#[must_use]
pub const fn required_capability_for_live_source(source: PanelLiveSourceKind) -> CapabilitySet {
    match source {
        PanelLiveSourceKind::GitStatus | PanelLiveSourceKind::LspDiagnostics => {
            CapabilitySet::WORKSPACE
        }
        PanelLiveSourceKind::HostStats => CapabilitySet::FLEET_READ,
        PanelLiveSourceKind::GpuProcesses | PanelLiveSourceKind::HomelabServices => {
            CapabilitySet::HOST_OPS
        }
        PanelLiveSourceKind::RunDag => CapabilitySet::SESSIONS,
    }
}

/// Host services required to evaluate a panel's optional live binding.
pub struct LivePanelEvalContext<'a> {
    pub auth: &'a AuthPrincipal,
    pub session_id: &'a str,
    pub cwd: &'a Path,
    pub running_agents: Vec<String>,
    pub host_metrics: Option<&'a HostMetricsHistory>,
    pub db: Option<&'a ServerDb>,
    pub lsp: Option<&'a Arc<LspManager>>,
}

/// Evaluates `binding` into live [`PanelBlock`]s plus an optional human-readable error note.
pub async fn resolve_live_binding(
    binding: &PanelLiveBinding,
    ctx: &LivePanelEvalContext<'_>,
) -> (Vec<PanelBlock>, Option<String>) {
    let required = required_capability_for_live_source(binding.source);
    if !ctx.auth.has(required) {
        return (
            Vec::new(),
            Some(format!(
                "Insufficient capability for live source `{}`",
                binding.source.as_str()
            )),
        );
    }
    match binding.source {
        PanelLiveSourceKind::GitStatus => {
            match resolve_binding_cwd(binding.cwd.as_deref(), ctx.cwd).await {
                Ok(target_cwd) => eval_git_status(&target_cwd).await,
                Err(err) => (Vec::new(), Some(err)),
            }
        }
        PanelLiveSourceKind::HostStats => {
            match resolve_binding_cwd(binding.cwd.as_deref(), ctx.cwd).await {
                Ok(target_cwd) => eval_host_stats(&target_cwd, ctx).await,
                Err(err) => (Vec::new(), Some(err)),
            }
        }
        PanelLiveSourceKind::GpuProcesses => eval_gpu_processes().await,
        PanelLiveSourceKind::HomelabServices => eval_homelab_services().await,
        PanelLiveSourceKind::RunDag => eval_run_dag(ctx).await,
        PanelLiveSourceKind::LspDiagnostics => {
            match resolve_binding_cwd(binding.cwd.as_deref(), ctx.cwd).await {
                Ok(target_cwd) => eval_lsp_diagnostics(&target_cwd, ctx).await,
                Err(err) => (Vec::new(), Some(err)),
            }
        }
    }
}

async fn resolve_binding_cwd(
    binding_cwd: Option<&str>,
    fallback: &Path,
) -> Result<PathBuf, String> {
    let Some(raw) = binding_cwd.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(fallback.to_path_buf());
    };
    if raw.contains('\0')
        || Path::new(raw)
            .components()
            .any(|c| matches!(c, Component::ParentDir))
        || raw.split(['/', '\\']).any(|seg| seg == "..")
    {
        return Err(BINDING_CWD_ERR.to_owned());
    }
    let canonical_fallback = tokio::fs::canonicalize(fallback)
        .await
        .map_err(|_| BINDING_CWD_ERR.to_owned())?;
    let candidate_raw = Path::new(raw);
    let candidate = if candidate_raw.is_absolute() {
        candidate_raw.to_path_buf()
    } else {
        if candidate_raw
            .components()
            .any(|c| matches!(c, Component::RootDir | Component::Prefix(_)))
        {
            return Err(BINDING_CWD_ERR.to_owned());
        }
        canonical_fallback.join(candidate_raw)
    };
    let canonical_target = tokio::fs::canonicalize(&candidate)
        .await
        .map_err(|_| BINDING_CWD_ERR.to_owned())?;
    if !canonical_target.starts_with(&canonical_fallback) {
        return Err(BINDING_CWD_ERR.to_owned());
    }
    let is_dir = tokio::fs::metadata(&canonical_target)
        .await
        .is_ok_and(|m| m.is_dir());
    if !is_dir {
        return Err(BINDING_CWD_ERR.to_owned());
    }
    Ok(canonical_target)
}

async fn eval_git_status(cwd: &Path) -> (Vec<PanelBlock>, Option<String>) {
    let status = git_status_summary(cwd).await;
    if !status.is_repo {
        return (Vec::new(), Some("Not a git repository.".to_owned()));
    }
    let staged = status.files.iter().filter(|f| f.staged).count();
    let unstaged = status.files.len().saturating_sub(staged);
    let summary = PanelBlock::KeyValues {
        title: Some("Git Status (Live)".to_owned()),
        items: vec![
            PanelKeyValue {
                key: "Branch".to_owned(),
                value: status.branch.unwrap_or_else(|| "detached".to_owned()),
                tone: PanelTone::Info,
                copyable: true,
                progress_pct: None,
            },
            PanelKeyValue {
                key: "Sync".to_owned(),
                value: format!("+{} ahead / -{} behind", status.ahead, status.behind),
                tone: if status.behind > 0 {
                    PanelTone::Warn
                } else {
                    PanelTone::Neutral
                },
                copyable: false,
                progress_pct: None,
            },
            PanelKeyValue {
                key: "Working tree".to_owned(),
                value: format!(
                    "{} changed ({} staged, {} unstaged)",
                    status.files.len(),
                    staged,
                    unstaged
                ),
                tone: if status.files.is_empty() {
                    PanelTone::Ok
                } else {
                    PanelTone::Warn
                },
                copyable: false,
                progress_pct: None,
            },
        ],
    };

    let mut blocks = vec![summary];
    if !status.files.is_empty() {
        let rows: Vec<Vec<String>> = status
            .files
            .iter()
            .take(MAX_LIVE_TABLE_ROWS)
            .map(|f| {
                vec![
                    f.status.clone(),
                    f.path.clone(),
                    format!("+{} -{}", f.added, f.removed),
                ]
            })
            .collect();
        blocks.push(PanelBlock::Table {
            title: Some("Changed Files".to_owned()),
            columns: vec!["State".to_owned(), "Path".to_owned(), "Diff".to_owned()],
            rows,
        });
    }
    (blocks, None)
}

async fn eval_host_stats(
    cwd: &Path,
    ctx: &LivePanelEvalContext<'_>,
) -> (Vec<PanelBlock>, Option<String>) {
    let mut stats = collect_host_stats(cwd, ctx.running_agents.clone()).await;
    if stats.cpu_usage_pct.is_none()
        && let Some(hm) = ctx.host_metrics
    {
        stats.cpu_usage_pct = hm.latest_cpu_pct();
    }

    let mut items = Vec::new();
    if let Some(cpu) = stats.cpu_usage_pct {
        items.push(PanelMetric {
            label: "CPU".to_owned(),
            value: format!("{cpu:.1}%"),
            delta: Some(format!("{} cores", stats.cpu_cores)),
            tone: if cpu >= 90.0 {
                PanelTone::Error
            } else if cpu >= 70.0 {
                PanelTone::Warn
            } else {
                PanelTone::Ok
            },
            sparkline: Vec::new(),
        });
    }
    if let (Some(used), Some(total)) = (stats.mem_used_mb, stats.mem_total_mb) {
        let pct = used.saturating_mul(100).checked_div(total).unwrap_or(0);
        items.push(PanelMetric {
            label: "Memory".to_owned(),
            value: format!("{pct}%"),
            delta: Some(format!("{used}/{total} MB")),
            tone: if pct >= 90 {
                PanelTone::Error
            } else if pct >= 75 {
                PanelTone::Warn
            } else {
                PanelTone::Ok
            },
            sparkline: Vec::new(),
        });
    }
    if let (Some(used), Some(total)) = (stats.disk_used_gb, stats.disk_total_gb) {
        let pct = if total > 0.0 {
            (used / total) * 100.0
        } else {
            0.0
        };
        items.push(PanelMetric {
            label: "Disk".to_owned(),
            value: format!("{pct:.0}%"),
            delta: Some(format!("{used:.1}/{total:.1} GB")),
            tone: if pct >= 90.0 {
                PanelTone::Error
            } else if pct >= 80.0 {
                PanelTone::Warn
            } else {
                PanelTone::Neutral
            },
            sparkline: Vec::new(),
        });
    }
    items.push(PanelMetric {
        label: "Agents".to_owned(),
        value: stats.running_agents.len().to_string(),
        delta: Some(stats.hostname),
        tone: PanelTone::Info,
        sparkline: Vec::new(),
    });

    (
        vec![PanelBlock::Metrics {
            title: Some("Host Telemetry (Live)".to_owned()),
            items,
        }],
        None,
    )
}

async fn eval_gpu_processes() -> (Vec<PanelBlock>, Option<String>) {
    match collect_gpu_processes().await {
        Ok(snap) => {
            let mut blocks = Vec::new();
            if !snap.gpus.is_empty() {
                let items: Vec<PanelMetric> = snap
                    .gpus
                    .iter()
                    .take(8)
                    .map(|g| {
                        let util = g
                            .utilization_pct
                            .map_or_else(|| "n/a".to_owned(), |u| format!("{u}%"));
                        let vram = match (g.vram_used_mb, g.vram_total_mb) {
                            (Some(u), Some(t)) => Some(format!("{u}/{t} MB")),
                            _ => None,
                        };
                        PanelMetric {
                            label: g.name.clone(),
                            value: util,
                            delta: vram,
                            tone: PanelTone::Info,
                            sparkline: Vec::new(),
                        }
                    })
                    .collect();
                blocks.push(PanelBlock::Metrics {
                    title: Some(format!("GPUs ({})", snap.vendor)),
                    items,
                });
            }
            let rows: Vec<Vec<String>> = snap
                .processes
                .iter()
                .take(MAX_LIVE_TABLE_ROWS)
                .map(|p| {
                    vec![
                        p.pid.to_string(),
                        p.process_name.clone(),
                        p.used_vram_mb
                            .map_or_else(|| "—".to_owned(), |m| format!("{m} MB")),
                        p.kind.clone(),
                    ]
                })
                .collect();
            blocks.push(PanelBlock::Table {
                title: Some("GPU Processes (Live)".to_owned()),
                columns: vec![
                    "PID".to_owned(),
                    "Process".to_owned(),
                    "VRAM".to_owned(),
                    "Kind".to_owned(),
                ],
                rows,
            });
            (blocks, None)
        }
        Err(err) => (Vec::new(), Some(err)),
    }
}

async fn eval_homelab_services() -> (Vec<PanelBlock>, Option<String>) {
    match collect_homelab_services(None, false, None).await {
        Ok(snap) => {
            let mut rows = Vec::new();
            for svc in snap.systemd_services.iter().take(MAX_LIVE_TABLE_ROWS / 2) {
                rows.push(vec![
                    svc.unit.clone(),
                    format!("{} ({})", svc.active, svc.sub),
                    svc.description.clone(),
                ]);
            }
            for ctr in snap.containers.iter().take(MAX_LIVE_TABLE_ROWS / 2) {
                rows.push(vec![
                    ctr.name.clone(),
                    ctr.state.clone(),
                    ctr.status.clone(),
                ]);
            }
            (
                vec![PanelBlock::Table {
                    title: Some("Homelab Services (Live)".to_owned()),
                    columns: vec![
                        "Service".to_owned(),
                        "State".to_owned(),
                        "Detail".to_owned(),
                    ],
                    rows,
                }],
                None,
            )
        }
        Err(err) => (Vec::new(), Some(err)),
    }
}

async fn eval_run_dag(ctx: &LivePanelEvalContext<'_>) -> (Vec<PanelBlock>, Option<String>) {
    let Some(db) = ctx.db else {
        return (Vec::new(), Some("database unavailable".to_owned()));
    };
    match list_agent_runs(db.pool(), None, Some(ctx.session_id), MAX_LIVE_TABLE_ROWS).await {
        Ok(runs) => {
            let rows: Vec<Vec<String>> = runs
                .into_iter()
                .map(|r| {
                    vec![
                        r.run_id,
                        r.agent_id,
                        r.status.as_str().to_owned(),
                        r.title.unwrap_or_default(),
                    ]
                })
                .collect();
            (
                vec![PanelBlock::Table {
                    title: Some("Session Runs (Live)".to_owned()),
                    columns: vec![
                        "Run".to_owned(),
                        "Agent".to_owned(),
                        "Status".to_owned(),
                        "Title".to_owned(),
                    ],
                    rows,
                }],
                None,
            )
        }
        Err(err) => (Vec::new(), Some(format!("failed loading runs: {err}"))),
    }
}

fn live_metric(label: &str, value: String, delta: Option<String>, tone: PanelTone) -> PanelMetric {
    PanelMetric {
        label: label.to_owned(),
        value,
        delta,
        tone,
        sparkline: Vec::new(),
    }
}

async fn eval_lsp_diagnostics(
    cwd: &Path,
    ctx: &LivePanelEvalContext<'_>,
) -> (Vec<PanelBlock>, Option<String>) {
    let Some(lsp) = ctx.lsp else {
        return (Vec::new(), Some("host LSP manager unavailable".to_owned()));
    };
    let snap = match lsp.diagnostics(cwd, None, None, None).await {
        Ok(s) => s,
        Err(err) => return (Vec::new(), Some(err)),
    };
    if !snap.available {
        let lang = snap.language.as_deref().unwrap_or("workspace");
        return (
            Vec::new(),
            Some(format!("No language server active for `{lang}`.")),
        );
    }
    let err_tone = if snap.total_errors > 0 {
        PanelTone::Error
    } else {
        PanelTone::Ok
    };
    let warn_tone = if snap.total_warnings > 0 {
        PanelTone::Warn
    } else {
        PanelTone::Neutral
    };
    let server = snap.server_name.unwrap_or_else(|| "lsp".to_owned());
    let mut blocks = vec![PanelBlock::Metrics {
        title: Some("LSP Diagnostics (Live)".to_owned()),
        items: vec![
            live_metric("Errors", snap.total_errors.to_string(), None, err_tone),
            live_metric("Warnings", snap.total_warnings.to_string(), None, warn_tone),
            live_metric(
                "Files",
                snap.files.len().to_string(),
                snap.language,
                PanelTone::Info,
            ),
            live_metric("Server", server, None, PanelTone::Neutral),
        ],
    }];
    if !snap.items.is_empty() {
        let rows = snap
            .items
            .iter()
            .take(MAX_LIVE_TABLE_ROWS)
            .map(|d| {
                vec![
                    d.severity.as_str().to_owned(),
                    format!("{}:{}:{}", d.path, d.line, d.col),
                    d.message.clone(),
                ]
            })
            .collect();
        blocks.push(PanelBlock::Table {
            title: Some("Active Diagnostics".to_owned()),
            columns: vec![
                "Severity".to_owned(),
                "Location".to_owned(),
                "Message".to_owned(),
            ],
            rows,
        });
    }
    (blocks, None)
}
