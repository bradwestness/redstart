//! Deterministic `madsim` fault-injection simulation suite for the multiplexed
//! Remote-Agent Tunnel (`HostTunnelCore` <-> `ClientTunnelCore`).
//!
//! Runs natively inside `madsim`'s deterministic single-threaded discrete-event simulator under:
//! `RUSTFLAGS="--cfg madsim" MADSIM_TEST_NUM=20 cargo test -p redstart-server --test madsim_remote_tunnel`
//! and under standard Tokio via `cargo test -p redstart-server --test madsim_remote_tunnel`.

use std::collections::{HashMap, HashSet};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use madsim::rand::Rng;
use redstart_server::remote_tunnel_client_core::{
    CONNECTION_INTERRUPTED_ERROR, ClientTunnelCore, ClientWsRpcPlan, WsRpcHandler,
};
use redstart_server::remote_tunnel_host_core::{HostTunnelCore, WsRpcOutcome};
use redstart_server::remote_tunnel_proto::TunnelFrame;
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};

#[cfg(madsim)]
type SimJoinHandle<T> = madsim::task::JoinHandle<T>;
#[cfg(not(madsim))]
type SimJoinHandle<T> = tokio::task::JoinHandle<T>;

#[cfg(madsim)]
fn sim_spawn<F>(fut: F) -> SimJoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    madsim::task::spawn(fut)
}

#[cfg(not(madsim))]
fn sim_spawn<F>(fut: F) -> SimJoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    tokio::spawn(fut)
}

#[cfg(madsim)]
async fn sim_sleep(dur: Duration) {
    madsim::time::sleep(dur).await;
}

#[cfg(not(madsim))]
async fn sim_sleep(dur: Duration) {
    tokio::time::sleep(dur).await;
}

#[cfg(madsim)]
async fn sim_timeout<F: Future>(dur: Duration, fut: F) -> Result<F::Output, ()> {
    madsim::time::timeout(dur, fut).await.map_err(|_| ())
}

#[cfg(not(madsim))]
async fn sim_timeout<F: Future>(dur: Duration, fut: F) -> Result<F::Output, ()> {
    tokio::time::timeout(dur, fut).await.map_err(|_| ())
}

async fn sim_call_ws_rpc(
    host: &HostTunnelCore,
    session_id: Option<String>,
    tool: String,
    args: Value,
    idempotent: bool,
    timeout: Duration,
) -> WsRpcOutcome {
    let (rpc_id, rx, send_now) = match host.begin_ws_rpc(session_id, tool, args, idempotent) {
        Ok(v) => v,
        Err(msg) => return WsRpcOutcome::err(msg),
    };
    if let Some((out, frame)) = send_now {
        let _ = out.send(frame).await;
    }
    match sim_timeout(timeout, rx).await {
        Ok(Ok(outcome)) => outcome,
        Ok(Err(_)) => WsRpcOutcome::err("remote workspace tool call cancelled"),
        Err(()) => {
            host.cancel_ws_rpc(&rpc_id);
            WsRpcOutcome::err("remote workspace tool call timed out")
        }
    }
}

fn sim_dispatch_ws_rpc_req(
    client: &ClientTunnelCore,
    rpc_id: String,
    session_id: Option<String>,
    tool: String,
    args: Value,
    idempotent: bool,
    replay: bool,
) {
    match client.plan_ws_rpc_req(&rpc_id, idempotent, replay) {
        ClientWsRpcPlan::SendImmediate(frame, Some(out)) => {
            sim_spawn(async move {
                let _ = out.send(frame).await;
            });
        }
        ClientWsRpcPlan::SendImmediate(_, None) => {}
        ClientWsRpcPlan::AttachExisting {
            epoch,
            result_rx: mut rx,
        } => {
            let this = client.clone();
            sim_spawn(async move {
                let frame = loop {
                    if let Some(done) = rx.borrow().clone() {
                        break done;
                    }
                    if rx.changed().await.is_err() {
                        return;
                    }
                };
                if let Some(out) = this.current_outbound_for_epoch(epoch) {
                    let _ = out.send(frame).await;
                }
            });
        }
        ClientWsRpcPlan::Execute {
            epoch,
            handler,
            cancel_rx,
            result_tx,
        } => {
            let this = client.clone();
            sim_spawn(async move {
                let outcome = handler.execute(session_id, tool, args, cancel_rx).await;
                let (out, frame) =
                    this.finish_ws_rpc_req(rpc_id, idempotent, epoch, outcome, &result_tx);
                if let Some(out) = out {
                    let _ = out.send(frame).await;
                }
            });
        }
    }
}

