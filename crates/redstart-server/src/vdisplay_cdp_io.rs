//! CDP WebSocket I/O pump, trailing-edge frame coalescing, cross-origin screencast re-arming,
//! and viewer-gated screenshot watchdog for [`crate::vdisplay_cdp::ChromiumCdpBackend`].

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use futures_util::{SinkExt, StreamExt};
use redstart_protocol::virtual_display::{MAX_VDISPLAY_PLAINTEXT_BYTES, VideoFrameFormat};
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tokio_tungstenite::tungstenite::Message as WsMsg;
use tracing::debug;

use crate::vdisplay_backend::CapturedFrame;
use crate::vdisplay_cdp_proc::ChildGuard;

pub(crate) const DEFAULT_WATCHDOG_INTERVAL: Duration = Duration::from_millis(500);
const CDP_WRITE_TIMEOUT: Duration = Duration::from_secs(10);
const INTERNAL_SCREENSHOT_STALE_TIMEOUT: Duration = Duration::from_secs(10);
const REARM_DEBOUNCE_INTERVAL: Duration = Duration::from_millis(150);
/// Upper bound strictly below Chromium `crdtp`'s `int32_t` (`2_147_483_647`) ID ceiling.
const MAX_CDP_INT32_ID: u32 = 2_000_000_000;
const MAX_BASE64_FRAME_BYTES: usize = ((MAX_VDISPLAY_PLAINTEXT_BYTES / 3) + 1) * 4;

/// Allocates a strictly positive `int32`-safe CDP JSON-RPC command ID (`1..=2_000_000_000`).
pub(crate) fn alloc_cdp_id(counter: &AtomicU32) -> u32 {
    let raw = counter.fetch_add(1, Ordering::Relaxed);
    (raw % MAX_CDP_INT32_ID) + 1
}

/// Decodes and validates a non-empty bounded base64 JPEG frame payload.
pub(crate) fn decode_bounded_frame_b64(data_b64: &str) -> Option<Vec<u8>> {
    if data_b64.is_empty() || data_b64.len() > MAX_BASE64_FRAME_BYTES {
        return None;
    }
    let bytes = BASE64.decode(data_b64).ok()?;
    if bytes.is_empty() || bytes.len() + 16 > MAX_VDISPLAY_PLAINTEXT_BYTES {
        return None;
    }
    Some(bytes)
}

pub(crate) struct PendingRpc {
    pub(crate) id: u32,
    pub(crate) method: String,
    pub(crate) params: Value,
    pub(crate) reply: oneshot::Sender<Result<Value, String>>,
}

pub(crate) enum CdpIoCommand {
    Rpc(PendingRpc),
    RearmScreencastAndCapture,
}

pub(crate) struct CdpSessionDims {
    pub(crate) width: u16,
    pub(crate) height: u16,
    pub(crate) quality: u8,
    pub(crate) url: String,
    pub(crate) title: String,
    pub(crate) latest_frame: Option<Arc<CapturedFrame>>,
}

pub(crate) struct CdpIoContext {
    pub(crate) cmd_rx: mpsc::Receiver<CdpIoCommand>,
    pub(crate) next_id: Arc<AtomicU32>,
    pub(crate) frame_tx: broadcast::Sender<Arc<CapturedFrame>>,
    pub(crate) frame_seq: Arc<AtomicU32>,
    pub(crate) state: Arc<Mutex<CdpSessionDims>>,
    pub(crate) guard: Arc<ChildGuard>,
    pub(crate) exit_tx: watch::Sender<bool>,
    pub(crate) min_frame_interval: Duration,
    pub(crate) watchdog_interval: Duration,
}

