//! Authoritative per-session `cwd` cache and resilient `cwd` normalization for ACP session RPCs.
//!
//! Prevents `session/load` cancellations caused by client workspace mismatches or symlink rewrites
//! (e.g. macOS `/tmp` vs `/private/tmp` under `omp`), and self-heals `session/new` / `client-state`
//! when a persisted directory has been deleted from disk.

use std::collections::{HashMap, VecDeque};
use std::path::Path;

use serde_json::Value;
use tracing::warn;

use crate::agent_dialect::resolve_abs_cwd;
use crate::env_file::user_home_dir;

const MAX_TRACKED_SESSION_CWDS: usize = 2048;

/// Bounded FIFO cache mapping `session_id -> exact cwd` as reported by the upstream ACP agent.
#[derive(Default)]
pub(crate) struct SessionCwdCache {
    cwds: HashMap<String, String>,
    order: VecDeque<String>,
}

impl SessionCwdCache {
    pub(crate) fn record(&mut self, session_id: &str, cwd: &str) {
        let sid = session_id.trim();
        let dir = cwd.trim();
        if sid.is_empty() || dir.is_empty() {
            return;
        }
        if let Some(existing) = self.cwds.get_mut(sid) {
            if existing != dir {
                dir.clone_into(existing);
            }
            return;
        }
        while self.order.len() >= MAX_TRACKED_SESSION_CWDS {
            if let Some(evicted) = self.order.pop_front() {
                self.cwds.remove(&evicted);
            }
        }
        let owned = sid.to_owned();
        self.order.push_back(owned.clone());
        self.cwds.insert(owned, dir.to_owned());
    }

    #[must_use]
    pub(crate) fn get(&self, session_id: &str) -> Option<String> {
        self.cwds.get(session_id.trim()).cloned()
    }

    /// Returns unique tracked session CWDs ordered most-recently-recorded first, up to `limit`.
    #[must_use]
    pub(crate) fn recent_cwds(&self, limit: usize) -> Vec<String> {
        let mut out = Vec::with_capacity(limit.min(self.cwds.len()));
        for sid in self.order.iter().rev() {
            if out.len() >= limit {
                break;
            }
            if let Some(cwd) = self.cwds.get(sid)
                && !out.iter().any(|existing| existing == cwd)
            {
                out.push(cwd.clone());
            }
        }
        out
    }

    /// Extracts `(sessionId, cwd)` pairs from an upstream `session/list` response and records them.
    pub(crate) fn observe_session_list_result(&mut self, result: &Value) {
        let Some(sessions) = result.get("sessions").and_then(Value::as_array) else {
            return;
        };
        for item in sessions {
            let sid = item
                .get("sessionId")
                .or_else(|| item.get("id"))
                .and_then(Value::as_str);
            let cwd = item.get("cwd").and_then(Value::as_str);
            if let (Some(sid), Some(cwd)) = (sid, cwd) {
                self.record(sid, cwd);
            }
        }
    }
}

/// Returns the stored `session_meta.cwd` when it exists on disk and does not belong to another agent.
#[must_use]
pub(crate) fn valid_stored_session_cwd(
    meta: Option<&crate::db::SessionMeta>,
    agent_id: &str,
) -> Option<String> {
    meta.filter(|m| {
        m.agent_id
            .as_deref()
            .is_none_or(|o| o.is_empty() || o.eq_ignore_ascii_case(agent_id))
    })
    .and_then(|m| m.cwd.as_deref())
    .map(str::trim)
    .filter(|c| !c.is_empty() && Path::new(c).is_dir())
    .map(str::to_owned)
}

/// Returns true when SQLite explicitly attributes a session to a different agent than `agent_id`.
#[must_use]
pub(crate) fn meta_owned_by_other_agent(
    meta: Option<&crate::db::SessionMeta>,
    agent_id: &str,
) -> bool {
    meta.and_then(|m| m.agent_id.as_deref())
        .is_some_and(|o| !o.is_empty() && !o.eq_ignore_ascii_case(agent_id))
}

