use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use super::rail::allocate_semantic_rails;
use super::{
    AGENT_HUB_PALETTE, AgentHubCounts, AgentHubFilter, AgentHubNode, AgentHubNodeInput,
    AgentHubSnapshot, MAX_AGENT_HUB_BADGE_CHARS, MAX_AGENT_HUB_NODE_ID_CHARS, MAX_AGENT_HUB_NODES,
    MAX_AGENT_HUB_TITLE_CHARS, sanitize_hub_text,
};

/// Deduplicates, cycle-breaks, orders topologically (active trees first, parents above children),
/// and computes a coordinate-free semantic railway graph for all nodes.
#[must_use]
pub fn build_agent_hub_snapshot(
    inputs: Vec<AgentHubNodeInput>,
    generated_at_ms: i64,
) -> AgentHubSnapshot {
    let mut by_id: BTreeMap<String, AgentHubNodeInput> = BTreeMap::new();
    for mut item in inputs {
        let Some(clean_id) = sanitize_hub_text(&item.node_id, MAX_AGENT_HUB_NODE_ID_CHARS) else {
            continue;
        };
        item.node_id.clone_from(&clean_id);
        item.title = sanitize_hub_text(&item.title, MAX_AGENT_HUB_TITLE_CHARS)
            .unwrap_or_else(|| clean_id.clone());
        item.subtitle = item
            .subtitle
            .as_deref()
            .and_then(|s| sanitize_hub_text(s, MAX_AGENT_HUB_TITLE_CHARS));
        item.role = item
            .role
            .as_deref()
            .and_then(|s| sanitize_hub_text(s, MAX_AGENT_HUB_BADGE_CHARS));
        item.agent_id = item
            .agent_id
            .as_deref()
            .and_then(|s| sanitize_hub_text(s, MAX_AGENT_HUB_BADGE_CHARS));
        item.host_id = item
            .host_id
            .as_deref()
            .and_then(|s| sanitize_hub_text(s, 128));
        item.host_name = item
            .host_name
            .as_deref()
            .and_then(|s| sanitize_hub_text(s, MAX_AGENT_HUB_BADGE_CHARS));
        item.parent_ids = item
            .parent_ids
            .into_iter()
            .filter_map(|p| sanitize_hub_text(&p, MAX_AGENT_HUB_NODE_ID_CHARS))
            .filter(|p| p != &clean_id)
            .collect();

        match by_id.get(&clean_id) {
            Some(existing) if existing.updated_at > item.updated_at => {}
            _ => {
                by_id.insert(clean_id, item);
            }
        }
    }

    // Keep only parent references that exist in the snapshot and break cycles deterministically.
    let valid_ids: BTreeSet<String> = by_id.keys().cloned().collect();
    for item in by_id.values_mut() {
        let mut seen = BTreeSet::new();
        item.parent_ids
            .retain(|p| valid_ids.contains(p) && seen.insert(p.clone()));
    }
    break_cycles(&mut by_id);

    // Build parent -> children adjacency and compute subtree ordering metrics.
    let mut children_map: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut roots: Vec<String> = Vec::new();
    for (id, item) in &by_id {
        if item.parent_ids.is_empty() {
            roots.push(id.clone());
        } else {
            for p in &item.parent_ids {
                children_map.entry(p.clone()).or_default().push(id.clone());
            }
        }
    }

    let mut memo_rank: BTreeMap<String, (u8, i64)> = BTreeMap::new();
    for id in by_id.keys() {
        compute_subtree_score(
            id,
            &by_id,
            &children_map,
            &mut memo_rank,
            &mut BTreeSet::new(),
        );
    }

    roots.sort_by_key(|id| node_sort_key(id, &memo_rank));
    for kids in children_map.values_mut() {
        kids.sort_by_key(|id| node_sort_key(id, &memo_rank));
    }

    let ordered = topological_dfs_order(&by_id, &roots, &children_map, &memo_rank);

    let kept_ids: BTreeSet<String> = ordered.iter().map(|(id, _)| id.clone()).collect();
    let counts = compute_counts(&ordered, &by_id);
    let nodes = allocate_semantic_rails(&ordered, &by_id, &children_map, &kept_ids);

    AgentHubSnapshot {
        generated_at_ms,
        palette: AGENT_HUB_PALETTE.iter().map(|&s| s.to_owned()).collect(),
        counts,
        nodes,
        host_count: 1,
        reachable_hosts: 1,
    }
}

