use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::*;

fn local_spec(id: &str, label: &str) -> AgentSpec {
    AgentSpec {
        id: id.to_owned(),
        label: label.to_owned(),
        command: id.to_owned(),
        args: Vec::new(),
        cwd: None,
    }
}

fn remote_spec(host_id: &str, agent: &str) -> RemoteAgentSpec {
    RemoteAgentSpec {
        id: format!("remote:{host_id}:{agent}"),
        label: format!("{agent}@{host_id}"),
        peer: crate::fleet_store::FleetPeerRecord {
            id: host_id.to_owned(),
            host_id: Some(host_id.to_owned()),
            name: host_id.to_owned(),
            web_url: "http://127.0.0.1:9123/".to_owned(),
            ws_url: "ws://127.0.0.1:9123/acp".to_owned(),
            token: None,
            tailnet_dns_name: None,
            mac_address: None,
            wol_broadcast: None,
            role: None,
            enabled: true,
            source: crate::fleet_store::PeerSource::Manual,
            tailscale_tags: Vec::new(),
            created_at: 0,
            updated_at: 0,
        },
        remote_host_id: host_id.to_owned(),
        remote_host_name: host_id.to_owned(),
        remote_agent_id: agent.to_owned(),
        self_host_id: "self".to_owned(),
        self_host_name: "self".to_owned(),
        default_cwd: PathBuf::from("."),
    }
}

#[test]
fn commit_spawn_rejects_removed_remote_spec_and_deduplicates_race() {
    let (mut world, snap0) = AgentRegistryWorld::new(
        "agy".to_owned(),
        "h-agy",
        vec![local_spec("agy", "Antigravity")],
        None,
    );
    assert_eq!(snap0.rev, 1);

    let (snap1, pruned) = world
        .replace_remote_specs(vec![remote_spec("gpu", "qwen")], None)
        .expect("replace succeeds");
    assert_eq!(snap1.rev, 2);
    assert_eq!(pruned, [] as [&str; 0]);

    // Plan spawn for remote:gpu:qwen, then remove it before commit -> SpecRemoved.
    let plan = world.plan_spawn("remote:gpu:qwen", false);
    let SpawnPlan::SpawnRemote { hooks_rev, .. } = plan else {
        panic!("expected SpawnRemote");
    };
    let (snap2, pruned2) = world
        .replace_remote_specs(Vec::new(), None)
        .expect("replace succeeds");
    assert_eq!(snap2.rev, 3);
    assert_eq!(pruned2, [] as [&str; 0]);

    match world.commit_spawned_handle("remote:gpu:qwen", true, hooks_rev, "h-orphan") {
        CommitSpawnOutcome::SpecRemoved { discard_new } => assert_eq!(discard_new, "h-orphan"),
        _ => panic!("expected SpecRemoved when remote spec vanished mid-spawn"),
    }
    assert!(!world.handles.contains_key("remote:gpu:qwen"));

    // Re-add remote spec and simulate two concurrent spawns racing to commit.
    let _ = world.replace_remote_specs(vec![remote_spec("gpu", "qwen")], None);
    let _ = world.update_hooks(|_| {});
    match world.commit_spawned_handle("remote:gpu:qwen", true, hooks_rev, "h-win") {
        CommitSpawnOutcome::Inserted {
            handle,
            reapply_hooks,
            snapshot,
        } => {
            assert_eq!(handle, "h-win");
            assert!(
                reapply_hooks.is_some(),
                "hook attached mid-spawn must reapply"
            );
            assert_eq!(snapshot.get_running("remote:gpu:qwen"), Some("h-win"));
        }
        _ => panic!("expected Inserted"),
    }
    match world.commit_spawned_handle("remote:gpu:qwen", true, hooks_rev, "h-lose") {
        CommitSpawnOutcome::UseExisting {
            existing,
            discard_new,
        } => {
            assert_eq!(existing, "h-win");
            assert_eq!(discard_new, "h-lose");
        }
        _ => panic!("expected UseExisting on concurrent race"),
    }
}

