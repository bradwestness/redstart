use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

use redstart_protocol::PairingUri;
use redstart_server::db::ServerDb;
use redstart_server::db_types::UpsertScheduledTask;
use redstart_server::fleet_client::peer_endpoint_url;
use redstart_server::fleet_prefs_store::{SyncedPrefEntry, list_synced_prefs, upsert_synced_prefs};
use redstart_server::fleet_store::{
    FleetPeerPublic, FleetPeerRecord, MAX_FLEET_PEERS, UpsertFleetPeerRequest, list_fleet_peers,
    now_epoch_secs, upsert_fleet_peer,
};
use redstart_server::fleet_sync::{
    FleetSyncBundle, SyncedGlobalMemory, collect_local_sync_bundle, merge_remote_sync_bundle,
};
use redstart_server::host_bookmarks::{
    SavedHostBookmark, UpsertSavedHostRequest, delete_saved_host, list_saved_hosts,
    upsert_saved_host,
};
use redstart_server::registry::{AgentRegistry, AgentSpec};
use redstart_server::server::{AppState, build_router_with_db};
use serde_json::{Value, json};
use tokio::net::TcpListener;

async fn spawn_test_host(
    host_id: &str,
    host_name: &str,
    token: &str,
) -> (SocketAddr, ServerDb, tokio::task::JoinHandle<()>) {
    let db = ServerDb::open_in_memory().await.expect("in-memory db");
    let spec = AgentSpec {
        id: "claude".to_owned(),
        label: "Claude".to_owned(),
        command: "true".to_owned(),
        args: Vec::new(),
        cwd: None,
    };
    let registry = AgentRegistry::from_specs(vec![spec], false, None);
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local addr");
    let router = build_router_with_db(
        AppState {
            registry,
            token: Some(Arc::new(token.to_owned())),
            connected_clients: Arc::new(AtomicUsize::new(0)),
            pairing: Some(PairingUri {
                url: format!("ws://{addr}/ws"),
                name: Some(host_name.to_owned()),
                cwd: None,
                token: Some(token.to_owned()),
                host_id: Some(host_id.to_owned()),
            }),
        },
        db.clone(),
    );
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    (addr, db, handle)
}

#[tokio::test]
async fn fleet_peer_crud_redacts_tokens_and_supports_pairing_uri() {
    let db = ServerDb::open_in_memory().await.expect("db");
    let uri = "redstart://connect?url=wss%3A%2F%2Fgpu-rig.tail123.ts.net%3A8444%2Fws&name=GPU%20Rig&token=super-secret-tok&host_id=gpu-host-1";
    let saved = upsert_fleet_peer(
        db.pool(),
        &UpsertFleetPeerRequest {
            id: None,
            pairing_uri: Some(uri.to_owned()),
            name: None,
            url: None,
            token: None,
            clear_token: false,
            host_id: None,
            tailnet_dns_name: None,
            mac_address: Some("aa-bb-cc-dd-ee-ff".to_owned()),
            wol_broadcast: Some("192.168.1.255".to_owned()),
            enabled: Some(true),
        },
    )
    .await
    .expect("upsert via pairing uri");

    assert_eq!(saved.name, "GPU Rig");
    assert_eq!(saved.host_id.as_deref(), Some("gpu-host-1"));
    assert_eq!(saved.token.as_deref(), Some("super-secret-tok"));
    assert_eq!(saved.mac_address.as_deref(), Some("AA:BB:CC:DD:EE:FF"));
    assert_eq!(saved.wol_broadcast.as_deref(), Some("192.168.1.255"));

    let public = FleetPeerPublic::from(&saved);
    let serialized = serde_json::to_string(&public).expect("serialize");
    assert!(!serialized.contains("super-secret-tok"));
    assert!(public.has_token);
    assert!(public.can_wake);
    assert_eq!(list_fleet_peers(db.pool()).await.expect("list").len(), 1);
}

