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
const MAX_HEADER_CACHE_ENTRIES: usize = 4096;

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
        scan_omp_sessions_dir(dir, &target_ids, &mut headers);
    }
    let mut live_locked_ids = HashSet::new();
    if let Some(dir) = owners_dir {
        for sid in session_ids {
            if is_omp_session_lock_held(dir, sid) {
                live_locked_ids.insert(sid.clone());
            }
        }
    }
    OmpDiskSnapshot {
        headers,
        live_locked_ids,
    }
}

fn scan_omp_sessions_dir(
    sessions_dir: &Path,
    target_ids: &HashSet<&str>,
    out: &mut HashMap<String, OmpSessionHeader>,
) {
    let Ok(project_dirs) = fs::read_dir(sessions_dir) else {
        return;
    };
    let mut scanned = 0usize;
    for entry in project_dirs.flatten() {
        if scanned >= MAX_SCAN_SESSION_FILES {
            break;
        }
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if !ft.is_dir() || ft.is_symlink() {
            continue;
        }
        let Ok(files) = fs::read_dir(entry.path()) else {
            continue;
        };
        for file_entry in files.flatten() {
            if scanned >= MAX_SCAN_SESSION_FILES {
                break;
            }
            let path = file_entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("jsonl") {
                continue;
            }
            if let Some(fname) = path.file_name().and_then(|s| s.to_str())
                && let Some(id_hint) = extract_session_id_from_ref(fname)
                && !target_ids.contains(id_hint.as_str())
            {
                continue;
            }
            scanned += 1;
            if let Some(hdr) = read_omp_header_cached(&path)
                && target_ids.contains(hdr.id.as_str())
            {
                out.insert(hdr.id.clone(), hdr);
            }
        }
    }
}

fn read_omp_header_cached(path: &Path) -> Option<OmpSessionHeader> {
    let meta = fs::metadata(path).ok()?;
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
    let mut file = File::open(path).ok()?;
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
    let Ok(file) = File::open(&lock_path) else {
        return false;
    };
    matches!(
        file.try_lock_shared(),
        Err(std::fs::TryLockError::WouldBlock)
    )
}
