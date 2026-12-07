//! Bounded in-memory cache and per-key probe coalescing locks for [`crate::agent_quota`].

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::agent_quota::AgentQuotaEntry;

pub(crate) const CACHE_TTL_OK: Duration = Duration::from_secs(60);
pub(crate) const CACHE_TTL_ERR: Duration = Duration::from_secs(10);
const MAX_CACHE_ENTRIES: usize = 32;

#[derive(Clone)]
struct CachedEntry {
    entry: AgentQuotaEntry,
    started_at: Instant,
    stored_at: Instant,
    ttl: Duration,
}

static QUOTA_CACHE: OnceLock<Mutex<HashMap<String, CachedEntry>>> = OnceLock::new();
static KEY_LOCKS: OnceLock<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> = OnceLock::new();

fn cache_map() -> &'static Mutex<HashMap<String, CachedEntry>> {
    QUOTA_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn key_locks_map() -> &'static Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>> {
    KEY_LOCKS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Returns a per-key async mutex so concurrent probes for the same agent coalesce onto a single
/// subprocess or local file scan instead of stampeding.
pub(crate) fn key_lock_for(key: &str) -> Arc<tokio::sync::Mutex<()>> {
    let mut guard = key_locks_map()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(lock) = guard.get(key) {
        return Arc::clone(lock);
    }
    if guard.len() >= MAX_CACHE_ENTRIES {
        guard.retain(|_, lock| Arc::strong_count(lock) > 1);
    }
    let lock = Arc::new(tokio::sync::Mutex::new(()));
    guard.insert(key.to_owned(), Arc::clone(&lock));
    lock
}

/// Returns a fresh, unexpired cached quota snapshot for `key`.
pub(crate) fn read_cached(key: &str) -> Option<AgentQuotaEntry> {
    let guard = cache_map()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let item = guard.get(key)?;
    if item.stored_at.elapsed() <= item.ttl {
        let mut entry = item.entry.clone();
        entry.cached = true;
        return Some(entry);
    }
    None
}

/// Returns any cached quota snapshot for `key` (even if TTL expired) for busy-timeout fallback.
pub(crate) fn read_stale_cached(key: &str) -> Option<AgentQuotaEntry> {
    let guard = cache_map()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let item = guard.get(key)?;
    let mut entry = item.entry.clone();
    entry.cached = true;
    Some(entry)
}

/// Writes `entry` into the bounded cache unless a newer probe has already stored a fresher result.
pub(crate) fn write_cached(
    key: String,
    entry: AgentQuotaEntry,
    ttl: Duration,
    started_at: Instant,
) {
    let mut guard = cache_map()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(existing) = guard.get(&key) {
        if existing.started_at > started_at {
            return;
        }
        if existing.stored_at.elapsed() <= existing.ttl
            && existing.entry.status == "ok"
            && entry.status != "ok"
            && existing.started_at >= started_at
        {
            return;
        }
    }
    if guard.len() >= MAX_CACHE_ENTRIES
        && !guard.contains_key(&key)
        && let Some(oldest_key) = guard
            .iter()
            .min_by_key(|(_, v)| v.stored_at)
            .map(|(k, _)| k.clone())
    {
        guard.remove(&oldest_key);
    }
    guard.insert(
        key,
        CachedEntry {
            entry,
            started_at,
            stored_at: Instant::now(),
            ttl,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_entry(agent_id: &str, status: &str, desc: &str) -> AgentQuotaEntry {
        AgentQuotaEntry {
            agent_id: agent_id.to_owned(),
            label: agent_id.to_owned(),
            status: status.to_owned(),
            source: "cli:agy".to_owned(),
            plan_type: None,
            description: Some(desc.to_owned()),
            groups: Vec::new(),
            error: if status == "error" {
                Some("timeout".to_owned())
            } else {
                None
            },
            fetched_at: 1_796_600_000,
            cached: false,
        }
    }

    #[test]
    fn write_cached_rejects_older_probe_and_preserves_fresher_ok_entry() {
        let key = format!("test-cache-order-{}", std::process::id());
        let t_older = Instant::now();
        let t_newer = t_older + Duration::from_millis(50);

        write_cached(
            key.clone(),
            sample_entry("agy", "ok", "fresh-ok"),
            CACHE_TTL_OK,
            t_newer,
        );
        // An older probe that timed out later must NOT clobber the fresher "ok" entry.
        write_cached(
            key.clone(),
            sample_entry("agy", "error", "stale-err"),
            CACHE_TTL_ERR,
            t_older,
        );
        let cached = read_cached(&key).expect("cached entry present");
        assert_eq!(cached.status, "ok");
        assert_eq!(cached.description.as_deref(), Some("fresh-ok"));
        assert!(cached.cached);

        // Even an error with the exact same start timestamp must not clobber a fresh "ok" entry.
        write_cached(
            key.clone(),
            sample_entry("agy", "error", "same-ts-err"),
            CACHE_TTL_ERR,
            t_newer,
        );
        let still_ok = read_cached(&key).expect("still ok");
        assert_eq!(still_ok.status, "ok");
        assert_eq!(still_ok.description.as_deref(), Some("fresh-ok"));
    }
}
