//! Stroke, Bezier curve precision, and dash-expansion guards for `usvg::Path` nodes.
//!
//! Enforced during the pre-validation pass in [`crate::render_svg_tree_guard`] before any
//! `layer_bounding_box()`/`stroke_bounding_box()` or `resvg::render()` call so `tiny-skia`'s
//! `PathStroker` and `ContourMeasureIter` never bisect into ULP exhaustion or OOM.

use resvg::tiny_skia::{PathSegment, Point, Transform};
use resvg::usvg;

const MAX_STROKE_RES_SCALE: f64 = 1_024.0;
const MAX_STROKE_WIDTH: f64 = 2_048.0;
const MAX_SCALED_STROKE_WIDTH: f64 = 16_384.0;
const MAX_STROKE_COORD: f64 = 1_000_000.0;
const MAX_CURVED_STROKE_COORD: f64 = 65_536.0;
/// Keeps `f32` ULP of `(max_coord + stroke_radius)` strictly below
/// `inv_res_scale = 1 / (4 * res_scale)` so `PathStroker::quad_stroke` and
/// `cubic_stroke` converge instead of bisecting to ULP exhaustion.
const MAX_STROKE_CURVE_PRECISION_PRODUCT: f64 = 262_144.0;
const MAX_STROKE_CURVE_CONTROL_SPAN: f64 = 32_768.0;
const MAX_DASH_ARRAY_LEN: usize = 32;
const MAX_TOTAL_STROKE_FLATTEN_SEGMENTS: usize = 65_536;
const MAX_TOTAL_DASHES: usize = 36_000;

#[derive(Default)]
pub(crate) struct StrokeBudget {
    stroke_flatten_segments: usize,
    total_dashes: usize,
}

pub(crate) fn transform_is_finite(ts: Transform) -> bool {
    ts.sx.is_finite()
        && ts.kx.is_finite()
        && ts.ky.is_finite()
        && ts.sy.is_finite()
        && ts.tx.is_finite()
        && ts.ty.is_finite()
}

pub(crate) fn has_pattern_paint(path: &usvg::Path) -> bool {
    path.fill()
        .is_some_and(|f| matches!(f.paint(), usvg::Paint::Pattern(_)))
        || path
            .stroke()
            .is_some_and(|s| matches!(s.paint(), usvg::Paint::Pattern(_)))
}

fn point_within_bounds(p: Point, limit: f64) -> bool {
    let x = f64::from(p.x);
    let y = f64::from(p.y);
    x.is_finite() && y.is_finite() && x.abs() <= limit && y.abs() <= limit
}

fn curve_points_within_precision(pts: &[Point], stroke_radius: f64, stroke_res_scale: f64) -> bool {
    pts.iter().all(|&p| {
        if !point_within_bounds(p, MAX_CURVED_STROKE_COORD) {
            return false;
        }
        let max_coord = f64::from(p.x).abs().max(f64::from(p.y).abs());
        let prod = (max_coord + stroke_radius) * stroke_res_scale;
        prod.is_finite() && prod <= MAX_STROKE_CURVE_PRECISION_PRODUCT
    })
}

fn point_dist(a: Point, b: Point) -> f64 {
    (f64::from(b.x) - f64::from(a.x)).hypot(f64::from(b.y) - f64::from(a.y))
}

fn second_diff_max(p0: Point, p1: Point, p2: Point) -> f64 {
    let dx = (f64::from(p2.x) - 2.0 * f64::from(p1.x) + f64::from(p0.x)).abs();
    let dy = (f64::from(p2.y) - 2.0 * f64::from(p1.y) + f64::from(p0.y)).abs();
    dx.max(dy)
}

fn flatten_segments_from_second_diff(d2: f64, eff_res_scale: f64) -> usize {
    if !d2.is_finite() || d2 <= 0.0 {
        return 1;
    }
    // tiny-skia's ContourMeasureIter and PathStroker subdivide curves until deviation <= O(1 / res_scale);
    // each bisection divides the second difference by 4 and doubles leaves, so leaf count
    // is upper-bounded by 2 * ceil(sqrt(2 * d2 * res_scale)).
    let ratio = (2.0 * d2 * eff_res_scale).max(1.0);
    let est = (ratio.sqrt().ceil() * 2.0).clamp(1.0, f64::from(1_u32 << 20));
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    {
        est as usize
    }
}

fn stroke_resolution_scale(ts: Transform) -> Option<f64> {
    if !transform_is_finite(ts) {
        return None;
    }
    let sx = f64::from(ts.sx).hypot(f64::from(ts.kx));
    let sy = f64::from(ts.ky).hypot(f64::from(ts.sy));
    if !sx.is_finite() || !sy.is_finite() {
        return None;
    }
    let raw_scale = sx.max(sy);
    if raw_scale > MAX_STROKE_RES_SCALE {
        return None;
    }
    // Mirror PathStroker::compute_resolution_scale fallback to 1.0 when scale underflows.
    Some(if raw_scale >= 1e-15 { raw_scale } else { 1.0 })
}

fn validate_dasharray(dasharray: &[f32]) -> Option<f64> {
    if dasharray.len() > MAX_DASH_ARRAY_LEN {
        return None;
    }
    let mut interval_len = 0.0_f64;
    for &v in dasharray {
        let vf = f64::from(v);
        if !vf.is_finite() || vf < 0.0 {
            return None;
        }
        interval_len += vf;
    }
    (interval_len.is_finite() && interval_len > 0.0).then_some(interval_len)
}

