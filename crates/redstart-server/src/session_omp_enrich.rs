//! ACP v2-aligned `SessionInfo._meta` normalization, live-state resolution, subagent filtering,
//! and `rewind`/`edit`/`retry` revision family folding.

use std::collections::{HashMap, HashSet};
use std::hash::BuildHasher;

use serde_json::Value;

use crate::session_catalog::CatalogSessionEntry;
pub use crate::session_omp_disk::{
    OmpDiskSnapshot, OmpSessionHeader, collect_omp_disk_snapshot, collect_omp_disk_snapshot_from,
    extract_session_id_from_ref, is_omp_agent_id, is_omp_session_lock_held,
};

/// Parsed ACP v2-aligned session topology & runtime metadata for one catalog entry.
#[derive(Debug, Clone, Default)]
pub struct SessionMetaEnrichment {
    pub session_role: Option<String>,
    pub parent_session_id: Option<String>,
    pub fork_trigger: Option<String>,
    pub branch_of: Option<String>,
    pub continuation_of: Option<String>,
    pub live_state: Option<String>,
    pub message_count: Option<u64>,
    pub revision_count: Option<u32>,
}

/// Extracts canonical ACP v2-aligned `_meta` fields from a raw `session/list` JSON item.
#[must_use]
pub fn extract_upstream_session_meta(item: &Value) -> SessionMetaEnrichment {
    let meta = item.get("_meta");
    let get_str = |keys: &[&str]| -> Option<String> {
        for key in keys {
            if let Some(v) = meta
                .and_then(|m| m.get(*key))
                .or_else(|| item.get(*key))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                return Some(v.to_owned());
            }
        }
        None
    };

    let fork_trigger = get_str(&["forkTrigger", "fork_trigger"]).map(|s| s.to_ascii_lowercase());
    let raw_role = get_str(&["sessionRole", "session_role"]).map(|s| s.to_ascii_lowercase());
    // Goose (`goose acp` 1.6x+) tags `_meta.sessionType` as `user` | `scheduled` | `terminal` |
    // `sub_agent` | `hidden`; sub-agent and hidden utility sessions are parent-owned/internal.
    let goose_internal = get_str(&["sessionType", "session_type"]).is_some_and(|t| {
        matches!(
            t.to_ascii_lowercase().as_str(),
            "sub_agent" | "subagent" | "hidden"
        )
    });
    let origin = get_str(&["origin"])
        .map(|s| s.to_ascii_lowercase())
        .or_else(|| goose_internal.then(|| "subagent".to_owned()));
    let parent_session_id = get_str(&["parentSessionId", "parent_session_id", "parentSession"])
        .and_then(|raw| extract_session_id_from_ref(&raw));
    let branch_of =
        get_str(&["branchOf", "branch_of"]).and_then(|raw| extract_session_id_from_ref(&raw));
    let continuation_of = get_str(&["continuationOf", "continuation_of"])
        .and_then(|raw| extract_session_id_from_ref(&raw));
    let session_role = normalize_session_role(
        raw_role.as_deref(),
        fork_trigger.as_deref(),
        origin.as_deref(),
        continuation_of.is_some(),
        false,
    );
    let live_state = normalize_live_state(
        get_str(&["liveState", "live_state"]).as_deref(),
        meta.and_then(|m| m.get("ownedElsewhere").or_else(|| m.get("owned_elsewhere")))
            .and_then(Value::as_bool),
        meta.and_then(|m| m.get("live")).and_then(Value::as_bool),
    );
    let message_count = meta
        .and_then(|m| m.get("messageCount").or_else(|| m.get("message_count")))
        .and_then(Value::as_u64);
    let revision_count = meta
        .and_then(|m| m.get("revisionCount").or_else(|| m.get("revision_count")))
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .filter(|&n| n > 0);

    SessionMetaEnrichment {
        session_role,
        parent_session_id,
        fork_trigger,
        branch_of,
        continuation_of,
        live_state,
        message_count,
        revision_count,
    }
}

