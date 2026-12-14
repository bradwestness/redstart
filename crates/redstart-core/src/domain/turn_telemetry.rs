//! Shared per-turn telemetry alignment, live telemetry attachment, and snapshot stats preservation.

use crate::api::CoreTurnTelemetry;

const MAX_TURNS: usize = 200;

/// Minimal timeline row descriptor passed from mobile clients into telemetry alignment reducers.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct CoreTimelineSlotSummary {
    pub item_idx: i32,
    pub sender: String,
    pub body: String,
    pub has_body: bool,
    pub has_thought: bool,
    pub has_stats: bool,
    pub has_thought_duration: bool,
    pub existing_telemetry: Option<CoreTurnTelemetry>,
}

/// Binding instructing the client to attach `effective_turns[turn_idx]` onto `items[item_idx]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct CoreTelemetryBinding {
    pub item_idx: i32,
    pub turn_idx: i32,
}

/// Result of aligning fetched + existing turn telemetry onto timeline chat items.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct CoreTelemetryAlignmentResult {
    pub effective_turns: Vec<CoreTurnTelemetry>,
    pub bindings: Vec<CoreTelemetryBinding>,
}

/// Instruction to copy preserved stats / thought duration from `current[from_idx]` to `candidate[to_idx]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct CoreStatsPreservationCopy {
    pub from_idx: i32,
    pub to_idx: i32,
    pub copy_stats: bool,
    pub copy_thought_duration: bool,
}

struct TurnSlot {
    user_body: Option<String>,
    final_agent_pos: Option<usize>,
    thought_agent_positions: Vec<usize>,
}

fn same_telemetry_turn(a: &CoreTurnTelemetry, b: &CoreTurnTelemetry) -> bool {
    (a.id > 0 && b.id > 0 && a.id == b.id)
        || (a.turn_index > 0 && b.turn_index > 0 && a.turn_index == b.turn_index)
}

fn is_different_known_turn(
    existing: &CoreTurnTelemetry,
    incoming_id: i64,
    incoming_turn_index: i32,
) -> bool {
    (existing.turn_index > 0
        && incoming_turn_index > 0
        && existing.turn_index != incoming_turn_index)
        || (existing.id > 0 && incoming_id > 0 && existing.id != incoming_id)
}

fn trim_to_max_turns(mut list: Vec<CoreTurnTelemetry>) -> Vec<CoreTurnTelemetry> {
    // Strict total order: legacy rows without a turn_index sort before indexed turns,
    // ordered deterministically by (turn_index, id).
    list.sort_by_key(|r| (r.turn_index > 0, r.turn_index.max(0), r.id));
    if list.len() > MAX_TURNS {
        let drop_n = list.len() - MAX_TURNS;
        list.drain(0..drop_n);
    }
    list
}

fn collect_final_assistant_turn_indices(slots: &[CoreTimelineSlotSummary]) -> Vec<usize> {
    let mut indices = Vec::new();
    let mut last_agent_pos: Option<usize> = None;
    for (pos, slot) in slots.iter().enumerate() {
        if slot.sender == "You" {
            if let Some(prev) = last_agent_pos.take() {
                indices.push(prev);
            }
        } else if slot.sender == "Agent" && slot.has_body {
            last_agent_pos = Some(pos);
        }
    }
    if let Some(prev) = last_agent_pos {
        indices.push(prev);
    }
    indices
}

fn completed_assistant_slot_positions(
    slots: &[CoreTimelineSlotSummary],
    is_generating: bool,
) -> Vec<usize> {
    let mut all = collect_final_assistant_turn_indices(slots);
    if all.is_empty() {
        return all;
    }
    let last_user_pos = slots.iter().rposition(|s| s.sender == "You");
    if is_generating
        && let Some(&last_agent) = all.last()
        && last_user_pos.is_none_or(|u| last_agent > u)
    {
        all.pop();
    }
    all
}

