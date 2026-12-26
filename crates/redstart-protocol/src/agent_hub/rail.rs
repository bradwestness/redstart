//! Coordinate-free semantic railway lane & track allocator for the Visual Session Tree & Agent Hub.

use std::collections::{BTreeMap, BTreeSet};

use super::{
    AGENT_HUB_PALETTE, AgentHubNode, AgentHubNodeInput, AgentHubRailNode, AgentHubRailNodeKind,
    AgentHubRailRow, AgentHubRailTrack, AgentHubRailTrackKind, MAX_AGENT_HUB_LANES,
};

const PALETTE_LEN: usize = AGENT_HUB_PALETTE.len();
const MAX_VISUAL_LANE: usize = MAX_AGENT_HUB_LANES - 1;

const fn clamp_visual_lane(lane: usize) -> usize {
    if lane > MAX_VISUAL_LANE {
        MAX_VISUAL_LANE
    } else {
        lane
    }
}

fn push_clamped_track(
    tracks: &mut Vec<AgentHubRailTrack>,
    kind: AgentHubRailTrackKind,
    from_lane: usize,
    to_lane: usize,
    color_idx: usize,
) {
    let from = clamp_visual_lane(from_lane);
    let to = clamp_visual_lane(to_lane);
    if tracks
        .iter()
        .any(|t| t.kind == kind && t.from_lane == from && t.to_lane == to)
    {
        return;
    }
    tracks.push(AgentHubRailTrack {
        kind,
        from_lane: from,
        to_lane: to,
        color_idx,
    });
}

pub(super) fn allocate_semantic_rails(
    ordered: &[(String, u32)],
    by_id: &BTreeMap<String, AgentHubNodeInput>,
    children_map: &BTreeMap<String, Vec<String>>,
    kept_ids: &BTreeSet<String>,
) -> Vec<AgentHubNode> {
    let mut lanes: Vec<Option<String>> = Vec::new();
    let mut lane_colors: Vec<usize> = Vec::new();
    let mut next_color: usize = 0;
    let mut max_lanes: usize = 1;
    let mut rows: Vec<(AgentHubNodeInput, u32, AgentHubRailRow)> =
        Vec::with_capacity(ordered.len());

    for (idx, (id, depth)) in ordered.iter().enumerate() {
        let Some(input) = by_id.get(id) else {
            continue;
        };
        let (col, color_idx, incoming) =
            claim_incoming_lanes(id, &mut lanes, &mut lane_colors, &mut next_color);
        let mut tracks =
            collect_passthrough_and_incoming_tracks(&lanes, &lane_colors, col, &incoming);

        let future_children: Vec<&String> = children_map.get(id).map_or_default(|kids| {
            kids.iter()
                .filter(|kid| {
                    kept_ids.contains(*kid) && ordered[idx + 1..].iter().any(|(fut, _)| fut == *kid)
                })
                .collect()
        });

        route_children_out(
            &future_children,
            col,
            color_idx,
            &mut lanes,
            &mut lane_colors,
            &mut next_color,
            &mut tracks,
        );

        max_lanes = max_lanes.max(lanes.len()).max(col + 1);
        while lanes.last().is_some_and(Option::is_none) {
            lanes.pop();
            lane_colors.pop();
        }

        let kept_parent_count = input
            .parent_ids
            .iter()
            .filter(|p| kept_ids.contains(*p))
            .count();
        let node_kind = classify_rail_node_kind(
            kept_parent_count,
            incoming.len(),
            future_children.is_empty(),
        );
        let rail = AgentHubRailRow {
            lanes: max_lanes,
            node: AgentHubRailNode {
                lane: clamp_visual_lane(col),
                color_idx,
                kind: node_kind,
            },
            tracks,
        };
        rows.push((input.clone(), *depth, rail));
    }

    let final_lanes = max_lanes.clamp(1, MAX_AGENT_HUB_LANES);
    rows.into_iter()
        .map(|(input, depth, mut rail)| {
            rail.lanes = final_lanes;
            input_into_node(input, depth, rail)
        })
        .collect()
}

fn claim_incoming_lanes(
    id: &str,
    lanes: &mut Vec<Option<String>>,
    lane_colors: &mut Vec<usize>,
    next_color: &mut usize,
) -> (usize, usize, Vec<(usize, usize)>) {
    let matching_cols: Vec<usize> = lanes
        .iter()
        .enumerate()
        .filter_map(|(c, slot)| (slot.as_deref() == Some(id)).then_some(c))
        .collect();
    if let Some(&primary) = matching_cols.first() {
        let mut incoming = Vec::with_capacity(matching_cols.len());
        for &m in &matching_cols {
            incoming.push((m, lane_colors[m]));
            if m != primary {
                lanes[m] = None;
            }
        }
        (primary, lane_colors[primary], incoming)
    } else {
        let allocated = allocate_lane(lanes, lane_colors, next_color);
        (allocated, lane_colors[allocated], Vec::new())
    }
}