fn normalize_session_role(
    role: Option<&str>,
    fork_trigger: Option<&str>,
    origin: Option<&str>,
    has_continuation_of: bool,
    has_parent_session: bool,
) -> Option<String> {
    if let Some(r) = role {
        return match r {
            "main" | "subagent" | "fork" | "revision" => Some(r.to_owned()),
            _ => None,
        };
    }
    if matches!(origin, Some("subagent" | "advisor")) {
        return Some("subagent".to_owned());
    }
    if let Some(trigger) = fork_trigger {
        return match trigger {
            // `omp` uses `task`, `collab`, `btw`, `tan`, and default `linked` for parent-owned
            // background/child sessions.
            "task" | "collab" | "btw" | "tan" | "linked" => Some("subagent".to_owned()),
            "rewind" | "edit" | "retry" | "transfer" => Some("revision".to_owned()),
            "fork" => Some("fork".to_owned()),
            _ => None,
        };
    }
    if has_continuation_of {
        return Some("revision".to_owned());
    }
    // `omp` child/background sessions without `continuationOf` or explicit `forkTrigger: "fork"`
    // still carry `parentSession`; hide them as parent-owned child sessions.
    if has_parent_session {
        return Some("subagent".to_owned());
    }
    None
}

fn normalize_live_state(
    raw: Option<&str>,
    owned_elsewhere: Option<bool>,
    live_flag: Option<bool>,
) -> Option<String> {
    if let Some(s) = raw {
        return match s.to_ascii_lowercase().as_str() {
            "active_turn" | "live_local" | "live_external" | "idle" => Some(s.to_ascii_lowercase()),
            _ => None,
        };
    }
    if owned_elsewhere == Some(true) {
        return Some("live_external".to_owned());
    }
    if live_flag == Some(true) {
        return Some("live_local".to_owned());
    }
    None
}

/// Applies upstream `_meta`, live ownership, `omp` disk enrichment, ACP v2 subagent filtering,
/// and `rewind`/`edit`/`retry` family folding onto a merged session catalog.
#[must_use]
pub fn enrich_and_fold_catalog<S1: BuildHasher, S2: BuildHasher>(
    mut entries: Vec<CatalogSessionEntry>,
    raw_meta_by_id: &HashMap<String, SessionMetaEnrichment, S1>,
    loaded_sessions: &HashSet<String, S2>,
    omp_disk: Option<&OmpDiskSnapshot>,
) -> Vec<CatalogSessionEntry> {
    let mut branch_parent_by_id: HashMap<String, String> = HashMap::new();
    let mut revision_ids: HashSet<String> = HashSet::new();
    let mut subagent_ids: HashSet<String> = HashSet::new();

    for entry in &mut entries {
        let sid = entry.session_id.clone();
        let upstream = raw_meta_by_id.get(&sid);
        let disk = omp_disk.and_then(|s| s.headers.get(&sid));

        let fork_trigger = upstream
            .and_then(|u| u.fork_trigger.clone())
            .or_else(|| disk.and_then(|d| d.fork_trigger.clone()));
        let disk_origin = disk.and_then(|d| d.origin.as_deref());
        let parent_id = upstream
            .and_then(|u| u.parent_session_id.clone())
            .or_else(|| disk.and_then(|d| d.parent_session_id.clone()));
        let branch_of = upstream
            .and_then(|u| u.branch_of.clone())
            .or_else(|| disk.and_then(|d| d.branch_of.clone()));
        let continuation_of = upstream
            .and_then(|u| u.continuation_of.clone())
            .or_else(|| disk.and_then(|d| d.continuation_of.clone()));
        let role = upstream.and_then(|u| u.session_role.clone()).or_else(|| {
            normalize_session_role(
                None,
                fork_trigger.as_deref(),
                disk_origin,
                continuation_of.is_some(),
                parent_id.is_some(),
            )
        });

        let live_state = if entry.active_turn.is_some() {
            Some("active_turn".to_owned())
        } else if let Some(up_live) = upstream
            .and_then(|u| u.live_state.as_deref())
            .filter(|&s| s != "idle")
        {
            Some(up_live.to_owned())
        } else if loaded_sessions.contains(&sid) {
            Some("live_local".to_owned())
        } else if omp_disk.is_some_and(|d| d.live_locked_ids.contains(&sid)) {
            Some("live_external".to_owned())
        } else {
            None
        };

        if role.as_deref() == Some("subagent") {
            subagent_ids.insert(sid.clone());
        } else if role.as_deref() == Some("revision") {
            revision_ids.insert(sid.clone());
            if let Some(target) = branch_of.or(continuation_of).or_else(|| parent_id.clone())
                && target != sid
            {
                branch_parent_by_id.insert(sid.clone(), target);
            }
        }

        entry.session_role = role;
        entry.parent_session_id = parent_id;
        entry.live_state = live_state;
        entry.message_count = upstream.and_then(|u| u.message_count);
        entry.revision_count = upstream.and_then(|u| u.revision_count);
    }

    // 1. Hide parent-owned subagent sessions unless pinned or directly running an active turn.
    entries
        .retain(|e| !subagent_ids.contains(&e.session_id) || e.pinned || e.active_turn.is_some());

    // 2. Fold rewind/edit/retry revision families onto the single primary ("main") head.
    fold_revision_families(entries, &branch_parent_by_id, &revision_ids)
}

