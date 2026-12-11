use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::db::truncate_utf8_bytes;
use crate::db_events::{MAX_BODY_BYTES, MAX_THOUGHT_BYTES};
use crate::db_types::PersistedSessionEvent;
use crate::tool_classify::{ToolUiCard, classify_tool_card};
#[cfg(test)]
use crate::user_attachments::strip_attachment_trailers;
use crate::user_attachments::{
    UserAttachment, decode_user_raw_json, enrich_replayed_user_attachments,
    enrich_user_snapshot_item, infer_legacy_attachments, user_items_match,
};

/// Canonical reconciled timeline item returned by `POST /api/sessions/{id}/open` and
/// `GET /api/sessions/{id}/snapshot`.
#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SnapshotItem {
    pub id: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub thought: String,
    #[serde(default)]
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_json: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui_card: Option<ToolUiCard>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<UserAttachment>,
}

pub(crate) fn user_item(id: String, body: String) -> SnapshotItem {
    SnapshotItem {
        id,
        kind: "user".to_owned(),
        body,
        ..Default::default()
    }
}

pub(crate) fn agent_item(id: String, thought: String, body: String) -> SnapshotItem {
    SnapshotItem {
        id,
        kind: "agent".to_owned(),
        thought,
        body,
        ..Default::default()
    }
}

#[must_use]
pub fn is_terminal_tool_status(status: Option<&str>) -> bool {
    matches!(
        status.unwrap_or("").to_ascii_lowercase().as_str(),
        "completed" | "failed" | "error" | "cancelled" | "canceled"
    )
}

#[must_use]
pub fn persisted_event_to_snapshot_item(ev: &PersistedSessionEvent) -> Option<SnapshotItem> {
    match ev.kind.as_str() {
        "user" => {
            let cleaned_body =
                crate::user_harness_filter::strip_leading_harness_user_blocks(&ev.body);
            let decoded = decode_user_raw_json(ev.raw_json.as_deref());
            let attachments = if decoded.is_empty() {
                infer_legacy_attachments(cleaned_body)
            } else {
                decoded
            };
            if cleaned_body.is_empty() && attachments.is_empty() {
                return None;
            }
            let mut item = user_item(format!("db-{}", ev.item_key), cleaned_body.to_owned());
            item.attachments = attachments;
            Some(item)
        }
        "agent" => Some(agent_item(
            format!("db-{}", ev.item_key),
            ev.thought.clone(),
            ev.body.clone(),
        )),
        "tool" => {
            let title = ev
                .title
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("Tool call");
            let raw_val = ev
                .raw_json
                .as_deref()
                .and_then(|s| serde_json::from_str::<Value>(s).ok());
            let detail = (!ev.body.trim().is_empty()).then(|| ev.body.clone());
            let ui_card = classify_tool_card(title, raw_val.as_ref(), detail.as_deref());
            if ui_card.as_ref().is_some_and(|c| c.hide_from_timeline) {
                return None;
            }
            let tcid = ev
                .tool_call_id
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&ev.item_key)
                .to_owned();
            Some(SnapshotItem {
                id: format!("t-{tcid}"),
                kind: "tool".to_owned(),
                thought: String::new(),
                body: String::new(),
                tool_call_id: Some(tcid),
                title: Some(title.to_owned()),
                tool_kind: ev.tool_kind.clone(),
                status: Some(
                    ev.status
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or("completed")
                        .to_owned(),
                ),
                detail,
                raw_json: ev.raw_json.clone(),
                ui_card,
                attachments: Vec::new(),
            })
        }
        _ => None,
    }
}

const MIN_AGENT_PREFIX_MATCH_BYTES: usize = 16;
const ANCHOR_CONTEXT_WINDOW: usize = 16;
const REMAINDER_LOOKAHEAD_WINDOW: usize = 16;

