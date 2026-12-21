use redstart_core::{CoreRailNodeKind, CoreRailTrackKind, core_parse_agent_hub_json};
use redstart_protocol::agent_hub::{AgentHubNodeInput, build_agent_hub_snapshot};
use serde_json::Value;

#[test]
fn core_parses_golden_agent_hub_snapshot_with_semantic_rail_and_telemetry() {
    let raw = include_str!("../../redstart-protocol/tests/fixtures/agent_hub_golden.json");
    let fixture: Value = serde_json::from_str(raw).expect("parse fixture");
    let generated_at_ms = fixture["generated_at_ms"].as_i64().expect("ts");
    let inputs: Vec<AgentHubNodeInput> =
        serde_json::from_value(fixture["inputs"].clone()).expect("inputs");
    let snap = build_agent_hub_snapshot(inputs, generated_at_ms);
    let json = serde_json::to_string(&snap).expect("serialize snapshot");

    let parsed = core_parse_agent_hub_json(&json).expect("core_parse_agent_hub_json");
    assert_eq!(parsed.counts.total, 6);
    assert_eq!(parsed.counts.dag_runs, 3);
    assert_eq!(parsed.counts.forks, 2);
    assert_eq!(parsed.nodes.len(), 6);
    assert_eq!(parsed.nodes[0].rail.node.kind, CoreRailNodeKind::Root);
    assert!(
        parsed.nodes[0]
            .rail
            .tracks
            .iter()
            .any(|t| t.kind == CoreRailTrackKind::OutFork)
    );
    let tel = parsed.nodes[0].telemetry.as_ref().expect("telemetry");
    assert_eq!(
        tel.compact_label,
        "claude-sonnet-4 · 3 turns · 6.0k tok · 52 t/s · 8.4s · 6 tools"
    );
}