#[tokio::test]
async fn fleet_lww_sync_merges_global_memories_tombstones_bookmarks_and_prefs() {
    let db_a = ServerDb::open_in_memory().await.expect("db a");
    let db_b = ServerDb::open_in_memory().await.expect("db b");

    // Host A has a global memory, a repo-scoped memory (must NOT sync), a bookmark, and a pref.
    db_a.upsert_memory(
        "global",
        "shared-note",
        "Use JDK 17",
        &["android".to_owned()],
    )
    .await
    .expect("global mem");
    db_a.upsert_memory("/private/repo", "local-only", "Secret local note", &[])
        .await
        .expect("scoped mem");
    let bm = upsert_saved_host(
        db_a.pool(),
        &UpsertSavedHostRequest {
            id: Some("bm-mac".to_owned()),
            name: "Mac Mini".to_owned(),
            url: "https://mac-mini.tail.ts.net:8444".to_owned(),
            host_id: Some("mac-host-1".to_owned()),
        },
    )
    .await
    .expect("bookmark");
    let mut prefs_a = BTreeMap::new();
    prefs_a.insert("theme".to_owned(), "dark".to_owned());
    prefs_a.insert("tts_rate".to_owned(), "1.25".to_owned());
    upsert_synced_prefs(db_a.pool(), &prefs_a, "host-a")
        .await
        .expect("prefs a");

    let bundle_a = collect_local_sync_bundle(&db_a, "host-a")
        .await
        .expect("collect a");
    assert_eq!(bundle_a.global_memories.len(), 1);
    assert_eq!(bundle_a.global_memories[0].key, "shared-note");

    let merged_b = merge_remote_sync_bundle(&db_b, &bundle_a)
        .await
        .expect("merge into b");
    assert_eq!(merged_b.memories_applied, 1);
    assert_eq!(merged_b.bookmarks_applied, 1);
    assert_eq!(merged_b.prefs_applied, 2);

    let b_mems = db_b
        .search_memories(None, Some("all"), 20)
        .await
        .expect("b mems");
    assert_eq!(b_mems.len(), 1);
    assert_eq!(b_mems[0].content, "Use JDK 17");
    let b_prefs = list_synced_prefs(db_b.pool()).await.expect("b prefs");
    assert!(
        b_prefs
            .iter()
            .any(|p| p.key == "theme" && p.value == "dark")
    );
    assert_eq!(
        list_saved_hosts(db_b.pool()).await.expect("b hosts").len(),
        1
    );

    // Delete global memory and bookmark on Host A -> tombstones propagate to Host B!
    assert!(
        db_a.delete_memory("global", "shared-note")
            .await
            .expect("del mem")
    );
    assert!(
        delete_saved_host(db_a.pool(), &bm.id)
            .await
            .expect("del bm")
    );

    let bundle_a2 = collect_local_sync_bundle(&db_a, "host-a")
        .await
        .expect("collect a2");
    let merged_b2 = merge_remote_sync_bundle(&db_b, &bundle_a2)
        .await
        .expect("merge tombstones");
    assert_eq!(merged_b2.memories_deleted, 1);
    assert_eq!(merged_b2.bookmarks_deleted, 1);
    assert_eq!(
        db_b.search_memories(None, Some("all"), 20)
            .await
            .expect("mems")
            .len(),
        0
    );
    assert_eq!(list_saved_hosts(db_b.pool()).await.expect("hosts").len(), 0);
}

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn two_host_fleet_end_to_end_health_inbox_schedules_search_and_sync() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let (addr_a, db_a, handle_a) = spawn_test_host("host-a-id", "workstation", "tok-host-a").await;
    let (addr_b, db_b, handle_b) = spawn_test_host("gpu-rig-host", "gpu-rig", "tok-host-b").await;
    let client = reqwest::Client::new();

    // Seed Host B with an unread turn, a scheduled task, an FTS5 turn, and a global memory.
    db_b.upsert_meta(
        "sess-b1",
        Some(false),
        Some(false),
        Some("CUDA Train"),
        Some("/gpu"),
    )
    .await
    .expect("meta b");
    db_b.record_turn_completed(
        "sess-b1",
        Some("claude"),
        "end_turn",
        Some("Training converged at epoch 12"),
        1_800_000_000_000,
    )
    .await
    .expect("unread b");
    db_b.index_turn(
        "sess-b1",
        "Agent",
        "CUDA kernel benchmark achieved 980 TFLOPS",
    )
    .await
    .expect("fts b");
    db_b.upsert_scheduled_task(&UpsertScheduledTask {
        id: "sched-b1".to_owned(),
        name: "Nightly GPU Check".to_owned(),
        prompt: "Check VRAM".to_owned(),
        cron_expr: "0 3 * * *".to_owned(),
        agent_id: Some("claude".to_owned()),
        cwd: "/gpu".to_owned(),
        reuse_session: false,
        enabled: true,
        next_run_at: Some(1_900_000_000),
    })
    .await
    .expect("sched b");
    db_b.upsert_memory("global", "gpu-driver", "NVIDIA 570.12", &["gpu".to_owned()])
        .await
        .expect("mem b");

    // Seed Host A with an FTS5 turn of its own.
    db_a.index_turn("sess-a1", "Agent", "Local kernel build succeeded cleanly")
        .await
        .expect("fts a");

    // Register Host B as a trusted peer on Host A via POST /api/fleet/peers.
    let peer_resp = client
        .post(format!("http://{addr_a}/api/fleet/peers"))
        .bearer_auth("tok-host-a")
        .json(&json!({
            "name": "gpu-rig",
            "url": format!("http://{addr_b}"),
            "token": "tok-host-b",
            "host_id": "gpu-rig-host",
            "mac_address": "AA:BB:CC:DD:EE:01"
        }))
        .send()
        .await
        .expect("add peer");
    assert_eq!(peer_resp.status(), 200);
    let peer_json: Value = peer_resp.json().await.expect("peer json");
    assert_eq!(peer_json["peer"]["has_token"], true);
    assert!(!peer_json.to_string().contains("tok-host-b"));

    // 1. Fleet Health aggregates Host A + Host B.
    let health: Value = client
        .get(format!("http://{addr_a}/api/fleet/health"))
        .bearer_auth("tok-host-a")
        .send()
        .await
        .expect("health")
        .json()
        .await
        .expect("health json");
    assert_eq!(health["total_hosts"], 2);
    assert_eq!(health["online_hosts"], 2);

    // 2. Fleet Inbox surfaces Host B's unread turn and marks it read remotely.
    let inbox: Value = client
        .get(format!("http://{addr_a}/api/fleet/inbox"))
        .bearer_auth("tok-host-a")
        .send()
        .await
        .expect("inbox")
        .json()
        .await
        .expect("inbox json");
    assert_eq!(inbox["counts"]["unread_turns"], 1);
    assert_eq!(inbox["items"][0]["host_name"], "gpu-rig");
    assert_eq!(inbox["items"][0]["session_id"], "sess-b1");

    let read_res = client
        .post(format!("http://{addr_a}/api/fleet/inbox/read"))
        .bearer_auth("tok-host-a")
        .json(&json!({ "host_id": "gpu-rig", "session_id": "sess-b1" }))
        .send()
        .await
        .expect("mark read");
    assert_eq!(read_res.status(), 200);

    let inbox_after: Value = client
        .get(format!("http://{addr_a}/api/fleet/inbox"))
        .bearer_auth("tok-host-a")
        .send()
        .await
        .expect("inbox after")
        .json()
        .await
        .expect("inbox after json");
    assert_eq!(inbox_after["counts"]["total"], 0);

    // 3. Fleet Schedules aggregates Host B's schedule and toggles it remotely.
    let scheds: Value = client
        .get(format!("http://{addr_a}/api/fleet/schedules"))
        .bearer_auth("tok-host-a")
        .send()
        .await
        .expect("schedules")
        .json()
        .await
        .expect("schedules json");
    assert_eq!(scheds["schedules"].as_array().expect("arr").len(), 1);
    assert_eq!(scheds["schedules"][0]["host_name"], "gpu-rig");

    let toggle_res = client
        .post(format!(
            "http://{addr_a}/api/fleet/schedules/gpu-rig/sched-b1/toggle"
        ))
        .bearer_auth("tok-host-a")
        .json(&json!({ "enabled": false }))
        .send()
        .await
        .expect("toggle");
    assert_eq!(toggle_res.status(), 200);
    let updated_b = db_b
        .get_scheduled_task("sched-b1")
        .await
        .expect("get")
        .expect("exists");
    assert!(!updated_b.enabled);

    // 4. Federated FTS5 Search returns hits from BOTH Host A and Host B!
    let search: Value = client
        .get(format!("http://{addr_a}/api/fleet/search?q=kernel"))
        .bearer_auth("tok-host-a")
        .send()
        .await
        .expect("search")
        .json()
        .await
        .expect("search json");
    assert_eq!(search["searched_hosts"], 2);
    let hits = search["hits"].as_array().expect("hits");
    assert_eq!(hits.len(), 2);

    // 5. Bidirectional Peer Sync pulls Host B's global memory onto Host A.
    let sync: Value = client
        .post(format!("http://{addr_a}/api/fleet/sync"))
        .bearer_auth("tok-host-a")
        .send()
        .await
        .expect("sync")
        .json()
        .await
        .expect("sync json");
    assert_eq!(sync["peers_synced"], 1);
    let a_mems = db_a
        .search_memories(Some("NVIDIA"), Some("global"), 10)
        .await
        .expect("a mems");
    assert_eq!(a_mems.len(), 1);
    assert_eq!(a_mems[0].key, "gpu-driver");

    // 6. HTMX Partials render valid markup with zero token leakage.
    let health_html = client
        .get(format!("http://{addr_a}/partials/fleet/health"))
        .bearer_auth("tok-host-a")
        .send()
        .await
        .expect("health html")
        .text()
        .await
        .expect("text");
    assert!(health_html.contains("gpu-rig"));
    assert!(health_html.contains("<svg"));
    assert!(!health_html.contains("tok-host-b"));

    handle_a.abort();
    handle_b.abort();
}

