use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

use redstart_protocol::PairingUri;
use tokio::sync::{OnceCell, broadcast};
use tracing::warn;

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
    pub(crate) _mesh_refresh: std::sync::Arc<crate::mesh_registry::MeshRefreshHandle>,
}

impl RouterState {
    pub(crate) async fn db(&self) -> Option<&ServerDb> {
        get_or_init_db(&self.db).await
    }
}

pub(crate) async fn get_or_init_db(cell: &OnceCell<ServerDb>) -> Option<&ServerDb> {
    cell.get_or_try_init(|| async {
        let path = ServerDb::default_path();
        match ServerDb::open(&path).await {
            Ok(db) => Ok(db),
            Err(err) => {
                warn!(error = %err, "Failed opening persistent SQLite DB; falling back to in-memory");
                ServerDb::open_in_memory().await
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
    let (phone_action_tx, _) = broadcast::channel::<String>(256);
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
        _mesh_refresh: Arc::new(mesh_refresh),
    }
}
