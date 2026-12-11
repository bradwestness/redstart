//! Bounded ACP v1 `session/list` cursor pagination (`nextCursor` → `params.cursor`).
//!
//! Some agents (e.g. `codex-acp` 2.x) page `session/list` results (25 per page). Redstart follows
//! `nextCursor` with strict page, entry, wall-clock, and cycle guards so a misbehaving agent can
//! never stall catalog requests or grow memory without bound.

use std::collections::HashSet;
use std::future::Future;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::time::Instant;

/// Maximum number of `session/list` pages fetched per catalog request.
pub const MAX_LIST_PAGES: usize = 40;
/// Maximum number of session entries collected across all pages.
pub const MAX_LIST_ENTRIES: usize = 2_000;
/// Maximum accepted cursor length (bytes) echoed back to the agent.
const MAX_CURSOR_LEN: usize = 4_096;
/// Total wall-clock budget for a local `/api/sessions` listing (page 1 + follow-ups), kept well
/// under the Android catalog read timeout (12 s) so slow agents never trigger a WS fallback.
const CATALOG_PAGING_BUDGET: Duration = Duration::from_millis(2_500);
/// Total wall-clock budget for `/api/sessions/all` follow-up paging, kept well under the 4 s
/// fleet peer timeout so a long Codex history never drops the whole host from fleet views.
const FLEET_PAGING_BUDGET: Duration = Duration::from_millis(1_500);
/// Raw entries collected per requested fleet entry (headroom for hidden subagents, folded
/// revisions, and archived sessions filtered after the merge).
const FLEET_ENTRY_HEADROOM: usize = 4;

/// Total wall-clock and entry caps for one paginated `session/list` listing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ListPagingLimits {
    /// Total budget measured from the start of the first `session/list` request. Follow-up pages
    /// are never started after it elapses and each one is clamped to the time remaining.
    pub budget: Duration,
    /// Maximum raw session entries collected across all pages (`<= MAX_LIST_ENTRIES`).
    pub max_entries: usize,
}

impl ListPagingLimits {
    /// Limits for a single-agent `/api/sessions` catalog.
    pub const CATALOG: Self = Self {
        budget: CATALOG_PAGING_BUDGET,
        max_entries: MAX_LIST_ENTRIES,
    };

    /// Limits for `/api/sessions/all`, which only renders the newest `limit` entries per host.
    #[must_use]
    pub fn fleet(limit: usize) -> Self {
        Self {
            budget: FLEET_PAGING_BUDGET,
            max_entries: limit
                .saturating_mul(FLEET_ENTRY_HEADROOM)
                .clamp(1, MAX_LIST_ENTRIES),
        }
    }
}

/// Extracts `(sessions, nextCursor)` from a `session/list` JSON-RPC response or bare result.
#[must_use]
pub fn split_list_page(response: &Value) -> (Vec<Value>, Option<String>) {
    let result = response.get("result").unwrap_or(response);
    let sessions = result
        .get("sessions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let cursor = result
        .get("nextCursor")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|c| !c.is_empty() && c.len() <= MAX_CURSOR_LEN)
        .map(ToOwned::to_owned);
    (sessions, cursor)
}

/// Builds `session/list` params for an optional cursor.
#[must_use]
pub fn list_params(cursor: Option<&str>) -> Value {
    cursor.map_or_else(|| json!({}), |c| json!({ "cursor": c }))
}

/// Appends `first` and then each follow-up page from `fetch(cursor, remaining)` until the agent
/// stops returning `nextCursor`, a cursor repeats, `fetch` fails, or the page / entry / deadline
/// limits are reached. `fetch` receives the time left until `deadline` and must not wait longer
/// (no follow-up page is started once it reaches zero). Returns whatever was collected so far
/// (never an error) so partial catalogs still render.
pub async fn collect_paginated<F, Fut>(
    first: Value,
    deadline: Instant,
    max_entries: usize,
    mut fetch: F,
) -> Vec<Value>
where
    F: FnMut(String, Duration) -> Fut,
    Fut: Future<Output = Option<Value>>,
{
    let max_entries = max_entries.min(MAX_LIST_ENTRIES);
    let mut sessions: Vec<Value> = Vec::new();
    let mut seen_cursors: HashSet<String> = HashSet::new();
    let mut response = first;

    for page in 1..=MAX_LIST_PAGES {
        if response.get("error").is_some_and(|e| !e.is_null()) {
            break;
        }
        let (items, next) = split_list_page(&response);
        let room = max_entries.saturating_sub(sessions.len());
        sessions.extend(items.into_iter().take(room));
        if sessions.len() >= max_entries || page == MAX_LIST_PAGES {
            break;
        }
        let Some(next) = next.filter(|n| seen_cursors.insert(n.clone())) else {
            break;
        };
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        let Some(next_response) = fetch(next, remaining).await else {
            break;
        };
        response = next_response;
    }
    sessions
}

