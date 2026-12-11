//! Read-only host-side Claude Code (`~/.claude/projects/*/*.jsonl`) metadata scanner for hiding
//! headless SDK / CLI automation workers (`entrypoint: "sdk-py" | "sdk-cli"`) and top-level
//! sidechain sessions (`isSidechain: true`) from Redstart's session catalog while preserving
//! interactive CLI (`cli`), ACP (`sdk-ts`), and IDE sessions.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, UNIX_EPOCH};

use serde_json::Value;

use crate::env_file::user_home_dir;
use crate::session_catalog::CatalogSessionEntry;

const MAX_HEAD_READ_BYTES: usize = 16 * 1024;
const MAX_TAIL_READ_BYTES: usize = 64 * 1024;
const MAX_FALLBACK_SCAN_BYTES: usize = 256 * 1024;
const MAX_SCAN_SUBDIRS: usize = 2048;
const MAX_SCAN_DIR_ENTRIES: usize = 16_384;
const MAX_SCAN_FILES: usize = 2000;
const MAX_CACHE_ENTRIES: usize = 4096;
const CLAUDE_SCAN_TIMEOUT: Duration = Duration::from_secs(2);

/// Read-only disk metadata snapshot identifying Claude Code sessions that should be hidden
/// from the primary catalog (headless `sdk-py`/`sdk-cli` subagents and `isSidechain` logs).
#[derive(Debug, Clone, Default)]
pub struct ClaudeDiskSnapshot {
    pub hidden_session_ids: HashSet<String>,
}

#[derive(Debug, Clone, Copy)]
struct CachedClaudeMeta {
    mtime_nanos: u128,
    len: u64,
    is_hidden: bool,
}

static CLAUDE_META_CACHE: LazyLock<Mutex<HashMap<PathBuf, CachedClaudeMeta>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Returns `true` when `agent_id` corresponds to Claude Code (`claude`).
#[must_use]
pub fn is_claude_agent_id(agent_id: &str) -> bool {
    agent_id.trim().eq_ignore_ascii_case("claude")
}

/// Filters headless/sidechain Claude Code subagent sessions out of `entries` (preserving pinned
/// sessions and sessions with an active turn), bounded by a 2 s off-worker timeout.
pub(crate) async fn filter_claude_sessions_if_applicable(
    agent_id: &str,
    entries: &mut Vec<CatalogSessionEntry>,
) {
    if !is_claude_agent_id(agent_id) || entries.is_empty() {
        return;
    }
    let candidate_ids: Vec<String> = entries
        .iter()
        .filter(|e| !e.pinned && e.active_turn.is_none())
        .map(|e| e.session_id.clone())
        .collect();
    if candidate_ids.is_empty() {
        return;
    }
    let Ok(Ok(snapshot)) = tokio::time::timeout(
        CLAUDE_SCAN_TIMEOUT,
        tokio::task::spawn_blocking(move || collect_claude_disk_snapshot(&candidate_ids)),
    )
    .await
    else {
        return;
    };
    filter_claude_disk_sessions(entries, &snapshot);
}

/// Applies `snapshot` in place, hiding non-interactive headless/sidechain Claude sessions unless
/// pinned or actively running a turn.
pub fn filter_claude_disk_sessions(
    entries: &mut Vec<CatalogSessionEntry>,
    snapshot: &ClaudeDiskSnapshot,
) {
    if snapshot.hidden_session_ids.is_empty() {
        return;
    }
    entries.retain(|e| {
        !snapshot.hidden_session_ids.contains(&e.session_id) || e.pinned || e.active_turn.is_some()
    });
}

fn resolve_claude_projects_dir() -> Option<PathBuf> {
    if let Ok(custom) = std::env::var("CLAUDE_CONFIG_DIR")
        && !custom.trim().is_empty()
    {
        return Some(PathBuf::from(custom.trim()).join("projects"));
    }
    Some(user_home_dir()?.join(".claude").join("projects"))
}

/// Scans `~/.claude/projects/*/*.jsonl` for the requested `session_ids` and identifies headless
/// automation / sidechain sessions.
#[must_use]
pub fn collect_claude_disk_snapshot(session_ids: &[String]) -> ClaudeDiskSnapshot {
    let Some(projects_dir) = resolve_claude_projects_dir() else {
        return ClaudeDiskSnapshot::default();
    };
    collect_claude_disk_snapshot_from(&projects_dir, session_ids)
}

