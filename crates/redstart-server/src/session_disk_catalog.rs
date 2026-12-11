//! Read-only disk catalog & workspace-CWD hint helpers for ACP agents with per-CWD `session/list`
//! scoping (`opencode`, `qwen`) or missing `session/list` support (`gemini`).

use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use sqlx::Connection;
use sqlx::sqlite::SqliteConnectOptions;
use tracing::debug;

use crate::env_file::user_home_dir;
use crate::user_harness_filter::strip_leading_harness_user_blocks;

const MAX_DISK_CWD_HINTS: usize = 12;
const MAX_SCAN_DIR_ENTRIES: usize = 2048;
const MAX_QWEN_PROJECT_DIRS: usize = 64;
const MAX_QWEN_FIRST_LINE_BYTES: usize = 8 * 1024;
const MAX_GEMINI_PROJECTS_JSON_BYTES: usize = 256 * 1024;
const MAX_GEMINI_PROJECT_DIRS: usize = 128;
const MAX_GEMINI_CHAT_FILES: usize = 300;
const MAX_GEMINI_CHAT_READ_BYTES: usize = 256 * 1024;
const MAX_GEMINI_TITLE_CHARS: usize = 120;
const DISK_SCAN_TIMEOUT: Duration = Duration::from_secs(2);
const OPENCODE_BUSY_TIMEOUT: Duration = Duration::from_millis(500);

#[must_use]
pub(crate) fn is_gemini_agent_id(agent_id: &str) -> bool {
    agent_id.trim().eq_ignore_ascii_case("gemini")
}

#[must_use]
pub(crate) fn is_opencode_agent_id(agent_id: &str) -> bool {
    agent_id.trim().eq_ignore_ascii_case("opencode")
}

#[must_use]
pub(crate) fn is_qwen_agent_id(agent_id: &str) -> bool {
    agent_id.trim().eq_ignore_ascii_case("qwen")
}

fn is_non_symlink_dir(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .is_ok_and(|meta| !meta.file_type().is_symlink() && meta.file_type().is_dir())
}

fn open_regular_file_fd(path: &Path) -> Option<fs::File> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return None;
    }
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

fn open_regular_file_bounded(path: &Path, max_bytes: usize) -> Option<String> {
    let file = open_regular_file_fd(path)?;
    let mut buf = Vec::with_capacity(max_bytes.min(8192));
    let mut limited = file.take(max_bytes as u64);
    if limited.read_to_end(&mut buf).is_err() {
        return None;
    }
    Some(String::from_utf8_lossy(&buf).into_owned())
}

fn opencode_db_path() -> Option<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").filter(|s| !s.is_empty()) {
        return Some(PathBuf::from(xdg).join("opencode").join("opencode.db"));
    }
    Some(
        user_home_dir()?
            .join(".local")
            .join("share")
            .join("opencode")
            .join("opencode.db"),
    )
}

/// Discovers recent workspace directories from an agent's own local session store (`opencode.db`
/// or `~/.qwen/projects/`) so per-CWD `session/list` fan-out surfaces repos opened outside Redstart.
pub(crate) async fn collect_agent_disk_cwd_hints(agent_id: &str) -> Vec<String> {
    if is_opencode_agent_id(agent_id) {
        let Some(db_path) = opencode_db_path() else {
            return Vec::new();
        };
        return tokio::time::timeout(DISK_SCAN_TIMEOUT, collect_opencode_cwd_hints_from(&db_path))
            .await
            .unwrap_or_default();
    }
    if is_qwen_agent_id(agent_id) {
        let Some(qwen_projects) = user_home_dir().map(|h| h.join(".qwen").join("projects")) else {
            return Vec::new();
        };
        return tokio::time::timeout(
            DISK_SCAN_TIMEOUT,
            tokio::task::spawn_blocking(move || collect_qwen_cwd_hints_from(&qwen_projects)),
        )
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default();
    }
    Vec::new()
}