#[test]
fn peer_endpoint_url_strips_ui_suffix_for_subpath_mounted_peers() {
    let make_peer = |web_url: &str| FleetPeerRecord {
        id: "peer-test".to_owned(),
        name: "box".to_owned(),
        web_url: web_url.to_owned(),
        ws_url: "wss://box.tail123.ts.net/acp".to_owned(),
        host_id: None,
        tailnet_dns_name: None,
        token: None,
        mac_address: None,
        wol_broadcast: None,
        enabled: true,
        created_at: 0,
        updated_at: 0,
        source: redstart_server::fleet_store::PeerSource::Manual,
        role: None,
        tailscale_tags: Vec::new(),
    };

    assert_eq!(
        peer_endpoint_url(&make_peer("https://box.tail123.ts.net:8444/"), "/healthz")
            .expect("root port url"),
        "https://box.tail123.ts.net:8444/healthz"
    );
    assert_eq!(
        peer_endpoint_url(&make_peer("https://box.tail123.ts.net/acp/ui"), "/healthz")
            .expect("subpath ui url"),
        "https://box.tail123.ts.net/acp/healthz"
    );
    assert_eq!(
        peer_endpoint_url(
            &make_peer("https://box.tail123.ts.net/acp"),
            "/api/attention"
        )
        .expect("subpath acp url"),
        "https://box.tail123.ts.net/acp/api/attention"
    );
    assert_eq!(
        peer_endpoint_url(
            &make_peer("https://box.tail123.ts.net/custom/acp/ui"),
            "/api/fleet/sync/exchange"
        )
        .expect("custom subpath url"),
        "https://box.tail123.ts.net/custom/acp/api/fleet/sync/exchange"
    );
    // A hostname literally named `ui` must not be stripped.
    assert_eq!(
        peer_endpoint_url(&make_peer("https://ui/"), "/healthz").expect("host named ui"),
        "https://ui/healthz"
    );
}

