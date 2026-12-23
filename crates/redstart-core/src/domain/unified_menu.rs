//! `UniFFI` wrappers over `redstart_protocol::unified_menu` and smart-launch resolution helpers.

use std::collections::HashSet;

use redstart_protocol::unified_menu::{
    DEFAULT_RECENT_NON_LIVE_LIMIT, LaunchRepoLocationSummary, UnifiedSessionSortKey,
    compare_unified_session_order, folder_name_from_cwd, format_short_age,
    format_unified_session_title, is_session_live, pick_recommended_host_index,
};

/// Active filter tab in the unified multi-host session menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum CoreUnifiedFilterTab {
    Recent,
    All,
    Pinned,
}

/// Minimal session metadata needed to filter and sort unified sessions by index.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreUnifiedMenuSessionInput {
    pub host_id: String,
    pub host_name: String,
    pub is_self: bool,
    pub agent_id: String,
    pub agent_label: String,
    pub session_id: String,
    pub title: Option<String>,
    pub cwd: Option<String>,
    pub updated_at: i64,
    pub pinned: bool,
    pub archived: bool,
    pub has_active_turn: bool,
    pub live_state: Option<String>,
}

/// Filter criteria for [`core_filter_and_sort_unified_sessions`].
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreUnifiedFilterState {
    pub tab: CoreUnifiedFilterTab,
    pub host_id: Option<String>,
    pub agent_id: Option<String>,
    pub include_archived: bool,
    pub active_session_id: Option<String>,
    pub active_agent_id: Option<String>,
    pub recent_limit: Option<u32>,
}

/// Minimal host-location descriptor for [`core_pick_recommended_host_index`].
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreLaunchRepoLocationInput {
    pub host_id: String,
    pub score: i32,
    pub agents: Vec<String>,
}

/// Result of reconciling an auto-populated worktree base ref against user edits.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreAutoBaseRefUpdate {
    pub base_ref: String,
    pub last_auto_base: String,
}

