//! Agent-blind interactive PTY session wrapper backed by `portable-pty`.
//!
//! Security & privacy invariants:
//! - Never connects to ACP agents, SQLite transcripts, FTS5, replay buffers, or log sinks.
//! - Never logs PTY input or output bytes at any tracing level.
//! - Disables persistent shell history on Unix (`ZDOTDIR` / `bash --rcfile` / `fish --private` +
//!   `SHELL_SESSIONS_DISABLE=1`) and Windows (`PSReadLine -HistorySaveStyle SaveNothing`).
//! - Terminates both the foreground process group and the shell process group on close/drop,
//!   reaping the child cleanly and removing ephemeral RC directories via RAII.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result};
use portable_pty::{Child, ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use redstart_protocol::clamp_pty_dimensions;
use redstart_protocol::pty_status::PtyStatusUpdate;
use tokio::sync::mpsc;
use zeroize::{Zeroize, Zeroizing};

#[path = "pty_process.rs"]
mod pty_process;

use crate::pty_osc_filter::Osc52QueryScrubber;

const PTY_READ_CHUNK_BYTES: usize = 8 * 1024;
const PTY_OUTPUT_CHANNEL_CAPACITY: usize = 64;
const PTY_INPUT_CHANNEL_CAPACITY: usize = 64;

/// RAII guard removing the ephemeral Unix RC directory even if spawn fails early.
struct EphemeralRcDir(PathBuf);

impl Drop for EphemeralRcDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Events emitted by the blocking PTY reader thread to the async WebSocket loop.
#[derive(Debug)]
pub enum PtyOutputEvent {
    Data(Vec<u8>),
    Status(PtyStatusUpdate),
    Exited(i32),
}

impl Drop for PtyOutputEvent {
    fn drop(&mut self) {
        if let Self::Data(bytes) = self {
            bytes.zeroize();
        }
    }
}

/// Live human-only interactive PTY session with bounded async I/O channels.
pub struct PtySession {
    shell_label: String,
    resolved_cwd: PathBuf,
    child_pid: Option<u32>,
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    killer: Mutex<Option<Box<dyn ChildKiller + Send + Sync>>>,
    stdin_tx: Option<mpsc::Sender<Zeroizing<Vec<u8>>>>,
    ephemeral_rc_dir: Option<EphemeralRcDir>,
}

impl PtySession {
    /// Spawns a privacy-hardened interactive shell in `cwd` with dimensions `(cols, rows)`.
    pub fn spawn(
        requested_cwd: Option<&str>,
        fallback_cwd: &Path,
        cols: u16,
        rows: u16,
    ) -> Result<(Self, mpsc::Receiver<PtyOutputEvent>)> {
        let (cols, rows) = clamp_pty_dimensions(cols, rows);
        let resolved_cwd = resolve_pty_cwd(requested_cwd, fallback_cwd);
        let (shell_program, shell_label, mut shell_args) = resolve_interactive_shell();

        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .context("failed to allocate host PTY")?;

        let mut cmd = CommandBuilder::new(&shell_program);
        cmd.cwd(&resolved_cwd);
        apply_private_shell_env(&mut cmd);

        #[cfg(unix)]
        let ephemeral_rc_dir =
            configure_unix_no_history_rc(&shell_label, &mut shell_args, &mut cmd);
        #[cfg(not(unix))]
        let ephemeral_rc_dir: Option<EphemeralRcDir> = None;

        for arg in &shell_args {
            cmd.arg(arg);
        }

        let mut child = pair
            .slave
            .spawn_command(cmd)
            .with_context(|| format!("failed to spawn shell `{shell_label}`"))?;
        drop(pair.slave);

        let child_pid = child.process_id();
        let killer = child.clone_killer();
        let reader = match pair.master.try_clone_reader() {
            Ok(r) => r,
            Err(err) => {
                kill_and_reap_child(&mut child);
                return Err(err).context("failed to clone PTY reader");
            }
        };
        let writer = match pair.master.take_writer() {
            Ok(w) => w,
            Err(err) => {
                kill_and_reap_child(&mut child);
                return Err(err).context("failed to acquire PTY writer");
            }
        };

        let (stdout_tx, stdout_rx) = mpsc::channel(PTY_OUTPUT_CHANNEL_CAPACITY);
        let (stdin_tx, stdin_rx) = mpsc::channel(PTY_INPUT_CHANNEL_CAPACITY);

        if let Err(err) = spawn_pty_writer_thread(writer, stdin_rx) {
            kill_and_reap_child(&mut child);
            return Err(err).context("failed to spawn PTY writer thread");
        }
        if let Err(err) = spawn_pty_reader_thread(reader, child, stdout_tx) {
            let mut k = killer;
            let _ = k.kill();
            return Err(err).context("failed to spawn PTY reader thread");
        }

        Ok((
            Self {
                shell_label,
                resolved_cwd,
                child_pid,
                master: Mutex::new(Some(pair.master)),
                killer: Mutex::new(Some(killer)),
                stdin_tx: Some(stdin_tx),
                ephemeral_rc_dir,
            },
            stdout_rx,
        ))
    }

    /// Returns the short shell display name (e.g., `"zsh"`, `"bash"`, `"pwsh"`).
    #[must_use]
    pub fn shell_label(&self) -> &str {
        &self.shell_label
    }

    /// Returns the resolved working directory string.
    #[must_use]
    pub fn cwd_display(&self) -> String {
        self.resolved_cwd.to_string_lossy().into_owned()
    }

    /// Clones the bounded stdin sender so an independent inbound task can forward keystrokes
    /// without borrowing `PtySession`.
    #[must_use]
    pub fn stdin_sender(&self) -> Option<mpsc::Sender<Zeroizing<Vec<u8>>>> {
        self.stdin_tx.clone()
    }

    /// Updates the PTY window dimensions.
    pub fn resize(&self, cols: u16, rows: u16) {
        let (cols, rows) = clamp_pty_dimensions(cols, rows);
        let Ok(guard) = self.master.lock() else {
            return;
        };
        if let Some(master) = guard.as_ref() {
            let _ = master.resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            });
        }
    }

    /// Returns the short executable name of the active foreground process if a child job is
    /// currently running in the PTY, or `None` when idle at the shell prompt.
    #[must_use]
    pub fn foreground_process(&self) -> Option<String> {
        #[cfg(unix)]
        let fg_pgrp = self
            .master
            .lock()
            .ok()
            .and_then(|g| g.as_ref().and_then(|m| m.process_group_leader()));
        #[cfg(not(unix))]
        let fg_pgrp = None;
        pty_process::detect_foreground_process(fg_pgrp, self.child_pid)
    }

    /// Explicitly terminates the foreground job, shell process group, and PTY descriptors.
    pub fn terminate(&mut self) {
        self.stdin_tx.take();

        #[cfg(unix)]
        let fg_pgrp = self
            .master
            .lock()
            .ok()
            .and_then(|g| g.as_ref().and_then(|m| m.process_group_leader()));

        #[cfg(unix)]
        pty_process::terminate_unix_process_groups(fg_pgrp, self.child_pid);

        if let Ok(mut guard) = self.killer.lock()
            && let Some(mut killer) = guard.take()
        {
            let _ = killer.kill();
        }
        if let Ok(mut guard) = self.master.lock() {
            guard.take();
        }
        self.ephemeral_rc_dir.take();
    }
}