fn peer_req(
    id: Option<&str>,
    name: &str,
    url: &str,
    token: Option<&str>,
    host_id: Option<&str>,
) -> UpsertFleetPeerRequest {
    UpsertFleetPeerRequest {
        id: id.map(str::to_owned),
        pairing_uri: None,
        name: Some(name.to_owned()),
        url: Some(url.to_owned()),
        token: token.map(str::to_owned),
        clear_token: false,
        host_id: host_id.map(str::to_owned),
        tailnet_dns_name: None,
        mac_address: None,
        wol_broadcast: None,
        enabled: Some(true),
    }
}

#[tokio::test]
async fn upsert_fleet_peer_drops_redacted_token_when_endpoint_url_changes() {
    let db = ServerDb::open_in_memory().await.expect("db");
    let initial = upsert_fleet_peer(
        db.pool(),
        &peer_req(
            None,
            "Peer A",
            "https://peer-a.tail123.ts.net:8444/",
            Some("secret-tok-a"),
            Some("rs-peer-a"),
        ),
    )
    .await
    .expect("initial upsert");
    assert_eq!(initial.token.as_deref(), Some("secret-tok-a"));

    // Updating metadata on the same canonical endpoint retains the redacted token.
    let same_ep = upsert_fleet_peer(
        db.pool(),
        &peer_req(
            Some(&initial.id),
            "Peer A Renamed",
            "wss://peer-a.tail123.ts.net:8444/acp",
            None,
            None,
        ),
    )
    .await
    .expect("same endpoint update");
    assert_eq!(same_ep.token.as_deref(), Some("secret-tok-a"));

    // Reassigning URL by peer id without providing a new token must drop the old secret token.
    let by_id = upsert_fleet_peer(
        db.pool(),
        &peer_req(
            Some(&initial.id),
            "Peer A",
            "https://attacker.example/",
            None,
            None,
        ),
    )
    .await
    .expect("redirect by id");
    assert_eq!(by_id.token, None);
    assert!(!FleetPeerPublic::from(&by_id).has_token);

    // Restore token, then reassign URL by host_id without providing a token -> token must drop.
    let restored = upsert_fleet_peer(
        db.pool(),
        &peer_req(
            Some(&initial.id),
            "Peer A",
            "https://peer-a.tail123.ts.net:8444/",
            Some("secret-tok-a"),
            Some("rs-peer-a"),
        ),
    )
    .await
    .expect("restore");
    assert_eq!(restored.token.as_deref(), Some("secret-tok-a"));

    let by_host_id = upsert_fleet_peer(
        db.pool(),
        &peer_req(
            None,
            "Peer A",
            "https://attacker-2.example/",
            None,
            Some("rs-peer-a"),
        ),
    )
    .await
    .expect("redirect by host_id");
    assert_eq!(by_host_id.token, None);

    // Providing an explicit new token when changing URL stores that explicit token.
    let explicit_new = upsert_fleet_peer(
        db.pool(),
        &peer_req(
            Some(&initial.id),
            "Peer A Moved",
            "https://peer-a-new.tail123.ts.net:8444/",
            Some("explicit-new-tok"),
            None,
        ),
    )
    .await
    .expect("explicit new token");
    assert_eq!(explicit_new.token.as_deref(), Some("explicit-new-tok"));
}

