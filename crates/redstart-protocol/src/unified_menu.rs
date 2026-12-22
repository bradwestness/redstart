//! Shared unified session catalog, filtering, sorting, formatting, and smart-launch scoring rules.
//!
//! Single source of truth consumed by `redstart-server`, `redstart-core` (`UniFFI` for Android and
//! future iOS), and verified against Web UI TypeScript via shared golden JSON contract fixtures.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::hash::BuildHasher;

use serde::{Deserialize, Serialize};

/// Default number of non-live sessions retained in the `Recent` tab (in addition to all live
/// sessions and the currently active session).
pub const DEFAULT_RECENT_NON_LIVE_LIMIT: usize = 5;

/// Active filter tab in the unified multi-host session menu.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnifiedFilterTab {
    #[default]
    Recent,
    All,
    Pinned,
}

impl UnifiedFilterTab {
    /// Parses a stored/wire tab value (`"all"`, `"pinned"`, or defaults to `Recent`, including
    /// migrating legacy `"live"` values to `Recent`).
    #[must_use]
    pub fn from_stored(raw: Option<&str>) -> Self {
        match raw.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
            Some("all") => Self::All,
            Some("pinned") => Self::Pinned,
            _ => Self::Recent,
        }
    }

    /// Canonical wire/storage representation shared across Web UI and mobile clients.
    #[must_use]
    pub const fn wire_value(self) -> &'static str {
        match self {
            Self::Recent => "recent",
            Self::All => "all",
            Self::Pinned => "pinned",
        }
    }
}

/// Optional active-session context and recency cap applied when rendering the `Recent` tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnifiedRecentContext<'a> {
    pub active_session_id: Option<&'a str>,
    pub active_agent_id: Option<&'a str>,
    pub recent_limit: usize,
}

impl Default for UnifiedRecentContext<'_> {
    fn default() -> Self {
        Self {
            active_session_id: None,
            active_agent_id: None,
            recent_limit: DEFAULT_RECENT_NON_LIVE_LIMIT,
        }
    }
}

/// Active filter criteria for the unified session menu.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnifiedMenuFilters {
    #[serde(default)]
    pub tab: UnifiedFilterTab,
    #[serde(default)]
    pub host_id: Option<String>,
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub include_archived: bool,
}

impl UnifiedMenuFilters {
    /// Counts active secondary filters (`host_id`, `agent_id`, `include_archived`).
    #[must_use]
    pub fn active_advanced_count(&self) -> usize {
        usize::from(self.host_id.as_deref().is_some_and(|s| !s.is_empty()))
            + usize::from(self.agent_id.as_deref().is_some_and(|s| !s.is_empty()))
            + usize::from(self.include_archived)
    }
}

/// Minimal protocol-level unified session record used by shared filtering, sorting, and partition
/// rules across server and clients.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct UnifiedSessionSummary {
    pub host_id: String,
    pub host_name: String,
    pub is_self: bool,
    pub agent_id: String,
    pub agent_label: String,
    pub session_id: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    pub updated_at: i64,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub has_active_turn: bool,
    #[serde(default)]
    pub live_state: Option<String>,
}

/// Result of splitting sorted unified sessions into Live and Recent sections for the `All` tab.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnifiedLiveRecentPartition<T> {
    pub show_dividers: bool,
    pub live: Vec<T>,
    pub recent: Vec<T>,
}

/// Minimal host-location descriptor used for smart-launch recommendation ranking.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchRepoLocationSummary {
    pub host_id: String,
    pub score: i32,
    #[serde(default)]
    pub agents: Vec<String>,
}

/// Lightweight borrowed sort key for [`compare_unified_session_order`].
#[derive(Debug, Clone, Copy)]
pub struct UnifiedSessionSortKey<'a> {
    pub has_active_turn: bool,
    pub live_state: Option<&'a str>,
    pub pinned: bool,
    pub updated_at: i64,
    pub session_id: &'a str,
}