/// Merges recent tracked session CWDs and known workspace CWDs (most recent first, deduplicated).
#[must_use]
pub(crate) fn collect_known_session_cwds(
    session_cwds: &SessionCwdCache,
    known_cwds: &VecDeque<String>,
    limit: usize,
) -> Vec<String> {
    let mut out = session_cwds.recent_cwds(limit);
    for cwd in known_cwds.iter().rev() {
        if out.len() >= limit {
            break;
        }
        let trimmed = cwd.trim();
        if !trimmed.is_empty() && !out.iter().any(|existing| existing == trimmed) {
            out.push(trimmed.to_owned());
        }
    }
    out
}

/// Returns a guaranteed-existing fallback directory (`default_cwd` if present on disk, else `$HOME`,
/// else current working directory).
#[must_use]
pub(crate) fn fallback_existing_dir(default_cwd: Option<&str>) -> Option<String> {
    if let Some(dir) = default_cwd
        .map(str::trim)
        .filter(|s| !s.is_empty() && Path::new(s).is_dir())
    {
        return resolve_abs_cwd(dir).or_else(|| Some(dir.to_owned()));
    }
    if let Some(home) = user_home_dir().filter(|p| p.is_dir())
        && let Some(home_str) = home.to_str()
    {
        return resolve_abs_cwd(home_str).or_else(|| Some(home_str.to_owned()));
    }
    std::env::current_dir()
        .ok()
        .and_then(|p| p.to_str().map(str::to_owned))
}

/// Sanitizes a persisted `active_cwd` (e.g. from `GET /api/client-state`), replacing deleted
/// directories with a healthy fallback directory.
#[must_use]
pub(crate) fn sanitize_existing_cwd(
    raw_cwd: Option<String>,
    default_cwd: Option<&str>,
) -> Option<String> {
    if let Some(dir) = raw_cwd.as_deref().map(str::trim).filter(|s| !s.is_empty())
        && Path::new(dir).is_dir()
    {
        return Some(dir.to_owned());
    }
    fallback_existing_dir(default_cwd).or(raw_cwd)
}