impl Drop for PtySession {
    fn drop(&mut self) {
        self.terminate();
    }
}

fn kill_and_reap_child(child: &mut Box<dyn Child + Send + Sync>) {
    let _ = child.kill();
    let _ = child.wait();
}

fn spawn_pty_reader_thread(
    mut reader: Box<dyn Read + Send>,
    mut child: Box<dyn Child + Send + Sync>,
    tx: mpsc::Sender<PtyOutputEvent>,
) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name("redstart-pty-read".to_owned())
        .spawn(move || {
            let mut buf = vec![0u8; PTY_READ_CHUNK_BYTES];
            let mut scrubber = Osc52QueryScrubber::new();
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let clean_bytes = scrubber.filter_chunk(&buf[..n]);
                        let status_events = scrubber.take_status_events();
                        buf[..n].zeroize();
                        if !clean_bytes.is_empty()
                            && tx.blocking_send(PtyOutputEvent::Data(clean_bytes)).is_err()
                        {
                            kill_and_reap_child(&mut child);
                            return;
                        }
                        for status in status_events {
                            if tx.blocking_send(PtyOutputEvent::Status(status)).is_err() {
                                kill_and_reap_child(&mut child);
                                return;
                            }
                        }
                    }
                }
            }
            buf.zeroize();
            let trailing = scrubber.flush();
            if !trailing.is_empty() {
                let _ = tx.blocking_send(PtyOutputEvent::Data(trailing));
            }
            let exit_code = child
                .wait()
                .map_or(-1, |status| i32::try_from(status.exit_code()).unwrap_or(1));
            let _ = tx.blocking_send(PtyOutputEvent::Exited(exit_code));
        })
        .map(|_| ())
}

