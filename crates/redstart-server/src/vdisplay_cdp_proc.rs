//! Process lifecycle, isolated `--user-data-dir` profile management, and loopback `DevTools`
//! target discovery for [`crate::vdisplay_cdp::ChromiumCdpBackend`].

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Child;
use tokio::sync::watch;
use tracing::warn;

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