pub(crate) async fn collect_opencode_cwd_hints_from(db_path: &Path) -> Vec<String> {
    let Ok(meta) = tokio::fs::symlink_metadata(db_path).await else {
        return Vec::new();
    };
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Vec::new();
    }
    let opts = SqliteConnectOptions::new()
        .filename(db_path)
        .read_only(true)
        .create_if_missing(false)
        .busy_timeout(OPENCODE_BUSY_TIMEOUT)
        .pragma("query_only", "ON");
    let mut conn = match sqlx::SqliteConnection::connect_with(&opts).await {
        Ok(c) => c,
        Err(err) => {
            debug!(error = %err, "Failed opening opencode.db for CWD hints");
            return Vec::new();
        }
    };
    let rows: Vec<(String,)> = match sqlx::query_as(
        "SELECT directory FROM session \
         WHERE (parent_id IS NULL OR parent_id = '') \
           AND directory IS NOT NULL \
           AND TRIM(directory) != '' \
         GROUP BY directory \
         ORDER BY MAX(time_updated) DESC \
         LIMIT 24",
    )
    .fetch_all(&mut conn)
    .await
    {
        Ok(r) => r,
        Err(err) => {
            debug!(error = %err, "Failed querying opencode.db for CWD hints");
            Vec::new()
        }
    };
    let _ = conn.close().await;

    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for (dir,) in rows {
        let trimmed = dir.trim();
        if trimmed.is_empty() || !tokio::fs::metadata(trimmed).await.is_ok_and(|m| m.is_dir()) {
            continue;
        }
        if seen.insert(trimmed.to_owned()) {
            out.push(trimmed.to_owned());
            if out.len() >= MAX_DISK_CWD_HINTS {
                break;
            }
        }
    }
    out
}

pub(crate) fn collect_qwen_cwd_hints_from(projects_dir: &Path) -> Vec<String> {
    if !is_non_symlink_dir(projects_dir) {
        return Vec::new();
    }
    let Ok(entries) = fs::read_dir(projects_dir) else {
        return Vec::new();
    };
    let mut visited = 0usize;
    let mut subdirs: Vec<(SystemTime, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        visited += 1;
        if visited > MAX_SCAN_DIR_ENTRIES {
            break;
        }
        let p = entry.path();
        if let Ok(meta) = fs::symlink_metadata(&p)
            && !meta.file_type().is_symlink()
            && meta.is_dir()
        {
            subdirs.push((meta.modified().unwrap_or(UNIX_EPOCH), p));
        }
    }
    subdirs.sort_by_key(|a| std::cmp::Reverse(a.0));

    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for (_, proj_dir) in subdirs.into_iter().take(MAX_QWEN_PROJECT_DIRS) {
        if visited >= MAX_SCAN_DIR_ENTRIES {
            break;
        }
        let chats_dir = proj_dir.join("chats");
        if !is_non_symlink_dir(&chats_dir) {
            continue;
        }
        let Ok(chat_entries) = fs::read_dir(&chats_dir) else {
            continue;
        };
        let mut newest_chat: Option<(SystemTime, PathBuf)> = None;
        for ce in chat_entries.flatten() {
            visited += 1;
            if visited > MAX_SCAN_DIR_ENTRIES {
                break;
            }
            let p = ce.path();
            if !p
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("jsonl"))
            {
                continue;
            }
            let Ok(meta) = fs::symlink_metadata(&p) else {
                continue;
            };
            if meta.file_type().is_symlink() || !meta.is_file() {
                continue;
            }
            let mtime = meta.modified().unwrap_or(UNIX_EPOCH);
            if newest_chat.as_ref().is_none_or(|(prev, _)| mtime > *prev) {
                newest_chat = Some((mtime, p));
            }
        }
        let Some((_, chat_path)) = newest_chat else {
            continue;
        };
        let Some(head) = open_regular_file_bounded(&chat_path, MAX_QWEN_FIRST_LINE_BYTES) else {
            continue;
        };
        let Some(first_line) = head.lines().next() else {
            continue;
        };
        let Ok(val) = serde_json::from_str::<Value>(first_line) else {
            continue;
        };
        if let Some(cwd) = val
            .get("cwd")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty() && Path::new(s).is_dir())
            && seen.insert(cwd.to_owned())
        {
            out.push(cwd.to_owned());
            if out.len() >= MAX_DISK_CWD_HINTS {
                break;
            }
        }
    }
    out
}

