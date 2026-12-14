//! Persistent ACP child-process supervisor loop (`supervise_agent` / `run_once`) coordinating
//! subprocess spawn, stdio pipes, `agent.env` injection, and immediate host-requested restarts.

use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::{Mutex as AsyncMutex, mpsc, oneshot, watch};
use tracing::{error, info, warn};

use crate::agent_env::apply_tokio_agent_env;
use crate::agent_state::read_bounded_line_lossy;
pub(crate) use crate::agent_supervisor_state::SupervisorState;
use crate::env_file::user_home_dir;
use crate::terminal::{TerminalManager, terminate_child_tree};

const MAX_AGENT_STDOUT_LINE_BYTES: usize = 16 * 1024 * 1024;
const MAX_AGENT_STDERR_LINE_BYTES: usize = 64 * 1024;
const STREAM_DRAIN_TIMEOUT: Duration = Duration::from_millis(200);
const RESTART_DELAY: Duration = Duration::from_secs(2);

pub(crate) struct SpawnTarget {
    pub(crate) agent_id: Option<String>,
    pub(crate) command: String,
    pub(crate) args: Vec<String>,
    pub(crate) cwd: Option<PathBuf>,
}

enum RunOnceOutcome {
    Exited(Result<()>),
    RestartRequested,
}

fn is_shutdown(rx: &watch::Receiver<bool>) -> bool {
    *rx.borrow() || rx.has_changed().is_err()
}

async fn drain_stale_stdin(stdin_rx: &Arc<AsyncMutex<mpsc::Receiver<String>>>) {
    let mut rx = stdin_rx.lock().await;
    while rx.try_recv().is_ok() {}
}

async fn wait_restart_backoff(
    agent_id: Option<&str>,
    shutdown_rx: &mut watch::Receiver<bool>,
    restart_rx: &mut watch::Receiver<u64>,
) -> bool {
    warn!(
        ?agent_id,
        delay_secs = RESTART_DELAY.as_secs(),
        "Restarting persistent ACP agent process"
    );
    tokio::select! {
        () = tokio::time::sleep(RESTART_DELAY) => true,
        changed = shutdown_rx.changed() => !(changed.is_err() || *shutdown_rx.borrow()),
        changed = restart_rx.changed() => {
            if changed.is_ok() {
                info!(?agent_id, "Immediate restart requested during backoff");
            }
            true
        }
    }
}

pub(crate) async fn supervise_agent(
    target: SpawnTarget,
    stdin_rx: Arc<AsyncMutex<mpsc::Receiver<String>>>,
    mut shutdown_rx: watch::Receiver<bool>,
    mut restart_rx: watch::Receiver<u64>,
    st: SupervisorState,
) {
    let mut is_restart = false;
    loop {
        if is_shutdown(&shutdown_rx) {
            break;
        }
        let _ = restart_rx.borrow_and_update();
        if is_restart {
            drain_stale_stdin(&stdin_rx).await;
            st.reset_child_state();
        }
        is_restart = true;

        let terminal_mgr = TerminalManager::default();
        let immediate = match run_once(
            &target,
            &stdin_rx,
            &mut shutdown_rx,
            &mut restart_rx,
            &terminal_mgr,
            &st,
        )
        .await
        {
            RunOnceOutcome::Exited(Ok(())) => {
                info!(agent_id = ?target.agent_id, "ACP agent process exited cleanly");
                false
            }
            RunOnceOutcome::Exited(Err(err)) => {
                error!(agent_id = ?target.agent_id, error = %err, "ACP agent process failed");
                false
            }
            RunOnceOutcome::RestartRequested => {
                info!(agent_id = ?target.agent_id, "Restarting ACP agent subprocess on host request");
                true
            }
        };

        st.mark_running(false);
        st.reset_child_state();
        terminal_mgr.close().await;
        drain_stale_stdin(&stdin_rx).await;
        if is_shutdown(&shutdown_rx) {
            break;
        }
        if immediate {
            continue;
        }
        if !wait_restart_backoff(
            target.agent_id.as_deref(),
            &mut shutdown_rx,
            &mut restart_rx,
        )
        .await
        {
            break;
        }
    }
}

fn resolve_spawn_cwd(cwd: Option<&PathBuf>) -> Option<PathBuf> {
    let dir = cwd?;
    if dir.is_dir() {
        return Some(dir.clone());
    }
    warn!(
        missing_cwd = %dir.display(),
        "Configured ACP spawn cwd does not exist on disk; falling back to home directory"
    );
    user_home_dir().filter(|p| p.is_dir())
}

async fn drain_or_abort(task: &mut tokio::task::JoinHandle<()>) {
    if tokio::time::timeout(STREAM_DRAIN_TIMEOUT, &mut *task)
        .await
        .is_err()
    {
        task.abort();
    }
}

