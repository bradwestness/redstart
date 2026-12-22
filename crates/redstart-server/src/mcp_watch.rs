use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use serde_json::{Value, json};
use tokio::sync::{OnceCell, broadcast};
use tokio::task::AbortHandle;
use tracing::warn;

use crate::db::ServerDb;
use crate::fleet_store::now_epoch_secs;
use crate::host_identity::current_host_identity;
use crate::host_metrics::{HostMetricsHistory, sample_live_cpu_pct};
use crate::mcp::McpContext;
use crate::mcp_delegate::handle_delegate_prompt;
use crate::mcp_watch_store::{
    DEFAULT_COOLDOWN_SECS, MAX_COOLDOWN_SECS, MAX_WATCHES, MIN_COOLDOWN_SECS, VALID_COMPARATORS,
    VALID_METRICS, generate_watch_id, insert_watch, list_watches, record_watch_sample,
    record_watch_triggered,
};
pub use crate::mcp_watch_store::{
    ThresholdWatch, extract_metric_value, matches_threshold, migrate_threshold_watches_table,
};
use crate::registry::AgentRegistry;
use crate::workspace::{HostStatsResponse, collect_host_stats};

const WATCH_POLL_INTERVAL: Duration = Duration::from_secs(30);

/// Handle owning the background metric threshold watcher task (aborted on drop).
#[derive(Clone)]
pub struct ThresholdWatcherHandle {
    abort: Arc<WatcherDropGuard>,
}

struct WatcherDropGuard(AbortHandle);

impl Drop for WatcherDropGuard {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl ThresholdWatcherHandle {
    /// Spawns the periodic background threshold evaluation loop.
    #[must_use]
    pub fn spawn(
        registry: AgentRegistry,
        phone_action_tx: broadcast::Sender<String>,
        db: Arc<OnceCell<ServerDb>>,
        host_metrics: HostMetricsHistory,
        waits: Option<crate::run_waits::DurableWaitCoordinator>,
    ) -> Self {
        let handle = tokio::spawn(async move {
            let mut ticker = tokio::time::interval(WATCH_POLL_INTERVAL);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            ticker.tick().await;
            loop {
                ticker.tick().await;
                let Some(db_ref) = db.get() else {
                    continue;
                };
                if let Err(err) = evaluate_all_enabled_watches(
                    db_ref,
                    &registry,
                    &phone_action_tx,
                    &host_metrics,
                    waits.as_ref(),
                )
                .await
                {
                    warn!(error = %err, "Threshold watcher cycle failed");
                }
            }
        });
        Self {
            abort: Arc::new(WatcherDropGuard(handle.abort_handle())),
        }
    }

    #[must_use]
    pub fn is_running(&self) -> bool {
        !self.abort.0.is_finished()
    }
}

/// MCP handler for `watch_threshold`.
pub async fn handle_watch_threshold(
    args: &Value,
    cwd: &Path,
    ctx: &McpContext<'_>,
) -> Result<String, String> {
    let db = ctx
        .db
        .ok_or_else(|| "database unavailable for watch_threshold".to_owned())?;
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            "missing required `action` argument ('create', 'list', 'delete', or 'check')".to_owned()
        })?;
    match action {
        "create" => handle_create_watch(db, args, cwd).await,
        "list" => handle_list_watches(db).await,
        "delete" => handle_delete_watch(db, args).await,
        "check" => handle_check_watches(db, args, cwd, ctx).await,
        other => Err(format!(
            "unsupported watch_threshold action `{other}` (expected 'create', 'list', 'delete', or 'check')"
        )),
    }
}

fn parse_new_watch(args: &Value, default_cwd: &Path) -> Result<ThresholdWatch, String> {
    let name: String = args
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing required `name` argument".to_owned())?
        .chars()
        .take(120)
        .collect();
    let metric = args
        .get("metric")
        .and_then(Value::as_str)
        .map(str::trim)
        .ok_or_else(|| "missing required `metric` argument".to_owned())?;
    if !VALID_METRICS.contains(&metric) {
        return Err(format!(
            "invalid metric `{metric}` (expected one of: {})",
            VALID_METRICS.join(", ")
        ));
    }
    let comparator = args
        .get("comparator")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(">=");
    if !VALID_COMPARATORS.contains(&comparator) {
        return Err(format!(
            "invalid comparator `{comparator}` (expected one of: >, >=, <, <=)"
        ));
    }
    let threshold = args
        .get("threshold")
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite())
        .ok_or_else(|| "missing or non-finite required `threshold` argument".to_owned())?;
    let cooldown_secs = args
        .get("cooldown_secs")
        .and_then(Value::as_i64)
        .unwrap_or(DEFAULT_COOLDOWN_SECS)
        .clamp(MIN_COOLDOWN_SECS, MAX_COOLDOWN_SECS);
    let notify_phone = args
        .get("notify_phone")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let action_prompt = args
        .get("action_prompt")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(2000).collect::<String>());
    let agent_id = args
        .get("agent_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(64).collect::<String>());
    let watch_cwd = args
        .get("cwd")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(|| default_cwd.display().to_string(), ToOwned::to_owned);

    Ok(ThresholdWatch {
        id: generate_watch_id(),
        name,
        metric: metric.to_owned(),
        comparator: comparator.to_owned(),
        threshold,
        cooldown_secs,
        action_prompt,
        agent_id,
        cwd: Some(watch_cwd),
        notify_phone,
        enabled: true,
        last_triggered_at: None,
        last_value: None,
        created_at: now_epoch_secs(),
    })
}

