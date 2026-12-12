use std::collections::HashMap;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_tungstenite::accept_async;
use tokio_tungstenite::tungstenite::Message;

use crate::{RedstartClient, RedstartError, RedstartEvent, RedstartEventListener};

struct RecordingListener {
    events: Arc<StdMutex<Vec<RedstartEvent>>>,
}

impl RedstartEventListener for RecordingListener {
    fn on_event(&self, event: RedstartEvent) {
        self.events.lock().expect("lock events").push(event);
    }
}

fn client_with_control_timeout(
    url: String,
    listener: Box<dyn RedstartEventListener>,
    control_rpc_timeout: Duration,
) -> Arc<RedstartClient> {
    let mut client = Arc::try_unwrap(RedstartClient::new(url, None, listener))
        .ok()
        .expect("unique arc");
    client.control_rpc_timeout = control_rpc_timeout;
    Arc::new(client)
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn prompt_response_events_preserve_strict_websocket_wire_order() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");

    let server_task = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        let mut ws = accept_async(stream).await.expect("ws handshake");

        if let Some(Ok(Message::Text(req))) = ws.next().await {
            let v: Value = serde_json::from_str(req.as_str()).expect("valid json");
            let id = v["id"].as_u64().expect("rpc id");
            // Send prompt response followed IMMEDIATELY by a subsequent turn's TextDelta without waiting.
            ws.send(Message::Text(
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "stopReason": "end_turn",
                        "usage": { "inputTokens": 100, "outputTokens": 25, "totalTokens": 125 }
                    }
                })
                .to_string()
                .into(),
            ))
            .await
            .expect("send prompt response");
            ws.send(Message::Text(
                json!({
                    "jsonrpc": "2.0",
                    "method": "session/update",
                    "params": {
                        "sessionId": "s-wire",
                        "update": {
                            "sessionUpdate": "agent_message_chunk",
                            "content": { "type": "text", "text": "turn-2-delta" }
                        }
                    }
                })
                .to_string()
                .into(),
            ))
            .await
            .expect("send follow-up delta");
        }
        while ws.next().await.is_some() {}
    });

    let events = Arc::new(StdMutex::new(Vec::new()));
    let client = RedstartClient::new(
        format!("ws://{addr}/acp"),
        None,
        Box::new(RecordingListener {
            events: Arc::clone(&events),
        }),
    );
    client.connect().await.expect("connect");

    client
        .send_prompt("s-wire".to_owned(), "turn 1".to_owned())
        .await
        .expect("send_prompt");

    // Wait briefly for the follow-up TextDelta frame to be dispatched too.
    let mut snapshot = Vec::new();
    for _ in 0..40 {
        snapshot.clone_from(&events.lock().expect("lock"));
        if snapshot
            .iter()
            .any(|e| matches!(e, RedstartEvent::TextDelta { text, .. } if text == "turn-2-delta"))
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let usage_idx = snapshot
        .iter()
        .position(|e| {
            matches!(
                e,
                RedstartEvent::UsageUpdated {
                    session_id: Some(sid),
                    used_tokens: 125,
                    ..
                } if sid == "s-wire"
            )
        })
        .expect("UsageUpdated emitted");
    let turn_fin_idx = snapshot
        .iter()
        .position(|e| {
            matches!(
                e,
                RedstartEvent::TurnFinished {
                    session_id,
                    stop_reason: Some(r),
                } if session_id == "s-wire" && r == "end_turn"
            )
        })
        .expect("TurnFinished emitted");
    let next_delta_idx = snapshot
        .iter()
        .position(|e| matches!(e, RedstartEvent::TextDelta { text, .. } if text == "turn-2-delta"))
        .expect("follow-up TextDelta emitted");

    assert!(
        usage_idx < turn_fin_idx && turn_fin_idx < next_delta_idx,
        "response events must precede subsequent WS frames (usage={usage_idx}, finish={turn_fin_idx}, delta={next_delta_idx}): {snapshot:?}"
    );

    client.disconnect().await;
    server_task.abort();
}