fn spawn_pty_writer_thread(
    mut writer: Box<dyn Write + Send>,
    mut rx: mpsc::Receiver<Zeroizing<Vec<u8>>>,
) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name("redstart-pty-write".to_owned())
        .spawn(move || {
            while let Some(chunk) = rx.blocking_recv() {
                let write_res = writer.write_all(&chunk).and_then(|()| writer.flush());
                drop(chunk);
                if write_res.is_err() {
                    break;
                }
            }
        })
        .map(|_| ())
}

fn resolve_pty_cwd(requested: Option<&str>, fallback: &Path) -> PathBuf {
    if let Some(raw) = requested.map(str::trim).filter(|s| !s.is_empty()) {
        let candidate = PathBuf::from(raw);
        if candidate.is_dir() {
            return std::fs::canonicalize(&candidate).unwrap_or(candidate);
        }
    }
    if fallback.is_dir() {
        return std::fs::canonicalize(fallback).unwrap_or_else(|_| fallback.to_path_buf());
    }
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
}

#[cfg(unix)]
fn resolve_interactive_shell() -> (String, String, Vec<String>) {
    let raw_shell = std::env::var("SHELL")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty() && Path::new(s).is_file())
        .unwrap_or_else(|| {
            if Path::new("/bin/zsh").is_file() {
                "/bin/zsh".to_owned()
            } else if Path::new("/bin/bash").is_file() {
                "/bin/bash".to_owned()
            } else {
                "/bin/sh".to_owned()
            }
        });
    let label = Path::new(&raw_shell)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("sh")
        .to_owned();
    let args = match label.as_str() {
        "fish" => vec!["--private".to_owned()],
        "zsh" | "bash" => vec!["-i".to_owned()],
        _ => Vec::new(),
    };
    (raw_shell, label, args)
}

#[cfg(windows)]
fn resolve_interactive_shell() -> (String, String, Vec<String>) {
    const PS_NO_HISTORY_CMD: &str = "if (Get-Module -Name PSReadLine) { Set-PSReadLineOption -HistorySaveStyle SaveNothing } elseif (Get-Module -ListAvailable -Name PSReadLine) { Import-Module PSReadLine; Set-PSReadLineOption -HistorySaveStyle SaveNothing }";
    for candidate in ["pwsh.exe", "powershell.exe"] {
        if std::process::Command::new(candidate)
            .args(["-NoLogo", "-Command", "exit 0"])
            .status()
            .is_ok()
        {
            return (
                candidate.to_owned(),
                candidate.trim_end_matches(".exe").to_owned(),
                vec![
                    "-NoLogo".to_owned(),
                    "-NoExit".to_owned(),
                    "-Command".to_owned(),
                    PS_NO_HISTORY_CMD.to_owned(),
                ],
            );
        }
    }
    let comspec = std::env::var("COMSPEC")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "cmd.exe".to_owned());
    (comspec, "cmd".to_owned(), Vec::new())
}