/// Rewrites `params.cwd` on inbound ACP session lifecycle RPCs:
/// - `session/load` / `session/resume` / `session/fork`: prefers the agent's exact recorded `cwd`
///   from `session/list` when present and existing on disk (preventing client workspace mismatches
///   and symlink string mismatches such as macOS `/tmp` vs `/private/tmp`).
/// - `session/new`: falls back to a valid existing directory when `params.cwd` is missing or was
///   deleted from disk (e.g. stale temp dir or removed git worktree).
/// - `session/list`: canonicalizes `params.cwd` when it exists on disk.
#[must_use]
pub(crate) fn rewrite_session_rpc_cwd_with_lookup<F>(
    line: String,
    lookup_session_cwd: F,
    default_cwd: Option<&str>,
) -> String
where
    F: FnOnce(&str) -> Option<String>,
{
    if !line.contains("\"session/") {
        return line;
    }
    let Ok(mut value) = serde_json::from_str::<Value>(&line) else {
        return line;
    };
    let Some(method) = value
        .get("method")
        .and_then(Value::as_str)
        .map(str::to_owned)
    else {
        return line;
    };
    if !matches!(
        method.as_str(),
        "session/new" | "session/load" | "session/resume" | "session/fork" | "session/list"
    ) {
        return line;
    }
    let orig_cwd = value
        .get("params")
        .and_then(|p| p.get("cwd"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let raw_cwd = orig_cwd
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let replacement = match method.as_str() {
        "session/load" | "session/resume" | "session/fork" => {
            let sid = value
                .get("params")
                .and_then(|p| p.get("sessionId"))
                .and_then(Value::as_str);
            if let Some(known) = sid.and_then(lookup_session_cwd)
                && Path::new(&known).is_dir()
            {
                Some(known)
            } else if let Some(ref cur) = raw_cwd
                && Path::new(cur).is_dir()
            {
                resolve_abs_cwd(cur).or_else(|| Some(cur.clone()))
            } else {
                let fallback = fallback_existing_dir(default_cwd);
                if let Some(ref dir) = fallback
                    && raw_cwd.is_some()
                {
                    warn!(
                        method = %method,
                        missing_cwd = raw_cwd.as_deref().unwrap_or(""),
                        fallback_cwd = %dir,
                        "Requested session cwd does not exist on disk; falling back to default workspace"
                    );
                }
                fallback
            }
        }
        "session/new" => match raw_cwd.as_deref() {
            Some(cur) if Path::new(cur).is_dir() => {
                resolve_abs_cwd(cur).or_else(|| Some(cur.to_owned()))
            }
            other => {
                let fallback = fallback_existing_dir(default_cwd);
                if let Some(ref dir) = fallback
                    && other.is_some()
                {
                    warn!(
                        missing_cwd = other.unwrap_or(""),
                        fallback_cwd = %dir,
                        "Requested session/new cwd does not exist on disk; falling back to default workspace"
                    );
                }
                fallback
            }
        },
        "session/list" => raw_cwd
            .as_deref()
            .filter(|cur| Path::new(cur).is_dir())
            .and_then(resolve_abs_cwd),
        _ => None,
    };

    let Some(next_cwd) = replacement else {
        return line;
    };
    if orig_cwd.as_deref() == Some(next_cwd.as_str()) {
        return line;
    }
    if let Some(params) = value.get_mut("params").and_then(Value::as_object_mut) {
        params.insert("cwd".to_owned(), Value::String(next_cwd));
        if let Ok(rewritten) = serde_json::to_string(&value) {
            return rewritten;
        }
    }
    line
}

#[cfg(test)]
#[must_use]
pub(crate) fn rewrite_session_rpc_cwd(
    line: String,
    session_cwds: &SessionCwdCache,
    default_cwd: Option<&str>,
) -> String {
    rewrite_session_rpc_cwd_with_lookup(line, |sid| session_cwds.get(sid), default_cwd)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use serde_json::json;

    use super::*;

    static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TestDir(PathBuf);
    impl TestDir {
        fn new(tag: &str) -> Self {
            let n = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let p = std::env::temp_dir().join(format!("redstart-{tag}-{}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).expect("mkdir");
            Self(p)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn session_load_prefers_agents_exact_recorded_cwd_over_mismatched_client_cwd() {
        let dir_a = TestDir::new("cwd-a");
        let dir_b = TestDir::new("cwd-b");
        let mut cache = SessionCwdCache::default();
        cache.observe_session_list_result(&json!({
            "sessions": [
                { "sessionId": "s-omp-1", "cwd": dir_a.path().to_str().unwrap() }
            ]
        }));

        let req = json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "session/load",
            "params": {
                "sessionId": "s-omp-1",
                "cwd": dir_b.path().to_str().unwrap(),
                "mcpServers": []
            }
        })
        .to_string();

        let out = rewrite_session_rpc_cwd(req, &cache, dir_b.path().to_str());
        let val: Value = serde_json::from_str(&out).expect("json");
        assert_eq!(val["params"]["cwd"], dir_a.path().to_str().unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn session_load_preserves_symlinked_recorded_cwd_without_breaking_exact_match() {
        let base = TestDir::new("cwd-link");
        let real_dir = base.path().join("real-repo");
        std::fs::create_dir(&real_dir).expect("mkdir");
        let link_dir = base.path().join("link-repo");
        std::os::unix::fs::symlink(&real_dir, &link_dir).expect("symlink");

        let mut cache = SessionCwdCache::default();
        let link_str = link_dir.to_str().unwrap();
        cache.record("s-link", link_str);

        let req = json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "session/load",
            "params": {
                "sessionId": "s-link",
                "cwd": real_dir.to_str().unwrap(),
                "mcpServers": []
            }
        })
        .to_string();

        let out = rewrite_session_rpc_cwd(req, &cache, None);
        let val: Value = serde_json::from_str(&out).expect("json");
        assert_eq!(val["params"]["cwd"], link_str);
    }

    #[test]
    fn session_new_falls_back_when_requested_cwd_was_deleted() {
        let default_dir = TestDir::new("cwd-new");
        let missing = default_dir.path().join("deleted-tmp-session");
        let cache = SessionCwdCache::default();

        let req = json!({
            "jsonrpc": "2.0",
            "id": 9,
            "method": "session/new",
            "params": {
                "cwd": missing.to_str().unwrap(),
                "mcpServers": []
            }
        })
        .to_string();

        let out = rewrite_session_rpc_cwd(req, &cache, default_dir.path().to_str());
        let val: Value = serde_json::from_str(&out).expect("json");
        let expected = resolve_abs_cwd(default_dir.path().to_str().unwrap()).unwrap();
        assert_eq!(val["params"]["cwd"], expected);
    }

    #[test]
    fn sanitize_existing_cwd_replaces_deleted_path_with_default() {
        let default_dir = TestDir::new("cwd-sanitize");
        let missing = default_dir.path().join("gone");
        let sanitized = sanitize_existing_cwd(
            Some(missing.display().to_string()),
            default_dir.path().to_str(),
        );
        let expected = resolve_abs_cwd(default_dir.path().to_str().unwrap());
        assert_eq!(sanitized, expected);
    }

    #[test]
    fn session_load_resume_fork_self_heal_deleted_file_and_padded_cwd() {
        let default_dir = TestDir::new("cwd-heal-fallback");
        let missing = default_dir.path().join("deleted-worktree");
        let regular_file = default_dir.path().join("not-a-dir.txt");
        std::fs::write(&regular_file, "hi").expect("write file");
        let expected = resolve_abs_cwd(default_dir.path().to_str().unwrap()).unwrap();
        let cache = SessionCwdCache::default();

        for method in ["session/load", "session/resume", "session/fork"] {
            for bad in [&missing, &regular_file] {
                let req = json!({
                    "jsonrpc": "2.0",
                    "id": 11,
                    "method": method,
                    "params": {
                        "sessionId": "s-cold",
                        "cwd": bad.to_str().unwrap(),
                        "mcpServers": []
                    }
                })
                .to_string();
                let out = rewrite_session_rpc_cwd(req, &cache, default_dir.path().to_str());
                let val: Value = serde_json::from_str(&out).expect("json");
                assert_eq!(
                    val["params"]["cwd"],
                    expected,
                    "{method} with {} must self-heal to default workspace",
                    bad.display()
                );
            }
        }

        // Padded valid directory string must still be normalized (trimmed).
        let padded_req = json!({
            "jsonrpc": "2.0",
            "id": 12,
            "method": "session/load",
            "params": {
                "sessionId": "s-pad",
                "cwd": format!("  {}  ", default_dir.path().display()),
                "mcpServers": []
            }
        })
        .to_string();
        let padded_out = rewrite_session_rpc_cwd(padded_req, &cache, default_dir.path().to_str());
        let padded_val: Value = serde_json::from_str(&padded_out).expect("json");
        assert_eq!(padded_val["params"]["cwd"], expected);
    }

    #[test]
    fn stored_meta_cwd_and_agent_ownership_guards() {
        let dir = TestDir::new("meta-cwd");
        let d = dir.path().to_string_lossy().to_string();
        let mut m = crate::db::SessionMeta {
            session_id: "s-1".into(),
            pinned: false,
            archived: false,
            title: None,
            cwd: Some(d.clone()),
            updated_at: 100,
            agent_id: Some("omp".into()),
        };
        assert_eq!(valid_stored_session_cwd(Some(&m), "OMP"), Some(d.clone()));
        assert_eq!(valid_stored_session_cwd(Some(&m), "claude"), None);
        assert!(
            meta_owned_by_other_agent(Some(&m), "claude")
                && !meta_owned_by_other_agent(Some(&m), "omp")
        );
        m.agent_id = None;
        assert_eq!(valid_stored_session_cwd(Some(&m), "claude"), Some(d));
        assert!(!meta_owned_by_other_agent(Some(&m), "claude"));
    }
}
