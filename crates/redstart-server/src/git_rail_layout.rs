use std::fmt::Write as _;

use serde::Serialize;

use crate::git_graph::{GitGraphCommit, GraphEdge, RawCommit};

/// Canonical 8-color branch lane palette shared across Web UI SVG and Android Canvas painters.
pub const RAIL_PALETTE: [&str; 8] = [
    "#f05a28", "#38bdf8", "#4ade80", "#c084fc", "#fbbf24", "#f472b6", "#2dd4bf", "#a3e635",
];

const PALETTE_SIZE: usize = RAIL_PALETTE.len();
const RAIL_MAX_LANES: usize = 10;

/// Semantic kind of a railway track segment inside one commit row.
/// Clients translate these logical track pieces into their native geometry (SVG, Canvas, TUI).
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RailTrackKind {
    /// Active branch continuing straight through this row from top to bottom.
    PassThrough,
    /// Straight segment entering the commit node from the top of the same lane.
    InStraight,
    /// Curved bend collapsing another active lane from the top into this commit node.
    InMerge,
    /// Straight segment continuing from the commit node to the bottom of the same lane.
    OutStraight,
    /// Curved fork branching out from this commit node into a newly allocated lane.
    OutFork,
    /// Curved bend connecting this commit node into an existing parent lane.
    OutJoin,
}

/// Semantic kind of the commit node rendered in a row.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RailNodeKind {
    /// Standard single-parent commit.
    Commit,
    /// Merge commit with two or more parents.
    Merge,
    /// Initial/root commit with no parents.
    Root,
    /// Branch tip with no incoming child lane above it.
    Tip,
}

/// Single semantic railway track piece for a commit row (coordinate-free).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct RailTrack {
    pub kind: RailTrackKind,
    pub from_lane: usize,
    pub to_lane: usize,
    pub color_idx: usize,
}

/// Semantic commit node descriptor for a commit row.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct RailNode {
    pub lane: usize,
    pub color_idx: usize,
    pub kind: RailNodeKind,
}

/// Host-computed semantic railway specification for one commit row.
/// Contains only lane topology and semantic piece kinds; clients own pixel/dp rendering.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SemanticRailRow {
    pub lanes: usize,
    pub node: RailNode,
    pub tracks: Vec<RailTrack>,
}

/// Returns the canonical palette as owned hex strings for JSON responses.
#[must_use]
pub fn rail_palette_vec() -> Vec<String> {
    RAIL_PALETTE.iter().map(|&hex| hex.to_owned()).collect()
}

/// Resolves a palette index into a hex color string.
#[must_use]
pub fn rail_color_at(palette: &[String], color_idx: usize) -> &str {
    if !palette.is_empty() {
        return &palette[color_idx % palette.len()];
    }
    RAIL_PALETTE[color_idx % RAIL_PALETTE.len()]
}

/// Renders SVG `<line>` and `<path>` elements for the Web UI directly from a [`SemanticRailRow`].
#[must_use]
pub fn render_semantic_rail_svg_paths(row: &SemanticRailRow, palette: &[String]) -> String {
    let lane_w: usize = 14;
    let h: usize = 100;
    let cy: usize = 50;
    let x_of = |lane: usize| 10 + lane * lane_w;

    let mut paths = String::new();
    for track in &row.tracks {
        let x1 = x_of(track.from_lane);
        let x2 = x_of(track.to_lane);
        let color = rail_color_at(palette, track.color_idx);
        match track.kind {
            RailTrackKind::PassThrough => {
                let _ = write!(
                    paths,
                    r#"<line x1="{x1}" y1="0" x2="{x1}" y2="{h}" stroke="{color}" stroke-width="2" stroke-opacity="0.78" vector-effect="non-scaling-stroke"/>"#
                );
            }
            RailTrackKind::InStraight => {
                let _ = write!(
                    paths,
                    r#"<line x1="{x1}" y1="0" x2="{x2}" y2="{cy}" stroke="{color}" stroke-width="2" vector-effect="non-scaling-stroke"/>"#
                );
            }
            RailTrackKind::InMerge => {
                let _ = write!(
                    paths,
                    r#"<path d="M {x1} 0 C {x1} 32.5, {x2} 17.5, {x2} {cy}" fill="none" stroke="{color}" stroke-width="2" vector-effect="non-scaling-stroke"/>"#
                );
            }
            RailTrackKind::OutStraight => {
                let _ = write!(
                    paths,
                    r#"<line x1="{x1}" y1="{cy}" x2="{x2}" y2="{h}" stroke="{color}" stroke-width="2" vector-effect="non-scaling-stroke"/>"#
                );
            }
            RailTrackKind::OutFork | RailTrackKind::OutJoin => {
                let _ = write!(
                    paths,
                    r#"<path d="M {x1} {cy} C {x1} 82.5, {x2} 67.5, {x2} {h}" fill="none" stroke="{color}" stroke-width="2" vector-effect="non-scaling-stroke"/>"#
                );
            }
        }
    }
    paths
}