#[test]
fn merge_online_remote_hosts_preserves_offline_enabled_and_prunes_removed_handles() {
    let (mut world, _) = AgentRegistryWorld::new(
        "agy".to_owned(),
        "h-agy",
        vec![local_spec("agy", "Antigravity")],
        None,
    );
    let _ = world.replace_remote_specs(
        vec![
            remote_spec("gpu-box", "qwen"),
            remote_spec("build-box", "codex"),
            remote_spec("retired-box", "claude"),
        ],
        None,
    );
    let _ = world.commit_spawned_handle("remote:gpu-box:qwen", true, 0, "h-gpu");
    let _ = world.commit_spawned_handle("remote:build-box:codex", true, 0, "h-codex");
    let _ = world.commit_spawned_handle("remote:retired-box:claude", true, 0, "h-claude");

    let refreshed = vec![remote_spec("build-box", "gemini")];
    let refreshed_ids = HashSet::from(["build-box".to_owned()]);
    let enabled_ids = HashSet::from(["gpu-box".to_owned(), "build-box".to_owned()]);

    let (changed, snap, mut removed) =
        world.merge_online_remote_hosts(refreshed, &refreshed_ids, &enabled_ids, None);
    assert!(changed);
    let snap = snap.expect("snapshot must publish on merge");
    removed.sort_unstable();
    assert_eq!(removed, vec!["h-claude", "h-codex"]);
    assert_eq!(snap.get_running("remote:gpu-box:qwen"), Some("h-gpu"));
    assert!(snap.get_running("remote:build-box:codex").is_none());
    assert!(snap.is_remote_agent("remote:build-box:gemini"));
    assert!(!snap.is_remote_agent("remote:retired-box:claude"));
    assert_eq!(snap.get_running("agy"), Some("h-agy"));
}

#[test]
fn local_only_spawn_plan_rejects_remote_agents() {
    let (mut world, _) = AgentRegistryWorld::new(
        "agy".to_owned(),
        "h-agy",
        vec![local_spec("agy", "Antigravity")],
        None,
    );
    let _ = world.replace_remote_specs(vec![remote_spec("gpu", "qwen")], None);
    assert!(matches!(
        world.plan_spawn("remote:gpu:qwen", true),
        SpawnPlan::NotFound
    ));
    let _ = world.commit_spawned_handle("remote:gpu:qwen", true, 0, "h-qwen");
    assert!(matches!(
        world.plan_spawn("remote:gpu:qwen", true),
        SpawnPlan::NotFound
    ));
    assert!(matches!(
        world.plan_spawn("remote:gpu:qwen", false),
        SpawnPlan::AlreadyRunning("h-qwen")
    ));
}

#[test]
fn discovery_window_stays_open_until_merge_commits_and_deduplicates_waiters() {
    let t0 = Instant::now();
    let ttl = Duration::from_secs(15);
    let (mut world, snap0) = AgentRegistryWorld::new(
        "agy".to_owned(),
        "h-agy",
        vec![local_spec("agy", "Antigravity")],
        Some(t0),
    );
    assert!(!world.needs_discovery(t0 + Duration::from_secs(5), false, ttl));
    let req_time = t0 + Duration::from_secs(16);
    // Checking `needs_discovery` does not prematurely stamp `last_discover`, so a concurrent
    // caller also sees `true` and waits behind `discovery_gate` until commit.
    assert!(world.needs_discovery(req_time, false, ttl));
    assert!(world.needs_discovery(req_time, false, ttl));
    assert!(world.needs_discovery_for_request(req_time, req_time, false, ttl));

    let commit_t1 = req_time + Duration::from_millis(50);
    // Duplicate local spec stamps `last_discover` without bumping snapshot rev.
    assert!(
        world
            .merge_discovered_specs(vec![local_spec("AGY", "Dup")], commit_t1)
            .is_none()
    );
    assert!(!world.needs_discovery_for_request(req_time, commit_t1, false, ttl));
    assert!(!world.needs_discovery_for_request(req_time, commit_t1, true, ttl));

    // A later forced or expired scan merges newly discovered specs and bumps rev atomically.
    let commit_t2 = commit_t1 + Duration::from_secs(16);
    assert!(world.needs_discovery(commit_t2, false, ttl));
    let snap1 = world
        .merge_discovered_specs(vec![local_spec("Codex", "Codex CLI")], commit_t2)
        .expect("new spec bumps snapshot");
    assert_eq!(snap1.rev, snap0.rev + 1);
    assert_eq!(snap1.label_for_agent("codex"), "Codex CLI");
}

#[test]
fn shutdown_all_drains_handles_and_rejects_in_flight_and_subsequent_spawns() {
    let (mut world, snap0) = AgentRegistryWorld::new(
        "agy".to_owned(),
        "h-agy",
        vec![
            local_spec("agy", "Antigravity"),
            local_spec("codex", "Codex"),
        ],
        None,
    );
    let SpawnPlan::SpawnLocal { hooks_rev, .. } = world.plan_spawn("codex", false) else {
        panic!("expected SpawnLocal before shutdown");
    };

    let (snap_down, drained) = world.shutdown_all();
    assert_eq!(drained, vec!["h-agy"]);
    assert!(snap_down.handles.is_empty());
    assert!(snap_down.rev > snap0.rev);

    // Concurrent in-flight spawn must be rejected and returned for immediate shutdown.
    match world.commit_spawned_handle("codex", false, hooks_rev, "h-codex-leaked") {
        CommitSpawnOutcome::SpecRemoved { discard_new } => {
            assert_eq!(discard_new, "h-codex-leaked");
        }
        _ => panic!("in-flight spawn must be discarded after shutdown_all"),
    }
    assert!(world.handles.is_empty());
    assert!(matches!(
        world.plan_spawn("agy", false),
        SpawnPlan::NotFound
    ));
    assert!(matches!(
        world.plan_spawn("codex", false),
        SpawnPlan::NotFound
    ));
    assert!(!world.needs_discovery(Instant::now(), true, Duration::from_secs(15)));
}