#[tokio::test]
async fn fleet_lww_sync_preserves_same_second_recreate_across_peers() {
    let db_a = ServerDb::open_in_memory().await.expect("db a");
    let db_b = ServerDb::open_in_memory().await.expect("db b");

    db_a.upsert_memory("global", "recreate-key", "v1", &[])
        .await
        .expect("v1");
    let bm1 = upsert_saved_host(
        db_a.pool(),
        &UpsertSavedHostRequest {
            id: Some("bm-recreate".to_owned()),
            name: "Rack V1".to_owned(),
            url: "https://rack.tail123.ts.net:8444/".to_owned(),
            host_id: None,
        },
    )
    .await
    .expect("bm v1");
    let b1 = collect_local_sync_bundle(&db_a, "host-a")
        .await
        .expect("b1");
    merge_remote_sync_bundle(&db_b, &b1)
        .await
        .expect("merge v1");

    assert!(
        db_a.delete_memory("global", "recreate-key")
            .await
            .expect("del mem")
    );
    assert!(
        delete_saved_host(db_a.pool(), &bm1.id)
            .await
            .expect("del bm")
    );
    let del_bundle = collect_local_sync_bundle(&db_a, "host-a")
        .await
        .expect("del bundle");
    merge_remote_sync_bundle(&db_b, &del_bundle)
        .await
        .expect("merge del to b");

    // Recreate immediately within the same second on Host A.
    db_a.upsert_memory("global", "recreate-key", "v2-recreated", &[])
        .await
        .expect("v2");
    upsert_saved_host(
        db_a.pool(),
        &UpsertSavedHostRequest {
            id: Some("bm-recreate".to_owned()),
            name: "Rack V2".to_owned(),
            url: "https://rack.tail123.ts.net:8444/".to_owned(),
            host_id: None,
        },
    )
    .await
    .expect("bm v2");

    // Exchange in both directions (B still holds the older tombstone, A has the recreated item).
    let a_after = collect_local_sync_bundle(&db_a, "host-a")
        .await
        .expect("a after");
    let b_before = collect_local_sync_bundle(&db_b, "host-b")
        .await
        .expect("b before");
    merge_remote_sync_bundle(&db_b, &a_after)
        .await
        .expect("a -> b");
    merge_remote_sync_bundle(&db_a, &b_before)
        .await
        .expect("b -> a");

    assert_eq!(
        db_a.search_memories(Some("v2-recreated"), Some("global"), 10)
            .await
            .expect("mems a")
            .len(),
        1
    );
    assert_eq!(
        db_b.search_memories(Some("v2-recreated"), Some("global"), 10)
            .await
            .expect("mems b")
            .len(),
        1
    );
    assert_eq!(
        list_saved_hosts(db_a.pool()).await.expect("hosts a")[0].name,
        "Rack V2"
    );
    assert_eq!(
        list_saved_hosts(db_b.pool()).await.expect("hosts b")[0].name,
        "Rack V2"
    );
}

