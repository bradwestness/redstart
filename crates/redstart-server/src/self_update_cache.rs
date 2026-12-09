use std::collections::BTreeMap;
use std::future::Future;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::Result;

use crate::self_update::{UpdateChannel, UpdateCheckResult, UpdateSource, check_for_update};

const SUCCESS_TTL: Duration = Duration::from_mins(30);
const ERROR_BACKOFF_TTL: Duration = Duration::from_mins(5);
const MAX_CACHE_ENTRIES: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct CacheKey {
    channel: Option<u8>,
    pinned_tag: Option<String>,
}

impl CacheKey {
    fn new(channel: Option<UpdateChannel>, pinned_tag: Option<&str>) -> Self {
        let ch = channel.map(|c| match c {
            UpdateChannel::Stable => 0,
            UpdateChannel::Beta => 1,
        });
        Self {
            channel: ch,
            pinned_tag: pinned_tag.map(str::to_owned),
        }
    }
}

#[derive(Debug, Clone)]
enum CachedOutcome {
    Ok(UpdateCheckResult),
    Err(String),
}

#[derive(Debug, Clone)]
struct CacheEntry {
    outcome: CachedOutcome,
    expires_at: Instant,
}

#[derive(Default)]
struct UpdateCheckCache {
    entries: Mutex<BTreeMap<CacheKey, CacheEntry>>,
    fetch_lock: tokio::sync::Mutex<()>,
}

impl UpdateCheckCache {
    fn new() -> Self {
        Self::default()
    }

    fn get_fresh(&self, key: &CacheKey, now: Instant) -> Option<CachedOutcome> {
        let mut map = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        map.retain(|_, v| v.expires_at > now);
        map.get(key).map(|e| e.outcome.clone())
    }

    fn put(&self, key: CacheKey, outcome: CachedOutcome, now: Instant) {
        let ttl = match outcome {
            CachedOutcome::Ok(_) => SUCCESS_TTL,
            CachedOutcome::Err(_) => ERROR_BACKOFF_TTL,
        };
        let mut map = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        map.retain(|_, v| v.expires_at > now);
        if map.len() >= MAX_CACHE_ENTRIES
            && !map.contains_key(&key)
            && let Some(oldest_key) = map
                .iter()
                .min_by_key(|(_, v)| v.expires_at)
                .map(|(k, _)| k.clone())
        {
            map.remove(&oldest_key);
        }
        map.insert(
            key,
            CacheEntry {
                outcome,
                expires_at: now + ttl,
            },
        );
    }

    fn invalidate_all(&self) {
        let mut map = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        map.clear();
    }

    async fn get_or_fetch<F, Fut>(
        &self,
        channel: Option<UpdateChannel>,
        pinned_tag: Option<&str>,
        force: bool,
        now_fn: impl Fn() -> Instant,
        fetcher: F,
    ) -> Result<UpdateCheckResult>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<UpdateCheckResult>>,
    {
        let key = CacheKey::new(channel, pinned_tag);
        if !force && let Some(cached) = self.get_fresh(&key, now_fn()) {
            return match cached {
                CachedOutcome::Ok(res) => Ok(res),
                CachedOutcome::Err(msg) => Err(anyhow::anyhow!("{msg}")),
            };
        }

        let _guard = self.fetch_lock.lock().await;
        if !force && let Some(cached) = self.get_fresh(&key, now_fn()) {
            return match cached {
                CachedOutcome::Ok(res) => Ok(res),
                CachedOutcome::Err(msg) => Err(anyhow::anyhow!("{msg}")),
            };
        }

        match fetcher().await {
            Ok(res) => {
                self.put(key, CachedOutcome::Ok(res.clone()), now_fn());
                Ok(res)
            }
            Err(err) => {
                let msg = err.to_string();
                self.put(key, CachedOutcome::Err(msg), now_fn());
                Err(err)
            }
        }
    }
}

fn global_cache() -> &'static UpdateCheckCache {
    static CACHE: OnceLock<UpdateCheckCache> = OnceLock::new();
    CACHE.get_or_init(UpdateCheckCache::new)
}

/// Checks GitHub Releases for a newer `redstart-server` release with a 30-minute success TTL,
/// 5-minute error backoff, and single-flight coalescing unless `force` is `true`.
///
/// # Errors
/// Returns an error if GitHub Releases could not be fetched or parsed.
pub async fn check_for_update_cached(
    source: &UpdateSource,
    channel: Option<UpdateChannel>,
    pinned_tag: Option<&str>,
    force: bool,
) -> Result<UpdateCheckResult> {
    global_cache()
        .get_or_fetch(channel, pinned_tag, force, Instant::now, || {
            check_for_update(source, channel, pinned_tag)
        })
        .await
}

