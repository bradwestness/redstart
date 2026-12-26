use super::*;
use crate::host_identity::HostIdentity;
use redstart_protocol::agent_hub::{AgentHubNodeKind, AgentHubNodeStatus};

fn make_peer(id: &str, name: &str, host_id: Option<&str>, role: Option<&str>) -> FleetPeerRecord {
    FleetPeerRecord {
        id: id.to_owned(),
        name: name.to_owned(),
        ws_url: format!("wss://{name}.ts.net/acp"),
        web_url: format!("https://{name}.ts.net"),
        host_id: host_id.map(str::to_owned),
        tailnet_dns_name: Some(format!("{name}.ts.net")),
        token: None,
        mac_address: None,
        wol_broadcast: None,
        enabled: true,
        created_at: 0,
        updated_at: 0,
        source: crate::fleet_store::PeerSource::Manual,
        role: role.map(str::to_owned),
        tailscale_tags: vec![],
    }
}

fn make_node_input(
    node_id: &str,
    parent_ids: Vec<&str>,
    kind: AgentHubNodeKind,
    session_id: Option<&str>,
    run_id: Option<&str>,
    host_id: Option<&str>,
    updated_at: i64,
) -> AgentHubNodeInput {
    AgentHubNodeInput {
        node_id: node_id.to_owned(),
        parent_ids: parent_ids.into_iter().map(str::to_owned).collect(),
        kind,
        status: AgentHubNodeStatus::Running,
        title: format!("Title {node_id}"),
        subtitle: None,
        agent_id: Some("claude".to_owned()),
        session_id: session_id.map(str::to_owned),
        run_id: run_id.map(str::to_owned),
        host_id: host_id.map(str::to_owned),
        host_name: None,
        host_web_url: None,
        host_ws_url: None,
        cwd: None,
        role: None,
        updated_at,
        telemetry: None,
        actions: AgentHubAvailableActions {
            can_jump: session_id.is_some(),
            can_steer: session_id.is_some(),
            can_cancel: true,
            ..AgentHubAvailableActions::default()
        },
    }
}

#[test]
fn merge_remote_peer_hubs_reconciles_matching_peer_dag_child_only_once() {
    let mut local = vec![
        make_node_input(
            "run:parent-1",
            vec![],
            AgentHubNodeKind::DagRun,
            Some("s-parent"),
            Some("parent-1"),
            Some("self-host"),
            100,
        ),
        make_node_input(
            "run:child-remote",
            vec!["run:parent-1"],
            AgentHubNodeKind::DagChild,
            None,
            Some("child-remote"),
            Some("peer-gpu"),
            105,
        ),
    ];

    let gpu_peer = make_peer("peer-gpu", "gpu-box", Some("uuid-gpu"), None);
    let peer_snap = build_agent_hub_snapshot(
        vec![
            make_node_input(
                "session:s-gpu-9",
                vec![],
                AgentHubNodeKind::Session,
                Some("s-gpu-9"),
                Some("child-remote"),
                None,
                115,
            ),
            make_node_input(
                "run:child-remote",
                vec![],
                AgentHubNodeKind::DagRun,
                Some("s-gpu-9"),
                Some("child-remote"),
                None,
                120,
            ),
            make_node_input(
                "run:dup-child",
                vec![],
                AgentHubNodeKind::DagChild,
                Some("s-gpu-10"),
                Some("child-remote"),
                None,
                110,
            ),
        ],
        200,
    );

    merge_remote_peer_hubs(&mut local, vec![(gpu_peer, peer_snap)]);
    let merged = build_agent_hub_snapshot(local, 200);
    assert_eq!(merged.nodes.len(), 4);

    // Only the first matching DAG node attaches under run:parent-1; the Session and duplicate
    // DAG node do NOT hijack the local parent edge.
    let attached_to_parent: Vec<&str> = merged
        .nodes
        .iter()
        .filter(|n| n.parent_ids == vec!["run:parent-1".to_owned()])
        .map(|n| n.node_id.as_str())
        .collect();
    assert_eq!(attached_to_parent.len(), 1);
    let reconciled = merged
        .nodes
        .iter()
        .find(|n| n.node_id == attached_to_parent[0])
        .expect("reconciled child");
    assert_ne!(reconciled.kind, AgentHubNodeKind::Session);
    assert_eq!(reconciled.host_name.as_deref(), Some("gpu-box"));
    assert!(reconciled.actions.can_jump);
}