fn collect_passthrough_and_incoming_tracks(
    lanes: &[Option<String>],
    lane_colors: &[usize],
    col: usize,
    incoming: &[(usize, usize)],
) -> Vec<AgentHubRailTrack> {
    let mut tracks = Vec::new();
    for (c, slot) in lanes.iter().enumerate() {
        if c != col && slot.is_some() {
            push_clamped_track(
                &mut tracks,
                AgentHubRailTrackKind::PassThrough,
                c,
                c,
                lane_colors[c],
            );
        }
    }
    for &(from_lane, c_idx) in incoming {
        push_clamped_track(
            &mut tracks,
            if from_lane == col {
                AgentHubRailTrackKind::InStraight
            } else {
                AgentHubRailTrackKind::InMerge
            },
            from_lane,
            col,
            c_idx,
        );
    }
    tracks
}

const fn classify_rail_node_kind(
    parent_count: usize,
    incoming_count: usize,
    is_leaf: bool,
) -> AgentHubRailNodeKind {
    if parent_count == 0 {
        AgentHubRailNodeKind::Root
    } else if parent_count > 1 || incoming_count > 1 {
        AgentHubRailNodeKind::Merge
    } else if is_leaf {
        AgentHubRailNodeKind::Tip
    } else {
        AgentHubRailNodeKind::Commit
    }
}

fn input_into_node(input: AgentHubNodeInput, depth: u32, rail: AgentHubRailRow) -> AgentHubNode {
    AgentHubNode {
        node_id: input.node_id,
        parent_ids: input.parent_ids,
        kind: input.kind,
        status: input.status,
        title: input.title,
        subtitle: input.subtitle,
        agent_id: input.agent_id,
        session_id: input.session_id,
        run_id: input.run_id,
        host_id: input.host_id,
        host_name: input.host_name,
        host_web_url: input.host_web_url,
        host_ws_url: input.host_ws_url,
        cwd: input.cwd,
        role: input.role,
        updated_at: input.updated_at,
        depth,
        telemetry: input.telemetry,
        actions: input.actions,
        rail,
    }
}

fn route_children_out(
    future_children: &[&String],
    col: usize,
    color_idx: usize,
    lanes: &mut Vec<Option<String>>,
    lane_colors: &mut Vec<usize>,
    next_color: &mut usize,
    tracks: &mut Vec<AgentHubRailTrack>,
) {
    if future_children.is_empty() {
        if col < lanes.len() {
            lanes[col] = None;
        }
        return;
    }

    let first = future_children[0];
    if let Some(existing_col) = find_lane(lanes, first) {
        if col < lanes.len() {
            lanes[col] = None;
        }
        push_clamped_track(
            tracks,
            if existing_col == col {
                AgentHubRailTrackKind::OutStraight
            } else {
                AgentHubRailTrackKind::OutJoin
            },
            col,
            existing_col,
            color_idx,
        );
    } else {
        if col < lanes.len() {
            lanes[col] = Some(first.clone());
        }
        push_clamped_track(
            tracks,
            AgentHubRailTrackKind::OutStraight,
            col,
            col,
            color_idx,
        );
    }

    for &child in &future_children[1..] {
        if let Some(existing_col) = find_lane(lanes, child) {
            push_clamped_track(
                tracks,
                AgentHubRailTrackKind::OutJoin,
                col,
                existing_col,
                lane_colors[existing_col],
            );
        } else {
            let child_lane = allocate_lane(lanes, lane_colors, next_color);
            lanes[child_lane] = Some(child.clone());
            let kind = if child_lane == col {
                AgentHubRailTrackKind::OutStraight
            } else {
                AgentHubRailTrackKind::OutFork
            };
            push_clamped_track(tracks, kind, col, child_lane, lane_colors[child_lane]);
        }
    }
}

fn find_lane(lanes: &[Option<String>], target: &str) -> Option<usize> {
    lanes
        .iter()
        .position(|slot| slot.as_deref() == Some(target))
}

fn allocate_lane(
    lanes: &mut Vec<Option<String>>,
    lane_colors: &mut Vec<usize>,
    next_color: &mut usize,
) -> usize {
    let color = *next_color % PALETTE_LEN;
    *next_color = next_color.wrapping_add(1);
    if let Some(idx) = lanes.iter().position(Option::is_none) {
        lane_colors[idx] = color;
        idx
    } else {
        let idx = lanes.len();
        lanes.push(None);
        lane_colors.push(color);
        idx
    }
}
