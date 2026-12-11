//! JSON deserialization helpers for workspace, semantic highlight, git rail, and schedule payloads.

use serde_json::Value;

use crate::workspace_api_models::{
    CoreFoldRange, CoreGraphEdge, CoreIntralineRange, CoreRailNode, CoreRailNodeKind,
    CoreRailTrack, CoreRailTrackKind, CoreScheduledTask, CoreSemanticHighlight,
    CoreSemanticRailRow, CoreSemanticSpan,
};

const MAX_PARSED_LINES: usize = 6_000;
const MAX_PARSED_SPANS_PER_LINE: usize = 256;
const MAX_PARSED_FOLDS: usize = 2_048;

pub(crate) fn opt_non_blank(val: &Value, key: &str) -> Option<String> {
    val.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(ToOwned::to_owned)
}

pub(crate) fn opt_str_or(val: &Value, key: &str, default: &str) -> String {
    val.get(key)
        .and_then(Value::as_str)
        .unwrap_or(default)
        .to_owned()
}

pub(crate) fn opt_i32(val: &Value, key: &str, default: i32) -> i32 {
    val.get(key)
        .and_then(Value::as_i64)
        .and_then(|n| i32::try_from(n).ok())
        .unwrap_or(default)
}

pub(crate) fn opt_i64(val: &Value, key: &str, default: i64) -> i64 {
    val.get(key).and_then(Value::as_i64).unwrap_or(default)
}

pub(crate) fn opt_non_neg_i64(val: &Value, key: &str) -> Option<i64> {
    val.get(key).and_then(Value::as_i64).filter(|&n| n >= 0)
}

pub(crate) fn opt_bool(val: &Value, key: &str, default: bool) -> bool {
    val.get(key).and_then(Value::as_bool).unwrap_or(default)
}

pub(crate) fn parse_string_list(val: &Value, key: &str) -> Vec<String> {
    val.get(key)
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn parse_i32_list(val: &Value, key: &str) -> Vec<i32> {
    val.get(key)
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|v| v.as_i64().and_then(|n| i32::try_from(n).ok()).unwrap_or(0))
                .collect()
        })
        .unwrap_or_default()
}

