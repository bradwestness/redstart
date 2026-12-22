//! Process lifecycle, isolated `--user-data-dir` profile management, loopback `DevTools`
//! target discovery, and CDP WebSocket I/O pump for [`crate::vdisplay_cdp::ChromiumCdpBackend`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use futures_util::{SinkExt, StreamExt};
use redstart_protocol::virtual_display::{MAX_VDISPLAY_PLAINTEXT_BYTES, VideoFrameFormat};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Child;
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tokio_tungstenite::tungstenite::Message as WsMsg;
use tracing::{debug, warn};

use crate::vdisplay_backend::CapturedFrame;

pub(crate) const CDP_STARTUP_TIMEOUT: Duration = Duration::from_secs(12);
const SENSITIVE_ENV_VARS: &[&str] = &[
    "REDSTART_TOKEN",
    "REDSTART_ENV_FILE",
    "AWS_SECRET_ACCESS_KEY",
    "AWS_SESSION_TOKEN",
    "GITHUB_TOKEN",
    "GH_TOKEN",
    "OPENAI_API_KEY",
    "ANTHROPIC_API_KEY",
    "GEMINI_API_KEY",
];

static TEMP_DIR_SEQ: AtomicU64 = AtomicU64::new(1);

pub(crate) struct PendingRpc {
    pub(crate) id: u64,
    pub(crate) method: String,
    pub(crate) params: Value,
    pub(crate) reply: oneshot::Sender<Result<Value, String>>,
}

pub(crate) struct CdpSessionDims {
    pub(crate) width: u16,
    pub(crate) height: u16,
    pub(crate) url: String,
    pub(crate) title: String,
    pub(crate) latest_frame: Option<Arc<CapturedFrame>>,
}

pub(crate) struct TempProfileDirGuard {
    dir: Option<PathBuf>,
}

impl TempProfileDirGuard {
    pub(crate) fn new(dir: PathBuf) -> Self {
        Self { dir: Some(dir) }
    }

    pub(crate) fn path(&self) -> &Path {
        self.dir.as_deref().unwrap_or_else(|| Path::new(""))
    }

    pub(crate) fn disarm(mut self) -> PathBuf {
        self.dir.take().unwrap_or_default()
    }
}

impl Drop for TempProfileDirGuard {
    fn drop(&mut self) {
        if let Some(dir) = self.dir.take() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

pub(crate) struct ChildGuard {
    pid: Option<u32>,
    user_data_dir: PathBuf,
    child: Mutex<Option<Child>>,
    cleaned: AtomicBool,
    cleanup_done_tx: watch::Sender<bool>,
    cleanup_done_rx: watch::Receiver<bool>,
}

impl ChildGuard {
    pub(crate) fn new(pid: Option<u32>, user_data_dir: PathBuf, child: Child) -> Arc<Self> {
        let (cleanup_done_tx, cleanup_done_rx) = watch::channel(false);
        Arc::new(Self {
            pid,
            user_data_dir,
            child: Mutex::new(Some(child)),
            cleaned: AtomicBool::new(false),
            cleanup_done_tx,
            cleanup_done_rx,
        })
    }

    fn signal_process_group(pid: Option<u32>) {
        #[cfg(unix)]
        if let Some(pid) = pid
            && let Ok(raw_pid) = i32::try_from(pid)
            && let Some(pgid) = rustix::process::Pid::from_raw(raw_pid)
        {
            let _ = rustix::process::kill_process_group(pgid, rustix::process::Signal::KILL);
        }
        #[cfg(not(unix))]
        let _ = pid;
    }

    pub(crate) fn cleanup(&self) {
        if self.cleaned.swap(true, Ordering::AcqRel) {
            return;
        }
        Self::signal_process_group(self.pid);
        if let Ok(mut guard) = self.child.lock()
            && let Some(mut child) = guard.take()
        {
            let _ = child.start_kill();
        }
        let _ = std::fs::remove_dir_all(&self.user_data_dir);
        let _ = self.cleanup_done_tx.send(true);
    }

    /// Kills the process group, reaps the browser leader process, and retries temp-dir deletion
    /// inside an un-cancellable task so concurrent callers or task aborts never leak resources.
    pub(crate) async fn cleanup_async(&self) {
        if !self.cleaned.swap(true, Ordering::AcqRel) {
            let pid = self.pid;
            let dir = self.user_data_dir.clone();
            let child = self.child.lock().ok().and_then(|mut g| g.take());
            let done_tx = self.cleanup_done_tx.clone();
            tokio::spawn(async move {
                Self::signal_process_group(pid);
                if let Some(mut child) = child {
                    let _ = child.start_kill();
                    let _ = tokio::time::timeout(Duration::from_secs(3), child.wait()).await;
                }
                let _ = tokio::task::spawn_blocking(move || remove_dir_with_retries(&dir)).await;
                let _ = done_tx.send(true);
            });
        }
        let mut rx = self.cleanup_done_rx.clone();
        let _ = rx.wait_for(|&done| done).await;
    }
}

fn remove_dir_with_retries(dir: &Path) {
    for attempt in 0..10 {
        match std::fs::remove_dir_all(dir) {
            Ok(()) => return,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return,
            Err(_) if attempt < 9 => std::thread::sleep(Duration::from_millis(50)),
            Err(err) => {
                warn!(path = %dir.display(), error = %err, "Failed deleting virtual display profile dir");
                return;
            }
        }
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        self.cleanup();
    }
}

pub(crate) fn build_chromium_command(
    binary: &Path,
    user_data_dir: &Path,
    width: u16,
    height: u16,
) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new(binary);
    for secret_var in SENSITIVE_ENV_VARS {
        cmd.env_remove(secret_var);
    }
    cmd.args([
        "--headless=new",
        "--remote-debugging-port=0",
        "--remote-debugging-address=127.0.0.1",
        "--disable-gpu",
        "--no-first-run",
        "--no-default-browser-check",
        "--disable-extensions",
        "--disable-sync",
        "--mute-audio",
        "--disable-background-networking",
        "--disable-component-update",
        "--disable-dev-shm-usage",
        "--metrics-recording-only",
        "--password-store=basic",
        "--use-mock-keychain",
    ])
    .arg(format!("--user-data-dir={}", user_data_dir.display()))
    .arg(format!("--window-size={width},{height}"))
    .arg("about:blank")
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::piped())
    .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);
    cmd
}

