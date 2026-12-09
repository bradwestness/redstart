//! Authenticated HTTP endpoints for checking and triggering in-place `redstart-server` updates:
//! - `GET /api/server/update/check` (+ `/acp/api/server/update/check`)
//! - `POST /api/server/update` (+ `/acp/api/server/update`)

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Result, anyhow, bail};
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use clap::Args;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::self_update::{
    UpdateChannel, UpdateSource, check_for_update, perform_update_locked, perform_update_to_path,
};
use crate::self_update_cache::{check_for_update_cached, invalidate_update_check_cache};
use crate::self_update_guard::{
    SelfUpdateEligibility, check_self_update_eligibility, release_target_triple,
    resolve_live_executable_path,
};
use crate::self_update_swap::{restart_user_service_if_running, schedule_in_process_respawn};
use crate::server::{RouterState, is_authorized};

static GLOBAL_UPDATE_GATE: UpdateGate = UpdateGate::new();

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UpdateLockError {
    AlreadyInProgress,
    AlreadyRestarting,
}

impl UpdateLockError {
    #[must_use]
    pub(crate) const fn message(self) -> &'static str {
        match self {
            Self::AlreadyInProgress => "An update is already in progress.",
            Self::AlreadyRestarting => "Update already applied; server is restarting.",
        }
    }
}

pub(crate) struct UpdateGate {
    in_flight: AtomicBool,
    respawn_scheduled: AtomicBool,
}

impl UpdateGate {
    #[must_use]
    pub(crate) const fn new() -> Self {
        Self {
            in_flight: AtomicBool::new(false),
            respawn_scheduled: AtomicBool::new(false),
        }
    }

    pub(crate) fn try_acquire(
        &'static self,
    ) -> std::result::Result<UpdateLockGuard, UpdateLockError> {
        if self.respawn_scheduled.load(Ordering::SeqCst) {
            return Err(UpdateLockError::AlreadyRestarting);
        }
        if self
            .in_flight
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err(if self.respawn_scheduled.load(Ordering::SeqCst) {
                UpdateLockError::AlreadyRestarting
            } else {
                UpdateLockError::AlreadyInProgress
            });
        }
        if self.respawn_scheduled.load(Ordering::SeqCst) {
            self.in_flight.store(false, Ordering::SeqCst);
            return Err(UpdateLockError::AlreadyRestarting);
        }
        Ok(UpdateLockGuard {
            gate: self,
            latched: false,
        })
    }
}

pub(crate) struct UpdateLockGuard {
    gate: &'static UpdateGate,
    latched: bool,
}

impl UpdateLockGuard {
    pub(crate) fn try_acquire_global() -> std::result::Result<Self, UpdateLockError> {
        GLOBAL_UPDATE_GATE.try_acquire()
    }

    /// Permanently latches the process-lifetime update lock once a live binary swap succeeds and
    /// respawn is being scheduled, preventing concurrent updates during the shutdown window.
    pub(crate) fn latch_for_respawn(&mut self) -> bool {
        self.latched = true;
        self.gate
            .respawn_scheduled
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }
}

impl Drop for UpdateLockGuard {
    fn drop(&mut self) {
        if !self.latched {
            self.gate.in_flight.store(false, Ordering::SeqCst);
        }
    }
}

/// Result of checking for an available `redstart-server` update.
#[derive(Debug, Clone, Serialize)]
pub struct UpdateCheckResult {
    pub eligible: bool,
    pub eligibility: SelfUpdateEligibility,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<&'static str>,
    pub current_version: String,
    pub channel: UpdateChannel,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest_tag: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest_version: Option<String>,
    pub update_available: bool,
    pub asset_available: bool,
}

/// Result of executing an in-place `redstart-server` binary update.
#[derive(Debug, Clone, Serialize)]
pub struct UpdateApplyResult {
    pub updated: bool,
    pub restarting: bool,
    pub from_version: String,
    pub to_version: String,
    pub tag: String,
    pub message: String,
}

/// CLI arguments for `redstart-server update`.
#[derive(Debug, Clone, Args)]
pub struct UpdateArgs {
    /// Only check for a newer release without downloading or modifying the binary.
    #[arg(long, default_value_t = false)]
    pub check: bool,

