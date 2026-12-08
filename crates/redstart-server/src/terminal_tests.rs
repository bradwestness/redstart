use super::*;

#[tokio::test]
async fn runs_command_captures_output_and_waits_for_exit() {
    let mgr = TerminalManager::default();
    let create_req = json!({
        "jsonrpc": "2.0",
        "id": 10,
        "method": "terminal/create",
        "params": { "command": "echo", "args": ["hello-redstart"] }
    })
    .to_string();
    let create_resp: Value = serde_json::from_str(
        &mgr.try_handle_agent_request(&create_req)
            .await
            .expect("handled create"),
    )
    .expect("valid json");
    let term_id = create_resp["result"]["terminalId"]
        .as_str()
        .expect("terminalId")
        .to_owned();

    let wait_req = json!({
        "jsonrpc": "2.0",
        "id": 11,
        "method": "terminal/wait_for_exit",
        "params": { "terminalId": term_id }
    })
    .to_string();
    let wait_resp: Value = serde_json::from_str(
        &mgr.try_handle_agent_request(&wait_req)
            .await
            .expect("handled wait"),
    )
    .expect("valid json");
    assert_eq!(wait_resp["result"]["exitCode"], 0);

    let out_req = json!({
        "jsonrpc": "2.0",
        "id": 12,
        "method": "terminal/output",
        "params": { "terminalId": term_id }
    })
    .to_string();
    let out_resp: Value = serde_json::from_str(
        &mgr.try_handle_agent_request(&out_req)
            .await
            .expect("handled output"),
    )
    .expect("valid json");
    assert!(
        out_resp["result"]["output"]
            .as_str()
            .unwrap_or("")
            .contains("hello-redstart")
    );

    let release_req = json!({
        "jsonrpc": "2.0",
        "id": 13,
        "method": "terminal/release",
        "params": { "terminalId": term_id }
    })
    .to_string();
    assert!(mgr.try_handle_agent_request(&release_req).await.is_some());
}

#[tokio::test]
async fn close_seals_manager_and_rejects_subsequent_creates_without_spawning() {
    let sentinel = std::env::temp_dir().join(format!(
        "redstart-term-close-sentinel-{}.txt",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&sentinel);

    let mgr = TerminalManager::default();
    mgr.close().await;

    let create_req = json!({
        "jsonrpc": "2.0",
        "id": 99,
        "method": "terminal/create",
        "params": {
            "command": "sh",
            "args": ["-c", format!("echo leaked > {}", sentinel.display())]
        }
    })
    .to_string();
    let resp: Value = serde_json::from_str(
        &mgr.try_handle_agent_request(&create_req)
            .await
            .expect("handled create"),
    )
    .expect("valid json");
    assert!(
        resp.get("error").is_some(),
        "closed manager must reject terminal/create with error: {resp}"
    );
    assert!(
        !sentinel.exists(),
        "closed manager must never spawn command"
    );
    assert!(mgr.state.lock().await.entries.is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn close_racing_with_concurrent_creates_leaves_zero_entries_and_slots() {
    let mgr = TerminalManager::default();
    let mut tasks = Vec::new();
    for i in 0..16 {
        let m = mgr.clone();
        tasks.push(tokio::spawn(async move {
            let req = json!({
                "jsonrpc": "2.0",
                "id": 500 + i,
                "method": "terminal/create",
                "params": { "command": "sleep", "args": ["30"] }
            })
            .to_string();
            let _ = m.try_handle_agent_request(&req).await;
        }));
    }
    mgr.close().await;
    for t in tasks {
        let _ = t.await;
    }
    assert!(
        mgr.state.lock().await.entries.is_empty(),
        "no entries may be inserted into a closed TerminalManager"
    );
    // Poll until all monitor tasks finish dropping their permits.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while mgr.slots.available_permits() < MAX_CONCURRENT_TERMINALS {
        assert!(
            tokio::time::Instant::now() < deadline,
            "slot permits leaked after close(): available={}",
            mgr.slots.available_permits()
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
