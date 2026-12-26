use redstart_protocol::agent_hub::{
    AgentHubAvailableActions, AgentHubCounts, AgentHubFilter, AgentHubNodeInput, AgentHubNodeKind,
    AgentHubNodeStatus, AgentHubRailNodeKind, AgentHubRailTrackKind, MAX_AGENT_HUB_LANES,
    agent_display_label, build_agent_hub_snapshot, filter_agent_hub_snapshot,
    format_duration_compact, format_telemetry_compact, sanitize_hub_text,
};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
struct GoldenFixture {
    generated_at_ms: i64,
    inputs: Vec<AgentHubNodeInput>,
    expected_order: Vec<String>,
    expected_counts: AgentHubCounts,
    expected_min_lanes: usize,
}

#[test]
fn agent_hub_golden_fixture_matches_topology_counts_and_rails() {
    let raw = include_str!("fixtures/agent_hub_golden.json");
    let fixture: GoldenFixture = serde_json::from_str(raw).expect("parse agent_hub_golden.json");

    let snap = build_agent_hub_snapshot(fixture.inputs, fixture.generated_at_ms);
    let actual_order: Vec<String> = snap.nodes.iter().map(|n| n.node_id.clone()).collect();
    assert_eq!(actual_order, fixture.expected_order);
    assert_eq!(snap.counts, fixture.expected_counts);
    assert!(snap.nodes[0].rail.lanes >= fixture.expected_min_lanes);
    assert_eq!(snap.nodes[0].rail.node.kind, AgentHubRailNodeKind::Root);
    assert!(
        snap.nodes[0]
            .rail
            .tracks
            .iter()
            .any(|t| t.kind == AgentHubRailTrackKind::OutFork),
        "root with two forks should emit OutFork track"
    );

    // Filtering by DAG retains ancestor context while keeping full snapshot counts.
    let dag_only = filter_agent_hub_snapshot(&snap, AgentHubFilter::Dag);
    assert_eq!(dag_only.counts, fixture.expected_counts);
    let dag_ids: Vec<&str> = dag_only.nodes.iter().map(|n| n.node_id.as_str()).collect();
    assert!(dag_ids.contains(&"run:dag-parent"));
    assert!(dag_ids.contains(&"session:root-1"));
    assert!(!dag_ids.contains(&"session:fork-b"));

    // Telemetry compact summary formats deterministically.
    let tel = snap.nodes[0].telemetry.as_ref().expect("root telemetry");
    assert_eq!(
        format_telemetry_compact(tel),
        "claude-sonnet-4 · 3 turns · 6.0k tok · 52 t/s · 8.4s · 6 tools"
    );
    assert_eq!(format_duration_compact(3_200), "3.2s");
    assert_eq!(format_duration_compact(45_000), "45s");
    assert_eq!(format_duration_compact(59_600), "1m");
    assert_eq!(format_duration_compact(751_000), "12m 31s");
    assert_eq!(format_duration_compact(3_599_600), "1h");
    assert_eq!(format_duration_compact(180_620_000), "50h 10m");
    assert!(
        format_duration_compact(u64::MAX).ends_with('m')
            || format_duration_compact(u64::MAX).ends_with('h')
    );
    assert!(
        format_duration_compact(u64::MAX - 499).ends_with('m')
            || format_duration_compact(u64::MAX - 499).ends_with('h')
    );
    assert_eq!(agent_display_label("agy"), "Antigravity");
    assert_eq!(agent_display_label("qwen"), "Qwen Code");
    assert_eq!(
        agent_display_label("remote_mac_claude-code_deadbeef"),
        "Claude Code"
    );
    assert_eq!(agent_display_label("custom-agent"), "custom-agent");
}

#[test]
fn agent_hub_breaks_cycles_and_sanitizes_control_and_bidi_chars() {
    let inputs = vec![
        AgentHubNodeInput {
            node_id: "n1".to_owned(),
            parent_ids: vec!["n2".to_owned()],
            kind: AgentHubNodeKind::Session,
            status: AgentHubNodeStatus::Idle,
            title: "  Hello \u{202e}\x07 World  ".to_owned(),
            subtitle: None,
            agent_id: Some("omp".to_owned()),
            session_id: Some("n1".to_owned()),
            run_id: None,
            host_id: None,
            host_name: None,
            host_web_url: None,
            host_ws_url: None,
            cwd: None,
            role: None,
            updated_at: 10,
            telemetry: None,
            actions: AgentHubAvailableActions::default(),
        },
        AgentHubNodeInput {
            node_id: "n2".to_owned(),
            parent_ids: vec!["n1".to_owned()],
            kind: AgentHubNodeKind::Fork,
            status: AgentHubNodeStatus::ActiveTurn,
            title: "Cycle Child".to_owned(),
            subtitle: None,
            agent_id: Some("omp".to_owned()),
            session_id: Some("n2".to_owned()),
            run_id: None,
            host_id: None,
            host_name: None,
            host_web_url: None,
            host_ws_url: None,
            cwd: None,
            role: None,
            updated_at: 20,
            telemetry: None,
            actions: AgentHubAvailableActions::default(),
        },
    ];
    let snap = build_agent_hub_snapshot(inputs, 42);
    assert_eq!(snap.nodes.len(), 2);
    assert_eq!(
        sanitize_hub_text("  Hello \u{202e}\x07 World  ", 64).as_deref(),
        Some("Hello World")
    );
    let n1 = snap
        .nodes
        .iter()
        .find(|n| n.node_id == "n1")
        .expect("n1 present");
    assert_eq!(n1.title, "Hello World");
}