    /// Install a specific release tag (e.g. `v0.2.0` or `v0.2.0-beta.1`).
    #[arg(long)]
    pub version: Option<String>,

    /// Release channel (`stable` or `beta`; defaults to `beta` on prerelease builds, `stable` otherwise).
    #[arg(long, value_enum)]
    pub channel: Option<UpdateChannel>,

    /// Reinstall even if the target version matches or is older than the currently running binary.
    #[arg(long, default_value_t = false)]
    pub force: bool,

    /// Do not attempt to restart the user background service after replacing the binary.
    #[arg(long, default_value_t = false)]
    pub no_restart: bool,
}

/// Runs the `redstart-server update` CLI subcommand.
///
/// # Errors
/// Returns an error if the host is ineligible for self-update, release metadata or checksum
/// verification fails, or binary replacement fails.
pub async fn run_update_cli(args: &UpdateArgs) -> Result<()> {
    let source = UpdateSource::default();
    if args.check {
        let res = check_for_update(&source, args.channel, args.version.as_deref()).await?;
        println!("Current version : v{}", res.current_version);
        println!(
            "Latest release  : {}",
            res.latest_tag.as_deref().unwrap_or("none")
        );
        println!("Channel         : {:?}", res.channel);
        println!("Self-update     : {:?}", res.eligibility);
        if let Some(reason) = res.reason {
            println!("Note            : {reason}");
        }
        if res.update_available {
            println!("Status          : Update available");
        } else {
            println!("Status          : Already up to date");
        }
        return Ok(());
    }

    let eligibility = check_self_update_eligibility();
    if !eligibility.is_eligible() {
        bail!(
            "{}",
            eligibility
                .reason_message()
                .unwrap_or("Self-update is not available on this host.")
        );
    }
    let target_triple =
        release_target_triple().ok_or_else(|| anyhow!("unsupported release target"))?;
    let canonical = resolve_live_executable_path()
        .ok_or_else(|| anyhow!("could not resolve live redstart-server executable on disk"))?;

    let applied = perform_update_to_path(
        &source,
        canonical,
        target_triple,
        args.channel,
        args.version.as_deref(),
        args.force,
    )
    .await?;

    println!("{}", applied.message);
    if applied.updated && !args.no_restart {
        restart_user_service_if_running();
    }
    Ok(())
}

#[derive(Debug, Default, Deserialize)]
struct UpdateRequestBody {
    #[serde(default)]
    channel: Option<UpdateChannel>,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    force: bool,
}

/// Returns the sub-router exposing `/api/server/update/*` (and `/acp` prefixed aliases).
pub(crate) fn routes() -> Router<RouterState> {
    Router::new()
        .route("/api/server/update/check", get(check_update_handler))
        .route("/api/server/update", post(apply_update_handler))
        .route("/acp/api/server/update/check", get(check_update_handler))
        .route("/acp/api/server/update", post(apply_update_handler))
}

async fn check_update_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "unauthorized" })),
        )
            .into_response();
    }
    let channel = query
        .get("channel")
        .and_then(|c| match c.trim().to_ascii_lowercase().as_str() {
            "stable" => Some(UpdateChannel::Stable),
            "beta" => Some(UpdateChannel::Beta),
            _ => None,
        });
    let version = query
        .get("version")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());
    let force = query
        .get("force")
        .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"));

    match check_for_update_cached(&UpdateSource::default(), channel, version, force).await {
        Ok(result) => (StatusCode::OK, Json(result)).into_response(),
        Err(err) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({ "error": format!("Failed checking for updates: {err}") })),
        )
            .into_response(),
    }
}