#[test]
fn merge_online_remote_hosts_prunes_disabled_peers_when_no_peer_online() {
    let (mut world, _) = AgentRegistryWorld::new(
        "agy".to_owned(),
        "h-agy",
        vec![local_spec("agy", "Antigravity")],
        None,
    );
    let _ = world.replace_remote_specs(vec![remote_spec("gpu-box", "qwen")], None);
    let _ = world.commit_spawned_handle("remote:gpu-box:qwen", true, 0, "h-gpu");

    // Disabled/deleted peer with zero online peers must still prune remote specs & handles.
    let empty = HashSet::new();
    let (changed, snap, removed) =
        world.merge_online_remote_hosts(Vec::new(), &empty, &empty, None);
    assert!(changed);
    let snap = snap.expect("pruning disabled peer must publish snapshot");
    assert_eq!(removed, vec!["h-gpu"]);
    assert!(snap.remote_specs.is_empty());
    assert!(snap.get_running("remote:gpu-box:qwen").is_none());

    // Subsequent empty merge with nothing to prune is a no-op (no rev bump).
    let (changed2, snap2, removed2) =
        world.merge_online_remote_hosts(Vec::new(), &empty, &empty, None);
    assert!(!changed2);
    assert!(snap2.is_none());
    assert_eq!(removed2, [] as [&str; 0]);
}

#[test]
fn stale_remote_sync_epoch_cannot_overwrite_newer_commit_or_resurrect_peer() {
    let (mut world, _) = AgentRegistryWorld::new(
        "agy".to_owned(),
        "h-agy",
        vec![local_spec("agy", "Antigravity")],
        None,
    );
    let ep_slow = world.begin_remote_sync();
    let ep_fast = world.begin_remote_sync();
    let gpu_set = HashSet::from(["gpu-box".to_owned()]);

    // Newer probe commits [gemini] and spawns a live handle.
    let (changed, snap, _) = world.merge_online_remote_hosts(
        vec![remote_spec("gpu-box", "gemini")],
        &gpu_set,
        &gpu_set,
        Some(ep_fast),
    );
    assert!(changed);
    assert!(snap.is_some());
    let _ = world.commit_spawned_handle("remote:gpu-box:gemini", true, 0, "h-gemini");

    // Older slow probe finishes with stale [codex] -> must be rejected without touching [gemini].
    let (stale_changed, stale_snap, stale_removed) = world.merge_online_remote_hosts(
        vec![remote_spec("gpu-box", "codex")],
        &gpu_set,
        &gpu_set,
        Some(ep_slow),
    );
    assert!(!stale_changed);
    assert!(stale_snap.is_none());
    assert_eq!(stale_removed, [] as [&str; 0]);
    assert_eq!(
        world.handles.get("remote:gpu-box:gemini"),
        Some(&"h-gemini")
    );
    assert!(
        world
            .replace_remote_specs(vec![remote_spec("gpu-box", "codex")], Some(ep_slow))
            .is_none()
    );
}

fn peer_rec(id: &str, host_id: Option<&str>, enabled: bool) -> crate::fleet_store::FleetPeerRecord {
    crate::fleet_store::FleetPeerRecord {
        id: id.to_owned(),
        name: id.to_owned(),
        web_url: "http://127.0.0.1:9123/".to_owned(),
        ws_url: "ws://127.0.0.1:9123/acp".to_owned(),
        host_id: host_id.map(str::to_owned),
        tailnet_dns_name: None,
        token: None,
        mac_address: None,
        wol_broadcast: None,
        enabled,
        created_at: 0,
        updated_at: 0,
        source: crate::fleet_store::PeerSource::Manual,
        role: None,
        tailscale_tags: Vec::new(),
    }
}

fn launch_host(
    host_id: &str,
    is_self: bool,
    online: bool,
    agent_id: &str,
) -> crate::fleet_sessions_types::LaunchHostInfo {
    crate::fleet_sessions_types::LaunchHostInfo {
        host_id: host_id.to_owned(),
        host_name: host_id.to_owned(),
        is_self,
        role: "host".to_owned(),
        os: "linux".to_owned(),
        arch: "x86_64".to_owned(),
        online,
        can_wake: false,
        web_url: "http://127.0.0.1:9123/".to_owned(),
        ws_url: "ws://127.0.0.1:9123/acp".to_owned(),
        default_cwd: None,
        agents: vec![crate::host_manifest::ManifestAgentSummary {
            id: agent_id.to_owned(),
            name: agent_id.to_owned(),
            running: true,
            is_default: true,
            remote_host_id: None,
            remote_host_name: None,
            remote_agent_id: None,
        }],
    }
}