/// Clears all cached server update check entries (e.g. after applying an update).
pub fn invalidate_update_check_cache() {
    global_cache().invalidate_all();
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tokio::sync::Notify;

    use super::*;
    use crate::self_update_guard::SelfUpdateEligibility;

    fn sample_result(latest: &str) -> UpdateCheckResult {
        UpdateCheckResult {
            eligible: true,
            eligibility: SelfUpdateEligibility::Eligible,
            reason: None,
            current_version: "0.3.0".to_owned(),
            channel: UpdateChannel::Stable,
            target: Some("x86_64-unknown-linux-gnu".to_owned()),
            latest_tag: Some(format!("v{latest}")),
            latest_version: Some(latest.to_owned()),
            update_available: true,
            asset_available: true,
        }
    }

    #[tokio::test]
    async fn caches_success_within_ttl_and_bypasses_when_forced() {
        let cache = UpdateCheckCache::new();
        let base = Instant::now();
        let calls = AtomicUsize::new(0);

        let first = cache
            .get_or_fetch(
                None,
                None,
                false,
                || base,
                || async {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok(sample_result("0.3.1"))
                },
            )
            .await
            .expect("first check");
        assert_eq!(first.latest_version.as_deref(), Some("0.3.1"));
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // Within 30m TTL -> cache hit, zero extra fetches.
        let second = cache
            .get_or_fetch(
                None,
                None,
                false,
                || base + Duration::from_mins(10),
                || async {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok(sample_result("0.3.2"))
                },
            )
            .await
            .expect("cached hit");
        assert_eq!(second.latest_version.as_deref(), Some("0.3.1"));
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // Forced check bypasses cache and refreshes stored value.
        let forced = cache
            .get_or_fetch(
                None,
                None,
                true,
                || base + Duration::from_secs(601),
                || async {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok(sample_result("0.3.2"))
                },
            )
            .await
            .expect("forced check");
        assert_eq!(forced.latest_version.as_deref(), Some("0.3.2"));
        assert_eq!(calls.load(Ordering::SeqCst), 2);

        // Expired TTL triggers fresh fetch.
        let expired = cache
            .get_or_fetch(
                None,
                None,
                false,
                || base + Duration::from_secs(601) + SUCCESS_TTL + Duration::from_secs(1),
                || async {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok(sample_result("0.3.3"))
                },
            )
            .await
            .expect("expired fetch");
        assert_eq!(expired.latest_version.as_deref(), Some("0.3.3"));
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn backs_off_errors_and_coalesces_concurrent_fetches() {
        let cache = Arc::new(UpdateCheckCache::new());
        let base = Instant::now();
        let calls = Arc::new(AtomicUsize::new(0));

        // Error is cached for 5m backoff.
        assert!(
            cache
                .get_or_fetch(
                    None,
                    None,
                    false,
                    || base,
                    || async {
                        calls.fetch_add(1, Ordering::SeqCst);
                        Err(anyhow::anyhow!("github unreachable"))
                    }
                )
                .await
                .is_err()
        );
        assert!(
            cache
                .get_or_fetch(
                    None,
                    None,
                    false,
                    || base + Duration::from_mins(1),
                    || async {
                        calls.fetch_add(1, Ordering::SeqCst);
                        Ok(sample_result("0.3.1"))
                    }
                )
                .await
                .is_err()
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // Invalidate clears cached error; two concurrent callers coalesce into 1 fetch.
        cache.invalidate_all();
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let c1 = Arc::clone(&cache);
        let calls1 = Arc::clone(&calls);
        let s1 = Arc::clone(&started);
        let r1 = Arc::clone(&release);
        let t1 = tokio::spawn(async move {
            c1.get_or_fetch(
                None,
                None,
                false,
                || base,
                || async move {
                    calls1.fetch_add(1, Ordering::SeqCst);
                    s1.notify_one();
                    r1.notified().await;
                    Ok(sample_result("0.4.0"))
                },
            )
            .await
        });
        started.notified().await;

        let c2 = Arc::clone(&cache);
        let calls2 = Arc::clone(&calls);
        let t2 = tokio::spawn(async move {
            c2.get_or_fetch(
                None,
                None,
                false,
                || base,
                || async move {
                    calls2.fetch_add(1, Ordering::SeqCst);
                    Ok(sample_result("0.4.1"))
                },
            )
            .await
        });
        tokio::task::yield_now().await;
        release.notify_one();

        let r_a = t1.await.expect("join t1").expect("t1 ok");
        let r_b = t2.await.expect("join t2").expect("t2 ok");
        assert_eq!(r_a.latest_version.as_deref(), Some("0.4.0"));
        assert_eq!(r_b.latest_version.as_deref(), Some("0.4.0"));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }
}