async fn handle_create_watch(
    db: &ServerDb,
    args: &Value,
    default_cwd: &Path,
) -> Result<String, String> {
    let created = parse_new_watch(args, default_cwd)?;
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM threshold_watches")
        .fetch_one(db.pool())
        .await
        .map_err(|e| format!("failed counting threshold watches: {e}"))?;
    if count >= MAX_WATCHES {
        return Err(format!(
            "maximum of {MAX_WATCHES} threshold watches reached; delete an existing watch first"
        ));
    }
    insert_watch(db.pool(), &created)
        .await
        .map_err(|e| format!("failed saving threshold watch: {e}"))?;
    serde_json::to_string_pretty(&created).map_err(|e| e.to_string())
}

async fn handle_list_watches(db: &ServerDb) -> Result<String, String> {
    let watches = list_watches(db.pool())
        .await
        .map_err(|e| format!("failed listing threshold watches: {e}"))?;
    serde_json::to_string_pretty(&json!({
        "count": watches.len(),
        "watches": watches
    }))
    .map_err(|e| e.to_string())
}

async fn handle_delete_watch(db: &ServerDb, args: &Value) -> Result<String, String> {
    let id = args
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing required `id` argument".to_owned())?;
    let res = sqlx::query("DELETE FROM threshold_watches WHERE id = ?1")
        .bind(id)
        .execute(db.pool())
        .await
        .map_err(|e| format!("failed deleting threshold watch: {e}"))?;
    serde_json::to_string_pretty(&json!({
        "deleted": res.rows_affected() > 0,
        "id": id
    }))
    .map_err(|e| e.to_string())
}

async fn handle_check_watches(
    db: &ServerDb,
    args: &Value,
    default_cwd: &Path,
    ctx: &McpContext<'_>,
) -> Result<String, String> {
    let filter_id = args
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let trigger = args
        .get("trigger")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let force = args.get("force").and_then(Value::as_bool).unwrap_or(false);

    let watches = list_watches(db.pool())
        .await
        .map_err(|e| format!("failed listing threshold watches: {e}"))?;
    let targets: Vec<ThresholdWatch> = match filter_id {
        Some(id) => watches.into_iter().filter(|w| w.id == id).collect(),
        None => watches.into_iter().filter(|w| w.enabled).collect(),
    };
    if let Some(id) = filter_id
        && targets.is_empty()
    {
        return Err(format!("unknown threshold watch `{id}`"));
    }

    let mut results = Vec::with_capacity(targets.len());
    for watch in targets {
        let check_cwd = watch
            .cwd
            .as_deref()
            .map_or_else(|| default_cwd.to_path_buf(), PathBuf::from);
        let stats = collect_watch_stats(
            &check_cwd,
            ctx.running_agents.clone(),
            &watch.metric,
            ctx.host_metrics,
        )
        .await;
        let value = extract_metric_value(&stats, &watch.metric);
        let breached =
            value.is_some_and(|v| matches_threshold(v, &watch.comparator, watch.threshold));
        let mut fired = false;
        let mut cooldown_blocked = false;
        if let Some(v) = value {
            let _ = record_watch_sample(db.pool(), &watch.id, v).await;
        }
        if trigger && breached {
            let now = now_epoch_secs();
            let cooling_down = !force
                && watch
                    .last_triggered_at
                    .is_some_and(|last| now.saturating_sub(last) < watch.cooldown_secs);
            if cooling_down {
                cooldown_blocked = true;
            } else if let Some(v) = value {
                fire_watch_action(db, &watch, v, ctx).await;
                fired = true;
            }
        }
        results.push(json!({
            "id": watch.id,
            "name": watch.name,
            "metric": watch.metric,
            "comparator": watch.comparator,
            "threshold": watch.threshold,
            "value": value,
            "breached": breached,
            "triggered": fired,
            "cooldown_blocked": cooldown_blocked
        }));
    }
    serde_json::to_string_pretty(&json!({
        "checked": results.len(),
        "results": results
    }))
    .map_err(|e| e.to_string())
}