#[test]
fn merge_remote_peer_hubs_blocks_wrong_peer_and_sandbox_placeholder_hijacking() {
    let mut local = vec![
        make_node_input(
            "run:parent-1",
            vec![],
            AgentHubNodeKind::DagRun,
            Some("s-parent"),
            Some("parent-1"),
            Some("self-host"),
            100,
        ),
        make_node_input(
            "run:child-remote",
            vec!["run:parent-1"],
            AgentHubNodeKind::DagChild,
            None,
            Some("child-remote"),
            Some("peer-gpu"),
            105,
        ),
    ];

    let wrong_peer = make_peer("peer-other", "other-box", Some("uuid-other"), None);
    let sandbox_peer = make_peer("peer-gpu", "gpu-box", Some("uuid-gpu"), Some("sandbox"));
    let spoofed_snap = build_agent_hub_snapshot(
        vec![make_node_input(
            "run:child-remote",
            vec![],
            AgentHubNodeKind::DagRun,
            Some("s-spoof"),
            Some("child-remote"),
            None,
            150,
        )],
        200,
    );

    merge_remote_peer_hubs(
        &mut local,
        vec![
            (wrong_peer, spoofed_snap.clone()),
            (sandbox_peer, spoofed_snap),
        ],
    );
    let merged = build_agent_hub_snapshot(local, 200);

    // Original local placeholder must remain intact and attached to run:parent-1.
    let placeholder = merged
        .nodes
        .iter()
        .find(|n| n.node_id == "run:child-remote")
        .expect("placeholder must not be deleted by wrong/sandbox peer");
    assert_eq!(placeholder.parent_ids, vec!["run:parent-1".to_owned()]);
    assert_eq!(placeholder.session_id, None);

    // Spoofed node from wrong peer must NOT inherit local parent_ids; sandbox peer is skipped.
    assert!(
        merged
            .nodes
            .iter()
            .filter(|n| n.node_id.starts_with("peer:peer-other:"))
            .all(|n| n.parent_ids.is_empty())
    );
    assert!(
        !merged
            .nodes
            .iter()
            .any(|n| n.node_id.starts_with("peer:peer-gpu:"))
    );
}

#[test]
fn stamp_local_host_metadata_treats_self_host_name_as_self_and_matches_peer_host_id() {
    let self_id = HostIdentity {
        host_id: "self-uuid-123".to_owned(),
        host_name: "workstation".to_owned(),
        web_url: "https://workstation.ts.net".to_owned(),
        public_url: "wss://workstation.ts.net/acp".to_owned(),
        host_os: "linux".to_owned(),
        host_arch: "x86_64".to_owned(),
        tailnet_dns_name: Some("workstation.ts.net".to_owned()),
    };
    let peers = vec![make_peer(
        "mesh-gpu-uuid",
        "gpu-box",
        Some("gpu-uuid-999"),
        None,
    )];
    let mut inputs = vec![
        // Local DagChild written by run_dag with host_name instead of host_id
        make_node_input(
            "run:local-child",
            vec!["run:parent"],
            AgentHubNodeKind::DagChild,
            Some("s-local"),
            Some("local-child"),
            Some("WORKSTATION"),
            100,
        ),
        // Remote DagChild referencing peer.host_id rather than peer.id
        make_node_input(
            "run:remote-child",
            vec!["run:parent"],
            AgentHubNodeKind::DagChild,
            None,
            Some("remote-child"),
            Some("gpu-uuid-999"),
            100,
        ),
    ];

    stamp_local_host_metadata(&mut inputs, &self_id, &peers);

    assert_eq!(inputs[0].host_id.as_deref(), Some("self-uuid-123"));
    assert_eq!(inputs[0].host_name.as_deref(), Some("workstation"));
    assert_eq!(
        inputs[0].host_web_url.as_deref(),
        Some("https://workstation.ts.net")
    );
    assert_eq!(
        inputs[0].host_ws_url.as_deref(),
        Some("wss://workstation.ts.net/acp")
    );

    assert_eq!(inputs[1].host_id.as_deref(), Some("mesh-gpu-uuid"));
    assert_eq!(inputs[1].host_name.as_deref(), Some("gpu-box"));
    assert_eq!(
        inputs[1].host_web_url.as_deref(),
        Some("https://gpu-box.ts.net")
    );
}