async fn write_ndjson_line(stdin: &mut tokio::process::ChildStdin, line: &str) -> Result<()> {
    stdin.write_all(line.as_bytes()).await?;
    stdin.write_all(b"\n").await?;
    stdin.flush().await?;
    Ok(())
}

fn spawn_stderr_reader(child_stderr: tokio::process::ChildStderr) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut reader = BufReader::new(child_stderr);
        let mut buf = Vec::new();
        while let Ok(Some(line)) =
            read_bounded_line_lossy(&mut reader, &mut buf, MAX_AGENT_STDERR_LINE_BYTES).await
        {
            if !line.trim().is_empty() {
                warn!(target: "acp_stderr", "{line}");
            }
        }
    })
}

async fn run_once(
    target: &SpawnTarget,
    stdin_rx: &Arc<AsyncMutex<mpsc::Receiver<String>>>,
    shutdown_rx: &mut watch::Receiver<bool>,
    restart_rx: &mut watch::Receiver<u64>,
    terminal_mgr: &TerminalManager,
    st: &SupervisorState,
) -> RunOnceOutcome {
    let mut cmd = Command::new(&target.command);
    cmd.args(&target.args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);
    apply_tokio_agent_env(&mut cmd, target.agent_id.as_deref());
    if let Some(dir) = resolve_spawn_cwd(target.cwd.as_ref()) {
        cmd.current_dir(dir);
    }

    let mut child = match cmd
        .spawn()
        .with_context(|| format!("failed to spawn ACP command `{}`", target.command))
    {
        Ok(c) => c,
        Err(err) => return RunOnceOutcome::Exited(Err(err)),
    };
    let child_pid = child.id();
    info!(
        pid = ?child_pid,
        agent_id = ?target.agent_id,
        command = %target.command,
        args = ?target.args,
        "Spawned persistent ACP agent process"
    );

    let (Some(mut child_stdin), Some(child_stdout), Some(child_stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        terminate_child_tree(&mut child, child_pid).await;
        let _ = child.wait().await;
        return RunOnceOutcome::Exited(Err(anyhow!("ACP child process stdio not piped")));
    };
    st.mark_running(true);
    let mut stderr_task = spawn_stderr_reader(child_stderr);
    let (out_st, stdout_term_mgr, child_gen) = (
        st.clone(),
        terminal_mgr.clone(),
        st.sessions.current_child_gen(),
    );
    let mut stdout_task = tokio::spawn(async move {
        let mut reader = BufReader::new(child_stdout);
        let mut buf = Vec::new();
        while let Ok(Some(line)) =
            read_bounded_line_lossy(&mut reader, &mut buf, MAX_AGENT_STDOUT_LINE_BYTES).await
        {
            out_st.handle_stdout_line_for_gen(child_gen, line, &stdout_term_mgr);
        }
    });
    let writer_rx = Arc::clone(stdin_rx);
    let (writer_err_tx, mut writer_err_rx) = oneshot::channel::<Result<()>>();
    let stdin_task = tokio::spawn(async move {
        let mut rx = writer_rx.lock().await;
        let outcome = loop {
            let Some(line) = rx.recv().await else {
                break Ok(());
            };
            if let Err(err) = write_ndjson_line(&mut child_stdin, &line).await {
                break Err(anyhow!("failed writing to ACP stdin: {err}"));
            }
        };
        let _ = writer_err_tx.send(outcome);
    });

    let outcome = tokio::select! {
        writer_res = &mut writer_err_rx => {
            terminate_child_tree(&mut child, child_pid).await;
            let _ = child.wait().await;
            RunOnceOutcome::Exited(writer_res.unwrap_or(Ok(())))
        }
        status = child.wait() => RunOnceOutcome::Exited(match status {
            Ok(exit) if exit.success() => Ok(()),
            Ok(exit) => Err(anyhow!("ACP child exited with status {exit}")),
            Err(err) => Err(anyhow!("error waiting for ACP child: {err}")),
        }),
        changed = shutdown_rx.changed() => {
            if changed.is_err() || *shutdown_rx.borrow() {
                terminate_child_tree(&mut child, child_pid).await;
                let _ = child.wait().await;
            }
            RunOnceOutcome::Exited(Ok(()))
        }
        changed = restart_rx.changed() => {
            terminate_child_tree(&mut child, child_pid).await;
            let _ = child.wait().await;
            if changed.is_ok() { RunOnceOutcome::RestartRequested } else { RunOnceOutcome::Exited(Ok(())) }
        }
    };

    stdin_task.abort();
    drain_or_abort(&mut stdout_task).await;
    drain_or_abort(&mut stderr_task).await;
    outcome
}