/// Computes multi-rail DAG coordinates and semantic railway track descriptors for a topologically
/// ordered commit list.
///
/// Handles arbitrary branching, parallel merges, octopus merges (3+ parents),
/// branch tips, and multiple disconnected root commits without lane collisions.
pub(crate) fn compute_commit_graph(raw: Vec<RawCommit>) -> (usize, Vec<GitGraphCommit>) {
    let mut lanes: Vec<Option<String>> = Vec::new();
    let mut lane_colors: Vec<usize> = Vec::new();
    let mut next_color: usize = 0;
    let mut max_lanes: usize = 0;
    let mut out = Vec::with_capacity(raw.len());

    for commit in raw {
        let matching_cols: Vec<usize> = lanes
            .iter()
            .enumerate()
            .filter_map(|(idx, slot)| {
                (slot.as_deref() == Some(commit.hash.as_str())).then_some(idx)
            })
            .collect();

        let (col, color_idx, mut in_edges) = if let Some(&primary) = matching_cols.first() {
            let mut edges = Vec::with_capacity(matching_cols.len());
            for &m in &matching_cols {
                edges.push(GraphEdge {
                    from_col: m,
                    to_col: primary,
                    color_idx: lane_colors[m],
                });
                if m != primary {
                    lanes[m] = None;
                }
            }
            (primary, lane_colors[primary], edges)
        } else {
            let allocated = allocate_lane(&mut lanes, &mut lane_colors, &mut next_color);
            (allocated, lane_colors[allocated], Vec::new())
        };

        let (pass_through, mut tracks) =
            collect_passthrough_and_in_tracks(&lanes, &lane_colors, col, &mut in_edges);

        let (out_edges, out_tracks) = route_outgoing_edges(
            col,
            color_idx,
            &commit.parents,
            &mut lanes,
            &mut lane_colors,
            &mut next_color,
        );
        tracks.extend(out_tracks);

        while lanes.last().is_some_and(Option::is_none) {
            lanes.pop();
            lane_colors.pop();
        }

        let row_width = compute_row_width(col, &pass_through, &in_edges, &out_edges);
        max_lanes = max_lanes.max(row_width);

        let node_kind = classify_node_kind(commit.parents.len(), in_edges.is_empty());
        let short_hash = commit.hash.chars().take(7).collect();
        let rail = SemanticRailRow {
            lanes: 1,
            node: RailNode {
                lane: col,
                color_idx,
                kind: node_kind,
            },
            tracks,
        };
        out.push(GitGraphCommit {
            hash: commit.hash,
            short_hash,
            parents: commit.parents,
            author: commit.author,
            timestamp: commit.timestamp,
            subject: commit.subject,
            refs: commit.refs,
            col,
            color_idx,
            pass_through,
            in_edges,
            out_edges,
            rail,
        });
    }

    let clamped_lanes = max_lanes.clamp(1, RAIL_MAX_LANES);
    for commit in &mut out {
        commit.rail.lanes = clamped_lanes;
    }

    (max_lanes, out)
}

fn collect_passthrough_and_in_tracks(
    lanes: &[Option<String>],
    lane_colors: &[usize],
    col: usize,
    in_edges: &mut Vec<GraphEdge>,
) -> (Vec<usize>, Vec<RailTrack>) {
    let mut pass_through = Vec::new();
    let mut tracks = Vec::new();
    for (idx, slot) in lanes.iter().enumerate() {
        if idx != col && slot.is_some() {
            pass_through.push(idx);
            tracks.push(RailTrack {
                kind: RailTrackKind::PassThrough,
                from_lane: idx,
                to_lane: idx,
                color_idx: lane_colors[idx],
            });
        }
    }
    in_edges.dedup();
    for edge in in_edges.iter() {
        tracks.push(RailTrack {
            kind: if edge.from_col == edge.to_col {
                RailTrackKind::InStraight
            } else {
                RailTrackKind::InMerge
            },
            from_lane: edge.from_col,
            to_lane: edge.to_col,
            color_idx: edge.color_idx,
        });
    }
    (pass_through, tracks)
}