#[tokio::test]
async fn sync_launch_hosts_prunes_disabled_peers_rejects_stale_epochs_and_shutdown_blocks_spawn() {
    use crate::registry::AgentRegistry;
    use crate::remote_agent_catalog::sync_remote_agents_from_launch_hosts;

    let handle = crate::agent::AgentHandle::spawn("true".to_owned(), Vec::new(), None);
    let registry = AgentRegistry::single("mock", "Mock", handle);
    let self_host = launch_host("self-host", true, true, "mock");

    // Blank host_id falls back to peer.id; disabled peers are ignored even if online in hosts.
    let peers = vec![
        peer_rec("gpu-box", Some("   "), true),
        peer_rec("muted-box", Some("muted-box"), false),
    ];
    let hosts = vec![
        self_host.clone(),
        launch_host("gpu-box", false, true, "codex"),
        launch_host("muted-box", false, true, "claude"),
    ];
    assert!(sync_remote_agents_from_launch_hosts(
        &registry, &peers, &self_host, &hosts, None
    ));
    let snap1 = registry.catalog_snapshot();
    assert_eq!(snap1.remote_specs.len(), 1);
    assert_eq!(snap1.remote_specs[0].remote_host_id, "gpu-box");
    assert_eq!(snap1.remote_specs[0].remote_agent_id, "codex");

    // Stale epoch must not overwrite a newer commit.
    let ep_slow = registry.begin_remote_sync();
    let ep_fast = registry.begin_remote_sync();
    let fast_hosts = vec![
        self_host.clone(),
        launch_host("gpu-box", false, true, "gemini"),
    ];
    assert!(sync_remote_agents_from_launch_hosts(
        &registry,
        &peers,
        &self_host,
        &fast_hosts,
        Some(ep_fast)
    ));
    assert!(!sync_remote_agents_from_launch_hosts(
        &registry,
        &peers,
        &self_host,
        &hosts,
        Some(ep_slow)
    ));
    assert_eq!(
        registry.catalog_snapshot().remote_specs[0].remote_agent_id,
        "gemini"
    );

    // Disabling/deleting gpu-box with zero online peers must still prune it.
    let disabled_peers = vec![peer_rec("gpu-box", Some("gpu-box"), false)];
    let only_self = vec![self_host.clone()];
    assert!(sync_remote_agents_from_launch_hosts(
        &registry,
        &disabled_peers,
        &self_host,
        &only_self,
        None
    ));
    let snap_pruned = registry.catalog_snapshot();
    assert!(snap_pruned.remote_specs.is_empty());

    // Calling again with nothing to prune returns false and does not bump rev.
    assert!(!sync_remote_agents_from_launch_hosts(
        &registry,
        &[],
        &self_host,
        &only_self,
        None
    ));
    assert_eq!(registry.catalog_snapshot().rev, snap_pruned.rev);

    // After shutdown_all, handles are drained and get_or_spawn returns None.
    registry.shutdown_all();
    assert!(registry.catalog_snapshot().handles.is_empty());
    assert!(registry.get_or_spawn("mock").is_none());
    assert!(registry.try_default_agent().is_none());
}

#[tokio::test]
async fn try_default_agent_and_prompt_queue_resolve_cleanly_after_shutdown() {
    use crate::prompt_queue::PromptQueueHandle;
    use crate::registry::AgentRegistry;

    let handle = crate::agent::AgentHandle::spawn("true".to_owned(), Vec::new(), None);
    let registry = AgentRegistry::single("mock", "Mock", handle);
    let (tx, _rx) = tokio::sync::broadcast::channel(8);
    let queue =
        PromptQueueHandle::spawn(registry.clone(), tx, Arc::new(tokio::sync::OnceCell::new()));

    assert!(registry.try_default_agent().is_some());
    assert!(queue.resolve_agent("").is_some());
    assert!(queue.resolve_agent("default").is_some());
    assert!(queue.resolve_agent("DEFAULT").is_some());
    assert!(queue.resolve_agent("mock").is_some());

    registry.shutdown_all();

    // Must return None cleanly after shutdown_all() instead of panicking in background tasks.
    assert!(registry.try_default_agent().is_none());
    assert!(queue.resolve_agent("").is_none());
    assert!(queue.resolve_agent("default").is_none());
    assert!(queue.resolve_agent("DEFAULT").is_none());
    assert!(queue.resolve_agent("mock").is_none());
}