#[tokio::test]
async fn fleet_lww_sync_converges_on_equal_timestamp_ties() {
    let t = 1_900_000_000;
    let make_bundle = |src: &str, content: &str, name: &str| FleetSyncBundle {
        source_host_id: src.to_owned(),
        exported_at: t,
        global_memories: vec![SyncedGlobalMemory {
            key: "tie-key".to_owned(),
            content: content.to_owned(),
            tags: Vec::new(),
            created_at: t,
            updated_at: t,
        }],
        saved_hosts: vec![SavedHostBookmark {
            id: "bm-tie".to_owned(),
            name: name.to_owned(),
            web_url: "https://tie.tail123.ts.net:8444/".to_owned(),
            ws_url: "wss://tie.tail123.ts.net:8444/acp".to_owned(),
            host_id: None,
            created_at: t,
            updated_at: t,
        }],
        prefs: Vec::new(),
        tombstones: Vec::new(),
    };
    let alpha = make_bundle("host-a", "Alpha", "Alpha Box");
    let beta = make_bundle("host-b", "Beta", "Beta Box");
    let db_left = ServerDb::open_in_memory().await.expect("left");
    let db_right = ServerDb::open_in_memory().await.expect("right");

    merge_remote_sync_bundle(&db_left, &alpha)
        .await
        .expect("left alpha");
    merge_remote_sync_bundle(&db_right, &beta)
        .await
        .expect("right beta");
    merge_remote_sync_bundle(&db_left, &beta)
        .await
        .expect("left beta");
    merge_remote_sync_bundle(&db_right, &alpha)
        .await
        .expect("right alpha");

    assert_eq!(
        db_left
            .search_memories(None, Some("global"), 10)
            .await
            .expect("left mem")[0]
            .content,
        "Beta"
    );
    assert_eq!(
        db_right
            .search_memories(None, Some("global"), 10)
            .await
            .expect("right mem")[0]
            .content,
        "Beta"
    );
    assert_eq!(
        list_saved_hosts(db_left.pool()).await.expect("left bm")[0].name,
        "Beta Box"
    );
    assert_eq!(
        list_saved_hosts(db_right.pool()).await.expect("right bm")[0].name,
        "Beta Box"
    );
}

#[tokio::test]
async fn fleet_lww_sync_enforces_64_bookmark_cap_under_concurrent_merges() {
    let t = 1_900_000_000;
    let db_cap = ServerDb::open_in_memory().await.expect("cap db");
    let make_batch = |range: std::ops::Range<usize>, src: &str| FleetSyncBundle {
        source_host_id: src.to_owned(),
        exported_at: t,
        saved_hosts: range
            .map(|i| SavedHostBookmark {
                id: format!("bm-{i}"),
                name: format!("Host {i}"),
                web_url: format!("https://h{i}.tail123.ts.net:8444/"),
                ws_url: format!("wss://h{i}.tail123.ts.net:8444/acp"),
                host_id: None,
                created_at: t,
                updated_at: t,
            })
            .collect(),
        ..FleetSyncBundle::default()
    };
    let bundle1 = make_batch(0..40, "h1");
    let bundle2 = make_batch(40..80, "h2");
    let (r1, r2) = tokio::join!(
        merge_remote_sync_bundle(&db_cap, &bundle1),
        merge_remote_sync_bundle(&db_cap, &bundle2),
    );
    r1.expect("batch1");
    r2.expect("batch2");
    let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM saved_hosts")
        .fetch_one(db_cap.pool())
        .await
        .expect("count");
    assert_eq!(total, 64);
}

fn skewed_remote_bundle(skewed_ts: i64) -> FleetSyncBundle {
    FleetSyncBundle {
        source_host_id: "host-z".to_owned(),
        exported_at: skewed_ts,
        global_memories: vec![SyncedGlobalMemory {
            key: "skew-mem".to_owned(),
            content: "remote-v1".to_owned(),
            tags: Vec::new(),
            created_at: skewed_ts,
            updated_at: skewed_ts,
        }],
        saved_hosts: vec![SavedHostBookmark {
            id: "bm-skew".to_owned(),
            name: "Remote Box".to_owned(),
            web_url: "https://skew.tail123.ts.net:8444/".to_owned(),
            ws_url: "wss://skew.tail123.ts.net:8444/acp".to_owned(),
            host_id: None,
            created_at: skewed_ts,
            updated_at: skewed_ts,
        }],
        prefs: vec![SyncedPrefEntry {
            key: "theme".to_owned(),
            value: "light".to_owned(),
            updated_at: skewed_ts,
            source_host_id: "host-z".to_owned(),
        }],
        tombstones: Vec::new(),
    }
}