/// Returns the `item_idx` of each completed assistant turn in `slots`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_completed_assistant_turn_indices(
    slots: Vec<CoreTimelineSlotSummary>,
    is_generating: bool,
) -> Vec<i32> {
    completed_assistant_slot_positions(&slots, is_generating)
        .into_iter()
        .map(|pos| slots[pos].item_idx)
        .collect()
}

/// Merges newly fetched turn telemetry with any newer in-memory records already received live.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_merge_turn_telemetry_lists(
    fetched: Vec<CoreTurnTelemetry>,
    existing: Vec<CoreTurnTelemetry>,
) -> Vec<CoreTurnTelemetry> {
    let max_id = fetched.iter().map(|t| t.id).max().unwrap_or(0);
    let max_turn_index = fetched.iter().map(|t| t.turn_index).max().unwrap_or(0);
    let mut merged = fetched;
    for cur in existing {
        let is_dup = merged.iter().any(|m| same_telemetry_turn(m, &cur));
        let is_newer = (cur.id > 0 && cur.id > max_id)
            || (cur.turn_index > 0 && cur.turn_index > max_turn_index);
        if !is_dup && is_newer {
            merged.push(cur);
        }
    }
    trim_to_max_turns(merged)
}

/// Upserts a live turn telemetry record into an ordered telemetry list (bounded to `MAX_TURNS`).
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_upsert_live_turn_telemetry(
    mut existing: Vec<CoreTurnTelemetry>,
    record: CoreTurnTelemetry,
) -> Vec<CoreTurnTelemetry> {
    if let Some(pos) = existing
        .iter()
        .position(|e| same_telemetry_turn(e, &record))
    {
        existing[pos] = record;
    } else {
        existing.push(record);
    }
    trim_to_max_turns(existing)
}

fn has_turn_index_gap_after(turns: &[CoreTurnTelemetry], anchor_idx: usize) -> bool {
    let Some(anchor) = turns.get(anchor_idx) else {
        return false;
    };
    if anchor.turn_index <= 0 {
        return false;
    }
    for (offset, rec) in turns[anchor_idx + 1..].iter().enumerate() {
        if rec.turn_index <= 0 {
            continue;
        }
        let expected = anchor
            .turn_index
            .saturating_add(i32::try_from(offset + 1).unwrap_or(i32::MAX));
        if rec.turn_index != expected {
            return true;
        }
    }
    false
}

fn push_tail_aligned_bindings(
    slots: &[CoreTimelineSlotSummary],
    slot_positions: &[usize],
    turns: &[CoreTurnTelemetry],
    turn_offset: usize,
    out: &mut Vec<CoreTelemetryBinding>,
) {
    let count = slot_positions.len().min(turns.len());
    let slot_start = slot_positions.len() - count;
    let turn_start = turns.len() - count;
    for i in 0..count {
        let slot_pos = slot_positions[slot_start + i];
        let turn_idx = turn_offset + turn_start + i;
        if let Ok(t_i32) = i32::try_from(turn_idx) {
            out.push(CoreTelemetryBinding {
                item_idx: slots[slot_pos].item_idx,
                turn_idx: t_i32,
            });
        }
    }
}