/// Scans `~/.gemini/tmp/*/chats/session-*.jsonl` and `~/.gemini/projects.json` with a bounded
/// timeout to synthesize `session/list`-shaped catalog entries for Gemini CLI.
pub(crate) async fn collect_gemini_disk_sessions_async() -> Vec<Value> {
    tokio::time::timeout(
        DISK_SCAN_TIMEOUT,
        tokio::task::spawn_blocking(collect_gemini_disk_sessions),
    )
    .await
    .ok()
    .and_then(Result::ok)
    .unwrap_or_default()
}

#[must_use]
pub(crate) fn collect_gemini_disk_sessions() -> Vec<Value> {
    let Some(home) = user_home_dir() else {
        return Vec::new();
    };
    collect_gemini_disk_sessions_from(&home.join(".gemini"))
}

#[must_use]
pub(crate) fn collect_gemini_disk_sessions_from(gemini_root: &Path) -> Vec<Value> {
    if !is_non_symlink_dir(gemini_root) {
        return Vec::new();
    }
    let tmp_dir = gemini_root.join("tmp");
    if !is_non_symlink_dir(&tmp_dir) {
        return Vec::new();
    }
    let slug_to_cwd = load_gemini_slug_map(&gemini_root.join("projects.json"));

    let Ok(proj_entries) = fs::read_dir(&tmp_dir) else {
        return Vec::new();
    };
    let mut visited = 0usize;
    let mut chat_files: Vec<(SystemTime, String, PathBuf)> = Vec::new();
    for entry in proj_entries.flatten().take(MAX_GEMINI_PROJECT_DIRS) {
        visited += 1;
        if visited > MAX_SCAN_DIR_ENTRIES {
            break;
        }
        let proj_path = entry.path();
        if !is_non_symlink_dir(&proj_path) {
            continue;
        }
        let slug = entry.file_name().to_string_lossy().into_owned();
        let chats_dir = proj_path.join("chats");
        if !is_non_symlink_dir(&chats_dir) {
            continue;
        }
        let Ok(chats) = fs::read_dir(&chats_dir) else {
            continue;
        };
        for chat in chats.flatten() {
            visited += 1;
            if visited > MAX_SCAN_DIR_ENTRIES {
                break;
            }
            let p = chat.path();
            let fname = chat.file_name().to_string_lossy().into_owned();
            if !fname.starts_with("session-")
                || !p
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("jsonl"))
            {
                continue;
            }
            let Ok(cm) = fs::symlink_metadata(&p) else {
                continue;
            };
            if cm.file_type().is_symlink() || !cm.is_file() {
                continue;
            }
            chat_files.push((cm.modified().unwrap_or(UNIX_EPOCH), slug.clone(), p));
        }
    }

    chat_files.sort_by_key(|a| std::cmp::Reverse(a.0));
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for (mtime, slug, path) in chat_files.into_iter().take(MAX_GEMINI_CHAT_FILES) {
        let Some(entry) = parse_gemini_chat_jsonl(&path, slug_to_cwd.get(&slug), mtime) else {
            continue;
        };
        if let Some(sid) = entry.get("sessionId").and_then(Value::as_str)
            && seen.insert(sid.to_owned())
        {
            out.push(entry);
        }
    }
    out
}