struct SimRng(u64);

impl SimRng {
    fn from_madsim() -> Self {
        let mut s: u64 = madsim::rand::thread_rng().r#gen();
        if s == 0 {
            s = 0x9e37_79b9_7f4a_7c15;
        }
        Self(s)
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn gen_bool(&mut self, num: u64, den: u64) -> bool {
        (self.next_u64() % den) < num
    }

    fn gen_range(&mut self, lo: usize, hi_exclusive: usize) -> usize {
        let span = (hi_exclusive - lo).max(1);
        lo + usize::try_from(self.next_u64() % u64::try_from(span).unwrap_or(1)).unwrap_or(0)
    }
}

#[derive(Clone, Default)]
struct CountingWsHandler {
    counts: Arc<Mutex<HashMap<String, usize>>>,
    cancelled_keys: Arc<Mutex<HashSet<String>>>,
    delay: Duration,
    wait_for_cancel: Arc<AtomicBool>,
}

impl CountingWsHandler {
    fn count_for(&self, key: &str) -> usize {
        self.counts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(key)
            .copied()
            .unwrap_or(0)
    }

    fn was_cancelled(&self, key: &str) -> bool {
        self.cancelled_keys
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(key)
    }

    fn total_execs(&self) -> usize {
        self.counts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .values()
            .sum()
    }
}

impl WsRpcHandler for CountingWsHandler {
    fn execute(
        &self,
        _session_id: Option<String>,
        tool: String,
        args: Value,
        mut cancel_rx: watch::Receiver<bool>,
    ) -> Pin<Box<dyn Future<Output = WsRpcOutcome> + Send>> {
        let counts = Arc::clone(&self.counts);
        let cancelled = Arc::clone(&self.cancelled_keys);
        let delay = self.delay;
        let wait_for_cancel = self.wait_for_cancel.load(Ordering::Relaxed);
        Box::pin(async move {
            let key = args
                .get("key")
                .and_then(Value::as_str)
                .unwrap_or("default")
                .to_owned();
            {
                let mut map = counts
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                *map.entry(key.clone()).or_insert(0) += 1;
            }
            if wait_for_cancel {
                if !*cancel_rx.borrow() {
                    let _ = cancel_rx.changed().await;
                }
                cancelled
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .insert(key);
                return WsRpcOutcome::err("cancelled");
            }
            if !delay.is_zero() {
                tokio::select! {
                    () = sim_sleep(delay) => {}
                    _ = cancel_rx.changed(), if !*cancel_rx.borrow() => {
                        cancelled
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .insert(key);
                        return WsRpcOutcome::err("cancelled");
                    }
                }
            }
            WsRpcOutcome::ok(json!({ "tool": tool, "key": key, "text": format!("ok:{key}") }))
        })
    }
}

struct SimLinkHandle {
    link_gen: u64,
    drop_tx: watch::Sender<bool>,
    host_to_client_task: SimJoinHandle<()>,
    client_to_host_task: SimJoinHandle<()>,
}

impl SimLinkHandle {
    async fn sever(self, host: &HostTunnelCore, client: &ClientTunnelCore) {
        self.drop_tx.send_replace(true);
        let _ = self.host_to_client_task.await;
        let _ = self.client_to_host_task.await;
        host.detach_link(self.link_gen);
        client.set_outbound(None);
    }
}

#[derive(Clone, Copy, Default)]
struct LinkFaultConfig {
    drop_h2c_ws_rpc_req: bool,
    drop_c2h_ws_rpc_res: bool,
    override_after_seq: Option<u64>,
}

#[allow(clippy::too_many_lines)]
fn connect_sim_link(
    host: &HostTunnelCore,
    client: &ClientTunnelCore,
    delivered_acp: Arc<Mutex<Vec<(u64, String)>>>,
    faults: LinkFaultConfig,
) -> SimLinkHandle {
    let (h2c_tx, mut h2c_rx) = mpsc::channel::<TunnelFrame>(512);
    let (c2h_tx, mut c2h_rx) = mpsc::channel::<TunnelFrame>(512);
    let (drop_tx, drop_rx) = watch::channel(false);

    let after_seq = faults
        .override_after_seq
        .unwrap_or_else(|| client.last_received_seq());
    let (link_gen, initial_frames) = host
        .attach_link(after_seq, h2c_tx)
        .expect("attach_link on open tunnel");
    client.set_outbound(Some(c2h_tx.clone()));

    let client_h2c = client.clone();
    let mut h2c_drop = drop_rx.clone();
    let c2h_ack_tx = c2h_tx;
    let host_to_client_task = sim_spawn(async move {
        let mut queue = initial_frames.into_iter();
        loop {
            let next_frame = if let Some(f) = queue.next() {
                Some(f)
            } else {
                tokio::select! {
                    f = h2c_rx.recv() => f,
                    _ = h2c_drop.changed() => None,
                }
            };
            let Some(frame) = next_frame else { break };
            if *h2c_drop.borrow() {
                break;
            }
            match frame {
                TunnelFrame::AcpOut { seq, line } => {
                    if let Some(accepted) = client_h2c.accept_acp_out(seq, line) {
                        delivered_acp
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .push((seq, accepted));
                        let _ = c2h_ack_tx.try_send(TunnelFrame::AcpAck { seq });
                    }
                }
                TunnelFrame::WsRpcReq {
                    rpc_id,
                    session_id,
                    tool,
                    args,
                    idempotent,
                    replay,
                } => {
                    if faults.drop_h2c_ws_rpc_req {
                        continue;
                    }
                    sim_dispatch_ws_rpc_req(
                        &client_h2c,
                        rpc_id,
                        session_id,
                        tool,
                        args,
                        idempotent,
                        replay,
                    );
                }
                TunnelFrame::WsRpcCancel { rpc_id } => {
                    client_h2c.handle_ws_rpc_cancel(&rpc_id);
                }
                TunnelFrame::Ping { ts_ms } => {
                    let _ = c2h_ack_tx.try_send(TunnelFrame::Pong { ts_ms });
                }
                _ => {}
            }
        }
    });

    let host_c2h = host.clone();
    let mut c2h_drop = drop_rx;
    let client_to_host_task = sim_spawn(async move {
        loop {
            let frame = tokio::select! {
                f = c2h_rx.recv() => f,
                _ = c2h_drop.changed() => None,
            };
            let Some(frame) = frame else { break };
            if *c2h_drop.borrow() {
                break;
            }
            match frame {
                TunnelFrame::AcpAck { seq } => host_c2h.handle_acp_ack(seq),
                TunnelFrame::WsRpcRes {
                    rpc_id,
                    ok,
                    content,
                    error,
                } => {
                    if faults.drop_c2h_ws_rpc_res {
                        continue;
                    }
                    host_c2h.handle_ws_rpc_res(&rpc_id, WsRpcOutcome { ok, content, error });
                }
                _ => {}
            }
        }
    });

    SimLinkHandle {
        link_gen,
        drop_tx,
        host_to_client_task,
        client_to_host_task,
    }
}

async fn poll_until(predicate: impl Fn() -> bool, max_steps: usize) {
    for _ in 0..max_steps {
        if predicate() {
            return;
        }
        sim_sleep(Duration::from_millis(5)).await;
    }
    assert!(predicate(), "timed out waiting for simulation condition");
}

#[madsim::test]
async fn madsim_forward_acp_replay_and_dedup_across_random_drops() {
    let mut rng = SimRng::from_madsim();
    let host = HostTunnelCore::new("sim-fwd", "claude");
    let handler = Arc::new(CountingWsHandler::default());
    let client = ClientTunnelCore::new(handler);
    let delivered = Arc::new(Mutex::new(Vec::<(u64, String)>::new()));

    let mut link = Some(connect_sim_link(
        &host,
        &client,
        Arc::clone(&delivered),
        LinkFaultConfig::default(),
    ));

    let total_frames = 180u64;
    for seq in 1..=total_frames {
        host.push_acp_out(format!("msg-{seq}"));
        if rng.gen_bool(1, 14) {
            if let Some(active) = link.take() {
                active.sever(&host, &client).await;
            }
        } else if link.is_none() && rng.gen_bool(1, 3) {
            let stale = if rng.gen_bool(1, 2) {
                Some(client.last_received_seq().saturating_sub(5))
            } else {
                None
            };
            link = Some(connect_sim_link(
                &host,
                &client,
                Arc::clone(&delivered),
                LinkFaultConfig {
                    override_after_seq: stale,
                    ..LinkFaultConfig::default()
                },
            ));
        }
        if seq % 15 == 0 {
            sim_sleep(Duration::from_millis(2)).await;
        }
    }

    if link.is_none() {
        link = Some(connect_sim_link(
            &host,
            &client,
            Arc::clone(&delivered),
            LinkFaultConfig::default(),
        ));
    }

    poll_until(
        || {
            delivered
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .len()
                == usize::try_from(total_frames).unwrap_or(0)
        },
        400,
    )
    .await;

    let items = delivered
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    assert_eq!(items.len(), usize::try_from(total_frames).unwrap_or(0));
    for (idx, (seq, line)) in items.iter().enumerate() {
        let expected = u64::try_from(idx + 1).unwrap_or(0);
        assert_eq!(*seq, expected, "ACP seq must remain strictly monotonic");
        assert_eq!(line, &format!("msg-{expected}"));
    }

    if let Some(active) = link.take() {
        active.sever(&host, &client).await;
    }
}

#[madsim::test]
#[allow(clippy::too_many_lines, clippy::similar_names)]
async fn madsim_mutating_reverse_rpcs_enforce_at_most_once() {
    let host = HostTunnelCore::new("sim-mut", "claude");
    let handler = Arc::new(CountingWsHandler::default());
    let client = ClientTunnelCore::new(handler.clone());
    let delivered = Arc::new(Mutex::new(Vec::new()));

    // Subcase A: Reply dropped after Host A executed `ws_edit` -> cached result recovered, exec_count == 1.
    let link_a = connect_sim_link(
        &host,
        &client,
        Arc::clone(&delivered),
        LinkFaultConfig {
            drop_c2h_ws_rpc_res: true,
            ..LinkFaultConfig::default()
        },
    );
    let host_a = host.clone();
    let call_a = sim_spawn(async move {
        sim_call_ws_rpc(
            &host_a,
            Some("s1".to_owned()),
            "ws_edit".to_owned(),
            json!({"key": "lost-reply"}),
            false,
            Duration::from_secs(5),
        )
        .await
    });
    poll_until(|| handler.count_for("lost-reply") == 1, 200).await;
    sim_sleep(Duration::from_millis(10)).await;
    link_a.sever(&host, &client).await;

    let link_a2 = connect_sim_link(
        &host,
        &client,
        Arc::clone(&delivered),
        LinkFaultConfig::default(),
    );
    let res_a = call_a.await.expect("join call_a");
    assert!(res_a.ok, "cached mutating result should recover cleanly");
    assert_eq!(res_a.content["key"], "lost-reply");
    assert_eq!(handler.count_for("lost-reply"), 1);
    link_a2.sever(&host, &client).await;

    // Subcase B: Request lost before reaching Host A -> CONNECTION_INTERRUPTED_ERROR and exec_count == 0.
    let link_b = connect_sim_link(
        &host,
        &client,
        Arc::clone(&delivered),
        LinkFaultConfig {
            drop_h2c_ws_rpc_req: true,
            ..LinkFaultConfig::default()
        },
    );
    let host_b = host.clone();
    let call_b = sim_spawn(async move {
        sim_call_ws_rpc(
            &host_b,
            Some("s1".to_owned()),
            "ws_exec".to_owned(),
            json!({"key": "lost-req"}),
            false,
            Duration::from_secs(5),
        )
        .await
    });
    sim_sleep(Duration::from_millis(20)).await;
    link_b.sever(&host, &client).await;

    let link_b2 = connect_sim_link(
        &host,
        &client,
        Arc::clone(&delivered),
        LinkFaultConfig::default(),
    );
    let res_b = call_b.await.expect("join call_b");
    assert!(!res_b.ok);
    assert_eq!(res_b.error.as_deref(), Some(CONNECTION_INTERRUPTED_ERROR));
    assert_eq!(handler.count_for("lost-req"), 0);
    link_b2.sever(&host, &client).await;

    // Subcase C: Mutating RPC queued while disconnected (`ever_sent == false`) executes once after connect.
    let host_c = host.clone();
    let call_c = sim_spawn(async move {
        sim_call_ws_rpc(
            &host_c,
            Some("s1".to_owned()),
            "ws_write".to_owned(),
            json!({"key": "queued-offline"}),
            false,
            Duration::from_secs(5),
        )
        .await
    });
    sim_sleep(Duration::from_millis(20)).await;
    let link_c = connect_sim_link(
        &host,
        &client,
        Arc::clone(&delivered),
        LinkFaultConfig::default(),
    );
    let res_c = call_c.await.expect("join call_c");
    assert!(res_c.ok);
    assert_eq!(handler.count_for("queued-offline"), 1);
    link_c.sever(&host, &client).await;

    // Subcase D: Slow mutating `ws_exec` still in-flight across reconnect -> attaches & completes once.
    let slow_handler = Arc::new(CountingWsHandler {
        delay: Duration::from_millis(120),
        ..CountingWsHandler::default()
    });
    let slow_host = HostTunnelCore::new("sim-inflight", "claude");
    let slow_client = ClientTunnelCore::new(slow_handler.clone());
    let link_d1 = connect_sim_link(
        &slow_host,
        &slow_client,
        Arc::clone(&delivered),
        LinkFaultConfig::default(),
    );
    let slow_host_clone = slow_host.clone();
    let call_d = sim_spawn(async move {
        sim_call_ws_rpc(
            &slow_host_clone,
            Some("s1".to_owned()),
            "ws_exec".to_owned(),
            json!({"key": "slow-exec"}),
            false,
            Duration::from_secs(5),
        )
        .await
    });
    poll_until(|| slow_handler.count_for("slow-exec") == 1, 200).await;
    link_d1.sever(&slow_host, &slow_client).await;
    let link_d2 = connect_sim_link(
        &slow_host,
        &slow_client,
        Arc::clone(&delivered),
        LinkFaultConfig::default(),
    );
    let res_d = call_d.await.expect("join call_d");
    assert!(res_d.ok);
    assert_eq!(slow_handler.count_for("slow-exec"), 1);
    link_d2.sever(&slow_host, &slow_client).await;
}

#[madsim::test]
async fn madsim_grace_expiry_and_cancellation_propagate_cleanly() {
    let host = HostTunnelCore::new("sim-cancel", "claude");
    let handler = Arc::new(CountingWsHandler {
        wait_for_cancel: Arc::new(AtomicBool::new(true)),
        ..CountingWsHandler::default()
    });
    let client = ClientTunnelCore::new(handler.clone());
    let delivered = Arc::new(Mutex::new(Vec::new()));
    let link = connect_sim_link(&host, &client, delivered, LinkFaultConfig::default());

    let outcome = sim_call_ws_rpc(
        &host,
        Some("s1".to_owned()),
        "ws_exec".to_owned(),
        json!({"key": "hang-cmd"}),
        false,
        Duration::from_millis(60),
    )
    .await;
    assert!(!outcome.ok);
    assert!(outcome.error.as_deref().unwrap_or("").contains("timed out"));
    poll_until(|| handler.was_cancelled("hang-cmd"), 200).await;
    link.sever(&host, &client).await;

    let host2 = HostTunnelCore::new("sim-grace", "claude");
    let h2 = Arc::new(CountingWsHandler::default());
    let c2 = ClientTunnelCore::new(h2);
    let d2 = Arc::new(Mutex::new(Vec::new()));
    let l1 = connect_sim_link(&host2, &c2, Arc::clone(&d2), LinkFaultConfig::default());
    let old_gen = l1.link_gen;
    l1.sever(&host2, &c2).await;

    let parked_host = host2.clone();
    let parked_call = sim_spawn(async move {
        sim_call_ws_rpc(
            &parked_host,
            Some("s1".to_owned()),
            "ws_read".to_owned(),
            json!({"key": "parked"}),
            true,
            Duration::from_secs(5),
        )
        .await
    });
    sim_sleep(Duration::from_millis(15)).await;
    assert!(host2.expire_if_still_disconnected(old_gen, "grace expired"));
    let parked_res = parked_call.await.expect("join parked_call");
    assert!(!parked_res.ok);
    assert_eq!(parked_res.error.as_deref(), Some("grace expired"));
}

#[madsim::test]
#[allow(clippy::too_many_lines)]
async fn madsim_randomized_multiplexed_chaos_fuzz() {
    let mut rng = SimRng::from_madsim();
    let host = HostTunnelCore::new("sim-chaos", "claude");
    let handler = Arc::new(CountingWsHandler {
        delay: Duration::from_millis(8),
        ..CountingWsHandler::default()
    });
    let client = ClientTunnelCore::new(handler.clone());
    let delivered = Arc::new(Mutex::new(Vec::<(u64, String)>::new()));

    let mut link = Some(connect_sim_link(
        &host,
        &client,
        Arc::clone(&delivered),
        LinkFaultConfig::default(),
    ));

    let mut read_tasks = Vec::new();
    let mut mut_tasks = Vec::new();
    let mut acp_sent = 0u64;

    for step in 0..40usize {
        let burst = rng.gen_range(1, 5);
        for _ in 0..burst {
            acp_sent += 1;
            host.push_acp_out(format!("chaos-{acp_sent}"));
        }

        let h_read = host.clone();
        let read_key = format!("read-{step}");
        read_tasks.push((
            read_key.clone(),
            sim_spawn(async move {
                sim_call_ws_rpc(
                    &h_read,
                    Some("s-chaos".to_owned()),
                    "ws_read".to_owned(),
                    json!({"key": read_key}),
                    true,
                    Duration::from_secs(6),
                )
                .await
            }),
        ));

        if step % 3 == 0 {
            let h_mut = host.clone();
            let mut_key = format!("mut-{step}");
            mut_tasks.push((
                mut_key.clone(),
                sim_spawn(async move {
                    sim_call_ws_rpc(
                        &h_mut,
                        Some("s-chaos".to_owned()),
                        "ws_edit".to_owned(),
                        json!({"key": mut_key}),
                        false,
                        Duration::from_secs(6),
                    )
                    .await
                }),
            ));
        }

        if rng.gen_bool(1, 4) {
            if let Some(active) = link.take() {
                active.sever(&host, &client).await;
            }
            sim_sleep(Duration::from_millis(12)).await;
            let drop_reply = rng.gen_bool(1, 3);
            link = Some(connect_sim_link(
                &host,
                &client,
                Arc::clone(&delivered),
                LinkFaultConfig {
                    drop_c2h_ws_rpc_res: drop_reply,
                    ..LinkFaultConfig::default()
                },
            ));
        } else {
            sim_sleep(Duration::from_millis(6)).await;
        }
    }

    if let Some(active) = link.take() {
        active.sever(&host, &client).await;
    }
    let clean_link = connect_sim_link(
        &host,
        &client,
        Arc::clone(&delivered),
        LinkFaultConfig::default(),
    );

    for (key, handle) in read_tasks {
        let res = handle.await.expect("join read task");
        assert!(res.ok, "idempotent read `{key}` failed: {:?}", res.error);
        assert_eq!(res.content["key"], key);
    }

    for (key, handle) in mut_tasks {
        let res = handle.await.expect("join mut task");
        let execs = handler.count_for(&key);
        assert!(
            execs <= 1,
            "mutating RPC `{key}` double-executed ({execs} times)"
        );
        if res.ok {
            assert_eq!(execs, 1);
            assert_eq!(res.content["key"], key);
        }
    }

    poll_until(
        || {
            delivered
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .len()
                == usize::try_from(acp_sent).unwrap_or(0)
        },
        600,
    )
    .await;
    let items = delivered
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    for (idx, (seq, line)) in items.iter().enumerate() {
        let expected = u64::try_from(idx + 1).unwrap_or(0);
        assert_eq!(*seq, expected);
        assert_eq!(line, &format!("chaos-{expected}"));
    }
    assert!(handler.total_execs() >= 40);

    clean_link.sever(&host, &client).await;
}

#[madsim::test]
async fn madsim_resumed_false_reset_backpressure_and_closed_reject() {
    // 1. After peer restart (`resumed: false`), client.reset() clears stale seq so fresh seq=1 delivers.
    let host1 = HostTunnelCore::new("sim-reset", "claude");
    let handler = Arc::new(CountingWsHandler::default());
    let client = ClientTunnelCore::new(handler);
    let delivered = Arc::new(Mutex::new(Vec::<(u64, String)>::new()));
    let l1 = connect_sim_link(
        &host1,
        &client,
        Arc::clone(&delivered),
        LinkFaultConfig::default(),
    );
    for i in 1..=5 {
        host1.push_acp_out(format!("old-{i}"));
    }
    poll_until(
        || {
            delivered
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .len()
                == 5
        },
        200,
    )
    .await;
    l1.sever(&host1, &client).await;
    assert_eq!(client.last_received_seq(), 5);

    client.reset();
    assert_eq!(client.last_received_seq(), 0);
    let host2 = HostTunnelCore::new("sim-reset", "claude");
    let l2 = connect_sim_link(
        &host2,
        &client,
        Arc::clone(&delivered),
        LinkFaultConfig::default(),
    );
    host2.push_acp_out("fresh-1".to_owned());
    poll_until(
        || {
            delivered
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .last()
                .is_some_and(|(s, line)| *s == 1 && line == "fresh-1")
        },
        200,
    )
    .await;
    l2.sever(&host2, &client).await;

    // 2. Backpressure on full outbound channel detaches stalled link instead of dropping seq K.
    let bp_host = HostTunnelCore::new("sim-bp", "claude");
    let (tiny_tx, _never_read_rx) = mpsc::channel::<TunnelFrame>(2);
    assert!(bp_host.attach_link(0, tiny_tx).is_some());
    bp_host.push_acp_out("f1".to_owned());
    bp_host.push_acp_out("f2".to_owned());
    bp_host.push_acp_out("f3".to_owned());
    assert!(
        !bp_host.is_connected(),
        "full channel must detach stalled link so Host A reconnects & replays without gaps"
    );

    // 3. Closed tunnel refuses attach_link.
    bp_host.close_and_fail_pending("closed");
    let (tx2, _rx2) = mpsc::channel::<TunnelFrame>(8);
    assert!(bp_host.attach_link(0, tx2).is_none());
}