/// Computes exact rightmost-anchor / sparse-suffix / tail-aligned telemetry bindings for timeline items.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_compute_turn_telemetry_bindings(
    slots: Vec<CoreTimelineSlotSummary>,
    fetched_turns: Vec<CoreTurnTelemetry>,
    is_generating: bool,
) -> CoreTelemetryAlignmentResult {
    if fetched_turns.is_empty() || slots.is_empty() {
        return CoreTelemetryAlignmentResult {
            effective_turns: fetched_turns,
            bindings: Vec::new(),
        };
    }
    let assistant_positions = completed_assistant_slot_positions(&slots, is_generating);
    if assistant_positions.is_empty() {
        return CoreTelemetryAlignmentResult {
            effective_turns: fetched_turns,
            bindings: Vec::new(),
        };
    }

    let mut merged = fetched_turns;
    for &pos in &assistant_positions {
        if let Some(cur) = &slots[pos].existing_telemetry
            && !merged.iter().any(|m| same_telemetry_turn(m, cur))
        {
            merged.push(cur.clone());
        }
    }
    let effective_turns = trim_to_max_turns(merged);

    let anchor = assistant_positions
        .iter()
        .enumerate()
        .rev()
        .find_map(|(slot_pos_idx, &pos)| {
            let existing = slots[pos].existing_telemetry.as_ref()?;
            let turn_idx = effective_turns
                .iter()
                .position(|t| same_telemetry_turn(t, existing))?;
            Some((slot_pos_idx, turn_idx))
        });

    let mut bindings = Vec::new();
    if let Some((anchor_slot_pos, anchor_turn_idx)) = anchor {
        push_tail_aligned_bindings(
            &slots,
            &assistant_positions[..=anchor_slot_pos],
            &effective_turns[..=anchor_turn_idx],
            0,
            &mut bindings,
        );
        if has_turn_index_gap_after(&effective_turns, anchor_turn_idx) {
            let anchor_ti = effective_turns[anchor_turn_idx].turn_index;
            if anchor_ti > 0 {
                for (i, rec) in effective_turns.iter().enumerate().skip(anchor_turn_idx + 1) {
                    if rec.turn_index <= anchor_ti {
                        continue;
                    }
                    let delta = usize::try_from(rec.turn_index - anchor_ti).unwrap_or(usize::MAX);
                    if let Some(target_pos) = anchor_slot_pos.checked_add(delta)
                        && target_pos > anchor_slot_pos
                        && target_pos < assistant_positions.len()
                        && let Ok(t_i32) = i32::try_from(i)
                    {
                        bindings.push(CoreTelemetryBinding {
                            item_idx: slots[assistant_positions[target_pos]].item_idx,
                            turn_idx: t_i32,
                        });
                    }
                }
            }
        } else {
            let new_slots = assistant_positions.len() - 1 - anchor_slot_pos;
            let new_turns = effective_turns.len() - 1 - anchor_turn_idx;
            for k in 1..=new_slots.min(new_turns) {
                if let Ok(t_i32) = i32::try_from(anchor_turn_idx + k) {
                    bindings.push(CoreTelemetryBinding {
                        item_idx: slots[assistant_positions[anchor_slot_pos + k]].item_idx,
                        turn_idx: t_i32,
                    });
                }
            }
        }
    } else {
        push_tail_aligned_bindings(
            &slots,
            &assistant_positions,
            &effective_turns,
            0,
            &mut bindings,
        );
    }

    CoreTelemetryAlignmentResult {
        effective_turns,
        bindings,
    }
}

/// Finds the target `item_idx` for a live turn telemetry notification, refusing to overwrite a
/// different known turn.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_find_live_telemetry_target(
    slots: Vec<CoreTimelineSlotSummary>,
    record_id: i64,
    record_turn_index: i32,
    is_generating: bool,
) -> Option<i32> {
    let target_pos = if is_generating {
        completed_assistant_slot_positions(&slots, true).pop()?
    } else {
        let search_start = slots
            .iter()
            .rposition(|s| s.sender == "You")
            .map_or(0, |u| u + 1);
        (search_start..slots.len())
            .rev()
            .find(|&i| slots[i].sender == "Agent" && slots[i].has_body)?
    };
    let slot = &slots[target_pos];
    if let Some(existing) = &slot.existing_telemetry
        && is_different_known_turn(existing, record_id, record_turn_index)
    {
        return None;
    }
    Some(slot.item_idx)
}

