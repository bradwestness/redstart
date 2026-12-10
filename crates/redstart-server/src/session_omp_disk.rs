//! Read-only host-side `omp` (Oh My Pi) session header scanner and OS lock ownership probe.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::UNIX_EPOCH;

use serde_json::Value;

const MAX_HEADER_READ_BYTES: usize = 4096;
const MAX_SCAN_SESSION_FILES: usize = 2000;
const MAX_SCAN_DIR_ENTRIES: usize = 16_384;
const MAX_SCAN_SUBDIRS: usize = 2048;
const MAX_HEADER_CACHE_ENTRIES: usize = 4096;

#[derive(Debug, Clone, Copy)]
struct ScanBudget {
    files_opened: usize,
    dir_entries_visited: usize,
    subdirs_opened: usize,
    max_files: usize,
    max_dir_entries: usize,
    max_subdirs: usize,
}

impl ScanBudget {
    const fn default_limits() -> Self {
        Self::new(
            MAX_SCAN_SESSION_FILES,
            MAX_SCAN_DIR_ENTRIES,
            MAX_SCAN_SUBDIRS,
        )
    }

    const fn new(max_files: usize, max_dir_entries: usize, max_subdirs: usize) -> Self {
        Self {
            files_opened: 0,
            dir_entries_visited: 0,
            subdirs_opened: 0,
            max_files,
            max_dir_entries,
            max_subdirs,
        }
    }

    const fn is_exhausted(&self) -> bool {
        self.files_opened >= self.max_files || self.dir_entries_visited >= self.max_dir_entries
    }

    const fn can_descend(&self) -> bool {
        !self.is_exhausted() && self.subdirs_opened < self.max_subdirs
    }
}

/// Read-only `omp` disk metadata snapshot (`session_id` -> header info + live OS lock set).
#[derive(Debug, Clone, Default)]
pub struct OmpDiskSnapshot {
    pub headers: HashMap<String, OmpSessionHeader>,
    pub live_locked_ids: HashSet<String>,
}

/// Subset of fields extracted from an `omp` session `.jsonl` header.
#[derive(Debug, Clone, Default)]
pub struct OmpSessionHeader {
    pub id: String,
    pub parent_session_id: Option<String>,
    pub fork_trigger: Option<String>,
    pub branch_of: Option<String>,
    pub continuation_of: Option<String>,
    pub origin: Option<String>,
}

#[derive(Debug, Clone)]
struct CachedHeaderEntry {
    mtime_nanos: u128,
    len: u64,
    header: Option<OmpSessionHeader>,
}

static OMP_HEADER_CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedHeaderEntry>>> = OnceLock::new();

fn header_cache() -> &'static Mutex<HashMap<PathBuf, CachedHeaderEntry>> {
    OMP_HEADER_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Returns `true` when `agent_id` corresponds to Oh My Pi (`omp`).
#[must_use]
pub fn is_omp_agent_id(agent_id: &str) -> bool {
    agent_id.trim().eq_ignore_ascii_case("omp")
}

/// Extracts a canonical session ID from either a raw ID or an `omp` `.jsonl` path
/// (`.../2026-12-08T23-53-15-865Z_01a25813-6559-767e-ab5c-e779aa93e849.jsonl`).
#[must_use]
pub fn extract_session_id_from_ref(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let candidate = if trimmed.contains('/')
        || trimmed.contains('\\')
        || Path::new(trimmed)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("jsonl"))
    {
        let fname = Path::new(trimmed)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(trimmed);
        let stem = fname.strip_suffix(".jsonl").unwrap_or(fname);
        stem.rsplit_once('_').map_or(stem, |(_, id)| id)
    } else {
        trimmed
    };
    let clean = candidate.trim();
    (!clean.is_empty() && clean.len() <= 128).then(|| clean.to_owned())
}