/// Serializes `frame_seq` allocation, `latest_frame` update, and `frame_tx` broadcast under
/// `state`'s lock so concurrent screenshot RPCs and screencast frames can never invert order.
pub(crate) fn publish_captured_frame(
    state: &Mutex<CdpSessionDims>,
    frame_seq: &AtomicU32,
    frame_tx: &broadcast::Sender<Arc<CapturedFrame>>,
    bytes: Vec<u8>,
    dedupe_identical: bool,
) -> Option<Arc<CapturedFrame>> {
    let mut guard = state.lock().ok()?;
    if dedupe_identical
        && guard
            .latest_frame
            .as_ref()
            .is_some_and(|prev| prev.payload == bytes)
    {
        return None;
    }
    let frame = Arc::new(CapturedFrame {
        format: VideoFrameFormat::Jpeg,
        width: guard.width,
        height: guard.height,
        seq: frame_seq.fetch_add(1, Ordering::Relaxed),
        payload: bytes,
    });
    guard.latest_frame = Some(Arc::clone(&frame));
    let _ = frame_tx.send(Arc::clone(&frame));
    Some(frame)
}

struct LoopState {
    inflight_rpc: HashMap<u32, oneshot::Sender<Result<Value, String>>>,
    inflight_screenshot: Option<(u32, Instant, u64)>,
    screencast_gen: u64,
    last_emit: Instant,
    last_probe: Instant,
    probe_backoff_mult: u32,
    last_rearm: Option<Instant>,
    pending_frame: Option<Vec<u8>>,
    pending_flush: Option<Pin<Box<tokio::time::Sleep>>>,
}

impl LoopState {
    fn new(min_frame_interval: Duration, watchdog_interval: Duration) -> Self {
        let now = Instant::now();
        Self {
            inflight_rpc: HashMap::new(),
            inflight_screenshot: None,
            screencast_gen: 0,
            last_emit: now.checked_sub(min_frame_interval).unwrap_or(now),
            last_probe: now.checked_sub(watchdog_interval).unwrap_or(now),
            probe_backoff_mult: 1,
            last_rearm: None,
            pending_frame: None,
            pending_flush: None,
        }
    }
}

async fn send_ws_text<S>(ws_tx: &mut S, payload: String) -> Result<(), ()>
where
    S: SinkExt<WsMsg> + Unpin,
{
    match tokio::time::timeout(CDP_WRITE_TIMEOUT, ws_tx.send(WsMsg::Text(payload.into()))).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(_)) | Err(_) => Err(()),
    }
}

fn emit_frame(ctx: &CdpIoContext, loop_st: &mut LoopState, bytes: Vec<u8>, dedupe_identical: bool) {
    if publish_captured_frame(
        &ctx.state,
        &ctx.frame_seq,
        &ctx.frame_tx,
        bytes,
        dedupe_identical,
    )
    .is_some()
    {
        loop_st.last_emit = Instant::now();
    }
}

async fn request_internal_screenshot<S>(
    ws_tx: &mut S,
    ctx: &CdpIoContext,
    loop_st: &mut LoopState,
) -> Result<(), ()>
where
    S: SinkExt<WsMsg> + Unpin,
{
    if let Some((_, started, _)) = loop_st.inflight_screenshot {
        if started.elapsed() < INTERNAL_SCREENSHOT_STALE_TIMEOUT {
            return Ok(());
        }
        loop_st.inflight_screenshot = None;
        loop_st.last_probe = Instant::now();
        loop_st.probe_backoff_mult = (loop_st.probe_backoff_mult.saturating_mul(2)).min(8);
    }
    let quality = ctx.state.lock().map_or(72, |st| st.quality);
    let id = alloc_cdp_id(&ctx.next_id);
    let payload = json!({
        "id": id,
        "method": "Page.captureScreenshot",
        "params": { "format": "jpeg", "quality": quality },
    })
    .to_string();
    loop_st.inflight_screenshot = Some((id, Instant::now(), loop_st.screencast_gen));
    send_ws_text(ws_tx, payload).await
}

