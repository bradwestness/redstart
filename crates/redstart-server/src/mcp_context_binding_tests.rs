use serde_json::json;

use crate::agent_canonical::CanonicalSessionTracker;
use crate::agent_session_actor::AgentSessionActor;
use crate::mcp_context_tokens::{McpContextTokenStore, McpCorrelationContext};

fn load_rpc(id: &str, sid: &str, cwd: &str) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "session/load",
        "params": { "sessionId": sid, "cwd": cwd, "mcpServers": [] }
    })
    .to_string()
}

fn close_rpc(id: &str, sid: &str) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "session/close",
        "params": { "sessionId": sid }
    })
    .to_string()
}

#[test]
fn staged_session_load_vs_idle_close_ordering_preserves_and_revokes_deterministically() {
    crate::agent_mcp_inject::set_local_mcp_port(19458);
    let store = McpContextTokenStore::default();
    let canonical = CanonicalSessionTracker::new("codex", None);
    canonical.attach_ctx_tokens("codex".to_owned(), store.clone());
    let actor = AgentSessionActor::default();

    // --- Subcase 1a: load stages BEFORE close snapshots max_ctx_seq; close commits first (C < L),
    //                 and observe_idle_close runs BEFORE commit_staged. ---
    let (l0, st0) = canonical.rewrite_inbound_phase2(load_rpc("l-0", "s-1a", "/repo/a"));
    let st0 = st0.expect("staged tok0");
    let seq0 = actor.observe_stdin_and_commit(l0, |_| {});
    canonical.ctx_binding().commit_staged(&st0, seq0);
    let _ = actor.observe_stdout_line(r#"{"jsonrpc":"2.0","id":"l-0","result":{}}"#, false);

    // Concurrent load runs rewrite_inbound_phase2 FIRST (bumping store.next_seq), before close snapshots seq!
    let (l1, st1) = canonical.rewrite_inbound_phase2(load_rpc("l-1", "s-1a", "/repo/a"));
    let st1 = st1.expect("staged tok1");
    let max_ctx_seq = canonical.current_ctx_token_seq();
    let close_seq = actor
        .try_authorize_and_record_idle_close(None, "s-1a", close_rpc("c-1", "s-1a"), None, |_| {})
        .expect("idle close commits first");
    let load_seq = actor
        .try_record_load_if_idle("s-1a", json!("l-1"), l1, |_| {})
        .expect("load commits after close");
    assert!(close_seq < load_seq);

    // observe_idle_close runs BEFORE commit_staged: tok0 revoked, staged tok1 preserved.
    assert!(
        canonical
            .observe_idle_close("s-1a", close_seq, max_ctx_seq)
            .is_none()
    );
    assert!(store.resolve(&st0.token).is_none());
    assert!(store.resolve(&st1.token).is_some());
    canonical.ctx_binding().commit_staged(&st1, load_seq);
    assert!(
        store.resolve(&st1.token).is_some(),
        "load ordered after close must keep its fresh token (Subcase 1a)"
    );

    // --- Subcase 1b: same C < L, but commit_staged runs BEFORE delayed observe_idle_close. ---
    let _ = actor.observe_stdout_line(r#"{"jsonrpc":"2.0","id":"l-1","result":{}}"#, false);
    let (l2, st2) = canonical.rewrite_inbound_phase2(load_rpc("l-2", "s-1a", "/repo/a"));
    let st2 = st2.expect("staged tok2");
    let max_ctx_seq2 = canonical.current_ctx_token_seq();
    let close_seq2 = actor
        .try_authorize_and_record_idle_close(None, "s-1a", close_rpc("c-2", "s-1a"), None, |_| {})
        .expect("close 2");
    let load_seq2 = actor
        .try_record_load_if_idle("s-1a", json!("l-2"), l2, |_| {})
        .expect("load 2");
    assert!(close_seq2 < load_seq2);
    canonical.ctx_binding().commit_staged(&st2, load_seq2);
    assert!(
        canonical
            .observe_idle_close("s-1a", close_seq2, max_ctx_seq2)
            .is_none()
    );
    assert!(store.resolve(&st1.token).is_none());
    assert!(
        store.resolve(&st2.token).is_some(),
        "delayed observe_idle_close must not revoke load with world_seq > close_seq (Subcase 1b)"
    );

    // --- Subcase 2b: load commits BEFORE close (L < C), observe_idle_close runs BEFORE delayed commit_staged. ---
    let (l3, st3) = canonical.rewrite_inbound_phase2(load_rpc("l-3", "s-2b", "/repo/a"));
    let st3 = st3.expect("staged tok3");
    let load_seq3 = actor.observe_stdin_and_commit(l3, |_| {});
    let _ = actor.observe_stdout_line(r#"{"jsonrpc":"2.0","id":"l-3","result":{}}"#, false);
    let close_seq3 = actor
        .try_authorize_and_record_idle_close(None, "s-2b", close_rpc("c-3", "s-2b"), None, |_| {})
        .expect("close after load");
    assert!(load_seq3 < close_seq3);
    assert!(
        canonical
            .observe_idle_close("s-2b", close_seq3, 0)
            .is_none()
    );
    canonical.ctx_binding().commit_staged(&st3, load_seq3);
    assert!(
        store.resolve(&st3.token).is_none(),
        "delayed commit_staged for load ordered before close must self-revoke (Subcase 2b)"
    );
}

#[test]
fn staged_prefix_and_out_of_order_loads_respect_world_order_and_agent_isolation() {
    crate::agent_mcp_inject::set_local_mcp_port(19458);
    let store = McpContextTokenStore::default();
    let canonical = CanonicalSessionTracker::new("codex", None);
    canonical.attach_ctx_tokens("codex".to_owned(), store.clone());
    let actor = AgentSessionActor::default();

    // --- Out-of-order concurrent session/load commits (L1 < L2, L2 commits first). ---
    let (la, sta) = canonical.rewrite_inbound_phase2(load_rpc("l-a", "s-oo", "/repo/a"));
    let (lb, stb) = canonical.rewrite_inbound_phase2(load_rpc("l-b", "s-oo", "/repo/a"));
    let (sta, stb) = (sta.expect("sta"), stb.expect("stb"));
    let seq_a = actor.observe_stdin_and_commit(la, |_| {});
    let seq_b = actor.observe_stdin_and_commit(lb, |_| {});
    assert!(seq_a < seq_b);
    canonical.ctx_binding().commit_staged(&stb, seq_b);
    canonical.ctx_binding().commit_staged(&sta, seq_a);
    assert!(store.resolve(&sta.token).is_none());
    assert!(store.resolve(&stb.token).is_some());

    // --- Durable-run prefix token bound before close_session_if_idle survives C < L. ---
    let run_tok = store.issue(McpCorrelationContext {
        run_id: "run-wake-1".to_owned(),
        session_id: "s-run".to_owned(),
        agent_id: "codex".to_owned(),
        cwd: "/repo/a".to_owned(),
    });
    let _prefix_guard = canonical.bind_rpc_prefix_ctx_token("rs-run-wake-", &run_tok);
    let max_seq_run = canonical.current_ctx_token_seq();
    let (l_run, st_run) =
        canonical.rewrite_inbound_phase2(load_rpc("rs-run-wake-load", "s-run", "/repo/a"));
    let st_run = st_run.expect("staged prefix token");
    assert_eq!(st_run.token, run_tok);
    let close_seq_run = actor.observe_stdin_and_commit(close_rpc("c-run", "s-run"), |_| {});
    let load_seq_run = actor.observe_stdin_and_commit(l_run, |_| {});
    assert!(
        canonical
            .observe_idle_close("s-run", close_seq_run, max_seq_run)
            .is_none()
    );
    canonical.ctx_binding().commit_staged(&st_run, load_seq_run);
    assert!(
        store.resolve(&run_tok).is_some(),
        "waking durable-run prefix token must survive concurrent idle close ordered before its load"
    );

    // --- Cross-agent isolation on shared McpContextTokenStore. ---
    let other = CanonicalSessionTracker::new("claude", None);
    other.attach_ctx_tokens("claude".to_owned(), store.clone());
    let other_tok = store.issue(McpCorrelationContext {
        run_id: String::new(),
        session_id: "s-shared".to_owned(),
        agent_id: "claude".to_owned(),
        cwd: "/repo/b".to_owned(),
    });
    assert!(
        canonical
            .observe_idle_close("s-shared", 999, u64::MAX)
            .is_none()
    );
    assert!(
        store.resolve(&other_tok).is_some(),
        "closing a session on one agent must never revoke another agent's token"
    );
}

#[test]
fn rejected_staged_session_load_preserves_active_turn_token_and_revokes_staged_token() {
    crate::agent_mcp_inject::set_local_mcp_port(19459);
    let store = McpContextTokenStore::default();
    let canonical = CanonicalSessionTracker::new("codex", None);
    canonical.attach_ctx_tokens("codex".to_owned(), store.clone());
    let actor = AgentSessionActor::default();

    // 1. Initial session/load commits tok1 on s-toctou.
    let (init_rewritten, staged1) =
        canonical.rewrite_inbound_phase2(load_rpc("init-toctou-1", "s-toctou", "/repo/x"));
    let staged1 = staged1.expect("staged1");
    let seq1 = actor
        .try_record_load_if_idle("s-toctou", json!("init-toctou-1"), init_rewritten, |_| {})
        .expect("initial load commits");
    canonical.ctx_binding().commit_staged(&staged1, seq1);
    let _ = actor.observe_stdout_line(
        r#"{"jsonrpc":"2.0","id":"init-toctou-1","result":{}}"#,
        false,
    );

    // 2. Concurrent turn starts on s-toctou right after another task passed the unlocked pre-check.
    actor.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":"p-1","method":"session/prompt","params":{"sessionId":"s-toctou","prompt":[]}}"#,
    );
    assert!(actor.turns().has_active_turn("s-toctou"));

    // 3. The racing send_session_load_if_idle runs rewrite_inbound_phase2 + observe_stdin_line_returning
    //    BEFORE try_record_load_if_idle sees the active turn and rejects it.
    let (race_rewritten, staged2) =
        canonical.rewrite_inbound_phase2(load_rpc("race-toctou-2", "s-toctou", "/repo/stale"));
    let staged2 = staged2.expect("staged2");
    assert!(
        store.resolve(&staged1.token).is_some(),
        "staging a candidate session/load must NOT evict the active turn's token"
    );
    assert!(
        canonical
            .observe_stdin_line_returning(&race_rewritten)
            .is_none()
    );
    let committed =
        actor.try_record_load_if_idle("s-toctou", json!("race-toctou-2"), race_rewritten, |_| {
            panic!("rejected load must not send to stdin")
        });
    assert!(committed.is_none());

    // 4. Aborting the rejected load cleans pending_load_ids AND revokes only staged2.
    canonical.abort_staged_load(&json!("race-toctou-2"), Some(&staged2));
    assert_eq!(
        store
            .resolve(&staged1.token)
            .expect("active turn's tok1 MUST survive rejected staged session/load")
            .session_id,
        "s-toctou"
    );
    assert!(
        store.resolve(&staged2.token).is_none(),
        "rejected staged session/load token MUST be revoked and not orphaned"
    );
    let _ = canonical.process_stdout_line(
        r#"{"jsonrpc":"2.0","id":"race-toctou-2","result":{}}"#.to_owned(),
        false,
    );
    assert!(canonical.session_cwd("s-toctou").is_none());

    // 5. A staged load token must not falsely supersede a finishing durable run on release_run_binding.
    let run_tok = store.issue(McpCorrelationContext {
        run_id: "run-fin-1".to_owned(),
        session_id: "s-run-fin".to_owned(),
        agent_id: "codex".to_owned(),
        cwd: "/repo/x".to_owned(),
    });
    let (_, staged_r) =
        canonical.rewrite_inbound_phase2(load_rpc("race-fin-1", "s-run-fin", "/repo/x"));
    let staged_r = staged_r.expect("staged_r");
    store.release_run_binding("run-fin-1");
    canonical.abort_staged_load(&json!("race-fin-1"), Some(&staged_r));
    let demoted = store
        .resolve(&run_tok)
        .expect("demoted run token must not be superseded by an uncommitted staged load");
    assert_eq!(demoted.run_id, "");
    assert_eq!(demoted.session_id, "s-run-fin");
}