async fn collect_watch_stats(
    cwd: &Path,
    running_agents: Vec<String>,
    metric: &str,
    host_metrics: Option<&HostMetricsHistory>,
) -> HostStatsResponse {
    let mut stats = collect_host_stats(cwd, running_agents).await;
    if metric == "cpu_pct" && stats.cpu_usage_pct.is_none() {
        stats.cpu_usage_pct = host_metrics.and_then(HostMetricsHistory::latest_cpu_pct);
        if stats.cpu_usage_pct.is_none() {
            stats.cpu_usage_pct = sample_live_cpu_pct().await;
        }
    }
    stats
}

async fn evaluate_all_enabled_watches(
    db: &ServerDb,
    registry: &AgentRegistry,
    phone_action_tx: &broadcast::Sender<String>,
    host_metrics: &HostMetricsHistory,
    waits: Option<&crate::run_waits::DurableWaitCoordinator>,
) -> Result<()> {
    let watches: Vec<ThresholdWatch> = list_watches(db.pool())
        .await?
        .into_iter()
        .filter(|w| w.enabled)
        .collect();
    if watches.is_empty() {
        return Ok(());
    }
    let running_agents: Vec<String> = registry
        .list_agents()
        .agents
        .into_iter()
        .filter(|a| a.running)
        .map(|a| a.label)
        .collect();
    let default_cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let ctx = McpContext {
        default_cwd: &default_cwd,
        running_agents: running_agents.clone(),
        phone_action_tx,
        db: Some(db),
        scheduler: None,
        registry: Some(registry),
        host_metrics: Some(host_metrics),
        fleet_hop: 0,
        pending_ops: None,
        waits,
        correlation: None,
        mesh: None,
        lsp: None,
        vdisplay: None,
    };
    let now = now_epoch_secs();
    for watch in watches {
        let check_cwd = watch
            .cwd
            .as_deref()
            .map_or_else(|| default_cwd.clone(), PathBuf::from);
        let stats = collect_watch_stats(
            &check_cwd,
            running_agents.clone(),
            &watch.metric,
            Some(host_metrics),
        )
        .await;
        let Some(value) = extract_metric_value(&stats, &watch.metric) else {
            continue;
        };
        let _ = record_watch_sample(db.pool(), &watch.id, value).await;
        if !matches_threshold(value, &watch.comparator, watch.threshold) {
            continue;
        }
        if watch
            .last_triggered_at
            .is_some_and(|last| now.saturating_sub(last) < watch.cooldown_secs)
        {
            continue;
        }
        fire_watch_action(db, &watch, value, &ctx).await;
    }
    Ok(())
}

async fn fire_watch_action(
    db: &ServerDb,
    watch: &ThresholdWatch,
    value: f64,
    ctx: &McpContext<'_>,
) {
    let now = now_epoch_secs();
    let _ = record_watch_triggered(db.pool(), &watch.id, now, value).await;

    let host_name = current_host_identity().host_name;
    let body = format!(
        "{} on {host_name}: {} is {value:.1} ({} {:.1})",
        watch.name, watch.metric, watch.comparator, watch.threshold
    );
    if watch.notify_phone {
        let frame = json!({
            "jsonrpc": "2.0",
            "method": "redstart/phone_action",
            "params": {
                "action": "notify",
                "title": format!("Threshold Alert: {}", watch.name),
                "body": body,
                "watchId": watch.id,
            }
        });
        let _ = ctx.phone_action_tx.send(frame.to_string());
    }
    if let Some(waits) = ctx.waits {
        let payload = json!({
            "watch_id": watch.id,
            "name": watch.name,
            "metric": watch.metric,
            "comparator": watch.comparator,
            "threshold": watch.threshold,
            "value": value,
            "host_name": host_name,
            "summary": body,
        });
        let _ = waits
            .publish_event(
                &format!("watch/{}", watch.id),
                Some(payload.clone()),
                "watch_threshold",
            )
            .await;
        let _ = waits
            .publish_event(
                &format!("watch/{}", watch.metric),
                Some(payload),
                "watch_threshold",
            )
            .await;
    }
    if let Some(prompt) = watch.action_prompt.as_deref()
        && ctx.registry.is_some()
    {
        let mut delegate_args = json!({
            "prompt": format!("[Threshold Alert: {body}]\n\n{prompt}"),
            "title": format!("Alert: {}", watch.name),
            "wait": false
        });
        if let Some(aid) = watch.agent_id.as_deref()
            && let Some(obj) = delegate_args.as_object_mut()
        {
            obj.insert("agent_id".to_owned(), json!(aid));
        }
        let target_cwd = watch
            .cwd
            .as_deref()
            .map_or_else(|| ctx.default_cwd.to_path_buf(), PathBuf::from);
        if let Err(err) = handle_delegate_prompt(&delegate_args, &target_cwd, ctx).await {
            warn!(watch_id = %watch.id, error = %err, "Failed dispatching watch action_prompt");
        }
    }
}
