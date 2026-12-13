use super::*;
use serde_json::json;

#[test]
fn issue_mcp_token_rejects_expired_or_replaced_instance_without_leaking() {
    let mut world = TunnelRegistryWorld::<&'static str>::new(4);
    let inst1 = world.allocate_instance_id();
    assert!(matches!(
        world.insert_if_absent("tun-1", inst1, "sess-1"),
        InsertTunnelResult::Inserted
    ));
    assert!(world.issue_mcp_token("tun-1", inst1, "tok-a".to_owned(), None));
    assert_eq!(world.resolve_mcp_token("tok-a"), Some(("sess-1", None)));

    // Remove inst1; tokens and owners are cleaned atomically.
    assert_eq!(world.remove_if_instance("tun-1", inst1), Some("sess-1"));
    assert!(world.resolve_mcp_token("tok-a").is_none());

    // Attempting to issue a token for the expired instance fails and does not pollute map.
    assert!(!world.issue_mcp_token("tun-1", inst1, "tok-stale".to_owned(), None));
    assert!(world.by_mcp_token.is_empty());

    // Re-registering the same tunnel_id with a fresh instance still rejects stale inst1.
    let inst2 = world.allocate_instance_id();
    assert!(matches!(
        world.insert_if_absent("tun-1", inst2, "sess-2"),
        InsertTunnelResult::Inserted
    ));
    assert!(!world.issue_mcp_token("tun-1", inst1, "tok-stale-2".to_owned(), None));
    assert!(world.by_mcp_token.is_empty());
    assert!(world.issue_mcp_token("tun-1", inst2, "tok-b".to_owned(), Some("s-2".to_owned())));
    assert_eq!(
        world.resolve_mcp_token("tok-b"),
        Some(("sess-2", Some("s-2".to_owned())))
    );
}

#[test]
fn mcp_token_and_session_owner_eviction_are_consistent_fifo() {
    let mut world = TunnelRegistryWorld::<u32>::new(16);
    let inst = world.allocate_instance_id();
    assert!(matches!(
        world.insert_if_absent("tun-0", inst, 0),
        InsertTunnelResult::Inserted
    ));

    for i in 0..=MAX_MCP_TOKENS_PER_TUNNEL {
        assert!(world.issue_mcp_token("tun-0", inst, format!("tok-{i}"), None));
    }
    assert!(world.resolve_mcp_token("tok-0").is_none());
    assert!(world.resolve_mcp_token("tok-1").is_some());
    assert!(
        world
            .resolve_mcp_token(&format!("tok-{MAX_MCP_TOKENS_PER_TUNNEL}"))
            .is_some()
    );

    // Per-tunnel FIFO cap keeps session #65 (index 64) and evicts index 0 everywhere.
    for i in 0..=MAX_OWNED_SESSIONS_PER_TUNNEL {
        assert!(world.claim_session_owner("tun-0", inst, &format!("t0-s-{i}")));
    }
    assert!(!world.is_session_owned_by("tun-0", inst, "t0-s-0"));
    assert!(world.is_session_owned_by("tun-0", inst, "t0-s-1"));
    let newest = format!("t0-s-{MAX_OWNED_SESSIONS_PER_TUNNEL}");
    assert!(world.is_session_owned_by("tun-0", inst, &newest));
    assert!(!world.is_session_owned_by("tun-0", inst + 1, &newest));

    let mut list_resp = json!({
        "jsonrpc": "2.0",
        "id": 7,
        "result": {
            "sessions": [
                { "sessionId": "t0-s-0" },
                { "sessionId": newest },
                { "sessionId": "s-other" }
            ],
            "nextCursor": "cur-1"
        }
    });
    world.filter_session_list_response("tun-0", inst, &mut list_resp);
    let sessions = list_resp["result"]["sessions"].as_array().expect("array");
    assert_eq!(sessions.len(), 1);
    assert_eq!(
        sessions[0]["sessionId"],
        format!("t0-s-{MAX_OWNED_SESSIONS_PER_TUNNEL}")
    );
    assert!(list_resp["result"].get("nextCursor").is_none());

    // Fill across 8 more tunnels (total 9 * 64 > MAX_GLOBAL_SESSION_OWNERS = 512) to verify
    // global FIFO eviction removes oldest sessions from both global and per-tunnel queues.
    for t in 1..=8 {
        let tid = format!("tun-{t}");
        let ti = world.allocate_instance_id();
        assert!(matches!(
            world.insert_if_absent(&tid, ti, t),
            InsertTunnelResult::Inserted
        ));
        for s in 0..MAX_OWNED_SESSIONS_PER_TUNNEL {
            assert!(world.claim_session_owner(&tid, ti, &format!("t{t}-s-{s}")));
        }
    }
    assert_eq!(world.session_owners.len(), MAX_GLOBAL_SESSION_OWNERS);
    assert!(!world.is_session_owned_by("tun-0", inst, "t0-s-1"));
    assert!(world.tunnels["tun-0"].owned_sessions.is_empty());
    assert!(world.is_session_owned_by("tun-8", 9, "t8-s-63"));
}

#[test]
fn routing_state_fifo_evicts_pending_reqs() {
    let mut routing = TunnelRoutingState::default();
    let mut ids = Vec::new();
    for i in 0..=MAX_PENDING_TUNNEL_REQS {
        let wid = routing.register_pending_req("abcd", json!(i), None, false);
        ids.push(wid);
    }
    assert!(routing.remove_pending_req(&ids[0]).is_none());
    let kept = routing
        .remove_pending_req(&ids[1])
        .expect("second req kept");
    assert_eq!(kept.orig_id, json!(1));
}