fn make_dag_node(
    id: &str,
    parents: &[&str],
    kind: AgentHubNodeKind,
    status: AgentHubNodeStatus,
    updated_at: i64,
) -> AgentHubNodeInput {
    AgentHubNodeInput {
        node_id: id.to_owned(),
        parent_ids: parents.iter().map(|&p| p.to_owned()).collect(),
        kind,
        status,
        title: format!("Node {id}"),
        subtitle: None,
        agent_id: Some("agy".to_owned()),
        session_id: None,
        run_id: Some(id.to_owned()),
        host_id: None,
        host_name: None,
        host_web_url: None,
        host_ws_url: None,
        cwd: None,
        role: None,
        updated_at,
        telemetry: None,
        actions: AgentHubAvailableActions::default(),
    }
}

#[test]
fn agent_hub_diamond_dag_orders_topologically_preserves_join_edges_and_emits_merge() {
    let inputs = vec![
        make_dag_node(
            "A",
            &[],
            AgentHubNodeKind::DagRun,
            AgentHubNodeStatus::Running,
            100,
        ),
        make_dag_node(
            "B",
            &["A"],
            AgentHubNodeKind::DagChild,
            AgentHubNodeStatus::Running,
            300,
        ),
        make_dag_node(
            "C",
            &["A"],
            AgentHubNodeKind::DagChild,
            AgentHubNodeStatus::Running,
            200,
        ),
        make_dag_node(
            "D",
            &["B", "C"],
            AgentHubNodeKind::DagChild,
            AgentHubNodeStatus::Completed,
            400,
        ),
    ];

    let snap = build_agent_hub_snapshot(inputs, 1000);
    let order: Vec<&str> = snap.nodes.iter().map(|n| n.node_id.as_str()).collect();
    assert_eq!(order, vec!["A", "B", "C", "D"]);

    // Verify topological invariant: every parent precedes every child.
    for (idx, node) in snap.nodes.iter().enumerate() {
        for parent in &node.parent_ids {
            let p_idx = snap
                .nodes
                .iter()
                .position(|n| &n.node_id == parent)
                .expect("parent present");
            assert!(
                p_idx < idx,
                "parent {parent} (idx {p_idx}) must precede child {} (idx {idx})",
                node.node_id
            );
        }
    }

    let node_b = &snap.nodes[1];
    let node_c = &snap.nodes[2];
    let node_d = &snap.nodes[3];

    assert_eq!(node_b.rail.node.kind, AgentHubRailNodeKind::Commit);
    assert_eq!(node_c.rail.node.kind, AgentHubRailNodeKind::Commit);
    assert!(
        node_c
            .rail
            .tracks
            .iter()
            .any(|t| t.kind == AgentHubRailTrackKind::OutJoin && t.to_lane == node_d.rail.node.lane),
        "second parent C must emit OutJoin into join node D's lane"
    );
    assert_eq!(node_d.depth, 2);
    assert_eq!(node_d.rail.node.kind, AgentHubRailNodeKind::Merge);
    assert!(
        node_d.rail.tracks.iter().any(|t| matches!(
            t.kind,
            AgentHubRailTrackKind::InStraight | AgentHubRailTrackKind::InMerge
        )),
        "merge node D must have an incoming track"
    );
}

