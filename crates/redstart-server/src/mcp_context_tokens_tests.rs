use super::*;
use serde_json::{Value, json};

#[test]
fn issues_resolves_updates_and_revokes_correlation_tokens() {
    let store = McpContextTokenStore::default();
    let ctx = McpCorrelationContext {
        run_id: "run-123".to_owned(),
        session_id: "pending-1".to_owned(),
        agent_id: "agy".to_owned(),
        cwd: "/repo/app".to_owned(),
    };
    let tok = store.issue(ctx);
    assert_eq!(tok.len(), 48);
    assert_eq!(store.len(), 1);

    store.update_session_id("run-123", "sess-real-1");
    let resolved = store.resolve(&tok).expect("token resolves");
    assert_eq!(resolved.session_id, "sess-real-1");
    assert_eq!(resolved.run_id, "run-123");

    // Malformed or unknown tokens are rejected.
    assert!(store.resolve("not-a-valid-token").is_none());
    assert!(store.resolve(&"0".repeat(48)).is_none());

    store.revoke_for_run("run-123");
    assert!(store.resolve(&tok).is_none());
    assert!(store.is_empty());
}

#[test]
fn release_run_binding_demotes_live_session_and_revokes_pending_or_superseded() {
    let store = McpContextTokenStore::default();

    // 1. Pending/unbound run token is fully revoked on release.
    let pending_tok = store.issue(McpCorrelationContext {
        run_id: "run-pending".to_owned(),
        session_id: "pending-1".to_owned(),
        agent_id: "agy".to_owned(),
        cwd: "/repo/a".to_owned(),
    });
    store.release_run_binding("run-pending");
    assert!(store.resolve(&pending_tok).is_none());

    // 2. Real-session run token demotes to session-scoped and evicts older session token.
    let old_sess_tok = store.issue(McpCorrelationContext {
        run_id: String::new(),
        session_id: "sess-live-1".to_owned(),
        agent_id: "agy".to_owned(),
        cwd: "/repo/a".to_owned(),
    });
    let run_tok = store.issue(McpCorrelationContext {
        run_id: "run-live-1".to_owned(),
        session_id: "sess-live-1".to_owned(),
        agent_id: "agy".to_owned(),
        cwd: "/repo/a".to_owned(),
    });
    store.release_run_binding("run-live-1");
    let demoted = store
        .resolve(&run_tok)
        .expect("run token stays valid as session-scoped token");
    assert_eq!(demoted.run_id, "");
    assert_eq!(demoted.session_id, "sess-live-1");
    assert!(
        store.resolve(&old_sess_tok).is_none(),
        "older session-scoped token must be evicted when newer run token demotes"
    );

    // 3. If a newer session-scoped token was already issued (e.g. session/load while parked),
    // releasing the older run token removes the stale run token without clobbering the newer one.
    let stale_run_tok = store.issue(McpCorrelationContext {
        run_id: "run-stale-2".to_owned(),
        session_id: "sess-live-2".to_owned(),
        agent_id: "agy".to_owned(),
        cwd: "/repo/b".to_owned(),
    });
    let newer_sess_tok = store.issue(McpCorrelationContext {
        run_id: String::new(),
        session_id: "sess-live-2".to_owned(),
        agent_id: "agy".to_owned(),
        cwd: "/repo/b".to_owned(),
    });
    store.release_run_binding("run-stale-2");
    assert!(
        store.resolve(&stale_run_tok).is_none(),
        "superseded run token must be removed on release"
    );
    let kept = store
        .resolve(&newer_sess_tok)
        .expect("newer session-scoped token must remain valid");
    assert_eq!(kept.run_id, "");
    assert_eq!(kept.session_id, "sess-live-2");

    // 4. revoke_for_session removes only tokens for that session.
    store.revoke_for_session("sess-live-1");
    assert!(store.resolve(&run_tok).is_none());
    assert!(store.resolve(&newer_sess_tok).is_some());
}