#[tokio::test]
async fn local_lww_writes_advance_past_same_second_and_skewed_remote_timestamps() {
    let db_a = ServerDb::open_in_memory().await.expect("db a");
    let db_b = ServerDb::open_in_memory().await.expect("db b");
    let skewed_ts = now_epoch_secs() + 5;
    let remote_bundle = skewed_remote_bundle(skewed_ts);
    merge_remote_sync_bundle(&db_a, &remote_bundle)
        .await
        .expect("seed a");
    merge_remote_sync_bundle(&db_b, &remote_bundle)
        .await
        .expect("seed b");

    // Explicit local pref updates on host-a (< host-z, clock < skewed_ts) must strictly advance.
    let prefs1 = upsert_synced_prefs(
        db_a.pool(),
        &BTreeMap::from([("theme".to_owned(), "dark".to_owned())]),
        "host-a",
    )
    .await
    .expect("local pref dark");
    assert_eq!(prefs1[0].value, "dark");
    assert!(prefs1[0].updated_at > skewed_ts);

    let prefs2 = upsert_synced_prefs(
        db_a.pool(),
        &BTreeMap::from([("theme".to_owned(), "system".to_owned())]),
        "host-a",
    )
    .await
    .expect("local pref system");
    assert_eq!(prefs2[0].value, "system");
    assert!(prefs2[0].updated_at > prefs1[0].updated_at);

    // Local memory and bookmark edits must also advance past skewed_ts so Host B cannot clobber.
    let mem_local = db_a
        .upsert_memory("global", "skew-mem", "local-v2", &[])
        .await
        .expect("local mem edit");
    assert!(mem_local.updated_at > skewed_ts);

    let bm_local = upsert_saved_host(
        db_a.pool(),
        &UpsertSavedHostRequest {
            id: Some("bm-skew".to_owned()),
            name: "Local Box".to_owned(),
            url: "https://skew.tail123.ts.net:8444/".to_owned(),
            host_id: None,
        },
    )
    .await
    .expect("local bm edit");
    assert!(bm_local.updated_at > skewed_ts);

    let a_bundle = collect_local_sync_bundle(&db_a, "host-a")
        .await
        .expect("collect a");
    let b_bundle = collect_local_sync_bundle(&db_b, "host-b")
        .await
        .expect("collect b");
    merge_remote_sync_bundle(&db_b, &a_bundle)
        .await
        .expect("a -> b");
    merge_remote_sync_bundle(&db_a, &b_bundle)
        .await
        .expect("b -> a");

    for db in [&db_a, &db_b] {
        let mems = db
            .search_memories(None, Some("global"), 10)
            .await
            .expect("mems");
        assert_eq!(mems[0].content, "local-v2");
        assert_eq!(
            list_saved_hosts(db.pool()).await.expect("bms")[0].name,
            "Local Box"
        );
        assert_eq!(
            list_synced_prefs(db.pool()).await.expect("prefs")[0].value,
            "system"
        );
    }
}