pub use redstart_protocol::unified_menu::live_state_rank;

fn live_rank(entry: &CatalogSessionEntry) -> u8 {
    live_state_rank(entry.active_turn.is_some(), entry.live_state.as_deref())
}

/// Orders catalog sessions with live sessions first (`active_turn` > `live_local`/`live_external` > idle),
/// then pinned, then most recently updated, then deterministic `session_id` tie-breaker.
pub fn sort_catalog_entries(entries: &mut [CatalogSessionEntry]) {
    use redstart_protocol::unified_menu::{UnifiedSessionSortKey, compare_unified_session_order};
    entries.sort_by(|a, b| {
        compare_unified_session_order(
            UnifiedSessionSortKey {
                has_active_turn: a.active_turn.is_some(),
                live_state: a.live_state.as_deref(),
                pinned: a.pinned,
                updated_at: a.updated_at,
                session_id: &a.session_id,
            },
            UnifiedSessionSortKey {
                has_active_turn: b.active_turn.is_some(),
                live_state: b.live_state.as_deref(),
                pinned: b.pinned,
                updated_at: b.updated_at,
                session_id: &b.session_id,
            },
        )
    });
}

fn fold_revision_families(
    mut entries: Vec<CatalogSessionEntry>,
    branch_parent_by_id: &HashMap<String, String>,
    revision_ids: &HashSet<String>,
) -> Vec<CatalogSessionEntry> {
    let idx_by_id: HashMap<String, usize> = entries
        .iter()
        .enumerate()
        .map(|(i, e)| (e.session_id.clone(), i))
        .collect();

    let mut family_members: HashMap<String, Vec<usize>> = HashMap::new();
    let mut seen_in_family: HashMap<String, HashSet<usize>> = HashMap::new();

    for (i, entry) in entries.iter().enumerate() {
        if !revision_ids.contains(&entry.session_id) {
            continue;
        }
        let mut cur_id = entry.session_id.as_str();
        let mut visited: HashSet<&str> = HashSet::from([cur_id]);
        let mut root_id = cur_id.to_owned();
        while let Some(parent_id) = branch_parent_by_id.get(cur_id) {
            if !visited.insert(parent_id.as_str()) {
                break;
            }
            root_id.clone_from(parent_id);
            cur_id = parent_id.as_str();
        }
        if root_id == entry.session_id {
            continue;
        }
        let seen = seen_in_family.entry(root_id.clone()).or_default();
        let members = family_members.entry(root_id.clone()).or_default();
        if let Some(&root_idx) = idx_by_id.get(&root_id)
            && seen.insert(root_idx)
        {
            members.push(root_idx);
        }
        if seen.insert(i) {
            members.push(i);
        }
    }

    let mut drop_indices: HashSet<usize> = HashSet::new();
    for members in family_members.values() {
        if members.len() < 2 {
            continue;
        }
        let head_idx = members
            .iter()
            .copied()
            .max_by(|&a, &b| {
                let ea = &entries[a];
                let eb = &entries[b];
                (!ea.archived)
                    .cmp(&!eb.archived)
                    .then_with(|| live_rank(ea).cmp(&live_rank(eb)))
                    .then_with(|| ea.updated_at.cmp(&eb.updated_at))
                    .then_with(|| b.cmp(&a))
            })
            .unwrap_or(members[0]);

        let head_archived = entries[head_idx].archived;
        let mut folded = 0u32;
        for &m_idx in members {
            if m_idx == head_idx {
                continue;
            }
            if entries[m_idx].pinned
                || entries[m_idx].active_turn.is_some()
                || (head_archived && !entries[m_idx].archived)
            {
                continue;
            }
            drop_indices.insert(m_idx);
            folded = folded.saturating_add(1);
        }
        if folded > 0 {
            entries[head_idx].session_role = Some("main".to_owned());
            let prev = entries[head_idx].revision_count.unwrap_or(0);
            entries[head_idx].revision_count = Some(prev.saturating_add(folded));
        }
    }

    entries
        .into_iter()
        .enumerate()
        .filter(|(i, _)| !drop_indices.contains(i))
        .map(|(_, e)| e)
        .collect()
}