/// Applies a view filter (`all` | `active` | `dag` | `forks`) while preserving ancestor context
/// so filtered trees remain visually connected, then recomputes the semantic railway layout.
#[must_use]
pub fn filter_agent_hub_snapshot(
    snapshot: &AgentHubSnapshot,
    filter: AgentHubFilter,
) -> AgentHubSnapshot {
    if filter == AgentHubFilter::All {
        return snapshot.clone();
    }
    let by_id: BTreeMap<&str, &AgentHubNode> = snapshot
        .nodes
        .iter()
        .map(|n| (n.node_id.as_str(), n))
        .collect();

    let mut include: BTreeSet<String> = BTreeSet::new();
    for node in &snapshot.nodes {
        let matches = match filter {
            AgentHubFilter::All => true,
            AgentHubFilter::Active => node.status.is_live() || node.status.needs_attention(),
            AgentHubFilter::Dag => node.kind.is_dag(),
            AgentHubFilter::Forks => node.kind.is_fork_or_revision(),
        };
        if matches {
            let mut stack = vec![node.node_id.as_str()];
            while let Some(cur) = stack.pop() {
                if !include.insert(cur.to_owned()) {
                    continue;
                }
                if let Some(n) = by_id.get(cur) {
                    for p in &n.parent_ids {
                        stack.push(p.as_str());
                    }
                }
            }
        }
    }

    let filtered_inputs: Vec<AgentHubNodeInput> = snapshot
        .nodes
        .iter()
        .filter(|n| include.contains(&n.node_id))
        .map(node_to_input)
        .collect();
    let mut rebuilt = build_agent_hub_snapshot(filtered_inputs, snapshot.generated_at_ms);
    // Preserve full-snapshot summary counts and fleet host counts while switching tabs.
    rebuilt.counts = snapshot.counts;
    rebuilt.host_count = snapshot.host_count;
    rebuilt.reachable_hosts = snapshot.reachable_hosts;
    rebuilt
}

fn node_to_input(n: &AgentHubNode) -> AgentHubNodeInput {
    AgentHubNodeInput {
        node_id: n.node_id.clone(),
        parent_ids: n.parent_ids.clone(),
        kind: n.kind,
        status: n.status,
        title: n.title.clone(),
        subtitle: n.subtitle.clone(),
        agent_id: n.agent_id.clone(),
        session_id: n.session_id.clone(),
        run_id: n.run_id.clone(),
        host_id: n.host_id.clone(),
        host_name: n.host_name.clone(),
        host_web_url: n.host_web_url.clone(),
        host_ws_url: n.host_ws_url.clone(),
        cwd: n.cwd.clone(),
        role: n.role.clone(),
        updated_at: n.updated_at,
        telemetry: n.telemetry.clone(),
        actions: n.actions,
    }
}

fn break_cycles(by_id: &mut BTreeMap<String, AgentHubNodeInput>) {
    let keys: Vec<String> = by_id.keys().cloned().collect();
    for start in keys {
        let parents = by_id.get(&start).map_or_default(|n| n.parent_ids.clone());
        let mut keep = Vec::with_capacity(parents.len());
        for parent in parents {
            if !reaches_target(&parent, &start, by_id, &mut BTreeSet::new()) {
                keep.push(parent);
            }
        }
        if let Some(node) = by_id.get_mut(&start) {
            node.parent_ids = keep;
        }
    }
}

fn reaches_target(
    cur: &str,
    target: &str,
    by_id: &BTreeMap<String, AgentHubNodeInput>,
    seen: &mut BTreeSet<String>,
) -> bool {
    if cur == target {
        return true;
    }
    if !seen.insert(cur.to_owned()) {
        return false;
    }
    by_id.get(cur).is_some_and(|node| {
        node.parent_ids
            .iter()
            .any(|p| reaches_target(p, target, by_id, seen))
    })
}

fn compute_subtree_score(
    id: &str,
    by_id: &BTreeMap<String, AgentHubNodeInput>,
    children: &BTreeMap<String, Vec<String>>,
    memo: &mut BTreeMap<String, (u8, i64)>,
    visiting: &mut BTreeSet<String>,
) -> (u8, i64) {
    if let Some(&cached) = memo.get(id) {
        return cached;
    }
    if !visiting.insert(id.to_owned()) {
        return (0, 0);
    }
    let mut best = by_id
        .get(id)
        .map_or((0, 0), |n| (n.status.priority_rank(), n.updated_at));
    if let Some(kids) = children.get(id) {
        for kid in kids {
            let sub = compute_subtree_score(kid, by_id, children, memo, visiting);
            if sub.0 > best.0 || (sub.0 == best.0 && sub.1 > best.1) {
                best = sub;
            }
        }
    }
    visiting.remove(id);
    memo.insert(id.to_owned(), best);
    best
}