fn classify_node_kind(parent_count: usize, is_tip: bool) -> RailNodeKind {
    if parent_count > 1 {
        RailNodeKind::Merge
    } else if parent_count == 0 {
        RailNodeKind::Root
    } else if is_tip {
        RailNodeKind::Tip
    } else {
        RailNodeKind::Commit
    }
}

fn compute_row_width(
    col: usize,
    pass_through: &[usize],
    in_edges: &[GraphEdge],
    out_edges: &[GraphEdge],
) -> usize {
    col.max(pass_through.iter().copied().max().unwrap_or(0))
        .max(
            in_edges
                .iter()
                .flat_map(|e| [e.from_col, e.to_col])
                .max()
                .unwrap_or(0),
        )
        .max(
            out_edges
                .iter()
                .flat_map(|e| [e.from_col, e.to_col])
                .max()
                .unwrap_or(0),
        )
        + 1
}

fn route_outgoing_edges(
    col: usize,
    color_idx: usize,
    parents: &[String],
    lanes: &mut Vec<Option<String>>,
    lane_colors: &mut Vec<usize>,
    next_color: &mut usize,
) -> (Vec<GraphEdge>, Vec<RailTrack>) {
    let mut out_edges = Vec::with_capacity(parents.len());
    let mut out_tracks = Vec::with_capacity(parents.len());
    if parents.is_empty() {
        lanes[col] = None;
        return (out_edges, out_tracks);
    }
    for (p_idx, parent_hash) in parents.iter().enumerate() {
        let existing = lanes
            .iter()
            .enumerate()
            .find(|(idx, slot)| *idx != col && slot.as_deref() == Some(parent_hash.as_str()))
            .map(|(idx, _)| idx);

        if p_idx == 0 {
            if let Some(target_col) = existing {
                out_edges.push(GraphEdge {
                    from_col: col,
                    to_col: target_col,
                    color_idx,
                });
                out_tracks.push(RailTrack {
                    kind: RailTrackKind::OutJoin,
                    from_lane: col,
                    to_lane: target_col,
                    color_idx,
                });
                lanes[col] = None;
            } else {
                lanes[col] = Some(parent_hash.clone());
                lane_colors[col] = color_idx;
                out_edges.push(GraphEdge {
                    from_col: col,
                    to_col: col,
                    color_idx,
                });
                out_tracks.push(RailTrack {
                    kind: RailTrackKind::OutStraight,
                    from_lane: col,
                    to_lane: col,
                    color_idx,
                });
            }
        } else if let Some(target_col) = existing {
            let target_color = lane_colors[target_col];
            out_edges.push(GraphEdge {
                from_col: col,
                to_col: target_col,
                color_idx: target_color,
            });
            out_tracks.push(RailTrack {
                kind: RailTrackKind::OutJoin,
                from_lane: col,
                to_lane: target_col,
                color_idx: target_color,
            });
        } else {
            let branch_col = allocate_lane(lanes, lane_colors, next_color);
            let branch_color = lane_colors[branch_col];
            lanes[branch_col] = Some(parent_hash.clone());
            out_edges.push(GraphEdge {
                from_col: col,
                to_col: branch_col,
                color_idx: branch_color,
            });
            out_tracks.push(RailTrack {
                kind: RailTrackKind::OutFork,
                from_lane: col,
                to_lane: branch_col,
                color_idx: branch_color,
            });
        }
    }
    (out_edges, out_tracks)
}

fn allocate_lane(
    lanes: &mut Vec<Option<String>>,
    lane_colors: &mut Vec<usize>,
    next_color: &mut usize,
) -> usize {
    let color = *next_color % PALETTE_SIZE;
    *next_color = next_color.wrapping_add(1);
    if let Some(free_idx) = lanes.iter().position(Option::is_none) {
        lane_colors[free_idx] = color;
        free_idx
    } else {
        let idx = lanes.len();
        lanes.push(None);
        lane_colors.push(color);
        idx
    }
}