#[must_use]
pub fn collect_claude_disk_snapshot_from(
    projects_dir: &Path,
    session_ids: &[String],
) -> ClaudeDiskSnapshot {
    if session_ids.is_empty() || !is_non_symlink_dir(projects_dir) {
        return ClaudeDiskSnapshot::default();
    }
    let wanted: HashSet<&str> = session_ids
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    if wanted.is_empty() {
        return ClaudeDiskSnapshot::default();
    }
    let Ok(proj_entries) = fs::read_dir(projects_dir) else {
        return ClaudeDiskSnapshot::default();
    };

    let mut hidden_session_ids = HashSet::new();
    let mut visited_entries = 0usize;
    let mut subdirs_opened = 0usize;
    let mut files_checked = 0usize;

    for proj in proj_entries.flatten() {
        visited_entries += 1;
        if visited_entries > MAX_SCAN_DIR_ENTRIES
            || subdirs_opened >= MAX_SCAN_SUBDIRS
            || files_checked >= MAX_SCAN_FILES
            || files_checked >= wanted.len()
        {
            break;
        }
        let proj_path = proj.path();
        if !is_non_symlink_dir(&proj_path) {
            continue;
        }
        subdirs_opened += 1;
        let Ok(children) = fs::read_dir(&proj_path) else {
            continue;
        };
        for child in children.flatten() {
            visited_entries += 1;
            if visited_entries > MAX_SCAN_DIR_ENTRIES || files_checked >= MAX_SCAN_FILES {
                break;
            }
            let path = child.path();
            if !path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("jsonl"))
            {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            if !wanted.contains(stem) {
                continue;
            }
            files_checked += 1;
            if is_claude_session_file_hidden(&path) {
                hidden_session_ids.insert(stem.to_owned());
            }
        }
    }

    ClaudeDiskSnapshot { hidden_session_ids }
}

fn is_non_symlink_dir(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .is_ok_and(|meta| !meta.file_type().is_symlink() && meta.file_type().is_dir())
}

fn is_claude_session_file_hidden(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return false;
    }
    let mtime_nanos = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    let len = meta.len();

    if let Ok(cache) = CLAUDE_META_CACHE.lock()
        && let Some(cached) = cache.get(path)
        && cached.mtime_nanos == mtime_nanos
        && cached.len == len
    {
        return cached.is_hidden;
    }

    let is_hidden = inspect_claude_jsonl_hidden(path, len);

    if let Ok(mut cache) = CLAUDE_META_CACHE.lock() {
        if cache.len() >= MAX_CACHE_ENTRIES && !cache.contains_key(path) {
            cache.clear();
        }
        cache.insert(
            path.to_path_buf(),
            CachedClaudeMeta {
                mtime_nanos,
                len,
                is_hidden,
            },
        );
    }
    is_hidden
}

fn open_regular_file(path: &Path) -> Option<File> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    let file = opts.open(path).ok()?;
    if !file.metadata().ok()?.file_type().is_file() {
        return None;
    }
    Some(file)
}

fn inspect_claude_jsonl_hidden(path: &Path, len: u64) -> bool {
    let Some(mut file) = open_regular_file(path) else {
        return false;
    };

    // 1. Fast path: bounded head slice (16 KiB).
    let mut head_buf = Vec::with_capacity(MAX_HEAD_READ_BYTES.min(8192));
    if (&file)
        .take(MAX_HEAD_READ_BYTES as u64)
        .read_to_end(&mut head_buf)
        .is_ok()
        && let Some(hidden) = classify_jsonl_chunk(&String::from_utf8_lossy(&head_buf))
    {
        return hidden;
    }

    // 2. Tail slice (64 KiB): catches sessions whose opening queued prompt exceeded 16 KiB.
    if len > MAX_HEAD_READ_BYTES as u64 {
        let seek_back = i64::try_from(len.min(MAX_TAIL_READ_BYTES as u64)).unwrap_or(0);
        if file.seek(SeekFrom::End(-seek_back)).is_ok() {
            let mut tail_buf = Vec::with_capacity(MAX_TAIL_READ_BYTES.min(16_384));
            if (&file)
                .take(MAX_TAIL_READ_BYTES as u64)
                .read_to_end(&mut tail_buf)
                .is_ok()
                && let Some(hidden) = classify_jsonl_chunk(&String::from_utf8_lossy(&tail_buf))
            {
                return hidden;
            }
        }
    }

    // 3. Fallback: bounded forward line scan up to 256 KiB for huge single-turn transcripts.
    if file.seek(SeekFrom::Start(0)).is_ok() {
        let mut reader = BufReader::new(file.take(MAX_FALLBACK_SCAN_BYTES as u64));
        let mut line = String::new();
        while reader.read_line(&mut line).is_ok_and(|n| n > 0) {
            if let Some(hidden) = classify_jsonl_line(&line) {
                return hidden;
            }
            line.clear();
        }
    }
    false
}

fn classify_jsonl_chunk(chunk: &str) -> Option<bool> {
    for line in chunk.lines() {
        if let Some(hidden) = classify_jsonl_line(line) {
            return Some(hidden);
        }
    }
    None
}

