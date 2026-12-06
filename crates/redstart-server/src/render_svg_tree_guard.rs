//! Post-parse `usvg::Tree` resource guards for pure-Rust SVG rasterization (`resvg`).
//!
//! Runs a two-pass guard before invoking `resvg::render`:
//! 1. Pre-validation pass (without calling `layer_bounding_box()`/`stroke_bounding_box()`)
//!    enforces node/depth limits, finite transforms, and stroke/curve/dash bounds on every
//!    stroked path across groups, flattened text, clips, and masks so `tiny-skia`'s
//!    `PathStroker` can never be invoked on an unvalidated curve.
//! 2. Layer-budget pass safely computes `layer_bounding_box()` on pre-validated subtrees to
//!    bound isolated-group depth, count, and intermediate pixmap pixel allocations.

use resvg::tiny_skia::{IntRect, Rect, Transform};
use resvg::usvg;

use crate::render_svg_export::MAX_RASTER_PIXELS;
use crate::render_svg_guard::{MAX_MARKER_REFS, MAX_USVG_DEPTH, MAX_USVG_NODES};
use crate::render_svg_stroke_guard::{
    StrokeBudget, has_pattern_paint, transform_is_finite, validate_stroked_path,
};

const MAX_ISOLATED_DEPTH: usize = 4;
const MAX_ISOLATED_GROUPS: usize = 32;
const MAX_SMALL_CLIP_DIM: u32 = 160;
const MAX_SMALL_CLIP_GROUPS: usize = MAX_MARKER_REFS;
const MAX_ISOLATED_LAYER_PIXELS: u64 = MAX_RASTER_PIXELS * 2;

#[derive(Default)]
struct PrevalidateBudget {
    nodes: usize,
    strokes: StrokeBudget,
}

struct LayerBudget {
    nodes: usize,
    isolated_groups: usize,
    small_clip_groups: usize,
    isolated_pixels: u64,
    max_bbox: IntRect,
}

fn fit_to_rect(r: IntRect, bounds: IntRect) -> Option<IntRect> {
    let left = r.left().max(bounds.left());
    let top = r.top().max(bounds.top());
    let right = r.right().min(bounds.right());
    let bottom = r.bottom().min(bounds.bottom());
    IntRect::from_ltrb(left, top, right, bottom)
}

enum LayerIbbox {
    Invalid,
    Skipped,
    Allocated(IntRect),
}