#[test]
fn agent_hub_wide_fanout_exceeding_max_lanes_preserves_tracks_without_overwriting_lane_9() {
    // 1. Single parent fanning out to 12 concurrent children (exceeds MAX_AGENT_HUB_LANES = 10).
    let mut inputs = vec![make_dag_node(
        "root",
        &[],
        AgentHubNodeKind::DagRun,
        AgentHubNodeStatus::Running,
        1000,
    )];
    for i in 1..=12 {
        inputs.push(make_dag_node(
            &format!("c{i:02}"),
            &["root"],
            AgentHubNodeKind::DagChild,
            AgentHubNodeStatus::Running,
            1000 - i,
        ));
    }

    let snap = build_agent_hub_snapshot(inputs, 2000);
    assert_eq!(snap.nodes.len(), 13);

    for node in &snap.nodes {
        assert_eq!(node.rail.lanes, MAX_AGENT_HUB_LANES);
        assert!(
            node.rail.node.lane < MAX_AGENT_HUB_LANES,
            "node {} visual lane {} must stay < {MAX_AGENT_HUB_LANES}",
            node.node_id,
            node.rail.node.lane
        );
        for track in &node.rail.tracks {
            assert!(track.from_lane < MAX_AGENT_HUB_LANES);
            assert!(track.to_lane < MAX_AGENT_HUB_LANES);
        }
    }

    // Every single child c01..c12 (especially c10, c11, c12 around the lane-9 boundary)
    // must keep its incoming track rather than being severed/overwritten.
    for node in &snap.nodes[1..] {
        let has_incoming = node.rail.tracks.iter().any(|t| {
            matches!(
                t.kind,
                AgentHubRailTrackKind::InStraight | AgentHubRailTrackKind::InMerge
            )
        });
        assert!(
            has_incoming,
            "child {} lost its incoming track when exceeding MAX_AGENT_HUB_LANES",
            node.node_id
        );
    }

    // c10 (logical lane 9) must still pass through the active overflow lanes (c11/c12) on lane 9.
    let c10 = snap
        .nodes
        .iter()
        .find(|n| n.node_id == "c10")
        .expect("c10 present");
    assert!(
        c10.rail
            .tracks
            .iter()
            .any(|t| t.kind == AgentHubRailTrackKind::PassThrough
                && t.from_lane == MAX_AGENT_HUB_LANES - 1),
        "c10 should preserve PassThrough on lane 9 for pending overflow children"
    );
}

#[test]
fn agent_hub_second_root_with_ten_occupied_lanes_preserves_lane_9_and_merges() {
    // Two roots feeding 10 shared join nodes: when the second root arrives, all 10 lanes
    // (0..10) are occupied by pending join targets, exercising allocate_lane's root path.
    let mut multi_root_inputs = vec![
        make_dag_node(
            "r1",
            &[],
            AgentHubNodeKind::DagRun,
            AgentHubNodeStatus::Running,
            2000,
        ),
        make_dag_node(
            "r2",
            &[],
            AgentHubNodeKind::DagRun,
            AgentHubNodeStatus::Running,
            1900,
        ),
    ];
    for i in 0..10 {
        multi_root_inputs.push(make_dag_node(
            &format!("j{i:02}"),
            &["r1", "r2"],
            AgentHubNodeKind::DagChild,
            AgentHubNodeStatus::Running,
            1800 - i,
        ));
    }

    let join_snap = build_agent_hub_snapshot(multi_root_inputs, 3000);
    assert_eq!(join_snap.nodes.len(), 12);
    assert_eq!(join_snap.nodes[0].node_id, "r1");
    assert_eq!(join_snap.nodes[1].node_id, "r2");

    let r2 = &join_snap.nodes[1];
    assert_eq!(r2.rail.node.kind, AgentHubRailNodeKind::Root);
    assert!(
        r2.rail
            .tracks
            .iter()
            .any(|t| t.kind == AgentHubRailTrackKind::PassThrough
                && t.from_lane == MAX_AGENT_HUB_LANES - 1),
        "r2 must not suppress PassThrough for occupied lane 9"
    );

    for join_node in &join_snap.nodes[2..] {
        assert_eq!(
            join_node.rail.node.kind,
            AgentHubRailNodeKind::Merge,
            "join node {} must classify as Merge",
            join_node.node_id
        );
        assert!(
            join_node.rail.tracks.iter().any(|t| {
                matches!(
                    t.kind,
                    AgentHubRailTrackKind::InStraight | AgentHubRailTrackKind::InMerge
                )
            }),
            "join node {} must retain its incoming track",
            join_node.node_id
        );
    }
}

#[test]
fn agent_hub_preserves_long_namespaced_peer_node_and_parent_ids_over_128_chars() {
    let prefix =
        "peer:mesh-12345678-1234-1234-1234-1234567890ab:session:".to_owned() + &"a".repeat(100);
    let root_id = format!("{prefix}-root");
    let child_a = format!("{prefix}-child-a");
    let child_b = format!("{prefix}-child-b");
    assert!(root_id.len() > 150);

    let snap = build_agent_hub_snapshot(
        vec![
            make_dag_node(
                &root_id,
                &[],
                AgentHubNodeKind::Session,
                AgentHubNodeStatus::Running,
                100,
            ),
            make_dag_node(
                &child_a,
                &[&root_id],
                AgentHubNodeKind::Fork,
                AgentHubNodeStatus::Running,
                110,
            ),
            make_dag_node(
                &child_b,
                &[&root_id],
                AgentHubNodeKind::Fork,
                AgentHubNodeStatus::Running,
                120,
            ),
        ],
        500,
    );

    assert_eq!(snap.nodes.len(), 3);
    let a = snap
        .nodes
        .iter()
        .find(|n| n.node_id == child_a)
        .expect("child_a retained");
    let b = snap
        .nodes
        .iter()
        .find(|n| n.node_id == child_b)
        .expect("child_b retained");
    assert_eq!(a.parent_ids, vec![root_id.clone()]);
    assert_eq!(b.parent_ids, vec![root_id]);
}