fn parse_span_row(row: &Value) -> Vec<CoreSemanticSpan> {
    row.as_array()
        .map(|spans| {
            spans
                .iter()
                .take(MAX_PARSED_SPANS_PER_LINE)
                .filter_map(|t| {
                    let arr = t.as_array()?;
                    if arr.len() < 3 {
                        return None;
                    }
                    let start = i32::try_from(arr[0].as_i64()?).ok()?;
                    let length = i32::try_from(arr[1].as_i64()?).ok()?;
                    let kind = i32::try_from(arr[2].as_i64()?).ok()?;
                    (start >= 0 && length > 0 && kind > 0).then_some(CoreSemanticSpan {
                        start,
                        length,
                        kind,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_intraline_row(row: &Value) -> Vec<CoreIntralineRange> {
    row.as_array()
        .map(|ranges| {
            ranges
                .iter()
                .take(MAX_PARSED_SPANS_PER_LINE)
                .filter_map(|t| {
                    let tuple = t.as_array()?;
                    if tuple.len() < 2 {
                        return None;
                    }
                    let start = i32::try_from(tuple[0].as_i64()?).ok()?;
                    let length = i32::try_from(tuple[1].as_i64()?).ok()?;
                    (start >= 0 && length > 0).then_some(CoreIntralineRange { start, length })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Parses a Redstart semantic highlight JSON object (`lines`, `intraline`, `folds`, `language`).
pub(crate) fn parse_semantic_highlight_value(obj: &Value) -> Option<CoreSemanticHighlight> {
    let lines_arr = obj.get("lines")?.as_array()?;
    let lines = lines_arr
        .iter()
        .take(MAX_PARSED_LINES)
        .map(parse_span_row)
        .collect();
    let intraline = obj
        .get("intraline")
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
        .map(|arr| {
            arr.iter()
                .take(MAX_PARSED_LINES)
                .map(parse_intraline_row)
                .collect()
        })
        .unwrap_or_default();
    let folds = obj
        .get("folds")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .take(MAX_PARSED_FOLDS)
                .filter_map(|t| {
                    let tuple = t.as_array()?;
                    if tuple.len() < 2 {
                        return None;
                    }
                    let start = i32::try_from(tuple[0].as_i64()?).ok()?;
                    let end = i32::try_from(tuple[1].as_i64()?).ok()?;
                    let kind = tuple
                        .get(2)
                        .and_then(Value::as_i64)
                        .and_then(|n| i32::try_from(n).ok())
                        .unwrap_or(0);
                    (start >= 0 && end > start).then_some(CoreFoldRange { start, end, kind })
                })
                .collect()
        })
        .unwrap_or_default();
    Some(CoreSemanticHighlight {
        language: opt_str_or(obj, "language", ""),
        lines,
        intraline,
        folds,
    })
}

/// Parses a semantic highlight JSON string directly across `UniFFI`.
#[uniffi::export]
#[must_use]
pub fn core_parse_semantic_highlight_json(raw_json: &str) -> Option<CoreSemanticHighlight> {
    let val: Value = serde_json::from_str(raw_json).ok()?;
    parse_semantic_highlight_value(&val)
}

pub(crate) fn parse_semantic_rail_row(obj: &Value) -> Option<CoreSemanticRailRow> {
    let node_obj = obj.get("node")?;
    let node_kind = match node_obj
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("commit")
    {
        "merge" => CoreRailNodeKind::Merge,
        "root" => CoreRailNodeKind::Root,
        "tip" => CoreRailNodeKind::Tip,
        _ => CoreRailNodeKind::Commit,
    };
    let node = CoreRailNode {
        lane: opt_i32(node_obj, "lane", 0),
        color_idx: opt_i32(node_obj, "color_idx", 0),
        kind: node_kind,
    };
    let tracks = obj
        .get("tracks")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|t| {
                    let kind = match t.get("kind").and_then(Value::as_str)? {
                        "pass_through" => CoreRailTrackKind::PassThrough,
                        "in_straight" => CoreRailTrackKind::InStraight,
                        "in_merge" => CoreRailTrackKind::InMerge,
                        "out_straight" => CoreRailTrackKind::OutStraight,
                        "out_fork" => CoreRailTrackKind::OutFork,
                        "out_join" => CoreRailTrackKind::OutJoin,
                        _ => return None,
                    };
                    Some(CoreRailTrack {
                        kind,
                        from_lane: opt_i32(t, "from_lane", 0),
                        to_lane: opt_i32(t, "to_lane", 0),
                        color_idx: opt_i32(t, "color_idx", 0),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Some(CoreSemanticRailRow {
        lanes: opt_i32(obj, "lanes", 1).max(1),
        node,
        tracks,
    })
}

pub(crate) fn parse_edges(val: &Value, key: &str) -> Vec<CoreGraphEdge> {
    val.get(key)
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter(|e| e.is_object())
                .map(|e| CoreGraphEdge {
                    from_col: opt_i32(e, "from_col", 0),
                    to_col: opt_i32(e, "to_col", 0),
                    color_idx: opt_i32(e, "color_idx", 0),
                })
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn parse_scheduled_task(val: &Value) -> Option<CoreScheduledTask> {
    let id = opt_non_blank(val, "id")?;
    Some(CoreScheduledTask {
        name: opt_non_blank(val, "name").unwrap_or_else(|| id.clone()),
        id,
        prompt: opt_str_or(val, "prompt", ""),
        cron_expr: opt_str_or(val, "cron_expr", ""),
        agent_id: opt_non_blank(val, "agent_id"),
        cwd: opt_str_or(val, "cwd", ""),
        reuse_session: opt_bool(val, "reuse_session", false),
        enabled: opt_bool(val, "enabled", true),
        last_run_at: opt_non_neg_i64(val, "last_run_at"),
        last_status: opt_non_blank(val, "last_status"),
        last_error: opt_non_blank(val, "last_error"),
        last_session_id: opt_non_blank(val, "last_session_id"),
        last_preview: opt_non_blank(val, "last_preview"),
        next_run_at: opt_non_neg_i64(val, "next_run_at"),
    })
}