fn load_gemini_slug_map(projects_json: &Path) -> HashMap<String, String> {
    let Some(raw) = open_regular_file_bounded(projects_json, MAX_GEMINI_PROJECTS_JSON_BYTES) else {
        return HashMap::new();
    };
    let Ok(val) = serde_json::from_str::<Value>(&raw) else {
        return HashMap::new();
    };
    let Some(projects) = val.get("projects").and_then(Value::as_object) else {
        return HashMap::new();
    };
    let mut out = HashMap::with_capacity(projects.len());
    for (abs_path, slug_val) in projects {
        if let Some(slug) = slug_val.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            out.insert(slug.to_owned(), abs_path.clone());
        }
    }
    out
}

fn parse_rfc3339_secs(raw: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(raw.trim())
        .ok()
        .map(|dt| dt.timestamp())
}

fn parse_gemini_chat_jsonl(path: &Path, cwd: Option<&String>, mtime: SystemTime) -> Option<Value> {
    let file = open_regular_file_fd(path)?;
    let mut reader = BufReader::new(file.take(MAX_GEMINI_CHAT_READ_BYTES as u64));
    let mut header_line = String::new();
    if reader.read_line(&mut header_line).ok()? == 0 {
        return None;
    }
    let header: Value = serde_json::from_str(&header_line).ok()?;
    let sid = header
        .get("sessionId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_owned();
    if let Some(kind) = header.get("kind").and_then(Value::as_str)
        && kind.eq_ignore_ascii_case("subagent")
    {
        return None;
    }

    let mut latest_ts_secs = header
        .get("lastUpdated")
        .or_else(|| header.get("startTime"))
        .and_then(Value::as_str)
        .and_then(parse_rfc3339_secs)
        .unwrap_or(0);
    if let Ok(dur) = mtime.duration_since(UNIX_EPOCH)
        && let Ok(mtime_secs) = i64::try_from(dur.as_secs())
    {
        latest_ts_secs = latest_ts_secs.max(mtime_secs);
    }

    let mut title: Option<String> = None;
    let mut line_buf = String::new();
    while reader.read_line(&mut line_buf).ok()? > 0 {
        if let Ok(val) = serde_json::from_str::<Value>(&line_buf) {
            if let Some(ts_secs) = val
                .get("$set")
                .and_then(|s| s.get("lastUpdated"))
                .and_then(Value::as_str)
                .and_then(parse_rfc3339_secs)
            {
                latest_ts_secs = latest_ts_secs.max(ts_secs);
            }
            if title.is_none()
                && val.get("type").and_then(Value::as_str) == Some("user")
                && let Some(text) = extract_gemini_user_prompt(&val)
            {
                title = Some(text);
                // Once we have the title, file mtime already bounds updatedAt accurately.
                break;
            }
        }
        line_buf.clear();
    }

    let title = title?;
    let mut obj = json!({
        "sessionId": sid,
        "title": title,
    });
    if let Some(map) = obj.as_object_mut() {
        if let Some(dir) = cwd {
            map.insert("cwd".to_owned(), Value::String(dir.clone()));
        }
        if latest_ts_secs > 0 {
            map.insert("updatedAt".to_owned(), Value::from(latest_ts_secs));
        }
    }
    Some(obj)
}

fn extract_gemini_user_prompt(val: &Value) -> Option<String> {
    let content = val.get("content")?;
    let clean_part = |raw: &str| -> Option<String> {
        let cleaned = strip_leading_harness_user_blocks(raw).trim();
        if cleaned.is_empty() {
            return None;
        }
        let first_line = cleaned.lines().next().unwrap_or(cleaned).trim();
        let clipped: String = first_line.chars().take(MAX_GEMINI_TITLE_CHARS).collect();
        (!clipped.is_empty()).then_some(clipped)
    };
    if let Some(s) = content.as_str() {
        clean_part(s)
    } else {
        content
            .as_array()?
            .iter()
            .filter_map(|item| item.get("text").and_then(Value::as_str))
            .find_map(clean_part)
    }
}

#[cfg(test)]
#[path = "session_disk_catalog_tests.rs"]
mod tests;