fn is_safe_lock_session_id(sid: &str) -> bool {
    !sid.is_empty()
        && sid.len() <= 128
        && sid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn resolve_omp_base_dir() -> Option<PathBuf> {
    if let Ok(custom) = std::env::var("OMP_HOME")
        && !custom.trim().is_empty()
    {
        return Some(PathBuf::from(custom.trim()));
    }
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .ok()
        .filter(|s| !s.trim().is_empty())?;
    Some(PathBuf::from(home).join(".omp"))
}

fn resolve_omp_dirs() -> (Option<PathBuf>, Option<PathBuf>) {
    let base = resolve_omp_base_dir();
    let sessions_dir = std::env::var("OMP_AGENT_DIR")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(|d| PathBuf::from(d.trim()).join("sessions"))
        .or_else(|| base.as_ref().map(|b| b.join("agent").join("sessions")));
    let owners_dir = std::env::var("OMP_SESSION_OWNERS_DIR")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(|d| PathBuf::from(d.trim()))
        .or_else(|| base.as_ref().map(|b| b.join("run").join("session-owners")));
    (sessions_dir, owners_dir)
}

/// Probes non-blocking OS locks for `session_ids` without scanning `.jsonl` session headers.
#[must_use]
pub fn collect_omp_live_locked_ids(session_ids: &[String]) -> HashSet<String> {
    let (_, owners_dir) = resolve_omp_dirs();
    collect_omp_live_locked_ids_from(owners_dir.as_deref(), session_ids)
}

/// Testable entry point probing non-blocking OS locks under `owners_dir` for `session_ids`.
#[must_use]
pub fn collect_omp_live_locked_ids_from(
    owners_dir: Option<&Path>,
    session_ids: &[String],
) -> HashSet<String> {
    let mut live_locked_ids = HashSet::new();
    if let Some(dir) = owners_dir {
        for sid in session_ids {
            if is_omp_session_lock_held(dir, sid) {
                live_locked_ids.insert(sid.clone());
            }
        }
    }
    live_locked_ids
}

/// Scans `omp` session headers and probes non-blocking OS locks for the given `session_ids`.
#[must_use]
pub fn collect_omp_disk_snapshot(session_ids: &[String]) -> OmpDiskSnapshot {
    let (sessions_dir, owners_dir) = resolve_omp_dirs();
    collect_omp_disk_snapshot_from(sessions_dir.as_deref(), owners_dir.as_deref(), session_ids)
}

/// Testable entry point scanning `sessions_dir` and probing `owners_dir` for `session_ids`.
#[must_use]
pub fn collect_omp_disk_snapshot_from(
    sessions_dir: Option<&Path>,
    owners_dir: Option<&Path>,
    session_ids: &[String],
) -> OmpDiskSnapshot {
    let target_ids: HashSet<&str> = session_ids.iter().map(String::as_str).collect();
    let mut headers = HashMap::new();
    if let Some(dir) = sessions_dir
        && !target_ids.is_empty()
    {
        let mut budget = ScanBudget::default_limits();
        scan_omp_sessions_dir_with_budget(dir, &target_ids, &mut budget, &mut headers);
    }
    let live_locked_ids = collect_omp_live_locked_ids_from(owners_dir, session_ids);
    OmpDiskSnapshot {
        headers,
        live_locked_ids,
    }
}

fn scan_omp_project_dir(
    dir: &Path,
    nested_subagent: bool,
    target_ids: &HashSet<&str>,
    budget: &mut ScanBudget,
    out: &mut HashMap<String, OmpSessionHeader>,
) {
    let Ok(files) = fs::read_dir(dir) else {
        return;
    };
    for file_entry in files.flatten() {
        if out.len() >= target_ids.len() || budget.is_exhausted() {
            break;
        }
        budget.dir_entries_visited += 1;
        let Ok(ft) = file_entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let path = file_entry.path();
        if ft.is_dir() {
            // Descend one level into nested per-session subagent directories
            // (`sessions/<project>/<subdir>/*.jsonl`), which `omp` treats as subagent sessions.
            if !nested_subagent && budget.can_descend() {
                budget.subdirs_opened += 1;
                scan_omp_project_dir(&path, true, target_ids, budget, out);
            }
            continue;
        }
        if !ft.is_file() {
            continue;
        }
        if path.extension().and_then(|s| s.to_str()) != Some("jsonl") {
            continue;
        }
        let fname = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if let Some(id_hint) = extract_session_id_from_ref(fname)
            && !target_ids.contains(id_hint.as_str())
        {
            continue;
        }
        budget.files_opened += 1;
        if let Some(mut hdr) = read_omp_header_cached(&path)
            && target_ids.contains(hdr.id.as_str())
        {
            if (nested_subagent || fname.starts_with("__advisor.")) && hdr.origin.is_none() {
                hdr.origin = Some("subagent".to_owned());
            }
            out.insert(hdr.id.clone(), hdr);
        }
    }
}

fn scan_omp_sessions_dir_with_budget(
    sessions_dir: &Path,
    target_ids: &HashSet<&str>,
    budget: &mut ScanBudget,
    out: &mut HashMap<String, OmpSessionHeader>,
) {
    let Ok(project_dirs) = fs::read_dir(sessions_dir) else {
        return;
    };
    for entry in project_dirs.flatten() {
        if out.len() >= target_ids.len() || !budget.can_descend() {
            break;
        }
        budget.dir_entries_visited += 1;
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if !ft.is_dir() || ft.is_symlink() {
            continue;
        }
        budget.subdirs_opened += 1;
        scan_omp_project_dir(&entry.path(), false, target_ids, budget, out);
    }
}

fn open_regular_readonly_nofollow(path: &Path) -> Option<File> {
    let mut opts = fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(not(unix))]
    {
        let meta = fs::symlink_metadata(path).ok()?;
        if meta.file_type().is_symlink() || !meta.file_type().is_file() {
            return None;
        }
    }
    let file = opts.open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.file_type().is_file() {
        return None;
    }
    Some(file)
}