#[test]
fn session_ctx_token_binding_wires_prefix_load_and_new_lifecycle() {
    crate::agent_mcp_inject::set_local_mcp_port(19456);
    let store = McpContextTokenStore::default();
    let binding = SessionCtxTokenBinding::default();
    binding.attach("agy".to_owned(), store.clone());

    // 1. Durable-run RPC prefix override takes precedence and tracks whether it was used.
    let run_tok = store.issue(McpCorrelationContext {
        run_id: "run-bg-1".to_owned(),
        session_id: "pending-1".to_owned(),
        agent_id: "agy".to_owned(),
        cwd: "/repo/a".to_owned(),
    });
    let guard = binding.bind_rpc_prefix("rs-run-run-bg-1-1", &run_tok);
    assert!(!guard.was_used());
    let url = binding
        .resolve_mcp_url(
            r#"{"jsonrpc":"2.0","id":"rs-run-run-bg-1-1-new","method":"session/new","params":{"cwd":"/repo/a"}}"#,
            Some("/repo/default"),
            16,
        )
        .expect("url");
    assert!(url.ends_with(&format!("/mcp/ctx/{run_tok}")));
    assert!(guard.was_used());
    drop(guard);

    // 2. Interactive session/load issues a session-scoped correlation token.
    let load_url = binding
        .resolve_mcp_url(
            r#"{"jsonrpc":"2.0","id":42,"method":"session/load","params":{"sessionId":"sess-int-1","cwd":"/repo/b"}}"#,
            Some("/repo/default"),
            16,
        )
        .expect("load url");
    let load_tok = load_url.rsplit("/mcp/ctx/").next().expect("tok");
    let load_ctx = store.resolve(load_tok).expect("resolved load ctx");
    assert_eq!(load_ctx.run_id, "");
    assert_eq!(load_ctx.session_id, "sess-int-1");
    assert_eq!(load_ctx.cwd, "/repo/b");

    // 3. Interactive session/new binds sessionId on completion and revokes on error.
    let new_url = binding
        .resolve_mcp_url(
            r#"{"jsonrpc":"2.0","id":77,"method":"session/new","params":{"cwd":"/repo/c"}}"#,
            Some("/repo/default"),
            16,
        )
        .expect("new url");
    let new_tok = new_url.rsplit("/mcp/ctx/").next().expect("tok");
    assert_eq!(store.resolve(new_tok).expect("pending").session_id, "");
    binding.complete_new_session(&json!(77), Some("sess-new-77"));
    assert_eq!(
        store.resolve(new_tok).expect("bound").session_id,
        "sess-new-77"
    );

    let err_url = binding
        .resolve_mcp_url(
            r#"{"jsonrpc":"2.0","id":78,"method":"session/new","params":{"cwd":"/repo/c"}}"#,
            Some("/repo/default"),
            16,
        )
        .expect("err url");
    let err_tok = err_url.rsplit("/mcp/ctx/").next().expect("tok");
    binding.complete_new_session(&json!(78), None);
    assert!(store.resolve(err_tok).is_none());

    // 4. revoke_for_session removes bound session tokens.
    binding.revoke_for_session("sess-int-1");
    assert!(store.resolve(load_tok).is_none());
    assert!(store.resolve(new_tok).is_some());
}

#[tokio::test]
async fn send_session_load_if_idle_preserves_active_turn_correlation_token() {
    crate::agent_mcp_inject::set_local_mcp_port(19457);
    let store = McpContextTokenStore::default();
    let handle = crate::agent::AgentHandle::spawn_with_id(
        Some("mock".to_owned()),
        "cat".to_owned(),
        Vec::new(),
        None,
    );
    handle.attach_ctx_tokens("mock".to_owned(), store.clone());
    assert!(
        handle
            .wait_until_running(std::time::Duration::from_secs(5))
            .await
    );

    // 1. Initial session/load issues tok1 and sends it to the child (cat echoes it on stdout).
    let mut rx = handle.subscribe();
    let initial_load = json!({
        "jsonrpc": "2.0",
        "id": "init-load-1",
        "method": "session/load",
        "params": { "sessionId": "sess-busy-1", "cwd": "/repo/x", "mcpServers": [] }
    })
    .to_string();
    assert!(
        handle
            .send_session_load_if_idle("sess-busy-1", "init-load-1", initial_load)
            .await
            .expect("initial load")
    );
    let echoed = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            if let Ok(frame) = rx.recv().await
                && frame.line.contains("\"init-load-1\"")
            {
                return frame.line;
            }
        }
    })
    .await
    .expect("echoed initial load");
    let echoed_v: Value = serde_json::from_str(&echoed).expect("json");
    let url1 = echoed_v["params"]["mcpServers"][0]["url"]
        .as_str()
        .expect("mcp url");
    let tok1 = url1.rsplit("/mcp/ctx/").next().expect("tok1").to_owned();
    assert_eq!(
        store.resolve(&tok1).expect("tok1 valid").session_id,
        "sess-busy-1"
    );

    // 2. Start an active turn on sess-busy-1.
    handle
        .send_line(
            json!({
                "jsonrpc": "2.0",
                "id": "prompt-1",
                "method": "session/prompt",
                "params": { "sessionId": "sess-busy-1", "prompt": [{"type": "text", "text": "hi"}] }
            })
            .to_string(),
        )
        .await
        .expect("prompt");
    assert!(handle.has_active_turn("sess-busy-1"));

    // 3. Concurrent send_session_load_if_idle while busy MUST return Ok(false) and MUST NOT
    //    revoke tok1!
    let race_load = json!({
        "jsonrpc": "2.0",
        "id": "race-load-2",
        "method": "session/load",
        "params": { "sessionId": "sess-busy-1", "cwd": "/repo/x", "mcpServers": [] }
    })
    .to_string();
    let sent = handle
        .send_session_load_if_idle("sess-busy-1", "race-load-2", race_load)
        .await
        .expect("race load");
    assert!(!sent, "session/load must be skipped while turn is active");
    assert_eq!(
        store
            .resolve(&tok1)
            .expect("active turn's tok1 MUST remain valid after rejected session/load")
            .session_id,
        "sess-busy-1"
    );

    handle.shutdown();
}