fn validate_stroke_curve(
    pts: &[Point],
    span: f64,
    d2: f64,
    stroke_radius: f64,
    stroke_res_scale: f64,
) -> Option<(f64, usize)> {
    if !curve_points_within_precision(pts, stroke_radius, stroke_res_scale)
        || !span.is_finite()
        || span * stroke_res_scale > MAX_STROKE_CURVE_CONTROL_SPAN
    {
        return None;
    }
    let est = flatten_segments_from_second_diff(d2 + stroke_radius, stroke_res_scale);
    Some((span, est))
}

fn account_path_dashes(
    total_len: f64,
    contours_with_len: u32,
    dash_len: usize,
    interval_len: f64,
    budget: &mut StrokeBudget,
) -> bool {
    let pairs = u32::try_from((dash_len / 2).max(1)).unwrap_or(u32::MAX);
    let raw_dashes = (total_len / interval_len) * f64::from(pairs) + f64::from(contours_with_len);
    let max_dashes_f64 = f64::from(u32::try_from(MAX_TOTAL_DASHES).unwrap_or(u32::MAX));
    if !raw_dashes.is_finite() || raw_dashes > max_dashes_f64 {
        return false;
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let path_dashes = raw_dashes.ceil() as usize;
    budget.total_dashes = budget.total_dashes.saturating_add(path_dashes);
    budget.total_dashes <= MAX_TOTAL_DASHES
}

fn walk_stroke_segments(
    path: &usvg::Path,
    stroke_radius: f64,
    stroke_res_scale: f64,
    budget: &mut StrokeBudget,
) -> Option<(f64, u32)> {
    let mut prev = Point::zero();
    let mut contour_start = Point::zero();
    let mut contour_has_len = false;
    let mut contours_with_len: u32 = 0;
    let mut total_len = 0.0_f64;

    for seg in path.data().segments() {
        let (seg_len, est_segs) = match seg {
            PathSegment::MoveTo(p) => {
                if !point_within_bounds(p, MAX_STROKE_COORD) {
                    return None;
                }
                contour_has_len = false;
                prev = p;
                contour_start = p;
                continue;
            }
            PathSegment::LineTo(p) => {
                if !point_within_bounds(p, MAX_STROKE_COORD) {
                    return None;
                }
                let d = point_dist(prev, p);
                prev = p;
                (d, 1)
            }
            PathSegment::QuadTo(p1, p2) => {
                let span = point_dist(prev, p1) + point_dist(p1, p2);
                let d2 = second_diff_max(prev, p1, p2) * 0.25;
                let res = validate_stroke_curve(
                    &[prev, p1, p2],
                    span,
                    d2,
                    stroke_radius,
                    stroke_res_scale,
                )?;
                prev = p2;
                res
            }
            PathSegment::CubicTo(p1, p2, p3) => {
                let span = point_dist(prev, p1) + point_dist(p1, p2) + point_dist(p2, p3);
                let d2 = second_diff_max(prev, p1, p2).max(second_diff_max(p1, p2, p3));
                let res = validate_stroke_curve(
                    &[prev, p1, p2, p3],
                    span,
                    d2,
                    stroke_radius,
                    stroke_res_scale,
                )?;
                prev = p3;
                res
            }
            PathSegment::Close => {
                let d = point_dist(prev, contour_start);
                prev = contour_start;
                (d, 1)
            }
        };
        if !seg_len.is_finite() {
            return None;
        }
        budget.stroke_flatten_segments = budget.stroke_flatten_segments.saturating_add(est_segs);
        if budget.stroke_flatten_segments > MAX_TOTAL_STROKE_FLATTEN_SEGMENTS {
            return None;
        }
        total_len += seg_len;
        if seg_len > 0.0 && !contour_has_len {
            contour_has_len = true;
            contours_with_len = contours_with_len.saturating_add(1);
        }
    }
    Some((total_len, contours_with_len))
}

/// Validates every stroked `usvg::Path` (both dashed and non-dashed) against transform scale,
/// stroke-width, curve coordinate/ULP precision, control-span, flatten-segment, and dash budgets.
pub(crate) fn validate_stroked_path(
    path: &usvg::Path,
    transform: Transform,
    budget: &mut StrokeBudget,
) -> bool {
    let Some(stroke) = path.stroke() else {
        return true;
    };
    let Some(eff_res_scale) = stroke_resolution_scale(transform) else {
        return false;
    };
    // Both `resvg::render` (at `eff_res_scale`) and `Path::calculate_stroke_bbox` (at `1.0`)
    // invoke `PathStroker`, so bound against the stricter of the two.
    let stroke_res_scale = eff_res_scale.max(1.0);
    let stroke_width = f64::from(stroke.width().get());
    if !stroke_width.is_finite()
        || stroke_width <= 0.0
        || stroke_width > MAX_STROKE_WIDTH
        || stroke_width * stroke_res_scale > MAX_SCALED_STROKE_WIDTH
    {
        return false;
    }
    let dash_info = match stroke.dasharray() {
        Some(da) if !da.is_empty() => {
            let Some(interval_len) = validate_dasharray(da) else {
                return false;
            };
            Some((da.len(), interval_len))
        }
        _ => None,
    };
    let Some((total_len, contours_with_len)) =
        walk_stroke_segments(path, stroke_width * 0.5, stroke_res_scale, budget)
    else {
        return false;
    };
    match dash_info {
        Some((dash_len, interval_len)) => {
            account_path_dashes(total_len, contours_with_len, dash_len, interval_len, budget)
        }
        None => true,
    }
}
