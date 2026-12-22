use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

use redstart_protocol::PairingUri;
use tokio::sync::{OnceCell, broadcast};
use tracing::error;

use crate::db::ServerDb;
use crate::prompt_queue::PromptQueueHandle;
use crate::registry::AgentRegistry;
use crate::scheduler::SchedulerHandle;

/// Shared application state for the HTTP/WebSocket server.
#[derive(Clone)]
pub struct AppState {
    pub registry: AgentRegistry,
    pub token: Option<Arc<String>>,
    pub connected_clients: Arc<AtomicUsize>,
    pub pairing: Option<PairingUri>,
}

#[derive(Clone)]
pub(crate) struct RouterState {
    pub(crate) app: AppState,
    pub(crate) phone_action_tx: broadcast::Sender<String>,
    pub(crate) db: Arc<OnceCell<ServerDb>>,
    pub(crate) indexer: crate::indexer::IndexerHandle,
    pub(crate) session_loads: crate::session_replay::SessionLoadCoordinator,
    pub(crate) scheduler: SchedulerHandle,
    pub(crate) prompt_queue: PromptQueueHandle,
    pub(crate) host_metrics: crate::host_metrics::HostMetricsHistory,
    pub(crate) pending_ops: crate::mcp_ops::PendingHumanOpsStore,
    pub(crate) pending_oauth: crate::mcp_hub_oauth::PendingOAuthStore,
    pub(crate) ctx_tokens: crate::mcp_context_tokens::McpContextTokenStore,
    pub(crate) runs: crate::run_coord::DurableRunCoordinator,
    pub(crate) waits: crate::run_waits::DurableWaitCoordinator,
    pub(crate) _watcher: crate::mcp_watch::ThresholdWatcherHandle,
    pub(crate) _maintenance: crate::db_maintenance::MaintenanceHandle,
    pub(crate) tailscale_auth: crate::auth::TailscaleAuthConfig,
    pub(crate) mesh: crate::mesh_registry::MeshRegistry,
    pub(crate) manifest_repos: crate::host_manifest::ManifestRepoCache,
    pub(crate) handoff_drafts: crate::fleet_teleport_client::HandoffDraftStore,
    pub(crate) matrix_runs: crate::fleet_matrix::MatrixRunStore,
    pub(crate) remote_tunnels: crate::remote_tunnel_host::RemoteTunnelHostRegistry,
    pub(crate) pty_registry: crate::pty_registry::PtySessionRegistry,
    pub(crate) lsp: Arc<crate::lsp_manager::LspManager>,
    pub(crate) vdisplay: Arc<crate::vdisplay_manager::VirtualDisplayManager>,
    pub(crate) _mesh_refresh: std::sync::Arc<crate::mesh_registry::MeshRefreshHandle>,
}

impl RouterState {
    pub(crate) async fn db(&self) -> Option<&ServerDb> {
        get_or_init_db(&self.db).await
    }
}

pub(crate) async fn get_or_init_db(cell: &OnceCell<ServerDb>) -> Option<&ServerDb> {
    get_or_init_db_at(cell, &ServerDb::default_path()).await
}

async fn get_or_init_db_at<'a>(
    cell: &'a OnceCell<ServerDb>,
    path: &std::path::Path,
) -> Option<&'a ServerDb> {
    cell.get_or_try_init(|| async {
        match ServerDb::open(path).await {
            Ok(db) => Ok(db),
            Err(err) => {
                error!(
                    path = %path.display(),
                    error = %err,
                    "Failed opening persistent SQLite DB; leaving DB uninitialized for retry"
                );
                Err(err)
            }
        }
    })
    .await
    .ok()
}

pub(crate) fn init_router_state(
    state: AppState,
    db_override: Option<ServerDb>,
    uploads_dir: Option<PathBuf>,
) -> RouterState {
    init_router_state_with_auth(
        state,
        db_override,
        uploads_dir,
        crate::auth::TailscaleAuthConfig::default(),
        false,
    )
}

pub(crate) fn init_router_state_with_auth(
    state: AppState,
    db_override: Option<ServerDb>,
    uploads_dir: Option<PathBuf>,
    tailscale_auth: crate::auth::TailscaleAuthConfig,
    start_mesh_refresh: bool,
) -> RouterState {
    init_router_state_with_lsp(
        state,
        db_override,
        uploads_dir,
        tailscale_auth,
        start_mesh_refresh,
        Arc::new(crate::lsp_manager::LspManager::new()),
    )
}

pub(crate) fn init_router_state_with_lsp(
    state: AppState,
    db_override: Option<ServerDb>,
    uploads_dir: Option<PathBuf>,
    tailscale_auth: crate::auth::TailscaleAuthConfig,
    start_mesh_refresh: bool,
    lsp: Arc<crate::lsp_manager::LspManager>,
) -> RouterState {
    init_router_state_full(
        state,
        db_override,
        uploads_dir,
        tailscale_auth,
        start_mesh_refresh,
        lsp,
        crate::vdisplay_manager::VirtualDisplayManager::new(false),
    )
}