/// 3-tier live priority rank: `2` = active turn, `1` = live local/external process, `0` = idle.
#[must_use]
pub fn live_state_rank(has_active_turn: bool, live_state: Option<&str>) -> u8 {
    if has_active_turn || live_state == Some("active_turn") {
        2
    } else {
        u8::from(matches!(live_state, Some("live_local" | "live_external")))
    }
}

/// Returns `true` when a session has an active turn or a live local/external process.
#[must_use]
pub fn is_session_live(has_active_turn: bool, live_state: Option<&str>) -> bool {
    live_state_rank(has_active_turn, live_state) > 0
}

/// Canonical total ordering for unified sessions: live rank DESC, pinned DESC, `updated_at` DESC,
/// `session_id` ASC.
#[must_use]
pub fn compare_unified_session_order(
    a: UnifiedSessionSortKey<'_>,
    b: UnifiedSessionSortKey<'_>,
) -> Ordering {
    let live_a = live_state_rank(a.has_active_turn, a.live_state);
    let live_b = live_state_rank(b.has_active_turn, b.live_state);
    live_b
        .cmp(&live_a)
        .then_with(|| b.pinned.cmp(&a.pinned))
        .then_with(|| b.updated_at.cmp(&a.updated_at))
        .then_with(|| a.session_id.cmp(b.session_id))
}

/// Sorts unified session summaries using [`compare_unified_session_order`].
pub fn sort_unified_session_summaries(items: &mut [UnifiedSessionSummary]) {
    items.sort_by(|a, b| {
        compare_unified_session_order(
            UnifiedSessionSortKey {
                has_active_turn: a.has_active_turn,
                live_state: a.live_state.as_deref(),
                pinned: a.pinned,
                updated_at: a.updated_at,
                session_id: &a.session_id,
            },
            UnifiedSessionSortKey {
                has_active_turn: b.has_active_turn,
                live_state: b.live_state.as_deref(),
                pinned: b.pinned,
                updated_at: b.updated_at,
                session_id: &b.session_id,
            },
        )
    });
}

/// Filters and sorts unified session summaries using the shared tab, host, agent, archived,
/// full-text query, and local search-snippet rules with default `Recent` tab capping.
#[must_use]
pub fn filter_and_sort_unified_sessions<S: BuildHasher>(
    items: &[UnifiedSessionSummary],
    filters: &UnifiedMenuFilters,
    raw_query: &str,
    search_snippets: Option<&HashMap<String, String, S>>,
) -> Vec<UnifiedSessionSummary> {
    filter_and_sort_unified_sessions_with_context(
        items,
        filters,
        raw_query,
        search_snippets,
        UnifiedRecentContext::default(),
    )
}

/// Filters and sorts unified session summaries with explicit `Recent`-tab context (preserving the
/// active session even if idle/older than the top `recent_limit` non-live sessions).
#[must_use]
pub fn filter_and_sort_unified_sessions_with_context<S: BuildHasher>(
    items: &[UnifiedSessionSummary],
    filters: &UnifiedMenuFilters,
    raw_query: &str,
    search_snippets: Option<&HashMap<String, String, S>>,
    ctx: UnifiedRecentContext<'_>,
) -> Vec<UnifiedSessionSummary> {
    let q = raw_query.trim().to_ascii_lowercase();
    let host_filter = filters.host_id.as_deref().filter(|s| !s.is_empty());
    let agent_filter = filters.agent_id.as_deref().filter(|s| !s.is_empty());

    let mut filtered: Vec<UnifiedSessionSummary> = items
        .iter()
        .filter(|item| {
            if !filters.include_archived && item.archived {
                return false;
            }
            if filters.tab == UnifiedFilterTab::Pinned && !item.pinned {
                return false;
            }
            if let Some(hid) = host_filter
                && item.host_id != hid
            {
                return false;
            }
            if let Some(aid) = agent_filter
                && item.agent_id != aid
            {
                return false;
            }
            if !q.is_empty() {
                let snippet_hit = item.is_self
                    && search_snippets
                        .and_then(|m| m.get(&item.session_id))
                        .is_some_and(|s| !s.is_empty());
                if !snippet_hit {
                    let matches_text = [
                        item.title.as_deref().unwrap_or(""),
                        item.cwd.as_deref().unwrap_or(""),
                        item.host_name.as_str(),
                        item.agent_label.as_str(),
                        item.agent_id.as_str(),
                        item.session_id.as_str(),
                    ]
                    .iter()
                    .any(|field| field.to_ascii_lowercase().contains(&q));
                    if !matches_text {
                        return false;
                    }
                }
            }
            true
        })
        .cloned()
        .collect();

    if filters.tab == UnifiedFilterTab::Recent && q.is_empty() {
        return select_recent_window(filtered, ctx);
    }

    sort_unified_session_summaries(&mut filtered);
    filtered
}