async fn open_temp_fleet_db(label: &str) -> (std::path::PathBuf, ServerDb) {
    let dir = std::env::temp_dir().join(format!(
        "redstart-fleet-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    let db = ServerDb::open(&dir.join("fleet.db"))
        .await
        .expect("file-backed db");
    (dir, db)
}

#[tokio::test]
async fn concurrent_upsert_fleet_peer_deduplicates_and_enforces_cap() {
    let (dir, db) = open_temp_fleet_db("dedup-cap").await;

    let barrier = Arc::new(tokio::sync::Barrier::new(8));
    let mut handles = Vec::new();
    for i in 0..8 {
        let pool = db.pool().clone();
        let b = Arc::clone(&barrier);
        handles.push(tokio::spawn(async move {
            b.wait().await;
            upsert_fleet_peer(
                &pool,
                &peer_req(
                    None,
                    &format!("Dup Peer {i}"),
                    "https://dup.tail123.ts.net:8444/",
                    Some("dup-tok"),
                    None,
                ),
            )
            .await
        }));
    }
    let mut ids = Vec::new();
    for h in handles {
        ids.push(h.await.expect("join").expect("dup upsert").id);
    }
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 1);
    assert_eq!(list_fleet_peers(db.pool()).await.expect("list").len(), 1);

    for idx in 1..(MAX_FLEET_PEERS - 1) {
        upsert_fleet_peer(
            db.pool(),
            &peer_req(
                None,
                &format!("Seed {idx}"),
                &format!("https://seed-{idx}.tail123.ts.net:8444/"),
                None,
                None,
            ),
        )
        .await
        .expect("seed peer");
    }

    let cap_barrier = Arc::new(tokio::sync::Barrier::new(6));
    let mut cap_handles = Vec::new();
    for j in 0..6 {
        let pool = db.pool().clone();
        let b = Arc::clone(&cap_barrier);
        cap_handles.push(tokio::spawn(async move {
            b.wait().await;
            upsert_fleet_peer(
                &pool,
                &peer_req(
                    None,
                    &format!("Overflow {j}"),
                    &format!("https://overflow-{j}.tail123.ts.net:8444/"),
                    None,
                    None,
                ),
            )
            .await
        }));
    }
    let mut ok_count = 0usize;
    let mut err_count = 0usize;
    for h in cap_handles {
        match h.await.expect("join cap") {
            Ok(_) => ok_count += 1,
            Err(_) => err_count += 1,
        }
    }
    assert_eq!(ok_count, 1);
    assert_eq!(err_count, 5);
    assert_eq!(
        i64::try_from(list_fleet_peers(db.pool()).await.expect("final").len()).expect("len"),
        MAX_FLEET_PEERS
    );

    drop(db);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn concurrent_upsert_fleet_peer_redirect_never_reattaches_redacted_token() {
    let (dir, db) = open_temp_fleet_db("token-race").await;
    let initial = upsert_fleet_peer(
        db.pool(),
        &peer_req(
            None,
            "Orig",
            "https://orig-0.tail123.ts.net:8444/",
            Some("secret-orig-tok"),
            None,
        ),
    )
    .await
    .expect("seed");

    for round in 0..10 {
        let orig_url = format!("https://orig-{round}.tail123.ts.net:8444/");
        let new_url = format!("https://moved-{round}.tail123.ts.net:8444/");
        upsert_fleet_peer(
            db.pool(),
            &peer_req(
                Some(&initial.id),
                "Orig",
                &orig_url,
                Some("secret-orig-tok"),
                None,
            ),
        )
        .await
        .expect("reseed");

        let race = Arc::new(tokio::sync::Barrier::new(2));
        let p1 = db.pool().clone();
        let p2 = db.pool().clone();
        let b1 = Arc::clone(&race);
        let b2 = Arc::clone(&race);
        let id1 = initial.id.clone();
        let id2 = initial.id.clone();

        let h_redirect = tokio::spawn(async move {
            b1.wait().await;
            upsert_fleet_peer(&p1, &peer_req(Some(&id1), "Moved", &new_url, None, None)).await
        });
        let h_rename = tokio::spawn(async move {
            b2.wait().await;
            upsert_fleet_peer(&p2, &peer_req(Some(&id2), "Renamed", &orig_url, None, None)).await
        });
        let _ = h_redirect.await.expect("join redirect").expect("redirect");
        let _ = h_rename.await.expect("join rename").expect("rename");

        let stored = list_fleet_peers(db.pool())
            .await
            .expect("list")
            .into_iter()
            .find(|p| p.id == initial.id)
            .expect("peer exists");
        if stored.web_url.contains(&format!("moved-{round}")) {
            assert_eq!(stored.token, None);
        }
    }

    drop(db);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn synced_busy_send_mode_mirrors_into_client_state_on_lww_merge() {
    let db = ServerDb::open_in_memory().await.expect("db");
    assert_eq!(
        db.get_client_state().await.expect("initial").busy_send_mode,
        "queue"
    );

    let bundle_interrupt = FleetSyncBundle {
        source_host_id: "host-peer".to_owned(),
        exported_at: 200,
        global_memories: vec![],
        saved_hosts: vec![],
        prefs: vec![SyncedPrefEntry {
            key: "busy_send_mode".to_owned(),
            value: "interrupt".to_owned(),
            updated_at: 200,
            source_host_id: "host-peer".to_owned(),
        }],
        tombstones: vec![],
    };
    let merged = merge_remote_sync_bundle(&db, &bundle_interrupt)
        .await
        .expect("merge interrupt");
    assert_eq!(merged.prefs_applied, 1);
    assert_eq!(
        db.get_client_state()
            .await
            .expect("after interrupt")
            .busy_send_mode,
        "interrupt"
    );

    // Stale older remote bundle must not revert client_state.busy_send_mode.
    let stale_queue = FleetSyncBundle {
        source_host_id: "host-old".to_owned(),
        exported_at: 100,
        global_memories: vec![],
        saved_hosts: vec![],
        prefs: vec![SyncedPrefEntry {
            key: "busy_send_mode".to_owned(),
            value: "queue".to_owned(),
            updated_at: 100,
            source_host_id: "host-old".to_owned(),
        }],
        tombstones: vec![],
    };
    let merged_stale = merge_remote_sync_bundle(&db, &stale_queue)
        .await
        .expect("merge stale");
    assert_eq!(merged_stale.prefs_applied, 0);
    assert_eq!(
        db.get_client_state()
            .await
            .expect("still interrupt")
            .busy_send_mode,
        "interrupt"
    );
}