pub(crate) fn init_router_state_full(
    state: AppState,
    db_override: Option<ServerDb>,
    uploads_dir: Option<PathBuf>,
    tailscale_auth: crate::auth::TailscaleAuthConfig,
    start_mesh_refresh: bool,
    lsp: Arc<crate::lsp_manager::LspManager>,
    vdisplay: Arc<crate::vdisplay_manager::VirtualDisplayManager>,
) -> RouterState {
    let (phone_action_tx, _) = broadcast::channel::<String>(256);
    vdisplay.attach_phone_action(phone_action_tx.clone());
    let db = Arc::new(OnceCell::new_with(db_override));
    let queue_wake = Arc::new(tokio::sync::Notify::new());
    let push = crate::push_dispatch::PushDispatcher::spawn(Arc::clone(&db), &phone_action_tx);
    let ctx_tokens = crate::mcp_context_tokens::McpContextTokenStore::default();
    let runs = crate::run_coord::DurableRunCoordinator::new(
        Arc::clone(&db),
        state.registry.clone(),
        phone_action_tx.clone(),
        push.clone(),
    )
    .with_ctx_tokens(ctx_tokens.clone());
    runs.spawn_boot_reconciliation();
    let indexer_tx = crate::indexer::spawn_indexer_with_runtime(
        Arc::clone(&db),
        phone_action_tx.clone(),
        Some(Arc::clone(&queue_wake)),
        Some(push.clone()),
        Some(runs.clone()),
    );
    state.registry.attach_indexer(&indexer_tx);
    state.registry.attach_phone_action(&phone_action_tx);
    state.registry.attach_push_dispatcher(&push);
    state.registry.attach_ctx_tokens(&ctx_tokens);
    let scheduler =
        SchedulerHandle::spawn(state.registry.clone(), phone_action_tx.clone(), db.clone());
    let prompt_queue = PromptQueueHandle::spawn_with_wake(
        state.registry.clone(),
        phone_action_tx.clone(),
        db.clone(),
        queue_wake,
    );
    let (handback_tx, handback_rx) = tokio::sync::mpsc::channel(64);
    vdisplay.attach_handback_tx(handback_tx);
    crate::vdisplay_handback::spawn_handback_dispatcher(
        handback_rx,
        Arc::clone(&db),
        state.registry.clone(),
        phone_action_tx.clone(),
        prompt_queue.clone(),
    );
    let waits = crate::run_waits::DurableWaitCoordinator::spawn(
        Arc::clone(&db),
        state.registry.clone(),
        phone_action_tx.clone(),
        push.clone(),
        runs.clone(),
        Arc::clone(&state.connected_clients),
        ctx_tokens.clone(),
    );
    let host_metrics = crate::host_metrics::HostMetricsHistory::spawn();
    let watcher = crate::mcp_watch::ThresholdWatcherHandle::spawn(
        state.registry.clone(),
        phone_action_tx.clone(),
        db.clone(),
        host_metrics.clone(),
        Some(waits.clone()),
    );
    let maintenance = crate::db_maintenance::MaintenanceHandle::spawn(
        db.clone(),
        state.registry.clone(),
        uploads_dir,
        crate::db_maintenance::RetentionPolicy::from_env(),
    );
    let mesh = crate::mesh_registry::MeshRegistry::new(tailscale_auth.clone());
    let mesh_refresh = if start_mesh_refresh {
        mesh.start_background_refresh(Arc::clone(&db))
    } else {
        crate::mesh_registry::MeshRefreshHandle::inert()
    };
    let pty_registry = crate::pty_registry::PtySessionRegistry::new();
    RouterState {
        app: state,
        phone_action_tx,
        db,
        indexer: indexer_tx,
        session_loads: crate::session_replay::SessionLoadCoordinator::default(),
        scheduler,
        prompt_queue,
        host_metrics,
        pending_ops: crate::mcp_ops::PendingHumanOpsStore::default(),
        pending_oauth: crate::mcp_hub_oauth::PendingOAuthStore::default(),
        ctx_tokens,
        runs,
        waits,
        _watcher: watcher,
        _maintenance: maintenance,
        tailscale_auth,
        mesh,
        manifest_repos: crate::host_manifest::ManifestRepoCache::default(),
        handoff_drafts: crate::fleet_teleport_client::HandoffDraftStore::default(),
        matrix_runs: crate::fleet_matrix::MatrixRunStore::default(),
        remote_tunnels: crate::remote_tunnel_host::RemoteTunnelHostRegistry::default(),
        pty_registry,
        lsp,
        vdisplay,
        _mesh_refresh: Arc::new(mesh_refresh),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn failed_persistent_db_open_does_not_latch_in_memory_and_allows_retry() {
        let cell: OnceCell<ServerDb> = OnceCell::new();
        let tmp = std::env::temp_dir().join(format!(
            "redstart-db-retry-test-{}-{}",
            std::process::id(),
            crate::db_attention::now_epoch_millis()
        ));
        std::fs::write(&tmp, b"not-a-directory").expect("create blocking file");
        let bad_path = tmp.join("redstart.db");
        assert!(
            get_or_init_db_at(&cell, &bad_path).await.is_none(),
            "failed persistent DB open must return None rather than latching an ephemeral DB"
        );
        assert!(
            cell.get().is_none(),
            "OnceCell must remain uninitialized after failed open"
        );

        let _ = std::fs::remove_file(&tmp);
        let good_dir = tmp.with_extension("dir");
        let good_path = good_dir.join("redstart.db");
        let db = get_or_init_db_at(&cell, &good_path)
            .await
            .expect("retry against valid persistent path must succeed");
        db.upsert_meta("s-persist", None, None, Some("Real DB"), None)
            .await
            .expect("write succeeds");
        assert!(cell.get().is_some());
        let _ = std::fs::remove_dir_all(&good_dir);
    }
}