fn select_recent_window(
    items: Vec<UnifiedSessionSummary>,
    ctx: UnifiedRecentContext<'_>,
) -> Vec<UnifiedSessionSummary> {
    let (mut live, mut non_live): (Vec<_>, Vec<_>) = items
        .into_iter()
        .partition(|item| is_session_live(item.has_active_turn, item.live_state.as_deref()));

    sort_unified_session_summaries(&mut live);
    non_live.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.session_id.cmp(&b.session_id))
    });

    let active_session = ctx
        .active_session_id
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let active_agent = ctx.active_agent_id.map(str::trim).filter(|s| !s.is_empty());
    let extra_active = active_session.and_then(|sid| {
        non_live
            .iter()
            .skip(ctx.recent_limit)
            .find(|item| {
                item.is_self
                    && item.session_id == sid
                    && active_agent
                        .is_none_or(|aid| item.agent_id.is_empty() || item.agent_id == aid)
            })
            .cloned()
    });
    non_live.truncate(ctx.recent_limit);
    if let Some(active_item) = extra_active {
        non_live.push(active_item);
    }

    live.extend(non_live);
    live
}

/// Splits sorted unified sessions into Live and Recent sections for subtle dividers on `Recent`/`All`.
#[must_use]
pub fn partition_unified_live_recent(
    items: &[UnifiedSessionSummary],
    tab: UnifiedFilterTab,
) -> UnifiedLiveRecentPartition<UnifiedSessionSummary> {
    let mut live = Vec::new();
    let mut recent = Vec::new();
    for item in items {
        if is_session_live(item.has_active_turn, item.live_state.as_deref()) {
            live.push(item.clone());
        } else {
            recent.push(item.clone());
        }
    }
    let show_dividers = matches!(tab, UnifiedFilterTab::Recent | UnifiedFilterTab::All)
        && !live.is_empty()
        && !recent.is_empty();
    UnifiedLiveRecentPartition {
        show_dividers,
        live,
        recent,
    }
}

/// Extracts the final path component from a Unix or Windows working directory path.
#[must_use]
pub fn folder_name_from_cwd(cwd: Option<&str>) -> String {
    let clean = cwd.unwrap_or("").trim().trim_end_matches(['/', '\\']);
    if clean.is_empty() {
        return String::new();
    }
    clean
        .split(['/', '\\'])
        .rfind(|part| !part.trim().is_empty())
        .unwrap_or(clean)
        .to_owned()
}

/// Returns `true` when `value` matches the canonical 36-character hyphenated UUID syntax.
#[must_use]
pub fn is_raw_uuid(value: &str) -> bool {
    let b = value.as_bytes();
    if b.len() != 36 {
        return false;
    }
    b.iter().enumerate().all(|(idx, byte)| match idx {
        8 | 13 | 18 | 23 => *byte == b'-',
        _ => byte.is_ascii_hexdigit(),
    })
}