/// Mirrors `resvg::render::render_layer`'s integer bounding box calculation and `max_bbox`
/// clamping so `validate_usvg_tree` tracks the exact allocated dimensions and `shift_ts`.
fn compute_layer_ibbox(bbox: Rect, max_bbox: IntRect) -> LayerIbbox {
    if !bbox.left().is_finite()
        || !bbox.top().is_finite()
        || !bbox.right().is_finite()
        || !bbox.bottom().is_finite()
    {
        return LayerIbbox::Invalid;
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let raw = (bbox.x().floor() as i32)
        .checked_sub(2)
        .zip((bbox.y().floor() as i32).checked_sub(2))
        .zip((bbox.width().ceil().max(0.0) as u32).checked_add(4))
        .zip((bbox.height().ceil().max(0.0) as u32).checked_add(4))
        .and_then(|(((x, y), w), h)| IntRect::from_xywh(x, y, w, h));
    let Some(raw_rect) = raw else {
        return LayerIbbox::Skipped;
    };
    fit_to_rect(raw_rect, max_bbox).map_or(LayerIbbox::Skipped, LayerIbbox::Allocated)
}

#[allow(clippy::cast_precision_loss)]
fn compute_layer_shift(bbox: Rect, ibbox: IntRect) -> Transform {
    let mut dx = bbox.x();
    let mut dy = bbox.y();
    dx -= bbox.x() - ibbox.x() as f32;
    dy -= bbox.y() - ibbox.y() as f32;
    Transform::from_translate(-dx, -dy)
}

fn prevalidate_clip_group(
    group: &usvg::Group,
    transform: Transform,
    budget: &mut PrevalidateBudget,
    depth: usize,
) -> bool {
    if depth > MAX_USVG_DEPTH as usize
        || !group.filters().is_empty()
        || !transform_is_finite(transform)
    {
        return false;
    }
    for child in group.children() {
        budget.nodes += 1;
        if budget.nodes > MAX_USVG_NODES {
            return false;
        }
        match child {
            usvg::Node::Group(g) => {
                let next_tf = transform.pre_concat(g.transform());
                if g.clip_path().is_some()
                    || g.mask().is_some()
                    || !prevalidate_clip_group(g, next_tf, budget, depth + 1)
                {
                    return false;
                }
            }
            usvg::Node::Text(t) => {
                let g = t.flattened();
                let next_tf = transform.pre_concat(g.transform());
                if !prevalidate_clip_group(g, next_tf, budget, depth + 1) {
                    return false;
                }
            }
            usvg::Node::Image(_) => return false,
            usvg::Node::Path(p) => {
                if !validate_stroked_path(p, transform, &mut budget.strokes) {
                    return false;
                }
            }
        }
    }
    true
}

fn prevalidate_group(
    parent: &usvg::Group,
    transform: Transform,
    budget: &mut PrevalidateBudget,
    depth: usize,
    in_mask: bool,
) -> bool {
    if depth > MAX_USVG_DEPTH as usize
        || !parent.filters().is_empty()
        || !transform_is_finite(transform)
    {
        return false;
    }
    for node in parent.children() {
        budget.nodes += 1;
        if budget.nodes > MAX_USVG_NODES {
            return false;
        }
        match node {
            usvg::Node::Group(g) => {
                if !g.filters().is_empty() || (in_mask && g.should_isolate()) {
                    return false;
                }
                let next_tf = transform.pre_concat(g.transform());
                if !transform_is_finite(next_tf) {
                    return false;
                }
                if let Some(clip) = g.clip_path()
                    && (clip.clip_path().is_some()
                        || !prevalidate_clip_group(
                            clip.root(),
                            next_tf.pre_concat(clip.transform()),
                            budget,
                            depth + 1,
                        ))
                {
                    return false;
                }
                if let Some(mask) = g.mask()
                    && (mask.mask().is_some()
                        || !prevalidate_group(
                            mask.root(),
                            next_tf.pre_concat(mask.root().transform()),
                            budget,
                            depth + 1,
                            true,
                        ))
                {
                    return false;
                }
                if !prevalidate_group(g, next_tf, budget, depth + 1, in_mask) {
                    return false;
                }
            }
            usvg::Node::Text(t) => {
                let g = t.flattened();
                let next_tf = transform.pre_concat(g.transform());
                if !prevalidate_group(g, next_tf, budget, depth + 1, in_mask) {
                    return false;
                }
            }
            usvg::Node::Image(_) => return false,
            usvg::Node::Path(p) => {
                if has_pattern_paint(p) || !validate_stroked_path(p, transform, &mut budget.strokes)
                {
                    return false;
                }
            }
        }
    }
    true
}

fn account_isolated_group(
    group: &usvg::Group,
    next_transform: Transform,
    budget: &mut LayerBudget,
    depth: usize,
    iso_depth: usize,
    in_mask: bool,
) -> Option<Transform> {
    if in_mask || iso_depth > MAX_ISOLATED_DEPTH {
        return None;
    }
    let layer_bbox = group
        .layer_bounding_box()
        .and_then(|b| b.transform(next_transform));
    let allocated_ibbox = match layer_bbox {
        Some(bbox) => match compute_layer_ibbox(bbox.to_rect(), budget.max_bbox) {
            LayerIbbox::Invalid => return None,
            LayerIbbox::Skipped => None,
            LayerIbbox::Allocated(ibbox) => Some((bbox.to_rect(), ibbox)),
        },
        None => None,
    };

    // usvg synthesizes a tiny clip-only isolated group for every `<marker>` without
    // `overflow="visible"` (including Mermaid arrowheads). Track those separately up to
    // MAX_SMALL_CLIP_GROUPS while keeping MAX_ISOLATED_GROUPS strict for general layers.
    let is_clip_only = group.clip_path().is_some()
        && group.mask().is_none()
        && group.opacity() == usvg::Opacity::ONE
        && group.blend_mode() == usvg::BlendMode::Normal;
    let is_small_clip = is_clip_only
        && allocated_ibbox.is_none_or(|(_, r)| {
            r.width() <= MAX_SMALL_CLIP_DIM && r.height() <= MAX_SMALL_CLIP_DIM
        });
    if is_small_clip {
        budget.small_clip_groups += 1;
        if budget.small_clip_groups > MAX_SMALL_CLIP_GROUPS {
            return None;
        }
    } else {
        budget.isolated_groups += 1;
        if budget.isolated_groups > MAX_ISOLATED_GROUPS {
            return None;
        }
    }

    let mut shifted_transform = next_transform;
    if let Some((bbox_rect, ibbox)) = allocated_ibbox {
        let layer_px = u64::from(ibbox.width()).saturating_mul(u64::from(ibbox.height()));
        if layer_px > MAX_RASTER_PIXELS {
            return None;
        }
        let mult =
            1 + u64::from(group.clip_path().is_some()) + u64::from(group.mask().is_some()) * 2;
        budget.isolated_pixels = budget
            .isolated_pixels
            .saturating_add(layer_px.saturating_mul(mult));
        if budget.isolated_pixels > MAX_ISOLATED_LAYER_PIXELS {
            return None;
        }
        let shift_ts = compute_layer_shift(bbox_rect, ibbox);
        shifted_transform = shift_ts.pre_concat(next_transform);
    }
    if let Some(mask) = group.mask()
        && !validate_group_layers(
            mask.root(),
            shifted_transform,
            budget,
            depth + 1,
            iso_depth,
            true,
        )
    {
        return None;
    }
    Some(shifted_transform)
}

fn validate_group_layers(
    parent: &usvg::Group,
    transform: Transform,
    budget: &mut LayerBudget,
    depth: usize,
    iso_depth: usize,
    in_mask: bool,
) -> bool {
    if depth > MAX_USVG_DEPTH as usize {
        return false;
    }
    for node in parent.children() {
        budget.nodes += 1;
        if budget.nodes > MAX_USVG_NODES {
            return false;
        }
        match node {
            usvg::Node::Group(g) => {
                let next_tf = transform.pre_concat(g.transform());
                let (child_tf, next_iso) = if g.should_isolate() {
                    let d = iso_depth + 1;
                    let Some(shifted) =
                        account_isolated_group(g, next_tf, budget, depth, d, in_mask)
                    else {
                        return false;
                    };
                    (shifted, d)
                } else {
                    (next_tf, iso_depth)
                };
                if !validate_group_layers(g, child_tf, budget, depth + 1, next_iso, in_mask) {
                    return false;
                }
            }
            usvg::Node::Text(t) => {
                let g = t.flattened();
                let next_tf = transform.pre_concat(g.transform());
                if !validate_group_layers(g, next_tf, budget, depth + 1, iso_depth, in_mask) {
                    return false;
                }
            }
            usvg::Node::Image(_) => return false,
            usvg::Node::Path(_) => {}
        }
    }
    true
}

/// Enforces strict node-count, stroke/curve/dash, and isolated-group depth/layer-pixel budgets
/// on a parsed `usvg::Tree` before invoking `resvg::render`.
pub(crate) fn validate_usvg_tree(
    tree: &usvg::Tree,
    root_transform: Transform,
    out_w: u32,
    out_h: u32,
) -> bool {
    let Some(max_bbox) = IntRect::from_xywh(
        i32::try_from(out_w).unwrap_or(i32::MAX).saturating_mul(-2),
        i32::try_from(out_h).unwrap_or(i32::MAX).saturating_mul(-2),
        out_w.saturating_mul(5),
        out_h.saturating_mul(5),
    ) else {
        return false;
    };
    let mut pre_budget = PrevalidateBudget::default();
    if !prevalidate_group(tree.root(), root_transform, &mut pre_budget, 0, false) {
        return false;
    }
    let mut layer_budget = LayerBudget {
        nodes: 0,
        isolated_groups: 0,
        small_clip_groups: 0,
        isolated_pixels: 0,
        max_bbox,
    };
    validate_group_layers(tree.root(), root_transform, &mut layer_budget, 0, 0, false)
}