/// Follows `nextCursor` pages after an already-fetched first `session/list` response (requested
/// at `started`), issuing each follow-up page as a host-internal RPC with a fresh catalog request
/// ID whose timeout is clamped to the remaining `limits.budget`.
pub(crate) async fn fetch_remaining_pages(
    agent: &crate::agent::AgentHandle,
    first: Value,
    started: Instant,
    limits: ListPagingLimits,
) -> Vec<Value> {
    collect_paginated(
        first,
        started + limits.budget,
        limits.max_entries,
        |cursor, remaining| async move {
            let page_id = format!("rs-cat-list-{}", crate::session_catalog::next_catalog_seq());
            let req = json!({
                "jsonrpc": "2.0",
                "id": page_id,
                "method": "session/list",
                "params": list_params(Some(&cursor)),
            })
            .to_string();
            agent.call_internal_rpc(&page_id, req, remaining).await.ok()
        },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    fn page(ids: &[&str], next: Option<&str>) -> Value {
        let sessions: Vec<Value> = ids.iter().map(|id| json!({ "sessionId": id })).collect();
        let mut result = json!({ "sessions": sessions });
        if let Some(n) = next {
            result["nextCursor"] = json!(n);
        }
        json!({ "jsonrpc": "2.0", "id": 1, "result": result })
    }

    fn ids(sessions: &[Value]) -> Vec<String> {
        sessions
            .iter()
            .filter_map(|s| {
                s.get("sessionId")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .collect()
    }

    fn far_deadline() -> Instant {
        Instant::now() + Duration::from_secs(30)
    }

    #[tokio::test]
    async fn follows_next_cursor_across_pages_and_sends_cursor_param() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen2 = Arc::clone(&seen);
        let first = page(&["a", "b"], Some("c1"));
        let out = collect_paginated(first, far_deadline(), MAX_LIST_ENTRIES, move |cursor, _| {
            seen2.lock().expect("lock").push(list_params(Some(&cursor)));
            let resp = match cursor.as_str() {
                "c1" => page(&["c", "d"], Some("c2")),
                "c2" => page(&["e"], None),
                _ => page(&[], None),
            };
            async move { Some(resp) }
        })
        .await;
        assert_eq!(ids(&out), ["a", "b", "c", "d", "e"]);
        let params = seen.lock().expect("lock").clone();
        assert_eq!(
            params,
            [json!({ "cursor": "c1" }), json!({ "cursor": "c2" })]
        );
    }

    #[tokio::test]
    async fn stops_on_repeated_cursor_error_or_failed_fetch() {
        let calls = Arc::new(AtomicUsize::new(0));
        let c2 = Arc::clone(&calls);
        let first = page(&["x"], Some("same"));
        let looped = collect_paginated(first, far_deadline(), MAX_LIST_ENTRIES, move |_, _| {
            c2.fetch_add(1, Ordering::SeqCst);
            async { Some(page(&["x"], Some("same"))) }
        })
        .await;
        assert_eq!(
            calls.load(Ordering::SeqCst),
            1,
            "repeat cursor must stop paging"
        );
        assert_eq!(looped.len(), 2);

        let errored = collect_paginated(
            page(&["a"], Some("next")),
            far_deadline(),
            MAX_LIST_ENTRIES,
            |_, _| async {
                Some(json!({ "jsonrpc": "2.0", "id": 2, "error": { "code": -32000, "message": "x" } }))
            },
        )
        .await;
        assert_eq!(ids(&errored), ["a"]);

        let failed = collect_paginated(
            page(&["a"], Some("next")),
            far_deadline(),
            MAX_LIST_ENTRIES,
            |_, _| async { None },
        )
        .await;
        assert_eq!(ids(&failed), ["a"]);
    }

    #[tokio::test]
    async fn enforces_page_and_entry_caps_and_ignores_oversized_cursor() {
        let calls = Arc::new(AtomicUsize::new(0));
        let c2 = Arc::clone(&calls);
        let out = collect_paginated(
            page(&["s"], Some("cur-first")),
            far_deadline(),
            MAX_LIST_ENTRIES,
            move |_, _| {
                let n = c2.fetch_add(1, Ordering::SeqCst);
                async move { Some(page(&["s"], Some(&format!("cur-{n}")))) }
            },
        )
        .await;
        assert_eq!(calls.load(Ordering::SeqCst), MAX_LIST_PAGES - 1);
        assert_eq!(out.len(), MAX_LIST_PAGES);

        let big: Vec<String> = (0..MAX_LIST_ENTRIES + 50)
            .map(|i| format!("s{i}"))
            .collect();
        let big_refs: Vec<&str> = big.iter().map(String::as_str).collect();
        let full = page(&big_refs, Some("more"));
        let capped = collect_paginated(full.clone(), far_deadline(), usize::MAX, move |_, _| {
            let f = full.clone();
            async move { Some(f) }
        })
        .await;
        assert_eq!(capped.len(), MAX_LIST_ENTRIES);

        let huge_cursor = "c".repeat(MAX_CURSOR_LEN + 1);
        let (_, next) = split_list_page(&page(&["a"], Some(&huge_cursor)));
        assert!(next.is_none());
    }

    #[tokio::test]
    async fn caller_entry_cap_stops_paging_once_enough_entries_are_collected() {
        let calls = Arc::new(AtomicUsize::new(0));
        let c2 = Arc::clone(&calls);
        let out = collect_paginated(
            page(&["a", "b"], Some("c0")),
            far_deadline(),
            5,
            move |_, _| {
                let n = c2.fetch_add(1, Ordering::SeqCst);
                async move { Some(page(&["x", "y"], Some(&format!("c{}", n + 1)))) }
            },
        )
        .await;
        assert_eq!(out.len(), 5);
        assert_eq!(
            calls.load(Ordering::SeqCst),
            2,
            "no page fetched past the cap"
        );
    }

    #[tokio::test]
    async fn exhausted_deadline_still_returns_first_page_only() {
        let calls = Arc::new(AtomicUsize::new(0));
        let c2 = Arc::clone(&calls);
        let out = collect_paginated(
            page(&["s"], Some("cur-0")),
            Instant::now(),
            MAX_LIST_ENTRIES,
            move |_, _| {
                c2.fetch_add(1, Ordering::SeqCst);
                async { Some(page(&["t"], None)) }
            },
        )
        .await;
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(
            ids(&out),
            ["s"],
            "first page always renders even with an exhausted budget"
        );
    }

    /// Each follow-up page is clamped to the time left before the shared deadline, so a stalled
    /// page started just before the deadline can never extend the listing past the budget.
    #[tokio::test(start_paused = true)]
    async fn follow_up_pages_are_clamped_to_the_remaining_total_budget() {
        let budget = Duration::from_millis(2_500);
        let started = Instant::now();
        let deadline = started + budget;
        let granted = Arc::new(Mutex::new(Vec::new()));
        let g2 = Arc::clone(&granted);
        let out = collect_paginated(
            page(&["p1"], Some("c1")),
            deadline,
            MAX_LIST_ENTRIES,
            move |cursor, remaining| {
                g2.lock().expect("lock").push(remaining);
                async move {
                    if cursor == "c3" {
                        // Stalled agent: honours the clamped timeout and then gives up.
                        tokio::time::sleep(remaining).await;
                        return None;
                    }
                    tokio::time::sleep(Duration::from_millis(1_000)).await;
                    let n: usize = cursor[1..].parse().unwrap_or(0);
                    Some(page(
                        &[&format!("p{}", n + 1)],
                        Some(&format!("c{}", n + 1)),
                    ))
                }
            },
        )
        .await;
        assert_eq!(ids(&out), ["p1", "p2", "p3"]);
        let granted = granted.lock().expect("lock").clone();
        assert_eq!(
            granted,
            [
                budget,
                Duration::from_millis(1_500),
                Duration::from_millis(500)
            ],
            "each page gets only the time left before the shared deadline"
        );
        assert_eq!(
            started.elapsed(),
            budget,
            "listing never runs past its total budget"
        );
    }

    #[test]
    fn fleet_limits_scale_with_requested_limit_and_stay_bounded() {
        assert_eq!(ListPagingLimits::fleet(30).max_entries, 120);
        assert_eq!(ListPagingLimits::fleet(0).max_entries, 1);
        assert_eq!(
            ListPagingLimits::fleet(usize::MAX).max_entries,
            MAX_LIST_ENTRIES
        );
        assert!(ListPagingLimits::fleet(30).budget < Duration::from_secs(4));
        assert!(ListPagingLimits::CATALOG.budget < Duration::from_secs(12));
    }
}