async fn rearm_screencast<S>(
    ws_tx: &mut S,
    ctx: &CdpIoContext,
    loop_st: &mut LoopState,
    force: bool,
) -> Result<(), ()>
where
    S: SinkExt<WsMsg> + Unpin,
{
    if !force
        && loop_st
            .last_rearm
            .is_some_and(|t| t.elapsed() < REARM_DEBOUNCE_INTERVAL)
    {
        return Ok(());
    }
    loop_st.last_rearm = Some(Instant::now());
    let (w, h, quality) = ctx
        .state
        .lock()
        .map_or((1280, 800, 72), |st| (st.width, st.height, st.quality));
    let stop_id = alloc_cdp_id(&ctx.next_id);
    let stop_msg = json!({
        "id": stop_id,
        "method": "Page.stopScreencast",
        "params": {},
    })
    .to_string();
    send_ws_text(ws_tx, stop_msg).await?;

    let start_id = alloc_cdp_id(&ctx.next_id);
    let start_msg = json!({
        "id": start_id,
        "method": "Page.startScreencast",
        "params": {
            "format": "jpeg",
            "quality": quality,
            "maxWidth": w,
            "maxHeight": h,
            "everyNthFrame": 1,
        },
    })
    .to_string();
    send_ws_text(ws_tx, start_msg).await
}

async fn handle_cdp_message<S>(
    ws_tx: &mut S,
    ctx: &CdpIoContext,
    loop_st: &mut LoopState,
    val: &Value,
) -> Result<(), ()>
where
    S: SinkExt<WsMsg> + Unpin,
{
    if let Some(raw_id) = val.get("id").and_then(Value::as_u64)
        && let Ok(id) = u32::try_from(raw_id)
    {
        if let Some((shot_id, _, req_gen)) = loop_st.inflight_screenshot
            && id == shot_id
        {
            loop_st.inflight_screenshot = None;
            loop_st.last_probe = Instant::now();
            if val.get("error").is_none()
                && let Some(data_b64) = val.pointer("/result/data").and_then(Value::as_str)
                && let Some(bytes) = decode_bounded_frame_b64(data_b64)
            {
                loop_st.probe_backoff_mult = 1;
                if loop_st.pending_frame.is_none() && loop_st.screencast_gen == req_gen {
                    emit_frame(ctx, loop_st, bytes, true);
                }
            } else {
                loop_st.probe_backoff_mult = (loop_st.probe_backoff_mult.saturating_mul(2)).min(8);
            }
            return Ok(());
        }
        if let Some(tx) = loop_st.inflight_rpc.remove(&id) {
            if let Some(err) = val.get("error") {
                let msg = err
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("CDP error")
                    .to_owned();
                let _ = tx.send(Err(msg));
            } else {
                let _ = tx.send(Ok(val.get("result").cloned().unwrap_or(Value::Null)));
            }
        }
        return Ok(());
    }

    match val.get("method").and_then(Value::as_str) {
        Some("Page.screencastFrame") => {
            if let Some(params) = val.get("params") {
                if let Some(sid) = params.get("sessionId").and_then(Value::as_i64) {
                    let ack = json!({
                        "id": alloc_cdp_id(&ctx.next_id),
                        "method": "Page.screencastFrameAck",
                        "params": { "sessionId": sid },
                    })
                    .to_string();
                    send_ws_text(ws_tx, ack).await?;
                }
                if let Some(data_b64) = params.get("data").and_then(Value::as_str)
                    && let Some(bytes) = decode_bounded_frame_b64(data_b64)
                {
                    loop_st.screencast_gen = loop_st.screencast_gen.wrapping_add(1);
                    loop_st.probe_backoff_mult = 1;
                    let now = Instant::now();
                    if now.duration_since(loop_st.last_emit) >= ctx.min_frame_interval {
                        loop_st.pending_frame = None;
                        loop_st.pending_flush = None;
                        emit_frame(ctx, loop_st, bytes, false);
                    } else {
                        loop_st.pending_frame = Some(bytes);
                        if loop_st.pending_flush.is_none() {
                            let target = loop_st.last_emit + ctx.min_frame_interval;
                            loop_st.pending_flush =
                                Some(Box::pin(tokio::time::sleep_until(target.into())));
                        }
                    }
                }
            }
        }
        Some("Page.loadEventFired") => {
            rearm_screencast(ws_tx, ctx, loop_st, false).await?;
            request_internal_screenshot(ws_tx, ctx, loop_st).await?;
        }
        Some("Page.frameNavigated") if val.pointer("/params/frame/parentId").is_none() => {
            if let Some(url) = val.pointer("/params/frame/url").and_then(Value::as_str)
                && !url.is_empty()
                && let Ok(mut st) = ctx.state.lock()
            {
                url.clone_into(&mut st.url);
            }
            rearm_screencast(ws_tx, ctx, loop_st, false).await?;
            request_internal_screenshot(ws_tx, ctx, loop_st).await?;
        }
        _ => {}
    }
    Ok(())
}