fn classify_jsonl_line(line: &str) -> Option<bool> {
    if !line.contains("\"entrypoint\"") && !line.contains("\"isSidechain\"") {
        return None;
    }
    let val: Value = serde_json::from_str(line).ok()?;
    if val.get("isSidechain").and_then(Value::as_bool) == Some(true) {
        return Some(true);
    }
    let ep = val
        .get("entrypoint")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    Some(is_hidden_claude_entrypoint(ep))
}

fn is_hidden_claude_entrypoint(ep: &str) -> bool {
    ep.eq_ignore_ascii_case("sdk-py") || ep.eq_ignore_ascii_case("sdk-cli")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_entry(sid: &str, pinned: bool, active: bool) -> CatalogSessionEntry {
        CatalogSessionEntry {
            session_id: sid.to_owned(),
            title: Some(sid.to_owned()),
            cwd: Some("/repo".to_owned()),
            updated_at: 100,
            pinned,
            archived: false,
            active_turn: active.then(|| crate::registry::AgentActiveTurn {
                agent_id: "claude".to_owned(),
                session_id: sid.to_owned(),
                label: "Working…".to_owned(),
                started_at: 100,
            }),
            session_role: None,
            parent_session_id: None,
            live_state: None,
            message_count: None,
            revision_count: None,
        }
    }

    #[test]
    fn hides_headless_sdk_py_sdk_cli_and_sidechain_while_preserving_cli_acp_and_pinned() {
        let root =
            std::env::temp_dir().join(format!("redstart-claude-disk-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let proj = root.join("-work-repo");
        fs::create_dir_all(&proj).unwrap();

        fs::write(
            proj.join("s-cli.jsonl"),
            r#"{"type":"user","isSidechain":false,"entrypoint":"cli","sessionId":"s-cli"}"#,
        )
        .unwrap();
        fs::write(
            proj.join("s-acp.jsonl"),
            r#"{"type":"user","isSidechain":false,"entrypoint":"sdk-ts","sessionId":"s-acp"}"#,
        )
        .unwrap();
        fs::write(
            proj.join("s-ide.jsonl"),
            r#"{"type":"user","isSidechain":false,"entrypoint":"claude-vscode","sessionId":"s-ide"}"#,
        )
        .unwrap();
        fs::write(
            proj.join("s-py.jsonl"),
            r#"{"type":"user","isSidechain":false,"entrypoint":"sdk-py","sessionId":"s-py"}"#,
        )
        .unwrap();
        fs::write(
            proj.join("s-sdk-cli.jsonl"),
            r#"{"type":"user","isSidechain":false,"entrypoint":"sdk-cli","sessionId":"s-sdk-cli"}"#,
        )
        .unwrap();
        fs::write(
            proj.join("s-sidechain.jsonl"),
            r#"{"type":"user","isSidechain":true,"entrypoint":"cli","sessionId":"s-sidechain"}"#,
        )
        .unwrap();
        // Large >20 KiB opening queue-operation line followed by sdk-py tail entry
        let big_pad = "x".repeat(24 * 1024);
        fs::write(
            proj.join("s-big-py.jsonl"),
            format!(
                "{{\"type\":\"queue-operation\",\"blob\":\"{big_pad}\"}}\n\
                 {{\"type\":\"user\",\"isSidechain\":false,\"entrypoint\":\"sdk-py\",\"sessionId\":\"s-big-py\"}}\n"
            ),
        )
        .unwrap();

        let ids: Vec<String> = [
            "s-cli",
            "s-acp",
            "s-ide",
            "s-py",
            "s-sdk-cli",
            "s-sidechain",
            "s-big-py",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
        let snap = collect_claude_disk_snapshot_from(&root, &ids);
        assert!(snap.hidden_session_ids.contains("s-py"));
        assert!(snap.hidden_session_ids.contains("s-sdk-cli"));
        assert!(snap.hidden_session_ids.contains("s-sidechain"));
        assert!(snap.hidden_session_ids.contains("s-big-py"));
        assert!(!snap.hidden_session_ids.contains("s-cli"));
        assert!(!snap.hidden_session_ids.contains("s-acp"));
        assert!(!snap.hidden_session_ids.contains("s-ide"));

        let mut entries = vec![
            mk_entry("s-cli", false, false),
            mk_entry("s-acp", false, false),
            mk_entry("s-ide", false, false),
            mk_entry("s-py", false, false),
            mk_entry("s-sdk-cli", true, false), // pinned -> preserved
            mk_entry("s-sidechain", false, true), // active turn -> preserved
            mk_entry("s-big-py", false, false),
        ];
        filter_claude_disk_sessions(&mut entries, &snap);
        let kept: Vec<&str> = entries.iter().map(|e| e.session_id.as_str()).collect();
        assert_eq!(
            kept,
            vec!["s-cli", "s-acp", "s-ide", "s-sdk-cli", "s-sidechain"]
        );

        let _ = fs::remove_dir_all(&root);
    }
}