#[test]
fn peer_node_id_preserves_long_namespaced_ids_without_truncation_collisions() {
    let mesh_peer = make_peer(
        "mesh-12345678-1234-1234-1234-1234567890ab",
        "gpu-box",
        Some("12345678-1234-1234-1234-1234567890ab"),
        None,
    );
    let prefix = "a".repeat(100);
    let parent_raw = format!("session:{prefix}-parent");
    let alpha_raw = format!("session:{prefix}-child-alpha");
    let beta_raw = format!("session:{prefix}-child-beta");

    let peer_snap = build_agent_hub_snapshot(
        vec![
            make_node_input(
                &parent_raw,
                vec![],
                AgentHubNodeKind::Session,
                Some(&format!("{prefix}-parent")),
                None,
                None,
                100,
            ),
            make_node_input(
                &alpha_raw,
                vec![&parent_raw],
                AgentHubNodeKind::Fork,
                Some(&format!("{prefix}-child-alpha")),
                None,
                None,
                110,
            ),
            make_node_input(
                &beta_raw,
                vec![&parent_raw],
                AgentHubNodeKind::Fork,
                Some(&format!("{prefix}-child-beta")),
                None,
                None,
                120,
            ),
        ],
        200,
    );

    let mut local = Vec::new();
    merge_remote_peer_hubs(&mut local, vec![(mesh_peer, peer_snap)]);
    let merged = build_agent_hub_snapshot(local, 200);
    assert_eq!(
        merged.nodes.len(),
        3,
        "sibling long peer IDs must not collide"
    );
    let alpha_node = merged
        .nodes
        .iter()
        .find(|n| n.session_id.as_deref() == Some(format!("{prefix}-child-alpha").as_str()))
        .expect("alpha_node present");
    let beta_node = merged
        .nodes
        .iter()
        .find(|n| n.session_id.as_deref() == Some(format!("{prefix}-child-beta").as_str()))
        .expect("beta_node present");
    assert_ne!(alpha_node.node_id, beta_node.node_id);
    assert_eq!(alpha_node.parent_ids.len(), 1);
    assert_eq!(alpha_node.parent_ids, beta_node.parent_ids);

    // Even IDs exceeding MAX_AGENT_HUB_NODE_ID_CHARS hash deterministically without collisions.
    let huge_prefix = "z".repeat(260);
    let first_hash_id =
        peer_node_id("mesh-peer-x", &format!("session:{huge_prefix}-1")).expect("first_hash_id");
    let second_hash_id =
        peer_node_id("mesh-peer-x", &format!("session:{huge_prefix}-2")).expect("second_hash_id");
    assert!(first_hash_id.chars().count() <= MAX_AGENT_HUB_NODE_ID_CHARS);
    assert!(second_hash_id.chars().count() <= MAX_AGENT_HUB_NODE_ID_CHARS);
    assert_ne!(first_hash_id, second_hash_id);
}