async fn apply_update_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Option<Json<UpdateRequestBody>>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "unauthorized" })),
        )
            .into_response();
    }
    let eligibility = check_self_update_eligibility();
    if !eligibility.is_eligible() {
        return (
            StatusCode::CONFLICT,
            Json(json!({
                "error": eligibility
                    .reason_message()
                    .unwrap_or("Self-update is not enabled on this host."),
                "eligibility": eligibility,
            })),
        )
            .into_response();
    }
    let Some(target_triple) = release_target_triple() else {
        return (
            StatusCode::CONFLICT,
            Json(
                json!({ "error": "Prebuilt release binaries are not available for this target." }),
            ),
        )
            .into_response();
    };
    let Some(canonical) = resolve_live_executable_path() else {
        return (
            StatusCode::CONFLICT,
            Json(json!({
                "error": "Could not resolve live server executable on disk; restart redstart-server before updating."
            })),
        )
            .into_response();
    };
    let mut lock = match UpdateLockGuard::try_acquire_global() {
        Ok(guard) => guard,
        Err(err) => {
            return (
                StatusCode::CONFLICT,
                Json(json!({ "error": err.message() })),
            )
                .into_response();
        }
    };
    let req = body.map_or_default(|Json(b)| b);

    match perform_update_locked(
        &UpdateSource::default(),
        canonical,
        target_triple,
        req.channel,
        req.version.as_deref(),
        req.force,
    )
    .await
    {
        Ok(mut applied) => {
            if applied.updated {
                invalidate_update_check_cache();
                applied.restarting = true;
                if lock.latch_for_respawn() {
                    schedule_in_process_respawn();
                }
                (StatusCode::ACCEPTED, Json(applied)).into_response()
            } else {
                (StatusCode::OK, Json(applied)).into_response()
            }
        }
        Err(err) => {
            let msg = err.to_string();
            (StatusCode::BAD_GATEWAY, Json(json!({ "error": msg }))).into_response()
        }
    }
}

/// Applies a self-update on this host using the same global update gate and respawn schedule
/// as `POST /api/server/update`, returning `(updated, message)`.
pub(crate) async fn apply_self_update_for_fleet(
    channel: Option<UpdateChannel>,
) -> Result<(bool, String), String> {
    let eligibility = check_self_update_eligibility();
    if !eligibility.is_eligible() {
        return Err(eligibility
            .reason_message()
            .unwrap_or("Self-update is not enabled on this host.")
            .to_owned());
    }
    let Some(target_triple) = release_target_triple() else {
        return Err("Prebuilt release binaries are not available for this target.".to_owned());
    };
    let Some(canonical) = resolve_live_executable_path() else {
        return Err("Could not resolve live server executable on disk.".to_owned());
    };
    let mut lock = UpdateLockGuard::try_acquire_global().map_err(|e| e.message().to_owned())?;
    let applied = perform_update_locked(
        &UpdateSource::default(),
        canonical,
        target_triple,
        channel,
        None,
        false,
    )
    .await
    .map_err(|e| e.to_string())?;
    if applied.updated {
        if lock.latch_for_respawn() {
            schedule_in_process_respawn();
        }
        Ok((
            true,
            format!("Updating to v{} and restarting…", applied.to_version),
        ))
    } else {
        Ok((
            false,
            format!("Already up to date (v{}).", applied.from_version),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_gate_blocks_concurrent_calls_and_latches_permanently_on_respawn() {
        static TEST_GATE: UpdateGate = UpdateGate::new();
        let guard = TEST_GATE.try_acquire().expect("first acquire");
        assert_eq!(
            TEST_GATE.try_acquire().err(),
            Some(UpdateLockError::AlreadyInProgress)
        );
        drop(guard);

        let mut latched = TEST_GATE.try_acquire().expect("re-acquire after drop");
        assert!(latched.latch_for_respawn());
        assert!(!latched.latch_for_respawn());
        drop(latched);

        assert_eq!(
            TEST_GATE.try_acquire().err(),
            Some(UpdateLockError::AlreadyRestarting)
        );
    }

    #[test]
    fn windows_relaunch_script_waits_for_pid_uses_system32_and_has_startup_fallback() {
        let script = crate::self_update_swap::build_windows_relaunch_script(4242);
        assert!(script.contains("Wait-Process -Id 4242 -Timeout 20"));
        assert!(script.contains(r"System32\schtasks.exe"));
        assert!(script.contains(r"System32\WindowsPowerShell\v1.0\powershell.exe"));
        assert!(script.contains(r"redstart\start-redstart-server.ps1"));
        assert!(script.contains("Test-Path -LiteralPath $ln -PathType Leaf"));
        assert!(script.contains(r#"($ln -notmatch '["\r\n]')"#));
        assert!(script.contains(r#"'-File',('"' + $ln + '"')"#));
        assert!(!script.contains("'-File',$ln)"));
        assert!(!script.contains("ping"));
    }
}