fn items_exact_or_user_match(base: &SnapshotItem, extra: &SnapshotItem) -> bool {
    if base.kind != extra.kind {
        return false;
    }
    match base.kind.as_str() {
        "tool" => base
            .tool_call_id
            .as_deref()
            .filter(|s| !s.is_empty())
            .is_some_and(|id| extra.tool_call_id.as_deref() == Some(id)),
        "user" => user_items_match(base, extra),
        "agent" => {
            let bb = base.body.trim();
            let eb = extra.body.trim();
            let (bk, b_cap) = if bb.is_empty() {
                (base.thought.trim(), 80)
            } else {
                (bb, 160)
            };
            let (ek, e_cap) = if eb.is_empty() {
                (extra.thought.trim(), 80)
            } else {
                (eb, 160)
            };
            bk.chars().take(b_cap).eq(ek.chars().take(e_cap))
        }
        _ => false,
    }
}

fn text_matches_or_extends(a: &str, b: &str, has_matching_predecessor: bool) -> bool {
    !a.is_empty()
        && !b.is_empty()
        && (a == b
            || ((has_matching_predecessor || a.len().min(b.len()) >= MIN_AGENT_PREFIX_MATCH_BYTES)
                && (b.starts_with(a) || a.starts_with(b))))
}

fn same_or_extended_agent(
    base: &SnapshotItem,
    extra: &SnapshotItem,
    has_matching_predecessor: bool,
) -> bool {
    if base.kind != "agent" || extra.kind != "agent" {
        return false;
    }
    let bb = base.body.trim();
    let eb = extra.body.trim();
    if text_matches_or_extends(bb, eb, has_matching_predecessor) {
        return true;
    }
    bb.is_empty()
        && text_matches_or_extends(
            base.thought.trim(),
            extra.thought.trim(),
            has_matching_predecessor,
        )
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct AnchorScore {
    tool_matches: usize,
    ctx_len: usize,
    is_tail: bool,
    is_exact: bool,
    is_prefix_aligned: bool,
    inv_tail_dist: std::cmp::Reverse<usize>,
    extra_idx: usize,
}

fn find_best_anchor(out: &[SnapshotItem], extra: &[SnapshotItem]) -> Option<(usize, usize)> {
    let tail_start = out.len().saturating_sub(6);
    let mut best: Option<(AnchorScore, (usize, usize))> = None;

    for b in tail_start..out.len() {
        let is_tail = b + 1 == out.len();
        for e in 0..extra.len() {
            let has_prev_match =
                b > 0 && e > 0 && items_exact_or_user_match(&out[b - 1], &extra[e - 1]);
            let is_exact = items_exact_or_user_match(&out[b], &extra[e]);
            if !is_exact && !same_or_extended_agent(&out[b], &extra[e], has_prev_match) {
                continue;
            }
            let mut ctx_len = 0usize;
            let mut tool_matches = usize::from(out[b].kind == "tool");
            for k in 1..=ANCHOR_CONTEXT_WINDOW {
                if b < k || e < k {
                    break;
                }
                if items_exact_or_user_match(&out[b - k], &extra[e - k]) {
                    ctx_len += 1;
                    if out[b - k].kind == "tool" {
                        tool_matches += 1;
                    }
                } else {
                    break;
                }
            }
            let out_from_end = out.len() - 1 - b;
            let extra_from_end = extra.len() - 1 - e;
            let is_prefix_aligned = b == e && items_exact_or_user_match(&out[0], &extra[0]);
            let score = AnchorScore {
                tool_matches,
                ctx_len,
                is_tail,
                is_exact,
                is_prefix_aligned,
                inv_tail_dist: std::cmp::Reverse(out_from_end.abs_diff(extra_from_end)),
                extra_idx: e,
            };
            if best
                .as_ref()
                .is_none_or(|(best_score, _)| score > *best_score)
            {
                best = Some((score, (b, e)));
            }
        }
    }

    best.map(|(_, pair)| pair)
}

fn enrich_matched_item(target: &mut SnapshotItem, persisted: &SnapshotItem) {
    if target.kind == "agent" && persisted.kind == "agent" {
        if persisted.body.len() > target.body.len() {
            target.body.clone_from(&persisted.body);
        }
        if persisted.thought.len() > target.thought.len() {
            target.thought.clone_from(&persisted.thought);
        }
    } else if target.kind == "user" && persisted.kind == "user" {
        enrich_user_snapshot_item(target, persisted);
    }
}

fn merge_tail_items(base: &[SnapshotItem], extra: &[SnapshotItem]) -> Vec<SnapshotItem> {
    if extra.is_empty() {
        return base.to_vec();
    }
    if base.is_empty() {
        return extra.to_vec();
    }
    let mut out = base.to_vec();
    let mut existing_tool_ids: HashSet<String> = HashSet::new();
    let extra_tools: HashMap<&str, &SnapshotItem> = extra
        .iter()
        .filter(|i| i.kind == "tool")
        .filter_map(|i| i.tool_call_id.as_deref().map(|id| (id, i)))
        .collect();

    for item in &mut out {
        if item.kind == "tool"
            && let Some(tcid) = item.tool_call_id.clone()
        {
            existing_tool_ids.insert(tcid.clone());
            if let Some(p) = extra_tools.get(tcid.as_str()) {
                if !is_terminal_tool_status(item.status.as_deref())
                    && is_terminal_tool_status(p.status.as_deref())
                {
                    item.status.clone_from(&p.status);
                }
                let p_longer = p.detail.as_ref().is_some_and(|pd| {
                    item.detail
                        .as_ref()
                        .is_none_or(|cd| cd.trim().is_empty() || pd.len() > cd.len())
                });
                if p_longer {
                    item.detail.clone_from(&p.detail);
                }
                if item.raw_json.is_none() && p.raw_json.is_some() {
                    item.raw_json.clone_from(&p.raw_json);
                }
                if item.ui_card.is_none() && p.ui_card.is_some() {
                    item.ui_card.clone_from(&p.ui_card);
                }
            }
        }
    }

    enrich_replayed_user_attachments(&mut out, extra);

    let Some((b_idx, e_idx)) = find_best_anchor(&out, extra) else {
        let has_overlap = out
            .iter()
            .any(|o| extra.iter().any(|e| items_exact_or_user_match(o, e)));
        let out_u = out.iter().filter(|i| i.kind == "user").count();
        let extra_u = extra.iter().filter(|i| i.kind == "user").count();
        if !has_overlap && extra_u > out_u && extra.len() > out.len() {
            let mut combined = extra.to_vec();
            combined.extend(out);
            return combined;
        }
        return out;
    };

    enrich_matched_item(&mut out[b_idx], &extra[e_idx]);

    // When anchored before the end of `out`, align any trailing same-kind slots in `out[b_idx + 1..]`
    // against `extra[e_idx + 1..]` instead of blindly duplicating the trailing turn.
    let mut next_extra = e_idx + 1;
    let mut offset = 1usize;
    while b_idx + offset < out.len() && next_extra < extra.len() {
        let base_item = &out[b_idx + offset];
        let extra_item = &extra[next_extra];
        if base_item.kind != extra_item.kind {
            break;
        }
        if items_exact_or_user_match(base_item, extra_item)
            || same_or_extended_agent(base_item, extra_item, true)
        {
            enrich_matched_item(&mut out[b_idx + offset], extra_item);
            next_extra += 1;
            offset += 1;
        } else if base_item.kind == "agent" {
            // Replayed vs live-streamed wording for the same agent slot right after an anchor.
            next_extra += 1;
            offset += 1;
        } else {
            break;
        }
    }

    if next_extra < extra.len() {
        merge_unmatched_tail(
            &mut out,
            b_idx + offset,
            &extra[next_extra..],
            &mut existing_tool_ids,
        );
    }
    out
}

fn find_rem_base_match(
    out: &[SnapshotItem],
    rem_base: usize,
    item: &SnapshotItem,
) -> Option<usize> {
    (rem_base..out.len()).find(|&j| {
        let same_turn = !out[rem_base..j].iter().any(|x| x.kind == "user");
        items_exact_or_user_match(&out[j], item) || same_or_extended_agent(&out[j], item, same_turn)
    })
}

fn find_lookahead_base_match(
    out: &[SnapshotItem],
    rem_base: usize,
    lookahead: &[SnapshotItem],
) -> Option<usize> {
    if rem_base >= out.len() {
        return None;
    }
    for future in lookahead.iter().take(REMAINDER_LOOKAHEAD_WINDOW) {
        if let Some(k) = find_rem_base_match(out, rem_base, future) {
            return Some(k);
        }
    }
    None
}

fn merge_unmatched_tail(
    out: &mut Vec<SnapshotItem>,
    mut rem_base: usize,
    tail: &[SnapshotItem],
    existing_tool_ids: &mut HashSet<String>,
) {
    for (idx, item) in tail.iter().enumerate() {
        if item.kind == "tool"
            && let Some(ref tcid) = item.tool_call_id
            && existing_tool_ids.contains(tcid)
        {
            continue;
        }
        if let Some(j) = find_rem_base_match(out, rem_base, item) {
            enrich_matched_item(&mut out[j], item);
            rem_base = j + 1;
            continue;
        }
        if item.kind == "tool"
            && let Some(ref tcid) = item.tool_call_id
        {
            existing_tool_ids.insert(tcid.clone());
        }
        if let Some(k) = find_lookahead_base_match(out, rem_base, &tail[idx + 1..]) {
            out.insert(k, item.clone());
            rem_base = k + 1;
        } else {
            out.push(item.clone());
            rem_base = out.len();
        }
    }
}

fn ensure_unique_ids(mut items: Vec<SnapshotItem>) -> Vec<SnapshotItem> {
    let mut seen = HashSet::with_capacity(items.len());
    for (idx, item) in items.iter_mut().enumerate() {
        if !seen.insert(item.id.clone()) {
            let unique = format!("{}#dup{idx}", item.id);
            seen.insert(unique.clone());
            item.id = unique;
        }
    }
    items
}

fn push_capped(dst: &mut String, delta: &str, max_bytes: usize) {
    if !delta.is_empty() && dst.len() < max_bytes {
        dst.push_str(truncate_utf8_bytes(delta, max_bytes - dst.len()));
    }
}

/// Reconciles ACP `session/load` replayed items with Redstart's persisted SQLite transcript.
#[must_use]
pub fn reconcile_timeline_items(
    replayed: &[SnapshotItem],
    persisted_events: &[PersistedSessionEvent],
    has_active_turn: bool,
) -> Vec<SnapshotItem> {
    let mut persisted: Vec<SnapshotItem> = Vec::with_capacity(persisted_events.len());
    for item in persisted_events
        .iter()
        .filter_map(persisted_event_to_snapshot_item)
    {
        if item.kind == "agent"
            && let Some(prev) = persisted.last_mut().filter(|p| p.kind == "agent")
        {
            push_capped(&mut prev.thought, &item.thought, MAX_THOUGHT_BYTES);
            push_capped(&mut prev.body, &item.body, MAX_BODY_BYTES);
            continue;
        }
        persisted.push(item);
    }

    let mut merged = if replayed.is_empty() {
        persisted
    } else {
        merge_tail_items(replayed, &persisted)
    };
    if !has_active_turn {
        for item in &mut merged {
            if item.kind == "tool" && !is_terminal_tool_status(item.status.as_deref()) {
                item.status = Some("cancelled".to_owned());
            }
        }
    }
    ensure_unique_ids(merged)
}

#[cfg(test)]
#[path = "session_reconcile_tests.rs"]
mod tests;
