use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::db_types::PersistedSessionEvent;
use crate::tool_classify::{ToolUiCard, classify_tool_card};

/// Canonical reconciled timeline item returned by `POST /api/sessions/{id}/open` and
/// `GET /api/sessions/{id}/snapshot`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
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
}

pub(crate) fn user_item(id: String, body: String) -> SnapshotItem {
    SnapshotItem {
        id,
        kind: "user".to_owned(),
        thought: String::new(),
        body,
        tool_call_id: None,
        title: None,
        tool_kind: None,
        status: None,
        detail: None,
        raw_json: None,
        ui_card: None,
    }
}

pub(crate) fn agent_item(id: String, thought: String, body: String) -> SnapshotItem {
    SnapshotItem {
        id,
        kind: "agent".to_owned(),
        thought,
        body,
        tool_call_id: None,
        title: None,
        tool_kind: None,
        status: None,
        detail: None,
        raw_json: None,
        ui_card: None,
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
        "user" => Some(user_item(format!("db-{}", ev.item_key), ev.body.clone())),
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
            })
        }
        _ => None,
    }
}

fn item_match_key(item: &SnapshotItem) -> String {
    match item.kind.as_str() {
        "tool" => item
            .tool_call_id
            .as_deref()
            .filter(|s| !s.is_empty())
            .map_or_else(String::new, |id| format!("tool:{id}")),
        "user" => {
            let key: String = item.body.trim().chars().take(160).collect();
            format!("user:{key}")
        }
        "agent" => {
            let b: String = item.body.trim().chars().take(160).collect();
            let t: String = item.thought.trim().chars().take(80).collect();
            format!("agent:{}", if b.is_empty() { t } else { b })
        }
        _ => String::new(),
    }
}

fn same_or_extended_agent(base: &SnapshotItem, extra: &SnapshotItem) -> bool {
    if base.kind != "agent" || extra.kind != "agent" {
        return false;
    }
    let bb = base.body.trim();
    let eb = extra.body.trim();
    let bt = base.thought.trim();
    let et = extra.thought.trim();
    (!bb.is_empty() && !eb.is_empty() && (eb.starts_with(bb) || bb.starts_with(eb)))
        || (bb.is_empty()
            && !bt.is_empty()
            && !et.is_empty()
            && (et.starts_with(bt) || bt.starts_with(et)))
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

    let tail_start = out.len().saturating_sub(6);
    let mut anchor: Option<(usize, usize)> = None;
    'outer: for b in (tail_start..out.len()).rev() {
        let bk = item_match_key(&out[b]);
        for e in (0..extra.len()).rev() {
            let ek = item_match_key(&extra[e]);
            if (!bk.is_empty() && bk == ek) || same_or_extended_agent(&out[b], &extra[e]) {
                anchor = Some((b, e));
                break 'outer;
            }
        }
    }

    let to_append: &[SnapshotItem] = if let Some((b_idx, e_idx)) = anchor {
        if out[b_idx].kind == "agent" && extra[e_idx].kind == "agent" {
            if extra[e_idx].body.len() > out[b_idx].body.len() {
                out[b_idx].body.clone_from(&extra[e_idx].body);
            }
            if extra[e_idx].thought.len() > out[b_idx].thought.len() {
                out[b_idx].thought.clone_from(&extra[e_idx].thought);
            }
        }
        if e_idx + 1 < extra.len() {
            &extra[e_idx + 1..]
        } else {
            &[]
        }
    } else if extra.len() > out.len() {
        &extra[out.len()..]
    } else {
        &[]
    };

    for item in to_append {
        if item.kind == "tool"
            && let Some(ref tcid) = item.tool_call_id
            && !existing_tool_ids.insert(tcid.clone())
        {
            continue;
        }
        out.push(item.clone());
    }
    out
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

/// Reconciles ACP `session/load` replayed items with Redstart's persisted SQLite transcript
/// once on the host so Web and Android render identical histories.
#[must_use]
pub fn reconcile_timeline_items(
    replayed: &[SnapshotItem],
    persisted_events: &[PersistedSessionEvent],
    has_active_turn: bool,
) -> Vec<SnapshotItem> {
    let persisted: Vec<SnapshotItem> = persisted_events
        .iter()
        .filter_map(persisted_event_to_snapshot_item)
        .collect();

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
mod tests {
    use super::*;
    #[test]
    fn reconciles_replayed_and_persisted_items_and_cancels_stale_tools() {
        let replayed = vec![
            user_item("rep-u-1".to_owned(), "Hello".to_owned()),
            SnapshotItem {
                id: "t-tc1".to_owned(),
                kind: "tool".to_owned(),
                thought: String::new(),
                body: String::new(),
                tool_call_id: Some("tc1".to_owned()),
                title: Some("run_command".to_owned()),
                tool_kind: None,
                status: Some("in_progress".to_owned()),
                detail: None,
                raw_json: None,
                ui_card: None,
            },
            agent_item("rep-a-1".to_owned(), String::new(), "Partial".to_owned()),
        ];

        let persisted = vec![
            PersistedSessionEvent {
                item_key: "u1".to_owned(),
                kind: "user".to_owned(),
                tool_call_id: None,
                title: None,
                tool_kind: None,
                status: None,
                thought: String::new(),
                body: "Hello".to_owned(),
                raw_json: None,
                updated_at: 1,
            },
            PersistedSessionEvent {
                item_key: "tc1".to_owned(),
                kind: "tool".to_owned(),
                tool_call_id: Some("tc1".to_owned()),
                title: Some("run_command".to_owned()),
                tool_kind: None,
                status: Some("completed".to_owned()),
                thought: String::new(),
                body: "ok".to_owned(),
                raw_json: None,
                updated_at: 2,
            },
            PersistedSessionEvent {
                item_key: "a1".to_owned(),
                kind: "agent".to_owned(),
                tool_call_id: None,
                title: None,
                tool_kind: None,
                status: None,
                thought: String::new(),
                body: "Partial and completed answer".to_owned(),
                raw_json: None,
                updated_at: 3,
            },
        ];

        let reconciled = reconcile_timeline_items(&replayed, &persisted, false);
        assert_eq!(reconciled.len(), 3);
        assert_eq!(reconciled[1].status.as_deref(), Some("completed"));
        assert_eq!(reconciled[2].body, "Partial and completed answer");

        // Stale in-progress tool when no active turn is marked cancelled.
        let stale = reconcile_timeline_items(&replayed, &[], false);
        assert_eq!(stale[1].status.as_deref(), Some("cancelled"));
    }
}