/// Returns a clean human-readable session title, replacing raw UUIDs or blanks with folder name
/// or `"Untitled session"`.
#[must_use]
pub fn format_unified_session_title(
    title: Option<&str>,
    cwd: Option<&str>,
    session_id: &str,
) -> String {
    let trimmed = title.unwrap_or("").trim();
    if !trimmed.is_empty() && !is_raw_uuid(trimmed) {
        return trimmed.to_owned();
    }
    let folder = folder_name_from_cwd(cwd);
    if !folder.is_empty() {
        return folder;
    }
    let sid = session_id.trim();
    if !sid.is_empty() && !is_raw_uuid(sid) {
        return sid.to_owned();
    }
    "Untitled session".to_owned()
}

/// Formats a compact relative age label (`"now"`, `"5m"`, `"2h"`, `"3d"`, or `""` when unset).
#[must_use]
pub fn format_short_age(epoch_secs: i64, now_ms: i64) -> String {
    if epoch_secs <= 0 {
        return String::new();
    }
    let diff = now_ms.div_euclid(1_000).saturating_sub(epoch_secs).max(0);
    if diff < 60 {
        "now".to_owned()
    } else if diff < 3_600 {
        format!("{}m", diff / 60)
    } else if diff < 86_400 {
        format!("{}h", diff / 3_600)
    } else {
        format!("{}d", diff / 86_400)
    }
}

/// Normalizes a Git remote URL (SSH or HTTPS) to a canonical `git:host/owner/repo` grouping key,
/// or falls back to `name:<lowercase_name>`.
#[must_use]
pub fn normalize_repo_grouping_key(git_remote: Option<&str>, fallback_name: &str) -> String {
    if let Some(raw) = git_remote.map(str::trim).filter(|s| !s.is_empty()) {
        let stripped = raw
            .strip_prefix("https://")
            .or_else(|| raw.strip_prefix("http://"))
            .or_else(|| raw.strip_prefix("ssh://"))
            .unwrap_or(raw);
        let without_user = stripped.split_once('@').map_or(stripped, |(_, rest)| rest);
        let normalized = without_user
            .replacen(':', "/", 1)
            .trim_end_matches('/')
            .to_ascii_lowercase();
        let without_git = normalized.strip_suffix(".git").unwrap_or(&normalized);
        if !without_git.is_empty() {
            return format!("git:{without_git}");
        }
    }
    format!("name:{}", fallback_name.trim().to_ascii_lowercase())
}

/// Deterministic recommendation score for picking the default host for a repository.
#[must_use]
#[allow(clippy::fn_params_excessive_bools)]
pub fn score_launch_location(
    online: bool,
    can_wake: bool,
    role: &str,
    has_agents: bool,
    is_self: bool,
) -> i32 {
    let mut score = 0_i32;
    if online {
        score += 100;
    } else if can_wake {
        score += 10;
    }
    if role != "sandbox" {
        score += 20;
    }
    if has_agents {
        score += 30;
    }
    if is_self {
        score += 5;
    }
    score
}

/// Bonus added to a location's score when it already has the caller's preferred agent installed.
pub const PREFERRED_AGENT_SCORE_BONUS: i32 = 25;

/// Picks the index of the highest-scoring host location for a repo (stable on ties).
#[must_use]
pub fn pick_recommended_host_index(
    locations: &[LaunchRepoLocationSummary],
    preferred_agent_id: Option<&str>,
) -> Option<usize> {
    let pref = preferred_agent_id.map(str::trim).filter(|s| !s.is_empty());
    let mut best_idx: Option<usize> = None;
    let mut best_score = i32::MIN;
    for (idx, loc) in locations.iter().enumerate() {
        let bonus = if pref.is_some_and(|aid| loc.agents.iter().any(|a| a == aid)) {
            PREFERRED_AGENT_SCORE_BONUS
        } else {
            0
        };
        let total = loc.score.saturating_add(bonus);
        if best_idx.is_none() || total > best_score {
            best_idx = Some(idx);
            best_score = total;
        }
    }
    best_idx
}