#[tokio::test]
async fn control_plane_rpc_times_out_when_acp_child_stalls_on_live_ws() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");

    let server_task = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        let mut ws = accept_async(stream).await.expect("ws handshake");
        // Keep WS alive and drain frames, but never answer RPCs.
        while ws.next().await.is_some() {}
    });

    let events = Arc::new(StdMutex::new(Vec::new()));
    let client = client_with_control_timeout(
        format!("ws://{addr}/acp"),
        Box::new(RecordingListener { events }),
        Duration::from_millis(80),
    );
    client.connect().await.expect("connect");

    let res = tokio::time::timeout(Duration::from_secs(1), client.list_sessions())
        .await
        .expect("list_sessions must honor control_rpc_timeout");
    assert!(matches!(
        res,
        Err(RedstartError::RequestFailed { reason }) if reason.contains("timed out")
    ));

    client.disconnect().await;
    server_task.abort();
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn set_config_option_only_falls_back_on_32601_and_flushes_events() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");

    let (methods_tx, mut methods_rx) = mpsc::channel::<String>(8);
    let server_task = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        let mut ws = accept_async(stream).await.expect("ws handshake");

        while let Some(Ok(Message::Text(req))) = ws.next().await {
            let v: Value = serde_json::from_str(req.as_str()).expect("valid json");
            let id = v["id"].as_u64().expect("id");
            let method = v["method"].as_str().unwrap_or_default().to_owned();
            let _ = methods_tx.send(method.clone()).await;

            let reply = if method == "session/set_config_option" {
                let val = v["params"]["value"].as_str().unwrap_or_default();
                if val == "unsupported-tier-model" {
                    // -32602 with English "not supported" must NOT trigger legacy fallback.
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": { "code": -32602, "message": "Model is not supported in this tier" }
                    })
                } else {
                    // -32601 Method not found MUST trigger legacy session/set_model fallback.
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": { "code": -32601, "message": "Method not found" }
                    })
                }
            } else if method == "session/set_model" {
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "configOptions": [{
                            "id": "model",
                            "name": "Model",
                            "currentValue": "fallback-model",
                            "options": [{ "value": "fallback-model", "name": "Fallback" }]
                        }]
                    }
                })
            } else {
                json!({ "jsonrpc": "2.0", "id": id, "result": {} })
            };

            ws.send(Message::Text(reply.to_string().into()))
                .await
                .expect("send reply");
        }
    });

    let events = Arc::new(StdMutex::new(Vec::new()));
    let client = RedstartClient::new(
        format!("ws://{addr}/acp"),
        None,
        Box::new(RecordingListener {
            events: Arc::clone(&events),
        }),
    );
    client.connect().await.expect("connect");

    // 1) -32602 with "not supported" returns error without calling session/set_model.
    let err = client
        .set_config_option(
            "s-cfg".to_owned(),
            "model".to_owned(),
            "unsupported-tier-model".to_owned(),
        )
        .await
        .expect_err("-32602 must fail without fallback");
    assert!(err.to_string().contains("not supported"));
    assert_eq!(
        methods_rx.recv().await.as_deref(),
        Some("session/set_config_option")
    );
    assert!(
        methods_rx.try_recv().is_err(),
        "must not send session/set_model on -32602"
    );

    // 2) -32601 triggers legacy session/set_model and flushes ConfigOptionsUpdated before returning!
    client
        .set_config_option(
            "s-cfg".to_owned(),
            "model".to_owned(),
            "fallback-model".to_owned(),
        )
        .await
        .expect("-32601 must fall back cleanly");
    assert_eq!(
        methods_rx.recv().await.as_deref(),
        Some("session/set_config_option")
    );
    assert_eq!(
        methods_rx.recv().await.as_deref(),
        Some("session/set_model")
    );

    // Because set_config_option flushes events before returning, the event is already delivered synchronously.
    let snapshot = events.lock().expect("lock").clone();
    assert!(
        snapshot.iter().any(|e| matches!(
            e,
            RedstartEvent::ConfigOptionsUpdated {
                session_id: Some(sid),
                options,
            } if sid == "s-cfg" && options.iter().any(|o| o.id == "model" && o.current_value == "fallback-model")
        )),
        "expected flushed ConfigOptionsUpdated immediately on return, got {snapshot:?}"
    );

    client.disconnect().await;
    server_task.abort();
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn respond_permission_raw_id_answers_snapshot_hydrated_and_prunes_mapping() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let (received_tx, mut received_rx) = mpsc::unbounded_channel::<Value>();

    let server_task = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        let mut ws = accept_async(stream).await.expect("ws accept");
        let live_req = r#"{"jsonrpc":"2.0","id":"perm-live","method":"session/request_permission","params":{"sessionId":"s-1","toolCall":{"title":"Live perm"},"options":[{"optionId":"allow_once","name":"Allow"}]}}"#;
        ws.send(Message::Text(live_req.into()))
            .await
            .expect("send live perm");
        for _ in 0..3 {
            if let Some(Ok(Message::Text(txt))) = ws.next().await {
                let val: Value = serde_json::from_str(&txt).expect("valid json");
                let _ = received_tx.send(val);
            }
        }
        let _ = ws.close(None).await;
    });

    let events = Arc::new(StdMutex::new(Vec::new()));
    let client = RedstartClient::new(
        format!("ws://{addr}/acp"),
        None,
        Box::new(RecordingListener {
            events: Arc::clone(&events),
        }),
    );
    client.connect().await.expect("connect");

    let mut live_handle = None;
    for _ in 0..40 {
        live_handle = events.lock().expect("lock").iter().find_map(|e| match e {
            RedstartEvent::PermissionRequest {
                request_id,
                request_id_json,
                ..
            } if request_id_json == "\"perm-live\"" => Some(*request_id),
            _ => None,
        });
        if live_handle.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    let live_handle = live_handle.expect("live permission received");

    client
        .respond_permission_raw_id("\"perm-live\"".to_owned(), Some("allow_once".to_owned()))
        .await
        .expect("respond live via raw id");
    let r1 = tokio::time::timeout(Duration::from_secs(1), received_rx.recv())
        .await
        .expect("recv r1")
        .expect("r1 value");
    assert_eq!(r1["id"], "perm-live");
    assert!(
        client
            .respond_permission(live_handle, Some("allow_once".to_owned()))
            .await
            .is_err(),
        "raw-id response must prune synthetic handle from permission_ids"
    );

    let mut answers = HashMap::new();
    answers.insert("0".to_owned(), "Proceed".to_owned());
    client
        .respond_permission_raw_id_with_answers(
            "-42".to_owned(),
            Some("proceed_once".to_owned()),
            answers,
        )
        .await
        .expect("respond snapshot negative id");
    let r2 = tokio::time::timeout(Duration::from_secs(1), received_rx.recv())
        .await
        .expect("recv r2")
        .expect("r2 value");
    assert_eq!(r2["id"], -42);
    assert_eq!(r2["result"]["answers"]["0"], "Proceed");

    client
        .respond_permission_raw_id("18446744073709551615".to_owned(), None)
        .await
        .expect("respond snapshot u64::MAX id");
    let r3 = tokio::time::timeout(Duration::from_secs(1), received_rx.recv())
        .await
        .expect("recv r3")
        .expect("r3 value");
    assert_eq!(r3["id"], 18_446_744_073_709_551_615u64);
    assert_eq!(r3["result"]["outcome"]["outcome"], "cancelled");

    assert!(
        client
            .respond_permission_raw_id("1.5".to_owned(), Some("allow_once".to_owned()))
            .await
            .is_err()
    );

    client.disconnect().await;
    server_task.await.expect("server task");
}
