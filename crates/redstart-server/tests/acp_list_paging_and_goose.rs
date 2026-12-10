//! Regression tests from the live cross-host ACP audit: `codex-acp` 2.x pages `session/list`
//! via `nextCursor`, and Goose 1.6x tags internal sessions with `_meta.sessionType`.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt as _;
use redstart_server::agent::AgentHandle;
use redstart_server::db::ServerDb;
use redstart_server::registry::AgentRegistry;
use redstart_server::server::{AppState, build_router_with_db};
use serde_json::Value;
use tower::ServiceExt as _;

/// Mock agent that pages `session/list` (page 2 repeats its own cursor to prove cycle guarding)
/// and mixes Goose `sessionType` values.
const PAGED_MOCK: &str = r#"
import sys, json
calls = []
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    mid = msg.get("id")
    method = msg.get("method", "")
    params = msg.get("params") or {}
    if method == "initialize":
        result = {"protocolVersion": 1, "agentCapabilities": {"loadSession": True, "sessionCapabilities": {"list": {}}}}
    elif method == "session/list":
        cursor = params.get("cursor")
        calls.append(cursor)
        def s(sid, ts, stype=None):
            item = {"sessionId": sid, "title": sid, "cwd": "/tmp", "updatedAt": ts}
            if stype:
                item["_meta"] = {"sessionType": stype, "messageCount": 3}
            return item
        if cursor is None:
            result = {"sessions": [s("p1-a", "2026-12-10T10:00:00Z", "user"), s("p1-sub", "2026-12-10T09:59:00Z", "sub_agent")], "nextCursor": "page-2"}
        elif cursor == "page-2":
            result = {"sessions": [s("p2-sched", "2026-12-09T10:00:00Z", "scheduled"), s("p2-hidden", "2026-12-09T09:00:00Z", "hidden"), s("p2-term", "2026-12-08T10:00:00Z", "terminal")], "nextCursor": "page-3"}
        elif cursor == "page-3":
            result = {"sessions": [s("p3-old", "2026-12-01T10:00:00Z")], "nextCursor": "page-3"}
        else:
            result = {"sessions": [s("unexpected-" + str(cursor), "2026-01-01T00:00:00Z")]}
    else:
        result = {}
    print(json.dumps({"jsonrpc": "2.0", "id": mid, "result": result}), flush=True)
"#;

/// Mock agent whose first page advertises `nextCursor` but never answers the cursor request
/// (a stalled codex-acp page), to prove the catalog paging budget is a real total cap.
const STALLED_PAGE_MOCK: &str = r#"
import sys, json
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    mid = msg.get("id")
    method = msg.get("method", "")
    params = msg.get("params") or {}
    if method == "session/list" and params.get("cursor"):
        continue
    if method == "initialize":
        result = {"protocolVersion": 1, "agentCapabilities": {"sessionCapabilities": {"list": {}}}}
    elif method == "session/list":
        result = {"sessions": [{"sessionId": "first-page", "title": "t", "cwd": "/tmp", "updatedAt": "2026-12-10T10:00:00Z"}], "nextCursor": "stalls"}
    else:
        result = {}
    print(json.dumps({"jsonrpc": "2.0", "id": mid, "result": result}), flush=True)
"#;

async fn catalog_session_ids(agent_id: &str, label: &str, mock: &str) -> Vec<String> {
    let agent = AgentHandle::spawn(
        "python3".to_owned(),
        vec!["-u".to_owned(), "-c".to_owned(), mock.to_owned()],
        None,
    );
    let state = AppState {
        registry: AgentRegistry::single(agent_id, label.to_owned(), agent),
        token: None,
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };
    let db = ServerDb::open_in_memory().await.expect("db");
    let router = build_router_with_db(state, db);

    let mut req = Request::builder()
        .uri(format!("/api/sessions?agent={agent_id}"))
        .body(Body::empty())
        .expect("request");
    req.extensions_mut()
        .insert(ConnectInfo(SocketAddr::from((Ipv4Addr::LOCALHOST, 40_000))));
    let resp = router.oneshot(req).await.expect("response");
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = resp.into_body().collect().await.expect("body").to_bytes();
    let body: Value = serde_json::from_slice(&bytes).expect("json");
    body["sessions"]
        .as_array()
        .expect("sessions array")
        .iter()
        .filter_map(|s| s["session_id"].as_str().map(str::to_owned))
        .collect()
}

#[tokio::test]
async fn catalog_follows_next_cursor_with_cycle_guard_and_hides_goose_internal_sessions() {
    let ids = catalog_session_ids("goose", "Goose", PAGED_MOCK).await;
    assert_eq!(
        ids,
        ["p1-a", "p2-sched", "p2-term", "p3-old"],
        "must follow nextCursor across pages, stop on a repeated cursor, and hide Goose sub_agent/hidden sessions"
    );
}

#[tokio::test]
async fn stalled_follow_up_page_is_cut_off_by_the_total_paging_budget() {
    let started = Instant::now();
    let ids = catalog_session_ids("codex", "Codex", STALLED_PAGE_MOCK).await;
    let elapsed = started.elapsed();
    assert_eq!(
        ids,
        ["first-page"],
        "partial first-page results still render"
    );
    // The paging budget (2.5 s) is far below the 10 s per-RPC catalog timeout; before the fix a
    // stalled follow-up page waited the full 10 s on top of page 1.
    assert!(
        elapsed < Duration::from_secs(8),
        "stalled follow-up page must be clamped to the remaining budget (took {elapsed:?})"
    );
}

#[test]
fn teleport_and_matrix_tool_schemas_advertise_cwd_for_non_repo_sessions() {
    for tool in redstart_server::fleet_matrix_types::teleport_and_matrix_tool_definitions() {
        let name = tool["name"].as_str().unwrap_or_default().to_owned();
        assert!(
            tool["inputSchema"]["properties"]["cwd"].is_object(),
            "{name} must advertise an optional `cwd` repo path"
        );
    }
}