fn node_sort_key(
    id: &str,
    memo_rank: &BTreeMap<String, (u8, i64)>,
) -> (Reverse<u8>, Reverse<i64>, String) {
    let (prio, ts) = memo_rank.get(id).copied().unwrap_or((0, 0));
    (Reverse(prio), Reverse(ts), id.to_owned())
}

/// Topological depth-first traversal: every parent in `by_id` is emitted before any of its
/// children, while keeping each subtree grouped tightly beneath its parent.
fn topological_dfs_order(
    by_id: &BTreeMap<String, AgentHubNodeInput>,
    roots: &[String],
    children_map: &BTreeMap<String, Vec<String>>,
    memo_rank: &BTreeMap<String, (u8, i64)>,
) -> Vec<(String, u32)> {
    let mut remaining_parents: BTreeMap<String, usize> = by_id
        .iter()
        .map(|(id, item)| (id.clone(), item.parent_ids.len()))
        .collect();
    let mut node_depth: BTreeMap<String, u32> = BTreeMap::new();
    let mut ordered: Vec<(String, u32)> = Vec::with_capacity(by_id.len().min(MAX_AGENT_HUB_NODES));
    let mut visited: BTreeSet<String> = BTreeSet::new();

    for root in roots {
        collect_topo_dfs(
            root,
            children_map,
            &mut remaining_parents,
            &mut node_depth,
            &mut visited,
            &mut ordered,
        );
    }

    // Safety net for any disconnected component not reached from `roots`.
    if ordered.len() < MAX_AGENT_HUB_NODES {
        let mut remaining: Vec<String> = by_id
            .keys()
            .filter(|id| !visited.contains(*id))
            .cloned()
            .collect();
        remaining.sort_by_key(|id| node_sort_key(id, memo_rank));
        for id in &remaining {
            collect_topo_dfs(
                id,
                children_map,
                &mut remaining_parents,
                &mut node_depth,
                &mut visited,
                &mut ordered,
            );
        }
    }

    ordered.truncate(MAX_AGENT_HUB_NODES);
    ordered
}

fn collect_topo_dfs(
    id: &str,
    children: &BTreeMap<String, Vec<String>>,
    remaining_parents: &mut BTreeMap<String, usize>,
    node_depth: &mut BTreeMap<String, u32>,
    visited: &mut BTreeSet<String>,
    out: &mut Vec<(String, u32)>,
) {
    if out.len() >= MAX_AGENT_HUB_NODES || !visited.insert(id.to_owned()) {
        return;
    }
    let depth = node_depth.get(id).copied().unwrap_or(0);
    out.push((id.to_owned(), depth));

    let Some(kids) = children.get(id) else {
        return;
    };
    let next_depth = depth.saturating_add(1);
    let mut ready_kids = Vec::new();
    for kid in kids {
        node_depth
            .entry(kid.clone())
            .and_modify(|d| *d = (*d).max(next_depth))
            .or_insert(next_depth);
        if let Some(rem) = remaining_parents.get_mut(kid) {
            *rem = rem.saturating_sub(1);
            if *rem == 0 {
                ready_kids.push(kid.as_str());
            }
        }
    }
    for kid in ready_kids {
        collect_topo_dfs(kid, children, remaining_parents, node_depth, visited, out);
    }
}

fn compute_counts(
    ordered: &[(String, u32)],
    by_id: &BTreeMap<String, AgentHubNodeInput>,
) -> AgentHubCounts {
    let mut counts = AgentHubCounts::default();
    for (id, _) in ordered {
        let Some(n) = by_id.get(id) else {
            continue;
        };
        counts.total = counts.total.saturating_add(1);
        if n.status.is_live() {
            counts.active = counts.active.saturating_add(1);
        }
        if n.status == super::AgentHubNodeStatus::WaitingChildren {
            counts.waiting_children = counts.waiting_children.saturating_add(1);
        }
        if n.status == super::AgentHubNodeStatus::Interrupted {
            counts.interrupted = counts.interrupted.saturating_add(1);
        }
        if n.kind.is_fork_or_revision() {
            counts.forks = counts.forks.saturating_add(1);
        }
        if n.kind.is_dag() {
            counts.dag_runs = counts.dag_runs.saturating_add(1);
        }
    }
    counts
}