fn read_omp_header_cached(path: &Path) -> Option<OmpSessionHeader> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return None;
    }
    let mtime_nanos = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    let len = meta.len();

    {
        let cache = header_cache()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(hit) = cache.get(path)
            && hit.mtime_nanos == mtime_nanos
            && hit.len == len
        {
            return hit.header.clone();
        }
    }

    let parsed = read_omp_header_from_file(path);
    let mut cache = header_cache()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if cache.len() >= MAX_HEADER_CACHE_ENTRIES {
        cache.clear();
    }
    cache.insert(
        path.to_path_buf(),
        CachedHeaderEntry {
            mtime_nanos,
            len,
            header: parsed.clone(),
        },
    );
    parsed
}

fn read_omp_header_from_file(path: &Path) -> Option<OmpSessionHeader> {
    let mut file = open_regular_readonly_nofollow(path)?;
    let mut buf = vec![0u8; MAX_HEADER_READ_BYTES];
    let n = file.read(&mut buf).ok()?;
    buf.truncate(n);
    let text = String::from_utf8_lossy(&buf);

    for line in text.lines().take(4) {
        let trimmed = line.trim();
        if !trimmed.starts_with('{') {
            continue;
        }
        let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if val.get("type").and_then(Value::as_str) != Some("session") {
            continue;
        }
        let id = val
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())?
            .to_owned();
        let parent_session_id = val
            .get("parentSession")
            .and_then(Value::as_str)
            .and_then(extract_session_id_from_ref);
        let fork_trigger = val
            .get("forkTrigger")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty());
        let branch_of = val
            .get("branchOf")
            .and_then(Value::as_str)
            .and_then(extract_session_id_from_ref);
        let continuation_of = val
            .get("continuationOf")
            .and_then(Value::as_str)
            .and_then(extract_session_id_from_ref);
        let origin = val
            .get("origin")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty());
        return Some(OmpSessionHeader {
            id,
            parent_session_id,
            fork_trigger,
            branch_of,
            continuation_of,
            origin,
        });
    }
    None
}

/// Performs a read-only, non-blocking shared OS lock probe on `<owners_dir>/<session_id>.lock`.
/// Never creates or deletes lock files and ignores symlinks.
#[must_use]
pub fn is_omp_session_lock_held(owners_dir: &Path, session_id: &str) -> bool {
    if !is_safe_lock_session_id(session_id) {
        return false;
    }
    let lock_path = owners_dir.join(format!("{session_id}.lock"));
    let Ok(meta) = fs::symlink_metadata(&lock_path) else {
        return false;
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return false;
    }
    let Some(file) = open_regular_readonly_nofollow(&lock_path) else {
        return false;
    };
    matches!(
        file.try_lock_shared(),
        Err(std::fs::TryLockError::WouldBlock)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    fn tmp(tag: &str) -> PathBuf {
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("rs-{tag}-{}-{ns}", std::process::id()));
        fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    #[test]
    fn scan_budget_caps_entries_and_subdirs_and_stops_early() {
        let root = tmp("omp-budget");
        for i in 0..8 {
            let proj = root.join(format!("proj-{i}"));
            fs::create_dir_all(&proj).expect("proj");
            for j in 0..5 {
                let p = proj.join(format!("2026-12-10T00-00-00Z_other-{i}-{j}.jsonl"));
                fs::write(&p, "{\"type\":\"session\",\"id\":\"other\"}\n").expect("write");
            }
        }
        let (mut out, mut b) = (HashMap::new(), ScanBudget::new(100, 10, 3));
        scan_omp_sessions_dir_with_budget(&root, &HashSet::from(["missing"]), &mut b, &mut out);
        assert!(out.is_empty() && b.dir_entries_visited <= 10 && b.subdirs_opened <= 3);
        assert_eq!(b.files_opened, 0);

        let hit = root.join("proj-0/2026-12-10T00-00-00Z_hit.jsonl");
        fs::write(&hit, "{\"type\":\"session\",\"id\":\"hit\"}\n").expect("hit");
        let mut hb = ScanBudget::new(100, 10_000, 100);
        scan_omp_sessions_dir_with_budget(&root, &HashSet::from(["hit"]), &mut hb, &mut out);
        assert!(out.contains_key("hit") && hb.files_opened == 1);
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn direct_header_readers_reject_symlinks_and_fifos() {
        let root = tmp("omp-sym-fifo");
        let (real, sym, fifo) = (
            root.join("real.jsonl"),
            root.join("sym.jsonl"),
            root.join("fifo.jsonl"),
        );
        fs::write(&real, "{\"type\":\"session\",\"id\":\"s1\"}\n").expect("write");
        std::os::unix::fs::symlink(&real, &sym).expect("symlink");
        assert!(read_omp_header_cached(&sym).is_none());
        assert!(read_omp_header_from_file(&sym).is_none());
        if std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .is_ok_and(|s| s.success())
        {
            assert!(read_omp_header_cached(&fifo).is_none());
            assert!(read_omp_header_from_file(&fifo).is_none());
        }
        let _ = fs::remove_dir_all(&root);
    }
}