fn sanitize_agent_slug(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(20));
    let mut prev_dash = false;
    for ch in raw.chars() {
        if out.len() >= 20 {
            break;
        }
        let lc = ch.to_ascii_lowercase();
        if lc.is_ascii_alphanumeric() {
            out.push(lc);
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        "agent".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn matches_agent_filter(item_agent_id: &str, filter_agent_id: &str) -> bool {
    if item_agent_id == filter_agent_id {
        return true;
    }
    let mut parts = item_agent_id.split('_');
    match (
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
    ) {
        (Some("remote"), Some(_host), Some(agent_part), Some(_hash), None) => {
            agent_part == sanitize_agent_slug(filter_agent_id)
        }
        _ => false,
    }
}

#[cfg(test)]
mod remote_agent_filter_tests {
    use super::matches_agent_filter;

    #[test]
    fn matches_only_remote_agent_segment_with_slug_normalization() {
        assert!(matches_agent_filter("agy", "agy"));
        assert!(matches_agent_filter("remote_peer1_agy_98ce2596", "agy"));
        assert!(!matches_agent_filter(
            "remote_claude_qwen_1234abcd",
            "claude"
        ));
        assert!(matches_agent_filter("remote_claude_qwen_1234abcd", "qwen"));
        assert!(matches_agent_filter(
            "remote_mac_claude-code_deadbeef",
            "claude_code"
        ));
    }
}

/// Filters and sorts unified session inputs using `redstart_protocol::unified_menu` rules,
/// returning ordered 0-based indices into `sessions`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_filter_and_sort_unified_sessions(
    sessions: Vec<CoreUnifiedMenuSessionInput>,
    filters: CoreUnifiedFilterState,
    query: &str,
    search_snippet_session_ids: Vec<String>,
) -> Vec<u32> {
    let q = query.trim().to_lowercase();
    let host_filter = filters.host_id.as_deref().filter(|s| !s.is_empty());
    let agent_filter = filters.agent_id.as_deref().filter(|s| !s.is_empty());
    let snippet_ids: HashSet<&str> = search_snippet_session_ids
        .iter()
        .map(String::as_str)
        .collect();

    let mut matched: Vec<usize> = sessions
        .iter()
        .enumerate()
        .filter(|(_, item)| {
            if !filters.include_archived && item.archived {
                return false;
            }
            if filters.tab == CoreUnifiedFilterTab::Pinned && !item.pinned {
                return false;
            }
            if let Some(hid) = host_filter
                && item.host_id != hid
            {
                return false;
            }
            if let Some(aid) = agent_filter
                && !matches_agent_filter(&item.agent_id, aid)
            {
                return false;
            }
            if !q.is_empty() {
                let snippet_hit = item.is_self && snippet_ids.contains(item.session_id.as_str());
                if !snippet_hit {
                    let text_hit = [
                        item.title.as_deref().unwrap_or(""),
                        item.cwd.as_deref().unwrap_or(""),
                        item.host_name.as_str(),
                        item.agent_label.as_str(),
                        item.agent_id.as_str(),
                        item.session_id.as_str(),
                    ]
                    .iter()
                    .any(|f| f.to_lowercase().contains(&q));
                    if !text_hit {
                        return false;
                    }
                }
            }
            true
        })
        .map(|(idx, _)| idx)
        .collect();

    if filters.tab == CoreUnifiedFilterTab::Recent && q.is_empty() {
        return select_recent_indices(&sessions, matched, &filters);
    }

    sort_indices_canonical(&sessions, &mut matched);

    matched
        .into_iter()
        .filter_map(|idx| u32::try_from(idx).ok())
        .collect()
}

fn select_recent_indices(
    sessions: &[CoreUnifiedMenuSessionInput],
    matched: Vec<usize>,
    filters: &CoreUnifiedFilterState,
) -> Vec<u32> {
    let limit = filters
        .recent_limit
        .map_or(DEFAULT_RECENT_NON_LIVE_LIMIT, |n| n as usize);
    let (mut live, mut non_live): (Vec<usize>, Vec<usize>) = matched.into_iter().partition(|&i| {
        is_session_live(
            sessions[i].has_active_turn,
            sessions[i].live_state.as_deref(),
        )
    });
    sort_indices_canonical(sessions, &mut live);
    non_live.sort_by(|&ia, &ib| {
        sessions[ib]
            .updated_at
            .cmp(&sessions[ia].updated_at)
            .then_with(|| sessions[ia].session_id.cmp(&sessions[ib].session_id))
    });
    let active_session = filters
        .active_session_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let active_agent = filters
        .active_agent_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let extra_active = active_session.and_then(|sid| {
        non_live.iter().skip(limit).copied().find(|&idx| {
            let item = &sessions[idx];
            item.is_self
                && item.session_id == sid
                && active_agent.is_none_or(|aid| item.agent_id.is_empty() || item.agent_id == aid)
        })
    });
    non_live.truncate(limit);
    if let Some(active_idx) = extra_active {
        non_live.push(active_idx);
    }
    live.extend(non_live);
    live.into_iter()
        .filter_map(|idx| u32::try_from(idx).ok())
        .collect()
}

fn sort_indices_canonical(sessions: &[CoreUnifiedMenuSessionInput], indices: &mut [usize]) {
    indices.sort_by(|&ia, &ib| {
        let a = &sessions[ia];
        let b = &sessions[ib];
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

/// Picks the index of the highest-scoring host location for a repo (stable on ties).
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_pick_recommended_host_index(
    locations: Vec<CoreLaunchRepoLocationInput>,
    preferred_agent_id: Option<String>,
) -> Option<u32> {
    let summaries: Vec<LaunchRepoLocationSummary> = locations
        .into_iter()
        .map(|l| LaunchRepoLocationSummary {
            host_id: l.host_id,
            score: l.score,
            agents: l.agents,
        })
        .collect();
    pick_recommended_host_index(&summaries, preferred_agent_id.as_deref())
        .and_then(|idx| u32::try_from(idx).ok())
}

/// Returns the canonical empty-state copy for the unified session list.
#[uniffi::export]
#[must_use]
pub fn core_unified_empty_list_message(search_query: &str, tab: CoreUnifiedFilterTab) -> String {
    let searching = !search_query.trim().is_empty();
    match (searching, tab) {
        (true, CoreUnifiedFilterTab::Pinned) => "No matching pinned sessions.",
        (true, CoreUnifiedFilterTab::Recent | CoreUnifiedFilterTab::All) => "No matching sessions.",
        (false, CoreUnifiedFilterTab::Pinned) => "No pinned sessions.",
        (false, CoreUnifiedFilterTab::Recent | CoreUnifiedFilterTab::All) => "No sessions yet.",
    }
    .to_owned()
}

/// Extracts the final folder component from a Unix or Windows working directory path.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_unified_folder_name(cwd: Option<String>) -> String {
    folder_name_from_cwd(cwd.as_deref())
}

/// Formats a clean human-readable session display title, replacing raw UUIDs or blanks.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_unified_format_display_title(
    title: Option<String>,
    cwd: Option<String>,
    session_id: &str,
) -> String {
    format_unified_session_title(title.as_deref(), cwd.as_deref(), session_id)
}

/// Formats a compact relative age label (`"now"`, `"5m"`, `"2h"`, `"3d"`, or `""`).
#[uniffi::export]
#[must_use]
pub fn core_unified_format_short_age(epoch_secs: i64, now_ms: i64) -> String {
    format_short_age(epoch_secs, now_ms)
}

/// Formats the `·`-separated metadata subtitle line for a unified session drawer row.
#[allow(clippy::needless_pass_by_value, clippy::too_many_arguments)]
#[uniffi::export]
#[must_use]
pub fn core_unified_format_row_meta_line(
    agent_label: &str,
    host_name: &str,
    cwd: Option<String>,
    updated_at: i64,
    now_ms: i64,
    show_host_tag: bool,
    show_agent_tag: bool,
) -> String {
    let mut parts = Vec::with_capacity(4);
    if show_agent_tag && !agent_label.trim().is_empty() {
        parts.push(agent_label.to_owned());
    }
    if show_host_tag && !host_name.trim().is_empty() {
        parts.push(host_name.to_owned());
    }
    let folder = folder_name_from_cwd(cwd.as_deref());
    if !folder.is_empty() {
        parts.push(folder);
    }
    let age = format_short_age(updated_at, now_ms);
    if !age.is_empty() {
        parts.push(age);
    }
    parts.join(" · ")
}

/// Reconciles an auto-detected worktree base ref against the user's current input.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_resolve_auto_base_ref_update(
    has_info: bool,
    is_repo: bool,
    default_base_ref: Option<String>,
    current_base: &str,
    last_auto_base: &str,
) -> CoreAutoBaseRefUpdate {
    if has_info && is_repo {
        let next = default_base_ref
            .as_deref()
            .map_or_default(str::trim)
            .to_owned();
        if current_base.trim().is_empty() || current_base.trim() == last_auto_base {
            return CoreAutoBaseRefUpdate {
                base_ref: next.clone(),
                last_auto_base: next,
            };
        }
        return CoreAutoBaseRefUpdate {
            base_ref: current_base.to_owned(),
            last_auto_base: last_auto_base.to_owned(),
        };
    }
    if has_info && current_base.trim() == last_auto_base {
        return CoreAutoBaseRefUpdate {
            base_ref: String::new(),
            last_auto_base: String::new(),
        };
    }
    CoreAutoBaseRefUpdate {
        base_ref: current_base.to_owned(),
        last_auto_base: last_auto_base.to_owned(),
    }
}

/// Reconciles the selected agent ID against a host's available agents and fallback defaults.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_reconcile_selected_agent_id(
    selected_agent_id: Option<String>,
    host_agent_ids: Vec<String>,
    host_default_agent_id: Option<String>,
    is_remote_host: bool,
    active_agent_id: Option<String>,
    fallback_agent_ids: Vec<String>,
) -> Option<String> {
    let selected = selected_agent_id
        .as_deref()
        .filter(|s| !s.trim().is_empty());
    let active = active_agent_id.as_deref();
    if !host_agent_ids.is_empty() {
        if let Some(sel) = selected
            && host_agent_ids.iter().any(|id| id == sel)
        {
            return Some(sel.to_owned());
        }
        if let Some(act) = active
            && host_agent_ids.iter().any(|id| id == act)
        {
            return Some(act.to_owned());
        }
        if let Some(def) = host_default_agent_id
            && !def.trim().is_empty()
            && host_agent_ids.iter().any(|id| id == &def)
        {
            return Some(def);
        }
        return host_agent_ids.into_iter().next();
    }
    if is_remote_host {
        return None;
    }
    if let Some(sel) = selected
        && (fallback_agent_ids.is_empty() || fallback_agent_ids.iter().any(|id| id == sel))
    {
        return Some(sel.to_owned());
    }
    if let Some(act) = active
        && fallback_agent_ids.iter().any(|id| id == act)
    {
        return Some(act.to_owned());
    }
    fallback_agent_ids.into_iter().next().or(active_agent_id)
}