pub(crate) async fn run_cdp_io_loop(
    ws_stream: tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    mut ctx: CdpIoContext,
) {
    let (mut ws_tx, mut ws_rx) = ws_stream.split();
    let mut loop_st = LoopState::new(ctx.min_frame_interval, ctx.watchdog_interval);
    let mut watchdog = tokio::time::interval(ctx.watchdog_interval.max(Duration::from_millis(50)));
    watchdog.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    watchdog.tick().await;

    loop {
        tokio::select! {
            maybe_cmd = ctx.cmd_rx.recv() => {
                let Some(cmd) = maybe_cmd else { break };
                match cmd {
                    CdpIoCommand::Rpc(req) => {
                        if req.reply.is_closed() {
                            continue;
                        }
                        loop_st.inflight_rpc.retain(|_, tx| !tx.is_closed());
                        let payload = json!({
                            "id": req.id,
                            "method": req.method,
                            "params": req.params,
                        })
                        .to_string();
                        loop_st.inflight_rpc.insert(req.id, req.reply);
                        if send_ws_text(&mut ws_tx, payload).await.is_err() {
                            break;
                        }
                    }
                    CdpIoCommand::RearmScreencastAndCapture => {
                        if rearm_screencast(&mut ws_tx, &ctx, &mut loop_st, true).await.is_err()
                            || request_internal_screenshot(&mut ws_tx, &ctx, &mut loop_st).await.is_err()
                        {
                            break;
                        }
                    }
                }
            }
            () = async {
                if let Some(sleep) = loop_st.pending_flush.as_mut() {
                    sleep.await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {
                loop_st.pending_flush = None;
                if let Some(bytes) = loop_st.pending_frame.take() {
                    emit_frame(&ctx, &mut loop_st, bytes, false);
                }
            }
            _ = watchdog.tick() => {
                loop_st.inflight_rpc.retain(|_, tx| !tx.is_closed());
                let probe_gap = ctx.watchdog_interval.saturating_mul(loop_st.probe_backoff_mult);
                if ctx.frame_tx.receiver_count() > 0
                    && loop_st.pending_frame.is_none()
                    && loop_st.last_emit.elapsed() >= ctx.watchdog_interval
                    && loop_st.last_probe.elapsed() >= probe_gap
                    && request_internal_screenshot(&mut ws_tx, &ctx, &mut loop_st).await.is_err()
                {
                    break;
                }
            }
            maybe_msg = ws_rx.next() => {
                let Some(Ok(msg)) = maybe_msg else { break };
                let WsMsg::Text(text) = msg else { continue };
                let Ok(val) = serde_json::from_str::<Value>(text.as_str()) else { continue };
                if handle_cdp_message(&mut ws_tx, &ctx, &mut loop_st, &val).await.is_err() {
                    break;
                }
            }
        }
    }

    for (_, tx) in loop_st.inflight_rpc {
        let _ = tx.send(Err("CDP WebSocket closed".to_owned()));
    }
    ctx.guard.cleanup_async().await;
    let _ = ctx.exit_tx.send(true);
    debug!("CDP I/O loop exited");
}

#[cfg(test)]
#[path = "vdisplay_cdp_io_tests.rs"]
mod tests;