fn apply_private_shell_env(cmd: &mut CommandBuilder) {
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    cmd.env("REDSTART_PRIVATE_SHELL", "1");
    cmd.env("SHELL_SESSIONS_DISABLE", "1");
    cmd.env_remove("TERM_SESSION_ID");
    // Disable persistent shell & REPL history files so secrets never hit disk.
    cmd.env("HISTFILE", "/dev/null");
    cmd.env("HISTSIZE", "0");
    cmd.env("HISTFILESIZE", "0");
    cmd.env("SAVEHIST", "0");
    cmd.env("HISTCONTROL", "ignoreboth");
    cmd.env("LESSHISTFILE", "-");
    cmd.env("MYSQL_HISTFILE", "/dev/null");
    cmd.env("PSQL_HISTORY", "/dev/null");
    cmd.env("NODE_REPL_HISTORY", "");
    cmd.env("PYTHON_HISTORY", "/dev/null");
    cmd.env("SQLITE_HISTORY", "/dev/null");
}

/// Ensures `/etc/zshrc`, `~/.zshrc`, or `~/.bashrc` cannot re-enable history files after
/// environment setup while still loading the user's normal prompt, aliases, and PATH.
/// Falls back to `-f` / `--norc` if the atomic 0700 temp directory cannot be created.
#[cfg(unix)]
fn configure_unix_no_history_rc(
    shell_label: &str,
    shell_args: &mut Vec<String>,
    cmd: &mut CommandBuilder,
) -> Option<EphemeralRcDir> {
    use std::fs::{DirBuilder, OpenOptions};
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

    if !matches!(shell_label, "zsh" | "bash") {
        return None;
    }
    let fallback_no_rc = |args: &mut Vec<String>| {
        args.clear();
        if shell_label == "zsh" {
            args.push("-f".to_owned());
            args.push("-i".to_owned());
        } else {
            args.push("--norc".to_owned());
            args.push("-i".to_owned());
        }
    };

    let mut rand = [0u8; 8];
    if getrandom::fill(&mut rand).is_err() {
        fallback_no_rc(shell_args);
        return None;
    }
    let hex = format!("{:016x}", u64::from_le_bytes(rand));
    let dir = std::env::temp_dir().join(format!("redstart-pty-rc-{}-{hex}", std::process::id()));
    if DirBuilder::new().mode(0o700).create(&dir).is_err() {
        fallback_no_rc(shell_args);
        return None;
    }
    let guard = EphemeralRcDir(dir);

    let (file_name, rc_body) = if shell_label == "zsh" {
        if let Ok(orig) = std::env::var("ZDOTDIR")
            && !orig.trim().is_empty()
        {
            cmd.env("REDSTART_ORIG_ZDOTDIR", orig);
        }
        (
            ".zshrc",
            "\
_rs_z=\"${REDSTART_ORIG_ZDOTDIR:-$HOME}\"
[ -r \"$_rs_z/.zshenv\" ] && source \"$_rs_z/.zshenv\"
[ -r \"$_rs_z/.zprofile\" ] && source \"$_rs_z/.zprofile\"
[ -r \"$_rs_z/.zshrc\" ] && source \"$_rs_z/.zshrc\"
unset _rs_z
export HISTFILE=/dev/null HISTSIZE=0 SAVEHIST=0
setopt NO_APPEND_HISTORY NO_INC_APPEND_HISTORY NO_INC_APPEND_HISTORY_TIME NO_SHARE_HISTORY 2>/dev/null || true
",
        )
    } else {
        (
            ".bashrc",
            "\
[ -r /etc/bash.bashrc ] && source /etc/bash.bashrc
[ -r \"$HOME/.bashrc\" ] && source \"$HOME/.bashrc\"
export HISTFILE=/dev/null HISTSIZE=0 HISTFILESIZE=0
set +o history 2>/dev/null || true
",
        )
    };

    let rc_path = guard.0.join(file_name);
    let write_ok = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&rc_path)
        .and_then(|mut f| f.write_all(rc_body.as_bytes()))
        .is_ok();

    if !write_ok {
        fallback_no_rc(shell_args);
        return None;
    }

    if shell_label == "zsh" {
        cmd.env("ZDOTDIR", guard.0.to_string_lossy().as_ref());
    } else {
        shell_args.clear();
        shell_args.push("--rcfile".to_owned());
        shell_args.push(rc_path.to_string_lossy().into_owned());
        shell_args.push("-i".to_owned());
    }
    Some(guard)
}