fn collect_turn_slots(slots: &[CoreTimelineSlotSummary]) -> Vec<TurnSlot> {
    let mut out = Vec::new();
    let mut current_user_body: Option<String> = None;
    let mut last_agent_pos: Option<usize> = None;
    let mut thought_positions: Vec<usize> = Vec::new();
    let mut saw_turn_content = false;

    for (pos, slot) in slots.iter().enumerate() {
        if slot.sender == "You" {
            if saw_turn_content {
                out.push(TurnSlot {
                    user_body: current_user_body.take(),
                    final_agent_pos: last_agent_pos.take(),
                    thought_agent_positions: std::mem::take(&mut thought_positions),
                });
            }
            current_user_body = Some(slot.body.clone());
            saw_turn_content = true;
        } else if slot.sender == "Agent" {
            saw_turn_content = true;
            if slot.has_thought {
                thought_positions.push(pos);
            }
            if slot.has_body {
                last_agent_pos = Some(pos);
            }
        }
    }
    if saw_turn_content {
        out.push(TurnSlot {
            user_body: current_user_body,
            final_agent_pos: last_agent_pos,
            thought_agent_positions: thought_positions,
        });
    }
    out
}

fn resolve_turn_slot_offset(cur_slots: &[TurnSlot], cand_slots: &[TurnSlot]) -> Option<usize> {
    if cur_slots.is_empty() || cand_slots.is_empty() {
        return None;
    }
    let cur_first = cur_slots[0].user_body.as_deref();
    let cand_first = cand_slots[0].user_body.as_deref();
    if cur_first.is_none() || cand_first.is_none() || cur_first == cand_first {
        return Some(0);
    }
    if cand_slots.len() < cur_slots.len() {
        return None;
    }
    let tail_offset = cand_slots.len() - cur_slots.len();
    (cand_slots[tail_offset].user_body.as_deref() == cur_first).then_some(tail_offset)
}

/// Computes `(from_idx -> to_idx)` stats and thought-duration preservation copies across a
/// snapshot reload.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_compute_snapshot_stats_preservation(
    current_slots: Vec<CoreTimelineSlotSummary>,
    candidate_slots: Vec<CoreTimelineSlotSummary>,
) -> Vec<CoreStatsPreservationCopy> {
    let has_any_meta = current_slots
        .iter()
        .any(|s| s.sender == "Agent" && (s.has_stats || s.has_thought_duration));
    if !has_any_meta || candidate_slots.is_empty() {
        return Vec::new();
    }
    let cur_turns = collect_turn_slots(&current_slots);
    let cand_turns = collect_turn_slots(&candidate_slots);
    let Some(offset) = resolve_turn_slot_offset(&cur_turns, &cand_turns) else {
        return Vec::new();
    };

    let mut copies = Vec::new();
    let pair_count = cur_turns.len().min(cand_turns.len() - offset);
    for k in 0..pair_count {
        let cur_t = &cur_turns[k];
        let cand_t = &cand_turns[offset + k];
        if let (Some(cur_pos), Some(cand_pos)) = (cur_t.final_agent_pos, cand_t.final_agent_pos) {
            let cur_slot = &current_slots[cur_pos];
            let cand_slot = &candidate_slots[cand_pos];
            if cur_slot.has_stats && !cand_slot.has_stats {
                copies.push(CoreStatsPreservationCopy {
                    from_idx: cur_slot.item_idx,
                    to_idx: cand_slot.item_idx,
                    copy_stats: true,
                    copy_thought_duration: false,
                });
            }
        }
        let thought_pairs = cur_t
            .thought_agent_positions
            .len()
            .min(cand_t.thought_agent_positions.len());
        for t in 0..thought_pairs {
            let cur_slot = &current_slots[cur_t.thought_agent_positions[t]];
            let cand_slot = &candidate_slots[cand_t.thought_agent_positions[t]];
            if cur_slot.has_thought_duration && !cand_slot.has_thought_duration {
                copies.push(CoreStatsPreservationCopy {
                    from_idx: cur_slot.item_idx,
                    to_idx: cand_slot.item_idx,
                    copy_stats: false,
                    copy_thought_duration: true,
                });
            }
        }
    }
    copies
}