pub(crate) fn create_isolated_profile_dir() -> Result<PathBuf, String> {
    let seq = TEMP_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
    let mut rand_bytes = [0u8; 8];
    let _ = getrandom::fill(&mut rand_bytes);
    let suffix = u64::from_le_bytes(rand_bytes);
    let dir = std::env::temp_dir().join(format!(
        "redstart-vdisplay-{}-{seq}-{suffix:016x}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("failed creating isolated browser profile dir: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    }
    Ok(dir)
}

pub(crate) async fn wait_for_devtools_port(
    stderr: tokio::process::ChildStderr,
) -> Result<u16, String> {
    let mut lines = BufReader::new(stderr).lines();
    tokio::time::timeout(CDP_STARTUP_TIMEOUT, async {
        while let Ok(Some(line)) = lines.next_line().await {
            if let Some(pos) = line.find("ws://127.0.0.1:") {
                let after = &line[pos + "ws://127.0.0.1:".len()..];
                let port_str = after.split('/').next().unwrap_or("");
                if let Ok(port) = port_str.parse::<u16>() {
                    tokio::spawn(async move { while let Ok(Some(_)) = lines.next_line().await {} });
                    return Ok(port);
                }
            }
        }
        Err("headless Chromium exited before advertising loopback DevTools port".to_owned())
    })
    .await
    .map_err(|_| "timed out waiting for headless Chromium DevTools port".to_owned())?
}

pub(crate) async fn resolve_page_ws_url(port: u16) -> Result<String, String> {
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build()
        .map_err(|e| format!("failed building loopback HTTP client: {e}"))?;
    let list_url = format!("http://127.0.0.1:{port}/json/list");
    for _ in 0..10 {
        if let Ok(resp) = client.get(&list_url).send().await
            && let Ok(targets) = resp.json::<Vec<Value>>().await
            && let Some(ws) = targets
                .iter()
                .find(|t| t.get("type").and_then(Value::as_str) == Some("page"))
                .and_then(|t| t.get("webSocketDebuggerUrl"))
                .and_then(Value::as_str)
            && ws.starts_with(&format!("ws://127.0.0.1:{port}/"))
        {
            return Ok(ws.to_owned());
        }
        tokio::time::sleep(Duration::from_millis(80)).await;
    }
    warn!(port, "Could not locate CDP page target");
    Err("could not find loopback CDP page target".to_owned())
}

pub(crate) struct CdpIoContext {
    pub(crate) rpc_rx: mpsc::Receiver<PendingRpc>,
    pub(crate) frame_tx: broadcast::Sender<Arc<CapturedFrame>>,
    pub(crate) frame_seq: Arc<AtomicU32>,
    pub(crate) state: Arc<Mutex<CdpSessionDims>>,
    pub(crate) guard: Arc<ChildGuard>,
    pub(crate) exit_tx: watch::Sender<bool>,
    pub(crate) min_frame_interval: Duration,
}

pub(crate) async fn run_cdp_io_loop(
    ws_stream: tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    mut ctx: CdpIoContext,
) {
    let (mut ws_tx, mut ws_rx) = ws_stream.split();
    let mut inflight: HashMap<u64, oneshot::Sender<Result<Value, String>>> = HashMap::new();
    let mut last_emit = Instant::now()
        .checked_sub(ctx.min_frame_interval)
        .unwrap_or_else(Instant::now);

    loop {
        tokio::select! {
            maybe_rpc = ctx.rpc_rx.recv() => {
                let Some(req) = maybe_rpc else { break };
                let payload = json!({
                    "id": req.id,
                    "method": req.method,
                    "params": req.params,
                })
                .to_string();
                inflight.insert(req.id, req.reply);
                if ws_tx.send(WsMsg::Text(payload.into())).await.is_err() {
                    break;
                }
            }
            maybe_msg = ws_rx.next() => {
                let Some(Ok(msg)) = maybe_msg else { break };
                let WsMsg::Text(text) = msg else { continue };
                let Ok(val) = serde_json::from_str::<Value>(text.as_str()) else { continue };
                if let Some(id) = val.get("id").and_then(Value::as_u64) {
                    if let Some(tx) = inflight.remove(&id) {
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
                    continue;
                }
                if val.get("method").and_then(Value::as_str) == Some("Page.screencastFrame")
                    && let Some(params) = val.get("params")
                {
                    if let Some(sid) = params.get("sessionId").and_then(Value::as_i64) {
                        let ack = json!({
                            "id": 9_000_000_000_u64.saturating_add(u64::try_from(sid.max(0)).unwrap_or(0)),
                            "method": "Page.screencastFrameAck",
                            "params": { "sessionId": sid },
                        })
                        .to_string();
                        if ws_tx.send(WsMsg::Text(ack.into())).await.is_err() {
                            break;
                        }
                    }
                    let now = Instant::now();
                    if now.duration_since(last_emit) < ctx.min_frame_interval {
                        continue;
                    }
                    if let Some(data_b64) = params.get("data").and_then(Value::as_str)
                        && let Ok(bytes) = BASE64.decode(data_b64)
                        && bytes.len() + 16 <= MAX_VDISPLAY_PLAINTEXT_BYTES
                    {
                        last_emit = now;
                        let (w, h) = ctx.state.lock().map_or((1280, 800), |s| (s.width, s.height));
                        let frame = Arc::new(CapturedFrame {
                            format: VideoFrameFormat::Jpeg,
                            width: w,
                            height: h,
                            seq: ctx.frame_seq.fetch_add(1, Ordering::Relaxed),
                            payload: bytes,
                        });
                        if let Ok(mut st) = ctx.state.lock() {
                            st.latest_frame = Some(Arc::clone(&frame));
                        }
                        let _ = ctx.frame_tx.send(frame);
                    }
                }
            }
        }
    }

    for (_, tx) in inflight {
        let _ = tx.send(Err("CDP WebSocket closed".to_owned()));
    }
    ctx.guard.cleanup_async().await;
    let _ = ctx.exit_tx.send(true);
    debug!("CDP I/O loop exited");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temp_profile_dir_guard_deletes_dir_on_drop_unless_disarmed() {
        let leaked_path = create_isolated_profile_dir().expect("create dir");
        assert!(leaked_path.exists());
        {
            let _guard = TempProfileDirGuard::new(leaked_path.clone());
        }
        assert!(
            !leaked_path.exists(),
            "TempProfileDirGuard must clean up temp dir on drop"
        );

        let kept_path = create_isolated_profile_dir().expect("create dir 2");
        let disarmed = {
            let guard = TempProfileDirGuard::new(kept_path.clone());
            guard.disarm()
        };
        assert_eq!(disarmed, kept_path);
        assert!(kept_path.exists(), "disarmed guard must keep dir");
        let _ = std::fs::remove_dir_all(kept_path);
    }

    #[tokio::test]
    async fn child_guard_cleanup_async_reaps_child_and_deletes_profile_dir() {
        let dir = create_isolated_profile_dir().expect("create dir");
        std::fs::write(dir.join("SingletonLock"), b"lock").expect("write marker");
        #[cfg(unix)]
        let mut cmd = {
            let mut c = tokio::process::Command::new("sh");
            c.args(["-c", "sleep 30"]).process_group(0);
            c
        };
        #[cfg(not(unix))]
        let mut cmd = {
            let mut c = tokio::process::Command::new("cmd");
            c.args(["/C", "timeout /T 30 /NOBREAK"]);
            c
        };
        let child = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn sleep");
        let pid = child.id();
        let guard = ChildGuard::new(pid, dir.clone(), child);

        let g1 = Arc::clone(&guard);
        let g2 = Arc::clone(&guard);
        let ((), ()) = tokio::join!(g1.cleanup_async(), g2.cleanup_async());
        assert!(
            !dir.exists(),
            "cleanup_async must reap child and remove profile dir"
        );
    }
}
